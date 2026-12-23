//! Clientes do YouTube que falharam várias vezes seguidas vão para o fim da fila por um tempo.

use once_cell::sync::Lazy;
use std::collections::HashMap;
use std::sync::Mutex;

use crate::config::now_epoch_f64;

const MAX_FAILS: u32 = 3;
const PENALTY_SEC: f64 = 90.0;

static FAILS: Lazy<Mutex<HashMap<String, (u32, f64)>>> = Lazy::new(|| Mutex::new(HashMap::new()));

pub fn is_degraded(name: &str) -> bool {
    let map = FAILS.lock().unwrap_or_else(|e| e.into_inner());
    map.get(name)
        .is_some_and(|&(n, last)| n >= MAX_FAILS && now_epoch_f64() - last < PENALTY_SEC)
}

pub fn record(name: &str, ok: bool) {
    let mut map = FAILS.lock().unwrap_or_else(|e| e.into_inner());
    if ok {
        map.remove(name);
    } else {
        let e = map.entry(name.to_string()).or_insert((0, 0.0));
        *e = (e.0 + 1, now_epoch_f64());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tres_falhas_penalizam_e_um_sucesso_limpa() {
        for _ in 0..MAX_FAILS {
            assert!(!is_degraded("T"));
            record("T", false);
        }
        assert!(is_degraded("T"));
        record("T", true);
        assert!(!is_degraded("T"));
    }
}
