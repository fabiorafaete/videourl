//! Pedido de reprodução à API interna do YouTube em nome de um cliente (aplicativo).

use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::sync::RwLock;

use super::cipher::{Cipher, Protected};
use super::player_response::{best_live_audio, parse};
use super::player_script;
use crate::config::{cv, ep, ua};
use crate::delivery::REFUSED;
use crate::extractors::common::classify_http_fail;
use crate::http_client::{build_yt_auth_header, http_request};
use crate::locale::get_lang_country;
use crate::types::{ErrorCode, ExtractResult};

const ORIGIN: &str = "https://www.youtube.com";

static PO_TOKEN: Lazy<RwLock<String>> = Lazy::new(|| RwLock::new(String::new()));

pub fn set_po_token(tok: &str) {
    if let Ok(mut g) = PO_TOKEN.write() {
        *g = tok.trim().to_string();
    }
}

fn po_token() -> String {
    PO_TOKEN.read().map(|g| g.clone()).unwrap_or_default()
}

/// Um cliente da lista `yt_clients` das regras.
pub struct Client {
    pub name: String,
    version: String,
    id: String,
    user_agent: String,
    os_name: String,
    os_version: String,
    device_make: String,
    device_model: String,
    sdk_version: u32,
    /// Os endereços vêm protegidos: precisa do decifrador do player.
    ciphered: bool,
    /// Recusa neste cliente é culpa do visitante sorteado, não do vídeo.
    pub depends_on_visitor: bool,
    /// Only plays videos made for kids, which most clients refuse. Its refusal says nothing about the video.
    pub kids_only: bool,
    /// Asks in the name of the account the person connected.
    signed: bool,
}

impl Client {
    pub fn from_rules(cfg: &Value) -> Vec<Self> {
        Self::from_list(cfg, "yt_clients", false)
    }

    /// Only for when YouTube asks for a login: the account stays out of everything that works without it.
    pub fn signed(cfg: &Value) -> Vec<Self> {
        Self::from_list(cfg, "yt_signed_clients", true)
    }

    fn from_list(cfg: &Value, key: &str, signed: bool) -> Vec<Self> {
        let list = cfg.get(key).and_then(Value::as_array);
        list.into_iter()
            .flatten()
            .filter_map(|c| {
                let text = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or("");
                let flag = |k: &str| c.get(k).and_then(Value::as_bool).unwrap_or(false);
                let sdk = c.get("sdk_version").and_then(Value::as_u64).unwrap_or(0) as u32;
                let ua_key = if text("ua_key").is_empty() {
                    "desktop"
                } else {
                    text("ua_key")
                };
                (!text("name").is_empty()).then(|| Self {
                    name: text("name").into(),
                    version: cv(cfg, text("version_key")),
                    id: cv(cfg, text("id_key")),
                    user_agent: ua(cfg, ua_key),
                    os_name: text("os_name").into(),
                    os_version: text("os_version").into(),
                    device_make: text("device_make").into(),
                    device_model: text("device_model").into(),
                    sdk_version: sdk,
                    ciphered: flag("ciphered"),
                    depends_on_visitor: flag("depends_on_visitor"),
                    kids_only: flag("kids_only"),
                    signed,
                })
            })
            .collect()
    }

    /// Version sent in both the body and the header; YouTube distrusts requests where they differ.
    fn effective_version(&self, live_web_version: String) -> String {
        if self.name == "WEB" && !live_web_version.is_empty() {
            live_web_version
        } else {
            self.version.clone()
        }
    }

    fn payload(&self, video_id: &str, visitor: &str, cipher: Option<&Cipher>) -> String {
        let (hl, gl) = get_lang_country();
        let (live_web_ver, rollout_token) = if self.name == "WEB" {
            super::visitor::web_client_meta()
        } else {
            (String::new(), String::new())
        };
        let client_version = self.effective_version(live_web_ver);
        let mut client = json!({
            "clientName": self.name, "clientVersion": client_version, "hl": hl, "gl": gl
        });
        if !visitor.is_empty() {
            client["visitorData"] = visitor.into();
        }
        if !rollout_token.is_empty() {
            client["rolloutToken"] = rollout_token.into();
        }
        if !self.os_name.is_empty() {
            client["osName"] = self.os_name.as_str().into();
        }
        if !self.os_version.is_empty() {
            client["osVersion"] = self.os_version.as_str().into();
        }
        if !self.device_make.is_empty() {
            client["deviceMake"] = self.device_make.as_str().into();
        }
        if !self.device_model.is_empty() {
            client["deviceModel"] = self.device_model.as_str().into();
        }
        if self.sdk_version > 0 {
            client["androidSdkVersion"] = self.sdk_version.into();
        }
        let mut body = json!({
            "videoId": video_id, "contentCheckOk": true, "racyCheckOk": true,
            "context": { "client": client }
        });
        if let Some(c) = cipher {
            // Sem a versão do player, a assinatura viria para outro script.
            body["playbackContext"] = json!({
                "contentPlaybackContext": {
                    "vis": 0,
                    "splay": false,
                    "lactMilliseconds": "-1",
                    "signatureTimestamp": c.signature_timestamp
                }
            });
        }
        let pot = po_token();
        if !pot.is_empty() {
            body["serviceIntegrityDimensions"] = json!({ "poToken": pot });
        }
        body.to_string()
    }
}

pub enum Outcome {
    /// Endereço pronto, ainda não conferido.
    Stream(ExtractResult),
    /// O YouTube deu um motivo.
    Denied(ExtractResult),
    /// Resposta sem endereço aproveitável para este cliente.
    Nothing,
    /// Sem rede ou limite de pedidos: insistir agora não adianta.
    Unreachable(ExtractResult),
}

pub fn request(c: &Client, video_id: &str, visitor: &str, cfg: &Value) -> Outcome {
    let source = format!("youtube:{}", c.name.to_lowercase());
    let cipher = if c.ciphered {
        player_script::current(cfg)
    } else {
        None
    };
    if c.ciphered && cipher.is_none() {
        return Outcome::Nothing;
    }
    let mut hdrs = vec![
        ("Content-Type".into(), "application/json".into()),
        ("Origin".into(), ORIGIN.into()),
    ];
    if c.signed {
        let auth = build_yt_auth_header(ORIGIN);
        if auth.is_empty() {
            return Outcome::Nothing;
        }
        hdrs.push(("Authorization".into(), auth));
        hdrs.push(("X-Goog-AuthUser".into(), "0".into()));
        hdrs.push(("X-Origin".into(), ORIGIN.into()));
    }
    if !c.id.is_empty() {
        hdrs.push(("X-YouTube-Client-Name".into(), c.id.clone()));
        let live = super::visitor::web_client_meta().0;
        hdrs.push(("X-YouTube-Client-Version".into(), c.effective_version(live)));
    }
    let payload = c.payload(video_id, visitor, cipher.as_deref());
    let r = http_request(
        "POST",
        &ep(cfg, "yt_innertube"),
        cfg,
        &payload,
        &c.user_agent,
        &hdrs,
        c.signed,
        !c.signed,
        0,
    );
    if !r.ok || r.status == 429 {
        return Outcome::Unreachable(classify_http_fail(&r, "YouTube", &source));
    }
    if r.status != 200 {
        return Outcome::Denied(classify_http_fail(&r, "YouTube", &source));
    }
    let Some(mut res) = parse(&r.body, &source, &|fs| {
        resolve_formats(fs, cipher.as_deref())
    }) else {
        return Outcome::Nothing;
    };
    if !res.ok {
        return Outcome::Denied(res);
    }
    res.headers
        .insert("User-Agent".into(), c.user_agent.clone());
    if res.format == "live" {
        res.url_video = open_manifest(&res.url_video, cipher.as_deref());
        let m = http_request(
            "GET",
            &res.url_video,
            cfg,
            "",
            &c.user_agent,
            &[],
            false,
            true,
            2 * 1024 * 1024,
        );
        if !m.ok || m.status != 200 {
            return Outcome::Denied(ExtractResult::err(
                ErrorCode::HttpForbidden,
                REFUSED,
                "YouTube",
                &source,
                m.status,
                0,
                0,
                &res.title,
            ));
        }
        res.url_audio = best_live_audio(&m.body);
    }
    Outcome::Stream(res)
}

/// Web clients protect the live manifest too, with the `n` in the path: `/n/VALUE/`.
fn manifest_n(url: &str) -> Option<&str> {
    let value = url.split_once("/n/")?.1.split('/').next()?;
    (!value.is_empty()).then_some(value)
}

/// The manifest with its `n` solved; the same address when there is nothing to solve.
fn open_manifest(url: &str, cipher: Option<&Cipher>) -> String {
    let (Some(n), Some(c)) = (manifest_n(url), cipher) else {
        return url.into();
    };
    let asked = json!({ "url": format!("{ORIGIN}/videoplayback?n={n}") });
    let solved = Protected::from_format(&asked).and_then(|p| c.resolve(&[p]).pop());
    let new_n = solved.and_then(|u| {
        let u = url::Url::parse(&u).ok()?;
        let found = u.query_pairs().find(|(k, _)| k == "n")?.1.into_owned();
        Some(found)
    });
    match new_n.filter(|v| !v.is_empty()) {
        Some(v) => url.replacen(&format!("/n/{n}/"), &format!("/n/{v}/"), 1),
        None => url.into(),
    }
}

/// Endereços dos formatos. Sem decifrador, só servem os que já vêm abertos.
pub fn resolve_formats(formats: &[&Value], cipher: Option<&Cipher>) -> Vec<String> {
    let urls = match cipher {
        Some(c) => match formats
            .iter()
            .map(|f| Protected::from_format(f))
            .collect::<Option<Vec<_>>>()
        {
            Some(items) => c.resolve(&items),
            None => vec![String::new(); formats.len()],
        },
        None => formats
            .iter()
            .map(|f| {
                f.get("url")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            })
            .collect(),
    };
    let pot = po_token();
    urls.into_iter().map(|u| with_po_token(u, &pot)).collect()
}

fn with_po_token(mut url: String, pot: &str) -> String {
    if !url.is_empty() && !pot.is_empty() && !url.contains("?pot=") && !url.contains("&pot=") {
        let enc: String = url::form_urlencoded::byte_serialize(pot.as_bytes()).collect();
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str("pot=");
        url.push_str(&enc);
    }
    url
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::embedded_rules;

    #[test]
    fn only_the_web_client_takes_the_live_version() {
        let rules = embedded_rules();
        let signed = Client::signed(rules);
        let web = signed.iter().find(|c| c.name == "WEB").unwrap();
        assert_eq!(web.effective_version("9.9".into()), "9.9");
        assert_eq!(web.effective_version(String::new()), web.version);
        let other = &Client::from_rules(rules)[0];
        assert_eq!(other.effective_version("9.9".into()), other.version);
    }

    #[test]
    fn clientes_das_regras_e_pedido() {
        let all = Client::from_rules(embedded_rules());
        assert!(all[0].depends_on_visitor && !all[0].ciphered);
        assert!(
            all.iter().any(|c| c.ciphered),
            "precisa haver reserva com decifrador"
        );
        assert!(all
            .iter()
            .all(|c| !c.version.is_empty() && !c.user_agent.is_empty()));
        let p: Value = serde_json::from_str(&all[0].payload("abc", "vis", None)).unwrap();
        assert_eq!(p["context"]["client"]["visitorData"], "vis");
        assert!(p.get("playbackContext").is_none());
        let android = all.iter().find(|c| c.name == "ANDROID").unwrap();
        let ap: Value = serde_json::from_str(&android.payload("abc", "", None)).unwrap();
        assert_eq!(ap["context"]["client"]["osName"], "Android");
        assert_eq!(ap["context"]["client"]["androidSdkVersion"], 34);
        assert!(all.iter().any(|c| c.name == "WEB_EMBEDDED_PLAYER"));
        assert!(Client::from_rules(&Value::Null).is_empty());
    }

    #[test]
    fn kids_client_comes_before_two_refusals_end_the_search() {
        let all = Client::from_rules(embedded_rules());
        let kids = all.iter().position(|c| c.kids_only).unwrap();
        assert!(
            kids > 0,
            "ordinary videos must not pay for a useless request"
        );
        assert!(kids < 2, "two votes end the search before reaching it");
        assert_eq!(all.iter().filter(|c| c.kids_only).count(), 1);
        assert!(!all[kids].id.is_empty() && !all[kids].ciphered);
    }

    #[test]
    fn signed_clients_are_a_separate_list() {
        let signed = Client::signed(embedded_rules());
        assert!(!signed.is_empty());
        assert!(signed
            .iter()
            .all(|c| c.signed && c.ciphered && !c.version.is_empty() && !c.id.is_empty()));
        assert!(Client::from_rules(embedded_rules())
            .iter()
            .all(|c| !c.signed));
        assert!(Client::signed(&json!({"yt_clients": [{"name": "WEB"}]})).is_empty());
    }

    #[test]
    fn n_of_a_live_manifest() {
        let url = "https://manifest.googlevideo.com/api/manifest/hls_variant/expire/1/n/AbC-1/x/2";
        assert_eq!(manifest_n(url), Some("AbC-1"));
        assert_eq!(manifest_n("https://m/api/manifest/hls_variant/x"), None);
        assert_eq!(open_manifest(url, None), url);
    }

    #[test]
    fn po_token_entra_uma_vez_so() {
        assert_eq!(
            with_po_token("https://m/v?a=1".into(), "x="),
            "https://m/v?a=1&pot=x%3D"
        );
        assert_eq!(
            with_po_token("https://m/v?pot=1".into(), "x"),
            "https://m/v?pot=1"
        );
        assert_eq!(with_po_token(String::new(), "x"), "");
    }
}
