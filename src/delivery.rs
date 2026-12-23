//! Última etapa das plataformas em geral: só entrega um endereço que abre, trocando o recusado
//! por um dos reservas. (O YouTube confere durante a escolha do cliente.)

use serde_json::Value;

use crate::config::ua;
use crate::http_client::get_custom_ua;
use crate::media_check::{check, Verdict};
use crate::types::{ErrorCode, ExtractResult};

pub const REFUSED: &str = "media url refused by server";
const MAX_RESERVES: usize = 3;

pub fn finalize(mut res: ExtractResult, cfg: &Value) -> ExtractResult {
    // Link direto é escolha de quem chamou: segue como veio.
    if !res.ok || res.source_used == "direct_media" {
        return res;
    }
    add_media_headers(&mut res, cfg);

    let mut candidates = vec![res.url_video.clone()];
    candidates.extend(res.fallback_urls.iter().take(MAX_RESERVES).cloned());
    let mut refused = Vec::new();
    for url in &candidates {
        let is_manifest = url.contains(".m3u8");
        match check(url, &res.headers, is_manifest, cfg) {
            Verdict::Playable => {
                res.fallback_urls
                    .retain(|u| u != url && !refused.contains(u));
                if *url != res.url_video {
                    if is_manifest {
                        res.format = "hls".into();
                    }
                    res.url_video = url.clone();
                }
                return res;
            }
            Verdict::Refused => refused.push(url.clone()),
            Verdict::NoAnswer => {}
        }
    }
    // Só reprova quando todos foram recusados; sem resposta, o player decide.
    if refused.len() == candidates.len() {
        return ExtractResult::err(
            ErrorCode::HttpForbidden,
            REFUSED,
            &res.platform,
            &res.source_used,
            403,
            0,
            0,
            &res.title,
        );
    }
    if let Some(alive) = candidates.iter().find(|u| !refused.contains(u)) {
        res.url_video = alive.clone();
    }
    res.fallback_urls
        .retain(|u| !refused.contains(u) && *u != res.url_video);
    res
}

/// Cabeçalhos que o servidor de mídia da plataforma exige, mais o User-Agent da conferência
/// (o player precisa pedir do mesmo jeito que foi conferido).
fn add_media_headers(res: &mut ExtractResult, cfg: &Value) {
    let by_platform = cfg
        .get("media_headers")
        .and_then(|m| m.get(&res.platform))
        .and_then(Value::as_object);
    for (k, v) in by_platform.into_iter().flatten() {
        if let Some(v) = v.as_str() {
            res.headers
                .entry(k.clone())
                .or_insert_with(|| v.to_string());
        }
    }
    let custom = get_custom_ua();
    let agent = if custom.is_empty() {
        ua(cfg, "desktop")
    } else {
        custom
    };
    res.headers.entry("User-Agent".into()).or_insert(agent);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extractors::common::ok_simple;
    use crate::media_check::tests::media_server;
    use serde_json::json;

    fn result(main: String, reserves: Vec<String>) -> ExtractResult {
        let mut r = ok_simple("Site", "site:x", main, "mp4", "T".into());
        r.fallback_urls = reserves;
        r
    }

    #[test]
    fn endereco_recusado_da_lugar_ao_reserva() {
        let (bad, good) = (
            media_server("403 Forbidden"),
            media_server("206 Partial Content"),
        );
        let cfg = json!({"media_headers": {"Site": {"Referer": "https://site/"}}});
        let r = finalize(result(bad.clone(), vec![bad, good.clone()]), &cfg);
        assert!(r.ok && r.url_video == good && r.fallback_urls.is_empty());
        assert_eq!(r.headers["Referer"], "https://site/");
        assert!(r.headers.contains_key("User-Agent"));
    }

    #[test]
    fn todos_recusados_nao_viram_sucesso() {
        let r = finalize(result(media_server("403 Forbidden"), vec![]), &Value::Null);
        assert!(!r.ok && r.code() == ErrorCode::HttpForbidden && r.error_detail == REFUSED);
    }

    #[test]
    fn link_direto_nao_e_alterado() {
        let mut r = result("http://127.0.0.1:1/a.mp4".into(), vec![]);
        r.source_used = "direct_media".into();
        let out = finalize(r, &Value::Null);
        assert!(out.ok && out.headers.is_empty());
    }
}
