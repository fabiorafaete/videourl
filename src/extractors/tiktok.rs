use serde_json::Value;
use std::collections::HashMap;

use crate::config::ua;
use crate::http_client::{clear_domain_cookies, get_domain_cookie_header, http_request};
use crate::site_rules::{find, pick, strings};
use crate::types::{get_max_height, score_resolution, ErrorCode, ExtractResult};

use super::common::{
    classify_http_fail, clean_url, common_hdrs, extract_js_assign_json, extract_script_by_id,
    parse_json_fast_or_js,
};

fn pick_tiktok(item: Option<&Value>, source: &str, cfg: &Value) -> Option<ExtractResult> {
    let item = item.filter(|v| v.is_object())?;
    let field = |node, key: &str| pick(node, cfg, "tiktok", key);
    let title = field(item, "title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let music_url = clean_url(
        field(item, "music_url")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
    );
    if field(item, "photo_post").is_some()
        && !field(item, "video").map(|v| v.is_object()).unwrap_or(false)
    {
        if music_url.starts_with("http") {
            return Some(ExtractResult::ok(
                "TikTok",
                source,
                music_url.clone(),
                music_url,
                true,
                "mp3",
                title,
                0,
                HashMap::new(),
                Vec::new(),
            ));
        }
        return Some(ExtractResult::err(
            ErrorCode::NoMediaFound,
            "photo carousel without video",
            "TikTok",
            source,
            200,
            0,
            0,
            &title,
        ));
    }

    let v = field(item, "video").filter(|v| v.is_object())?;
    let dur = field(v, "duration").and_then(|d| d.as_i64()).unwrap_or(0);
    let max_h = get_max_height();

    let mut best_h264 = String::new();
    let mut best_other = String::new();
    let mut best_h264_score = -1_000_000i32;
    let mut best_other_score = -1_000_000i32;
    let mut h264_mirrors = Vec::new();
    let mut other_mirrors = Vec::new();

    if let Some(arr) = field(v, "renditions").and_then(|b| b.as_array()) {
        for b in arr {
            let Some(ul) = field(b, "rendition_urls").and_then(|u| u.as_array()) else {
                continue;
            };
            if ul.is_empty() {
                continue;
            }
            let u = clean_url(ul[0].as_str().unwrap_or(""));
            if !u.starts_with("http") {
                continue;
            }
            let w = field(b, "rendition_width")
                .and_then(|x| x.as_i64())
                .unwrap_or(0) as i32;
            let h = field(b, "rendition_height")
                .and_then(|x| x.as_i64())
                .unwrap_or(0) as i32;
            let score = score_resolution(w.min(h), max_h);
            let all_mirrors: Vec<String> = ul
                .iter()
                .filter_map(|x| x.as_str())
                .map(clean_url)
                .filter(|m| m.starts_with("http"))
                .collect();
            let codec = field(b, "rendition_codec")
                .and_then(|c| c.as_str())
                .unwrap_or("")
                .to_lowercase();
            if codec == "h264" {
                if score > best_h264_score {
                    best_h264_score = score;
                    best_h264 = u;
                    h264_mirrors = all_mirrors;
                }
            } else if score > best_other_score {
                best_other_score = score;
                best_other = u;
                other_mirrors = all_mirrors;
            }
        }
    }

    let mut chosen = if !best_h264.is_empty() {
        best_h264.clone()
    } else {
        best_other
    };
    let mirrors = if !best_h264.is_empty() {
        h264_mirrors
    } else {
        other_mirrors
    };
    if chosen.is_empty() {
        chosen = clean_url(field(v, "play_url").and_then(|p| p.as_str()).unwrap_or(""));
    }
    if !chosen.starts_with("http") {
        return None;
    }

    let mut fallbacks = Vec::new();
    for m in mirrors {
        if m != chosen && !fallbacks.contains(&m) {
            fallbacks.push(m);
        }
    }

    let mut hdrs = HashMap::new();
    hdrs.insert("Referer".into(), "https://www.tiktok.com/".into());
    let ck = get_domain_cookie_header("www.tiktok.com");
    if !ck.is_empty() {
        hdrs.insert("Cookie".into(), ck);
    }

    Some(ExtractResult::ok(
        "TikTok", source, chosen, music_url, true, "mp4", title, dur, hdrs, fallbacks,
    ))
}

fn parse_tiktok_html(body: &str, ua_key: &str, cfg: &Value) -> Option<ExtractResult> {
    let from = |node: &Value, how: &str| {
        let source = format!("tiktok:{}_{}", how, ua_key);
        strings(cfg, "tiktok", "item")
            .iter()
            .find_map(|path| pick_tiktok(find(node, path), &source, cfg))
    };
    for id in strings(cfg, "tiktok", "script_ids") {
        let raw = extract_script_by_id(body, &format!("id=\"{}\"", id));
        if let Some(res) = parse_json_fast_or_js(raw).and_then(|node| from(&node, "rehydration")) {
            return Some(res);
        }
    }
    let node = extract_js_assign_json(body, &strings(cfg, "tiktok", "js_vars"))?;
    from(&node, "js")
}

pub fn extract_tiktok(raw_url: &str, cfg: &Value) -> ExtractResult {
    let mut target = raw_url.to_string();
    let mut last_err = ExtractResult::err(
        ErrorCode::ParseFailed,
        "video data not found in TikTok HTML",
        "TikTok",
        "tiktok",
        0,
        0,
        0,
        "",
    );
    let mut cleared_once = false;

    for ua_key in strings(cfg, "tiktok", "user_agents") {
        let source = format!("tiktok:rehydration_{}", ua_key);
        let mut r = http_request(
            "GET",
            &target,
            cfg,
            "",
            &ua(cfg, ua_key),
            &common_hdrs(cfg, "tiktok", &[]),
            true,
            true,
            0,
        );
        if (r.status == 403 || (r.ok && r.body.is_empty())) && !cleared_once {
            cleared_once = true;
            clear_domain_cookies("tiktok.com");
            r = http_request(
                "GET",
                &target,
                cfg,
                "",
                &ua(cfg, ua_key),
                &common_hdrs(cfg, "tiktok", &[]),
                true,
                true,
                0,
            );
        }
        if !r.ok || r.status == 429 {
            return classify_http_fail(&r, "TikTok", &source);
        }
        if !r.final_url.is_empty() {
            target = r.final_url.clone();
        }
        if matches!(r.status, 404 | 410) {
            return classify_http_fail(&r, "TikTok", &source);
        }
        if r.status == 200 {
            if let Some(res) = parse_tiktok_html(&r.body, ua_key, cfg) {
                return res;
            }
            if r.body.to_lowercase().contains("captcha") {
                last_err = ExtractResult::err(
                    ErrorCode::CaptchaRequired,
                    "TikTok CAPTCHA challenge",
                    "TikTok",
                    &source,
                    200,
                    0,
                    0,
                    "",
                );
                continue;
            }
        } else if r.status == 403 {
            last_err = classify_http_fail(&r, "TikTok", &source);
        }
    }

    if let Some(v_pos) = target.find("/video/") {
        let vid: String = target[v_pos + 7..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if !vid.is_empty() {
            let emb = http_request(
                "GET",
                &format!("https://www.tiktok.com/embed/v2/{}", vid),
                cfg,
                "",
                &ua(cfg, "desktop"),
                &common_hdrs(cfg, "tiktok", &[]),
                true,
                true,
                0,
            );
            if emb.ok && emb.status == 200 {
                if let Some(res) = parse_tiktok_html(&emb.body, "embed_v2", cfg) {
                    return res;
                }
            }
        }
    }

    last_err
}
