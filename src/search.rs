use serde_json::{json, Value};

use crate::config::{get_rules, ua};
use crate::extractors::extract_video_with_rules;
use crate::http_client::http_request;
use crate::locale::get_lang_country;
use crate::types::ErrorCode;

#[derive(Debug, Clone, Default)]
pub struct SearchItem {
    pub title: String,
    pub url: String,
    pub duration: String,
    pub url_video: String,
    pub url_audio: String,
    pub is_muxed: bool,
}

#[derive(Debug, Clone)]
pub struct SearchResult {
    pub ok: bool,
    pub platform: String,
    pub query: String,
    pub has_more: bool,
    pub next_cursor: String,
    pub items: Vec<SearchItem>,
    pub error_code: ErrorCode,
    pub error_detail: String,
}

impl SearchResult {
    pub fn err(plat: &str, q: &str, code: ErrorCode, detail: impl Into<String>) -> Self {
        Self {
            ok: false,
            platform: plat.to_string(),
            query: q.to_string(),
            has_more: false,
            next_cursor: String::new(),
            items: Vec::new(),
            error_code: code,
            error_detail: detail.into(),
        }
    }

    pub fn to_json(&self) -> String {
        let arr: Vec<Value> = self
            .items
            .iter()
            .map(|it| {
                json!({
                    "title": it.title,
                    "url": it.url,
                    "duration": it.duration,
                    "urlVideo": it.url_video,
                    "urlAudio": it.url_audio,
                    "isMuxed": it.is_muxed,
                })
            })
            .collect();

        json!({
            "ok": self.ok,
            "platform": self.platform,
            "query": self.query,
            "count": self.items.len(),
            "hasMore": self.has_more,
            "nextCursor": self.next_cursor,
            "items": arr,
            "errorCode": self.error_code as i32,
            "errorName": self.error_code.name(),
            "errorDetail": self.error_detail,
            "retryable": self.error_code.is_retryable(),
        })
        .to_string()
    }
}

fn encode_url_plus(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn collect_yt_search(node: &Value, items: &mut Vec<SearchItem>, next_tok: &mut String) {
    match node {
        Value::Object(map) => {
            if let Some(vr) = map.get("videoRenderer") {
                let vid = vr.get("videoId").and_then(|v| v.as_str()).unwrap_or("");
                let mut title = vr
                    .get("title")
                    .and_then(|t| t.get("runs"))
                    .and_then(|r| r.as_array())
                    .and_then(|a| a.first())
                    .and_then(|x| x.get("text"))
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string();
                if title.is_empty() {
                    title = vr
                        .get("title")
                        .and_then(|t| t.get("simpleText"))
                        .and_then(|s| s.as_str())
                        .unwrap_or("")
                        .to_string();
                }
                let dur = vr
                    .get("lengthText")
                    .and_then(|l| l.get("simpleText"))
                    .and_then(|s| s.as_str())
                    .unwrap_or("");
                if vid.len() == 11 && !title.is_empty() && !dur.is_empty() {
                    let url = format!("https://www.youtube.com/watch?v={}", vid);
                    if !items.iter().any(|it| it.url == url) {
                        items.push(SearchItem {
                            title,
                            url,
                            duration: dur.to_string(),
                            ..Default::default()
                        });
                    }
                }
            } else if next_tok.is_empty() {
                if let Some(cc) = map.get("continuationCommand") {
                    if let Some(tok) = cc.get("token").and_then(|t| t.as_str()) {
                        *next_tok = tok.to_string();
                    }
                }
            }
            for v in map.values() {
                collect_yt_search(v, items, next_tok);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_yt_search(v, items, next_tok);
            }
        }
        _ => {}
    }
}

fn search_youtube(q: &str, limit: usize, cursor: &str, cfg: &Value) -> SearchResult {
    let mut items = Vec::new();
    let mut tok = cursor.to_string();
    let (hl, gl) = get_lang_country();
    let hdrs = vec![
        ("Content-Type".to_string(), "application/json".to_string()),
        ("Origin".to_string(), "https://www.youtube.com".to_string()),
    ];
    let desk_ua = ua(cfg, "desktop");

    for _ in 0..3 {
        let mut payload = json!({
            "context": {
                "client": {
                    "clientName": "WEB",
                    "clientVersion": "2.20250101.00.00",
                    "hl": hl,
                    "gl": gl
                }
            }
        });
        if !tok.is_empty() {
            payload["continuation"] = Value::String(tok.clone());
        } else {
            payload["query"] = Value::String(q.to_string());
        }
        let r = http_request(
            "POST",
            "https://www.youtube.com/youtubei/v1/search",
            cfg,
            &payload.to_string(),
            &desk_ua,
            &hdrs,
            false,
            true,
            8_000_000,
        );
        if !r.ok || r.status != 200 {
            let code = if r.err_code != ErrorCode::Ok {
                r.err_code
            } else {
                ErrorCode::ParseFailed
            };
            return SearchResult::err("youtube", q, code, r.err_detail);
        }
        match serde_json::from_str::<Value>(&r.body) {
            Ok(parsed) => {
                let mut next_tok = String::new();
                collect_yt_search(&parsed, &mut items, &mut next_tok);
                tok = next_tok;
                if items.len() >= limit || tok.is_empty() {
                    break;
                }
            }
            Err(e) => {
                return SearchResult::err("youtube", q, ErrorCode::ParseFailed, e.to_string());
            }
        }
    }

    items.truncate(limit);
    SearchResult {
        ok: true,
        platform: "youtube".to_string(),
        query: q.to_string(),
        has_more: !tok.is_empty(),
        next_cursor: tok,
        items,
        error_code: ErrorCode::Ok,
        error_detail: String::new(),
    }
}

fn search_tiktok(q: &str, limit: usize, cursor: &str, cfg: &Value) -> SearchResult {
    let mut items = Vec::new();
    let off = if cursor.is_empty() { "1" } else { cursor };
    let q_enc = encode_url_plus(&format!("site:tiktok.com {}", q));
    let url = format!(
        "https://www.bing.com/videos/search?q={}&first={}",
        q_enc, off
    );
    let hdrs = vec![
        (
            "Accept".to_string(),
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8".to_string(),
        ),
        ("Referer".to_string(), "https://www.bing.com/".to_string()),
    ];
    let desk_ua = ua(cfg, "desktop");

    for attempt in 0..2 {
        let r = http_request("GET", &url, cfg, "", &desk_ua, &hdrs, true, true, 4_000_000);
        if !r.ok || r.status != 200 {
            let code = if r.err_code != ErrorCode::Ok {
                r.err_code
            } else {
                ErrorCode::ParseFailed
            };
            return SearchResult::err("tiktok", q, code, r.err_detail);
        }

        let mut pos = 0usize;
        while items.len() < limit {
            let Some(rel_idx) = r.body[pos..].find("vrhm=\"") else {
                break;
            };
            let s = pos + rel_idx + 6;
            let Some(rel_end) = r.body[s..].find('"') else {
                break;
            };
            let e = s + rel_end;
            pos = e + 1;
            let raw_json = r.body[s..e].replace("&quot;", "\"").replace("&amp;", "&");
            if let Ok(j) = serde_json::from_str::<Value>(&raw_json) {
                let murl = j.get("murl").and_then(|v| v.as_str()).unwrap_or("");
                let vt = j.get("vt").and_then(|v| v.as_str()).unwrap_or("").trim();
                let du = j.get("du").and_then(|v| v.as_str()).unwrap_or("");
                if murl.contains("tiktok.com/@")
                    && murl.contains("/video/")
                    && !items.iter().any(|it: &SearchItem| it.url == murl)
                {
                    items.push(SearchItem {
                        title: if vt.is_empty() {
                            murl.to_string()
                        } else {
                            vt.to_string()
                        },
                        url: murl.to_string(),
                        duration: du.to_string(),
                        ..Default::default()
                    });
                }
            }
        }
        if !items.is_empty() || attempt == 1 {
            break;
        }
    }

    let next_off = off
        .parse::<usize>()
        .map(|n| (n + limit).to_string())
        .unwrap_or_else(|_| (1 + limit).to_string());
    SearchResult {
        ok: true,
        platform: "tiktok".to_string(),
        query: q.to_string(),
        has_more: !items.is_empty(),
        next_cursor: if items.is_empty() {
            String::new()
        } else {
            next_off
        },
        items,
        error_code: ErrorCode::Ok,
        error_detail: String::new(),
    }
}

fn fmt_sec(sec: i64) -> String {
    if sec <= 0 {
        return String::new();
    }
    format!("{:02}:{:02}", sec / 60, sec % 60)
}

fn search_dailymotion(q: &str, limit: usize, cursor: &str, cfg: &Value) -> SearchResult {
    let mut items = Vec::new();
    let page = if cursor.is_empty() { "1" } else { cursor };
    let url = format!(
        "https://api.dailymotion.com/videos?search={}&limit={}&page={}&fields=id,title,duration,url",
        encode_url_plus(q),
        limit,
        page
    );
    let r = http_request(
        "GET",
        &url,
        cfg,
        "",
        &ua(cfg, "desktop"),
        &[],
        false,
        true,
        0,
    );
    if !r.ok || r.status != 200 {
        let code = if r.err_code != ErrorCode::Ok {
            r.err_code
        } else {
            ErrorCode::ParseFailed
        };
        return SearchResult::err("dailymotion", q, code, r.err_detail);
    }
    match serde_json::from_str::<Value>(&r.body) {
        Ok(j) => {
            let has_more = j.get("has_more").and_then(|v| v.as_bool()).unwrap_or(false);
            if let Some(list) = j.get("list").and_then(|v| v.as_array()) {
                for v in list {
                    let u = v.get("url").and_then(|s| s.as_str()).unwrap_or("");
                    let t = v.get("title").and_then(|s| s.as_str()).unwrap_or("");
                    let d = fmt_sec(v.get("duration").and_then(|n| n.as_i64()).unwrap_or(0));
                    if u.starts_with("http") && !t.is_empty() {
                        items.push(SearchItem {
                            title: t.to_string(),
                            url: u.to_string(),
                            duration: d,
                            ..Default::default()
                        });
                    }
                }
            }
            let next_pg = if has_more {
                page.parse::<usize>()
                    .map(|p| (p + 1).to_string())
                    .unwrap_or_else(|_| "2".to_string())
            } else {
                String::new()
            };
            SearchResult {
                ok: true,
                platform: "dailymotion".to_string(),
                query: q.to_string(),
                has_more,
                next_cursor: next_pg,
                items,
                error_code: ErrorCode::Ok,
                error_detail: String::new(),
            }
        }
        Err(e) => SearchResult::err("dailymotion", q, ErrorCode::ParseFailed, e.to_string()),
    }
}

pub fn dispatch_search(
    plat: &str,
    query: &str,
    limit: i32,
    cursor: &str,
    resolve_direct: bool,
) -> SearchResult {
    let q = query.trim();
    let p = plat.trim().to_ascii_lowercase();
    if q.is_empty() {
        return SearchResult::err(&p, q, ErrorCode::InvalidUrl, "empty search query");
    }
    let lim = if limit <= 0 {
        30
    } else {
        limit.clamp(1, 50) as usize
    };
    let cfg = get_rules();
    let mut res = match p.as_str() {
        "youtube" | "yt" => search_youtube(q, lim, cursor, &cfg),
        "tiktok" | "tt" => search_tiktok(q, lim, cursor, &cfg),
        "dailymotion" | "dm" => search_dailymotion(q, lim, cursor, &cfg),
        _ => SearchResult::err(
            &p,
            q,
            ErrorCode::UnsupportedPlatform,
            format!("search not supported for platform: {}", p),
        ),
    };

    if res.ok && resolve_direct {
        for it in &mut res.items {
            let ex = extract_video_with_rules(&it.url);
            if ex.ok {
                it.url_video = ex.url_video;
                it.url_audio = ex.url_audio;
                it.is_muxed = ex.is_muxed;
            }
        }
    }
    res
}
