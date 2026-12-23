//! Divide um script minificado em instruções de primeiro nível, sem montar árvore sintática.
//! Entende textos, modelos (`...`), comentários e expressões regulares o bastante para saber
//! onde cada instrução termina; o custo é uma única passada pelo texto.

/// Faixas `[início, fim)` das instruções de `src`.
pub fn top_level_statements(src: &str) -> Vec<(usize, usize)> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    let mut depth = 0usize;
    let mut i = 0;
    // Último byte significativo: decide se "/" abre uma expressão regular ou divide.
    let mut prev = 0u8;
    let mut prev_word: &[u8] = b"";
    while i < b.len() {
        let c = b[i];
        match c {
            _ if c.is_ascii_whitespace() => {
                i += 1;
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                i = find_from(b, i, b"\n").unwrap_or(b.len());
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = find_from(b, i + 2, b"*/").map_or(b.len(), |p| p + 2);
                continue;
            }
            b'"' | b'\'' => i = skip_quoted(b, i),
            b'`' => i = skip_template(b, i),
            b'/' if regex_allowed(prev, prev_word) => i = skip_regex(b, i),
            b'{' | b'(' | b'[' => {
                depth += 1;
                i += 1;
            }
            b'}' | b')' | b']' => {
                depth = depth.saturating_sub(1);
                i += 1;
                if c == b'}' && depth == 0 && starts_declaration(b, i) {
                    out.push((start, i));
                    start = i;
                }
            }
            b';' => {
                i += 1;
                if depth == 0 {
                    out.push((start, i));
                    start = i;
                }
            }
            _ if is_ident(c) => {
                let s = i;
                while i < b.len() && is_ident(b[i]) {
                    i += 1;
                }
                prev_word = &b[s..i];
                prev = b[i - 1];
                continue;
            }
            _ => i += 1,
        }
        prev = c;
        prev_word = b"";
    }
    if !src[start..].trim().is_empty() {
        out.push((start, src.len()));
    }
    out
}

pub fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
}

fn find_from(b: &[u8], from: usize, pat: &[u8]) -> Option<usize> {
    b.get(from..)?
        .windows(pat.len())
        .position(|w| w == pat)
        .map(|p| from + p)
}

/// Depois de `}` só uma palavra que inicia instrução garante que a anterior acabou.
fn starts_declaration(b: &[u8], mut i: usize) -> bool {
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    let s = i;
    while i < b.len() && is_ident(b[i]) {
        i += 1;
    }
    matches!(
        &b[s..i],
        b"function" | b"class" | b"var" | b"let" | b"const" | b"if" | b"for" | b"try" | b"switch"
    )
}

fn regex_allowed(prev: u8, word: &[u8]) -> bool {
    if !word.is_empty() {
        return matches!(
            word,
            b"return"
                | b"typeof"
                | b"case"
                | b"in"
                | b"of"
                | b"delete"
                | b"void"
                | b"throw"
                | b"new"
                | b"do"
                | b"else"
                | b"instanceof"
                | b"yield"
                | b"await"
        );
    }
    !matches!(prev, b')' | b']' | b'}' | b'"' | b'\'' | b'`')
}

fn skip_quoted(b: &[u8], open: usize) -> usize {
    let mut i = open + 1;
    while i < b.len() && b[i] != b[open] {
        i += if b[i] == b'\\' { 2 } else { 1 };
    }
    (i + 1).min(b.len())
}

fn skip_regex(b: &[u8], open: usize) -> usize {
    let mut i = open + 1;
    let mut in_class = false;
    while i < b.len() && b[i] != b'\n' {
        match b[i] {
            b'\\' => i += 1,
            b'[' => in_class = true,
            b']' => in_class = false,
            b'/' if !in_class => return i + 1,
            _ => {}
        }
        i += 1;
    }
    i.min(b.len())
}

fn skip_template(b: &[u8], open: usize) -> usize {
    let mut i = open + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'`' => return i + 1,
            b'$' if b.get(i + 1) == Some(&b'{') => i = skip_braces(b, i + 1),
            _ => i += 1,
        }
    }
    b.len()
}

/// Pula um bloco `{...}` dentro de um modelo, respeitando textos aninhados.
fn skip_braces(b: &[u8], open: usize) -> usize {
    let mut depth = 0usize;
    let mut i = open;
    while i < b.len() {
        match b[i] {
            b'"' | b'\'' => {
                i = skip_quoted(b, i);
                continue;
            }
            b'`' => {
                i = skip_template(b, i);
                continue;
            }
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    b.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(s: &str) -> Vec<&str> {
        top_level_statements(s)
            .iter()
            .map(|&(a, b)| s[a..b].trim())
            .collect()
    }

    #[test]
    fn separa_sem_se_perder_em_textos_regex_e_modelos() {
        assert_eq!(
            split("a=1;b=function(){x;y};c()"),
            ["a=1;", "b=function(){x;y};", "c()"]
        );
        assert_eq!(
            split(r#"a=";";b=/[;/]/g;c=d/e;"#),
            [r#"a=";";"#, "b=/[;/]/g;", "c=d/e;"]
        );
        assert_eq!(
            split("a=`;${f(`}`,{b:';'})};`;b"),
            ["a=`;${f(`}`,{b:';'})};`;", "b"]
        );
        assert_eq!(
            split("function f(){a;}var b=1;/*;*/c;//;\nd"),
            ["function f(){a;}", "var b=1;", "/*;*/c;", "//;\nd"]
        );
    }

    #[test]
    fn entradas_quebradas_nao_causam_panico() {
        for s in [
            "", "}", ")))", "\"abc", "`${", "/", "/*", "a=\\", "é;ç/", "`\\",
        ] {
            let _ = split(s);
        }
    }
}
