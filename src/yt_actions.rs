use serde_json::{json, Value};
use std::collections::HashSet;
use std::thread;
use std::time::Duration;

use crate::config::{get_rules, ua};
use crate::feeds::{feed_err, feed_rules, is_transient, is_video_id, text_of, FeedResult};
use crate::http_client::{build_yt_auth_header, request_with_policy, yt_session_info, HttpResp};
use crate::locale::get_lang_country;
use crate::types::ErrorCode;

/// Actions that add something each time they run. When the answer is lost they may have worked, so
/// repeating them could publish a comment or create a playlist twice.
fn is_repeatable(path: &str) -> bool {
    let action = path.split('?').next().unwrap_or(path);
    !matches!(
        action,
        "comment/create_comment" | "playlist/create" | "browse/edit_playlist"
    )
}

pub fn yt_auth_post(
    path: &str,
    body_fields: Value,
    auth_required: bool,
    host_key: &str,
    client_key: &str,
) -> FeedResult {
    let cfg = feed_rules(&get_rules());
    let host = cfg.get("yt_hosts").and_then(|v| v.get(host_key));
    let client = cfg.get("yt_web_clients").and_then(|v| v.get(client_key));
    let (Some(host), Some(client)) = (host, client) else {
        return feed_err(
            ErrorCode::ParseFailed,
            "rules.json: yt_hosts/yt_web_clients missing",
            0,
            0,
        );
    };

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

    let api_base = host.get("api").and_then(|v| v.as_str()).unwrap_or("");
    let origin = host.get("origin").and_then(|v| v.as_str()).unwrap_or("");
    let (hl, gl) = get_lang_country();

    let mut payload = json!({
        "context": {
            "client": {
                "clientName": client.get("name").and_then(|v| v.as_str()).unwrap_or("WEB"),
                "clientVersion": client.get("version").and_then(|v| v.as_str()).unwrap_or(""),
                "hl": hl,
                "gl": gl,
            }
        }
    });
    if let Some(obj) = body_fields.as_object() {
        for (k, v) in obj {
            payload[k] = v.clone();
        }
    }

    let url = format!("{}{}", api_base, path);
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
    let repeatable = is_repeatable(path);
    let max_att = if repeatable { max_att } else { 1 };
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
        r = request_with_policy(
            "POST", &url, &cfg, &body_str, &desk_ua, &hdrs, true, false, max_b, repeatable,
        );
        if !is_transient(&r) || att + 1 == max_att {
            break;
        }
        thread::sleep(Duration::from_millis(base_ms * (1u64 << att)));
    }

    if !r.ok {
        return feed_err(r.err_code, r.err_detail, r.status, r.retry_after_sec);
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
        429 => {
            return feed_err(
                ErrorCode::RateLimited,
                "HTTP 429 rate limited",
                429,
                r.retry_after_sec,
            )
        }
        400 => return feed_err(ErrorCode::ParseFailed, "HTTP 400: request rejected", 400, 0),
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

    FeedResult::ok(j)
}

fn find_first_str_key(node: &Value, key_name: &str) -> String {
    match node {
        Value::Object(map) => {
            if let Some(s) = map.get(key_name).and_then(|v| v.as_str()) {
                if !s.is_empty() {
                    return s.to_string();
                }
            }
            for v in map.values() {
                let found = find_first_str_key(v, key_name);
                if !found.is_empty() {
                    return found;
                }
            }
            String::new()
        }
        Value::Array(arr) => {
            for v in arr {
                let found = find_first_str_key(v, key_name);
                if !found.is_empty() {
                    return found;
                }
            }
            String::new()
        }
        _ => String::new(),
    }
}

fn find_first_obj_key<'a>(node: &'a Value, key_name: &str) -> Option<&'a Value> {
    match node {
        Value::Object(map) => {
            if let Some(v) = map.get(key_name) {
                if v.is_object() {
                    return Some(v);
                }
            }
            for v in map.values() {
                if let Some(found) = find_first_obj_key(v, key_name) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for v in arr {
                if let Some(found) = find_first_obj_key(v, key_name) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn find_comment_section(n: &Value) -> String {
    match n {
        Value::Object(map) => {
            if let Some(isr) = map.get("itemSectionRenderer").filter(|v| v.is_object()) {
                let sec_id = isr
                    .get("sectionIdentifier")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let has_hdr = isr
                    .get("header")
                    .and_then(|h| h.get("commentItemSectionHeaderRenderer"))
                    .is_some();
                if sec_id == "comment-item-section" || has_hdr {
                    let tok = find_first_str_key(isr, "token");
                    if !tok.is_empty() {
                        return tok;
                    }
                }
            }
            for v in map.values() {
                let t = find_comment_section(v);
                if !t.is_empty() {
                    return t;
                }
            }
            String::new()
        }
        Value::Array(arr) => {
            for v in arr {
                let t = find_comment_section(v);
                if !t.is_empty() {
                    return t;
                }
            }
            String::new()
        }
        _ => String::new(),
    }
}

fn extract_comments_token(j: &Value) -> String {
    if let Some(panels) = j.get("engagementPanels").and_then(|v| v.as_array()) {
        for p in panels {
            if let Some(pr) = p.get("engagementPanelSectionListRenderer") {
                let pid = pr
                    .get("panelIdentifier")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if pid.to_ascii_lowercase().contains("comment") {
                    let tok = find_first_str_key(pr, "token");
                    if !tok.is_empty() {
                        return tok;
                    }
                }
            }
        }
    }
    find_comment_section(j)
}

pub fn yt_get_video_info(video_id: &str) -> FeedResult {
    let vid = video_id.trim();
    if !is_video_id(vid) {
        return feed_err(ErrorCode::InvalidUrl, "invalid YouTube video id", 0, 0);
    }
    let res = yt_auth_post(
        "next?prettyPrint=false",
        json!({"videoId": vid}),
        false,
        "yt",
        "web",
    );
    if !res.ok {
        return res;
    }
    let j = &res.data;

    let prim = find_first_obj_key(j, "videoPrimaryInfoRenderer").unwrap_or(&Value::Null);
    let sec = find_first_obj_key(j, "videoSecondaryInfoRenderer").unwrap_or(&Value::Null);
    let title = text_of(prim.get("title")).trim().to_string();
    let view_count = text_of(
        prim.get("viewCount")
            .and_then(|v| v.get("videoViewCountRenderer"))
            .and_then(|v| v.get("viewCount")),
    )
    .trim()
    .to_string();
    let date_text = text_of(prim.get("dateText")).trim().to_string();
    let desc = text_of(sec.get("attributedDescription")).trim().to_string();
    let desc_fallback = if !desc.is_empty() {
        desc
    } else {
        text_of(sec.get("description")).trim().to_string()
    };

    let owner = sec
        .get("owner")
        .and_then(|v| v.get("videoOwnerRenderer"))
        .unwrap_or(&Value::Null);
    let channel = text_of(owner.get("title")).trim().to_string();
    let channel_id = find_first_str_key(owner, "browseId");
    let subscribed = sec
        .get("subscribeButton")
        .and_then(|v| v.get("subscribeButtonRenderer"))
        .and_then(|v| v.get("subscribed"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let mut like_status = "INDIFFERENT".to_string();
    if let Some(like_toggle) = find_first_obj_key(prim, "segmentedLikeDislikeButtonViewModel") {
        let ls = find_first_str_key(like_toggle, "likeStatus");
        if !ls.is_empty() {
            like_status = ls;
        }
    } else if let Some(tbr) = find_first_obj_key(prim, "toggleButtonRenderer") {
        if tbr
            .get("isToggled")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            like_status = "LIKE".to_string();
        }
    }

    let comments_tok = extract_comments_token(j);
    let create_params = find_first_str_key(j, "createCommentParams");
    let logged_out = j
        .get("responseContext")
        .and_then(|v| v.get("mainAppWebResponseContext"))
        .and_then(|v| v.get("loggedOut"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    FeedResult::ok(json!({
        "videoId": vid,
        "loggedIn": !logged_out,
        "title": title,
        "description": desc_fallback,
        "published": date_text,
        "viewCount": view_count,
        "channel": channel,
        "channelId": channel_id,
        "subscribed": subscribed,
        "likeStatus": like_status,
        "commentsToken": comments_tok,
        "canComment": !create_params.is_empty(),
    }))
}

fn collect_comments(
    node: &Value,
    items: &mut Vec<Value>,
    seen: &mut HashSet<String>,
    next_tok: &mut String,
) {
    match node {
        Value::Object(map) => {
            if map.contains_key("commentRepliesRenderer") {
                return;
            }
            if let Some(cc) = map.get("continuationCommand") {
                if let Some(t) = cc.get("token").and_then(|v| v.as_str()) {
                    if !t.is_empty() {
                        *next_tok = t.to_string();
                    }
                }
            }
            if let Some(cr) = map.get("commentRenderer") {
                let cid = cr.get("commentId").and_then(|v| v.as_str()).unwrap_or("");
                if !cid.is_empty() && seen.insert(cid.to_string()) {
                    items.push(json!({
                        "commentId": cid,
                        "author": text_of(cr.get("authorText")).trim(),
                        "authorChannelId": cr.get("authorEndpoint").and_then(|e| e.get("browseEndpoint")).and_then(|b| b.get("browseId")).and_then(|s| s.as_str()).unwrap_or(""),
                        "text": text_of(cr.get("contentText")).trim(),
                        "published": text_of(cr.get("publishedTimeText")).trim(),
                        "likeCount": text_of(cr.get("voteCount")).trim(),
                        "replyCount": cr.get("replyCount").and_then(|n| n.as_i64()).unwrap_or(0),
                    }));
                }
                return;
            }
            if let Some(cp) = map.get("commentEntityPayload") {
                let props = cp.get("properties").unwrap_or(&Value::Null);
                let auth = cp.get("author").unwrap_or(&Value::Null);
                let tool = cp.get("toolbar").unwrap_or(&Value::Null);
                let cid = props
                    .get("commentId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if !cid.is_empty() && seen.insert(cid.to_string()) {
                    let like_liked = tool
                        .get("likeCountLiked")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let like_disp = if !like_liked.is_empty() {
                        like_liked
                    } else {
                        tool.get("likeCountNotliked")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                    };
                    let rc_int = tool
                        .get("replyCount")
                        .and_then(|v| v.as_str())
                        .unwrap_or("0")
                        .trim()
                        .parse::<i64>()
                        .unwrap_or(0);
                    items.push(json!({
                        "commentId": cid,
                        "author": auth.get("displayName").and_then(|v| v.as_str()).unwrap_or(""),
                        "authorChannelId": auth.get("channelId").and_then(|v| v.as_str()).unwrap_or(""),
                        "text": props.get("content").and_then(|c| c.get("content")).and_then(|v| v.as_str()).unwrap_or(""),
                        "published": props.get("publishedTime").and_then(|v| v.as_str()).unwrap_or(""),
                        "likeCount": like_disp,
                        "replyCount": rc_int,
                    }));
                }
                return;
            }
            for v in map.values() {
                collect_comments(v, items, seen, next_tok);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_comments(v, items, seen, next_tok);
            }
        }
        _ => {}
    }
}

pub fn yt_get_comments(video_id: &str, cursor: &str) -> FeedResult {
    let vid = video_id.trim();
    let mut tok = cursor.trim().to_string();
    if tok.is_empty() {
        if !is_video_id(vid) {
            return feed_err(ErrorCode::InvalidUrl, "invalid YouTube video id", 0, 0);
        }
        let info = yt_get_video_info(vid);
        if !info.ok {
            return info;
        }
        tok = info
            .data
            .get("commentsToken")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if tok.is_empty() {
            return FeedResult::ok(json!({
                "videoId": vid,
                "count": 0,
                "hasMore": false,
                "nextCursor": "",
                "items": [],
            }));
        }
    }

    let res = yt_auth_post(
        "next?prettyPrint=false",
        json!({"continuation": tok}),
        false,
        "yt",
        "web",
    );
    if !res.ok {
        return res;
    }
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    let mut next_tok = String::new();
    collect_comments(&res.data, &mut items, &mut seen, &mut next_tok);
    if next_tok == tok {
        next_tok.clear();
    }

    FeedResult::ok(json!({
        "videoId": vid,
        "count": items.len(),
        "hasMore": !next_tok.is_empty(),
        "nextCursor": next_tok,
        "items": items,
    }))
}

pub fn yt_set_like(video_id: &str, action: &str) -> FeedResult {
    let vid = video_id.trim();
    if !is_video_id(vid) {
        return feed_err(ErrorCode::InvalidUrl, "invalid YouTube video id", 0, 0);
    }
    let act = action.trim().to_ascii_lowercase();
    let path = match act.as_str() {
        "like" => "like/like?prettyPrint=false",
        "dislike" => "like/dislike?prettyPrint=false",
        "unlike" | "remove" | "removelike" => "like/removelike?prettyPrint=false",
        _ => {
            return feed_err(
                ErrorCode::InvalidUrl,
                "invalid like action (use: like, dislike, unlike)",
                0,
                0,
            )
        }
    };
    let res = yt_auth_post(path, json!({"target": {"videoId": vid}}), true, "yt", "web");
    if !res.ok {
        return res;
    }
    FeedResult::ok(json!({"videoId": vid, "action": act}))
}

pub fn yt_set_subscribe(channel_id: &str, subscribe: bool) -> FeedResult {
    let cid = channel_id.trim();
    if cid.len() < 4 {
        return feed_err(ErrorCode::InvalidUrl, "invalid channelId", 0, 0);
    }
    let path = if subscribe {
        "subscription/subscribe?prettyPrint=false"
    } else {
        "subscription/unsubscribe?prettyPrint=false"
    };
    let res = yt_auth_post(path, json!({"channelIds": [cid]}), true, "yt", "web");
    if !res.ok {
        return res;
    }
    FeedResult::ok(json!({"channelId": cid, "subscribed": subscribe}))
}

pub fn yt_create_playlist(title: &str, privacy: &str, description: &str) -> FeedResult {
    let t = title.trim();
    if t.is_empty() {
        return feed_err(ErrorCode::InvalidUrl, "empty playlist title", 0, 0);
    }
    let mut priv_status = privacy.trim().to_ascii_uppercase();
    if !matches!(priv_status.as_str(), "PRIVATE" | "UNLISTED" | "PUBLIC") {
        priv_status = "PRIVATE".to_string();
    }
    let mut body = json!({"title": t, "privacyStatus": priv_status});
    if !description.trim().is_empty() {
        body["description"] = Value::String(description.trim().to_string());
    }
    let res = yt_auth_post("playlist/create?prettyPrint=false", body, true, "yt", "web");
    if !res.ok {
        return res;
    }
    let pid = res
        .data
        .get("playlistId")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if pid.is_empty() {
        return feed_err(
            ErrorCode::ParseFailed,
            "playlistId missing in YouTube response",
            200,
            0,
        );
    }
    FeedResult::ok(json!({
        "playlistId": pid,
        "title": t,
        "privacyStatus": priv_status,
        "url": format!("https://www.youtube.com/playlist?list={}", pid),
    }))
}

pub fn yt_playlist_add_video(playlist_id: &str, video_id: &str) -> FeedResult {
    let pid = playlist_id.trim();
    let vid = video_id.trim();
    if pid.len() < 4 || !is_video_id(vid) {
        return feed_err(ErrorCode::InvalidUrl, "invalid playlistId or videoId", 0, 0);
    }
    let body = json!({
        "playlistId": pid,
        "actions": [{"action": "ACTION_ADD_VIDEO", "addedVideoId": vid}],
    });
    let res = yt_auth_post(
        "browse/edit_playlist?prettyPrint=false",
        body,
        true,
        "yt",
        "web",
    );
    if !res.ok {
        return res;
    }
    let st = res
        .data
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !st.is_empty() && st != "STATUS_SUCCEEDED" {
        return feed_err(
            ErrorCode::ParseFailed,
            format!("playlist edit failed: {}", st),
            200,
            0,
        );
    }
    FeedResult::ok(json!({
        "playlistId": pid,
        "videoId": vid,
        "status": if st.is_empty() { "STATUS_SUCCEEDED" } else { st },
    }))
}

pub fn yt_post_comment(video_id: &str, text: &str) -> FeedResult {
    let vid = video_id.trim();
    let msg = text.trim();
    if !is_video_id(vid) || msg.is_empty() {
        return feed_err(
            ErrorCode::InvalidUrl,
            "invalid videoId or empty comment",
            0,
            0,
        );
    }
    let next_res = yt_auth_post(
        "next?prettyPrint=false",
        json!({"videoId": vid}),
        true,
        "yt",
        "web",
    );
    if !next_res.ok {
        return next_res;
    }
    let params = find_first_str_key(&next_res.data, "createCommentParams");
    if params.is_empty() {
        return feed_err(
            ErrorCode::ParseFailed,
            "createCommentParams not found (comments disabled or login required)",
            200,
            0,
        );
    }
    let res = yt_auth_post(
        "comment/create_comment?prettyPrint=false",
        json!({"createCommentParams": params, "commentText": msg}),
        true,
        "yt",
        "web",
    );
    if !res.ok {
        return res;
    }
    let ar = res
        .data
        .get("actionResult")
        .and_then(|v| v.get("status"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !ar.is_empty() && ar.to_ascii_uppercase().contains("FAIL") {
        return feed_err(
            ErrorCode::ParseFailed,
            format!("comment rejected: {}", ar),
            200,
            0,
        );
    }
    FeedResult::ok(json!({"videoId": vid, "commented": true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_that_add_something_are_sent_once() {
        for once in [
            "comment/create_comment?prettyPrint=false",
            "playlist/create?prettyPrint=false",
            "browse/edit_playlist?prettyPrint=false",
        ] {
            assert!(!is_repeatable(once), "{once}");
        }
        assert!(is_repeatable("next?prettyPrint=false"));
        assert!(is_repeatable("like/like?prettyPrint=false"));
    }
}
