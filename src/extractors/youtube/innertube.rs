//! Pedido de reprodução à API interna do YouTube em nome de um cliente (aplicativo).

use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::sync::RwLock;

use super::cipher::{Cipher, Protected};
use super::player_response::{best_live_audio, parse};
use super::player_script;
use crate::config::{cv, ep, ua};
use crate::extractors::common::classify_http_fail;
use crate::http_client::http_request;
use crate::locale::get_lang_country;
use crate::types::ExtractResult;

static PO_TOKEN: Lazy<RwLock<String>> = Lazy::new(|| RwLock::new(String::new()));

pub fn set_po_token(tok: &str) {
    if let Ok(mut g) = PO_TOKEN.write() {
        *g = tok.trim().to_string();
    }
}

fn po_token() -> String {
    PO_TOKEN.read().map(|g| g.clone()).unwrap_or_default()
}

/// Um cliente da lista `yt_clients` das regras.
pub struct Client {
    pub name: String,
    version: String,
    id: String,
    user_agent: String,
    /// Os endereços vêm protegidos: precisa do decifrador do player.
    ciphered: bool,
    /// Recusa neste cliente é culpa do visitante sorteado, não do vídeo.
    pub depends_on_visitor: bool,
    /// Only plays videos made for kids, which most clients refuse. Its refusal says nothing about the video.
    pub kids_only: bool,
}

impl Client {
    pub fn from_rules(cfg: &Value) -> Vec<Self> {
        let list = cfg.get("yt_clients").and_then(Value::as_array);
        list.into_iter()
            .flatten()
            .filter_map(|c| {
                let text = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or("");
                let flag = |k: &str| c.get(k).and_then(Value::as_bool).unwrap_or(false);
                let ua_key = if text("ua_key").is_empty() {
                    "desktop"
                } else {
                    text("ua_key")
                };
                (!text("name").is_empty()).then(|| Self {
                    name: text("name").into(),
                    version: cv(cfg, text("version_key")),
                    id: cv(cfg, text("id_key")),
                    user_agent: ua(cfg, ua_key),
                    ciphered: flag("ciphered"),
                    depends_on_visitor: flag("depends_on_visitor"),
                    kids_only: flag("kids_only"),
                })
            })
            .collect()
    }

    fn payload(&self, video_id: &str, visitor: &str, cipher: Option<&Cipher>) -> String {
        let (hl, gl) = get_lang_country();
        let mut client = json!({
            "clientName": self.name, "clientVersion": self.version, "hl": hl, "gl": gl
        });
        if !visitor.is_empty() {
            client["visitorData"] = visitor.into();
        }
        let mut body = json!({
            "videoId": video_id, "contentCheckOk": true, "racyCheckOk": true,
            "context": { "client": client }
        });
        if let Some(c) = cipher {
            // Sem a versão do player, a assinatura viria para outro script.
            body["playbackContext"] = json!({
                "contentPlaybackContext": { "signatureTimestamp": c.signature_timestamp }
            });
        }
        let pot = po_token();
        if !pot.is_empty() {
            body["serviceIntegrityDimensions"] = json!({ "poToken": pot });
        }
        body.to_string()
    }
}

pub enum Outcome {
    /// Endereço pronto, ainda não conferido.
    Stream(ExtractResult),
    /// O YouTube deu um motivo.
    Denied(ExtractResult),
    /// Resposta sem endereço aproveitável para este cliente.
    Nothing,
    /// Sem rede ou limite de pedidos: insistir agora não adianta.
    Unreachable(ExtractResult),
}

pub fn request(c: &Client, video_id: &str, visitor: &str, cfg: &Value) -> Outcome {
    let source = format!("youtube:{}", c.name.to_lowercase());
    let cipher = if c.ciphered {
        player_script::current(cfg)
    } else {
        None
    };
    if c.ciphered && cipher.is_none() {
        return Outcome::Nothing;
    }
    let mut hdrs = vec![
        ("Content-Type".into(), "application/json".into()),
        ("Origin".into(), "https://www.youtube.com".into()),
    ];
    if !c.id.is_empty() {
        hdrs.push(("X-YouTube-Client-Name".into(), c.id.clone()));
        hdrs.push(("X-YouTube-Client-Version".into(), c.version.clone()));
    }
    let payload = c.payload(video_id, visitor, cipher.as_deref());
    let r = http_request(
        "POST",
        &ep(cfg, "yt_innertube"),
        cfg,
        &payload,
        &c.user_agent,
        &hdrs,
        false,
        true,
        0,
    );
    if !r.ok || r.status == 429 {
        return Outcome::Unreachable(classify_http_fail(&r, "YouTube", &source));
    }
    if r.status != 200 {
        return Outcome::Denied(classify_http_fail(&r, "YouTube", &source));
    }
    let Some(mut res) = parse(&r.body, &source, &|fs| {
        resolve_formats(fs, cipher.as_deref())
    }) else {
        return Outcome::Nothing;
    };
    if !res.ok {
        return Outcome::Denied(res);
    }
    res.headers
        .insert("User-Agent".into(), c.user_agent.clone());
    if res.format == "live" {
        let m = http_request(
            "GET",
            &res.url_video,
            cfg,
            "",
            &c.user_agent,
            &[],
            false,
            true,
            2 * 1024 * 1024,
        );
        if m.ok && m.status == 200 {
            res.url_audio = best_live_audio(&m.body);
        }
    }
    Outcome::Stream(res)
}

/// Endereços dos formatos. Sem decifrador, só servem os que já vêm abertos.
pub fn resolve_formats(formats: &[&Value], cipher: Option<&Cipher>) -> Vec<String> {
    let urls = match cipher {
        Some(c) => match formats
            .iter()
            .map(|f| Protected::from_format(f))
            .collect::<Option<Vec<_>>>()
        {
            Some(items) => c.resolve(&items),
            None => vec![String::new(); formats.len()],
        },
        None => formats
            .iter()
            .map(|f| {
                f.get("url")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            })
            .collect(),
    };
    let pot = po_token();
    urls.into_iter().map(|u| with_po_token(u, &pot)).collect()
}

fn with_po_token(mut url: String, pot: &str) -> String {
    if !url.is_empty() && !pot.is_empty() && !url.contains("?pot=") && !url.contains("&pot=") {
        let enc: String = url::form_urlencoded::byte_serialize(pot.as_bytes()).collect();
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str("pot=");
        url.push_str(&enc);
    }
    url
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::embedded_rules;

    #[test]
    fn clientes_das_regras_e_pedido() {
        let all = Client::from_rules(embedded_rules());
        assert!(all[0].depends_on_visitor && !all[0].ciphered);
        assert!(
            all.iter().any(|c| c.ciphered),
            "precisa haver reserva com decifrador"
        );
        assert!(all
            .iter()
            .all(|c| !c.version.is_empty() && !c.user_agent.is_empty()));
        let p: Value = serde_json::from_str(&all[0].payload("abc", "vis", None)).unwrap();
        assert_eq!(p["context"]["client"]["visitorData"], "vis");
        assert!(p.get("playbackContext").is_none());
        assert!(Client::from_rules(&Value::Null).is_empty());
    }

    #[test]
    fn kids_client_comes_before_two_refusals_end_the_search() {
        let all = Client::from_rules(embedded_rules());
        let kids = all.iter().position(|c| c.kids_only).unwrap();
        assert!(
            kids > 0,
            "ordinary videos must not pay for a useless request"
        );
        assert!(kids < 2, "two votes end the search before reaching it");
        assert_eq!(all.iter().filter(|c| c.kids_only).count(), 1);
        assert!(!all[kids].id.is_empty() && !all[kids].ciphered);
    }

    #[test]
    fn po_token_entra_uma_vez_so() {
        assert_eq!(
            with_po_token("https://m/v?a=1".into(), "x="),
            "https://m/v?a=1&pot=x%3D"
        );
        assert_eq!(
            with_po_token("https://m/v?pot=1".into(), "x"),
            "https://m/v?pot=1"
        );
        assert_eq!(with_po_token(String::new(), "x"), "");
    }
}
