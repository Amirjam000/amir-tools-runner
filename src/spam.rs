//! Automatic temporary Ghost-Ban anti-spam shield.
//!
//! Tracks per-user rolling message windows & duplicate bursts. When triggered,
//! silently ghost-bans the spammer for a configurable number of minutes
//! (default 5 min), persisted in SQLite (`temp_ghost_bans`) so expiry survives
//! restarts. `OWNER_ID` and bot admins are strictly exempt.

use crate::db::Store;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

type SpamWindowMap = Arc<Mutex<HashMap<i64, Vec<(f64, String)>>>>;

#[derive(Clone)]
pub struct SpamGuard {
    windows: SpamWindowMap,
    last_owner_alert: Arc<Mutex<HashMap<i64, f64>>>,
}

#[derive(Debug, Clone)]
pub struct SpamConfig {
    pub enabled: bool,
    pub max_count: usize,
    pub window_sec: f64,
    pub dup_limit: usize,
    pub ban_minutes: i64,
}

fn now_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn eval_spam_burst_pure(
    history: &mut Vec<(f64, String)>,
    text: &str,
    now_ts: f64,
    cfg: &SpamConfig,
) -> Option<String> {
    let keep_window = cfg.window_sec.max(12.0);
    history.retain(|(ts, _)| (now_ts - *ts) <= keep_window);
    let norm: String = text
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(120)
        .collect();
    history.push((now_ts, norm.clone()));
    if history.len() > 40 {
        let drop_n = history.len() - 40;
        history.drain(0..drop_n);
    }

    let in_win = history
        .iter()
        .filter(|(ts, _)| (now_ts - *ts) <= cfg.window_sec)
        .count();
    if in_win >= cfg.max_count {
        return Some(format!("ارسال {} پیام در {:.0} ثانیه", in_win, cfg.window_sec));
    }
    if norm.chars().count() >= 2 {
        let dups = history
            .iter()
            .filter(|(ts, s)| (now_ts - *ts) <= 12.0 && s == &norm)
            .count();
        if dups >= cfg.dup_limit {
            return Some(format!("ارسال {} پیام تکراری در ۱۲ ثانیه", dups));
        }
    }
    None
}

impl Default for SpamGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl SpamGuard {
    pub fn new() -> Self {
        Self {
            windows: Arc::new(Mutex::new(HashMap::new())),
            last_owner_alert: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn config_from_store(&self, store: &Store, defaults: &SpamConfig) -> SpamConfig {
        let enabled = !matches!(
            store
                .get_cfg("spam_gb_enabled", if defaults.enabled { "on" } else { "off" })
                .to_lowercase()
                .as_str(),
            "off" | "0" | "false" | "no"
        );
        let max_count = store
            .get_cfg("spam_gb_count", &defaults.max_count.to_string())
            .parse::<usize>()
            .unwrap_or(defaults.max_count)
            .clamp(3, 30);
        let window_sec = store
            .get_cfg("spam_gb_window_sec", &(defaults.window_sec as u64).to_string())
            .parse::<f64>()
            .unwrap_or(defaults.window_sec)
            .clamp(3.0, 60.0);
        let dup_limit = store
            .get_cfg("spam_gb_dup_count", &defaults.dup_limit.to_string())
            .parse::<usize>()
            .unwrap_or(defaults.dup_limit)
            .clamp(2, 15);
        let ban_minutes = store
            .get_cfg("spam_gb_minutes", &defaults.ban_minutes.to_string())
            .parse::<i64>()
            .unwrap_or(defaults.ban_minutes)
            .clamp(1, 180);
        SpamConfig {
            enabled,
            max_count,
            window_sec,
            dup_limit,
            ban_minutes,
        }
    }

    /// Returns `Some((reason, minutes, should_notify_owner))` when the user just tripped the spam filter.
    pub fn check_and_record(
        &self,
        store: &Store,
        owner_id: i64,
        uid: i64,
        text: &str,
        is_private: bool,
        defaults: &SpamConfig,
    ) -> Option<(String, i64, bool)> {
        if uid == owner_id || store.is_admin_user(uid, owner_id) || store.is_ghost_banned(uid, owner_id) {
            return None;
        }
        let mut cfg = self.config_from_store(store, defaults);
        if !cfg.enabled {
            return None;
        }
        // In groups, relax thresholds for unaddressed normal conversation.
        if !is_private {
            let low = text.to_lowercase();
            let directed = text.starts_with('/') || low.contains("ربات") || low.contains("بات");
            if !directed {
                cfg.max_count = (cfg.max_count + 2).max(8);
                cfg.dup_limit = (cfg.dup_limit + 1).max(5);
            }
        }
        let now = now_f64();
        let reason = {
            let mut map = self.windows.lock().ok()?;
            if map.len() > 4000 {
                let cutoff = now - 60.0;
                map.retain(|_, v| {
                    v.retain(|(ts, _)| *ts >= cutoff);
                    !v.is_empty()
                });
            }
            let entry = map.entry(uid).or_default();
            eval_spam_burst_pure(entry, text, now, &cfg)?
        };
        store.temp_ghost_ban(uid, cfg.ban_minutes, &reason, owner_id);
        let notify = if let Ok(mut alerts) = self.last_owner_alert.lock() {
            let prev = alerts.get(&uid).copied().unwrap_or(0.0);
            if now - prev >= 300.0 {
                alerts.insert(uid, now);
                true
            } else {
                false
            }
        } else {
            false
        };
        Some((reason, cfg.ban_minutes, notify))
    }

    pub fn reset_user(&self, uid: i64) {
        if let Ok(mut map) = self.windows.lock() {
            map.remove(&uid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_burst_and_duplicate_detection() {
        let cfg = SpamConfig {
            enabled: true,
            max_count: 6,
            window_sec: 8.0,
            dup_limit: 4,
            ban_minutes: 5,
        };
        let mut hist = Vec::new();
        for i in 0..5 {
            assert!(eval_spam_burst_pure(&mut hist, &format!("hi {}", i), 100.0 + i as f64 * 0.5, &cfg).is_none());
        }
        assert!(eval_spam_burst_pure(&mut hist, "hi 5", 102.5, &cfg).is_some());

        let mut dup = Vec::new();
        for i in 0..3 {
            assert!(eval_spam_burst_pure(&mut dup, "اسپم تکراری", 200.0 + i as f64 * 2.0, &cfg).is_none());
        }
        assert!(eval_spam_burst_pure(&mut dup, "اسپم تکراری", 206.0, &cfg).is_some());
    }
}
