use serde_json::Value;
use std::ffi::{c_char, c_int, CStr, CString};

use videourl::js_solver::eval_js_str;
use videourl::{
    clear_cookies, error_code_name, extract_video_url, extract_video_url_alloc, free_result,
    get_cookies, get_rules_version, init, set_cookies, set_locale, set_max_height, yt_comment,
    yt_create_playlist, yt_like, yt_playlist_add, yt_session_status, yt_subscribe,
};

unsafe fn take_cstr(p: *mut c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    let s = CStr::from_ptr(p).to_string_lossy().into_owned();
    free_result(p);
    s
}

#[test]
fn abi_init_version_and_error_names() {
    assert_eq!(init(), 0);
    assert_eq!(set_locale(c"pt-BR".as_ptr()), 0);
    assert_eq!(set_max_height(1080), 0);

    let ver = unsafe { take_cstr(get_rules_version()) };
    assert!(!ver.is_empty(), "rules version must not be empty");

    for code in 0..=18 {
        let name = unsafe { CStr::from_ptr(error_code_name(code)).to_str().unwrap() };
        assert!(!name.is_empty());
    }
    let oob = unsafe { CStr::from_ptr(error_code_name(999)).to_str().unwrap() };
    assert_eq!(oob, "ERR_INTERNAL");
}

#[test]
fn abi_invalid_url_and_small_buffer() {
    assert_eq!(init(), 0);

    let mut buf = vec![0u8; 4096];
    let ok = extract_video_url(
        c"".as_ptr(),
        buf.as_mut_ptr() as *mut c_char,
        buf.len() as c_int,
    );
    assert!(!ok);
    let s = unsafe {
        CStr::from_ptr(buf.as_ptr() as *const c_char)
            .to_str()
            .unwrap()
    };
    let v: Value = serde_json::from_str(s).unwrap();
    assert_eq!(v["ok"], false);
    assert_eq!(v["errorCode"], 1);
    assert_eq!(v["errorName"], "ERR_INVALID_URL");

    // Small buffer -> ERR_BUFFER_TOO_SMALL (17)
    let mut tiny = vec![0u8; 96];
    let direct = CString::new("https://example.com/video.mp4").unwrap();
    let ok2 = extract_video_url(
        direct.as_ptr(),
        tiny.as_mut_ptr() as *mut c_char,
        tiny.len() as c_int,
    );
    assert!(!ok2);
    let s2 = unsafe {
        CStr::from_ptr(tiny.as_ptr() as *const c_char)
            .to_str()
            .unwrap()
    };
    let v2: Value = serde_json::from_str(s2).unwrap();
    assert_eq!(v2["errorCode"], 17);
    assert_eq!(v2["errorName"], "ERR_BUFFER_TOO_SMALL");
}

#[test]
fn abi_direct_mp4_alloc_and_free() {
    assert_eq!(init(), 0);
    let u = CString::new("https://cdn.example.com/sample/test_clip.mp4").unwrap();
    let raw = extract_video_url_alloc(u.as_ptr());
    let s = unsafe { take_cstr(raw) };
    let v: Value = serde_json::from_str(&s).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["format"], "mp4");
    assert_eq!(
        v["urlVideo"],
        "https://cdn.example.com/sample/test_clip.mp4"
    );
}

#[test]
fn abi_yt_auth_guards_without_cookies() {
    assert_eq!(init(), 0);
    assert_eq!(clear_cookies(c"youtube".as_ptr()), 0);

    let st: Value = serde_json::from_str(&unsafe { take_cstr(yt_session_status()) }).unwrap();
    assert_eq!(st["ok"], false);
    assert_eq!(st["errorCode"], 10);

    let like_res: Value = serde_json::from_str(&unsafe {
        take_cstr(yt_like(c"dQw4w9WgXcQ".as_ptr(), c"like".as_ptr()))
    })
    .unwrap();
    assert_eq!(like_res["ok"], false);
    assert_eq!(like_res["errorCode"], 10);

    let sub_res: Value = serde_json::from_str(&unsafe {
        take_cstr(yt_subscribe(c"UC_x5XG1OV2P6uZZ5FSM9Ttw".as_ptr(), 1))
    })
    .unwrap();
    assert_eq!(sub_res["ok"], false);
    assert_eq!(sub_res["errorCode"], 10);

    let pl_res: Value = serde_json::from_str(&unsafe {
        take_cstr(yt_create_playlist(
            c"Test".as_ptr(),
            c"PRIVATE".as_ptr(),
            c"".as_ptr(),
        ))
    })
    .unwrap();
    assert_eq!(pl_res["ok"], false);
    assert_eq!(pl_res["errorCode"], 10);

    let add_res: Value = serde_json::from_str(&unsafe {
        take_cstr(yt_playlist_add(
            c"PL12345".as_ptr(),
            c"dQw4w9WgXcQ".as_ptr(),
        ))
    })
    .unwrap();
    assert_eq!(add_res["ok"], false);
    assert_eq!(add_res["errorCode"], 10);

    let cmt_res: Value = serde_json::from_str(&unsafe {
        take_cstr(yt_comment(c"dQw4w9WgXcQ".as_ptr(), c"hello".as_ptr()))
    })
    .unwrap();
    assert_eq!(cmt_res["ok"], false);
    assert_eq!(cmt_res["errorCode"], 10);

    // Setting dummy cookies should register >0 cookies and pass local session check
    let n = set_cookies(
        c"youtube".as_ptr(),
        c"Cookie: SAPISID=dummy123; SID=dummy456".as_ptr(),
    );
    assert_eq!(n, 2);
    let st2: Value = serde_json::from_str(&unsafe { take_cstr(yt_session_status()) }).unwrap();
    assert_eq!(st2["ok"], true);
    let dumped = unsafe { take_cstr(get_cookies(c"youtube".as_ptr())) };
    assert!(dumped.contains("SAPISID\tdummy123"));
    assert!(dumped.contains("SID\tdummy456"));
    assert_eq!(clear_cookies(c"youtube".as_ptr()), 0);
}

#[test]
fn quickjs_avalia_codigo() {
    let (ok, out) = eval_js_str(
        "(() => 'qjs_' + (21 * 2))()",
        8 * 1024 * 1024,
        512 * 1024,
        200,
    );
    assert!(ok, "eval_js_str failed: {}", out);
    assert_eq!(out, "qjs_42");
}

#[test]
fn abi_ponteiros_nulos_e_utf8_invalido_nao_derrubam() {
    let bad = [0xffu8, 0xfe, 0];
    for p in [std::ptr::null(), bad.as_ptr() as *const c_char] {
        let v: Value =
            serde_json::from_str(&unsafe { take_cstr(extract_video_url_alloc(p)) }).unwrap();
        assert_eq!(v["errorCode"], 1);
        assert_eq!(set_cookies(p, p), -1);
        assert!(!extract_video_url(p, std::ptr::null_mut(), 0));
    }
    free_result(std::ptr::null_mut());
}

#[test]
fn quickjs_limits_and_unicode() {
    // Infinite loops and unbounded recursion must fail with an error without hanging or overflowing.
    assert!(!eval_js_str("for(;;){}", 8 * 1024 * 1024, 512 * 1024, 100).0);
    assert!(
        !eval_js_str(
            "(function f(){return f()+1})()",
            8 * 1024 * 1024,
            1024 * 1024,
            1000
        )
        .0
    );
}

#[test]
fn retry_cache_key_strips_retry_params() {
    use videourl::extractors::{cache_key, normalize_url};
    let base = normalize_url("https://www.youtube.com/watch?v=dQw4w9WgXcQ");
    let retry = normalize_url("https://www.youtube.com/watch?v=dQw4w9WgXcQ&ytl_alt=1&ytl_retry=99");
    assert_eq!(cache_key(&base), (base.clone(), false));
    assert_eq!(cache_key(&retry), (base, true));
}

/// Minimal local HTTP server: verifies redirects, headers, and cookie persistence end-to-end.
#[test]
fn http_redirects_and_stores_cookies() {
    use std::io::{BufRead, BufReader, Write};
    use videourl::http_client::{http_request, set_cookies_text};
    let srv = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", srv.local_addr().unwrap());
    let h = std::thread::spawn(move || {
        let mut heads = Vec::new();
        for resp in [
            "HTTP/1.1 302 Found\r\nLocation: /done\r\nSet-Cookie: fresh=2\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
        ] {
            let (mut c, _) = srv.accept().unwrap();
            let head: Vec<String> = BufReader::new(c.try_clone().unwrap())
                .lines()
                .map_while(Result::ok)
                .take_while(|l| !l.is_empty())
                .collect();
            c.write_all(resp.as_bytes()).unwrap();
            heads.push(head.join("\n").to_lowercase());
        }
        heads
    });
    set_cookies_text("127.0.0.1", "old=1");
    let ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/140.0.0.0 Safari/537.36";
    let r = http_request(
        "GET",
        &format!("{base}/a"),
        &Value::Null,
        "",
        ua,
        &[],
        true,
        true,
        0,
    );
    assert_eq!((r.status, r.body.as_str()), (200, "ok"), "{}", r.err_detail);
    let heads = h.join().unwrap();
    assert!(heads[0].contains("old=1") && heads[0].contains("v=\"140\""));
    assert!(heads[0].contains("accept-encoding:") && heads[0].contains("accept-language:"));
    assert!(heads[1].starts_with("get /done") && heads[1].contains("fresh=2"));
}

/// Regression: exporting `shutdown` shadowed Winsock's `shutdown`; after a half-closed
/// connection, subsequent requests must never hang.
#[test]
fn http_stays_healthy_after_truncated_response() {
    use std::io::{Read, Write};
    use videourl::http_client::http_request;
    use videourl::types::ErrorCode;
    let srv = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/a", srv.local_addr().unwrap());
    std::thread::spawn(move || {
        for c in srv.incoming().flatten() {
            let mut c = c;
            let _ = c.read(&mut [0u8; 4096]);
            let _ = c.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 300000\r\nConnection: close\r\n\r\n",
            );
            let _ = c.write_all(&vec![b'x'; 300_000]);
        }
    });
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for _ in 0..3 {
            let r = http_request("GET", &url, &Value::Null, "", "ua", &[], false, true, 65536);
            tx.send(r.err_code).unwrap();
        }
    });
    for _ in 0..3 {
        let code = rx
            .recv_timeout(std::time::Duration::from_secs(8))
            .expect("DLL network client hung");
        assert_eq!(code, ErrorCode::ResponseTooLarge);
    }
}

#[test]
fn abi_get_version_is_non_empty() {
    let v = unsafe { CStr::from_ptr(videourl::get_version()).to_str().unwrap() };
    assert!(!v.is_empty());
}

#[test]
fn abi_search_empty_query_returns_retryable_field() {
    assert_eq!(init(), 0);
    let mut buf = vec![0u8; 4096];
    let ok = videourl::search_videos(
        c"youtube".as_ptr(),
        c"".as_ptr(),
        10,
        c"".as_ptr(),
        0,
        buf.as_mut_ptr() as *mut c_char,
        buf.len() as c_int,
    );
    assert!(!ok);
    let s = unsafe {
        CStr::from_ptr(buf.as_ptr() as *const c_char)
            .to_str()
            .unwrap()
    };
    let v: Value = serde_json::from_str(s).unwrap();
    assert_eq!(v["ok"], false);
    assert_eq!(v["errorCode"], 1);
    assert_eq!(v["retryable"], false);
    assert!(v["items"].is_array());
}
