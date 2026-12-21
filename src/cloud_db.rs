//! Multi-Database Neon Serverless PostgreSQL (HTTPS SQL) driver with mirror
//! failover, Cloudflare D1 REST client, Bot 2 read-only isolation, and cluster
//! leader lease election + heartbeat.

use crate::config::Config;
use crate::db::Store;
use crate::security::scrub_secrets_text;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use url::Url;

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Bot 2 isolation guard: shared Neon/D1 tables are read-only for Bot 2,
/// except its own leader lease row (`id = 2`) and `bot2_*` cfg keys.
pub fn bot2_write_blocked(is_bot2: bool, query: &str, params: &[Value]) -> bool {
    if !is_bot2 {
        return false;
    }
    let q_up = query.trim_start().to_uppercase();
    if ["SELECT", "WITH", "SHOW", "PRAGMA", "EXPLAIN"]
        .iter()
        .any(|p| q_up.starts_with(p))
    {
        return false;
    }
    if q_up.contains("CLUSTER_LEADER") {
        return !(q_up.contains("VALUES (2") || q_up.contains("ID = 2") || q_up.contains("ID=2"));
    }
    if q_up.contains("CFG") && params.iter().any(|p| p.as_str().is_some_and(|s| s.starts_with("bot2_"))) {
        return false;
    }
    true
}

#[derive(Clone)]
pub struct CloudDb {
    http: reqwest::Client,
    cfg: Config,
    pub is_leader: Arc<AtomicBool>,
    pub active_db_idx: Arc<Mutex<usize>>,
    pub last_sync_err: Arc<Mutex<String>>,
}

impl CloudDb {
    pub fn new(cfg: Config) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .connect_timeout(Duration::from_secs(6))
            .user_agent("AmirToolsRust/7.0")
            .build()
            .unwrap_or_default();
        Self {
            http,
            cfg,
            is_leader: Arc::new(AtomicBool::new(true)),
            active_db_idx: Arc::new(Mutex::new(0)),
            last_sync_err: Arc::new(Mutex::new(String::new())),
        }
    }

    pub fn am_i_leader(&self) -> bool {
        self.is_leader.load(Ordering::SeqCst)
    }

    /// Executes SQL against the Neon Serverless HTTPS `/sql` endpoint, failing
    /// over cleanly across any configured backup mirror URLs.
    pub async fn neon_exec(&self, query: &str, params: Vec<Value>) -> Option<Vec<Value>> {
        if bot2_write_blocked(self.cfg.is_bot2, query, &params) {
            return None;
        }
        let urls = self.cfg.all_db_urls();
        if urls.is_empty() {
            return None;
        }
        let start_idx = self.active_db_idx.lock().map(|g| *g).unwrap_or(0) % urls.len();
        let clean_q = query.trim().trim_end_matches(';').trim().to_string();

        for offset in 0..urls.len() {
            let idx = (start_idx + offset) % urls.len();
            let dsn = &urls[idx];
            let Ok(parsed) = Url::parse(dsn) else { continue };
            let Some(host) = parsed.host_str() else { continue };
            let endpoint = format!("https://{}/sql", host);
            let mut body = json!({ "query": clean_q });
            if !params.is_empty() {
                body["params"] = Value::Array(params.clone());
            }
            match self
                .http
                .post(&endpoint)
                .header("Neon-Connection-String", dsn)
                .json(&body)
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => {
                    if let Ok(mut g) = self.active_db_idx.lock() {
                        *g = idx;
                    }
                    if let Ok(j) = resp.json::<Value>().await {
                        return Some(j.get("rows").and_then(|v| v.as_array()).cloned().unwrap_or_default());
                    }
                    return Some(Vec::new());
                }
                Ok(resp) => {
                    let st = resp.status();
                    if st.is_client_error() {
                        // SQL-level error: never replay writes on another mirror.
                        if let Ok(mut e) = self.last_sync_err.lock() {
                            *e = format!("HTTP {}", st);
                        }
                        return None;
                    }
                }
                Err(e) => {
                    if let Ok(mut er) = self.last_sync_err.lock() {
                        *er = scrub_secrets_text(&e.to_string());
                    }
                }
            }
        }
        None
    }

    pub async fn d1_query(&self, sql: &str, params: Vec<Value>) -> Option<Vec<Value>> {
        if bot2_write_blocked(self.cfg.is_bot2, sql, &params) {
            return None;
        }
        if self.cfg.cf_account_id.is_empty() || self.cfg.cf_api_token.is_empty() || self.cfg.d1_db_id.is_empty() {
            return None;
        }
        let endpoint = format!(
            "https://api.cloudflare.com/client/v4/accounts/{}/d1/database/{}/query",
            self.cfg.cf_account_id, self.cfg.d1_db_id
        );
        let resp = self
            .http
            .post(&endpoint)
            .bearer_auth(&self.cfg.cf_api_token)
            .json(&json!({ "sql": sql, "params": params }))
            .send()
            .await
            .ok()?;
        let val = resp.json::<Value>().await.ok()?;
        val.get("result")
            .and_then(|r| r.as_array())
            .and_then(|a| a.first())
            .and_then(|f| f.get("results"))
            .and_then(|r| r.as_array())
            .cloned()
    }

    pub async fn ensure_cloud_schema(&self) {
        if self.cfg.is_bot2 {
            return;
        }
        let stmts = [
            "CREATE TABLE IF NOT EXISTS cluster_nodes (node_id TEXT PRIMARY KEY, node_name TEXT, last_heartbeat BIGINT, is_leader INT DEFAULT 0, host_id TEXT, hostname TEXT, last_seen DOUBLE PRECISION, ip TEXT DEFAULT '', latency DOUBLE PRECISION DEFAULT 0, started_at DOUBLE PRECISION DEFAULT 0)",
            "ALTER TABLE cluster_nodes ADD COLUMN IF NOT EXISTS ip TEXT DEFAULT ''",
            "ALTER TABLE cluster_nodes ADD COLUMN IF NOT EXISTS latency DOUBLE PRECISION DEFAULT 0",
            "ALTER TABLE cluster_nodes ADD COLUMN IF NOT EXISTS started_at DOUBLE PRECISION DEFAULT 0",
            "CREATE TABLE IF NOT EXISTS cluster_leader (id INT PRIMARY KEY, leader_id TEXT, last_heartbeat DOUBLE PRECISION)",
            "CREATE TABLE IF NOT EXISTS ghost_banned_users (user_id BIGINT PRIMARY KEY, reason TEXT DEFAULT '', banned_at BIGINT DEFAULT 0, banned_by BIGINT DEFAULT 0)",
            "CREATE TABLE IF NOT EXISTS group_user_messages (id SERIAL PRIMARY KEY, chat_id BIGINT, user_id BIGINT, msg_id BIGINT, created_at BIGINT)",
        ];
        for s in stmts {
            let _ = self.neon_exec(s, vec![]).await;
        }
    }

    pub async fn pull_all_from_neon(&self, store: &Store) -> bool {
        let mut ok_any = false;
        if let Some(rows) = self.neon_exec("SELECT k, v FROM cfg", vec![]).await {
            ok_any = true;
            for r in rows {
                let k = r.get("k").and_then(|v| v.as_str()).unwrap_or("");
                let v = r.get("v").and_then(|v| if v.is_null() { None } else { Some(v.as_str().map(|s| s.to_string()).unwrap_or_else(|| v.to_string())) });
                if !k.is_empty() {
                    if let Some(val) = v {
                        store.set_cfg(k, &val);
                    }
                }
            }
        }
        if self.cfg.is_bot2 {
            return ok_any;
        }
        if let Some(rows) = self.neon_exec("SELECT id, u, s, b, last_spin, selected_ai_model FROM users", vec![]).await {
            for r in rows {
                if let Some(id) = r.get("id").and_then(|v| v.as_i64()) {
                    let u = r.get("u").and_then(|v| v.as_str()).unwrap_or("");
                    let s = r.get("s").and_then(|v| v.as_i64()).unwrap_or(0);
                    let b = r.get("b").and_then(|v| v.as_i64()).unwrap_or(0);
                    let ls = r.get("last_spin").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let m = r.get("selected_ai_model").and_then(|v| v.as_str()).unwrap_or("");
                    store.upsert_user_from_cloud(id, u, s, b, ls, m);
                }
            }
        }
        if let Some(rows) = self
            .neon_exec("SELECT chat_id, title, username, owner_id, is_active, is_banned, ai_group_enabled, last_active FROM group_settings", vec![])
            .await
        {
            for r in rows {
                if let Some(cid) = r.get("chat_id").and_then(|v| v.as_i64()) {
                    store.upsert_group_meta_only(
                        cid,
                        r.get("title").and_then(|v| v.as_str()).unwrap_or(""),
                        r.get("username").and_then(|v| v.as_str()).unwrap_or(""),
                        r.get("owner_id").and_then(|v| v.as_i64()).unwrap_or(0),
                        r.get("is_active").and_then(|v| v.as_i64()).unwrap_or(0),
                        r.get("is_banned").and_then(|v| v.as_i64()).unwrap_or(0),
                        r.get("ai_group_enabled").and_then(|v| v.as_i64()).unwrap_or(1),
                        r.get("last_active").and_then(|v| v.as_f64()).unwrap_or(0.0),
                    );
                }
            }
        }
        if let Some(rows) = self.neon_exec("SELECT user_id, reason, banned_by FROM ghost_banned_users", vec![]).await {
            for r in rows {
                if let Some(uid) = r.get("user_id").and_then(|v| v.as_i64()) {
                    store.ghost_ban_permanent(
                        uid,
                        r.get("reason").and_then(|v| v.as_str()).unwrap_or("cloud"),
                        r.get("banned_by").and_then(|v| v.as_i64()).unwrap_or(0),
                        self.cfg.owner_id,
                    );
                }
            }
        }
        store.reload_caches();
        ok_any
    }

    pub async fn sync_local_to_neon(&self, store: &Store) -> (usize, usize) {
        if self.cfg.is_bot2 {
            return (0, 0);
        }
        let users = store.export_users_for_sync();
        let mut u_ok = 0usize;
        for (id, u, s, b, ls, m) in &users {
            if self
                .neon_exec(
                    "INSERT INTO users (id, u, s, b, last_spin, selected_ai_model) VALUES ($1,$2,$3,$4,$5,$6) \
                     ON CONFLICT(id) DO UPDATE SET u=EXCLUDED.u, s=EXCLUDED.s, b=EXCLUDED.b, last_spin=EXCLUDED.last_spin, selected_ai_model=EXCLUDED.selected_ai_model",
                    vec![json!(id), json!(u), json!(s), json!(b), json!(ls), json!(m)],
                )
                .await
                .is_some()
            {
                u_ok += 1;
            }
        }
        let cfgs = store.export_cfg_for_sync();
        let mut c_ok = 0usize;
        for (k, v) in &cfgs {
            if self
                .neon_exec(
                    "INSERT INTO cfg (k, v) VALUES ($1,$2) ON CONFLICT(k) DO UPDATE SET v=EXCLUDED.v",
                    vec![json!(k), json!(v)],
                )
                .await
                .is_some()
            {
                c_ok += 1;
            }
        }
        if u_ok > 0 || c_ok > 0 {
            store.set_cfg("last_neon_sync_time", &(now_secs() as i64).to_string());
        }
        (u_ok, c_ok)
    }

    pub async fn heartbeat_and_election(&self) -> bool {
        let now = now_secs();
        let lid = self.cfg.cluster_leader_row_id();
        let lease_ttl = 55.0;

        let cur = self
            .neon_exec(
                "SELECT leader_id, last_heartbeat FROM cluster_leader WHERE id = $1",
                vec![json!(lid)],
            )
            .await;

        let mut claim = false;
        if let Some(rows) = cur {
            if let Some(row) = rows.first() {
                let owner = row.get("leader_id").and_then(|v| v.as_str()).unwrap_or("");
                let hb = row.get("last_heartbeat").and_then(|v| v.as_f64()).unwrap_or(0.0);
                if owner == self.cfg.host_instance_id || (now - hb) > lease_ttl || owner.is_empty() {
                    claim = true;
                } else {
                    self.is_leader.store(false, Ordering::SeqCst);
                }
            } else {
                claim = true;
            }
        } else {
            // If Neon is temporarily unreachable, retain current leadership state.
            return self.am_i_leader();
        }

        if claim {
            let _ = self
                .neon_exec(
                    "INSERT INTO cluster_leader (id, leader_id, last_heartbeat) VALUES ($1,$2,$3) \
                     ON CONFLICT(id) DO UPDATE SET leader_id=EXCLUDED.leader_id, last_heartbeat=EXCLUDED.last_heartbeat",
                    vec![json!(lid), json!(self.cfg.host_instance_id), json!(now)],
                )
                .await;
            self.is_leader.store(true, Ordering::SeqCst);
        }

        if !self.cfg.is_bot2 {
            let _ = self
                .neon_exec(
                    "INSERT INTO cluster_nodes (node_id, node_name, last_heartbeat, is_leader, host_id, hostname, last_seen, ip, latency, started_at) \
                     VALUES ($1,$2,$3,$4,$5,$6,$7,'',0.0,$8) \
                     ON CONFLICT(node_id) DO UPDATE SET last_heartbeat=EXCLUDED.last_heartbeat, is_leader=EXCLUDED.is_leader, last_seen=EXCLUDED.last_seen",
                    vec![
                        json!(self.cfg.host_instance_id),
                        json!(format!("Rust v7 ({})", self.cfg.host_instance_id)),
                        json!(now as i64),
                        json!(if self.am_i_leader() { 1 } else { 0 }),
                        json!(self.cfg.host_instance_id),
                        json!(self.cfg.host_instance_id),
                        json!(now),
                        json!(now),
                    ],
                )
                .await;
        }
        self.am_i_leader()
    }

    pub async fn release_leadership(&self) {
        let lid = self.cfg.cluster_leader_row_id();
        let _ = self
            .neon_exec(
                "UPDATE cluster_leader SET last_heartbeat = 0 WHERE id = $1 AND leader_id = $2",
                vec![json!(lid), json!(self.cfg.host_instance_id)],
            )
            .await;
    }

    pub async fn cluster_status_text(&self) -> String {
        let lid = self.cfg.cluster_leader_row_id();
        let ldr = self
            .neon_exec(
                "SELECT leader_id, last_heartbeat FROM cluster_leader WHERE id = $1",
                vec![json!(lid)],
            )
            .await;
        let nodes = self
            .neon_exec(
                "SELECT node_id, node_name, last_heartbeat, is_leader FROM cluster_nodes ORDER BY last_heartbeat DESC LIMIT 12",
                vec![],
            )
            .await
            .unwrap_or_default();
        let now = now_secs() as i64;
        let mut out = format!(
            "🌐 <b>وضعیت کلاستر و دیتابیس‌های ابری (Rust v7)</b>\n\n• نود جاری: <code>{}</code>\n• نقش: <b>{}</b>\n• تعداد آینه‌های دیتابیس: <b>{}</b>\n",
            self.cfg.host_instance_id,
            if self.am_i_leader() { "👑 لیدر فعال" } else { "💤 آماده به کار (Standby)" },
            self.cfg.all_db_urls().len()
        );
        if let Some(r) = ldr.and_then(|v| v.first().cloned()) {
            let l_id = r.get("leader_id").and_then(|v| v.as_str()).unwrap_or("?");
            let l_hb = r.get("last_heartbeat").and_then(|v| v.as_f64()).unwrap_or(0.0) as i64;
            out.push_str(&format!("• لیدر ثبت‌شده: <code>{}</code> ({} ثانیه پیش)\n", l_id, (now - l_hb).max(0)));
        }
        if !nodes.is_empty() {
            out.push_str("\n<b>نودهای ثبت‌شده:</b>\n");
            for n in nodes {
                let nid = n.get("node_id").and_then(|v| v.as_str()).unwrap_or("?");
                let hb = n.get("last_heartbeat").and_then(|v| v.as_i64()).unwrap_or(0);
                let age = (now - hb).max(0);
                let icon = if age < 75 { "🟢" } else { "⚪" };
                out.push_str(&format!("{} <code>{}</code> ({}s)\n", icon, nid, age));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bot2_write_guard() {
        assert!(!bot2_write_blocked(true, "SELECT * FROM users", &[]));
        assert!(bot2_write_blocked(true, "INSERT INTO users (id) VALUES ($1)", &[json!(1)]));
        assert!(!bot2_write_blocked(true, "UPDATE cfg SET v=$1 WHERE k=$2", &[json!("v"), json!("bot2_pemoji")]));
        assert!(bot2_write_blocked(true, "UPDATE cfg SET v=$1 WHERE k=$2", &[json!("v"), json!("status_ai")]));
        assert!(!bot2_write_blocked(true, "INSERT INTO cluster_leader (id, leader_id) VALUES (2, 'b2')", &[]));
        assert!(bot2_write_blocked(true, "INSERT INTO cluster_leader (id, leader_id) VALUES (1, 'b1')", &[]));
        assert!(!bot2_write_blocked(false, "INSERT INTO users (id) VALUES ($1)", &[json!(1)]));
    }
}
