//! Resolve os parâmetros protegidos (`n` e assinatura) dos endereços de mídia.
//!
//! O script do player roda no motor JavaScript embutido e a própria função dele monta o
//! endereço. Cada instrução é isolada: as que dependem de um navegador falham sozinhas, sem
//! impedir as demais. Assim nada aqui depende dos nomes internos, que mudam a cada versão.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use url::Url;

use super::js_split::{is_ident, top_level_statements};
use crate::js_solver::eval_js_str;

const MEM_LIMIT: usize = 192 * 1024 * 1024;
const STACK_LIMIT: usize = 3 * 1024 * 1024;
const TIMEOUT_MS: i32 = 10_000;

/// O mínimo de navegador que o script consulta ao iniciar.
const BROWSER_STUB: &str = r#"
var window=globalThis,self=globalThis,top=globalThis,parent=globalThis;
var navigator={userAgent:'Mozilla/5.0',language:'en',languages:['en']};
var location={href:'https://www.youtube.com/',hostname:'www.youtube.com',host:'www.youtube.com',protocol:'https:',origin:'https://www.youtube.com',search:'',pathname:'/'};
var document={createElement:function(){return{style:{},setAttribute:function(){},appendChild:function(){},getContext:function(){return{}}}},getElementById:function(){return null},getElementsByTagName:function(){return[]},querySelector:function(){return null},addEventListener:function(){},cookie:'',location:location,documentElement:{style:{}}};
var setTimeout=function(){return 1},clearTimeout=function(){},setInterval=function(){return 1},clearInterval=function(){};
var XMLHttpRequest=function(){};
"#;

/// Chama a função do player para cada endereço. O `n` só é trocado por um dos métodos do objeto
/// devolvido, de nome variável: chama-os até o valor mudar.
const RESOLVE_ALL: &str = r#"
(function(items){return JSON.stringify(items.map(function(it){try{
  var u=__buildUrl(it.url,it.sp,it.s),p=Object.getPrototypeOf(u),keep=['constructor','get','set','clone'];
  if(it.n){
    Object.getOwnPropertyNames(p).some(function(k){
      if(keep.indexOf(k)>=0||typeof p[k]!=='function')return false;
      try{u[k]()}catch(e){}
      return u.get('n')!==it.n;
    });
    if(typeof u.get('n')!=='string'||u.get('n')===it.n||u.get('n').indexOf('enhanced_except_')===0)return null;
  }
  return {n:it.n?u.get('n'):'',s:it.s?u.get(it.sp):''};
}catch(e){return null}}))})
"#;

const CACHE_FORMAT_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct CachedCipher {
    version: u32,
    script: String,
    signature_timestamp: u64,
}

/// Script do player pronto para executar.
pub struct Cipher {
    script: String,
    pub signature_timestamp: u64,
}

impl Cipher {
    pub fn to_cached_json(&self) -> Option<String> {
        serde_json::to_string(&CachedCipher {
            version: CACHE_FORMAT_VERSION,
            script: self.script.clone(),
            signature_timestamp: self.signature_timestamp,
        })
        .ok()
    }

    pub fn from_cached_json(raw: &str) -> Option<Self> {
        let cached: CachedCipher = serde_json::from_str(raw).ok()?;
        (cached.version == CACHE_FORMAT_VERSION && !cached.script.is_empty()).then_some(Self {
            script: cached.script,
            signature_timestamp: cached.signature_timestamp,
        })
    }
}

/// Um endereço ainda protegido.
#[derive(Debug, Clone, PartialEq)]
pub struct Protected {
    url: String,
    sig_param: String,
    sig: String,
}

impl Protected {
    /// Lê um formato da resposta do YouTube (`url` direto ou `signatureCipher`).
    pub fn from_format(f: &Value) -> Option<Self> {
        let text = |k: &str| f.get(k).and_then(|v| v.as_str()).filter(|s| !s.is_empty());
        if let Some(url) = text("url") {
            return Some(Self {
                url: url.into(),
                sig_param: String::new(),
                sig: String::new(),
            });
        }
        let raw = text("signatureCipher").or_else(|| text("cipher"))?;
        let part = |name: &str| {
            url::form_urlencoded::parse(raw.as_bytes())
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.into_owned())
                .unwrap_or_default()
        };
        let (url, sig) = (part("url"), part("s"));
        if url.is_empty() || sig.is_empty() {
            return None;
        }
        let sp = part("sp");
        let sig_param = if sp.is_empty() {
            "signature".into()
        } else {
            sp
        };
        Some(Self {
            url,
            sig_param,
            sig,
        })
    }

    fn n_param(&self) -> String {
        Url::parse(&self.url)
            .ok()
            .and_then(|u| {
                u.query_pairs()
                    .find(|(k, _)| k == "n")
                    .map(|(_, v)| v.into_owned())
            })
            .unwrap_or_default()
    }

    fn with_solution(&self, n: &str, sig: &str) -> Option<String> {
        let mut u = Url::parse(&self.url).ok()?;
        let mut pairs: Vec<(String, String)> = u
            .query_pairs()
            .map(|(k, v)| {
                let v = if k == "n" && !n.is_empty() {
                    n.to_string()
                } else {
                    v.into_owned()
                };
                (k.into_owned(), v)
            })
            .collect();
        if !self.sig.is_empty() {
            if sig.is_empty() {
                return None;
            }
            // o player devolve a assinatura já codificada para endereço
            let query = format!("s={sig}");
            let plain = url::form_urlencoded::parse(query.as_bytes())
                .next()?
                .1
                .into_owned();
            pairs.push((self.sig_param.clone(), plain));
        }
        u.query_pairs_mut().clear().extend_pairs(pairs);
        Some(u.to_string())
    }
}

impl Cipher {
    pub fn from_player_js(js: &str) -> Option<Self> {
        const OPEN: &str = "(function(g){";
        let body_start = js.find(OPEN)? + OPEN.len();
        let body_end = js.rfind("})(").filter(|&e| e > body_start)?;
        let body = &js[body_start..body_end];
        let builder = url_builder_name(body)?;

        let mut script = String::with_capacity(js.len() + js.len() / 8);
        script.push_str(BROWSER_STUB);
        script.push_str(&js[..body_start]);
        for (a, b) in top_level_statements(body) {
            let st = body[a..b].trim();
            // estas valem só dentro do próprio bloco: não podem ser isoladas
            if ["function", "class", "let", "const", "async"]
                .iter()
                .any(|k| starts_with_word(st, k))
            {
                script.push_str(st);
                script.push('\n');
            } else {
                script.push_str("try{");
                script.push_str(st);
                script.push_str("\n}catch(_e){}\n");
            }
        }
        script.push_str(&format!("globalThis.__buildUrl={builder};"));
        script.push_str(&js[body_end..]);
        Some(Self {
            script,
            signature_timestamp: signature_timestamp(js),
        })
    }

    /// Endereços prontos, na mesma ordem; vazio no lugar dos que não puderam ser resolvidos.
    pub fn resolve(&self, items: &[Protected]) -> Vec<String> {
        let args: Vec<Value> = items
            .iter()
            .map(|p| json!({ "url": p.url, "sp": p.sig_param, "s": p.sig, "n": p.n_param() }))
            .collect();
        let code = format!(
            "{};\n{}({});",
            self.script,
            RESOLVE_ALL.trim(),
            Value::Array(args)
        );
        let (ok, out) = eval_js_str(&code, MEM_LIMIT, STACK_LIMIT, TIMEOUT_MS);
        let solved: Vec<Value> = if ok {
            serde_json::from_str(&out).unwrap_or_default()
        } else {
            Vec::new()
        };
        items
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let Some(s) = solved.get(i).filter(|v| v.is_object()) else {
                    return String::new();
                };
                let n = s["n"].as_str().unwrap_or("");
                if n.starts_with("enhanced_except_") {
                    return String::new();
                }
                p.with_solution(n, s["s"].as_str().unwrap_or(""))
                    .unwrap_or_default()
            })
            .collect()
    }
}

fn starts_with_word(s: &str, word: &str) -> bool {
    s.strip_prefix(word)
        .is_some_and(|r| !r.as_bytes().first().copied().is_some_and(is_ident))
}

/// Nome da função `f(url, nomeAssinatura = "", assinatura = "")` que marca o endereço com
/// `alr=yes`: é ela que aplica as duas transformações.
fn url_builder_name(body: &str) -> Option<&str> {
    ["\"alr\",\"yes\"", "'alr','yes'"].iter().find_map(|mark| {
        body.match_indices(mark).find_map(|(at, _)| {
            let open = body[..at].rfind("function(")?;
            let params = body[open + "function(".len()..at].split(')').next()?;
            let defaults = params.matches("=\"\"").count() + params.matches("=''").count();
            if params.split(',').count() < 3 || defaults < 2 {
                return None;
            }
            let left = body[..open].trim_end().strip_suffix('=')?.trim_end();
            let start = left
                .rfind(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$' | '.')))
                .map_or(0, |p| {
                    p + left[p..].chars().next().map_or(1, char::len_utf8)
                });
            Some(&left[start..]).filter(|n| !n.is_empty())
        })
    })
}

fn signature_timestamp(js: &str) -> u64 {
    js.match_indices("signatureTimestamp:")
        .find_map(|(at, m)| {
            let rest = &js[at + m.len()..];
            let end = rest
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(rest.len());
            rest[..end].parse().ok()
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mesma forma do player real: função de 3 parâmetros, `n` trocado por um método de nome
    /// qualquer e instruções que só funcionam num navegador.
    const PLAYER: &str = r#"var _yt_player={};(function(g){var window=this;'use strict';
document.body.semNavegador.falha();
var Q=function(u){this.q={};var self=this;u.split("?")[1].split("&").forEach(function(p){p=p.split("=");self.q[p[0]]=p[1]})};
Q.prototype.get=function(k){return this.q[k]};Q.prototype.set=function(k,v){this.q[k]=v};
Q.prototype.xZ=function(){this.q.n=this.q.n.split("").reverse().join("")};
g.outra=function(a){return{signatureTimestamp:20802,b:a}};
aB=function(a,b="",c=""){a=new Q(a);a.set("alr","yes");c&&a.set(b,encodeURIComponent(c.slice(1)));return a};
naoExiste.x=1;
})(_yt_player);
"#;

    #[test]
    fn resolve_n_e_assinatura_num_player_de_exemplo() {
        let c = Cipher::from_player_js(PLAYER).unwrap();
        assert_eq!(c.signature_timestamp, 20802);
        let ciphered = json!({"signatureCipher": "s=Xab%3D&sp=sig&url=https%3A%2F%2Fm.example%2Fv%3Fn%3Dabc%26z%3D1"});
        let direct = json!({"url": "https://m.example/v?n=123"});
        let items: Vec<_> = [&ciphered, &direct]
            .iter()
            .filter_map(|f| Protected::from_format(f))
            .collect();
        assert_eq!(
            c.resolve(&items),
            [
                "https://m.example/v?n=cba&z=1&sig=ab%3D",
                "https://m.example/v?n=321"
            ]
        );
    }

    #[test]
    fn rejects_enhanced_except_n_result() {
        let js = r#"var _yt_player={};(function(g){
var Q=function(u){this.q={};var self=this;u.split("?")[1].split("&").forEach(function(p){p=p.split("=");self.q[p[0]]=p[1]})};
Q.prototype.get=function(k){return this.q[k]};Q.prototype.set=function(k,v){this.q[k]=v};
Q.prototype.xZ=function(){this.q.n="enhanced_except_broken_"+this.q.n};
aB=function(a,b="",c=""){a=new Q(a);a.set("alr","yes");return a};
})(_yt_player);"#;
        let c = Cipher::from_player_js(js).unwrap();
        let direct = json!({"url": "https://m.example/v?n=123"});
        let items = vec![Protected::from_format(&direct).unwrap()];
        assert_eq!(c.resolve(&items), [""]);
    }

    #[test]
    fn cached_cipher_roundtrip_and_version_check() {
        let c = Cipher::from_player_js(PLAYER).unwrap();
        let json = c.to_cached_json().unwrap();
        let loaded = Cipher::from_cached_json(&json).unwrap();
        assert_eq!(loaded.signature_timestamp, 20802);
        let direct = json!({"url": "https://m.example/v?n=123"});
        assert_eq!(
            loaded.resolve(&[Protected::from_format(&direct).unwrap()]),
            ["https://m.example/v?n=321"]
        );
        assert!(Cipher::from_cached_json(
            r#"{"version":999,"script":"x","signature_timestamp":1}"#
        )
        .is_none());
        assert!(Cipher::from_cached_json("not json").is_none());
    }

    #[test]
    fn script_estranho_e_formato_vazio_falham_sem_panico() {
        for js in [
            "",
            "(function(g){",
            "(function(g){})(x)",
            "(function(g){é=\"alr\",\"yes\"})(x)",
        ] {
            assert!(Cipher::from_player_js(js).is_none());
        }
        assert_eq!(
            Protected::from_format(&json!({"signatureCipher": "sp=sig"})),
            None
        );
        assert_eq!(Protected::from_format(&json!({})), None);
    }
}
