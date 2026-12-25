use once_cell::sync::Lazy;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::RwLock;

#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorCode {
    Ok = 0,
    InvalidUrl = 1,
    UnsupportedPlatform = 2,
    NoInternet = 3,
    NetworkTimeout = 4,
    SslTls = 5,
    ConnectionReset = 6,
    HttpForbidden = 7,
    HttpNotFound = 8,
    RateLimited = 9,
    LoginRequired = 10,
    AgeOrGeoRestricted = 11,
    CaptchaRequired = 12,
    LiveNotSupported = 13,
    NoMediaFound = 14,
    ParseFailed = 15,
    ResponseTooLarge = 16,
    BufferTooSmall = 17,
    Internal = 18,
}

impl ErrorCode {
    pub fn from_i32(code: i32) -> Option<Self> {
        match code {
            0 => Some(Self::Ok),
            1 => Some(Self::InvalidUrl),
            2 => Some(Self::UnsupportedPlatform),
            3 => Some(Self::NoInternet),
            4 => Some(Self::NetworkTimeout),
            5 => Some(Self::SslTls),
            6 => Some(Self::ConnectionReset),
            7 => Some(Self::HttpForbidden),
            8 => Some(Self::HttpNotFound),
            9 => Some(Self::RateLimited),
            10 => Some(Self::LoginRequired),
            11 => Some(Self::AgeOrGeoRestricted),
            12 => Some(Self::CaptchaRequired),
            13 => Some(Self::LiveNotSupported),
            14 => Some(Self::NoMediaFound),
            15 => Some(Self::ParseFailed),
            16 => Some(Self::ResponseTooLarge),
            17 => Some(Self::BufferTooSmall),
            18 => Some(Self::Internal),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Ok => "OK",
            Self::InvalidUrl => "ERR_INVALID_URL",
            Self::UnsupportedPlatform => "ERR_UNSUPPORTED_PLATFORM",
            Self::NoInternet => "ERR_NO_INTERNET",
            Self::NetworkTimeout => "ERR_NETWORK_TIMEOUT",
            Self::SslTls => "ERR_SSL_TLS",
            Self::ConnectionReset => "ERR_CONNECTION_RESET",
            Self::HttpForbidden => "ERR_HTTP_FORBIDDEN",
            Self::HttpNotFound => "ERR_HTTP_NOT_FOUND",
            Self::RateLimited => "ERR_RATE_LIMITED",
            Self::LoginRequired => "ERR_LOGIN_REQUIRED",
            Self::AgeOrGeoRestricted => "ERR_AGE_OR_GEO_RESTRICTED",
            Self::CaptchaRequired => "ERR_CAPTCHA_REQUIRED",
            Self::LiveNotSupported => "ERR_LIVE_NOT_SUPPORTED",
            Self::NoMediaFound => "ERR_NO_MEDIA_FOUND",
            Self::ParseFailed => "ERR_PARSE_FAILED",
            Self::ResponseTooLarge => "ERR_RESPONSE_TOO_LARGE",
            Self::BufferTooSmall => "ERR_BUFFER_TOO_SMALL",
            Self::Internal => "ERR_INTERNAL",
        }
    }

    pub fn c_name(self) -> &'static [u8] {
        match self {
            Self::Ok => b"OK\0",
            Self::InvalidUrl => b"ERR_INVALID_URL\0",
            Self::UnsupportedPlatform => b"ERR_UNSUPPORTED_PLATFORM\0",
            Self::NoInternet => b"ERR_NO_INTERNET\0",
            Self::NetworkTimeout => b"ERR_NETWORK_TIMEOUT\0",
            Self::SslTls => b"ERR_SSL_TLS\0",
            Self::ConnectionReset => b"ERR_CONNECTION_RESET\0",
            Self::HttpForbidden => b"ERR_HTTP_FORBIDDEN\0",
            Self::HttpNotFound => b"ERR_HTTP_NOT_FOUND\0",
            Self::RateLimited => b"ERR_RATE_LIMITED\0",
            Self::LoginRequired => b"ERR_LOGIN_REQUIRED\0",
            Self::AgeOrGeoRestricted => b"ERR_AGE_OR_GEO_RESTRICTED\0",
            Self::CaptchaRequired => b"ERR_CAPTCHA_REQUIRED\0",
            Self::LiveNotSupported => b"ERR_LIVE_NOT_SUPPORTED\0",
            Self::NoMediaFound => b"ERR_NO_MEDIA_FOUND\0",
            Self::ParseFailed => b"ERR_PARSE_FAILED\0",
            Self::ResponseTooLarge => b"ERR_RESPONSE_TOO_LARGE\0",
            Self::BufferTooSmall => b"ERR_BUFFER_TOO_SMALL\0",
            Self::Internal => b"ERR_INTERNAL\0",
        }
    }

    pub fn is_retryable(self) -> bool {
        matches!(
            self,
            Self::NoInternet | Self::NetworkTimeout | Self::ConnectionReset | Self::RateLimited
        )
    }

    pub fn is_network_or_rate(self) -> bool {
        matches!(
            self,
            Self::NoInternet
                | Self::NetworkTimeout
                | Self::SslTls
                | Self::ConnectionReset
                | Self::RateLimited
        )
    }
}

/// One file of a video, with sound or picture only. The ranges say where a DASH player finds its header and its index.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stream {
    pub itag: i64,
    /// "video/mp4", "audio/mp4" or "audio/webm".
    pub mime: String,
    pub codecs: String,
    pub bitrate: i64,
    /// Zero for sound.
    pub width: i64,
    pub height: i64,
    pub fps: i64,
    /// "0-741"
    pub init: String,
    pub index: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractResult {
    pub ok: bool,
    pub url_video: String,
    pub url_audio: String,
    /// The same sound in Opus of high bitrate, clearer than `url_audio`; empty when there is none. Only `url_audio` was
    /// checked, so a player must go back to it if this one is refused.
    pub url_audio_high: String,
    pub is_muxed: bool,
    pub headers: HashMap<String, String>,
    pub fallback_urls: Vec<String>,
    pub source_used: String,
    pub platform: String,
    pub format: String,
    pub title: String,
    pub duration: i64,
    /// How many dB the sound is above the reference volume of the platform; negative is quieter. 0 = unknown.
    pub loudness_db: f64,
    pub error_code: i32,
    pub error_name: String,
    pub http_status: i32,
    pub win_error: i32,
    pub error_detail: String,
    pub retryable: bool,
    pub retry_after_sec: i32,
    pub rules_updated: bool,
    /// Every resolution in H.264 and the chosen sounds. Too long for the callers with a fixed buffer: only
    /// [`ExtractResult::to_json_with_streams`] writes it.
    #[serde(skip)]
    pub streams: Vec<Stream>,
}

impl Default for ExtractResult {
    fn default() -> Self {
        Self::err(ErrorCode::Internal, "uninitialized", "", "", 0, 0, 0, "")
    }
}

impl ExtractResult {
    pub fn ok(
        plat: &str,
        source: &str,
        url_video: String,
        url_audio: String,
        is_muxed: bool,
        fmt: &str,
        title: String,
        dur: i64,
        headers: HashMap<String, String>,
        fallbacks: Vec<String>,
    ) -> Self {
        Self {
            ok: true,
            url_video,
            url_audio,
            url_audio_high: String::new(),
            is_muxed,
            headers,
            fallback_urls: fallbacks,
            source_used: source.to_string(),
            platform: plat.to_string(),
            format: fmt.to_string(),
            title,
            duration: dur,
            loudness_db: 0.0,
            error_code: ErrorCode::Ok as i32,
            error_name: ErrorCode::Ok.name().to_string(),
            http_status: 200,
            win_error: 0,
            error_detail: String::new(),
            retryable: false,
            retry_after_sec: 0,
            rules_updated: false,
            streams: Vec::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn err(
        code: ErrorCode,
        detail: &str,
        plat: &str,
        source: &str,
        http_status: i32,
        win_error: i32,
        retry_after_sec: i32,
        title: &str,
    ) -> Self {
        Self {
            ok: false,
            url_video: String::new(),
            url_audio: String::new(),
            url_audio_high: String::new(),
            is_muxed: false,
            headers: HashMap::new(),
            fallback_urls: Vec::new(),
            source_used: source.to_string(),
            platform: plat.to_string(),
            format: String::new(),
            title: title.to_string(),
            duration: 0,
            loudness_db: 0.0,
            error_code: code as i32,
            error_name: code.name().to_string(),
            http_status,
            win_error,
            error_detail: detail.to_string(),
            retryable: code.is_retryable(),
            retry_after_sec,
            rules_updated: false,
            streams: Vec::new(),
        }
    }

    pub fn code(&self) -> ErrorCode {
        ErrorCode::from_i32(self.error_code).unwrap_or(ErrorCode::Internal)
    }

    /// The usual answer and the field `streams`.
    pub fn to_json_with_streams(&self) -> String {
        let Ok(serde_json::Value::Object(mut all)) = serde_json::to_value(self) else {
            return self.to_json();
        };
        all.insert("streams".into(), serde_json::json!(self.streams));
        serde_json::Value::Object(all).to_string()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| {
            r#"{"ok":false,"errorCode":18,"errorName":"ERR_INTERNAL","errorDetail":"json serialize failed"}"#.to_string()
        })
    }
}

static MAX_PREF_HEIGHT: Lazy<RwLock<i32>> = Lazy::new(|| RwLock::new(720));

pub fn set_max_height(h: i32) {
    let val = if h <= 0 { 720 } else { h.clamp(144, 4320) };
    if let Ok(mut g) = MAX_PREF_HEIGHT.write() {
        *g = val;
    }
}

pub fn get_max_height() -> i32 {
    MAX_PREF_HEIGHT.read().map(|g| *g).unwrap_or(720)
}

#[inline]
pub fn score_resolution(h: i32, max_h: i32) -> i32 {
    if h <= 0 {
        0
    } else if h <= max_h {
        h
    } else {
        max_h - (h - max_h)
    }
}
