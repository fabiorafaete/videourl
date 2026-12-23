use serde_json::Value;
use url::Url;

use crate::config::{cv, ep, ua};
use crate::http_client::{http_request, HttpResp};
use crate::site_rules::{strings, url_in_text};
use crate::types::{ErrorCode, ExtractResult};

use super::common::{
    browser_html_hdrs, classify_http_fail, common_hdrs, extract_meta_title, extract_og_video,
    ok_simple,
};

fn parse_ig_shortcode(u_str: &str) -> (String, String) {
    let Ok(u) = Url::parse(u_str) else {
        return (String::new(), String::new());
    };
    let segs: Vec<&str> = u.path().trim_matches('/').split('/').collect();
    if segs.first().copied() == Some("share") {
        return (String::new(), String::new());
    }
    if segs.len() >= 2 {
        for i in 0..segs.len() - 1 {
            if matches!(segs[i], "reel" | "reels" | "p" | "tv") && segs[i + 1].len() > 3 {
                let k = if segs[i] == "reels" { "reel" } else { segs[i] };
                return (k.to_string(), segs[i + 1].to_string());
            }
        }
    }
    (String::new(), String::new())
}

fn parse_ig_body(body: &str, source: &str, cfg: &Value) -> Option<ExtractResult> {
    let title = extract_meta_title(body);
    for rule in strings(cfg, "instagram", "url_keys") {
        if let Some(u) = url_in_text(body, rule) {
            let fmt = if u.contains(".m3u8") { "hls" } else { "mp4" };
            let key = rule.split('>').next().unwrap_or(rule);
            return Some(ok_simple(
                "Instagram",
                &format!("{}:{}", source, key),
                u,
                fmt,
                title,
            ));
        }
    }
    let ogv = extract_og_video(body);
    (!ogv.is_empty()).then(|| {
        ok_simple(
            "Instagram",
            &format!("{}:og_video", source),
            ogv,
            "mp4",
            title,
        )
    })
}

fn is_login_redirect(r: &HttpResp) -> bool {
    r.final_url.to_lowercase().contains("/accounts/login")
        || r.location.to_lowercase().contains("/accounts/login")
}

pub fn extract_instagram(raw_url: &str, cfg: &Value) -> ExtractResult {
    let (mut kind, mut sc) = parse_ig_shortcode(raw_url);
    if sc.is_empty() {
        let r = http_request(
            "GET",
            raw_url,
            cfg,
            "",
            &ua(cfg, "desktop"),
            &common_hdrs(cfg, "instagram", &[]),
            true,
            true,
            0,
        );
        if !r.ok || r.status == 429 {
            return classify_http_fail(&r, "Instagram", "instagram:redirect");
        }
        if is_login_redirect(&r) {
            return ExtractResult::err(
                ErrorCode::LoginRequired,
                "redirected to Instagram login",
                "Instagram",
                "instagram:redirect",
                r.status,
                0,
                0,
                "",
            );
        }
        if r.status == 200 {
            if let Some(res) = parse_ig_body(&r.body, "instagram:redirect", cfg) {
                return res;
            }
            (kind, sc) = parse_ig_shortcode(&r.final_url);
        }
    }

    if sc.is_empty() {
        return ExtractResult::err(
            ErrorCode::InvalidUrl,
            "instagram shortcode not found",
            "Instagram",
            "instagram",
            0,
            0,
            0,
            "",
        );
    }

    let mut last_err = ExtractResult::err(
        ErrorCode::ParseFailed,
        "video stream not found",
        "Instagram",
        "instagram",
        0,
        0,
        0,
        "",
    );
    let page_url = format!("https://www.instagram.com/{}/{}/", kind, sc);
    let r1 = http_request(
        "GET",
        &page_url,
        cfg,
        "",
        &ua(cfg, "bot"),
        &common_hdrs(cfg, "instagram", &[]),
        true,
        true,
        0,
    );
    if !r1.ok || r1.status == 429 {
        return classify_http_fail(&r1, "Instagram", "instagram:page_bot");
    }
    if is_login_redirect(&r1) {
        last_err = ExtractResult::err(
            ErrorCode::LoginRequired,
            "login required",
            "Instagram",
            "instagram:page_bot",
            r1.status,
            0,
            0,
            "",
        );
    } else if r1.status == 200 {
        if let Some(res) = parse_ig_body(&r1.body, "instagram:page_bot", cfg) {
            return res;
        }
        let low = r1.body.to_lowercase();
        if low.contains("broken") || low.contains("removed") {
            return ExtractResult::err(
                ErrorCode::HttpNotFound,
                "post removed or unavailable",
                "Instagram",
                "instagram:page_bot",
                404,
                0,
                0,
                "",
            );
        }
    }

    let emb_url = format!("https://www.instagram.com/{}/{}/embed/captioned/", kind, sc);
    let r2 = http_request(
        "GET",
        &emb_url,
        cfg,
        "",
        &ua(cfg, "desktop"),
        &browser_html_hdrs(
            cfg,
            "instagram",
            &[
                ("Referer", "https://www.instagram.com/"),
                ("Sec-Fetch-Dest", "iframe"),
            ],
        ),
        true,
        true,
        0,
    );
    if !r2.ok || r2.status == 429 {
        return classify_http_fail(&r2, "Instagram", "instagram:embed");
    }
    if r2.status == 200 {
        if let Some(res) = parse_ig_body(&r2.body, "instagram:embed", cfg) {
            return res;
        }
    }

    let info_url = ep(cfg, "ig_web_info").replace("%s", &sc);
    if !info_url.is_empty() {
        let ig_app_id = cv(cfg, "ig_app_id");
        let r3 = http_request(
            "GET",
            &info_url,
            cfg,
            "",
            &ua(cfg, "mobile"),
            &common_hdrs(cfg, "instagram", &[("X-IG-App-ID", &ig_app_id)]),
            true,
            true,
            0,
        );
        if !r3.ok || r3.status == 429 {
            return classify_http_fail(&r3, "Instagram", "instagram:web_info");
        }
        if is_login_redirect(&r3) {
            return ExtractResult::err(
                ErrorCode::LoginRequired,
                "login required",
                "Instagram",
                "instagram:web_info",
                r3.status,
                0,
                0,
                "",
            );
        }
        if r3.status == 200 {
            if let Some(res) = parse_ig_body(&r3.body, "instagram:web_info", cfg) {
                return res;
            }
        }
    }

    last_err
}
