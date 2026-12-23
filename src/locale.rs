use once_cell::sync::Lazy;
use std::sync::RwLock;

#[derive(Default)]
struct LocaleState {
    custom: String,
    detected: String,
}

static LOCALE_STATE: Lazy<RwLock<LocaleState>> = Lazy::new(|| RwLock::new(LocaleState::default()));

fn detect_system_locale() -> String {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
        let mut buf = [0u16; 85];
        let n = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
        if n > 1 {
            let s = String::from_utf16_lossy(&buf[..(n as usize - 1)])
                .trim()
                .to_string();
            if s.len() >= 2 {
                return s;
            }
        }
    }
    "en-US".to_string()
}

pub fn get_locale() -> String {
    if let Ok(g) = LOCALE_STATE.read() {
        if !g.custom.is_empty() {
            return g.custom.clone();
        }
        if !g.detected.is_empty() {
            return g.detected.clone();
        }
    }
    let det = detect_system_locale();
    if let Ok(mut g) = LOCALE_STATE.write() {
        if !g.custom.is_empty() {
            return g.custom.clone();
        }
        g.detected = det.clone();
    }
    det
}

pub fn set_locale(loc: &str) {
    if let Ok(mut g) = LOCALE_STATE.write() {
        g.custom = loc.trim().to_string();
    }
}

pub fn get_lang_country() -> (String, String) {
    let loc = get_locale();
    let parts: Vec<&str> = loc.split(['-', '_']).collect();
    let hl = parts
        .first()
        .filter(|s| s.len() >= 2)
        .map(|s| s.to_lowercase())
        .unwrap_or_else(|| "en".to_string());
    let gl = parts
        .get(1)
        .filter(|s| s.len() == 2)
        .map(|s| s.to_uppercase())
        .unwrap_or_else(|| "US".to_string());
    (hl, gl)
}

pub fn build_accept_language() -> String {
    let loc = get_locale();
    let (hl, _) = get_lang_country();
    if hl == "en" {
        format!("{},en;q=0.9", loc)
    } else {
        format!("{},{};q=0.9,en;q=0.8", loc, hl)
    }
}
