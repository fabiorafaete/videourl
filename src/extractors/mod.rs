pub mod common;
pub mod instagram;
pub mod kwai;
pub mod others;
pub mod tiktok;
pub mod youtube;

use serde_json::Value;
use url::Url;

use crate::cache::{get_cached, put_cached, remove_cached};
use crate::config::get_rules;
use crate::delivery;
use crate::http_client::try_silent_rules_update;
use crate::types::{ErrorCode, ExtractResult};

use common::host_matches;

pub fn normalize_url(raw_url: &str) -> String {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let Ok(mut u) = Url::parse(trimmed) else {
        return String::new();
    };
    if !matches!(u.scheme(), "http" | "https") || u.host_str().unwrap_or("").is_empty() {
        return String::new();
    }
    let pairs: Vec<(String, String)> = u
        .query_pairs()
        .filter(|(k, _)| {
            !k.starts_with("utm_")
                && !matches!(
                    k.as_ref(),
                    "fbclid" | "gclid" | "igshid" | "si" | "feature" | "pp" | "_r"
                )
        })
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    if pairs.is_empty() {
        u.set_query(None);
    } else {
        let mut ser = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in pairs {
            ser.append_pair(&k, &v);
        }
        let q = ser.finish();
        u.set_query(Some(&q));
    }
    u.to_string()
}

/// Cache key for the item: normalized URL without retry query parameters (`ytl_alt` / `ytl_retry`).
/// The second tuple element indicates whether this request is a retry attempt.
pub fn cache_key(norm: &str) -> (String, bool) {
    let Ok(mut u) = Url::parse(norm) else {
        return (norm.to_string(), false);
    };
    let is_retry_key = |k: &str| matches!(k, "ytl_alt" | "ytl_retry");
    if !u.query_pairs().any(|(k, _)| is_retry_key(&k)) {
        return (norm.to_string(), false);
    }
    let kept: Vec<(String, String)> = u
        .query_pairs()
        .filter(|(k, _)| !is_retry_key(k))
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    u.set_query(None);
    if !kept.is_empty() {
        u.query_pairs_mut().extend_pairs(kept);
    }
    (u.to_string(), true)
}

fn dispatch_platform(u: &Url, clean_u: &str, cfg: &Value) -> ExtractResult {
    if host_matches(u, &["youtube.com", "youtu.be", "youtube-nocookie.com"]) {
        youtube::extract_youtube(clean_u, cfg)
    } else if host_matches(u, &["tiktok.com"]) {
        tiktok::extract_tiktok(clean_u, cfg)
    } else if host_matches(u, &["instagram.com", "instagr.am"]) {
        instagram::extract_instagram(clean_u, cfg)
    } else if host_matches(u, &["kwai.com", "kuaishou.com", "kw.ai"]) {
        kwai::extract_kwai(clean_u, cfg)
    } else if host_matches(
        u,
        &[
            "twitter.com",
            "x.com",
            "t.co",
            "fxtwitter.com",
            "vxtwitter.com",
        ],
    ) {
        others::extract_twitter(clean_u, cfg)
    } else if host_matches(u, &["facebook.com", "fb.watch", "fb.com"]) {
        others::extract_facebook(clean_u, cfg)
    } else if host_matches(u, &["reddit.com", "redd.it"]) {
        others::extract_reddit(clean_u, cfg)
    } else if host_matches(u, &["pinterest.com", "pin.it"]) {
        others::extract_pinterest(clean_u, cfg)
    } else if host_matches(u, &["vimeo.com"]) {
        others::extract_vimeo(clean_u, cfg)
    } else if host_matches(u, &["dailymotion.com", "dai.ly"]) {
        others::extract_dailymotion(clean_u, cfg)
    } else if host_matches(u, &["twitch.tv"]) {
        others::extract_twitch_clip(clean_u, cfg)
    } else {
        others::extract_generic(clean_u, cfg)
    }
}

/// Extracts and returns only verified playable media URLs.
/// Transient stream refusals are retried once.
fn extract_playable(u: &Url, clean_u: &str, cfg: &Value) -> ExtractResult {
    let run = || {
        let res = dispatch_platform(u, clean_u, cfg);
        if res.platform == "YouTube" {
            res
        } else {
            delivery::finalize(res, cfg)
        }
    };
    let first = run();
    if first.platform != "YouTube" && first.error_detail == delivery::REFUSED {
        return run();
    }
    first
}

pub fn extract_video_with_rules(raw_url: &str) -> ExtractResult {
    let norm = normalize_url(raw_url);
    if norm.is_empty() {
        return ExtractResult::err(
            ErrorCode::InvalidUrl,
            "empty, malformed, or unsupported URL scheme",
            "",
            "",
            0,
            0,
            0,
            "",
        );
    }
    let Ok(u) = Url::parse(&norm) else {
        return ExtractResult::err(ErrorCode::InvalidUrl, "malformed URL", "", "", 0, 0, 0, "");
    };

    // Retry means the cached URL failed playback: evict it and extract a fresh one.
    let (key, is_retry) = cache_key(&norm);
    if is_retry {
        remove_cached(&key);
    } else if let Some(hit) = get_cached(&key) {
        return hit;
    }

    let cfg = get_rules();
    let mut res = extract_playable(&u, &norm, &cfg);

    if !res.ok && !res.code().is_network_or_rate() {
        if try_silent_rules_update(&cfg, true) {
            let new_cfg = get_rules();
            res = extract_playable(&u, &norm, &new_cfg);
            res.rules_updated = true;
        }
    }

    if res.ok {
        let max_e = cfg
            .get("cache_max_entries")
            .and_then(|v| v.as_u64())
            .unwrap_or(100) as usize;
        let ttl = cfg
            .get("cache_ttl_sec")
            .and_then(|v| v.as_i64())
            .unwrap_or(900);
        let jit = cfg
            .get("cache_jitter_sec")
            .and_then(|v| v.as_i64())
            .unwrap_or(120);
        put_cached(&key, &res, max_e, ttl, jit);
    }

    res
}
