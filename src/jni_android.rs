use jni::objects::{JClass, JString};
use jni::sys::{jdouble, jint, jstring};
use jni::JNIEnv;

use crate::cache::clear_cache;
use crate::config::{ensure_boot_loaded, set_config_path};
use crate::extractors::extract_video_with_rules;
use crate::feeds::{fetch_feed, mark_watched, session_status_json};
use crate::http_client::{
    clear_domain_cookies, dump_domain_cookies, resolve_cookie_domain, set_cookies_text,
    shutdown_http,
};
use crate::locale::set_locale;
use crate::search::dispatch_search;
use crate::yt_actions::{
    yt_create_playlist, yt_get_video_info, yt_playlist_add_video, yt_set_like,
};

fn get_str(env: &mut JNIEnv, s: JString) -> String {
    env.get_string(&s)
        .map(|js| js.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn to_jstr(env: &mut JNIEnv, s: &str) -> jstring {
    env.new_string(s)
        .map(|js| js.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_youtubelite_app_nativebridge_NativeBridge_init(
    mut env: JNIEnv,
    _cls: JClass,
    config_dir: JString,
    locale_tag: JString,
) -> jint {
    let dir = get_str(&mut env, config_dir);
    let loc = get_str(&mut env, locale_tag);
    if !dir.is_empty() {
        set_config_path(&dir);
    }
    if !loc.is_empty() {
        set_locale(&loc);
    }
    ensure_boot_loaded();
    0
}

#[no_mangle]
pub extern "system" fn Java_com_youtubelite_app_nativebridge_NativeBridge_extractVideoUrl(
    mut env: JNIEnv,
    _cls: JClass,
    raw_url: JString,
) -> jstring {
    ensure_boot_loaded();
    let u = get_str(&mut env, raw_url);
    let json = extract_video_with_rules(&u).to_json();
    to_jstr(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_com_youtubelite_app_nativebridge_NativeBridge_searchVideos(
    mut env: JNIEnv,
    _cls: JClass,
    platform: JString,
    query: JString,
    limit: jint,
    cursor: JString,
) -> jstring {
    ensure_boot_loaded();
    let p = get_str(&mut env, platform);
    let q = get_str(&mut env, query);
    let c = get_str(&mut env, cursor);
    let json = dispatch_search(&p, &q, limit, &c, false).to_json();
    to_jstr(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_com_youtubelite_app_nativebridge_NativeBridge_setCookies(
    mut env: JNIEnv,
    _cls: JClass,
    platform: JString,
    raw_cookies: JString,
) -> jint {
    ensure_boot_loaded();
    let p = get_str(&mut env, platform);
    let raw = get_str(&mut env, raw_cookies);
    let n = set_cookies_text(&p, &raw) as jint;
    if n > 0 {
        clear_cache();
    }
    n
}

#[no_mangle]
pub extern "system" fn Java_com_youtubelite_app_nativebridge_NativeBridge_clearCookies(
    mut env: JNIEnv,
    _cls: JClass,
    platform: JString,
) -> jint {
    ensure_boot_loaded();
    let p = get_str(&mut env, platform);
    let dom = resolve_cookie_domain(&p);
    clear_domain_cookies(&dom);
    clear_cache();
    0
}

#[no_mangle]
pub extern "system" fn Java_com_youtubelite_app_nativebridge_NativeBridge_getCookies(
    mut env: JNIEnv,
    _cls: JClass,
    platform: JString,
) -> jstring {
    ensure_boot_loaded();
    let p = get_str(&mut env, platform);
    let dom = resolve_cookie_domain(&p);
    let raw = dump_domain_cookies(&dom);
    to_jstr(&mut env, &raw)
}

#[no_mangle]
pub extern "system" fn Java_com_youtubelite_app_nativebridge_NativeBridge_ytSessionStatus(
    mut env: JNIEnv,
    _cls: JClass,
) -> jstring {
    ensure_boot_loaded();
    to_jstr(&mut env, &session_status_json())
}

#[no_mangle]
pub extern "system" fn Java_com_youtubelite_app_nativebridge_NativeBridge_ytFeed(
    mut env: JNIEnv,
    _cls: JClass,
    feed: JString,
    cursor: JString,
) -> jstring {
    ensure_boot_loaded();
    let f = get_str(&mut env, feed);
    let c = get_str(&mut env, cursor);
    let json = fetch_feed(&f, &c, "").to_json();
    to_jstr(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_com_youtubelite_app_nativebridge_NativeBridge_ytFeedQuery(
    mut env: JNIEnv,
    _cls: JClass,
    feed: JString,
    query: JString,
    cursor: JString,
) -> jstring {
    ensure_boot_loaded();
    let f = get_str(&mut env, feed);
    let q = get_str(&mut env, query);
    let c = get_str(&mut env, cursor);
    let json = fetch_feed(&f, &c, &q).to_json();
    to_jstr(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_com_youtubelite_app_nativebridge_NativeBridge_ytMarkWatched(
    mut env: JNIEnv,
    _cls: JClass,
    video_id: JString,
    pos_sec: jdouble,
    dur_sec: jdouble,
) -> jstring {
    ensure_boot_loaded();
    let vid = get_str(&mut env, video_id);
    let json = mark_watched(&vid, pos_sec, dur_sec).to_json();
    to_jstr(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_com_youtubelite_app_nativebridge_NativeBridge_ytCreatePlaylist(
    mut env: JNIEnv,
    _cls: JClass,
    title: JString,
    privacy: JString,
    description: JString,
) -> jstring {
    ensure_boot_loaded();
    let t = get_str(&mut env, title);
    let p = get_str(&mut env, privacy);
    let d = get_str(&mut env, description);
    let json = yt_create_playlist(&t, &p, &d).to_json();
    to_jstr(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_com_youtubelite_app_nativebridge_NativeBridge_ytPlaylistAdd(
    mut env: JNIEnv,
    _cls: JClass,
    playlist_id: JString,
    video_id: JString,
) -> jstring {
    ensure_boot_loaded();
    let pid = get_str(&mut env, playlist_id);
    let vid = get_str(&mut env, video_id);
    let json = yt_playlist_add_video(&pid, &vid).to_json();
    to_jstr(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_com_youtubelite_app_nativebridge_NativeBridge_ytVideoInfo(
    mut env: JNIEnv,
    _cls: JClass,
    video_id: JString,
) -> jstring {
    ensure_boot_loaded();
    let vid = get_str(&mut env, video_id);
    let json = yt_get_video_info(&vid).to_json();
    to_jstr(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_com_youtubelite_app_nativebridge_NativeBridge_ytLike(
    mut env: JNIEnv,
    _cls: JClass,
    video_id: JString,
    action: JString,
) -> jstring {
    ensure_boot_loaded();
    let vid = get_str(&mut env, video_id);
    let act = get_str(&mut env, action);
    let json = yt_set_like(&vid, &act).to_json();
    to_jstr(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_com_youtubelite_app_nativebridge_NativeBridge_shutdown(
    _env: JNIEnv,
    _cls: JClass,
) {
    shutdown_http();
}
