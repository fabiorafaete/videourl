use serde_json::{json, Value};

use crate::config::{get_rules, ua};
use crate::extractors::extract_video_with_rules;
use crate::http_client::http_request;
use crate::locale::get_lang_country;
use crate::types::ErrorCode;

#[derive(Debug, Clone, Default)]
pub struct SearchItem {
    pub title: String,
    pub url: String,
    pub duration: String,
    pub artist: String,
    pub album: String,
    pub kind: String,
    pub thumbnail: String,
    pub is_official: bool,
    pub url_video: String,
    pub url_audio: String,
    pub is_muxed: bool,
}

#[derive(Debug, Clone)]
pub struct SearchResult {
    pub ok: bool,
    pub platform: String,
    pub query: String,
    pub has_more: bool,
    pub next_cursor: String,
    pub items: Vec<SearchItem>,
    pub error_code: ErrorCode,
    pub error_detail: String,
}

impl SearchResult {
    pub fn err(plat: &str, q: &str, code: ErrorCode, detail: impl Into<String>) -> Self {
        Self {
            ok: false,
            platform: plat.to_string(),
            query: q.to_string(),
            has_more: false,
            next_cursor: String::new(),
            items: Vec::new(),
            error_code: code,
            error_detail: detail.into(),
        }
    }

    pub fn to_json(&self) -> String {
        let arr: Vec<Value> = self
            .items
            .iter()
            .map(|it| {
                json!({
                    "title": it.title,
                    "url": it.url,
                    "duration": it.duration,
                    "artist": it.artist,
                    "album": it.album,
                    "kind": it.kind,
                    "thumbnail": it.thumbnail,
                    "isOfficial": it.is_official,
                    "urlVideo": it.url_video,
                    "urlAudio": it.url_audio,
                    "isMuxed": it.is_muxed,
                })
            })
            .collect();

        json!({
            "ok": self.ok,
            "platform": self.platform,
            "query": self.query,
            "count": self.items.len(),
            "hasMore": self.has_more,
            "nextCursor": self.next_cursor,
            "items": arr,
            "errorCode": self.error_code as i32,
            "errorName": self.error_code.name(),
            "errorDetail": self.error_detail,
            "retryable": self.error_code.is_retryable(),
        })
        .to_string()
    }
}

fn encode_url_plus(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn collect_yt_search(node: &Value, items: &mut Vec<SearchItem>, next_tok: &mut String) {
    match node {
        Value::Object(map) => {
            if let Some(vr) = map.get("videoRenderer") {
                let vid = vr.get("videoId").and_then(|v| v.as_str()).unwrap_or("");
                let mut title = vr
                    .get("title")
                    .and_then(|t| t.get("runs"))
                    .and_then(|r| r.as_array())
                    .and_then(|a| a.first())
                    .and_then(|x| x.get("text"))
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string();
                if title.is_empty() {
                    title = vr
                        .get("title")
                        .and_then(|t| t.get("simpleText"))
                        .and_then(|s| s.as_str())
                        .unwrap_or("")
                        .to_string();
                }
                let dur = vr
                    .get("lengthText")
                    .and_then(|l| l.get("simpleText"))
                    .and_then(|s| s.as_str())
                    .unwrap_or("");
                let artist = vr
                    .get("ownerText")
                    .or_else(|| vr.get("shortBylineText"))
                    .and_then(|t| t.get("runs"))
                    .and_then(|r| r.as_array())
                    .and_then(|a| a.first())
                    .and_then(|x| x.get("text"))
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string();
                let thumbnail = vr
                    .get("thumbnail")
                    .and_then(|t| t.get("thumbnails"))
                    .and_then(|a| a.as_array())
                    .and_then(|a| a.last())
                    .and_then(|x| x.get("url"))
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string();
                if vid.len() == 11 && !title.is_empty() && !dur.is_empty() {
                    let url = format!("https://www.youtube.com/watch?v={}", vid);
                    if !items.iter().any(|it| it.url == url) {
                        items.push(SearchItem {
                            title,
                            url,
                            duration: dur.to_string(),
                            artist,
                            kind: "video".to_string(),
                            thumbnail,
                            ..Default::default()
                        });
                    }
                }
            } else if next_tok.is_empty() {
                if let Some(cc) = map.get("continuationCommand") {
                    if let Some(tok) = cc.get("token").and_then(|t| t.as_str()) {
                        *next_tok = tok.to_string();
                    }
                }
            }
            for v in map.values() {
                collect_yt_search(v, items, next_tok);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_yt_search(v, items, next_tok);
            }
        }
        _ => {}
    }
}

fn search_youtube(q: &str, limit: usize, cursor: &str, cfg: &Value) -> SearchResult {
    let mut items = Vec::new();
    let mut tok = cursor.to_string();
    let (hl, gl) = get_lang_country();
    let hdrs = vec![
        ("Content-Type".to_string(), "application/json".to_string()),
        ("Origin".to_string(), "https://www.youtube.com".to_string()),
    ];
    let desk_ua = ua(cfg, "desktop");

    let web_ver = cfg
        .get("yt_web_clients")
        .and_then(|c| c.get("web"))
        .and_then(|w| w.get("version"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("2.20251212.01.00");

    for _ in 0..3 {
        let mut payload = json!({
            "context": {
                "client": {
                    "clientName": "WEB",
                    "clientVersion": web_ver,
                    "hl": hl,
                    "gl": gl
                }
            }
        });
        if !tok.is_empty() {
            payload["continuation"] = Value::String(tok.clone());
        } else {
            payload["query"] = Value::String(q.to_string());
        }
        let r = http_request(
            "POST",
            "https://www.youtube.com/youtubei/v1/search",
            cfg,
            &payload.to_string(),
            &desk_ua,
            &hdrs,
            false,
            true,
            8_000_000,
        );
        if !r.ok || r.status != 200 {
            let code = if r.err_code != ErrorCode::Ok {
                r.err_code
            } else {
                ErrorCode::ParseFailed
            };
            return SearchResult::err("youtube", q, code, r.err_detail);
        }
        match serde_json::from_str::<Value>(&r.body) {
            Ok(parsed) => {
                let mut next_tok = String::new();
                collect_yt_search(&parsed, &mut items, &mut next_tok);
                tok = next_tok;
                if items.len() >= limit || tok.is_empty() {
                    break;
                }
            }
            Err(e) => {
                return SearchResult::err("youtube", q, ErrorCode::ParseFailed, e.to_string());
            }
        }
    }

    items.truncate(limit);
    SearchResult {
        ok: true,
        platform: "youtube".to_string(),
        query: q.to_string(),
        has_more: !tok.is_empty(),
        next_cursor: tok,
        items,
        error_code: ErrorCode::Ok,
        error_detail: String::new(),
    }
}

fn search_tiktok(q: &str, limit: usize, cursor: &str, cfg: &Value) -> SearchResult {
    let mut items = Vec::new();
    let off = if cursor.is_empty() { "1" } else { cursor };
    let q_enc = encode_url_plus(&format!("site:tiktok.com {}", q));
    let url = format!(
        "https://www.bing.com/videos/search?q={}&first={}",
        q_enc, off
    );
    let hdrs = vec![
        (
            "Accept".to_string(),
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8".to_string(),
        ),
        ("Referer".to_string(), "https://www.bing.com/".to_string()),
    ];
    let desk_ua = ua(cfg, "desktop");

    for attempt in 0..2 {
        let r = http_request("GET", &url, cfg, "", &desk_ua, &hdrs, true, true, 4_000_000);
        if !r.ok || r.status != 200 {
            let code = if r.err_code != ErrorCode::Ok {
                r.err_code
            } else {
                ErrorCode::ParseFailed
            };
            return SearchResult::err("tiktok", q, code, r.err_detail);
        }

        let mut pos = 0usize;
        while items.len() < limit {
            let Some(rel_idx) = r.body[pos..].find("vrhm=\"") else {
                break;
            };
            let s = pos + rel_idx + 6;
            let Some(rel_end) = r.body[s..].find('"') else {
                break;
            };
            let e = s + rel_end;
            pos = e + 1;
            let raw_json = r.body[s..e].replace("&quot;", "\"").replace("&amp;", "&");
            if let Ok(j) = serde_json::from_str::<Value>(&raw_json) {
                let murl = j.get("murl").and_then(|v| v.as_str()).unwrap_or("");
                let vt = j.get("vt").and_then(|v| v.as_str()).unwrap_or("").trim();
                let du = j.get("du").and_then(|v| v.as_str()).unwrap_or("");
                if murl.contains("tiktok.com/@")
                    && murl.contains("/video/")
                    && !items.iter().any(|it: &SearchItem| it.url == murl)
                {
                    items.push(SearchItem {
                        title: if vt.is_empty() {
                            murl.to_string()
                        } else {
                            vt.to_string()
                        },
                        url: murl.to_string(),
                        duration: du.to_string(),
                        ..Default::default()
                    });
                }
            }
        }
        if !items.is_empty() || attempt == 1 {
            break;
        }
    }

    let next_off = off
        .parse::<usize>()
        .map(|n| n.saturating_add(limit).to_string())
        .unwrap_or_else(|_| (1 + limit).to_string());
    SearchResult {
        ok: true,
        platform: "tiktok".to_string(),
        query: q.to_string(),
        has_more: !items.is_empty(),
        next_cursor: if items.is_empty() {
            String::new()
        } else {
            next_off
        },
        items,
        error_code: ErrorCode::Ok,
        error_detail: String::new(),
    }
}

fn fmt_sec(sec: i64) -> String {
    if sec <= 0 {
        return String::new();
    }
    format!("{:02}:{:02}", sec / 60, sec % 60)
}

fn search_dailymotion(q: &str, limit: usize, cursor: &str, cfg: &Value) -> SearchResult {
    let mut items = Vec::new();
    let page = if cursor.is_empty() { "1" } else { cursor };
    let url = format!(
        "https://api.dailymotion.com/videos?search={}&limit={}&page={}&fields=id,title,duration,url",
        encode_url_plus(q),
        limit,
        page
    );
    let r = http_request(
        "GET",
        &url,
        cfg,
        "",
        &ua(cfg, "desktop"),
        &[],
        false,
        true,
        0,
    );
    if !r.ok || r.status != 200 {
        let code = if r.err_code != ErrorCode::Ok {
            r.err_code
        } else {
            ErrorCode::ParseFailed
        };
        return SearchResult::err("dailymotion", q, code, r.err_detail);
    }
    match serde_json::from_str::<Value>(&r.body) {
        Ok(j) => {
            let has_more = j.get("has_more").and_then(|v| v.as_bool()).unwrap_or(false);
            if let Some(list) = j.get("list").and_then(|v| v.as_array()) {
                for v in list {
                    let u = v.get("url").and_then(|s| s.as_str()).unwrap_or("");
                    let t = v.get("title").and_then(|s| s.as_str()).unwrap_or("");
                    let d = fmt_sec(v.get("duration").and_then(|n| n.as_i64()).unwrap_or(0));
                    if u.starts_with("http") && !t.is_empty() {
                        items.push(SearchItem {
                            title: t.to_string(),
                            url: u.to_string(),
                            duration: d,
                            ..Default::default()
                        });
                    }
                }
            }
            let next_pg = if has_more {
                page.parse::<usize>()
                    .map(|p| p.saturating_add(1).to_string())
                    .unwrap_or_else(|_| "2".to_string())
            } else {
                String::new()
            };
            SearchResult {
                ok: true,
                platform: "dailymotion".to_string(),
                query: q.to_string(),
                has_more,
                next_cursor: next_pg,
                items,
                error_code: ErrorCode::Ok,
                error_detail: String::new(),
            }
        }
        Err(e) => SearchResult::err("dailymotion", q, ErrorCode::ParseFailed, e.to_string()),
    }
}

fn looks_like_duration(s: &str) -> bool {
    let parts: Vec<&str> = s.split(':').collect();
    (2..=3).contains(&parts.len())
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

fn split_music_subtitle(channel: &str, duration: &mut String) -> (String, String) {
    let mut artist = String::new();
    let mut album = String::new();
    for raw in channel.split("•") {
        let part = raw.trim();
        if part.is_empty() {
            continue;
        }
        if duration.is_empty() && looks_like_duration(part) {
            *duration = part.to_string();
            continue;
        }
        if matches!(
            part,
            "Song"
                | "Música"
                | "Video"
                | "Vídeo"
                | "Album"
                | "Álbum"
                | "Artist"
                | "Artista"
                | "Playlist"
        ) {
            continue;
        }
        if artist.is_empty() {
            artist = part.to_string();
        } else if album.is_empty()
            && !part.ends_with("views")
            && !part.ends_with("visualizações")
            && !part.ends_with("plays")
        {
            album = part.to_string();
        }
    }
    (artist, album)
}

fn feed_data_to_search_result(
    plat_name: &str,
    q: &str,
    limit: usize,
    feed_kind: &str,
    res: crate::feeds::FeedResult,
) -> SearchResult {
    if !res.ok {
        return SearchResult::err(plat_name, q, res.code, res.error);
    }
    let data = &res.data;
    let has_more = data
        .get("hasMore")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let next_cursor = data
        .get("nextCursor")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let mut items = Vec::new();
    if let Some(arr) = data.get("items").and_then(|v| v.as_array()) {
        for o in arr {
            let title = o
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let url = o
                .get("url")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .or_else(|| o.get("browseUrl").and_then(|v| v.as_str()))
                .unwrap_or("")
                .to_string();
            if title.is_empty() || url.is_empty() {
                continue;
            }
            let mut duration = o
                .get("duration")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let channel = o.get("channel").and_then(|v| v.as_str()).unwrap_or("");
            let (artist, album) = split_music_subtitle(channel, &mut duration);
            let thumbnail = o
                .get("thumbnail")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            items.push(SearchItem {
                title,
                url,
                duration,
                artist,
                album,
                kind: feed_kind.to_string(),
                thumbnail,
                is_official: true,
                ..Default::default()
            });
            if items.len() >= limit {
                break;
            }
        }
    }
    SearchResult {
        ok: true,
        platform: plat_name.to_string(),
        query: q.to_string(),
        has_more,
        next_cursor,
        items,
        error_code: ErrorCode::Ok,
        error_detail: String::new(),
    }
}

fn search_youtube_music(
    plat_name: &str,
    feed_name: &str,
    feed_kind: &str,
    q: &str,
    limit: usize,
    cursor: &str,
) -> SearchResult {
    let res = crate::feeds::fetch_feed(feed_name, cursor, q);
    feed_data_to_search_result(plat_name, q, limit, feed_kind, res)
}

pub fn dispatch_search(
    plat: &str,
    query: &str,
    limit: i32,
    cursor: &str,
    resolve_direct: bool,
) -> SearchResult {
    let q = query.trim();
    let p = plat.trim().to_ascii_lowercase();
    if q.is_empty() {
        return SearchResult::err(&p, q, ErrorCode::InvalidUrl, "empty search query");
    }
    let lim = if limit <= 0 {
        30
    } else {
        limit.clamp(1, 50) as usize
    };
    let cfg = get_rules();
    let mut res = match p.as_str() {
        "youtube" | "yt" => search_youtube(q, lim, cursor, &cfg),
        "youtube_music" | "ytmusic" | "ytm" | "ytm_songs" => {
            search_youtube_music(&p, "music_search", "song", q, lim, cursor)
        }
        "ytm_videos" => search_youtube_music(&p, "music_search_videos", "video", q, lim, cursor),
        "ytm_playlists" => {
            search_youtube_music(&p, "music_search_playlists", "playlist", q, lim, cursor)
        }
        "ytm_albums" => search_youtube_music(&p, "music_search_albums", "album", q, lim, cursor),
        "ytm_artists" => search_youtube_music(&p, "music_search_artists", "artist", q, lim, cursor),
        "tiktok" | "tt" => search_tiktok(q, lim, cursor, &cfg),
        "dailymotion" | "dm" => search_dailymotion(q, lim, cursor, &cfg),
        _ => SearchResult::err(
            &p,
            q,
            ErrorCode::UnsupportedPlatform,
            format!("search not supported for platform: {}", p),
        ),
    };

    if res.ok && resolve_direct {
        for it in &mut res.items {
            let ex = extract_video_with_rules(&it.url);
            if ex.ok {
                it.url_video = ex.url_video;
                it.url_audio = ex.url_audio;
                it.is_muxed = ex.is_muxed;
            }
        }
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_music_subtitle_into_artist_album_and_duration() {
        let mut dur = String::new();
        let (artist, album) = split_music_subtitle("Daft Punk • Discovery • 5:20", &mut dur);
        assert_eq!(artist, "Daft Punk");
        assert_eq!(album, "Discovery");
        assert_eq!(dur, "5:20");

        let mut existing = "4:01".to_string();
        let (a2, al2) =
            split_music_subtitle("Song • Legião Urbana • As Quatro Estações", &mut existing);
        assert_eq!(a2, "Legião Urbana");
        assert_eq!(al2, "As Quatro Estações");
        assert_eq!(existing, "4:01");
    }

    #[test]
    fn maps_youtube_music_feed_to_search_result_with_official_fields() {
        let feed = crate::feeds::FeedResult::ok(json!({
            "feed": "music_search",
            "hasMore": true,
            "nextCursor": "NEXT_CUR",
            "items": [
                {
                    "title": "Instant Crush",
                    "url": "https://music.youtube.com/watch?v=a5uQMwRMHcs",
                    "channel": "Daft Punk • Random Access Memories • 5:37",
                    "duration": "",
                    "thumbnail": "https://lh3.googleusercontent.com/cover.jpg"
                }
            ]
        }));
        let res = feed_data_to_search_result("youtube_music", "instant crush", 10, "song", feed);
        assert!(res.ok);
        assert!(res.has_more);
        assert_eq!(res.next_cursor, "NEXT_CUR");
        assert_eq!(res.items.len(), 1);
        assert_eq!(res.items[0].artist, "Daft Punk");
        assert_eq!(res.items[0].album, "Random Access Memories");
        assert_eq!(res.items[0].duration, "5:37");
        assert_eq!(res.items[0].kind, "song");
        assert!(res.items[0].is_official);

        let parsed: Value = serde_json::from_str(&res.to_json()).unwrap();
        assert_eq!(parsed["items"][0]["isOfficial"], true);
        assert_eq!(parsed["items"][0]["artist"], "Daft Punk");
    }

    #[test]
    fn collect_yt_search_extracts_artist_and_thumbnail() {
        let sample = json!({
            "contents": {
                "videoRenderer": {
                    "videoId": "dQw4w9WgXcQ",
                    "title": { "runs": [{"text": "Never Gonna Give You Up"}] },
                    "lengthText": { "simpleText": "3:33" },
                    "ownerText": { "runs": [{"text": "Rick Astley"}] },
                    "thumbnail": { "thumbnails": [{"url": "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg"}] }
                }
            }
        });
        let mut items = Vec::new();
        let mut next = String::new();
        collect_yt_search(&sample, &mut items, &mut next);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].artist, "Rick Astley");
        assert_eq!(items[0].kind, "video");
        assert!(!items[0].thumbnail.is_empty());
    }
}
