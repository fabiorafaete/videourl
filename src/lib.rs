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
use crate::search::dispatch_search;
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

fn wrap_feed_alloc<F: FnOnce() -> FeedResult>(f: F) -> *mut c_char {
    let res = catch_unwind(AssertUnwindSafe(|| {
        ensure_init();
        f().to_json()
    }));
    match res {
        Ok(s) => to_c_alloc(&s),
        Err(_) => to_c_alloc(&feed_err(ErrorCode::Internal, "internal panic", 0, 0).to_json()),
    }
}

#[no_mangle]
pub extern "C" fn init() -> c_int {
    catch_unwind(|| {
        ensure_init();
        0
    })
    .unwrap_or(-1)
}

#[no_mangle]
pub extern "C" fn set_locale(loc: *const c_char) -> c_int {
    catch_unwind(|| {
        ensure_init();
        let s = unsafe { cstr_to_str(loc) }.unwrap_or("");
        loc_set_locale(s);
        0
    })
    .unwrap_or(-1)
}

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

#[no_mangle]
pub extern "C" fn set_max_height(max_h: c_int) -> c_int {
    catch_unwind(|| {
        ensure_init();
        types_set_max_height(max_h);
        0
    })
    .unwrap_or(-1)
}

#[no_mangle]
pub extern "C" fn error_code_name(code: c_int) -> *const c_char {
    let ec = ErrorCode::from_i32(code).unwrap_or(ErrorCode::Internal);
    ec.c_name().as_ptr() as *const c_char
}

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
        to_c_alloc(&extract_video_with_rules(u).to_json())
    }))
    .unwrap_or_else(|_| {
        to_c_alloc(
            &ExtractResult::err(ErrorCode::Internal, "internal panic", "", "", 0, 0, 0, "")
                .to_json(),
        )
    })
}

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
        let err = ExtractResult::err(ErrorCode::Internal, "internal panic", "", "", 0, 0, 0, "")
            .to_json();
        write_buf(&err, out_buf, buf_len, false);
        false
    })
}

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

#[no_mangle]
pub extern "C" fn yt_feed_alloc(feed: *const c_char, cursor: *const c_char) -> *mut c_char {
    wrap_feed_alloc(|| unsafe {
        let f = cstr_to_str(feed).unwrap_or("");
        let c = cstr_to_str(cursor).unwrap_or("");
        fetch_feed(f, c, "")
    })
}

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

#[no_mangle]
pub extern "C" fn yt_video_info(video_id: *const c_char) -> *mut c_char {
    wrap_feed_alloc(|| unsafe {
        let Some(vid) = cstr_to_str(video_id) else {
            return feed_err(ErrorCode::InvalidUrl, "null videoId", 0, 0);
        };
        yt_get_video_info(vid)
    })
}

#[no_mangle]
pub extern "C" fn yt_comments(video_id: *const c_char, cursor: *const c_char) -> *mut c_char {
    wrap_feed_alloc(|| unsafe {
        let vid = cstr_to_str(video_id).unwrap_or("");
        let cur = cstr_to_str(cursor).unwrap_or("");
        yt_get_comments(vid, cur)
    })
}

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

#[no_mangle]
pub extern "C" fn yt_subscribe(channel_id: *const c_char, subscribe: c_int) -> *mut c_char {
    wrap_feed_alloc(|| unsafe {
        let Some(cid) = cstr_to_str(channel_id) else {
            return feed_err(ErrorCode::InvalidUrl, "null channelId", 0, 0);
        };
        yt_set_subscribe(cid, subscribe != 0)
    })
}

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

#[no_mangle]
pub extern "C" fn free_result(p: *mut c_char) {
    if !p.is_null() {
        unsafe {
            free(p as *mut c_void);
        }
    }
}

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

#[no_mangle]
pub extern "C" fn get_rules_version() -> *mut c_char {
    catch_unwind(|| {
        ensure_init();
        to_c_alloc(&cfg_get_rules_version())
    })
    .unwrap_or_else(|_| to_c_alloc("0.0.0"))
}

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

/// Exportada como `shutdown` (ver exports.def). O símbolo interno NÃO pode ter esse nome: ele
/// tomaria o lugar do `shutdown` do Winsock, e cada conexão encerrada pelo tokio cairia aqui,
/// travando para sempre a thread de rede.
#[no_mangle]
pub extern "C" fn videourl_shutdown() {
    let _ = catch_unwind(|| {
        shutdown_http();
    });
}
