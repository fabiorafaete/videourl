//! When the account the person connected takes part in opening a video.
//!
//! YouTube answers "sign in to confirm you're not a bot" to whole networks, mostly for live broadcasts. The account is
//! used only then, at most once per video, and stays first for a few minutes so that the next one opens at once.

use std::sync::Mutex;

use crate::config::now_epoch_f64;
use crate::http_client::YtSessionInfo;

const FIRST_FOR_SEC: f64 = 600.0;

static WORKED_AT: Mutex<f64> = Mutex::new(0.0);

pub struct Access {
    connected: bool,
    tried: bool,
}

impl Access {
    pub fn new(session: &YtSessionInfo) -> Self {
        Self {
            connected: session.has_apisid && session.has_sid,
            tried: false,
        }
    }

    pub fn available(&self) -> bool {
        self.connected && !self.tried
    }

    /// The last refusal is recent: asking without the account would only be refused again.
    pub fn goes_first(&self) -> bool {
        let at = *WORKED_AT.lock().unwrap_or_else(|e| e.into_inner());
        self.available() && is_recent(at, now_epoch_f64())
    }

    pub fn used(&mut self) {
        self.tried = true;
    }

    /// Does not renew the time while it is running, so that asking without the account is tried again.
    pub fn worked(&self) {
        let now = now_epoch_f64();
        let mut at = WORKED_AT.lock().unwrap_or_else(|e| e.into_inner());
        if !is_recent(*at, now) {
            *at = now;
        }
    }
}

fn is_recent(at: f64, now: f64) -> bool {
    (0.0..FIRST_FOR_SEC).contains(&(now - at))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(apisid: bool, sid: bool) -> YtSessionInfo {
        YtSessionInfo {
            has_apisid: apisid,
            has_sid: sid,
            ..Default::default()
        }
    }

    #[test]
    fn needs_a_whole_session_and_is_used_once_per_video() {
        assert!(!Access::new(&session(false, false)).available());
        assert!(!Access::new(&session(true, false)).available());
        let mut a = Access::new(&session(true, true));
        assert!(a.available());
        a.used();
        assert!(!a.available() && !a.goes_first());
    }

    #[test]
    fn goes_first_only_for_a_while() {
        assert!(is_recent(1_000.0, 1_599.0));
        assert!(!is_recent(1_000.0, 1_600.0));
        assert!(!is_recent(1_000.0, 900.0), "the clock went back");
        assert!(!is_recent(0.0, now_epoch_f64()));
    }
}
