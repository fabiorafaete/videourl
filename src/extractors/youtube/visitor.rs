//! Identificação de visitante do YouTube.
//!
//! Alguns visitantes sorteados têm quase todos os endereços de mídia recusados (HTTP 403) e
//! outros funcionam sempre. Por isso o que funcionou é guardado, inclusive em disco, e o
//! recusado é trocado na hora.

use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Mutex;

use crate::config::{ep, get_config_dir, now_epoch_f64, ua, write_atomic};
use crate::extractors::common::{common_hdrs, extract_between};
use crate::http_client::http_request;

/// Ainda não provado: renovado cedo.
const NEW_TTL_SEC: f64 = 900.0;
const PROVEN_TTL_SEC: f64 = 24.0 * 3600.0;
const FILE: &str = "visitor.json";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Visitor {
    value: String,
    since: f64,
    proven: bool,
}

impl Visitor {
    fn usable(&self, now: f64) -> bool {
        let ttl = if self.proven {
            PROVEN_TTL_SEC
        } else {
            NEW_TTL_SEC
        };
        !self.value.is_empty() && (0.0..ttl).contains(&(now - self.since))
    }

    /// true = passou a ser provado agora (vale gravar).
    fn confirm(&mut self, value: &str) -> bool {
        let first = !value.is_empty() && self.value == value && !self.proven;
        self.proven |= first;
        first
    }

    /// Só descarta se ainda for o mesmo: outra thread pode já ter trocado.
    fn reject(&mut self, value: &str) -> bool {
        let same = !value.is_empty() && self.value == value;
        if same {
            *self = Self::default();
        }
        same
    }
}

#[derive(Default)]
struct Store {
    visitor: Visitor,
    disk_read: bool,
}

static STORE: Lazy<Mutex<Store>> = Lazy::new(|| Mutex::new(Store::default()));

fn store() -> std::sync::MutexGuard<'static, Store> {
    STORE.lock().unwrap_or_else(|e| e.into_inner())
}

fn save(v: &Visitor) {
    if let Ok(s) = serde_json::to_string(v) {
        write_atomic(&get_config_dir().join(FILE), &s);
    }
}

/// Visitante em uso; busca um novo quando não há nenhum válido. Vazio = não foi possível obter.
pub fn current(video_id: &str, cfg: &Value) -> String {
    let now = now_epoch_f64();
    {
        let mut s = store();
        if !s.disk_read {
            s.disk_read = true;
            if let Some(v) = std::fs::read_to_string(get_config_dir().join(FILE))
                .ok()
                .and_then(|raw| serde_json::from_str::<Visitor>(&raw).ok())
            {
                s.visitor = v;
            }
        }
        if s.visitor.usable(now) {
            return s.visitor.value.clone();
        }
    }
    let value = fetch(video_id, cfg);
    if !value.is_empty() {
        store().visitor = Visitor {
            value: value.clone(),
            since: now,
            proven: false,
        };
    }
    value
}

/// Um endereço obtido com este visitante abriu.
pub fn confirm(value: &str) {
    let proven = {
        let mut s = store();
        s.visitor.confirm(value).then(|| s.visitor.clone())
    };
    if let Some(v) = proven {
        save(&v);
    }
}

/// O YouTube recusou este visitante.
pub fn reject(value: &str) {
    if store().visitor.reject(value) {
        let _ = std::fs::remove_file(get_config_dir().join(FILE));
    }
}

fn fetch(video_id: &str, cfg: &Value) -> String {
    let get = |url: String| {
        let consent = [("Cookie", "CONSENT=YES+cb.20210328-17-p0.en+FX+100")];
        let r = http_request(
            "GET",
            &url,
            cfg,
            "",
            &ua(cfg, "desktop"),
            &common_hdrs(cfg, "", &consent),
            false,
            true,
            0,
        );
        if r.ok && r.status == 200 {
            r.body
        } else {
            String::new()
        }
    };
    // Resposta de poucos KB; a página do vídeo, com mais de 1 MB, fica de reserva.
    let light = from_session_data(&get(ep(cfg, "yt_session_data")));
    if light.is_empty() {
        from_page(&get(ep(cfg, "yt_watch").replace("%s", video_id)))
    } else {
        light
    }
}

fn from_session_data(body: &str) -> String {
    fn find(v: &Value) -> Option<&str> {
        match v {
            Value::String(s) => (s.len() >= 24 && s.starts_with("Cg")).then_some(s.as_str()),
            Value::Array(a) => a.iter().find_map(find),
            _ => None,
        }
    }
    let json = body.trim_start_matches(")]}'").trim();
    serde_json::from_str::<Value>(json)
        .ok()
        .and_then(|v| find(&v).map(str::to_string))
        .unwrap_or_default()
}

fn from_page(body: &str) -> String {
    ["\"visitorData\":\"", "\"VISITOR_DATA\":\""]
        .iter()
        .map(|k| extract_between(body, k, "\""))
        .find(|v| v.len() > 8)
        .unwrap_or("")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn o_provado_dura_e_o_recusado_sai() {
        let mut v = Visitor {
            value: "a".into(),
            since: 1000.0,
            proven: false,
        };
        assert!(v.usable(1100.0) && !v.usable(1000.0 + NEW_TTL_SEC));
        assert!(v.confirm("a") && !v.confirm("a"), "grava uma vez só");
        assert!(v.usable(1000.0 + NEW_TTL_SEC) && !v.usable(1000.0 + PROVEN_TTL_SEC));
        assert!(!v.usable(10.0), "relógio voltou no tempo");
        assert!(!v.reject("outro") && v.reject("a"));
        assert!(!v.usable(1100.0));
    }

    #[test]
    fn le_as_duas_origens_e_ignora_lixo() {
        let id = "CgtBQkNERUZHSElKSyiQ1234567890%3D%3D";
        assert_eq!(
            from_session_data(&format!(")]}}'\n[[1,[\"x\",\"{id}\"]]]")),
            id
        );
        assert_eq!(from_page(&format!("{{\"visitorData\":\"{id}\"}}")), id);
        for lixo in ["", ")]}'", "<html>", "[[1,2]]"] {
            assert_eq!(from_session_data(lixo), "");
        }
    }
}
