//! Interpreta a resposta do YouTube: motivo de recusa e escolha dos formatos. Lógica pura: não
//! faz rede; transformar um formato em endereço é papel de quem chama.

use serde_json::Value;
use std::collections::HashMap;

use crate::locale::get_lang_country;
use crate::types::{get_max_height, score_resolution, ErrorCode, ExtractResult, Stream};

pub const LIVE_NO_HLS: &str = "live stream without HLS manifest for this client";

/// Transforma formatos em endereços, na mesma ordem (vazio = não foi possível).
pub type Resolver<'r> = dyn Fn(&[&Value]) -> Vec<String> + 'r;

pub fn is_members_only(low: &str) -> bool {
    low.contains("members-only")
        || low.contains("members on level")
        || low.contains("channel's members")
        || low.contains("membros")
}

/// Recusa passageira do YouTube ("tente novamente mais tarde"): não é defeito do vídeo.
fn is_try_later(low: &str) -> bool {
    low.contains("try again later") || low.contains("mais tarde")
}

/// "Confirme que você não é um robô": recusa do cliente/IP, outro cliente pode funcionar.
pub fn is_bot_check(reason: &str) -> bool {
    let low = reason.to_lowercase();
    low.contains("bot") || low.contains("robô")
}

fn has_word(text: &str, word: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric())
        .any(|w| w == word)
}

fn classify_playability(j: &Value, source: &str) -> Option<ExtractResult> {
    let ps = j.get("playabilityStatus").filter(|v| v.is_object())?;
    let st = ps
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_uppercase();
    let reason = ps.get("reason").and_then(|v| v.as_str()).unwrap_or("");
    let title = j
        .get("videoDetails")
        .and_then(|d| d.get("title"))
        .and_then(|t| t.as_str())
        .unwrap_or("");
    if st == "OK" || st.is_empty() {
        return None;
    }
    let low = reason.to_lowercase();
    if is_try_later(&low) {
        return Some(ExtractResult::err(
            ErrorCode::RateLimited,
            reason,
            "YouTube",
            source,
            200,
            0,
            0,
            title,
        ));
    }
    if low.contains("live")
        && (low.contains("offline") || low.contains("upcoming") || low.contains("premieres"))
    {
        return Some(ExtractResult::err(
            ErrorCode::LiveNotSupported,
            reason,
            "YouTube",
            source,
            200,
            0,
            0,
            title,
        ));
    }
    if low.contains("sign in") || low.contains("bot") || st == "LOGIN_REQUIRED" {
        if has_word(&low, "age") || has_word(&low, "idade") {
            return Some(ExtractResult::err(
                ErrorCode::AgeOrGeoRestricted,
                reason,
                "YouTube",
                source,
                200,
                0,
                0,
                title,
            ));
        }
        return Some(ExtractResult::err(
            ErrorCode::LoginRequired,
            reason,
            "YouTube",
            source,
            200,
            0,
            0,
            title,
        ));
    }
    if low.contains("country") || low.contains("region") || has_word(&low, "age") {
        return Some(ExtractResult::err(
            ErrorCode::AgeOrGeoRestricted,
            reason,
            "YouTube",
            source,
            200,
            0,
            0,
            title,
        ));
    }
    if low.contains("unavailable") || low.contains("removed") || low.contains("private") {
        return Some(ExtractResult::err(
            ErrorCode::HttpNotFound,
            reason,
            "YouTube",
            source,
            404,
            0,
            0,
            title,
        ));
    }
    if is_members_only(&low) {
        return Some(ExtractResult::err(
            ErrorCode::NoMediaFound,
            reason,
            "YouTube",
            source,
            200,
            0,
            0,
            title,
        ));
    }
    None
}

/// Motivo quando o YouTube diz que o vídeo não pode ser reproduzido.
fn unplayable_reason(j: &Value) -> Option<String> {
    let ps = j.get("playabilityStatus")?;
    let status = ps.get("status")?.as_str()?.to_lowercase();
    if !matches!(status.as_str(), "unplayable" | "error") {
        return None;
    }
    let reason = ps.get("reason").and_then(Value::as_str).unwrap_or("");
    Some(if reason.is_empty() {
        status
    } else {
        reason.to_string()
    })
}

fn text<'a>(f: &'a Value, key: &str) -> &'a str {
    f.get(key).and_then(Value::as_str).unwrap_or("")
}

fn has_address(f: &Value) -> bool {
    ["url", "signatureCipher", "cipher"]
        .iter()
        .any(|k| !text(f, k).is_empty())
}

/// Formatos com endereço de uma das listas da resposta.
fn formats<'a>(streaming: &'a Value, list: &str) -> impl Iterator<Item = &'a Value> {
    streaming
        .get(list)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|f| has_address(f))
}

/// Melhor vídeo cujo tipo passa no filtro; em empate vale o primeiro.
fn best_video<'a>(
    it: impl Iterator<Item = &'a Value>,
    wanted: impl Fn(&str) -> bool,
) -> Option<&'a Value> {
    let max_h = get_max_height();
    let mut best: Option<(i32, &Value)> = None;
    for f in it.filter(|f| wanted(text(f, "mimeType"))) {
        let height = f.get("height").and_then(Value::as_i64).unwrap_or(0) as i32;
        let score = score_resolution(height, max_h);
        if score >= 0 && best.map_or(true, |(b, _)| score > b) {
            best = Some((score, f));
        }
    }
    best.map(|(_, f)| f)
}

/// Up to this bitrate AAC is the version for slow connections (itag 139, about 50 kbps), which hisses.
const LOW_AAC_BITRATE: i64 = 70_000;

/// Idioma do usuário primeiro; depois a trilha padrão, a original e, por fim, AAC e a taxa.
/// AAC of low bitrate has no preference, and the sound compressed by YouTube (`isDrc`) loses to the original.
fn audio_score(f: &Value, lang: &str) -> i64 {
    let bitrate = f.get("bitrate").and_then(Value::as_i64).unwrap_or(0);
    let mut score = bitrate;
    let is_low = (1..=LOW_AAC_BITRATE).contains(&bitrate);
    if text(f, "mimeType").starts_with("audio/mp4") && !is_low {
        score += 10_000_000;
    }
    if f.get("isDrc").and_then(Value::as_bool).unwrap_or(false) {
        score -= 1_000_000;
    }
    if let Some(track) = f.get("audioTrack").filter(|v| v.is_object()) {
        let id = text(track, "id").to_lowercase();
        let same_lang = !lang.is_empty()
            && id
                .strip_prefix(lang)
                .is_some_and(|r| r.is_empty() || r.starts_with(['.', '-']));
        if same_lang {
            score += 1_000_000_000;
        } else if track
            .get("audioIsDefault")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            score += 500_000_000;
        } else if text(track, "displayName")
            .to_lowercase()
            .contains("original")
        {
            score += 250_000_000;
        }
    }
    score
}

fn best_audio<'a>(it: impl Iterator<Item = &'a Value>) -> Option<&'a Value> {
    let lang = get_lang_country().0.to_lowercase();
    let mut best: Option<(i64, &Value)> = None;
    for f in it.filter(|f| text(f, "mimeType").starts_with("audio/")) {
        let score = audio_score(f, &lang);
        if best.map_or(true, |(b, _)| score > b) {
            best = Some((score, f));
        }
    }
    best.map(|(_, f)| f)
}

/// Below this Opus is one of the versions for slow connections (itags 249 and 250).
const HIGH_OPUS_BITRATE: i64 = 96_000;

/// Opus of high bitrate of the same track as the chosen `audio`, which is of another kind.
fn high_opus<'a>(it: impl Iterator<Item = &'a Value>, audio: &Value) -> Option<&'a Value> {
    let track = |f: &Value| f.pointer("/audioTrack/id").cloned();
    let bitrate = |f: &Value| f.get("bitrate").and_then(Value::as_i64).unwrap_or(0);
    let is_opus = |f: &Value| {
        let mime = text(f, "mimeType");
        mime.starts_with("audio/") && mime.contains("opus")
    };
    if is_opus(audio) {
        return None;
    }
    it.filter(|f| is_opus(f) && bitrate(f) >= HIGH_OPUS_BITRATE)
        .filter(|f| track(f) == track(audio))
        .filter(|f| !f.get("isDrc").and_then(Value::as_bool).unwrap_or(false))
        .max_by_key(|f| bitrate(f))
}

/// `None` when the player could not find its way inside the file.
fn stream(f: &Value, url: &str) -> Option<Stream> {
    let number = |k: &str| f.get(k).and_then(Value::as_i64).unwrap_or(0);
    let range = |k: &str| {
        let r = f.get(k)?;
        let (start, end) = (text(r, "start"), text(r, "end"));
        (!start.is_empty() && !end.is_empty()).then(|| format!("{start}-{end}"))
    };
    let (mime, codecs) = text(f, "mimeType").split_once(';')?;
    if url.is_empty() || is_sabr_url(url) {
        return None;
    }
    Some(Stream {
        itag: number("itag"),
        mime: mime.to_string(),
        codecs: codecs.split('"').nth(1)?.to_string(),
        bitrate: number("bitrate"),
        width: number("width"),
        height: number("height"),
        fps: number("fps"),
        init: range("initRange")?,
        index: range("indexRange")?,
        url: url.to_string(),
    })
}

/// H.264 opens in the hardware of any phone or TV, which heats less than decoding by software.
fn is_h264(f: &Value) -> bool {
    let mime = text(f, "mimeType");
    mime.starts_with("video/mp4") && mime.contains("avc1")
}

/// Volume of the chosen format above the reference of YouTube, or the one of the whole video.
fn loudness_db(format: &Value, response: &Value) -> f64 {
    format
        .get("loudnessDb")
        .or_else(|| response.pointer("/playerConfig/audioConfig/loudnessDb"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
}

fn is_sabr_url(url: &str) -> bool {
    url.contains("?sabr=1") || url.contains("&sabr=1")
}

/// `None` = a resposta não traz endereço nem motivo aproveitável.
pub fn parse(raw_body: &str, source: &str, resolve: &Resolver) -> Option<ExtractResult> {
    let j: Value = serde_json::from_str(raw_body).ok()?;
    let details = j.get("videoDetails").unwrap_or(&Value::Null);
    let title = text(details, "title").to_string();
    let duration = text(details, "lengthSeconds").parse::<i64>().unwrap_or(0);
    let found = |video: String, audio: String, format: &str, dur: i64| {
        let muxed = audio.is_empty();
        ExtractResult::ok(
            "YouTube",
            source,
            video,
            audio,
            muxed,
            format,
            title.clone(),
            dur,
            HashMap::new(),
            Vec::new(),
        )
    };
    let streaming = j.get("streamingData").filter(|v| v.is_object());
    let hls = streaming.map_or("", |s| text(s, "hlsManifestUrl"));

    let flag = |k: &str| details.get(k).and_then(Value::as_bool).unwrap_or(false);
    if flag("isLiveContent") && flag("isLive") {
        return Some(if hls.starts_with("https://") {
            found(hls.into(), String::new(), "live", 0)
        } else {
            ExtractResult::err(
                ErrorCode::LiveNotSupported,
                LIVE_NO_HLS,
                "YouTube",
                source,
                200,
                0,
                0,
                &title,
            )
        });
    }

    if let Some(s) = streaming {
        let adaptive = || formats(s, "adaptiveFormats");
        let audio = best_audio(adaptive());
        // Áudio e vídeo separados primeiro: o MP4 único costuma ser recusado pelo servidor.
        // Vídeo separado sem áudio não serve: sairia mudo.
        let separate = [
            (
                best_video(adaptive(), |m| {
                    m.starts_with("video/mp4") && m.contains("avc1")
                }),
                "mp4",
            ),
            (
                best_video(adaptive(), |m| m.starts_with("video/") && m.contains("vp9")),
                "webm",
            ),
        ];
        for (video, format) in separate {
            let (Some(v), Some(a)) = (video, audio) else {
                continue;
            };
            let high = high_opus(adaptive(), a);
            let mut wanted: Vec<&Value> = [v, a].into_iter().chain(high).collect();
            wanted.extend(adaptive().filter(|f| is_h264(f)));
            let urls = resolve(&wanted);
            if let [v, a, rest @ ..] = urls.as_slice() {
                if !v.is_empty() && !a.is_empty() && !is_sabr_url(v) && !is_sabr_url(a) {
                    let mut res = found(v.clone(), a.clone(), format, duration);
                    res.loudness_db = loudness_db(audio?, &j);
                    if let Some(url) = rest.first().filter(|u| high.is_some() && !is_sabr_url(u)) {
                        res.url_audio_high = url.clone();
                    }
                    // The first one is the chosen picture, which is again among the resolutions.
                    let files = wanted.iter().zip(&urls).skip(1);
                    res.streams = files.filter_map(|(f, url)| stream(f, url)).collect();
                    if !res.streams.iter().any(|s| s.height > 0) {
                        res.streams.clear();
                    }
                    return Some(res);
                }
            }
        }
        if let Some(m) = best_video(formats(s, "formats"), |m| m.contains("video/mp4")) {
            if let Some(url) = resolve(&[m])
                .into_iter()
                .find(|u| !u.is_empty() && !is_sabr_url(u))
            {
                let mut res = found(url, String::new(), "mp4", duration);
                res.loudness_db = loudness_db(m, &j);
                return Some(res);
            }
        }
        if !hls.is_empty() {
            return Some(found(hls.into(), String::new(), "hls", duration));
        }
    }

    classify_playability(&j, source).or_else(|| {
        let why = unplayable_reason(&j)?;
        Some(ExtractResult::err(
            ErrorCode::NoMediaFound,
            &why,
            "YouTube",
            source,
            200,
            0,
            0,
            &title,
        ))
    })
}

pub fn best_live_audio(master: &str) -> String {
    let mut best = String::new();
    let mut best_score = -1i32;
    for line in master.lines() {
        if !line.starts_with("#EXT-X-MEDIA:") || !line.contains("TYPE=AUDIO") {
            continue;
        }
        let Some(i) = line.find("URI=\"") else {
            continue;
        };
        let rest = &line[i + 5..];
        let Some(j) = rest.find('"') else {
            continue;
        };
        let uri = &rest[..j];
        if !uri.starts_with("https://") {
            continue;
        }
        let score = if uri.contains("/itag/234/") {
            3
        } else if uri.contains("/itag/233/") {
            2
        } else if line.contains("DEFAULT=YES") {
            1
        } else {
            0
        };
        if score > best_score {
            best_score = score;
            best = uri.to_string();
        }
    }
    if best.is_empty() {
        best = lightest_variant(master);
    }
    best
}

/// Web clients send sound and picture together. The lightest variant with full quality sound (AAC-LC) avoids
/// spending data, and stopping, because of a picture nobody sees.
fn lightest_variant(master: &str) -> String {
    let mut best: Option<((bool, u64), &str)> = None;
    let mut lines = master.lines();
    while let Some(line) = lines.next() {
        let Some(info) = line.strip_prefix("#EXT-X-STREAM-INF:") else {
            continue;
        };
        let Some(uri) = lines.next().filter(|u| u.starts_with("https://")) else {
            continue;
        };
        if !info.contains("mp4a") {
            continue;
        }
        let bandwidth = info
            .split(',')
            .find_map(|p| p.strip_prefix("BANDWIDTH="))
            .and_then(|b| b.parse().ok())
            .unwrap_or(u64::MAX);
        let rank = (!info.contains("mp4a.40.2"), bandwidth);
        if best.map_or(true, |(b, _)| rank < b) {
            best = Some((rank, uri));
        }
    }
    best.map(|(_, uri)| uri.to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn live_without_separate_sound_uses_the_lightest_variant() {
        let master = "#EXTM3U\n\
            #EXT-X-STREAM-INF:BANDWIDTH=290288,CODECS=\"mp4a.40.5,avc1.42c00b\"\nhttps://m/91\n\
            #EXT-X-STREAM-INF:BANDWIDTH=2969452,CODECS=\"avc1.4d401f,mp4a.40.2\"\nhttps://m/95\n\
            #EXT-X-STREAM-INF:BANDWIDTH=1209862,CODECS=\"avc1.4d401e,mp4a.40.2\"\nhttps://m/93\n\
            #EXT-X-STREAM-INF:BANDWIDTH=100,CODECS=\"avc1.4d401e\"\nhttps://m/mute\n";
        assert_eq!(best_live_audio(master), "https://m/93");
        assert_eq!(
            best_live_audio("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1"),
            ""
        );
    }

    const MUX: &str = r#""formats":[{"itag":18,"mimeType":"video/mp4; codecs=\"avc1, mp4a\"","height":360,"url":"https://m/mux"}]"#;
    const VID: &str = r#"{"itag":136,"mimeType":"video/mp4; codecs=\"avc1\"","height":720,"url":"https://m/vid"}"#;
    const AUD: &str = r#"{"itag":140,"mimeType":"audio/mp4; codecs=\"mp4a\"","bitrate":128000,"url":"https://m/aud"}"#;

    fn parse(streaming: &str) -> ExtractResult {
        let body = format!(r#"{{"videoDetails":{{"title":"T"}},"streamingData":{{{streaming}}}}}"#);
        super::parse(&body, "t", &|fs| {
            fs.iter().map(|f| text(f, "url").to_string()).collect()
        })
        .unwrap()
    }

    fn playability(status: &str, reason: &str) -> Option<ErrorCode> {
        let j = json!({"playabilityStatus": {"status": status, "reason": reason}});
        classify_playability(&j, "t").map(|r| r.code())
    }

    #[test]
    fn prefere_audio_e_video_separados_ao_mp4_unico() {
        let r = parse(&format!(r#"{MUX},"adaptiveFormats":[{VID},{AUD}]"#));
        assert_eq!(
            (r.url_video.as_str(), r.url_audio.as_str()),
            ("https://m/vid", "https://m/aud")
        );
        assert!(!r.is_muxed);
    }

    fn chosen_audio(formats: &[Value]) -> i64 {
        best_audio(formats.iter()).unwrap()["itag"]
            .as_i64()
            .unwrap()
    }

    #[test]
    fn low_bitrate_aac_never_beats_good_opus() {
        let aac = |itag: i64, bitrate: i64| json!({"itag": itag, "mimeType": "audio/mp4; codecs=\"mp4a\"", "bitrate": bitrate});
        let opus =
            json!({"itag": 251, "mimeType": "audio/webm; codecs=\"opus\"", "bitrate": 150_000});
        assert_eq!(chosen_audio(&[aac(139, 49_000), opus.clone()]), 251);
        assert_eq!(
            chosen_audio(&[aac(139, 49_000), opus.clone(), aac(140, 130_000)]),
            140
        );
        assert_eq!(chosen_audio(&[aac(139, 49_000)]), 139);
        // Without a bitrate nothing says that it is the low one.
        let unknown = json!({"itag": 140, "mimeType": "audio/mp4"});
        assert_eq!(chosen_audio(&[opus, unknown]), 140);
    }

    #[test]
    fn original_sound_wins_over_the_compressed_one() {
        let drc = json!({"itag": 1, "mimeType": "audio/mp4", "bitrate": 131_000, "isDrc": true});
        let original = json!({"itag": 2, "mimeType": "audio/mp4", "bitrate": 130_000});
        assert_eq!(chosen_audio(&[drc.clone(), original]), 2);
        assert_eq!(chosen_audio(&[drc]), 1);
    }

    #[test]
    fn gives_high_opus_beside_the_usual_sound() {
        let opus = |url: &str, bitrate: i64, extra: &str| {
            format!(
                r#"{{"mimeType":"audio/webm; codecs=\"opus\"","bitrate":{bitrate},"url":"{url}"{extra}}}"#
            )
        };
        let high = |formats: &str| {
            let r = parse(&format!(r#""adaptiveFormats":[{VID},{AUD},{formats}]"#));
            assert_eq!(r.url_audio, "https://m/aud");
            r.url_audio_high
        };
        let good = opus("https://m/251", 150_000, "");
        let low = opus("https://m/249", 60_000, "");
        assert_eq!(high(&format!("{low},{good}")), "https://m/251");
        assert_eq!(high(&low), "");
        assert_eq!(high(&opus("https://m/v?sabr=1", 150_000, "")), "");
        assert_eq!(high(&opus("https://m/x", 150_000, r#","isDrc":true"#)), "");
        // A language of no computer: the one of the system would win the choice.
        let other = r#","audioTrack":{"id":"zz.3"}"#;
        assert_eq!(high(&opus("https://m/dub", 150_000, other)), "");
        // Opus is already the chosen one when there is no other.
        let only = parse(&format!(r#""adaptiveFormats":[{VID},{good}]"#));
        assert_eq!(only.url_audio, "https://m/251");
        assert_eq!(only.url_audio_high, "");
    }

    #[test]
    fn tells_how_loud_the_chosen_sound_is() {
        let loud = AUD.replace("\"bitrate\"", "\"loudnessDb\":6.8,\"bitrate\"");
        let r = parse(&format!(r#"{MUX},"adaptiveFormats":[{VID},{loud}]"#));
        assert_eq!(r.loudness_db, 6.8);
        let json: Value = serde_json::from_str(&r.to_json()).unwrap();
        assert_eq!(json["loudnessDb"], 6.8);
        // Without it, or with something strange in its place, the volume is unknown.
        let r = parse(&format!(r#"{MUX},"adaptiveFormats":[{VID},{AUD}]"#));
        assert_eq!(r.loudness_db, 0.0);
        let strange = json!({"loudnessDb": "loud"});
        assert_eq!(loudness_db(&strange, &Value::Null), 0.0);
        let video = json!({"playerConfig": {"audioConfig": {"loudnessDb": -3.5}}});
        assert_eq!(loudness_db(&json!({}), &video), -3.5);
    }

    #[test]
    fn sem_audio_separado_usa_o_mp4_unico_e_nunca_video_mudo() {
        let r = parse(&format!(r#"{MUX},"adaptiveFormats":[{VID}]"#));
        assert_eq!(r.url_video, "https://m/mux");
        assert!(r.is_muxed && r.url_audio.is_empty());
    }

    #[test]
    fn recusa_passageira_nao_vira_video_indisponivel() {
        let pt = "Este conteúdo não está disponível. Tente novamente mais tarde.";
        let en = "This content isn't available, try again later.";
        assert_eq!(playability("UNPLAYABLE", pt), Some(ErrorCode::RateLimited));
        assert_eq!(playability("UNPLAYABLE", en), Some(ErrorCode::RateLimited));
        assert_eq!(playability("ERROR", "Este vídeo não está disponível"), None);
        assert_eq!(playability("OK", ""), None);
    }

    #[test]
    fn idade_so_como_palavra_inteira() {
        assert_eq!(
            playability("LOGIN_REQUIRED", "Sign in to confirm your age"),
            Some(ErrorCode::AgeOrGeoRestricted)
        );
        assert_eq!(
            playability("LOGIN_REQUIRED", "Faça login para confirmar sua idade"),
            Some(ErrorCode::AgeOrGeoRestricted)
        );
        assert_eq!(
            playability("LOGIN_REQUIRED", "Sign in to confirm you're not a bot"),
            Some(ErrorCode::LoginRequired)
        );
        assert_eq!(playability("UNPLAYABLE", "Veja a mensagem"), None);
    }

    #[test]
    fn endereco_que_nao_resolve_cai_para_o_proximo_formato() {
        let body = format!(r#"{{"streamingData":{{{MUX},"adaptiveFormats":[{VID},{AUD}]}}}}"#);
        let only_mux = |fs: &[&Value]| {
            fs.iter()
                .map(|f| text(f, "url").to_string())
                .map(|u| if u.ends_with("mux") { u } else { String::new() })
                .collect()
        };
        assert_eq!(
            super::parse(&body, "t", &only_mux).unwrap().url_video,
            "https://m/mux"
        );
        assert!(super::parse(&body, "t", &|fs| vec![String::new(); fs.len()]).is_none());
        assert!(super::parse("lixo", "t", &|_| Vec::new()).is_none());
    }

    #[test]
    fn rejects_sabr_stream_urls() {
        let body = format!(r#"{{"streamingData":{{{MUX},"adaptiveFormats":[{VID},{AUD}]}}}}"#);
        let sabr_separate = |fs: &[&Value]| {
            fs.iter()
                .map(|f| {
                    let u = text(f, "url");
                    if u.ends_with("mux") {
                        u.to_string()
                    } else {
                        format!("{u}?sabr=1")
                    }
                })
                .collect()
        };
        assert_eq!(
            super::parse(&body, "t", &sabr_separate).unwrap().url_video,
            "https://m/mux"
        );
        let all_sabr = |fs: &[&Value]| {
            fs.iter()
                .map(|f| format!("{}?sabr=1", text(f, "url")))
                .collect()
        };
        assert!(super::parse(&body, "t", &all_sabr).is_none());
    }

    #[test]
    fn every_resolution_comes_with_its_place_in_the_file() {
        let file = |itag: i64, kind: &str, extra: &str| {
            format!(
                r#"{{"itag":{itag},"mimeType":"{kind}","bitrate":130000,"url":"https://m/{itag}"{extra},
                "initRange":{{"start":"0","end":"741"}},"indexRange":{{"start":"742","end":"1229"}}}}"#
            )
        };
        let avc = r#"video/mp4; codecs=\"avc1.640028\""#;
        let list = [
            file(137, avc, r#","width":1920,"height":1080,"fps":25"#),
            file(136, avc, r#","width":1280,"height":720,"fps":25"#),
            file(248, r#"video/webm; codecs=\"vp9\""#, r#","height":1080"#),
            file(140, r#"audio/mp4; codecs=\"mp4a.40.2\""#, ""),
            file(251, r#"audio/webm; codecs=\"opus\""#, ""),
            // Without the ranges the player could not open it.
            format!(r#"{{"itag":160,"mimeType":"{avc}","height":144,"url":"https://m/160"}}"#),
        ];
        let res = parse(&format!(r#""adaptiveFormats":[{}]"#, list.join(",")));
        let itags: Vec<i64> = res.streams.iter().map(|s| s.itag).collect();
        assert_eq!(itags, [140, 251, 137, 136]);
        let hd = &res.streams[2];
        assert_eq!((hd.width, hd.height, hd.fps), (1920, 1080, 25));
        assert_eq!((&*hd.mime, &*hd.codecs), ("video/mp4", "avc1.640028"));
        assert_eq!((&*hd.init, &*hd.index), ("0-741", "742-1229"));
        assert_eq!(hd.url, "https://m/137");
        assert!(
            !res.to_json().contains("streams"),
            "fixed buffers of other apps"
        );
        let long: Value = serde_json::from_str(&res.to_json_with_streams()).unwrap();
        assert_eq!(long["streams"][3]["height"], 720);
        assert_eq!(long["urlAudio"], "https://m/140");
    }
}
