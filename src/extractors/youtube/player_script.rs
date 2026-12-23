//! Obtém o script do player atual e guarda em memória o decifrador preparado a partir dele.

use once_cell::sync::Lazy;
use serde_json::Value;
use std::sync::{Arc, Mutex};

use super::cipher::Cipher;
use crate::config::{ep, now_epoch_f64, ua};
use crate::extractors::common::common_hdrs;
use crate::http_client::http_request;

const MAX_SCRIPT_BYTES: usize = 8 * 1024 * 1024;
/// Por quanto tempo o endereço do player atual vale sem nova consulta.
const CURRENT_TTL_SEC: f64 = 6.0 * 3600.0;

#[derive(Default)]
struct Cache {
    current_url: String,
    checked_at: f64,
    loaded: Option<(String, Arc<Cipher>)>,
}

static CACHE: Lazy<Mutex<Cache>> = Lazy::new(|| Mutex::new(Cache::default()));

fn cache() -> std::sync::MutexGuard<'static, Cache> {
    CACHE.lock().unwrap_or_else(|e| e.into_inner())
}

fn get_text(url: &str, cfg: &Value, max: usize) -> Option<String> {
    let r = http_request(
        "GET",
        url,
        cfg,
        "",
        &ua(cfg, "desktop"),
        &common_hdrs(cfg, "", &[]),
        false,
        true,
        max,
    );
    (r.ok && r.status == 200).then_some(r.body)
}

/// Versão do player citada num texto do YouTube (`/s/player/<versão>/`, com ou sem escapes).
fn player_version(text: &str) -> Option<String> {
    text.split("player").skip(1).find_map(|rest| {
        let id: String = rest
            .trim_start_matches(['\\', '/'])
            .chars()
            .take_while(char::is_ascii_hexdigit)
            .collect();
        (id.len() == 8).then_some(id)
    })
}

/// Decifrador do player em uso hoje pelo YouTube.
pub fn current(cfg: &Value) -> Option<Arc<Cipher>> {
    let now = now_epoch_f64();
    let known = {
        let c = cache();
        (now - c.checked_at < CURRENT_TTL_SEC).then(|| c.current_url.clone())
    };
    let url = match known.filter(|u| !u.is_empty()) {
        Some(u) => u,
        None => {
            let version = player_version(&get_text(&ep(cfg, "yt_iframe_api"), cfg, 0)?)?;
            let u = ep(cfg, "yt_player_js").replace("%s", &version);
            let mut c = cache();
            c.current_url = u.clone();
            c.checked_at = now;
            u
        }
    };
    by_url(&url, cfg)
}

/// Decifrador de um player específico (ex.: o citado numa página).
pub fn by_url(url: &str, cfg: &Value) -> Option<Arc<Cipher>> {
    if url.is_empty() {
        return None;
    }
    if let Some((u, c)) = &cache().loaded {
        if u == url {
            return Some(c.clone());
        }
    }
    let cipher = Arc::new(Cipher::from_player_js(&get_text(
        url,
        cfg,
        MAX_SCRIPT_BYTES,
    )?)?);
    cache().loaded = Some((url.to_string(), cipher.clone()));
    Some(cipher)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acha_a_versao_do_player() {
        let js =
            r"var scriptUrl = 'https:\/\/www.youtube.com\/s\/player\/e03ac44d\/www-widgetapi.js';";
        assert_eq!(player_version(js).as_deref(), Some("e03ac44d"));
        assert_eq!(player_version("player sem versão /player/xyz/"), None);
    }
}
