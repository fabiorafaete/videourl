use serde_json::Value;

use crate::config::ua;
use crate::http_client::http_request;
use crate::site_rules::{strings, url_in_text};
use crate::types::{ErrorCode, ExtractResult};

use super::common::{
    classify_http_fail, common_hdrs, extract_html_video_tag, extract_js_assign_json,
    extract_meta_title, extract_og_video, ok_simple,
};

fn extract_kwai_state_url(
    body: &str,
    title: &str,
    source: &str,
    cfg: &Value,
) -> Option<ExtractResult> {
    let found = |u: String, how: &str| {
        let fmt = if u.contains(".m3u8") { "hls" } else { "mp4" };
        ok_simple(
            "Kwai",
            &format!("{}:{}", source, how),
            u,
            fmt,
            title.to_string(),
        )
    };
    if let Some(state) = extract_js_assign_json(body, &strings(cfg, "kwai", "js_vars")) {
        let text = state.to_string();
        if let Some(u) = strings(cfg, "kwai", "state_url_keys")
            .iter()
            .find_map(|k| url_in_text(&text, k))
        {
            return Some(found(u, "state"));
        }
    }
    strings(cfg, "kwai", "page_url_keys")
        .iter()
        .filter_map(|k| url_in_text(body, k))
        .find(|u| {
            [".mp4", ".m3u8", "kwai", "kuaishou"]
                .iter()
                .any(|m| u.contains(m))
        })
        .map(|u| found(u, "inline"))
}

pub fn extract_kwai(raw_url: &str, cfg: &Value) -> ExtractResult {
    let mut last_err = ExtractResult::err(
        ErrorCode::ParseFailed,
        "mp4 stream not found on Kwai page",
        "Kwai",
        "kwai",
        0,
        0,
        0,
        "",
    );
    for ua_key in strings(cfg, "kwai", "user_agents") {
        let source = format!("kwai:{}", ua_key);
        let r = http_request(
            "GET",
            raw_url,
            cfg,
            "",
            &ua(cfg, ua_key),
            &common_hdrs(cfg, "kwai", &[]),
            true,
            true,
            0,
        );
        if !r.ok || r.status == 429 {
            return classify_http_fail(&r, "Kwai", &source);
        }
        if (200..400).contains(&r.status) {
            let title = extract_meta_title(&r.body);
            let tag_url = extract_html_video_tag(&r.body);
            if !tag_url.is_empty() {
                let fmt = if tag_url.contains(".m3u8") {
                    "hls"
                } else {
                    "mp4"
                };
                return ok_simple("Kwai", &format!("{}:tag", source), tag_url, fmt, title);
            }
            let ogv = extract_og_video(&r.body);
            if !ogv.is_empty() {
                return ok_simple("Kwai", &format!("{}:og_video", source), ogv, "mp4", title);
            }
            if let Some(res) = extract_kwai_state_url(&r.body, &title, &source, cfg) {
                return res;
            }
        } else {
            last_err = classify_http_fail(&r, "Kwai", &source);
        }
    }
    last_err
}
