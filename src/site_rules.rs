//! Leitura das regras de cada site (seção `sites` do rules.json): nomes de campos e caminhos que
//! os sites costumam trocar. Mudou só um nome, corrige-se o arquivo, sem recompilar.

use serde_json::Value;

use crate::config::embedded_rules;
use crate::extractors::common::clean_url;

/// Regra `sites.<site>.<key>`; se faltar nas regras ativas, vale a embutida na DLL.
fn rule<'a>(cfg: &'a Value, site: &str, key: &str) -> Option<&'a Value> {
    let get = |root: &'a Value| root.get("sites")?.get(site)?.get(key);
    get(cfg).or_else(|| get(embedded_rules()))
}

pub fn strings<'a>(cfg: &'a Value, site: &str, key: &str) -> Vec<&'a str> {
    match rule(cfg, site, key) {
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).collect(),
        Some(Value::String(s)) => vec![s],
        _ => Vec::new(),
    }
}

/// Caminhos separados por "/": nome de campo, número (posição em lista) ou "*" (qualquer filho).
pub fn find<'a>(node: &'a Value, path: &str) -> Option<&'a Value> {
    let (head, rest) = match path.split_once('/') {
        Some((h, r)) => (h, Some(r)),
        None => (path, None),
    };
    let next = |child: &'a Value| match rest {
        Some(r) => find(child, r),
        None => Some(child).filter(|v| !v.is_null()),
    };
    match (head, node) {
        ("*", Value::Object(o)) => o.values().find_map(next),
        ("*", Value::Array(a)) => a.iter().find_map(next),
        (_, Value::Array(a)) => next(a.get(head.parse::<usize>().ok()?)?),
        _ => next(node.get(head)?),
    }
}

/// Primeiro valor encontrado entre os caminhos da regra.
pub fn pick<'a>(node: &'a Value, cfg: &Value, site: &str, key: &str) -> Option<&'a Value> {
    strings(cfg, site, key).iter().find_map(|p| find(node, p))
}

/// Endereço em `"campo":"http..."` num texto. A regra é `campo` ou `marca>campo`: neste caso o
/// campo precisa vir logo depois da marca.
pub fn url_in_text(body: &str, rule: &str) -> Option<String> {
    const WINDOW: usize = 4096;
    let (from, field, limit) = match rule.split_once('>') {
        Some((mark, field)) => (body.find(&format!("\"{mark}\""))?, field, WINDOW),
        None => (0, rule, usize::MAX),
    };
    let key = format!("\"{field}\":\"");
    let at = body[from..].find(&key).filter(|&p| p < limit)?;
    let rest = &body[from + at + key.len()..];
    let url = clean_url(&rest[..rest.find('"')?]);
    url.starts_with("http").then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn caminhos_com_ponto_lista_e_curinga() {
        let v = json!({"a.b": {"c": [{"d": 1}, {"e": 2}]}, "m": {"id1": {"video": 3}}});
        assert_eq!(find(&v, "a.b/c/1/e"), Some(&json!(2)));
        assert_eq!(find(&v, "a.b/c/*/e"), Some(&json!(2)));
        assert_eq!(find(&v, "m/*/video"), Some(&json!(3)));
        for p in ["", "x/y", "a.b/c/9", "a.b/c/z", "m/id1/video/k"] {
            assert_eq!(find(&v, p), None);
        }
    }

    #[test]
    fn regra_ausente_usa_a_embutida_e_a_nova_tem_prioridade() {
        assert!(!strings(&Value::Null, "tiktok", "item").is_empty());
        let cfg = json!({"sites": {"tiktok": {"item": ["novo/caminho"]}}});
        assert_eq!(strings(&cfg, "tiktok", "item"), ["novo/caminho"]);
        assert!(!strings(&cfg, "tiktok", "script_ids").is_empty());
    }

    #[test]
    fn endereco_em_texto() {
        let b = r#"{"url":"https://errado","video_versions":[{"w":1,"url":"https:\/\/certo\/v.mp4"}],"x":"é"}"#;
        assert_eq!(
            url_in_text(b, "video_versions>url").as_deref(),
            Some("https://certo/v.mp4")
        );
        assert_eq!(url_in_text(b, "x"), None);
        assert_eq!(url_in_text(b, "nao>url"), None);
    }
}
