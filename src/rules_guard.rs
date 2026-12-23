//! Confere um rules.json vindo de fora antes de aceitá-lo. Quem controla esse arquivo escolhe
//! para onde a DLL faz pedidos; por isso só passam endereços HTTPS dos sites já conhecidos.

use serde_json::Value;
use std::collections::HashSet;
use url::Url;

use crate::config::embedded_rules;
use crate::http_client::root_domain;

const REQUIRED: [&str; 4] = [
    "user_agents",
    "client_versions",
    "api_endpoints",
    "yt_hosts",
];
const WITH_URLS: [&str; 2] = ["api_endpoints", "yt_hosts"];

/// O endereço de atualização precisa ser HTTPS (HTTP só na própria máquina, para testes).
pub fn is_safe_source(url: &str) -> bool {
    Url::parse(url).is_ok_and(|u| {
        u.scheme() == "https" || (u.scheme() == "http" && u.host_str() == Some("127.0.0.1"))
    })
}

pub fn validate(rules: &Value) -> Result<(), String> {
    for key in REQUIRED {
        if !rules
            .get(key)
            .is_some_and(|v| v.as_object().is_some_and(|o| !o.is_empty()))
        {
            return Err(format!("missing section: {key}"));
        }
    }
    let clients = rules.get("yt_clients").and_then(Value::as_array);
    if !clients.is_some_and(|a| {
        a.iter()
            .any(|c| c.get("name").is_some_and(Value::is_string))
    }) {
        return Err("missing section: yt_clients".into());
    }
    let known: HashSet<String> = urls(embedded_rules()).filter_map(host_domain).collect();
    for u in urls(rules) {
        if !u.starts_with("https://") || !host_domain(u).is_some_and(|d| known.contains(&d)) {
            return Err(format!("endpoint not allowed: {u}"));
        }
    }
    Ok(())
}

fn host_domain(u: &str) -> Option<String> {
    Url::parse(u).ok()?.host_str().map(root_domain)
}

fn urls(rules: &Value) -> impl Iterator<Item = &str> {
    fn walk<'a>(v: &'a Value, out: &mut Vec<&'a str>) {
        match v {
            Value::String(s) => out.push(s),
            Value::Object(o) => o.values().for_each(|c| walk(c, out)),
            Value::Array(a) => a.iter().for_each(|c| walk(c, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    WITH_URLS
        .iter()
        .filter_map(|k| rules.get(k))
        .for_each(|v| walk(v, &mut out));
    out.into_iter()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn aceita_as_embutidas_e_recusa_desvio_de_endereco() {
        assert_eq!(validate(embedded_rules()), Ok(()));
        for bad in [
            "https://www.youtube.com.exemplo.net/x",
            "http://www.youtube.com/x",
            "file:///c:/x",
            "",
        ] {
            let mut r = embedded_rules().clone();
            r["api_endpoints"]["yt_watch"] = json!(bad);
            assert!(validate(&r).is_err(), "{bad}");
        }
    }

    #[test]
    fn recusa_arquivo_incompleto() {
        assert!(validate(&json!({"version": "99.0.0"})).is_err());
        let mut r = embedded_rules().clone();
        r["yt_clients"] = json!([]);
        assert!(validate(&r).is_err());
    }

    #[test]
    fn origem_precisa_ser_https() {
        assert!(is_safe_source("https://exemplo.com/rules.json"));
        for u in [
            "",
            "http://exemplo.com/r.json",
            "http://127.0.0.1.exemplo.com/",
            "ftp://x",
        ] {
            assert!(!is_safe_source(u), "{u}");
        }
    }
}
