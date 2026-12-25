//! C-ABI layer. Contract shared by every function:
//! - `const char*` arguments are null or NUL-terminated, and only read during the call;
//! - panics never cross the boundary;
//! - functions may be called from any thread.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

pub mod cache;
pub mod config;
pub mod delivery;
pub mod extractors;
pub mod feeds;
pub mod http_client;
pub mod js_solver;
pub mod locale;
pub mod media_check;
pub mod rules_guard;
pub mod search;
pub mod site_rules;
pub mod types;
pub mod yt_actions;

#[cfg(target_os = "android")]
pub mod jni_android;

use std::ffi::{c_char, c_double, c_int, c_void, CStr};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;

use crate::cache::clear_cache;
use crate::config::{
    ensure_boot_loaded, get_rules, get_rules_version as cfg_get_rules_version,
    set_config_path as cfg_set_config_path, ua, update_rules_from_json,
};
use crate::extractors::extract_video_with_rules;
use crate::extractors::youtube::{extract_youtube, set_yt_po_token as yt_set_po_token};
use crate::feeds::{feed_err, fetch_feed, mark_watched, session_status_json, FeedResult};
use crate::http_client::{
    clear_domain_cookies, dump_domain_cookies, http_request, resolve_cookie_domain,
    set_cookies_text, set_user_agent as http_set_user_agent, shutdown_http,
    try_silent_rules_update,
};
use crate::locale::set_locale as loc_set_locale;
use crate::search::{dispatch_search, SearchResult};
use crate::types::{set_max_height as types_set_max_height, ErrorCode, ExtractResult};
use crate::yt_actions::{
    yt_create_playlist as yt_act_create_playlist, yt_get_comments, yt_get_video_info,
    yt_playlist_add_video, yt_post_comment, yt_set_like, yt_set_subscribe,
};

extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
}

fn ensure_init() {
    ensure_boot_loaded();
}

unsafe fn cstr_to_str<'a>(p: *const c_char) -> Option<&'a str> {
    if p.is_null() {
        return None;
    }
    CStr::from_ptr(p).to_str().ok()
}

fn to_c_alloc(s: &str) -> *mut c_char {
    let bytes = s.as_bytes();
    unsafe {
        let p = malloc(bytes.len() + 1) as *mut u8;
        if p.is_null() {
            return ptr::null_mut();
        }
        if !bytes.is_empty() {
            ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        }
        *p.add(bytes.len()) = 0;
        p as *mut c_char
    }
}

unsafe fn write_buf(s: &str, out_buf: *mut c_char, buf_len: c_int, feed_schema: bool) -> bool {
    if out_buf.is_null() || buf_len <= 0 {
        return false;
    }
    let cap = buf_len as usize;
    let bytes = s.as_bytes();
    if bytes.len() + 1 <= cap {
        if !bytes.is_empty() {
            ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf as *mut u8, bytes.len());
        }
        *out_buf.add(bytes.len()) = 0;
        return true;
    }

    let need = format!("caller buffer too small: need {}", bytes.len() + 1);
    let small_err = if feed_schema {
        feed_err(ErrorCode::BufferTooSmall, need, 0, 0).to_json()
    } else {
        ExtractResult::err(ErrorCode::BufferTooSmall, &need, "", "", 0, 0, 0, "").to_json()
    };
    let sb = small_err.as_bytes();
    if sb.len() + 1 <= cap {
        ptr::copy_nonoverlapping(sb.as_ptr(), out_buf as *mut u8, sb.len());
        *out_buf.add(sb.len()) = 0;
    } else {
        let mini = br#"{"ok":false,"errorCode":17,"errorName":"ERR_BUFFER_TOO_SMALL"}"#;
        if mini.len() + 1 <= cap {
            ptr::copy_nonoverlapping(mini.as_ptr(), out_buf as *mut u8, mini.len());
            *out_buf.add(mini.len()) = 0;
        } else {
            *out_buf = 0;
        }
    }
    false
}

/// Panic boundary shared by the C-ABI and JNI layers: loads the rules, runs `f`, and turns a
/// panic into the value of `on_panic`.
pub(crate) fn guarded<T>(on_panic: impl FnOnce() -> T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(|| {
        ensure_init();
        f()
    }))
    .unwrap_or_else(|_| on_panic())
}

pub(crate) fn feed_panic_json() -> String {
    feed_err(ErrorCode::Internal, "internal panic", 0, 0).to_json()
}

fn wrap_feed_alloc<F: FnOnce() -> FeedResult>(f: F) -> *mut c_char {
    to_c_alloc(&guarded(feed_panic_json, || f().to_json()))
}

/// Loads the rules. Optional: every other function does it on demand. Returns 0, or -1 on failure.
#[no_mangle]
pub extern "C" fn init() -> c_int {
    catch_unwind(|| {
        ensure_init();
        0
    })
    .unwrap_or(-1)
}

/// Sets the language (`pt-BR`); null or empty goes back to the system one. Clears the URL cache.
#[no_mangle]
pub extern "C" fn set_locale(loc: *const c_char) -> c_int {
    catch_unwind(|| {
        ensure_init();
        let s = unsafe { cstr_to_str(loc) }.unwrap_or("");
        loc_set_locale(s);
        clear_cache(); // cached results carry the audio track of the previous language
        0
    })
    .unwrap_or(-1)
}

/// Overrides the User-Agent of every request; null or empty removes the override.
#[no_mangle]
pub extern "C" fn set_user_agent(ua_ptr: *const c_char) -> c_int {
    catch_unwind(|| {
        ensure_init();
        let s = unsafe { cstr_to_str(ua_ptr) }.unwrap_or("");
        http_set_user_agent(s);
        0
    })
    .unwrap_or(-1)
}

/// Directory for cached rules and player data, reloaded at once. It must be writable by the app.
#[no_mangle]
pub extern "C" fn set_config_path(path: *const c_char) -> c_int {
    catch_unwind(|| {
        ensure_init();
        let s = unsafe { cstr_to_str(path) }.unwrap_or("");
        cfg_set_config_path(s);
        ensure_boot_loaded();
        0
    })
    .unwrap_or(-1)
}

/// Preferred maximum video height; 0 or less means 720. Clears the URL cache.
#[no_mangle]
pub extern "C" fn set_max_height(max_h: c_int) -> c_int {
    catch_unwind(|| {
        ensure_init();
        types_set_max_height(max_h);
        clear_cache(); // cached results were chosen for the previous height
        0
    })
    .unwrap_or(-1)
}

/// Name of an error code, as a static string. The caller must NOT free it.
#[no_mangle]
pub extern "C" fn error_code_name(code: c_int) -> *const c_char {
    let ec = ErrorCode::from_i32(code).unwrap_or(ErrorCode::Internal);
    ec.c_name().as_ptr() as *const c_char
}

/// Extracts the media addresses of `raw_url`. Blocks on the network.
///
/// Writes NUL-terminated JSON into `out_buf`, which must have at least `buf_len` writable bytes.
/// Returns `false` on failure; if the buffer is small the JSON has `errorCode` 17.
#[no_mangle]
pub extern "C" fn extract_video_url(
    raw_url: *const c_char,
    out_buf: *mut c_char,
    buf_len: c_int,
) -> bool {
    catch_unwind(AssertUnwindSafe(|| unsafe {
        ensure_init();
        let Some(u) = cstr_to_str(raw_url) else {
            let err = ExtractResult::err(ErrorCode::InvalidUrl, "null url", "", "", 0, 0, 0, "")
                .to_json();
            write_buf(&err, out_buf, buf_len, false);
            return false;
        };
        let res = extract_video_with_rules(u);
        let json_str = res.to_json();
        if !write_buf(&json_str, out_buf, buf_len, false) {
            return false;
        }
        res.ok
    }))
    .unwrap_or_else(|_| unsafe {
        let err = ExtractResult::err(ErrorCode::Internal, "internal panic", "", "", 0, 0, 0, "")
            .to_json();
        write_buf(&err, out_buf, buf_len, false);
        false
    })
}

/// Same as [`extract_video_url`], without a caller buffer, and with `streams`: every resolution of a YouTube video.
///
/// Returns a `malloc`ed NUL-terminated UTF-8 string: release it with [`free_result`].
#[no_mangle]
pub extern "C" fn extract_video_url_alloc(raw_url: *const c_char) -> *mut c_char {
    catch_unwind(AssertUnwindSafe(|| unsafe {
        ensure_init();
        let Some(u) = cstr_to_str(raw_url) else {
            return to_c_alloc(
                &ExtractResult::err(ErrorCode::InvalidUrl, "null url", "", "", 0, 0, 0, "")
                    .to_json(),
            );
        };
        to_c_alloc(&extract_video_with_rules(u).to_json_with_streams())
    }))
    .unwrap_or_else(|_| {
        to_c_alloc(
            &ExtractResult::err(ErrorCode::Internal, "internal panic", "", "", 0, 0, 0, "")
                .to_json(),
        )
    })
}

/// Searches a platform. Blocks on the network. Null strings count as empty.
///
/// Writes NUL-terminated JSON into `out_buf`, which must have at least `buf_len` writable bytes.
/// Returns `false` on failure; if the buffer is small the JSON has `errorCode` 17.
#[no_mangle]
pub extern "C" fn search_videos(
    platform: *const c_char,
    query: *const c_char,
    limit: c_int,
    cursor: *const c_char,
    resolve_direct: c_int,
    out_buf: *mut c_char,
    buf_len: c_int,
) -> bool {
    catch_unwind(AssertUnwindSafe(|| unsafe {
        ensure_init();
        let p = cstr_to_str(platform).unwrap_or("");
        let q = cstr_to_str(query).unwrap_or("");
        let c = cstr_to_str(cursor).unwrap_or("");
        let res = dispatch_search(p, q, limit, c, resolve_direct != 0);
        let json_str = res.to_json();
        if !write_buf(&json_str, out_buf, buf_len, false) {
            return false;
        }
        res.ok
    }))
    .unwrap_or_else(|_| unsafe {
        let err = SearchResult::err("", "", ErrorCode::Internal, "internal panic").to_json();
        write_buf(&err, out_buf, buf_len, false);
        false
    })
}

/// Imports `cookies.txt` or `Cookie:` text, kept only in memory. Returns how many were read, or -1.
#[no_mangle]
pub extern "C" fn set_cookies(platform: *const c_char, raw: *const c_char) -> c_int {
    catch_unwind(|| unsafe {
        ensure_init();
        let Some(r) = cstr_to_str(raw) else {
            return -1;
        };
        let p = cstr_to_str(platform).unwrap_or("youtube");
        let n = set_cookies_text(p, r) as c_int;
        if n > 0 {
            clear_cache();
        }
        n
    })
    .unwrap_or(-1)
}

/// Same as [`set_cookies`] for a file on disk. Returns -1 if it cannot be read.
#[no_mangle]
pub extern "C" fn load_cookies_file(path: *const c_char) -> c_int {
    catch_unwind(|| unsafe {
        ensure_init();
        let Some(p) = cstr_to_str(path) else {
            return -1;
        };
        let Ok(raw) = std::fs::read_to_string(p) else {
            return -1;
        };
        let n = set_cookies_text("youtube", &raw) as c_int;
        if n > 0 {
            clear_cache();
        }
        n
    })
    .unwrap_or(-1)
}

/// Forgets the cookies of a platform and clears the URL cache.
#[no_mangle]
pub extern "C" fn clear_cookies(platform: *const c_char) -> c_int {
    catch_unwind(|| unsafe {
        ensure_init();
        let p = cstr_to_str(platform).unwrap_or("");
        let dom = resolve_cookie_domain(p);
        clear_domain_cookies(&dom);
        clear_cache();
        0
    })
    .unwrap_or(-1)
}

/// Cookies of a platform as `name<TAB>value` lines. Sensitive: never log the result.
///
/// Returns a `malloc`ed NUL-terminated UTF-8 string: release it with [`free_result`].
#[no_mangle]
pub extern "C" fn get_cookies(platform: *const c_char) -> *mut c_char {
    catch_unwind(AssertUnwindSafe(|| unsafe {
        ensure_init();
        let p = cstr_to_str(platform).unwrap_or("youtube");
        let dom = resolve_cookie_domain(p);
        to_c_alloc(&dump_domain_cookies(&dom))
    }))
    .unwrap_or_else(|_| to_c_alloc(""))
}

/// Tells whether the loaded cookies are enough for account features, without their values.
///
/// Returns a `malloc`ed NUL-terminated UTF-8 string: release it with [`free_result`].
#[no_mangle]
pub extern "C" fn yt_session_status() -> *mut c_char {
    catch_unwind(|| {
        ensure_init();
        to_c_alloc(&session_status_json())
    })
    .unwrap_or_else(|_| {
        to_c_alloc(&feed_err(ErrorCode::Internal, "internal panic", 0, 0).to_json())
    })
}

/// Reads a YouTube feed; `cursor` may be null for the first page.
///
/// Returns a `malloc`ed NUL-terminated UTF-8 string: release it with [`free_result`].
#[no_mangle]
pub extern "C" fn yt_feed_alloc(feed: *const c_char, cursor: *const c_char) -> *mut c_char {
    wrap_feed_alloc(|| unsafe {
        let f = cstr_to_str(feed).unwrap_or("");
        let c = cstr_to_str(cursor).unwrap_or("");
        fetch_feed(f, c, "")
    })
}

/// Same as [`yt_feed_alloc`], for the feeds that take a query.
///
/// Returns a `malloc`ed NUL-terminated UTF-8 string: release it with [`free_result`].
#[no_mangle]
pub extern "C" fn yt_feed_query_alloc(
    feed: *const c_char,
    query: *const c_char,
    cursor: *const c_char,
) -> *mut c_char {
    wrap_feed_alloc(|| unsafe {
        let f = cstr_to_str(feed).unwrap_or("");
        let q = cstr_to_str(query).unwrap_or("");
        let c = cstr_to_str(cursor).unwrap_or("");
        fetch_feed(f, c, q)
    })
}

/// Same as [`yt_feed_alloc`], into a caller buffer.
///
/// Writes NUL-terminated JSON into `out_buf`, which must have at least `buf_len` writable bytes.
/// Returns `false` on failure; if the buffer is small the JSON has `errorCode` 17.
#[no_mangle]
pub extern "C" fn yt_feed(
    feed: *const c_char,
    cursor: *const c_char,
    out_buf: *mut c_char,
    buf_len: c_int,
) -> bool {
    catch_unwind(AssertUnwindSafe(|| unsafe {
        ensure_init();
        let f = cstr_to_str(feed).unwrap_or("");
        let c = cstr_to_str(cursor).unwrap_or("");
        let res = fetch_feed(f, c, "");
        let json_str = res.to_json();
        if !write_buf(&json_str, out_buf, buf_len, true) {
            return false;
        }
        res.ok
    }))
    .unwrap_or_else(|_| unsafe {
        let err = feed_err(ErrorCode::Internal, "internal panic", 0, 0).to_json();
        write_buf(&err, out_buf, buf_len, true);
        false
    })
}

/// Adds a video to the history of the connected account.
///
/// Returns a `malloc`ed NUL-terminated UTF-8 string: release it with [`free_result`].
#[no_mangle]
pub extern "C" fn yt_mark_watched(
    video_id: *const c_char,
    pos_sec: c_double,
    dur_sec: c_double,
) -> *mut c_char {
    wrap_feed_alloc(|| unsafe {
        let Some(vid) = cstr_to_str(video_id) else {
            return feed_err(ErrorCode::InvalidUrl, "null videoId", 0, 0);
        };
        mark_watched(vid, pos_sec, dur_sec)
    })
}

/// Sets the YouTube PO token; null or empty removes it.
#[no_mangle]
pub extern "C" fn set_yt_po_token(tok: *const c_char) -> c_int {
    catch_unwind(|| unsafe {
        ensure_init();
        let s = cstr_to_str(tok).unwrap_or("");
        yt_set_po_token(s);
        0
    })
    .unwrap_or(-1)
}

/// Details of a YouTube video.
///
/// Returns a `malloc`ed NUL-terminated UTF-8 string: release it with [`free_result`].
#[no_mangle]
pub extern "C" fn yt_video_info(video_id: *const c_char) -> *mut c_char {
    wrap_feed_alloc(|| unsafe {
        let Some(vid) = cstr_to_str(video_id) else {
            return feed_err(ErrorCode::InvalidUrl, "null videoId", 0, 0);
        };
        yt_get_video_info(vid)
    })
}

/// A page of comments; `cursor` may be null for the first one.
///
/// Returns a `malloc`ed NUL-terminated UTF-8 string: release it with [`free_result`].
#[no_mangle]
pub extern "C" fn yt_comments(video_id: *const c_char, cursor: *const c_char) -> *mut c_char {
    wrap_feed_alloc(|| unsafe {
        let vid = cstr_to_str(video_id).unwrap_or("");
        let cur = cstr_to_str(cursor).unwrap_or("");
        yt_get_comments(vid, cur)
    })
}

/// `action`: `like`, `dislike` or `unlike`.
///
/// Returns a `malloc`ed NUL-terminated UTF-8 string: release it with [`free_result`].
#[no_mangle]
pub extern "C" fn yt_like(video_id: *const c_char, action: *const c_char) -> *mut c_char {
    wrap_feed_alloc(|| unsafe {
        let Some(vid) = cstr_to_str(video_id) else {
            return feed_err(ErrorCode::InvalidUrl, "null argument", 0, 0);
        };
        let Some(act) = cstr_to_str(action) else {
            return feed_err(ErrorCode::InvalidUrl, "null argument", 0, 0);
        };
        yt_set_like(vid, act)
    })
}

/// Subscribes to a channel, or unsubscribes when `subscribe` is 0.
///
/// Returns a `malloc`ed NUL-terminated UTF-8 string: release it with [`free_result`].
#[no_mangle]
pub extern "C" fn yt_subscribe(channel_id: *const c_char, subscribe: c_int) -> *mut c_char {
    wrap_feed_alloc(|| unsafe {
        let Some(cid) = cstr_to_str(channel_id) else {
            return feed_err(ErrorCode::InvalidUrl, "null channelId", 0, 0);
        };
        yt_set_subscribe(cid, subscribe != 0)
    })
}

/// Creates a playlist. Sent only once: after a network error it may exist anyway.
///
/// Returns a `malloc`ed NUL-terminated UTF-8 string: release it with [`free_result`].
#[no_mangle]
pub extern "C" fn yt_create_playlist(
    title: *const c_char,
    privacy: *const c_char,
    description: *const c_char,
) -> *mut c_char {
    wrap_feed_alloc(|| unsafe {
        let Some(t) = cstr_to_str(title) else {
            return feed_err(ErrorCode::InvalidUrl, "null title", 0, 0);
        };
        let priv_s = cstr_to_str(privacy).unwrap_or("PRIVATE");
        let desc_s = cstr_to_str(description).unwrap_or("");
        yt_act_create_playlist(t, priv_s, desc_s)
    })
}

/// Adds a video to a playlist. Sent only once: after a network error it may be there anyway.
///
/// Returns a `malloc`ed NUL-terminated UTF-8 string: release it with [`free_result`].
#[no_mangle]
pub extern "C" fn yt_playlist_add(
    playlist_id: *const c_char,
    video_id: *const c_char,
) -> *mut c_char {
    wrap_feed_alloc(|| unsafe {
        let Some(pid) = cstr_to_str(playlist_id) else {
            return feed_err(ErrorCode::InvalidUrl, "null argument", 0, 0);
        };
        let Some(vid) = cstr_to_str(video_id) else {
            return feed_err(ErrorCode::InvalidUrl, "null argument", 0, 0);
        };
        yt_playlist_add_video(pid, vid)
    })
}

/// Posts a comment. Sent only once: after a network error it may be published anyway.
///
/// Returns a `malloc`ed NUL-terminated UTF-8 string: release it with [`free_result`].
#[no_mangle]
pub extern "C" fn yt_comment(video_id: *const c_char, text: *const c_char) -> *mut c_char {
    wrap_feed_alloc(|| unsafe {
        let Some(vid) = cstr_to_str(video_id) else {
            return feed_err(ErrorCode::InvalidUrl, "null argument", 0, 0);
        };
        let Some(txt) = cstr_to_str(text) else {
            return feed_err(ErrorCode::InvalidUrl, "null argument", 0, 0);
        };
        yt_post_comment(vid, txt)
    })
}

/// Releases a string returned by this library. Null is ignored. Call it once per pointer, and never on
/// [`get_version`], [`error_code_name`] or memory from another allocator.
#[no_mangle]
pub extern "C" fn free_result(p: *mut c_char) {
    if !p.is_null() {
        unsafe {
            free(p as *mut c_void);
        }
    }
}

/// Replaces the rules in memory with JSON the host app trusts. Returns 0, or -1 if refused.
#[no_mangle]
pub extern "C" fn update_rules_json(rules_json: *const c_char) -> c_int {
    catch_unwind(|| unsafe {
        ensure_init();
        let Some(s) = cstr_to_str(rules_json) else {
            return -1;
        };
        if update_rules_from_json(s, false, "") {
            0
        } else {
            -1
        }
    })
    .unwrap_or(-1)
}

/// Returns the library semantic version as a static NUL-terminated C string.
/// The caller must NOT free this pointer.
#[no_mangle]
pub extern "C" fn get_version() -> *const c_char {
    concat!(env!("CARGO_PKG_VERSION"), "\0").as_ptr() as *const c_char
}

/// Version of the active rules.
///
/// Returns a `malloc`ed NUL-terminated UTF-8 string: release it with [`free_result`].
#[no_mangle]
pub extern "C" fn get_rules_version() -> *mut c_char {
    catch_unwind(|| {
        ensure_init();
        to_c_alloc(&cfg_get_rules_version())
    })
    .unwrap_or_else(|_| to_c_alloc("0.0.0"))
}

/// Warms up connections and the player script. Blocks on the network: call it from a background thread.
#[no_mangle]
pub extern "C" fn prewarm() {
    let _ = catch_unwind(|| {
        ensure_init();
        let cfg = get_rules();
        let _ = try_silent_rules_update(&cfg, false);
        let _ = extract_youtube("https://www.youtube.com/watch?v=jNQXAC9IVRw", &cfg);
        let _ = http_request(
            "HEAD",
            "https://www.tiktok.com/robots.txt",
            &cfg,
            "",
            &ua(&cfg, "cli"),
            &[],
            false,
            true,
            0,
        );
        let _ = http_request(
            "HEAD",
            "https://www.instagram.com/robots.txt",
            &cfg,
            "",
            &ua(&cfg, "bot"),
            &[],
            false,
            true,
            0,
        );
    });
}

/// Exported as `shutdown` on Windows (see `exports.def`). The internal Rust symbol MUST NOT
/// be named `shutdown`, otherwise it shadows Winsock's `shutdown` and hangs closed sockets.
#[no_mangle]
pub extern "C" fn videourl_shutdown() {
    let _ = catch_unwind(|| {
        shutdown_http();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_the_height_drops_results_chosen_for_the_old_one() {
        let res = ExtractResult {
            ok: true,
            url_video: "https://example.com/v.mp4".into(),
            ..Default::default()
        };
        crate::cache::put_cached("height-test", &res, 10, 900, 0);
        assert!(crate::cache::get_cached("height-test").is_some());
        assert_eq!(set_max_height(720), 0);
        assert!(crate::cache::get_cached("height-test").is_none());
    }

    #[test]
    fn guarded_turns_a_panic_into_the_fallback() {
        assert_eq!(guarded(|| -1, || 7), 7);
        assert_eq!(guarded(|| -1, || panic!("expected by the test")), -1);

        let p = wrap_feed_alloc(|| panic!("expected by the test"));
        let json = unsafe { CStr::from_ptr(p) }.to_str().unwrap().to_string();
        free_result(p);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["errorName"], "ERR_INTERNAL");
    }
}
