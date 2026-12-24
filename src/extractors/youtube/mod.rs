//! Extração do YouTube: percorre os clientes das regras até obter um endereço que realmente abre.
//!
//! - `innertube`: pedido em nome de cada cliente;  `player_response`: leitura da resposta;
//! - `visitor`: identificação de visitante;        `client_health`: clientes que vêm falhando;
//! - `account`: when the account of the person is used;
//! - `player_script`, `cipher` e `js_split`: endereços protegidos.

mod account;
mod cipher;
mod client_health;
mod innertube;
mod js_split;
mod player_response;
mod player_script;
mod visitor;

use serde_json::Value;
use url::Url;

use super::common::{common_hdrs, extract_between};
use crate::config::{ep, ua};
use crate::delivery::REFUSED;
use crate::http_client::{http_request, yt_session_info};
use crate::js_solver::extract_brace_block;
use crate::media_check::{check, Verdict};
use crate::types::{ErrorCode, ExtractResult};
use innertube::{Client, Outcome};
use player_response::{is_bot_check, is_members_only, LIVE_NO_HLS};

pub use innertube::set_po_token as set_yt_po_token;

/// Quantos visitantes novos sortear, no máximo, num mesmo pedido.
const MAX_VISITOR_SWAPS: usize = 3;

pub fn extract_yt_id(raw_url: &str) -> String {
    let Ok(u) = Url::parse(raw_url) else {
        return String::new();
    };
    let host = u.host_str().unwrap_or("").to_lowercase();
    let segs: Vec<&str> = u.path().trim_matches('/').split('/').collect();
    if host.contains("youtu.be") {
        if let Some(s0) = segs.first() {
            if s0.len() >= 10 {
                return s0.chars().take(11).collect();
            }
        }
    }
    if segs.len() >= 2
        && matches!(segs[0], "shorts" | "embed" | "live" | "v")
        && segs[1].len() >= 10
    {
        return segs[1].chars().take(11).collect();
    }
    for (k, v) in u.query_pairs() {
        if k == "v" && v.len() >= 10 {
            return v.chars().take(11).collect();
        }
    }
    String::new()
}

pub fn alt_client_shift(raw_url: &str) -> usize {
    let Ok(u) = Url::parse(raw_url) else {
        return 0;
    };
    for (k, v) in u.query_pairs() {
        if k == "ytl_alt" && v.len() == 1 {
            if let Some(b) = v.as_bytes().first() {
                if b.is_ascii_digit() {
                    return (*b - b'0') as usize;
                }
            }
        }
    }
    0
}

/// O que fazer depois de uma recusa com motivo.
#[derive(Debug, PartialEq, Eq)]
enum Next {
    /// O motivo é do próprio vídeo: nenhum cliente resolve.
    Stop,
    /// Pode ser só este cliente; duas recusas iguais encerram.
    Vote,
    /// Recusa passageira ou checagem de robô: outro visitante pode passar.
    OtherVisitor,
    OtherClient,
    /// Refusal of a client that only plays videos for kids: counts neither against the video nor the client.
    NotForKids,
}

fn after_denial(res: &ExtractResult, kids_only: bool) -> Next {
    match res.code() {
        _ if kids_only => Next::NotForKids,
        ErrorCode::RateLimited => Next::OtherVisitor,
        ErrorCode::LoginRequired if asks_for_login(res) => Next::OtherVisitor,
        ErrorCode::LiveNotSupported if res.error_detail == LIVE_NO_HLS => Next::OtherClient,
        ErrorCode::NoMediaFound if is_members_only(&res.error_detail.to_lowercase()) => Next::Stop,
        ErrorCode::NoMediaFound | ErrorCode::HttpNotFound => Next::Vote,
        ErrorCode::LiveNotSupported | ErrorCode::AgeOrGeoRestricted | ErrorCode::LoginRequired => {
            Next::Stop
        }
        _ => Next::OtherClient,
    }
}

fn failure(code: ErrorCode, detail: &str, source: &str, status: i32, title: &str) -> ExtractResult {
    ExtractResult::err(code, detail, "YouTube", source, status, 0, 0, title)
}

/// Checks the address the player will open first.
fn verdict(res: &ExtractResult, cfg: &Value) -> Verdict {
    if res.format == "live" {
        return Verdict::Playable; // the manifest was already read to find the audio track
    }
    let url = if res.url_audio.is_empty() {
        &res.url_video
    } else {
        &res.url_audio
    };
    check(url, &res.headers, res.format == "hls", cfg)
}

/// Only a refusal condemns the address. Without an answer the player decides: it connects again, while asking other
/// clients would wait for the same server several times and end in a refusal that never happened.
fn usable(res: &ExtractResult, cfg: &Value) -> bool {
    verdict(res, cfg) != Verdict::Refused
}

pub fn extract_youtube(raw_url: &str, cfg: &Value) -> ExtractResult {
    let video_id = extract_yt_id(raw_url);
    if video_id.is_empty() {
        return failure(
            ErrorCode::InvalidUrl,
            "youtube video id not found",
            "youtube",
            0,
            "",
        );
    }
    let alt = alt_client_shift(raw_url);
    if alt >= 2 {
        // O player falhou mais de uma vez mesmo com endereço conferido: começa do zero.
        visitor::reject(&visitor::current(&video_id, cfg));
    }

    let mut last_err = failure(
        ErrorCode::ParseFailed,
        "no player_client succeeded",
        "youtube",
        0,
        "",
    );
    let mut votes = 0;
    let mut account = account::Access::new(&yt_session_info());
    if account.goes_first() {
        if let Some(res) = with_account(&mut account, &video_id, cfg) {
            return res;
        }
    }
    for client in client_order(cfg, alt) {
        let mut swaps = match (client.depends_on_visitor, account.available()) {
            (true, false) => MAX_VISITOR_SWAPS,
            (true, true) => 1, // the account solves it sooner than drawing visitors
            (false, _) => 0,
        };
        loop {
            let vis = visitor::current(&video_id, cfg);
            let blame_visitor = match innertube::request(&client, &video_id, &vis, cfg) {
                Outcome::Unreachable(res) => return res,
                Outcome::Stream(res) => {
                    match verdict(&res, cfg) {
                        Verdict::Playable => {
                            client_health::record(&client.name, true);
                            if client.depends_on_visitor {
                                visitor::confirm(&vis);
                            }
                            return res;
                        }
                        // Says nothing about the client or the visitor.
                        Verdict::NoAnswer => return res,
                        Verdict::Refused => {}
                    }
                    last_err = failure(
                        ErrorCode::HttpForbidden,
                        REFUSED,
                        &res.source_used,
                        403,
                        &res.title,
                    );
                    true
                }
                Outcome::Denied(res) => {
                    let next = after_denial(&res, client.kids_only);
                    if next == Next::NotForKids {
                        break;
                    }
                    votes += (next == Next::Vote) as u32;
                    if next == Next::Stop || votes >= 2 {
                        return res;
                    }
                    last_err = res;
                    next == Next::OtherVisitor
                }
                Outcome::Nothing => false,
            };
            if blame_visitor && client.depends_on_visitor {
                visitor::reject(&vis);
                if swaps > 0 {
                    swaps -= 1;
                    continue;
                }
            }
            client_health::record(&client.name, false);
            if account.available() && asks_for_login(&last_err) {
                if let Some(res) = with_account(&mut account, &video_id, cfg) {
                    return res;
                }
            }
            break;
        }
    }
    from_watch_page(&video_id, cfg).unwrap_or(last_err)
}

/// "Sign in to confirm you're not a bot".
fn asks_for_login(res: &ExtractResult) -> bool {
    res.code() == ErrorCode::LoginRequired && is_bot_check(&res.error_detail)
}

/// YouTube asked for a login: the same request in the name of the account the person connected.
fn with_account(
    access: &mut account::Access,
    video_id: &str,
    cfg: &Value,
) -> Option<ExtractResult> {
    access.used();
    for client in Client::signed(cfg) {
        if let Outcome::Stream(res) = innertube::request(&client, video_id, "", cfg) {
            if usable(&res, cfg) {
                access.worked();
                return Some(res);
            }
        }
    }
    None
}

/// Clientes na ordem das regras, com os que vêm falhando no fim; nova tentativa (`alt`) começa
/// por outro.
fn client_order(cfg: &Value, alt: usize) -> Vec<Client> {
    let (degraded, mut order): (Vec<_>, Vec<_>) = Client::from_rules(cfg)
        .into_iter()
        .partition(|c| client_health::is_degraded(&c.name));
    order.extend(degraded);
    // The kids client is always the second one: further down, two refusals would end the search before it.
    let (kids, mut order): (Vec<_>, Vec<_>) = order.into_iter().partition(|c| c.kids_only);
    if !order.is_empty() {
        let shift = alt % order.len();
        order.rotate_left(shift);
    }
    let second = order.len().min(1);
    order.splice(second..second, kids);
    order
}

/// Último recurso: a resposta embutida na página do vídeo.
fn from_watch_page(video_id: &str, cfg: &Value) -> Option<ExtractResult> {
    let agent = ua(cfg, "desktop");
    let hdrs = common_hdrs(
        cfg,
        "",
        &[("Cookie", "CONSENT=YES+cb.20210328-17-p0.en+FX+100")],
    );
    let url = ep(cfg, "yt_watch").replace("%s", video_id);
    let r = http_request("GET", &url, cfg, "", &agent, &hdrs, false, true, 0);
    if !r.ok || r.status != 200 {
        return None;
    }
    let at = r.body.find("ytInitialPlayerResponse")?;
    let brace = at + r.body[at..].find('{')?;
    let mut script = extract_between(&r.body, "\"jsUrl\":\"", "\"").to_string();
    if script.starts_with('/') {
        script = format!("https://www.youtube.com{script}");
    }
    let resolve = |fs: &[&Value]| match player_script::by_url(&script, cfg) {
        Some(c) => innertube::resolve_formats(fs, Some(&c)),
        None => vec![String::new(); fs.len()],
    };
    let mut res = player_response::parse(
        extract_brace_block(&r.body, brace),
        "youtube:watch_html",
        &resolve,
    )?;
    if !res.ok {
        return None;
    }
    res.headers.insert("User-Agent".into(), agent);
    usable(&res, cfg).then_some(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::embedded_rules;

    fn denial(code: ErrorCode, detail: &str) -> Next {
        after_denial(&failure(code, detail, "t", 200, ""), false)
    }

    /// Rules with two clients and a local YouTube that always answers with `media`. Counts the requests.
    fn local_youtube(media: &str) -> (Value, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let body = serde_json::json!({
            "playabilityStatus": {"status": "OK"},
            "videoDetails": {"title": "Song"},
            "streamingData": {"adaptiveFormats": [
                {"mimeType": "video/mp4; codecs=\"avc1\"", "height": 360, "url": media},
                {"mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "bitrate": 128000, "url": media}
            ]}
        })
        .to_string();
        let srv = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let api = format!("http://{}/player", srv.local_addr().unwrap());
        let asked = std::sync::Arc::new(AtomicUsize::new(0));
        let count = asked.clone();
        std::thread::spawn(move || {
            for mut c in srv.incoming().flatten() {
                let mut reader = BufReader::new(c.try_clone().unwrap());
                let mut size = 0;
                for line in reader.by_ref().lines().map_while(Result::ok) {
                    if line.is_empty() {
                        break;
                    }
                    if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                        size = n.trim().parse().unwrap_or(0);
                    }
                }
                let _ = reader.read_exact(&mut vec![0; size]);
                count.fetch_add(1, Ordering::SeqCst);
                let _ = write!(
                    c,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let cfg = serde_json::json!({
            "media_check_timeout_sec": 1,
            "api_endpoints": {"yt_innertube": api},
            "yt_clients": [{"name": "TEST_ONE"}, {"name": "TEST_TWO"}]
        });
        (cfg, asked)
    }

    #[test]
    fn media_server_without_an_answer_is_not_a_refusal() {
        let mute = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let media = format!("http://{}/a", mute.local_addr().unwrap());
        let (cfg, asked) = local_youtube(&media);
        let res = extract_youtube("https://youtu.be/abcdefghijk", &cfg);
        assert!(res.ok, "{}", res.error_detail);
        assert_eq!(res.url_audio, media);
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn refused_media_still_asks_the_other_clients() {
        let media = crate::media_check::tests::media_server("403 Forbidden");
        let (cfg, asked) = local_youtube(&media);
        let res = extract_youtube("https://youtu.be/abcdefghijk", &cfg);
        assert!(!res.ok);
        assert_eq!(res.code(), ErrorCode::HttpForbidden);
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[test]
    fn account_is_only_for_the_robot_check() {
        let asks = |code, why| asks_for_login(&failure(code, why, "t", 200, ""));
        assert!(asks(
            ErrorCode::LoginRequired,
            "Faça login para confirmar que você não é um bot"
        ));
        assert!(!asks(ErrorCode::LoginRequired, "vídeo privado"));
        assert!(!asks(ErrorCode::NoMediaFound, "bot"));
    }

    #[test]
    fn refusal_of_the_kids_client_never_ends_the_search() {
        for code in [
            ErrorCode::NoMediaFound,
            ErrorCode::HttpNotFound,
            ErrorCode::LoginRequired,
            ErrorCode::AgeOrGeoRestricted,
            ErrorCode::RateLimited,
        ] {
            let refused = failure(code, "Este vídeo não está disponível", "t", 200, "");
            assert_eq!(after_denial(&refused, true), Next::NotForKids);
        }
    }

    #[test]
    fn decisao_depois_de_cada_recusa() {
        assert_eq!(
            denial(ErrorCode::RateLimited, "Tente mais tarde"),
            Next::OtherVisitor
        );
        assert_eq!(
            denial(ErrorCode::LoginRequired, "you're not a bot"),
            Next::OtherVisitor
        );
        assert_eq!(
            denial(ErrorCode::LoginRequired, "não é um robô"),
            Next::OtherVisitor
        );
        assert_eq!(
            denial(ErrorCode::LoginRequired, "vídeo privado"),
            Next::Stop
        );
        assert_eq!(denial(ErrorCode::AgeOrGeoRestricted, ""), Next::Stop);
        assert_eq!(denial(ErrorCode::NoMediaFound, "indisponível"), Next::Vote);
        assert_eq!(denial(ErrorCode::NoMediaFound, "members-only"), Next::Stop);
        assert_eq!(
            denial(ErrorCode::LiveNotSupported, LIVE_NO_HLS),
            Next::OtherClient
        );
        assert_eq!(denial(ErrorCode::HttpForbidden, ""), Next::OtherClient);
    }

    #[test]
    fn nova_tentativa_comeca_por_outro_cliente() {
        let cfg = embedded_rules();
        let first = |alt| client_order(cfg, alt)[0].name.clone();
        assert_ne!(first(0), first(1));
        let ordinary = Client::from_rules(cfg)
            .iter()
            .filter(|c| !c.kids_only)
            .count();
        assert_eq!(first(0), first(ordinary));
        for alt in 0..=ordinary {
            let order = client_order(cfg, alt);
            assert_eq!(order.len(), ordinary + 1);
            assert!(order[1].kids_only, "attempt {alt}");
        }
        assert!(client_order(&Value::Null, 3).is_empty());
    }

    /// Player real do YouTube (rede). Rodar: cargo test --lib real_ -- --ignored
    #[test]
    #[ignore = "usa a rede"]
    fn real_decifrador_com_o_player_atual() {
        let c =
            player_script::current(embedded_rules()).expect("player atual não pôde ser preparado");
        assert!(c.signature_timestamp > 20_000);
        let f = serde_json::json!({"signatureCipher":
            "s=AOq0QJ8wRgIhAKabcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ&sp=sig&url=https%3A%2F%2Fr1.googlevideo.com%2Fvideoplayback%3Fexpire%3D1%26n%3DZdZIqFPQK-Ty8wId"});
        let out = c
            .resolve(&[cipher::Protected::from_format(&f).unwrap()])
            .remove(0);
        assert!(
            out.contains("&sig=") && !out.contains("ZdZIqFPQK-Ty8wId"),
            "{out}"
        );
    }

    /// Cada cliente que usa decifrador entrega um endereço (rede).
    #[test]
    #[ignore = "usa a rede"]
    fn real_clientes_com_decifrador() {
        let cfg = embedded_rules();
        for c in Client::from_rules(cfg)
            .iter()
            .filter(|c| c.name == "TVHTML5_SIMPLY" || c.name == "WEB_REMIX")
        {
            let vis = visitor::current("dQw4w9WgXcQ", cfg);
            match innertube::request(c, "dQw4w9WgXcQ", &vis, cfg) {
                Outcome::Stream(r) => println!("{}: abre={}", c.name, usable(&r, cfg)),
                Outcome::Denied(r) | Outcome::Unreachable(r) => {
                    panic!("{}: {}", c.name, r.error_detail)
                }
                Outcome::Nothing => panic!("{}: sem endereço", c.name),
            }
        }
    }
}
