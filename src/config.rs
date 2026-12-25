use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;
use std::time::{SystemTime, UNIX_EPOCH};

pub const EMBEDDED_RULES_RAW: &str = include_str!("../config/rules.json");

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RulesMeta {
    pub last_check: f64,
    pub etag: String,
    pub last_fail_check: f64,
}

struct ConfigState {
    custom_dir: String,
    active_raw: String,
    active_ver: String,
    active_val: Value,
    meta: RulesMeta,
    boot_loaded: bool,
}

static EMBEDDED: Lazy<Value> =
    Lazy::new(|| serde_json::from_str(EMBEDDED_RULES_RAW).unwrap_or(Value::Null));

/// Regras que vêm dentro da DLL; completam o que faltar nas ativas.
pub fn embedded_rules() -> &'static Value {
    &EMBEDDED
}

static CFG_STATE: Lazy<RwLock<ConfigState>> = Lazy::new(|| {
    let val: Value = serde_json::from_str(EMBEDDED_RULES_RAW).unwrap_or(Value::Null);
    let ver = val
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("1.0.0")
        .to_string();
    RwLock::new(ConfigState {
        custom_dir: String::new(),
        active_raw: EMBEDDED_RULES_RAW.to_string(),
        active_ver: ver,
        active_val: val,
        meta: RulesMeta::default(),
        boot_loaded: false,
    })
});

pub fn now_epoch_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn compare_semver(a: &str, b: &str) -> i32 {
    let pa: Vec<i32> = a
        .trim()
        .split('.')
        .map(|s| s.parse::<i32>().unwrap_or(0))
        .collect();
    let pb: Vec<i32> = b
        .trim()
        .split('.')
        .map(|s| s.parse::<i32>().unwrap_or(0))
        .collect();
    let n = pa.len().max(pb.len());
    for i in 0..n {
        let va = *pa.get(i).unwrap_or(&0);
        let vb = *pb.get(i).unwrap_or(&0);
        if va < vb {
            return -1;
        }
        if va > vb {
            return 1;
        }
    }
    0
}

fn default_config_dir() -> PathBuf {
    if let Ok(lad) = std::env::var("LOCALAPPDATA") {
        if !lad.is_empty() {
            return PathBuf::from(lad).join("VideoUrlRust");
        }
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("VideoUrlRust")
}

pub fn get_config_dir() -> PathBuf {
    if let Ok(g) = CFG_STATE.read() {
        if !g.custom_dir.is_empty() {
            return PathBuf::from(&g.custom_dir);
        }
    }
    default_config_dir()
}

pub fn set_config_path(dir_path: &str) {
    if let Ok(mut g) = CFG_STATE.write() {
        g.custom_dir = dir_path.trim().to_string();
        g.boot_loaded = false;
    }
}

pub fn ensure_boot_loaded() {
    {
        if let Ok(g) = CFG_STATE.read() {
            if g.boot_loaded {
                return;
            }
        }
    }
    if let Ok(mut g) = CFG_STATE.write() {
        if g.boot_loaded {
            return;
        }
        g.boot_loaded = true;

        let emb_val: Value = serde_json::from_str(EMBEDDED_RULES_RAW).unwrap_or(Value::Null);
        let emb_ver = emb_val
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or("1.0.0")
            .to_string();

        g.active_raw = EMBEDDED_RULES_RAW.to_string();
        g.active_ver = emb_ver.clone();
        g.active_val = emb_val;
        g.meta = RulesMeta::default(); // may belong to a previous directory
        let mut has_cached_rules = false;

        let dir = if !g.custom_dir.is_empty() {
            PathBuf::from(&g.custom_dir)
        } else {
            default_config_dir()
        };
        let cached_file = dir.join("rules.json");
        let meta_file = dir.join("rules_meta.json");

        if let Ok(raw) = fs::read_to_string(&cached_file) {
            if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                if crate::rules_guard::validate(&val).is_ok() {
                    has_cached_rules = true;
                    let cver = val
                        .get("version")
                        .and_then(|v| v.as_str())
                        .unwrap_or("0.0.0");
                    if compare_semver(cver, &emb_ver) >= 0 {
                        g.active_raw = raw;
                        g.active_ver = cver.to_string();
                        g.active_val = val;
                    }
                }
            }
        }

        if let Ok(mraw) = fs::read_to_string(&meta_file) {
            if let Ok(m) = serde_json::from_str::<RulesMeta>(&mraw) {
                g.meta = usable_meta(m, has_cached_rules);
            }
        }
    }
}

pub fn get_rules() -> Value {
    ensure_boot_loaded();
    CFG_STATE
        .read()
        .map(|g| g.active_val.clone())
        .unwrap_or(Value::Null)
}

pub fn get_rules_version() -> String {
    ensure_boot_loaded();
    CFG_STATE
        .read()
        .map(|g| g.active_ver.clone())
        .unwrap_or_else(|_| "0.0.0".to_string())
}

pub fn get_update_url(cfg: &Value) -> String {
    cfg.get("rules_update_url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

pub fn get_meta_snapshot() -> RulesMeta {
    ensure_boot_loaded();
    CFG_STATE.read().map(|g| g.meta.clone()).unwrap_or_default()
}

/// Best effort: the files are caches, so a failed write only costs a new download.
pub(crate) fn write_atomic(path: &Path, content: &str) {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    // One temporary file per write: two threads sharing it would publish mixed content.
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("{}-{seq}.tmp", std::process::id()));
    if fs::write(&tmp, content).is_err() || fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(&tmp);
    }
}

/// The ETag and the check time describe the `rules.json` next to them. Without that file the
/// server would answer 304 forever and the embedded rules would never be updated.
fn usable_meta(saved: RulesMeta, has_cached_rules: bool) -> RulesMeta {
    if has_cached_rules {
        saved
    } else {
        RulesMeta {
            last_fail_check: saved.last_fail_check,
            ..Default::default()
        }
    }
}

pub fn save_rules_meta(last_check: f64, etag: &str, last_fail_check: f64) {
    ensure_boot_loaded();
    let (meta_json, meta_file) = {
        let mut g = match CFG_STATE.write() {
            Ok(g) => g,
            Err(_) => return,
        };
        if last_check > 0.0 {
            g.meta.last_check = last_check;
        }
        if !etag.is_empty() {
            g.meta.etag = etag.to_string();
        }
        if last_fail_check > 0.0 {
            g.meta.last_fail_check = last_fail_check;
        }
        let dir = if !g.custom_dir.is_empty() {
            PathBuf::from(&g.custom_dir)
        } else {
            default_config_dir()
        };
        (
            serde_json::to_string(&g.meta).unwrap_or_default(),
            dir.join("rules_meta.json"),
        )
    };
    if !meta_json.is_empty() {
        write_atomic(&meta_file, &meta_json);
    }
}

pub fn update_rules_from_json(raw: &str, persist: bool, new_etag: &str) -> bool {
    ensure_boot_loaded();
    let mut val = match serde_json::from_str::<Value>(raw) {
        Ok(v) if v.is_object() => v,
        _ => return false,
    };
    let new_ver = match val.get("version").and_then(|v| v.as_str()) {
        Some(v) if !v.is_empty() => v.to_string(),
        _ => return false,
    };

    let mut raw = raw.to_string();
    if persist {
        // Veio da internet: confere, e a origem das próximas atualizações continua a mesma.
        if crate::rules_guard::validate(&val).is_err() {
            return false;
        }
        val["rules_update_url"] = get_update_url(&get_rules()).into();
        raw = val.to_string();
    }

    let persist_path = {
        let mut g = match CFG_STATE.write() {
            Ok(g) => g,
            Err(_) => return false,
        };
        if persist && compare_semver(&new_ver, &g.active_ver) <= 0 {
            return false;
        }
        g.active_raw = raw.clone();
        g.active_ver = new_ver;
        g.active_val = val;
        if !new_etag.is_empty() {
            g.meta.etag = new_etag.to_string();
        }
        g.meta.last_check = now_epoch_f64();
        if persist {
            let dir = if !g.custom_dir.is_empty() {
                PathBuf::from(&g.custom_dir)
            } else {
                default_config_dir()
            };
            Some((
                dir.join("rules.json"),
                g.meta.clone(),
                dir.join("rules_meta.json"),
            ))
        } else {
            None
        }
    };

    if let Some((rfile, meta, mfile)) = persist_path {
        write_atomic(&rfile, &raw);
        if let Ok(ms) = serde_json::to_string(&meta) {
            write_atomic(&mfile, &ms);
        }
    }
    true
}

/// Texto de uma seção das regras; se faltar, vale o embutido na DLL.
fn section_text(cfg: &Value, section: &str, key: &str) -> String {
    [cfg, embedded_rules()]
        .iter()
        .find_map(|root| {
            root.get(section)?
                .get(key)?
                .as_str()
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("")
        .to_string()
}

pub fn ua(cfg: &Value, key: &str) -> String {
    let found = section_text(cfg, "user_agents", key);
    if found.is_empty() {
        section_text(cfg, "user_agents", "desktop")
    } else {
        found
    }
}

pub fn ep(cfg: &Value, key: &str) -> String {
    section_text(cfg, "api_endpoints", key)
}

pub fn cv(cfg: &Value, key: &str) -> String {
    section_text(cfg, "client_versions", key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn etag_is_dropped_without_the_rules_it_describes() {
        let saved = RulesMeta {
            last_check: 5.0,
            etag: "\"abc\"".into(),
            last_fail_check: 7.0,
        };
        assert_eq!(usable_meta(saved.clone(), true).etag, "\"abc\"");
        let m = usable_meta(saved, false);
        assert!(m.etag.is_empty() && m.last_check == 0.0);
        assert_eq!(m.last_fail_check, 7.0);
    }

    #[test]
    fn concurrent_writes_never_publish_mixed_content() {
        let dir = std::env::temp_dir().join(format!("videourl-atomic-{}", std::process::id()));
        let file = dir.join("x.json");
        std::thread::scope(|s| {
            for c in ["a", "b", "c", "d"] {
                let file = &file;
                s.spawn(move || {
                    for _ in 0..20 {
                        write_atomic(file, &c.repeat(50_000));
                    }
                });
            }
        });
        let got = fs::read_to_string(&file).unwrap();
        let left = fs::read_dir(&dir).unwrap().count();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(got.len(), 50_000);
        assert!(got.bytes().all(|b| b == got.as_bytes()[0]));
        assert_eq!(left, 1, "temporary files left behind");
    }
}
