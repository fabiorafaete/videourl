use rand::Rng;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::thread;
use std::time::Duration;
use url::Url;

use crate::config::{get_rules, ua, EMBEDDED_RULES_RAW};
use crate::http_client::{build_yt_auth_header, http_request, yt_session_info, HttpResp};
use crate::locale::get_lang_country;
use crate::types::ErrorCode;

#[derive(Debug, Clone)]
pub struct FeedResult {
    pub ok: bool,
    pub code: ErrorCode,
    pub error: String,
    pub http_status: i32,
    pub retry_after_sec: i32,
    pub data: Value,
}

pub fn feed_err(
    code: ErrorCode,
    msg: impl Into<String>,
    status: i32,
    retry_after: i32,
) -> FeedResult {
    FeedResult {
        ok: false,
        code,
        error: msg.into(),
        http_status: status,
        retry_after_sec: retry_after,
        data: Value::Null,
    }
}

impl FeedResult {
    pub fn ok(data: Value) -> Self {
        Self {
            ok: true,
            code: ErrorCode::Ok,
            error: String::new(),
            http_status: 200,
            retry_after_sec: 0,
            data,
        }
    }

    pub fn to_json(&self) -> String {
        json!({
            "ok": self.ok,
            "error": self.error,
            "errorCode": self.code as i32,
            "errorName": self.code.name(),
            "httpStatus": self.http_status,
            "retryable": self.code.is_retryable(),
            "retryAfterSec": self.retry_after_sec,
            "data": self.data,
        })
        .to_string()
    }
}

pub fn feed_rules(cfg: &Value) -> Value {
    if cfg.get("yt_feeds").and_then(|v| v.as_object()).is_some() {
        return cfg.clone();
    }
    serde_json::from_str(EMBEDDED_RULES_RAW).unwrap_or_else(|_| cfg.clone())
}

pub fn resolve_path<'a>(node: &'a Value, path: &str) -> Option<&'a Value> {
    if path.is_empty() {
        return None;
    }
    for alt in path.split('|') {
        let mut cur = Some(node);
        for seg in alt.trim().split('.') {
            let c = cur?;
            if let Some(arr) = c.as_array() {
                if let Ok(idx) = seg.parse::<usize>() {
                    cur = arr.get(idx);
                } else {
                    cur = None;
                }
            } else if let Some(obj) = c.as_object() {
                cur = obj.get(seg);
            } else {
                cur = None;
            }
        }
        if let Some(found) = cur {
            if !found.is_null() {
                return Some(found);
            }
        }
    }
    None
}

pub fn text_of(n: Option<&Value>) -> String {
    let Some(v) = n else {
        return String::new();
    };
    match v {
        Value::String(s) => s.clone(),
        Value::Number(num) => num.to_string(),
        Value::Object(obj) => {
            if let Some(s) = obj.get("simpleText").and_then(|x| x.as_str()) {
                return s.to_string();
            }
            if let Some(s) = obj.get("content").and_then(|x| x.as_str()) {
                return s.to_string();
            }
            if let Some(runs) = obj.get("runs").and_then(|x| x.as_array()) {
                let mut out = String::new();
                for r in runs {
                    if let Some(t) = r.get("text").and_then(|x| x.as_str()) {
                        out.push_str(t);
                    }
                }
                return out;
            }
            String::new()
        }
        _ => String::new(),
    }
}

fn thumb_of(n: Option<&Value>) -> String {
    let Some(v) = n else {
        return String::new();
    };
    let arr_opt = if let Some(obj) = v.as_object() {
        obj.get("thumbnails")
            .or_else(|| obj.get("sources"))
            .and_then(|x| x.as_array())
    } else {
        v.as_array()
    };
    if let Some(arr) = arr_opt {
        if let Some(last) = arr.last() {
            if let Some(u) = last.get("url").and_then(|x| x.as_str()) {
                if u.starts_with("//") {
                    return format!("https:{}", u);
                }
                return u.to_string();
            }
        }
    }
    String::new()
}

fn string_list(cfg: &Value, key: &str) -> Vec<String> {
    let list = cfg.get(key).and_then(Value::as_array);
    list.into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

/// Whether YouTube marks this item as a broadcast happening now. The title is no evidence: "ao vivo" and "live" are
/// also the names of concert recordings.
///
/// A mark is a key or a text found anywhere in the item, or `path=text` when the text alone says too little.
fn is_live(n: &Value, marks: &[String]) -> bool {
    match n {
        Value::Object(o) => {
            marks
                .iter()
                .filter_map(|m| m.split_once('='))
                .any(|(path, text)| resolve_path(n, path).and_then(Value::as_str) == Some(text))
                || o.iter()
                    .any(|(k, v)| marks.contains(k) || is_live(v, marks))
        }
        Value::Array(a) => a.iter().any(|v| is_live(v, marks)),
        Value::String(s) => marks.contains(s),
        _ => false,
    }
}

/// What tells a broadcast that is on from one that people are still waiting for.
struct LiveMarks {
    live: Vec<String>,
    upcoming: Vec<String>,
}

impl LiveMarks {
    fn from_rules(cfg: &Value) -> Self {
        Self {
            live: string_list(cfg, "yt_live_marks"),
            upcoming: string_list(cfg, "yt_upcoming_marks"),
        }
    }

    fn on_now(&self, item: &Value) -> bool {
        is_live(item, &self.live) && !is_live(item, &self.upcoming)
    }
}

fn build_item(r: &Value, spec: &Value, live_marks: &LiveMarks) -> Option<Value> {
    if let Some(m) = spec.get("match").and_then(|v| v.as_object()) {
        for (k, v) in m {
            let expected = v.as_str().unwrap_or("");
            if text_of(resolve_path(r, k)) != expected {
                return None;
            }
        }
    }
    let id = text_of(resolve_path(
        r,
        spec.get("id").and_then(|v| v.as_str()).unwrap_or(""),
    ));
    let browse = text_of(resolve_path(
        r,
        spec.get("browse").and_then(|v| v.as_str()).unwrap_or(""),
    ));
    let title = text_of(resolve_path(
        r,
        spec.get("title").and_then(|v| v.as_str()).unwrap_or(""),
    ))
    .trim()
    .to_string();
    if title.is_empty() {
        return None;
    }
    let require_id = spec
        .get("require_id")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    if require_id && id.is_empty() && browse.is_empty() {
        return None;
    }
    let url = if !id.is_empty() {
        spec.get("url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .replace("%s", &id)
    } else if !browse.is_empty() {
        spec.get("browse_url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .replace("%s", &browse)
    } else {
        String::new()
    };

    let mut out = json!({
        "type": spec.get("type").and_then(|v| v.as_str()).unwrap_or("item"),
        "id": id,
        "browseId": browse,
        "url": url,
        "title": title,
        "thumbnail": thumb_of(resolve_path(r, spec.get("thumb").and_then(|v| v.as_str()).unwrap_or(""))),
    });
    for f in ["channel", "duration", "published"] {
        let val = text_of(resolve_path(
            r,
            spec.get(f).and_then(|v| v.as_str()).unwrap_or(""),
        ))
        .trim()
        .to_string();
        out[f] = Value::String(val);
    }
    let live = live_marks.on_now(r);
    out["live"] = Value::Bool(live);
    if live {
        // Some layouts have the badge text ("LIVE") where the length would be.
        out["duration"] = Value::String(String::new());
    }
    if let Some(rd) = resolve_path(r, spec.get("read").and_then(|v| v.as_str()).unwrap_or("")) {
        if let Some(b) = rd.as_bool() {
            out["read"] = Value::Bool(b);
        }
    }
    Some(out)
}

fn collect(
    node: &Value,
    rends: &serde_json::Map<String, Value>,
    cont_paths: &[String],
    live_marks: &LiveMarks,
    items: &mut Vec<Value>,
    seen: &mut HashSet<String>,
    tok: &mut String,
) {
    match node {
        Value::Object(map) => {
            for cp in cont_paths {
                if let Some(t) = resolve_path(node, cp).and_then(|v| v.as_str()) {
                    if !t.is_empty() {
                        *tok = t.to_string();
                    }
                }
            }
            for (key, child) in map {
                if let Some(spec) = rends.get(key) {
                    if spec.is_object() && child.is_object() {
                        if let Some(it) = build_item(child, spec, live_marks) {
                            let k = format!(
                                "{}|{}|{}|{}",
                                it["type"].as_str().unwrap_or(""),
                                it["id"].as_str().unwrap_or(""),
                                it["browseId"].as_str().unwrap_or(""),
                                it["title"].as_str().unwrap_or("")
                            );
                            if seen.insert(k) {
                                items.push(it);
                            }
                            continue;
                        }
                    }
                }
                collect(child, rends, cont_paths, live_marks, items, seen, tok);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect(v, rends, cont_paths, live_marks, items, seen, tok);
            }
        }
        _ => {}
    }
}

/// HTTP 429 comes with `ok = true`: without this it would end as a parse failure, and the host app
/// would lose `retryable` and `retryAfterSec`.
fn rate_limited(r: &HttpResp) -> Option<FeedResult> {
    (r.status == 429).then(|| {
        feed_err(
            ErrorCode::RateLimited,
            "HTTP 429 rate limited",
            429,
            r.retry_after_sec,
        )
    })
}

pub fn is_transient(r: &HttpResp) -> bool {
    (!r.ok
        && matches!(
            r.err_code,
            ErrorCode::NoInternet | ErrorCode::NetworkTimeout | ErrorCode::ConnectionReset
        ))
        || (r.ok && matches!(r.status, 500 | 502 | 503 | 504))
}

fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

pub fn fetch_feed(feed: &str, cursor: &str, query: &str) -> FeedResult {
    let cfg = feed_rules(&get_rules());
    let name = feed.trim().to_ascii_lowercase();
    let Some(fs) = cfg
        .get("yt_feeds")
        .and_then(|v| v.get(&name))
        .filter(|v| v.is_object())
    else {
        return feed_err(
            ErrorCode::UnsupportedPlatform,
            format!("unknown feed: {}", name),
            0,
            0,
        );
    };

    let host_key = fs.get("host").and_then(|v| v.as_str()).unwrap_or("yt");
    let client_key = fs.get("client").and_then(|v| v.as_str()).unwrap_or("web");
    let host = cfg.get("yt_hosts").and_then(|v| v.get(host_key));
    let client = cfg.get("yt_web_clients").and_then(|v| v.get(client_key));
    let (Some(host), Some(client)) = (host, client) else {
        return feed_err(
            ErrorCode::ParseFailed,
            format!(
                "rules.json: yt_hosts/yt_web_clients missing for feed {}",
                name
            ),
            0,
            0,
        );
    };

    let api_base = host.get("api").and_then(|v| v.as_str()).unwrap_or("");
    let origin = host.get("origin").and_then(|v| v.as_str()).unwrap_or("");
    let auth_required = fs
        .get("auth")
        .and_then(|v| v.as_str())
        .unwrap_or("optional")
        == "required";

    let sess = yt_session_info();
    if auth_required && !(sess.has_apisid && sess.has_sid) {
        return feed_err(
            ErrorCode::LoginRequired,
            format!(
                "no YouTube session cookies loaded (missing: {})",
                sess.missing_essential.join(", ")
            ),
            0,
            0,
        );
    }

    let (hl, gl) = get_lang_country();
    let mut payload = json!({
        "context": {
            "client": {
                "clientName": client.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                "clientVersion": client.get("version").and_then(|v| v.as_str()).unwrap_or(""),
                "hl": hl,
                "gl": gl,
            }
        }
    });

    let c = cursor.trim();
    let q = query.trim();
    let cont_in_query = fs
        .get("cont_in_query")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let cont_keep_body = fs
        .get("cont_keep_body")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    if c.is_empty() || cont_keep_body {
        if let Some(body_obj) = fs.get("body").and_then(|v| v.as_object()) {
            for (k, v) in body_obj {
                if let Some(s) = v.as_str() {
                    if s.contains("%q") {
                        if q.is_empty() {
                            return feed_err(ErrorCode::InvalidUrl, "empty query", 0, 0);
                        }
                        payload[k] = Value::String(s.replace("%q", q));
                        continue;
                    }
                }
                payload[k] = v.clone();
            }
        }
    }

    let mut url = format!(
        "{}{}",
        api_base,
        fs.get("path").and_then(|v| v.as_str()).unwrap_or("browse")
    );
    if !c.is_empty() {
        if cont_in_query {
            let ce = pct_encode(c);
            url.push_str(&format!("&ctoken={}&continuation={}&type=next", ce, ce));
        } else {
            let param = fs
                .get("cont_param")
                .and_then(|v| v.as_str())
                .unwrap_or("continuation");
            payload[param] = Value::String(c.to_string());
        }
    }

    let body_str = payload.to_string();
    let max_b = cfg
        .get("yt_feed_max_bytes")
        .and_then(|v| v.as_u64())
        .unwrap_or(8 * 1024 * 1024) as usize;
    let rt = cfg.get("yt_feed_retry");
    let max_att = rt
        .and_then(|v| v.get("max_attempts"))
        .and_then(|v| v.as_u64())
        .unwrap_or(3)
        .clamp(1, 5) as usize;
    let base_ms = rt
        .and_then(|v| v.get("base_delay_ms"))
        .and_then(|v| v.as_u64())
        .unwrap_or(500)
        .max(100);

    let client_id = client.get("id").and_then(|v| v.as_str()).unwrap_or("1");
    let client_ver = client.get("version").and_then(|v| v.as_str()).unwrap_or("");
    let desk_ua = ua(&cfg, "desktop");

    let mut r = HttpResp::default();
    let mut sent_auth = false;
    for att in 0..max_att {
        let mut hdrs = vec![
            ("Content-Type".to_string(), "application/json".to_string()),
            ("Origin".to_string(), origin.to_string()),
            ("X-Origin".to_string(), origin.to_string()),
            ("Referer".to_string(), format!("{}/", origin)),
            ("X-YouTube-Client-Name".to_string(), client_id.to_string()),
            (
                "X-YouTube-Client-Version".to_string(),
                client_ver.to_string(),
            ),
        ];
        let auth = build_yt_auth_header(origin);
        sent_auth = !auth.is_empty();
        if sent_auth {
            hdrs.push(("Authorization".to_string(), auth));
            hdrs.push(("X-Goog-AuthUser".to_string(), "0".to_string()));
        }
        r = http_request(
            "POST", &url, &cfg, &body_str, &desk_ua, &hdrs, true, false, max_b,
        );
        if !is_transient(&r) || att + 1 == max_att {
            break;
        }
        thread::sleep(Duration::from_millis(base_ms * (1u64 << att)));
    }

    if !r.ok {
        return feed_err(r.err_code, r.err_detail, r.status, r.retry_after_sec);
    }
    if let Some(limited) = rate_limited(&r) {
        return limited;
    }
    match r.status {
        200 => {}
        401 => {
            return feed_err(
                ErrorCode::LoginRequired,
                "session expired or invalid cookies (HTTP 401)",
                401,
                0,
            )
        }
        403 => {
            if sent_auth {
                return feed_err(
                    ErrorCode::LoginRequired,
                    "session rejected (HTTP 403)",
                    403,
                    0,
                );
            }
            return feed_err(ErrorCode::HttpForbidden, "HTTP 403 forbidden", 403, 0);
        }
        301 | 302 | 303 | 307 | 308 => {
            return feed_err(
                ErrorCode::LoginRequired,
                "redirected to login (session expired)",
                r.status,
                0,
            )
        }
        404 | 410 => {
            return feed_err(
                ErrorCode::HttpNotFound,
                format!("HTTP {} not found", r.status),
                r.status,
                0,
            )
        }
        400 => {
            return feed_err(
                ErrorCode::ParseFailed,
                "HTTP 400: request rejected (check yt_web_clients/yt_feeds in rules.json)",
                400,
                0,
            )
        }
        _ => {
            return feed_err(
                ErrorCode::ParseFailed,
                format!("unexpected HTTP {}", r.status),
                r.status,
                0,
            )
        }
    }

    let Ok(j) = serde_json::from_str::<Value>(&r.body) else {
        return feed_err(
            ErrorCode::ParseFailed,
            "invalid JSON from innertube",
            200,
            0,
        );
    };

    let logged_out = j
        .get("responseContext")
        .and_then(|v| v.get("mainAppWebResponseContext"))
        .and_then(|v| v.get("loggedOut"))
        .and_then(|v| v.as_bool())
        .unwrap_or(!sent_auth);
    if auth_required && logged_out {
        return feed_err(
            ErrorCode::LoginRequired,
            "session expired (innertube reports loggedOut)",
            200,
            0,
        );
    }

    let cont_paths = string_list(&cfg, "yt_feed_continuations");
    let live_marks = LiveMarks::from_rules(&cfg);

    let Some(rends) = cfg.get("yt_feed_renderers").and_then(|v| v.as_object()) else {
        return feed_err(
            ErrorCode::ParseFailed,
            "rules.json: yt_feed_renderers missing",
            200,
            0,
        );
    };

    let mut items = Vec::new();
    let mut seen = HashSet::new();
    let mut tok = String::new();
    collect(
        &j,
        rends,
        &cont_paths,
        &live_marks,
        &mut items,
        &mut seen,
        &mut tok,
    );
    if tok == c {
        tok.clear();
    }

    FeedResult::ok(json!({
        "feed": name,
        "loggedIn": !logged_out,
        "count": items.len(),
        "hasMore": !tok.is_empty(),
        "nextCursor": tok,
        "items": items,
    }))
}

pub fn session_status_json() -> String {
    let s = yt_session_info();
    let ready = s.has_apisid && s.has_sid;
    let code = if ready {
        ErrorCode::Ok
    } else {
        ErrorCode::LoginRequired
    };
    json!({
        "ok": ready,
        "error": if ready { "" } else { "missing essential YouTube session cookies" },
        "errorCode": code as i32,
        "errorName": code.name(),
        "data": {
            "cookieCount": s.cookie_count,
            "hasSapisid": s.has_apisid,
            "hasSid": s.has_sid,
            "authReady": ready,
            "missingEssential": s.missing_essential,
            "missingRecommended": Vec::<String>::new(),
        }
    })
    .to_string()
}

pub fn new_cpn() -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_";
    let mut rng = rand::thread_rng();
    let mut out = String::with_capacity(16);
    for _ in 0..16 {
        let idx = rng.gen_range(0..64);
        out.push(ALPHABET[idx] as char);
    }
    out
}

pub fn is_video_id(id: &str) -> bool {
    id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn build_stats_url(base_url: &str, cpn: &str, pos_sec: f64, full: bool) -> String {
    let Ok(mut u) = Url::parse(base_url) else {
        return String::new();
    };
    let h = u.host_str().unwrap_or("").to_ascii_lowercase();
    if u.scheme() != "https" || !(h == "youtube.com" || h.ends_with(".youtube.com")) {
        return String::new();
    }
    let mut pairs: Vec<(String, String)> = u
        .query_pairs()
        .filter(|(k, _)| {
            let ks = k.as_ref();
            !matches!(ks, "ver" | "cpn" | "cmt" | "el") && (!full || !matches!(ks, "st" | "et"))
        })
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();

    let cmt = format!("{:.3}", pos_sec.max(0.0));
    pairs.push(("ver".to_string(), "2".to_string()));
    pairs.push(("cpn".to_string(), cpn.to_string()));
    pairs.push(("cmt".to_string(), cmt.clone()));
    pairs.push(("el".to_string(), "detailpage".to_string()));
    if full {
        pairs.push(("st".to_string(), "0".to_string()));
        pairs.push(("et".to_string(), cmt));
    }

    u.query_pairs_mut().clear().extend_pairs(&pairs);
    u.to_string()
}

pub fn mark_watched(video_id: &str, pos_sec: f64, dur_sec: f64) -> FeedResult {
    if !is_video_id(video_id) {
        return feed_err(ErrorCode::InvalidUrl, "invalid video id", 0, 0);
    }
    let sess = yt_session_info();
    if !(sess.has_apisid && sess.has_sid) {
        return feed_err(
            ErrorCode::LoginRequired,
            "no YouTube session cookies loaded",
            0,
            0,
        );
    }
    let cfg = feed_rules(&get_rules());
    let host = cfg.get("yt_hosts").and_then(|v| v.get("yt"));
    let client = cfg.get("yt_web_clients").and_then(|v| v.get("web"));
    let (Some(host), Some(client)) = (host, client) else {
        return feed_err(
            ErrorCode::ParseFailed,
            "rules.json: yt_hosts/yt_web_clients missing",
            0,
            0,
        );
    };
    let origin = host
        .get("origin")
        .and_then(|v| v.as_str())
        .unwrap_or("https://www.youtube.com");
    let (hl, gl) = get_lang_country();
    let body = json!({
        "context": {
            "client": {
                "clientName": client.get("name").and_then(|v| v.as_str()).unwrap_or("WEB"),
                "clientVersion": client.get("version").and_then(|v| v.as_str()).unwrap_or(""),
                "hl": hl,
                "gl": gl,
            }
        },
        "videoId": video_id,
        "playbackContext": {
            "contentPlaybackContext": {
                "html5Preference": "HTML5_PREF_WANTS"
            }
        },
        "racyCheckOk": true,
        "contentCheckOk": true,
    })
    .to_string();

    let mut hdrs = vec![
        ("Content-Type".to_string(), "application/json".to_string()),
        ("Origin".to_string(), origin.to_string()),
        ("X-Origin".to_string(), origin.to_string()),
        (
            "Referer".to_string(),
            format!("{}/watch?v={}", origin, video_id),
        ),
        (
            "X-YouTube-Client-Name".to_string(),
            client
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("1")
                .to_string(),
        ),
        (
            "X-YouTube-Client-Version".to_string(),
            client
                .get("version")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
        ),
    ];
    let auth = build_yt_auth_header(origin);
    if !auth.is_empty() {
        hdrs.push(("Authorization".to_string(), auth));
        hdrs.push(("X-Goog-AuthUser".to_string(), "0".to_string()));
    }
    let max_b = cfg
        .get("yt_feed_max_bytes")
        .and_then(|v| v.as_u64())
        .unwrap_or(8 * 1024 * 1024) as usize;
    let url = format!(
        "{}player?prettyPrint=false",
        host.get("api").and_then(|v| v.as_str()).unwrap_or("")
    );
    let desk_ua = ua(&cfg, "desktop");
    let r = http_request(
        "POST", &url, &cfg, &body, &desk_ua, &hdrs, true, false, max_b,
    );
    if !r.ok {
        return feed_err(r.err_code, r.err_detail, r.status, r.retry_after_sec);
    }
    if let Some(limited) = rate_limited(&r) {
        return limited;
    }
    if matches!(r.status, 401 | 403) {
        return feed_err(ErrorCode::LoginRequired, "session rejected", r.status, 0);
    }
    if r.status != 200 {
        return feed_err(
            ErrorCode::ParseFailed,
            format!("unexpected HTTP {}", r.status),
            r.status,
            0,
        );
    }
    let Ok(j) = serde_json::from_str::<Value>(&r.body) else {
        return feed_err(ErrorCode::ParseFailed, "invalid JSON from player", 200, 0);
    };
    if j.get("responseContext")
        .and_then(|v| v.get("mainAppWebResponseContext"))
        .and_then(|v| v.get("loggedOut"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return feed_err(
            ErrorCode::LoginRequired,
            "session expired (innertube reports loggedOut)",
            200,
            0,
        );
    }

    let pt = j.get("playbackTracking").unwrap_or(&Value::Null);
    let cpn = new_cpn();
    let pos = if dur_sec > 0.0 {
        pos_sec.min(dur_sec)
    } else {
        pos_sec
    };
    let mut sent = 0;
    let ping_hdrs = vec![
        ("Origin".to_string(), origin.to_string()),
        (
            "Referer".to_string(),
            format!("{}/watch?v={}", origin, video_id),
        ),
    ];
    for (key, full) in [
        ("videostatsPlaybackUrl", false),
        ("videostatsWatchtimeUrl", true),
    ] {
        let base_u = pt
            .get(key)
            .and_then(|v| v.get("baseUrl"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let stat_u = build_stats_url(base_u, &cpn, pos, full);
        if stat_u.is_empty() {
            continue;
        }
        let pr = http_request(
            "GET", &stat_u, &cfg, "", &desk_ua, &ping_hdrs, true, false, 0,
        );
        if pr.ok && (200..300).contains(&pr.status) {
            sent += 1;
        }
    }
    if sent == 0 {
        return feed_err(
            ErrorCode::NoMediaFound,
            "no playback tracking accepted",
            200,
            0,
        );
    }
    FeedResult::ok(json!({ "videoId": video_id, "pings": sent }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::embedded_rules;

    fn items(page: Value) -> Vec<Value> {
        let cfg = embedded_rules();
        let (mut items, mut seen, mut tok) = (Vec::new(), HashSet::new(), String::new());
        collect(
            &page,
            cfg["yt_feed_renderers"].as_object().unwrap(),
            &string_list(cfg, "yt_feed_continuations"),
            &LiveMarks::from_rules(cfg),
            &mut items,
            &mut seen,
            &mut tok,
        );
        items
    }

    #[test]
    fn http_429_stays_retryable_with_its_wait() {
        let r = HttpResp {
            ok: true,
            status: 429,
            retry_after_sec: 33,
            ..Default::default()
        };
        let e = rate_limited(&r).unwrap();
        assert_eq!((e.code, e.retry_after_sec), (ErrorCode::RateLimited, 33));
        assert!(rate_limited(&HttpResp::default()).is_none());
    }

    #[test]
    fn live_comes_from_the_badge_and_never_from_the_title() {
        let found = items(json!([
            {"videoRenderer": {"videoId": "aaaaaaaaaaa", "title": {"simpleText": "lofi radio"},
                "badges": [{"metadataBadgeRenderer": {"style": "BADGE_STYLE_TYPE_LIVE_NOW", "label": "LIVE"}}]}},
            {"lockupViewModel": {"contentType": "LOCKUP_CONTENT_TYPE_VIDEO", "contentId": "bbbbbbbbbbb",
                "metadata": {"lockupMetadataViewModel": {"title": {"content": "Station"}}},
                "contentImage": {"thumbnailViewModel": {"overlays": [{"thumbnailBottomOverlayViewModel": {"badges": [
                    {"thumbnailBadgeViewModel": {"text": "LIVE", "badgeStyle": "THUMBNAIL_OVERLAY_BADGE_STYLE_LIVE"}}
                ]}}]}}}},
            {"musicResponsiveListItemRenderer": {"playlistItemData": {"videoId": "ccccccccccc"},
                "flexColumns": [{"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "24h"}]}}}],
                "badges": [{"liveBadgeRenderer": {"label": {"runs": [{"text": "STATION"}]}}}]}},
            {"videoRenderer": {"videoId": "ddddddddddd", "title": {"simpleText": "Song (Ao Vivo) LIVE"},
                "lengthText": {"simpleText": "3:20"}, "badges": [{"metadataBadgeRenderer": {"style": "BADGE_STYLE_TYPE_SIMPLE"}}]}}
        ]));
        let live: Vec<bool> = found.iter().map(|i| i["live"].as_bool().unwrap()).collect();
        assert_eq!(live, [true, true, true, false]);
        assert_eq!(found[1]["duration"], "", "the badge is not a length");
        assert_eq!(found[3]["duration"], "3:20");
    }

    #[test]
    fn live_page_tells_what_is_on_from_what_is_awaited() {
        let video = |id: &str, style: &str| {
            json!({"videoId": id.repeat(11), "title": {"simpleText": "LIVE"}, "lengthText": {"simpleText": "LIVE"},
                "thumbnailOverlays": [{"thumbnailOverlayTimeStatusRenderer": {"text": {"simpleText": "LIVE"}, "style": style}}]})
        };
        let mut awaited = video("c", "LIVE");
        awaited["upcomingEventData"] = json!({"startTime": "1798227701"});
        let found = items(json!([
            {"videoRenderer": video("a", "LIVE")},
            {"videoRenderer": video("b", "DEFAULT")},
            {"videoRenderer": awaited},
            {"videoRenderer": video("d", "UPCOMING")}
        ]));
        let live: Vec<bool> = found.iter().map(|i| i["live"].as_bool().unwrap()).collect();
        assert_eq!(live, [true, false, false, false]);
        assert_eq!(found[0]["duration"], "");
    }

    #[test]
    fn without_marks_nothing_is_live() {
        let badge = json!({"badges": [{"liveBadgeRenderer": {}}]});
        assert!(!is_live(&badge, &string_list(&json!({}), "yt_live_marks")));
        assert!(!is_live(&Value::Null, &["liveBadgeRenderer".into()]));
    }

    #[test]
    fn live_search_needs_a_query() {
        assert_eq!(fetch_feed("live_search", "", " ").error, "empty query");
        assert_eq!(fetch_feed("shorts_search", "", " ").error, "empty query");
    }
}
