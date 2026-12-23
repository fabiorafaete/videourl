use serde_json::Value;
use std::ffi::CStr;
use std::os::raw::{c_char, c_int};

extern "C" {
    fn qjs_eval_str(
        code: *const c_char,
        code_len: usize,
        mem_limit: usize,
        stack_limit: usize,
        timeout_ms: c_int,
        out_str: *mut *mut c_char,
        out_len: *mut usize,
    ) -> c_int;
    fn qjs_free_str(p: *mut c_char);
}

pub const DEFAULT_MEM_LIMIT: usize = 32 * 1024 * 1024;
pub const DEFAULT_STACK_LIMIT: usize = 1024 * 1024;
pub const DEFAULT_TIMEOUT_MS: i32 = 2000;

/// Pilha própria do QuickJS: o limite interno dele (até 1 MB) não pode depender do tamanho
/// da pilha da thread de quem chama a DLL.
const JS_THREAD_STACK: usize = 4 * 1024 * 1024;

pub fn eval_js_str(
    code: &str,
    mem_limit: usize,
    stack_limit: usize,
    timeout_ms: i32,
) -> (bool, String) {
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .stack_size(JS_THREAD_STACK)
            .spawn_scoped(s, || eval_js_here(code, mem_limit, stack_limit, timeout_ms))
            .ok()
            .and_then(|h| h.join().ok())
            .unwrap_or_else(|| (false, "js thread failed".to_string()))
    })
}

fn eval_js_here(
    code: &str,
    mem_limit: usize,
    stack_limit: usize,
    timeout_ms: i32,
) -> (bool, String) {
    if code.is_empty() {
        return (false, "empty js code".to_string());
    }
    let Ok(c_code) = std::ffi::CString::new(code) else {
        return (false, "interior nul in js code".to_string());
    };
    let mut out_ptr: *mut c_char = std::ptr::null_mut();
    let mut out_len: usize = 0;
    let ok = unsafe {
        qjs_eval_str(
            c_code.as_ptr(),
            code.len(),
            mem_limit,
            stack_limit,
            timeout_ms,
            &mut out_ptr,
            &mut out_len,
        )
    };
    let res = if !out_ptr.is_null() {
        let s = unsafe {
            if out_len > 0 {
                let slice = std::slice::from_raw_parts(out_ptr as *const u8, out_len);
                String::from_utf8_lossy(slice).into_owned()
            } else {
                CStr::from_ptr(out_ptr).to_string_lossy().into_owned()
            }
        };
        unsafe { qjs_free_str(out_ptr) };
        s
    } else {
        String::new()
    };
    (ok != 0, res)
}

pub fn eval_js_to_json(js_expr: &str, timeout_ms: i32) -> Option<Value> {
    let trimmed = js_expr.trim();
    if trimmed.is_empty() {
        return None;
    }
    let code = format!("JSON.stringify(({}));", trimmed);
    let (ok, res) = eval_js_str(&code, 16 * 1024 * 1024, 512 * 1024, timeout_ms);
    if !ok || res.is_empty() || res == "undefined" {
        return None;
    }
    serde_json::from_str(&res).ok()
}

pub fn extract_brace_block(s: &str, open_pos: usize) -> &str {
    let bytes = s.as_bytes();
    if open_pos >= bytes.len() || bytes[open_pos] != b'{' {
        return "";
    }
    let mut depth = 0usize;
    let mut in_str: u8 = 0;
    let mut i = open_pos;
    while i < bytes.len() {
        let ch = bytes[i];
        if in_str != 0 {
            if ch == b'\\' {
                i += 2;
                continue;
            }
            if ch == in_str {
                in_str = 0;
            }
        } else {
            if ch == b'/' && i + 1 < bytes.len() {
                if bytes[i + 1] == b'/' {
                    i += 2;
                    while i < bytes.len() && bytes[i] != b'\n' {
                        i += 1;
                    }
                    continue;
                } else if bytes[i + 1] == b'*' {
                    i += 2;
                    while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                        i += 1;
                    }
                    i += 2;
                    continue;
                }
            }
            if ch == b'"' || ch == b'\'' || ch == b'`' {
                in_str = ch;
            } else if ch == b'{' {
                depth += 1;
            } else if ch == b'}' {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return &s[open_pos..=i];
                }
            }
        }
        i += 1;
    }
    ""
}
