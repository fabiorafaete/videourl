use serde_json::Value;
use std::collections::HashMap;
use url::Url;

use crate::http_client::HttpResp;
use crate::js_solver::{eval_js_to_json, extract_brace_block};
use crate::types::{ErrorCode, ExtractResult};

pub fn unescape_basic(s: &str) -> String {
    s.replace("\\u0026", "&")
        .replace("\\u002F", "/")
        .replace("\\u002f", "/")
        .replace("\\/", "/")
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

pub fn clean_url(s: &str) -> String {
    unescape_basic(s.trim())
}

pub fn extract_between<'a>(hay: &'a str, start_mark: &str, end_mark: &str) -> &'a str {
    let Some(i) = hay.find(start_mark) else {
        return "";
    };
    let s = i + start_mark.len();
    let Some(rel) = hay[s..].find(end_mark) else {
        return "";
    };
    &hay[s..s + rel]
}

pub fn extract_script_by_id<'a>(body: &'a str, id_attr: &str) -> &'a str {
    let Some(idx) = body.find(id_attr) else {
        return "";
    };
    let Some(gt_rel) = body[idx + id_attr.len()..].find('>') else {
        return "";
    };
    let gt = idx + id_attr.len() + gt_rel;
    let Some(end_rel) = body[gt + 1..].find("</script>") else {
        return "";
    };
    body[gt + 1..gt + 1 + end_rel].trim()
}

pub fn parse_json_fast_or_js(raw: &str) -> Option<Value> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(v) = serde_json::from_str::<Value>(s) {
        return Some(v);
    }
    eval_js_to_json(s, 500)
}

pub fn extract_js_assign_json(body: &str, markers: &[&str]) -> Option<Value> {
    let bytes = body.as_bytes();
    for m in markers {
        let has_eq = m.trim().ends_with('=');
        let mut pos = 0usize;
        while let Some(rel) = body[pos..].find(m) {
            let idx = pos + rel;
            let mut k = idx + m.len();
            while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                k += 1;
            }
            if has_eq || (k < bytes.len() && bytes[k] == b'=') {
                if !has_eq {
                    k += 1;
                    while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                        k += 1;
                    }
                }
                if k < bytes.len() && bytes[k] == b'{' {
                    let blk = extract_brace_block(body, k);
                    if !blk.is_empty() {
                        if let Some(node) = parse_json_fast_or_js(blk) {
                            return Some(node);
                        }
                    }
                }
            }
            pos = idx + m.len();
        }
    }
    None
}

pub fn extract_meta_title(body: &str) -> String {
    for key in [
        "property=\"og:title\"",
        "property='og:title'",
        "name=\"og:title\"",
    ] {
        if let Some(idx) = body.find(key) {
            let tag_end = body[idx..].find('>').map(|r| idx + r);
            if let Some(c_rel) = body[idx..].find("content=") {
                let c_idx = idx + c_rel;
                if tag_end.map(|te| c_idx < te).unwrap_or(true) {
                    let bytes = body.as_bytes();
                    if c_idx + 8 < bytes.len() {
                        let q = bytes[c_idx + 8];
                        if q == b'"' || q == b'\'' {
                            let q_ch = q as char;
                            if let Some(end_rel) = body[c_idx + 9..].find(q_ch) {
                                return unescape_basic(&body[c_idx + 9..c_idx + 9 + end_rel])
                                    .trim()
                                    .to_string();
                            }
                        }
                    }
                }
            }
        }
    }
    let t = extract_between(body, "<title>", "</title>");
    if !t.is_empty() {
        return unescape_basic(t).trim().to_string();
    }
    String::new()
}

pub fn extract_og_video(body: &str) -> String {
    for key in ["og:video:secure_url", "og:video:url", "og:video"] {
        if let Some(idx) = body.find(key) {
            let tag_end = body[idx..].find('>').map(|r| idx + r);
            if let Some(c_rel) = body[idx..].find("content=") {
                let c_idx = idx + c_rel;
                if tag_end.map(|te| c_idx < te).unwrap_or(true) {
                    let bytes = body.as_bytes();
                    if c_idx + 8 < bytes.len() {
                        let q = bytes[c_idx + 8];
                        if q == b'"' || q == b'\'' {
                            let q_ch = q as char;
                            if let Some(end_rel) = body[c_idx + 9..].find(q_ch) {
                                let u = clean_url(&body[c_idx + 9..c_idx + 9 + end_rel]);
                                if u.starts_with("http") {
                                    return u;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    String::new()
}

pub fn extract_html_video_tag(body: &str) -> String {
    for marker in ["<a-video-player", "<video", "<source"] {
        let mut pos = 0usize;
        while let Some(rel) = body[pos..].find(marker) {
            let idx = pos + rel;
            let tag_end = body[idx..].find('>').map(|r| idx + r);
            if let Some(s_rel) = body[idx..].find("src=") {
                let s_idx = idx + s_rel;
                if tag_end.map(|te| s_idx < te).unwrap_or(true) {
                    let bytes = body.as_bytes();
                    if s_idx + 4 < bytes.len() {
                        let q = bytes[s_idx + 4];
                        if q == b'"' || q == b'\'' {
                            let q_ch = q as char;
                            if let Some(end_rel) = body[s_idx + 5..].find(q_ch) {
                                let u = clean_url(&body[s_idx + 5..s_idx + 5 + end_rel]);
                                if u.starts_with("http") {
                                    return u;
                                }
                            }
                        }
                    }
                }
            }
            pos = idx + marker.len();
        }
    }
    String::new()
}

pub fn host_matches(u: &Url, domains: &[&str]) -> bool {
    let h = u.host_str().unwrap_or("").to_lowercase();
    domains
        .iter()
        .any(|d| h == *d || h.ends_with(&format!(".{}", d)))
}

pub fn common_hdrs(cfg: &Value, plat_key: &str, extra: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(common) = cfg
        .get("headers")
        .and_then(|h| h.get("common"))
        .and_then(|c| c.as_object())
    {
        for (k, v) in common {
            out.push((k.clone(), v.as_str().unwrap_or("").to_string()));
        }
    }
    if !plat_key.is_empty() {
        if let Some(pmap) = cfg
            .get("headers")
            .and_then(|h| h.get(plat_key))
            .and_then(|c| c.as_object())
        {
            for (k, v) in pmap {
                out.push((k.clone(), v.as_str().unwrap_or("").to_string()));
            }
        }
    }
    for (k, v) in extra {
        out.push(((*k).to_string(), (*v).to_string()));
    }
    out
}

pub fn browser_html_hdrs(
    cfg: &Value,
    plat_key: &str,
    extra: &[(&str, &str)],
) -> Vec<(String, String)> {
    let mut out = common_hdrs(cfg, plat_key, &[]);
    out.push((
        "Accept".into(),
        "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,*/*;q=0.8"
            .into(),
    ));
    out.push(("Sec-Fetch-Dest".into(), "document".into()));
    out.push(("Sec-Fetch-Mode".into(), "navigate".into()));
    out.push(("Sec-Fetch-Site".into(), "none".into()));
    out.push(("Sec-Fetch-User".into(), "?1".into()));
    out.push(("Upgrade-Insecure-Requests".into(), "1".into()));
    for (k, v) in extra {
        out.push(((*k).to_string(), (*v).to_string()));
    }
    out
}

pub fn classify_http_fail(r: &HttpResp, plat: &str, source: &str) -> ExtractResult {
    if !r.ok {
        return ExtractResult::err(
            r.err_code,
            &r.err_detail,
            plat,
            source,
            r.status,
            r.win_error,
            r.retry_after_sec,
            "",
        );
    }
    match r.status {
        401 => ExtractResult::err(
            ErrorCode::LoginRequired,
            "HTTP 401 unauthorized",
            plat,
            source,
            401,
            0,
            0,
            "",
        ),
        403 => ExtractResult::err(
            ErrorCode::HttpForbidden,
            "HTTP 403 forbidden",
            plat,
            source,
            403,
            0,
            0,
            "",
        ),
        404 | 410 => ExtractResult::err(
            ErrorCode::HttpNotFound,
            &format!("HTTP {} not found", r.status),
            plat,
            source,
            r.status,
            0,
            0,
            "",
        ),
        429 => ExtractResult::err(
            ErrorCode::RateLimited,
            "HTTP 429 rate limited",
            plat,
            source,
            429,
            0,
            r.retry_after_sec,
            "",
        ),
        _ => ExtractResult::err(
            ErrorCode::ParseFailed,
            &format!("unexpected HTTP {}", r.status),
            plat,
            source,
            r.status,
            0,
            0,
            "",
        ),
    }
}

pub fn ok_simple(plat: &str, source: &str, url: String, fmt: &str, title: String) -> ExtractResult {
    ExtractResult::ok(
        plat,
        source,
        url,
        String::new(),
        true,
        fmt,
        title,
        0,
        HashMap::new(),
        Vec::new(),
    )
}
