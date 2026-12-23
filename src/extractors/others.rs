use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use url::Url;

use crate::config::{cv, ep, now_epoch_f64, ua};
use crate::http_client::{get_domain_cookie_header, http_request};
use crate::types::{get_max_height, score_resolution, ErrorCode, ExtractResult};

use super::common::{
    classify_http_fail, clean_url, common_hdrs, extract_between, extract_html_video_tag,
    extract_js_assign_json, extract_meta_title, extract_og_video, ok_simple,
};

// ---------------- X / Twitter ----------------

fn extract_tweet_id(raw_url: &str) -> String {
    let Ok(u) = Url::parse(raw_url) else {
        return String::new();
    };
    let segs: Vec<&str> = u.path().trim_matches('/').split('/').collect();
    for i in 0..segs.len().saturating_sub(1) {
        if segs[i] == "status"
            && !segs[i + 1].is_empty()
            && segs[i + 1].chars().all(|c| c.is_ascii_digit())
        {
            return segs[i + 1].to_string();
        }
    }
    String::new()
}

fn fallback_fxtwitter(raw_url: &str, cfg: &Value) -> ExtractResult {
    let Ok(u) = Url::parse(raw_url) else {
        return ExtractResult::err(
            ErrorCode::InvalidUrl,
            "invalid tweet url",
            "X (Twitter)",
            "twitter:fxtwitter",
            0,
            0,
            0,
            "",
        );
    };
    let path = u.path().trim_matches('/');
    if path.is_empty() {
        return ExtractResult::err(
            ErrorCode::InvalidUrl,
            "empty tweet path",
            "X (Twitter)",
            "twitter:fxtwitter",
            0,
            0,
            0,
            "",
        );
    }
    let r = http_request(
        "GET",
        &format!("https://api.fxtwitter.com/{}", path),
        cfg,
        "",
        &ua(cfg, "desktop"),
        &common_hdrs(cfg, "", &[]),
        false,
        true,
        0,
    );
    if !r.ok || r.status != 200 {
        return classify_http_fail(&r, "X (Twitter)", "twitter:fxtwitter");
    }
    let Ok(j) = serde_json::from_str::<Value>(&r.body) else {
        return ExtractResult::err(
            ErrorCode::ParseFailed,
            "failed to parse fxtwitter json",
            "X (Twitter)",
            "twitter:fxtwitter",
            200,
            0,
            0,
            "",
        );
    };
    let tw = j.get("tweet");
    let title = tw
        .and_then(|t| t.get("text"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if let Some(v0) = tw
        .and_then(|t| t.get("media"))
        .and_then(|m| m.get("videos"))
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
    {
        let vu = clean_url(v0.get("url").and_then(|v| v.as_str()).unwrap_or(""));
        let dur = v0.get("duration").and_then(|v| v.as_i64()).unwrap_or(0);
        if vu.starts_with("http") {
            return ExtractResult::ok(
                "X (Twitter)",
                "twitter:fxtwitter",
                vu,
                String::new(),
                true,
                "mp4",
                title,
                dur,
                HashMap::new(),
                Vec::new(),
            );
        }
    }
    ExtractResult::err(
        ErrorCode::NoMediaFound,
        "tweet has no video",
        "X (Twitter)",
        "twitter:fxtwitter",
        200,
        0,
        0,
        &title,
    )
}

pub fn extract_twitter(raw_url: &str, cfg: &Value) -> ExtractResult {
    let id = extract_tweet_id(raw_url);
    if id.is_empty() {
        return ExtractResult::err(
            ErrorCode::InvalidUrl,
            "tweet id not found",
            "X (Twitter)",
            "twitter",
            0,
            0,
            0,
            "",
        );
    }
    let tpl = ep(cfg, "x_syndication");
    if !tpl.is_empty() {
        let r = http_request(
            "GET",
            &tpl.replace("%s", &id),
            cfg,
            "",
            &ua(cfg, "desktop"),
            &common_hdrs(cfg, "", &[]),
            true,
            true,
            0,
        );
        if !r.ok || r.status == 429 {
            let fb = fallback_fxtwitter(raw_url, cfg);
            return if fb.ok {
                fb
            } else {
                classify_http_fail(&r, "X (Twitter)", "twitter:syndication")
            };
        }
        if r.status == 200 {
            if let Ok(j) = serde_json::from_str::<Value>(&r.body) {
                let title = j
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if let Some(md) = j.get("mediaDetails").and_then(|v| v.as_array()) {
                    for m in md {
                        if let Some(vars) = m
                            .get("video_info")
                            .and_then(|vi| vi.get("variants"))
                            .and_then(|v| v.as_array())
                        {
                            let mut best_url = String::new();
                            let mut best_br = -1i64;
                            for v in vars {
                                if v.get("content_type").and_then(|x| x.as_str())
                                    == Some("video/mp4")
                                {
                                    let br = v.get("bitrate").and_then(|x| x.as_i64()).unwrap_or(0);
                                    let u = v.get("url").and_then(|x| x.as_str()).unwrap_or("");
                                    if u.starts_with("http") && br >= best_br {
                                        best_br = br;
                                        best_url = u.to_string();
                                    }
                                }
                            }
                            if !best_url.is_empty() {
                                return ok_simple(
                                    "X (Twitter)",
                                    "twitter:syndication",
                                    best_url,
                                    "mp4",
                                    title,
                                );
                            }
                        }
                    }
                }
                return ExtractResult::err(
                    ErrorCode::NoMediaFound,
                    "tweet has no video",
                    "X (Twitter)",
                    "twitter:syndication",
                    200,
                    0,
                    0,
                    &title,
                );
            }
        }
    }
    fallback_fxtwitter(raw_url, cfg)
}

// ---------------- Facebook ----------------

pub fn extract_facebook(raw_url: &str, cfg: &Value) -> ExtractResult {
    for ua_key in ["desktop", "bot"] {
        let source = format!("facebook:{}", ua_key);
        let r = http_request(
            "GET",
            raw_url,
            cfg,
            "",
            &ua(cfg, ua_key),
            &common_hdrs(cfg, "", &[]),
            true,
            true,
            0,
        );
        if !r.ok || r.status == 429 {
            return classify_http_fail(&r, "Facebook", &source);
        }
        if r.final_url.to_lowercase().contains("/login") {
            return ExtractResult::err(
                ErrorCode::LoginRequired,
                "Facebook login required",
                "Facebook",
                &source,
                r.status,
                0,
                0,
                "",
            );
        }
        if r.status == 200 {
            let title = extract_meta_title(&r.body);
            for key in [
                "\"playable_url_quality_hd\":\"",
                "\"playable_url\":\"",
                "\"browser_native_hd_url\":\"",
                "\"browser_native_sd_url\":\"",
            ] {
                let u = clean_url(extract_between(&r.body, key, "\""));
                if u.starts_with("http") {
                    return ok_simple("Facebook", &source, u, "mp4", title);
                }
            }
            let ogv = extract_og_video(&r.body);
            if !ogv.is_empty() {
                return ok_simple(
                    "Facebook",
                    &format!("{}:og_video", source),
                    ogv,
                    "mp4",
                    title,
                );
            }
        } else {
            return classify_http_fail(&r, "Facebook", &source);
        }
    }
    ExtractResult::err(
        ErrorCode::ParseFailed,
        "video stream not found on Facebook",
        "Facebook",
        "facebook",
        0,
        0,
        0,
        "",
    )
}

// ---------------- Reddit ----------------

static RD_BLOCKED_UNTIL: Lazy<Mutex<f64>> = Lazy::new(|| Mutex::new(0.0));

fn extract_meta_val(html: &str, prop: &str) -> String {
    let key = format!("property=\"{}\"", prop);
    let Some(idx) = html.find(&key) else {
        return String::new();
    };
    let Some(c_rel) = html[idx..].find("content=\"") else {
        return String::new();
    };
    if c_rel > 120 {
        return String::new();
    }
    let start = idx + c_rel + 9;
    let Some(end_rel) = html[start..].find('"') else {
        return String::new();
    };
    html[start..start + end_rel].replace("&amp;", "&")
}

fn fallback_vxreddit(raw_url: &str, cfg: &Value) -> ExtractResult {
    let Ok(u) = Url::parse(raw_url) else {
        return ExtractResult::err(
            ErrorCode::InvalidUrl,
            "invalid reddit url",
            "Reddit",
            "reddit:vxreddit",
            0,
            0,
            0,
            "",
        );
    };
    let path = u.path().trim_matches('/');
    if path.is_empty() {
        return ExtractResult::err(
            ErrorCode::InvalidUrl,
            "empty reddit path",
            "Reddit",
            "reddit:vxreddit",
            0,
            0,
            0,
            "",
        );
    }
    let vx_url = format!("https://vxreddit.com/{}/", path);
    let r = http_request(
        "GET",
        &vx_url,
        cfg,
        "",
        "Mozilla/5.0 (compatible; Discordbot/2.0; +https://discordapp.com)",
        &common_hdrs(cfg, "reddit", &[]),
        true,
        true,
        0,
    );
    if !r.ok || r.status != 200 {
        return classify_http_fail(&r, "Reddit", "reddit:vxreddit");
    }
    let title = extract_meta_val(&r.body, "og:title");
    let mut vid = extract_meta_val(&r.body, "og:video");
    if vid.is_empty() {
        vid = extract_meta_val(&r.body, "og:video:url");
    }
    if !vid.starts_with("http") {
        return ExtractResult::err(
            ErrorCode::NoMediaFound,
            "reddit post has no video",
            "Reddit",
            "reddit:vxreddit",
            200,
            0,
            0,
            &title,
        );
    }
    if vid.contains("redditvideo.mp4?") {
        if let Ok(vu) = Url::parse(&vid) {
            let mut v_url = String::new();
            let mut a_url = String::new();
            for (k, v) in vu.query_pairs() {
                if k == "video_url" {
                    v_url = clean_url(&v);
                } else if k == "audio_url" {
                    a_url = clean_url(&v);
                }
            }
            if v_url.starts_with("http") {
                let fmt = if v_url.contains(".m3u8") {
                    "hls"
                } else {
                    "mp4"
                };
                return ExtractResult::ok(
                    "Reddit",
                    "reddit:vxreddit",
                    v_url,
                    a_url.clone(),
                    a_url.is_empty(),
                    fmt,
                    title,
                    0,
                    HashMap::new(),
                    Vec::new(),
                );
            }
        }
    }
    let fmt = if vid.contains(".m3u8") { "hls" } else { "mp4" };
    ok_simple("Reddit", "reddit:vxreddit", clean_url(&vid), fmt, title)
}

pub fn extract_reddit(raw_url: &str, cfg: &Value) -> ExtractResult {
    let skip_json = RD_BLOCKED_UNTIL
        .lock()
        .map(|until| now_epoch_f64() < *until)
        .unwrap_or(false);
    if skip_json && get_domain_cookie_header("reddit.com").is_empty() {
        return fallback_vxreddit(raw_url, cfg);
    }

    let base = raw_url
        .split('?')
        .next()
        .unwrap_or("")
        .trim_end_matches('/');
    let json_url = format!("{}/.json", base);
    let r = http_request(
        "GET",
        &json_url,
        cfg,
        "",
        &ua(cfg, "desktop"),
        &common_hdrs(cfg, "reddit", &[]),
        true,
        true,
        0,
    );
    if r.status == 403 {
        if let Ok(mut until) = RD_BLOCKED_UNTIL.lock() {
            *until = now_epoch_f64() + 300.0;
        }
        return fallback_vxreddit(raw_url, cfg);
    }
    if !r.ok || r.status != 200 {
        return classify_http_fail(&r, "Reddit", "reddit:json");
    }

    let Ok(arr) = serde_json::from_str::<Value>(&r.body) else {
        return ExtractResult::err(
            ErrorCode::ParseFailed,
            "failed to parse reddit json",
            "Reddit",
            "reddit:json",
            200,
            0,
            0,
            "",
        );
    };
    let Some(mut post) = arr
        .get(0)
        .and_then(|x| x.get("data"))
        .and_then(|d| d.get("children"))
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("data"))
    else {
        return ExtractResult::err(
            ErrorCode::ParseFailed,
            "unexpected reddit json",
            "Reddit",
            "reddit:json",
            200,
            0,
            0,
            "",
        );
    };
    if let Some(cp) = post
        .get("crosspost_parent_list")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
    {
        post = cp;
    }
    let title = post
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if let Some(rv) = post
        .get("secure_media")
        .and_then(|m| m.get("reddit_video"))
        .filter(|v| v.is_object())
    {
        let fb = clean_url(
            rv.get("fallback_url")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
        );
        let dur = rv.get("duration").and_then(|v| v.as_i64()).unwrap_or(0);
        if fb.starts_with("http") {
            let mut aud = String::new();
            let base_no_q = fb.split('?').next().unwrap_or(&fb);
            if let Some(slash) = base_no_q.rfind('/') {
                if rv
                    .get("has_audio")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true)
                {
                    aud = format!("{}/DASH_audio.mp4", &base_no_q[..slash]);
                }
            }
            return ExtractResult::ok(
                "Reddit",
                "reddit:json",
                fb,
                aud.clone(),
                aud.is_empty(),
                "mp4",
                title,
                dur,
                HashMap::new(),
                Vec::new(),
            );
        }
        let hls = clean_url(rv.get("hls_url").and_then(|v| v.as_str()).unwrap_or(""));
        if hls.starts_with("http") {
            return ok_simple("Reddit", "reddit:hls", hls, "hls", title);
        }
    }
    ExtractResult::err(
        ErrorCode::NoMediaFound,
        "reddit post has no video",
        "Reddit",
        "reddit:json",
        200,
        0,
        0,
        &title,
    )
}

// ---------------- Pinterest ----------------

pub fn extract_pinterest(raw_url: &str, cfg: &Value) -> ExtractResult {
    let r = http_request(
        "GET",
        raw_url,
        cfg,
        "",
        &ua(cfg, "desktop"),
        &common_hdrs(cfg, "", &[]),
        true,
        true,
        0,
    );
    if !r.ok || r.status != 200 {
        return classify_http_fail(&r, "Pinterest", "pinterest:html");
    }
    let title = extract_meta_title(&r.body);
    let ogv = extract_og_video(&r.body);
    if !ogv.is_empty() {
        return ok_simple("Pinterest", "pinterest:og_video", ogv, "mp4", title);
    }
    for key in [
        "\"V_720P\":{\"url\":\"",
        "\"V_480P\":{\"url\":\"",
        "\"url\":\"https://v1.pinimg.com/",
    ] {
        if let Some(idx) = r.body.find(key) {
            if let Some(u_rel) = r.body[idx..].find("https://") {
                let u_start = idx + u_rel;
                if let Some(e_rel) = r.body[u_start..].find('"') {
                    let u = clean_url(&r.body[u_start..u_start + e_rel]);
                    if u.starts_with("http") {
                        let fmt = if u.contains(".m3u8") { "hls" } else { "mp4" };
                        return ok_simple("Pinterest", "pinterest:video_list", u, fmt, title);
                    }
                }
            }
        }
    }
    ExtractResult::err(
        ErrorCode::NoMediaFound,
        "pinterest pin has no video",
        "Pinterest",
        "pinterest:html",
        200,
        0,
        0,
        &title,
    )
}

// ---------------- Vimeo ----------------

fn extract_vimeo_id(raw_url: &str) -> String {
    let Ok(u) = Url::parse(raw_url) else {
        return String::new();
    };
    for s in u.path().trim_matches('/').split('/') {
        if s.len() >= 5 && s.chars().all(|c| c.is_ascii_digit()) {
            return s.to_string();
        }
    }
    String::new()
}

fn parse_vimeo_config(j: &Value) -> ExtractResult {
    let title = j
        .get("video")
        .and_then(|v| v.get("title"))
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .to_string();
    let dur = j
        .get("video")
        .and_then(|v| v.get("duration"))
        .and_then(|d| d.as_i64())
        .unwrap_or(0);
    let max_h = get_max_height();
    if let Some(prog) = j
        .get("request")
        .and_then(|r| r.get("files"))
        .and_then(|f| f.get("progressive"))
        .and_then(|p| p.as_array())
    {
        let mut best_url = String::new();
        let mut best_score = -1i32;
        for f in prog {
            let u = f.get("url").and_then(|v| v.as_str()).unwrap_or("");
            let h = f.get("height").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let score = score_resolution(h, max_h);
            if u.starts_with("http") && score > best_score {
                best_score = score;
                best_url = u.to_string();
            }
        }
        if !best_url.is_empty() {
            return ExtractResult::ok(
                "Vimeo",
                "vimeo:config",
                best_url,
                String::new(),
                true,
                "mp4",
                title,
                dur,
                HashMap::new(),
                Vec::new(),
            );
        }
    }
    if let Some(hls) = j
        .get("request")
        .and_then(|r| r.get("files"))
        .and_then(|f| f.get("hls"))
    {
        let def_cdn = hls
            .get("default_cdn")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let hls_url = hls
            .get("cdns")
            .and_then(|c| c.get(def_cdn))
            .and_then(|c| c.get("url"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if hls_url.starts_with("http") {
            return ExtractResult::ok(
                "Vimeo",
                "vimeo:hls",
                hls_url.to_string(),
                String::new(),
                true,
                "hls",
                title,
                dur,
                HashMap::new(),
                Vec::new(),
            );
        }
    }
    ExtractResult::err(
        ErrorCode::NoMediaFound,
        "no playable stream in vimeo config",
        "Vimeo",
        "vimeo:config",
        200,
        0,
        0,
        &title,
    )
}

fn fallback_vimeo_html(id: &str, cfg: &Value) -> ExtractResult {
    let r = http_request(
        "GET",
        &format!("https://player.vimeo.com/video/{}", id),
        cfg,
        "",
        &ua(cfg, "desktop"),
        &common_hdrs(cfg, "", &[("Referer", "https://vimeo.com/")]),
        true,
        true,
        0,
    );
    if !r.ok || r.status != 200 {
        return classify_http_fail(&r, "Vimeo", "vimeo:player_html");
    }
    let Some(node) =
        extract_js_assign_json(&r.body, &["window.playerConfig =", "window.playerConfig="])
    else {
        return ExtractResult::err(
            ErrorCode::ParseFailed,
            "playerConfig not found in vimeo html",
            "Vimeo",
            "vimeo:player_html",
            200,
            0,
            0,
            "",
        );
    };
    parse_vimeo_config(&node)
}

pub fn extract_vimeo(raw_url: &str, cfg: &Value) -> ExtractResult {
    let id = extract_vimeo_id(raw_url);
    if id.is_empty() {
        return ExtractResult::err(
            ErrorCode::InvalidUrl,
            "vimeo video id not found",
            "Vimeo",
            "vimeo",
            0,
            0,
            0,
            "",
        );
    }
    let tpl = ep(cfg, "vimeo_config");
    if tpl.is_empty() {
        return ExtractResult::err(
            ErrorCode::ParseFailed,
            "missing vimeo_config endpoint",
            "Vimeo",
            "vimeo",
            0,
            0,
            0,
            "",
        );
    }
    let r = http_request(
        "GET",
        &tpl.replace("%s", &id),
        cfg,
        "",
        &ua(cfg, "desktop"),
        &common_hdrs(cfg, "", &[("Referer", "https://vimeo.com/")]),
        true,
        true,
        0,
    );
    if matches!(r.status, 403 | 404) {
        return fallback_vimeo_html(&id, cfg);
    }
    if !r.ok || r.status != 200 {
        return classify_http_fail(&r, "Vimeo", "vimeo:config");
    }
    let Ok(j) = serde_json::from_str::<Value>(&r.body) else {
        return ExtractResult::err(
            ErrorCode::ParseFailed,
            "failed to parse vimeo config",
            "Vimeo",
            "vimeo:config",
            200,
            0,
            0,
            "",
        );
    };
    let res = parse_vimeo_config(&j);
    if !res.ok && res.code() == ErrorCode::NoMediaFound {
        return fallback_vimeo_html(&id, cfg);
    }
    res
}

// ---------------- Dailymotion ----------------

fn extract_dm_id(raw_url: &str) -> String {
    let Ok(u) = Url::parse(raw_url) else {
        return String::new();
    };
    let segs: Vec<&str> = u.path().trim_matches('/').split('/').collect();
    if u.host_str().unwrap_or("").to_lowercase().contains("dai.ly") && !segs.is_empty() {
        return segs[0].to_string();
    }
    for i in 0..segs.len().saturating_sub(1) {
        if segs[i] == "video" && !segs[i + 1].is_empty() {
            return segs[i + 1].split('_').next().unwrap_or("").to_string();
        }
    }
    String::new()
}

pub fn extract_dailymotion(raw_url: &str, cfg: &Value) -> ExtractResult {
    let id = extract_dm_id(raw_url);
    if id.is_empty() {
        return ExtractResult::err(
            ErrorCode::InvalidUrl,
            "dailymotion id not found",
            "Dailymotion",
            "dailymotion",
            0,
            0,
            0,
            "",
        );
    }
    let tpl = ep(cfg, "dm_metadata");
    let r = http_request(
        "GET",
        &tpl.replace("%s", &id),
        cfg,
        "",
        &ua(cfg, "desktop"),
        &common_hdrs(cfg, "", &[]),
        true,
        true,
        0,
    );
    if !r.ok || r.status != 200 {
        return classify_http_fail(&r, "Dailymotion", "dailymotion:metadata");
    }
    let Ok(j) = serde_json::from_str::<Value>(&r.body) else {
        return ExtractResult::err(
            ErrorCode::ParseFailed,
            "failed to parse dailymotion metadata",
            "Dailymotion",
            "dailymotion:metadata",
            200,
            0,
            0,
            "",
        );
    };
    let title = j
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let dur = j.get("duration").and_then(|v| v.as_i64()).unwrap_or(0);
    if let Some(arr) = j
        .get("qualities")
        .and_then(|q| q.get("auto"))
        .and_then(|a| a.as_array())
    {
        for q in arr {
            let u = q.get("url").and_then(|v| v.as_str()).unwrap_or("");
            if u.starts_with("http") {
                let fmt = if u.contains(".m3u8") { "hls" } else { "mp4" };
                return ExtractResult::ok(
                    "Dailymotion",
                    "dailymotion:metadata",
                    u.to_string(),
                    String::new(),
                    true,
                    fmt,
                    title,
                    dur,
                    HashMap::new(),
                    Vec::new(),
                );
            }
        }
    }
    ExtractResult::err(
        ErrorCode::NoMediaFound,
        "no stream in dailymotion metadata",
        "Dailymotion",
        "dailymotion:metadata",
        200,
        0,
        0,
        &title,
    )
}

// ---------------- Twitch Clips ----------------

fn extract_clip_slug(raw_url: &str) -> String {
    let Ok(u) = Url::parse(raw_url) else {
        return String::new();
    };
    let segs: Vec<&str> = u.path().trim_matches('/').split('/').collect();
    if u.host_str()
        .unwrap_or("")
        .eq_ignore_ascii_case("clips.twitch.tv")
        && !segs.is_empty()
    {
        return segs[0].to_string();
    }
    for i in 0..segs.len().saturating_sub(1) {
        if segs[i] == "clip" && !segs[i + 1].is_empty() {
            return segs[i + 1].to_string();
        }
    }
    String::new()
}

pub fn extract_twitch_clip(raw_url: &str, cfg: &Value) -> ExtractResult {
    let slug = extract_clip_slug(raw_url);
    if slug.is_empty() {
        return ExtractResult::err(
            ErrorCode::InvalidUrl,
            "twitch clip slug not found",
            "Twitch",
            "twitch",
            0,
            0,
            0,
            "",
        );
    }
    let gql_url = ep(cfg, "twitch_gql");
    let cid = cv(cfg, "twitch_client_id");
    let payload = json!({
        "operationName": "VideoAccessToken_Clip",
        "variables": { "slug": slug },
        "extensions": {
            "persistedQuery": {
                "version": 1,
                "sha256Hash": "36b89d2507fce29e5ca551df756d27c1cfe079e2609642b4390aa4c35796eb11"
            }
        }
    })
    .to_string();
    let hdrs = vec![
        ("Client-ID".into(), cid),
        ("Content-Type".into(), "application/json".into()),
    ];
    let r = http_request(
        "POST",
        &gql_url,
        cfg,
        &payload,
        &ua(cfg, "desktop"),
        &hdrs,
        true,
        true,
        0,
    );
    if !r.ok || r.status != 200 {
        return classify_http_fail(&r, "Twitch", "twitch:gql");
    }
    let Ok(j) = serde_json::from_str::<Value>(&r.body) else {
        return ExtractResult::err(
            ErrorCode::ParseFailed,
            "failed to parse twitch gql",
            "Twitch",
            "twitch:gql",
            200,
            0,
            0,
            "",
        );
    };
    let Some(clip) = j
        .get("data")
        .and_then(|d| d.get("clip"))
        .filter(|v| v.is_object())
    else {
        return ExtractResult::err(
            ErrorCode::HttpNotFound,
            "twitch clip not found",
            "Twitch",
            "twitch:gql",
            404,
            0,
            0,
            "",
        );
    };
    let tok = clip
        .get("playbackAccessToken")
        .and_then(|p| p.get("value"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let sig = clip
        .get("playbackAccessToken")
        .and_then(|p| p.get("signature"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if let Some(vq) = clip.get("videoQualities").and_then(|v| v.as_array()) {
        let mut best_url = String::new();
        let mut best_q = -1i32;
        for q in vq {
            let su = q.get("sourceURL").and_then(|v| v.as_str()).unwrap_or("");
            let q_num = q
                .get("quality")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(0);
            if su.starts_with("http") && (q_num <= 720 || best_url.is_empty()) && q_num > best_q {
                best_q = q_num;
                best_url = su.to_string();
            }
        }
        if !best_url.is_empty() {
            let esig: String = url::form_urlencoded::byte_serialize(sig.as_bytes()).collect();
            let etok: String = url::form_urlencoded::byte_serialize(tok.as_bytes()).collect();
            let final_url = format!("{}?sig={}&token={}", best_url, esig, etok);
            return ok_simple("Twitch", "twitch:gql", final_url, "mp4", slug);
        }
    }
    ExtractResult::err(
        ErrorCode::NoMediaFound,
        "no videoQualities in twitch clip",
        "Twitch",
        "twitch:gql",
        200,
        0,
        0,
        "",
    )
}

// ---------------- Generic ----------------

const EXT_MIDIA: &[&str] = &[
    ".mp4", ".webm", ".m3u8", ".mov", ".m4v", ".mkv", ".ogg", ".ogv", ".mp3", ".m4a", ".aac",
    ".opus",
];

pub fn extract_generic(raw_url: &str, cfg: &Value) -> ExtractResult {
    if let Ok(u) = Url::parse(raw_url) {
        let p_low = u.path().to_lowercase();
        for ext in EXT_MIDIA {
            if p_low.ends_with(ext) {
                let fmt = if *ext == ".m3u8" {
                    "hls"
                } else if *ext == ".webm" {
                    "webm"
                } else {
                    "mp4"
                };
                return ok_simple(
                    "Direct",
                    "direct_media",
                    raw_url.to_string(),
                    fmt,
                    String::new(),
                );
            }
        }
    }

    let r = http_request(
        "GET",
        raw_url,
        cfg,
        "",
        &ua(cfg, "desktop"),
        &common_hdrs(cfg, "", &[]),
        true,
        true,
        0,
    );
    if !r.ok || !(200..400).contains(&r.status) {
        return classify_http_fail(&r, "Web", "generic:html");
    }
    let title = extract_meta_title(&r.body);
    let ogv = extract_og_video(&r.body);
    if !ogv.is_empty() {
        let fmt = if ogv.contains(".m3u8") { "hls" } else { "mp4" };
        return ok_simple("Web", "generic:og_video", ogv, fmt, title);
    }
    let tag_url = extract_html_video_tag(&r.body);
    if !tag_url.is_empty() {
        let fmt = if tag_url.contains(".m3u8") {
            "hls"
        } else {
            "mp4"
        };
        return ok_simple("Web", "generic:video_tag", tag_url, fmt, title);
    }
    ExtractResult::err(
        ErrorCode::UnsupportedPlatform,
        "no video or audio stream found",
        "Web",
        "generic:html",
        r.status,
        0,
        0,
        &title,
    )
}
