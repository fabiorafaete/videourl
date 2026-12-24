use serde_json::Value;
use std::env;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::io::{self, Write};
use std::path::Path;
use std::time::{Duration, Instant};

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryA(lpLibFileName: *const c_char) -> *mut c_void;
    fn GetProcAddress(hModule: *mut c_void, lpProcName: *const c_char) -> *mut c_void;
    fn FreeLibrary(hLibModule: *mut c_void) -> c_int;
}

type FnInit = unsafe extern "C" fn() -> c_int;
type FnShutdown = unsafe extern "C" fn();
type FnPrewarm = unsafe extern "C" fn();
type FnExtractAlloc = unsafe extern "C" fn(*const c_char) -> *mut c_char;
type FnFreeResult = unsafe extern "C" fn(*mut c_char);
type FnSetCookies = unsafe extern "C" fn(*const c_char, *const c_char) -> c_int;

type MpvCreate = unsafe extern "C" fn() -> *mut c_void;
type MpvInitialize = unsafe extern "C" fn(*mut c_void) -> c_int;
type MpvSetOptionString = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
type MpvCommand = unsafe extern "C" fn(*mut c_void, *const *const c_char) -> c_int;
type MpvGetPropertyString = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_char;
type MpvFree = unsafe extern "C" fn(*mut c_void);
type MpvTerminateDestroy = unsafe extern "C" fn(*mut c_void);

unsafe fn sym<T>(lib: *mut c_void, name: &CStr) -> T {
    let p = GetProcAddress(lib, name.as_ptr());
    assert!(!p.is_null(), "missing symbol {:?}", name);
    std::mem::transmute_copy(&p)
}

struct VideoDll {
    lib: *mut c_void,
    init: FnInit,
    shutdown: FnShutdown,
    prewarm: FnPrewarm,
    extract_alloc: FnExtractAlloc,
    free_result: FnFreeResult,
    set_cookies: FnSetCookies,
}

impl VideoDll {
    unsafe fn load(path: &str) -> Self {
        let cpath = CString::new(path).unwrap();
        let lib = LoadLibraryA(cpath.as_ptr());
        assert!(!lib.is_null(), "Failed to load {}", path);
        let init: FnInit = sym(lib, c"init");
        let shutdown: FnShutdown = sym(lib, c"shutdown");
        let prewarm: FnPrewarm = sym(lib, c"prewarm");
        let extract_alloc: FnExtractAlloc = sym(lib, c"extract_video_url_alloc");
        let free_result: FnFreeResult = sym(lib, c"free_result");
        let set_cookies: FnSetCookies = sym(lib, c"set_cookies");
        assert_eq!(init(), 0);
        Self {
            lib,
            init,
            shutdown,
            prewarm,
            extract_alloc,
            free_result,
            set_cookies,
        }
    }

    fn extract(&self, url: &str) -> Value {
        let cu = CString::new(url).unwrap();
        unsafe {
            let ptr = (self.extract_alloc)(cu.as_ptr());
            let s = CStr::from_ptr(ptr).to_string_lossy().into_owned();
            (self.free_result)(ptr);
            serde_json::from_str(&s).unwrap_or(Value::Null)
        }
    }
}

impl Drop for VideoDll {
    fn drop(&mut self) {
        unsafe {
            (self.shutdown)();
            FreeLibrary(self.lib);
        }
    }
}

struct MpvDll {
    lib: *mut c_void,
    create: MpvCreate,
    initialize: MpvInitialize,
    set_option_string: MpvSetOptionString,
    command: MpvCommand,
    get_property_string: MpvGetPropertyString,
    free: MpvFree,
    terminate_destroy: MpvTerminateDestroy,
}

impl MpvDll {
    unsafe fn load(path: &str) -> Self {
        let cpath = CString::new(path).unwrap();
        let lib = LoadLibraryA(cpath.as_ptr());
        assert!(!lib.is_null(), "Failed to load {}", path);
        Self {
            lib,
            create: sym(lib, c"mpv_create"),
            initialize: sym(lib, c"mpv_initialize"),
            set_option_string: sym(lib, c"mpv_set_option_string"),
            command: sym(lib, c"mpv_command"),
            get_property_string: sym(lib, c"mpv_get_property_string"),
            free: sym(lib, c"mpv_free"),
            terminate_destroy: sym(lib, c"mpv_terminate_destroy"),
        }
    }

    fn test_playback(
        &self,
        video_url: &str,
        audio_url: &str,
        headers: &serde_json::Map<String, Value>,
    ) -> (bool, String) {
        unsafe {
            let ctx = (self.create)();
            if ctx.is_null() {
                return (false, "mpv_create null".to_string());
            }
            (self.set_option_string)(ctx, c"vo".as_ptr(), c"null".as_ptr());
            (self.set_option_string)(ctx, c"ao".as_ptr(), c"null".as_ptr());
            (self.set_option_string)(ctx, c"ytdl".as_ptr(), c"no".as_ptr());
            (self.set_option_string)(ctx, c"network-timeout".as_ptr(), c"10".as_ptr());

            if let Some(ua) = headers.get("User-Agent").and_then(|v| v.as_str()) {
                if let Ok(cua) = CString::new(ua) {
                    (self.set_option_string)(ctx, c"user-agent".as_ptr(), cua.as_ptr());
                }
            }
            let mut extra_hdrs = Vec::new();
            for (k, v) in headers {
                if k.eq_ignore_ascii_case("User-Agent") {
                    continue;
                }
                if let Some(vs) = v.as_str() {
                    extra_hdrs.push(format!("{}: {}", k, vs));
                }
            }
            if !extra_hdrs.is_empty() {
                if let Ok(ch) = CString::new(extra_hdrs.join(",")) {
                    (self.set_option_string)(ctx, c"http-header-fields".as_ptr(), ch.as_ptr());
                }
            }
            if !audio_url.is_empty() {
                if let Ok(ca) = CString::new(audio_url) {
                    (self.set_option_string)(ctx, c"audio-files".as_ptr(), ca.as_ptr());
                }
            }

            if (self.initialize)(ctx) < 0 {
                (self.terminate_destroy)(ctx);
                return (false, "mpv_initialize failed".to_string());
            }

            let cu = CString::new(video_url).unwrap();
            let args = [c"loadfile".as_ptr(), cu.as_ptr(), std::ptr::null()];
            (self.command)(ctx, args.as_ptr());

            let start = Instant::now();
            let mut ok = false;
            let mut detail = String::from("timeout waiting for mpv tracks/duration");
            while start.elapsed() < Duration::from_secs(10) {
                let dur_p = (self.get_property_string)(ctx, c"duration".as_ptr());
                let tracks_p = (self.get_property_string)(ctx, c"track-list/count".as_ptr());
                let dur_s = if !dur_p.is_null() {
                    let s = CStr::from_ptr(dur_p).to_string_lossy().into_owned();
                    (self.free)(dur_p as *mut c_void);
                    s
                } else {
                    String::new()
                };
                let tr_s = if !tracks_p.is_null() {
                    let s = CStr::from_ptr(tracks_p).to_string_lossy().into_owned();
                    (self.free)(tracks_p as *mut c_void);
                    s
                } else {
                    String::new()
                };
                let tr_cnt: i32 = tr_s.parse().unwrap_or(0);
                let dur_f: f64 = dur_s.parse().unwrap_or(0.0);
                if tr_cnt > 0 && dur_f > 0.0 {
                    ok = true;
                    detail = format!("tracks={} duration={:.1}s", tr_cnt, dur_f);
                    break;
                }
                std::thread::sleep(Duration::from_millis(120));
            }
            (self.terminate_destroy)(ctx);
            (ok, detail)
        }
    }
}

impl Drop for MpvDll {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.lib);
        }
    }
}

fn find_dll(candidates: &[&str]) -> String {
    for c in candidates {
        if Path::new(c).exists() {
            return (*c).to_string();
        }
    }
    panic!("DLL not found in candidates: {:?}", candidates);
}

pub fn run() {
    let args: Vec<String> = env::args().collect();
    let stress = args.iter().any(|a| a == "--stress");
    let batch = args.iter().any(|a| a == "--batch") || stress;

    let vdll_path = find_dll(&[
        r"target\release\videourl.dll",
        r"c:\Users\fabio\player\videourl_rust\target\release\videourl.dll",
    ]);
    let mpv_path = find_dll(&[
        r"c:\Users\fabio\player\videourl_nim\youtube_lite\lib\libmpv-2.dll",
        r"..\videourl_nim\youtube_lite\lib\libmpv-2.dll",
    ]);

    println!("Loading videourl.dll: {}", vdll_path);
    println!("Loading libmpv-2.dll: {}", mpv_path);

    let vdll = unsafe { VideoDll::load(&vdll_path) };
    let mpv = unsafe { MpvDll::load(&mpv_path) };
    let _ = vdll.init;
    let _ = vdll.set_cookies;

    if !batch {
        print!("Paste video URL: ");
        io::stdout().flush().unwrap();
        let mut line = String::new();
        io::stdin().read_line(&mut line).unwrap();
        let u = line.trim();
        let t0 = Instant::now();
        let res = vdll.extract(u);
        println!("Extract ({:?}): {}", t0.elapsed(), res);
        if res["ok"] == true {
            let v = res["urlVideo"].as_str().unwrap_or("");
            let a = res["urlAudio"].as_str().unwrap_or("");
            let empty_map = serde_json::Map::new();
            let h = res["headers"].as_object().unwrap_or(&empty_map);
            let (ok, info) = mpv.test_playback(v, a, h);
            println!("MPV playback ok={} ({})", ok, info);
        }
        return;
    }

    println!("Running prewarm...");
    let pw0 = Instant::now();
    unsafe { (vdll.prewarm)() };
    println!("Prewarm done in {:?}", pw0.elapsed());

    let cases = vec![
        (
            "YouTube Watch",
            "https://www.youtube.com/watch?v=jNQXAC9IVRw",
        ),
        ("YouTube 2", "https://www.youtube.com/watch?v=2RfmWRtB_Po"),
        (
            "YouTube Music",
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ",
        ),
        (
            "YouTube Shorts",
            "https://www.youtube.com/shorts/dQw4w9WgXcQ",
        ),
        (
            "TikTok",
            "https://www.tiktok.com/@tiktok/video/7106594312292453675",
        ),
        ("Instagram", "https://www.instagram.com/reel/C8v1Z9xO0p1/"),
    ];

    let mut passed = 0usize;
    let empty_map = serde_json::Map::new();
    for (label, url) in &cases {
        let t0 = Instant::now();
        let res = vdll.extract(url);
        let dt = t0.elapsed();
        if res["ok"] == true {
            let v = res["urlVideo"].as_str().unwrap_or("");
            let a = res["urlAudio"].as_str().unwrap_or("");
            let h = res["headers"].as_object().unwrap_or(&empty_map);
            let src = res["sourceUsed"].as_str().unwrap_or("");
            let (mpv_ok, mpv_info) = mpv.test_playback(v, a, h);
            println!(
                "[OK] {} | src={} | extract={:?} | mpv={} ({})",
                label, src, dt, mpv_ok, mpv_info
            );
            if mpv_ok {
                passed += 1;
            }
        } else {
            println!(
                "[ERR] {} | extract={:?} | code={} ({}) | detail={}",
                label,
                dt,
                res["errorCode"],
                res["errorName"].as_str().unwrap_or(""),
                res["errorDetail"].as_str().unwrap_or("")
            );
        }
    }
    println!("Batch summary: {}/{} played in libmpv", passed, cases.len());

    if stress {
        println!("\n--- Stress Test: 10 YouTube / YouTube Music burst calls ---");
        let burst = [
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://music.youtube.com/watch?v=kJQP7kiw5Fk",
            "https://music.youtube.com/watch?v=9bZkp7q19f0",
            "https://music.youtube.com/watch?v=JGwWNGJdvx8",
            "https://music.youtube.com/watch?v=RgKAFK5djSk",
            "https://www.youtube.com/watch?v=jNQXAC9IVRw",
            "https://www.youtube.com/watch?v=2RfmWRtB_Po",
            "https://www.youtube.com/watch?v=OPf0YbXqDm0",
            "https://www.youtube.com/watch?v=YQHsXMglC9A",
            "https://www.youtube.com/watch?v=fRh_vgS2dFE",
        ];
        let mut ok_cnt = 0usize;
        let t_all = Instant::now();
        for (i, u) in burst.iter().enumerate() {
            let t0 = Instant::now();
            let r = vdll.extract(u);
            let ok = r["ok"] == true;
            if ok {
                ok_cnt += 1;
            }
            println!(
                "  #{:02} ok={} {:?} src={} err={}",
                i + 1,
                ok,
                t0.elapsed(),
                r["sourceUsed"].as_str().unwrap_or(""),
                r["errorName"].as_str().unwrap_or("")
            );
        }
        println!(
            "Stress result: {}/{} succeeded in {:?}",
            ok_cnt,
            burst.len(),
            t_all.elapsed()
        );
    }
}
