use once_cell::sync::Lazy;
use rand::Rng;
use reqwest::blocking::Client;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::redirect::Policy;
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::io::Read;
use std::sync::{Mutex, RwLock};
use std::time::Duration;
use url::Url;

use crate::config::{
    get_meta_snapshot, get_update_url, now_epoch_f64, save_rules_meta, update_rules_from_json,
};
use crate::locale::build_accept_language;
use crate::types::ErrorCode;

#[derive(Debug, Clone, Default)]
pub struct HttpResp {
    pub ok: bool,
    pub status: i32,
    pub win_error: i32,
    pub err_code: ErrorCode,
    pub err_detail: String,
    pub body: String,
    pub final_url: String,
    pub etag: String,
    pub location: String,
    pub retry_after_sec: i32,
}

impl Default for ErrorCode {
    fn default() -> Self {
        ErrorCode::Ok
    }
}

#[derive(Debug, Clone)]
struct TokenBucket {
    tokens: f64,
    last_refill: f64,
    cooldown_until: f64,
}

#[derive(Debug, Clone, Default)]
pub struct YtSessionInfo {
    pub cookie_count: usize,
    pub has_apisid: bool,
    pub has_sid: bool,
    pub missing_essential: Vec<String>,
}

static CUSTOM_UA: Lazy<RwLock<String>> = Lazy::new(|| RwLock::new(String::new()));
static BUCKETS: Lazy<Mutex<HashMap<String, TokenBucket>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static COOKIE_JAR: Lazy<Mutex<HashMap<String, HashMap<String, String>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static HTTP_CLIENTS: Lazy<Mutex<HashMap<u64, Client>>> = Lazy::new(|| Mutex::new(HashMap::new()));

pub fn set_user_agent(ua: &str) {
    if let Ok(mut g) = CUSTOM_UA.write() {
        *g = ua.trim().to_string();
    }
}

pub fn get_custom_ua() -> String {
    CUSTOM_UA.read().map(|g| g.clone()).unwrap_or_default()
}

pub fn root_domain(host: &str) -> String {
    let h = host.to_lowercase();
    let parts: Vec<&str> = h.split('.').collect();
    let n = parts.len();
    // Sufixos como "com.br"/"co.uk" não são um site: sem isto, sites distintos dividiriam cookies.
    if n >= 3
        && parts[n - 1].len() == 2
        && matches!(
            parts[n - 2],
            "com" | "co" | "org" | "net" | "gov" | "edu" | "ac"
        )
    {
        parts[n - 3..].join(".")
    } else if n >= 2 {
        format!("{}.{}", parts[n - 2], parts[n - 1])
    } else {
        h
    }
}

pub fn resolve_cookie_domain(platform: &str) -> String {
    match platform.trim().to_lowercase().as_str() {
        "youtube" | "yt" | "youtube_music" | "ytm" => "youtube.com".to_string(),
        "tiktok" => "tiktok.com".to_string(),
        "instagram" | "ig" => "instagram.com".to_string(),
        "kwai" => "kwai.com".to_string(),
        "twitter" | "x" => "x.com".to_string(),
        "facebook" | "fb" => "facebook.com".to_string(),
        "reddit" => "reddit.com".to_string(),
        other => root_domain(other),
    }
}

pub fn clear_domain_cookies(domain: &str) {
    let dom = root_domain(domain);
    if let Ok(mut jar) = COOKIE_JAR.lock() {
        jar.remove(&dom);
    }
}

pub fn get_domain_cookie_header(domain: &str) -> String {
    let dom = root_domain(domain);
    let jar = match COOKIE_JAR.lock() {
        Ok(j) => j,
        Err(_) => return String::new(),
    };
    let Some(map) = jar.get(&dom) else {
        return String::new();
    };
    map.iter()
        .map(|(k, v)| format!("{}={}", k, v))
        .collect::<Vec<_>>()
        .join("; ")
}

pub fn dump_domain_cookies(domain: &str) -> String {
    let dom = root_domain(domain);
    let jar = match COOKIE_JAR.lock() {
        Ok(j) => j,
        Err(_) => return String::new(),
    };
    let Some(map) = jar.get(&dom) else {
        return String::new();
    };
    let mut lines: Vec<String> = map.iter().map(|(k, v)| format!("{}\t{}", k, v)).collect();
    lines.sort();
    let mut out = lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

pub fn set_cookies_text(platform: &str, raw: &str) -> usize {
    let def_dom = resolve_cookie_domain(platform);
    let mut count = 0usize;
    let Ok(mut jar) = COOKIE_JAR.lock() else {
        return 0;
    };

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('#') && !trimmed.starts_with("#HttpOnly_") {
            continue;
        }
        let clean_line = trimmed.strip_prefix("#HttpOnly_").unwrap_or(trimmed);
        let cols: Vec<&str> = clean_line.split('\t').collect();
        if cols.len() >= 7 {
            let dom = root_domain(cols[0].trim_start_matches('.'));
            let name = cols[5].trim();
            let val = cols[6].trim();
            if !dom.is_empty() && !name.is_empty() && !val.is_empty() {
                jar.entry(dom)
                    .or_default()
                    .insert(name.to_string(), val.to_string());
                count += 1;
            }
        } else {
            // Header style: [Cookie:] k=v; k2=v2
            let hdr_body = match trimmed.get(..7) {
                Some(p) if p.eq_ignore_ascii_case("cookie:") => trimmed[7..].trim(),
                _ => trimmed,
            };
            for part in hdr_body.split(';') {
                if let Some((k, v)) = part.split_once('=') {
                    let name = k.trim();
                    let val = v.trim();
                    if !name.is_empty() && !val.is_empty() && !def_dom.is_empty() {
                        jar.entry(def_dom.clone())
                            .or_default()
                            .insert(name.to_string(), val.to_string());
                        count += 1;
                    }
                }
            }
        }
    }
    count
}

pub fn yt_session_info() -> YtSessionInfo {
    let mut info = YtSessionInfo::default();
    let jar = match COOKIE_JAR.lock() {
        Ok(j) => j,
        Err(_) => {
            info.missing_essential = vec!["SAPISID".into(), "SID".into()];
            return info;
        }
    };
    if let Some(map) = jar.get("youtube.com") {
        info.cookie_count = map.len();
        info.has_apisid = map.contains_key("SAPISID") || map.contains_key("__Secure-3PAPISID");
        info.has_sid = map.contains_key("SID") || map.contains_key("__Secure-3PSID");
    }
    if !info.has_apisid {
        info.missing_essential.push("SAPISID".into());
    }
    if !info.has_sid {
        info.missing_essential.push("SID".into());
    }
    info
}

pub fn build_yt_auth_header(origin: &str) -> String {
    let sapisid = {
        let Ok(jar) = COOKIE_JAR.lock() else {
            return String::new();
        };
        let Some(map) = jar.get("youtube.com") else {
            return String::new();
        };
        map.get("SAPISID")
            .or_else(|| map.get("__Secure-3PAPISID"))
            .cloned()
            .unwrap_or_default()
    };
    if sapisid.is_empty() {
        return String::new();
    }
    let ts = now_epoch_f64() as i64;
    let input = format!("{} {} {}", ts, sapisid, origin);
    let mut hasher = Sha1::new();
    hasher.update(input.as_bytes());
    let digest = hasher.finalize();
    let hex: String = digest.iter().map(|b| format!("{:02x}", b)).collect();
    format!("SAPISIDHASH {}_{}", ts, hex)
}

fn acquire_rate_slot(host: &str, cfg: &Value) -> Result<(), i32> {
    let dom = root_domain(host);
    let rl = cfg.get("rate_limit");
    let burst = rl
        .and_then(|r| r.get("burst_capacity"))
        .and_then(|v| v.as_f64())
        .unwrap_or(6.0);
    let refill = rl
        .and_then(|r| r.get("refill_per_sec"))
        .and_then(|v| v.as_f64())
        .unwrap_or(2.0);
    let j_min = rl
        .and_then(|r| r.get("jitter_min_ms"))
        .and_then(|v| v.as_i64())
        .unwrap_or(200);
    let j_max = rl
        .and_then(|r| r.get("jitter_max_ms"))
        .and_then(|v| v.as_i64())
        .unwrap_or(600);

    let now = now_epoch_f64();
    let mut wait_ms = 0i64;
    {
        let mut map = BUCKETS.lock().unwrap_or_else(|e| e.into_inner());
        let b = map.entry(dom).or_insert(TokenBucket {
            tokens: burst,
            last_refill: now,
            cooldown_until: 0.0,
        });
        if b.cooldown_until > now {
            let rem = (b.cooldown_until - now) as i32 + 1;
            return Err(rem);
        }
        let elapsed = (now - b.last_refill).max(0.0);
        b.tokens = burst.min(b.tokens + elapsed * refill);
        b.last_refill = now;
        if b.tokens >= 1.0 {
            b.tokens -= 1.0;
        } else {
            let hi = j_max.max(j_min);
            wait_ms = rand::thread_rng().gen_range(j_min..=hi);
        }
    }
    if wait_ms > 0 {
        std::thread::sleep(Duration::from_millis(wait_ms as u64));
    }
    Ok(())
}

fn set_domain_cooldown_429(host: &str, retry_sec: i32) {
    let dom = root_domain(host);
    let now = now_epoch_f64();
    if let Ok(mut map) = BUCKETS.lock() {
        let b = map.entry(dom).or_insert(TokenBucket {
            tokens: 0.0,
            last_refill: now,
            cooldown_until: 0.0,
        });
        b.cooldown_until = now + (retry_sec.max(5) as f64);
        b.tokens = 0.0;
    }
}

fn get_client(timeout_sec: u64) -> Result<Client, HttpResp> {
    let mut map = HTTP_CLIENTS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = map.get(&timeout_sec) {
        return Ok(c.clone());
    }
    let client = Client::builder()
        .timeout(Duration::from_secs(timeout_sec))
        .connect_timeout(Duration::from_secs(timeout_sec.min(6)))
        .redirect(Policy::none())
        .pool_max_idle_per_host(8)
        .tcp_keepalive(Duration::from_secs(30))
        .build()
        .map_err(|e| HttpResp {
            err_code: ErrorCode::Internal,
            err_detail: format!("reqwest client build failed: {}", e),
            ..Default::default()
        })?;
    map.insert(timeout_sec, client.clone());
    Ok(client)
}

fn classify_reqwest_err(e: &reqwest::Error) -> (ErrorCode, String) {
    let msg = e.to_string();
    let low = msg.to_lowercase();
    if e.is_timeout() || low.contains("timed out") {
        (ErrorCode::NetworkTimeout, "HTTP timeout".to_string())
    } else if low.contains("tls")
        || low.contains("certificate")
        || low.contains("handshake")
        || low.contains("ssl")
    {
        (ErrorCode::SslTls, format!("TLS/SSL failure: {}", msg))
    } else if low.contains("reset") || low.contains("broken pipe") || low.contains("eof") {
        (
            ErrorCode::ConnectionReset,
            format!("connection reset: {}", msg),
        )
    } else if e.is_connect() || low.contains("dns") || low.contains("resolve") {
        (
            ErrorCode::NoInternet,
            format!("connection/DNS failed: {}", msg),
        )
    } else {
        (ErrorCode::NoInternet, format!("network error: {}", msg))
    }
}

/// A body that stalls is a timeout, not a reset: a reset is asked again at once, which would
/// double the wait.
fn is_read_timeout(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::TimedOut
        || e.get_ref()
            .and_then(|inner| inner.downcast_ref::<reqwest::Error>())
            .is_some_and(reqwest::Error::is_timeout)
}

/// O servidor apaga cookies com Max-Age=0 ou com uma data de validade em 1970.
fn is_cookie_removal(set_cookie: &str) -> bool {
    set_cookie.split(';').skip(1).any(|attr| {
        let a = attr.trim().to_ascii_lowercase();
        a == "max-age=0"
            || a.starts_with("max-age=-")
            || (a.starts_with("expires=") && a.contains("1970"))
    })
}

/// Versão principal do Chrome no User-Agent, para o Sec-Ch-Ua dizer a mesma coisa.
fn chrome_major(ua: &str) -> Option<&str> {
    let rest = ua.split("Chrome/").nth(1)?;
    let major = rest.split(|c: char| !c.is_ascii_digit()).next()?;
    (!major.is_empty()).then_some(major)
}

fn store_set_cookies(dom: &str, headers: &HeaderMap) {
    let mut updates: Vec<(String, String, bool)> = Vec::new();
    for val in headers.get_all(reqwest::header::SET_COOKIE) {
        if let Ok(s) = val.to_str() {
            let first = s.split(';').next().unwrap_or("").trim();
            if let Some((k, v)) = first.split_once('=') {
                let name = k.trim().to_string();
                let value = v.trim().to_string();
                if !name.is_empty() {
                    let del = value.is_empty() || is_cookie_removal(s);
                    updates.push((name, value, del));
                }
            }
        }
    }
    if updates.is_empty() {
        return;
    }
    if let Ok(mut jar) = COOKIE_JAR.lock() {
        let entry = jar.entry(dom.to_string()).or_default();
        for (k, v, del) in updates {
            if del {
                entry.remove(&k);
            } else {
                entry.insert(k, v);
            }
        }
    }
}

fn do_single_hop(
    method: &str,
    target_url: &str,
    body: &str,
    ua_str: &str,
    hdrs: &[(String, String)],
    timeout_sec: u64,
    max_bytes: usize,
    use_jar: bool,
) -> HttpResp {
    let Ok(parsed_url) = Url::parse(target_url) else {
        return HttpResp {
            err_code: ErrorCode::InvalidUrl,
            err_detail: "invalid url".into(),
            ..Default::default()
        };
    };
    let host = parsed_url.host_str().unwrap_or("");
    let dom = root_domain(host);

    let client = match get_client(timeout_sec) {
        Ok(c) => c,
        Err(e) => return e,
    };

    let custom = get_custom_ua();
    let eff_ua = if !custom.is_empty() {
        custom
    } else if !ua_str.is_empty() {
        ua_str.to_string()
    } else {
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/133.0.0.0 Safari/537.36".to_string()
    };

    let mut req_headers = HeaderMap::new();
    if let Ok(v) = HeaderValue::from_str(&eff_ua) {
        req_headers.insert(reqwest::header::USER_AGENT, v);
    }
    if let Ok(v) = HeaderValue::from_str(&build_accept_language()) {
        req_headers.insert(reqwest::header::ACCEPT_LANGUAGE, v);
    }

    // Browser Chrome client hints when mimicking desktop Chrome
    if let Some(major) = chrome_major(&eff_ua).filter(|_| eff_ua.contains("Windows NT")) {
        let brands =
            format!(r#""Chromium";v="{major}", "Google Chrome";v="{major}", "Not(A:Brand";v="99""#);
        if let Ok(v) = HeaderValue::from_str(&brands) {
            req_headers.insert(HeaderName::from_static("sec-ch-ua"), v);
        }
        req_headers.insert(
            HeaderName::from_static("sec-ch-ua-mobile"),
            HeaderValue::from_static("?0"),
        );
        req_headers.insert(
            HeaderName::from_static("sec-ch-ua-platform"),
            HeaderValue::from_static("\"Windows\""),
        );
    }

    let mut has_explicit_cookie = false;
    for (k, v) in hdrs {
        if k.eq_ignore_ascii_case("cookie") {
            has_explicit_cookie = true;
        }
        if let (Ok(hn), Ok(hv)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            req_headers.insert(hn, hv);
        }
    }

    if use_jar && !has_explicit_cookie {
        let jar_ck = get_domain_cookie_header(host);
        if !jar_ck.is_empty() {
            if let Ok(hv) = HeaderValue::from_str(&jar_ck) {
                req_headers.insert(reqwest::header::COOKIE, hv);
            }
        }
    }

    let m = match method.to_uppercase().as_str() {
        "POST" => reqwest::Method::POST,
        "HEAD" => reqwest::Method::HEAD,
        _ => reqwest::Method::GET,
    };

    let mut rb = client.request(m, target_url).headers(req_headers);
    if !body.is_empty() {
        rb = rb.body(body.to_string());
    }

    let mut resp = match rb.send() {
        Ok(r) => r,
        Err(e) => {
            let (code, detail) = classify_reqwest_err(&e);
            return HttpResp {
                err_code: code,
                err_detail: detail,
                ..Default::default()
            };
        }
    };

    let status = resp.status().as_u16() as i32;
    let etag = resp
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let location = resp
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    if status == 429 {
        let ra = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<i32>().ok())
            .unwrap_or(0);
        return HttpResp {
            ok: true,
            status: 429,
            err_code: ErrorCode::RateLimited,
            err_detail: "HTTP 429 rate limited".into(),
            final_url: target_url.to_string(),
            etag,
            location,
            retry_after_sec: ra.max(0),
            ..Default::default()
        };
    }

    if use_jar {
        store_set_cookies(&dom, resp.headers());
    }

    let mut buf = Vec::new();
    let mut chunk = [0u8; 32 * 1024];
    loop {
        match resp.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if buf.len() + n > max_bytes {
                    return HttpResp {
                        ok: false,
                        status,
                        err_code: ErrorCode::ResponseTooLarge,
                        err_detail: "response exceeded memory limit".into(),
                        final_url: target_url.to_string(),
                        ..Default::default()
                    };
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            Err(e) => {
                let err_code = if is_read_timeout(&e) {
                    ErrorCode::NetworkTimeout
                } else {
                    ErrorCode::ConnectionReset
                };
                return HttpResp {
                    ok: false,
                    status,
                    err_code,
                    err_detail: format!("read body failed: {}", e),
                    final_url: target_url.to_string(),
                    ..Default::default()
                };
            }
        }
    }

    HttpResp {
        ok: true,
        status,
        win_error: 0,
        err_code: ErrorCode::Ok,
        err_detail: String::new(),
        body: String::from_utf8_lossy(&buf).into_owned(),
        final_url: target_url.to_string(),
        etag,
        location,
        retry_after_sec: 0,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn http_request(
    method: &str,
    target_url: &str,
    cfg: &Value,
    body: &str,
    ua_str: &str,
    hdrs: &[(String, String)],
    use_jar: bool,
    follow_redirects: bool,
    max_bytes_override: usize,
) -> HttpResp {
    request_with_policy(
        method,
        target_url,
        cfg,
        body,
        ua_str,
        hdrs,
        use_jar,
        follow_redirects,
        max_bytes_override,
        true,
    )
}

/// [`http_request`] with the choice of not repeating a request whose answer was lost: the server
/// may have already carried it out (posted the comment, created the playlist).
#[allow(clippy::too_many_arguments)]
pub(crate) fn request_with_policy(
    method: &str,
    target_url: &str,
    cfg: &Value,
    body: &str,
    ua_str: &str,
    hdrs: &[(String, String)],
    use_jar: bool,
    follow_redirects: bool,
    max_bytes_override: usize,
    repeatable: bool,
) -> HttpResp {
    let timeout_sec = cfg
        .get("http_timeout_sec")
        .and_then(|v| v.as_u64())
        .unwrap_or(10)
        .clamp(2, 30);
    let max_bytes = if max_bytes_override > 0 {
        max_bytes_override
    } else {
        cfg.get("max_response_bytes")
            .and_then(|v| v.as_u64())
            .unwrap_or(4 * 1024 * 1024) as usize
    };

    let mut cur_url = target_url.to_string();
    let mut cur_meth = method.to_string();
    let mut cur_body = body.to_string();
    let mut cur_hdrs: Vec<(String, String)> = hdrs.to_vec();

    for _hop in 0..=6 {
        let Ok(u) = Url::parse(&cur_url) else {
            return HttpResp {
                err_code: ErrorCode::InvalidUrl,
                err_detail: "invalid url".into(),
                ..Default::default()
            };
        };
        let host = u.host_str().unwrap_or("");
        if let Err(wait_sec) = acquire_rate_slot(host, cfg) {
            return HttpResp {
                ok: false,
                status: 429,
                err_code: ErrorCode::RateLimited,
                err_detail: "domain in 429 cooldown".into(),
                retry_after_sec: wait_sec,
                ..Default::default()
            };
        }

        let mut res = do_single_hop(
            &cur_meth,
            &cur_url,
            &cur_body,
            ua_str,
            &cur_hdrs,
            timeout_sec,
            max_bytes,
            use_jar,
        );
        if repeatable
            && ((!res.ok && res.err_code == ErrorCode::ConnectionReset)
                || (res.ok && matches!(res.status, 502 | 503 | 504)))
        {
            if res.ok {
                std::thread::sleep(Duration::from_millis(180));
            }
            res = do_single_hop(
                &cur_meth,
                &cur_url,
                &cur_body,
                ua_str,
                &cur_hdrs,
                timeout_sec,
                max_bytes,
                use_jar,
            );
        }

        if res.status == 429 {
            let def429 = cfg
                .get("rate_limit")
                .and_then(|r| r.get("cooldown_429_default_sec"))
                .and_then(|v| v.as_i64())
                .unwrap_or(15) as i32;
            let ra = if res.retry_after_sec > 0 {
                res.retry_after_sec
            } else {
                def429
            };
            set_domain_cooldown_429(host, ra);
            res.retry_after_sec = ra;
            return res;
        }

        if !res.ok {
            return res;
        }

        if follow_redirects
            && matches!(res.status, 301 | 302 | 303 | 307 | 308)
            && !res.location.is_empty()
        {
            let Ok(next_u) = u.join(&res.location) else {
                return res;
            };
            let next_host = next_u.host_str().unwrap_or("");
            if root_domain(next_host) != root_domain(host) {
                cur_hdrs.retain(|(k, _)| {
                    !matches!(
                        k.to_lowercase().as_str(),
                        "cookie" | "authorization" | "referer" | "origin" | "x-ig-app-id"
                    )
                });
            }
            if matches!(res.status, 301 | 302 | 303) && cur_meth.eq_ignore_ascii_case("POST") {
                cur_meth = "GET".into();
                cur_body.clear();
            }
            cur_url = next_u.to_string();
            continue;
        }
        return res;
    }

    HttpResp {
        ok: false,
        err_code: ErrorCode::ParseFailed,
        err_detail: "too many redirects".into(),
        ..Default::default()
    }
}

pub fn try_silent_rules_update(cfg: &Value, is_fail_check: bool) -> bool {
    let url = get_update_url(cfg);
    if !crate::rules_guard::is_safe_source(&url) {
        return false;
    }
    let m = get_meta_snapshot();
    let now = now_epoch_f64();
    if is_fail_check {
        let cd = cfg
            .get("rate_limit")
            .and_then(|r| r.get("rules_check_cooldown_sec"))
            .and_then(|v| v.as_f64())
            .unwrap_or(1200.0);
        if m.last_fail_check > 0.0 && (now - m.last_fail_check) < cd {
            return false;
        }
    } else if m.last_check > 0.0 && (now - m.last_check) < 86400.0 {
        return false;
    }

    let mut hdrs = Vec::new();
    if !m.etag.is_empty() {
        hdrs.push(("If-None-Match".into(), m.etag.clone()));
    }
    let ua_str = cfg
        .get("user_agents")
        .and_then(|u| u.get("desktop"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let r = http_request("GET", &url, cfg, "", ua_str, &hdrs, false, true, 0);
    if is_fail_check {
        save_rules_meta(0.0, "", now);
    }
    if r.ok && r.status == 304 {
        save_rules_meta(now, "", 0.0);
        return false;
    }
    if r.ok && r.status == 200 && !r.body.is_empty() {
        return update_rules_from_json(&r.body, true, &r.etag);
    }
    false
}

pub fn shutdown_http() {
    // Encerrar um cliente espera a thread de rede dele: só depois de soltar a trava.
    let old = std::mem::take(&mut *HTTP_CLIENTS.lock().unwrap_or_else(|e| e.into_inner()));
    drop(old);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// Local server that always sends `answer` and keeps the connection open. Counts requests.
    fn server(answer: &'static str) -> (String, Arc<AtomicUsize>) {
        use std::io::{BufRead, BufReader, Write};
        let srv = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", srv.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let seen = hits.clone();
        std::thread::spawn(move || {
            let mut open = Vec::new();
            for mut c in srv.incoming().flatten() {
                let mut lines = BufReader::new(c.try_clone().unwrap()).lines();
                while lines.next().is_some_and(|l| l.is_ok_and(|l| !l.is_empty())) {}
                seen.fetch_add(1, Ordering::SeqCst);
                let _ = c.write_all(answer.as_bytes());
                open.push(c);
            }
        });
        (url, hits)
    }

    fn post(url: &str, repeatable: bool) -> HttpResp {
        let cfg = serde_json::json!({"http_timeout_sec": 2});
        request_with_policy("POST", url, &cfg, "", "t", &[], false, false, 0, repeatable)
    }

    #[test]
    fn only_a_repeatable_request_is_sent_twice() {
        let answer = "HTTP/1.1 503 X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        for (repeatable, expected) in [(true, 2), (false, 1)] {
            let (url, hits) = server(answer);
            assert_eq!(post(&url, repeatable).status, 503);
            assert_eq!(hits.load(Ordering::SeqCst), expected);
        }
    }

    #[test]
    fn stalled_body_is_a_timeout_and_is_not_asked_again() {
        let (url, hits) = server("HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nabc");
        assert_eq!(post(&url, true).err_code, ErrorCode::NetworkTimeout);
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn root_domain_separa_sites_com_br() {
        assert_eq!(root_domain("www.youtube.com"), "youtube.com");
        assert_eq!(root_domain("m.loja.com.br"), "loja.com.br");
        assert_ne!(root_domain("a.com.br"), root_domain("b.com.br"));
    }

    #[test]
    fn cookies_expirados_saem_do_jar() {
        let dom = "teste-cookies.example";
        let mut h = HeaderMap::new();
        h.append(
            "set-cookie",
            HeaderValue::from_static("A=1; Path=/; Max-Age=3600"),
        );
        h.append(
            "set-cookie",
            HeaderValue::from_static("B=2; Expires=Wed, 01 Jan 2031 00:00:00 GMT"),
        );
        store_set_cookies(dom, &h);
        let mut h = HeaderMap::new();
        h.append(
            "set-cookie",
            HeaderValue::from_static("A=EXPIRED; Expires=Thu, 01-Jan-1970 00:00:00 GMT"),
        );
        store_set_cookies(dom, &h);
        let jar = COOKIE_JAR.lock().unwrap();
        assert_eq!(jar[dom].get("A"), None);
        assert_eq!(jar[dom]["B"], "2");
    }

    #[test]
    fn cookie_com_acento_nao_causa_panico() {
        assert_eq!(set_cookies_text("acento.example", "cooki\u{e9}\u{e9}=1"), 1);
    }

    #[test]
    fn versao_do_chrome_acompanha_o_user_agent() {
        assert_eq!(
            chrome_major("Mozilla/5.0 (Windows NT 10.0) Chrome/145.0.0.0 Safari"),
            Some("145")
        );
        assert_eq!(chrome_major("curl/8.0"), None);
    }
}
