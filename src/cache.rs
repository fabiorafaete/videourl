use once_cell::sync::Lazy;
use rand::Rng;
use std::sync::Mutex;

use crate::config::now_epoch_f64;
use crate::types::ExtractResult;

struct CacheEntry {
    key: String,
    res: ExtractResult,
    expires_at: f64,
}

static CACHE: Lazy<Mutex<Vec<CacheEntry>>> = Lazy::new(|| Mutex::new(Vec::new()));

pub fn get_cached(norm_url: &str) -> Option<ExtractResult> {
    let now = now_epoch_f64();
    let mut entries = CACHE.lock().ok()?;
    entries.retain(|e| e.expires_at > now);
    if let Some(pos) = entries.iter().position(|e| e.key == norm_url) {
        let hit = entries.remove(pos);
        let res = hit.res.clone();
        entries.push(hit); // MRU tail
        return Some(res);
    }
    None
}

fn extract_url_expire(u: &str) -> f64 {
    for key in ["?expire=", "&expire="] {
        if let Some(idx) = u.find(key) {
            let rest = &u[idx + key.len()..];
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty() {
                if let Ok(ts) = digits.parse::<f64>() {
                    if ts > 1_000_000_000.0 {
                        return ts;
                    }
                }
            }
        }
    }
    0.0
}

pub fn put_cached(
    norm_url: &str,
    res: &ExtractResult,
    max_entries: usize,
    ttl_sec: i64,
    jitter_sec: i64,
) {
    if !res.ok || norm_url.is_empty() || res.url_video.is_empty() {
        return;
    }
    let now = now_epoch_f64();
    let jit = if jitter_sec > 0 {
        rand::thread_rng().gen_range(-jitter_sec..=jitter_sec) as f64
    } else {
        0.0
    };
    let mut exp = now + (ttl_sec as f64 + jit).max(60.0);
    for u in [&res.url_video, &res.url_audio] {
        if !u.is_empty() {
            let uexp = extract_url_expire(u);
            if uexp > 0.0 {
                let safe = uexp - 60.0;
                if safe <= now {
                    return;
                }
                exp = exp.min(safe);
            }
        }
    }

    if let Ok(mut entries) = CACHE.lock() {
        entries.retain(|e| e.expires_at > now && e.key != norm_url);
        let cap = max_entries.max(1);
        while entries.len() >= cap {
            entries.remove(0);
        }
        entries.push(CacheEntry {
            key: norm_url.to_string(),
            res: res.clone(),
            expires_at: exp,
        });
    }
}

pub fn remove_cached(norm_url: &str) {
    if let Ok(mut entries) = CACHE.lock() {
        entries.retain(|e| e.key != norm_url);
    }
}

pub fn clear_cache() {
    if let Ok(mut entries) = CACHE.lock() {
        entries.clear();
    }
}
