//! Confere se um endereço de mídia realmente abre, com o mesmo tipo de pedido que o player faz.

use serde_json::{json, Value};
use std::collections::HashMap;

use crate::http_client::http_request;
use crate::types::ErrorCode;

const MAX_MEDIA_BYTES: usize = 64 * 1024;
const MAX_MANIFEST_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Playable,
    /// O servidor respondeu que não entrega este endereço.
    Refused,
    /// Sem resposta a tempo: pode ser a rede, não necessariamente o endereço.
    NoAnswer,
}

pub fn check(
    url: &str,
    headers: &HashMap<String, String>,
    is_manifest: bool,
    cfg: &Value,
) -> Verdict {
    let mut hdrs: Vec<(String, String)> = headers
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let mut max = MAX_MANIFEST_BYTES;
    if !is_manifest {
        // Pedido aberto, como o do player: há servidores que liberam só pedaços pequenos.
        hdrs.push(("Range".into(), "bytes=0-".into()));
        max = MAX_MEDIA_BYTES;
    }
    let ua = headers.get("User-Agent").map(String::as_str).unwrap_or("");
    let timeout = cfg
        .get("media_check_timeout_sec")
        .and_then(Value::as_u64)
        .unwrap_or(4);
    let probe_cfg = json!({ "http_timeout_sec": timeout, "rate_limit": cfg.get("rate_limit") });
    let r = http_request("GET", url, &probe_cfg, "", ua, &hdrs, false, true, max);
    match (r.status, r.err_code) {
        // Limite de pedidos não diz nada sobre o endereço.
        (_, ErrorCode::RateLimited) => Verdict::Playable,
        // A recusa vem antes do tamanho: a página de erro também pode ser grande.
        (400..=499, _) => Verdict::Refused,
        (_, ErrorCode::ResponseTooLarge) => Verdict::Playable,
        (_, ErrorCode::Ok) if (200..400).contains(&r.status) => Verdict::Playable,
        _ => Verdict::NoAnswer,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Servidor local que libera pedaços pequenos e responde `open_status` ao pedido aberto.
    pub(crate) fn media_server(open_status: &'static str) -> String {
        use std::io::{BufRead, BufReader, Write};
        let srv = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/a", srv.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut c in srv.incoming().flatten() {
                let head: Vec<String> = BufReader::new(c.try_clone().unwrap())
                    .lines()
                    .map_while(Result::ok)
                    .take_while(|l| !l.is_empty())
                    .collect();
                let open = head
                    .iter()
                    .any(|l| l.eq_ignore_ascii_case("range: bytes=0-"));
                let status = if open {
                    open_status
                } else {
                    "206 Partial Content"
                };
                let _ = write!(
                    c,
                    "HTTP/1.1 {status}\r\nContent-Length: 300000\r\nConnection: close\r\n\r\n"
                );
                let _ = c.write_all(&vec![b'x'; 300_000]);
            }
        });
        url
    }

    fn verdict(url: &str) -> Verdict {
        check(url, &HashMap::new(), false, &Value::Null)
    }

    #[test]
    fn distingue_aberto_recusado_e_sem_resposta() {
        assert_eq!(
            verdict(&media_server("206 Partial Content")),
            Verdict::Playable
        );
        assert_eq!(verdict(&media_server("403 Forbidden")), Verdict::Refused);

        // aceita a conexão e nunca responde: desiste em ~4 s, sem travar
        let mute = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let t = std::time::Instant::now();
        assert_eq!(
            verdict(&format!("http://{}/a", mute.local_addr().unwrap())),
            Verdict::NoAnswer
        );
        assert!(t.elapsed().as_secs() < 8);
    }
}
