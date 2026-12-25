//! Obtém o script do player atual e guarda em memória o decifrador preparado a partir dele.

use once_cell::sync::Lazy;
use serde_json::Value;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::cipher::Cipher;
use crate::config::{ep, get_config_dir, now_epoch_f64, ua, write_atomic};
use crate::extractors::common::common_hdrs;
use crate::http_client::http_request;

const MAX_SCRIPT_BYTES: usize = 8 * 1024 * 1024;
/// Por quanto tempo o endereço do player atual vale sem nova consulta.
const CURRENT_TTL_SEC: f64 = 6.0 * 3600.0;

const OLD_PLAYER_AGE: Duration = Duration::from_secs(7 * 24 * 3600);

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

/// Fallback player variant when YouTube's ES6 bundle fails to download or parse.
fn alternate_player_url(url: &str) -> Option<String> {
    url.contains("/player_es6.vflset/")
        .then(|| url.replacen("/player_es6.vflset/", "/player_ias.vflset/", 1))
}

fn load_cipher(url: &str, cfg: &Value) -> Option<Cipher> {
    let body = get_text(url, cfg, MAX_SCRIPT_BYTES)?;
    Cipher::from_player_js(&body)
}

fn cache_path(player_id: &str) -> std::path::PathBuf {
    get_config_dir().join(format!("player_{player_id}.json"))
}

fn read_disk_cache(player_id: &str) -> Option<Cipher> {
    let raw = std::fs::read_to_string(cache_path(player_id)).ok()?;
    Cipher::from_cached_json(&raw)
}

fn save_disk_cache(player_id: &str, cipher: &Cipher) {
    if let Some(json) = cipher.to_cached_json() {
        let path = cache_path(player_id);
        write_atomic(&path, &json);
        remove_old_players(&path, OLD_PLAYER_AGE);
    }
}

/// YouTube changes players every few days and each file has megabytes: without this the
/// directory would grow forever. Only touches `player_<8 hex digits>.json`.
fn remove_old_players(keep: &Path, max_age: Duration) {
    let Some(entries) = keep.parent().and_then(|d| std::fs::read_dir(d).ok()) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let is_player = name
            .to_str()
            .and_then(|n| n.strip_prefix("player_")?.strip_suffix(".json"))
            .is_some_and(|id| id.len() == 8 && id.bytes().all(|b| b.is_ascii_hexdigit()));
        let is_old = entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|age| age >= max_age));
        if is_player && is_old && entry.path() != keep {
            let _ = std::fs::remove_file(entry.path());
        }
    }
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
    let pid = player_version(url);
    if let Some(id) = pid.as_deref() {
        if let Some(cached) = read_disk_cache(id) {
            let cipher = Arc::new(cached);
            cache().loaded = Some((url.to_string(), cipher.clone()));
            return Some(cipher);
        }
    }
    let parsed = load_cipher(url, cfg)
        .or_else(|| alternate_player_url(url).and_then(|alt| load_cipher(&alt, cfg)))?;
    if let Some(id) = pid.as_deref() {
        save_disk_cache(id, &parsed);
    }
    let cipher = Arc::new(parsed);
    cache().loaded = Some((url.to_string(), cipher.clone()));
    Some(cipher)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_players_leave_the_disk_and_other_files_stay() {
        let dir = std::env::temp_dir().join(format!("videourl-players-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let all = [
            "player_aaaaaaaa.json",
            "player_bbbbbbbb.json",
            "player_notes.json",
            "rules.json",
        ];
        for f in all {
            std::fs::write(dir.join(f), "{}").unwrap();
        }
        let keep = dir.join(all[0]);
        remove_old_players(&keep, Duration::from_secs(3600));
        assert!(all.iter().all(|f| dir.join(f).exists()), "none is old yet");
        std::thread::sleep(Duration::from_millis(20));
        remove_old_players(&keep, Duration::ZERO);
        let left: Vec<bool> = all.iter().map(|f| dir.join(f).exists()).collect();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(left, [true, false, true, true]);
    }

    #[test]
    fn acha_a_versao_do_player() {
        let js =
            r"var scriptUrl = 'https:\/\/www.youtube.com\/s\/player\/e03ac44d\/www-widgetapi.js';";
        assert_eq!(player_version(js).as_deref(), Some("e03ac44d"));
        assert_eq!(player_version("player sem versão /player/xyz/"), None);
        assert_eq!(
            alternate_player_url(
                "https://www.youtube.com/s/player/e03ac44d/player_es6.vflset/en_US/base.js"
            )
            .as_deref(),
            Some("https://www.youtube.com/s/player/e03ac44d/player_ias.vflset/en_US/base.js")
        );
        assert_eq!(
            alternate_player_url(
                "https://www.youtube.com/s/player/e03ac44d/player_ias.vflset/en_US/base.js"
            ),
            None
        );
    }
}
