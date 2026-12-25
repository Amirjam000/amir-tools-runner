//! Multi-Database PostgreSQL (native TLS TCP via `tokio-postgres-rustls` +
//! Neon Serverless HTTPS `/sql` driver) with mirror failover, Cloudflare D1
//! REST client, Bot 2 read-only isolation (parameterized `$1`/`?` safe),
//! atomic CAS cluster leader lease election + Neon→D1 fallback, `d1bk_*`
//! backup/restore/export, and async `_cfg_sync` / `_log` queues.

use crate::config::Config;
use crate::db::Store;
use crate::security::scrub_secrets_text;
use anyhow::{anyhow, Context, Result};
use flate2::write::GzEncoder;
use flate2::Compression;
use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio_postgres::types::{ToSql, Type};
use tokio_postgres::Row;
use tokio_postgres_rustls::MakeRustlsConnect;
use url::Url;

pub const D1BK_TABLES: &[&str] = &[
    "cfg",
    "users",
    "group_settings",
    "ghost_banned_users",
    "ai_permanent_memory",
    "ai_group_rules",
];

const SYNC_BATCH_SIZE: usize = 500;
const MDB_FAIL_THRESHOLD: u32 = 3;

static RUSTLS_INIT: OnceLock<()> = OnceLock::new();

#[allow(deprecated)]
fn ensure_rustls_provider() {
    RUSTLS_INIT.get_or_init(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

#[allow(deprecated)]
fn build_pg_tls() -> MakeRustlsConnect {
    ensure_rustls_provider();
    let mut root_store = rustls::RootCertStore::empty();
    root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let tls_cfg = rustls::ClientConfig::builder_with_provider(
        std::sync::Arc::new(rustls::crypto::ring::default_provider()),
    )
    .with_safe_default_protocol_versions()
    .expect("valid rustls protocol versions")
    .with_root_certificates(root_store)
    .with_no_client_auth();
    MakeRustlsConnect::new(tls_cfg)
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn digest_of<T: Hash>(v: &T) -> u64 {
    let mut h = DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

fn digest_str(s: &str) -> u64 {
    digest_of(&s)
}

/// Checks whether a value in JSON params represents integer `2`.
fn json_is_int_two(v: &Value) -> bool {
    match v {
        Value::Number(n) => n.as_i64() == Some(2) || n.as_u64() == Some(2),
        Value::String(s) => s.trim() == "2",
        _ => false,
    }
}

/// Bot 2 isolation guard: shared Neon/D1 tables are read-only for Bot 2,
/// except its own leader lease row (`id = 2`, literal OR bound `$1`/`?` param)
/// and `bot2_*` cfg keys.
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
        let literal_two =
            q_up.contains("VALUES (2") || q_up.contains("VALUES(2") || q_up.contains("ID = 2") || q_up.contains("ID=2");
        let param_two = params.first().is_some_and(json_is_int_two);
        return !(literal_two || param_two);
    }
    !(q_up.contains("CFG")
        && params
            .iter()
            .any(|p| p.as_str().is_some_and(|s| s.starts_with("bot2_"))))
}

/// Outcome of an atomic CAS leader lease election/renewal attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaderLeaseResult {
    pub is_leader: bool,
    pub leader_id: String,
    pub backend: String,
    pub renewed: bool,
}

/// Reads the persisted active mirror index from `db_active.json`.
pub fn read_active_db_idx(path: &Path) -> Option<usize> {
    let raw = std::fs::read_to_string(path).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    val.get("active_idx")
        .or_else(|| val.get("idx"))
        .and_then(|v| v.as_u64())
        .map(|n| n as usize)
}

/// Persists the active mirror index atomically to `db_active.json`.
pub fn write_active_db_idx(path: &Path, idx: usize) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let payload = serde_json::to_string_pretty(&json!({
        "active_idx": idx,
        "updated_at": now_secs() as i64,
    }))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, payload)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Recursively scrubs secrets from every string inside a JSON value.
fn scrub_json_value(v: &mut Value) {
    match v {
        Value::String(s) => *s = scrub_secrets_text(s),
        Value::Array(arr) => {
            for item in arr {
                scrub_json_value(item);
            }
        }
        Value::Object(map) => {
            for (_, val) in map.iter_mut() {
                scrub_json_value(val);
            }
        }
        _ => {}
    }
}

/// Adapts a `serde_json::Value` into a boxed `tokio_postgres::types::ToSql + Sync`.
struct DynParam(Value);

impl std::fmt::Debug for DynParam {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DynParam({})", self.0)
    }
}

impl ToSql for DynParam {
    fn to_sql(
        &self,
        ty: &Type,
        out: &mut tokio_postgres::types::private::BytesMut,
    ) -> std::result::Result<tokio_postgres::types::IsNull, Box<dyn std::error::Error + Sync + Send>>
    {
        match &self.0 {
            Value::Null => Ok(tokio_postgres::types::IsNull::Yes),
            Value::Bool(b) => b.to_sql(ty, out),
            Value::Number(n) => match *ty {
                Type::INT2 => (n.as_i64().unwrap_or(0) as i16).to_sql(ty, out),
                Type::INT4 => (n.as_i64().unwrap_or(0) as i32).to_sql(ty, out),
                Type::INT8 => n.as_i64().unwrap_or(0).to_sql(ty, out),
                Type::FLOAT4 => (n.as_f64().unwrap_or(0.0) as f32).to_sql(ty, out),
                Type::FLOAT8 => n.as_f64().unwrap_or(0.0).to_sql(ty, out),
                Type::TEXT | Type::VARCHAR => n.to_string().to_sql(ty, out),
                _ => {
                    if let Some(i) = n.as_i64() {
                        i.to_sql(ty, out)
                    } else {
                        n.as_f64().unwrap_or(0.0).to_sql(ty, out)
                    }
                }
            },
            Value::String(s) => match *ty {
                Type::INT2 => s.parse::<i16>().unwrap_or(0).to_sql(ty, out),
                Type::INT4 => s.parse::<i32>().unwrap_or(0).to_sql(ty, out),
                Type::INT8 => s.parse::<i64>().unwrap_or(0).to_sql(ty, out),
                Type::FLOAT4 => s.parse::<f32>().unwrap_or(0.0).to_sql(ty, out),
                Type::FLOAT8 => s.parse::<f64>().unwrap_or(0.0).to_sql(ty, out),
                Type::BOOL => matches!(s.to_ascii_lowercase().as_str(), "true" | "1" | "t")
                    .to_sql(ty, out),
                _ => s.to_sql(ty, out),
            },
            Value::Array(_) | Value::Object(_) => self.0.to_string().to_sql(ty, out),
        }
    }

    fn accepts(_ty: &Type) -> bool {
        true
    }

    tokio_postgres::types::to_sql_checked!();
}

fn pg_row_to_json(row: &Row) -> Value {
    let mut map = serde_json::Map::new();
    for (idx, col) in row.columns().iter().enumerate() {
        let name = col.name().to_string();
        let val = match *col.type_() {
            Type::BOOL => row
                .try_get::<_, Option<bool>>(idx)
                .ok()
                .flatten()
                .map(Value::Bool)
                .unwrap_or(Value::Null),
            Type::INT2 => row
                .try_get::<_, Option<i16>>(idx)
                .ok()
                .flatten()
                .map(|v| json!(v))
                .unwrap_or(Value::Null),
            Type::INT4 => row
                .try_get::<_, Option<i32>>(idx)
                .ok()
                .flatten()
                .map(|v| json!(v))
                .unwrap_or(Value::Null),
            Type::INT8 => row
                .try_get::<_, Option<i64>>(idx)
                .ok()
                .flatten()
                .map(|v| json!(v))
                .unwrap_or(Value::Null),
            Type::FLOAT4 => row
                .try_get::<_, Option<f32>>(idx)
                .ok()
                .flatten()
                .map(|v| json!(v))
                .unwrap_or(Value::Null),
            Type::FLOAT8 => row
                .try_get::<_, Option<f64>>(idx)
                .ok()
                .flatten()
                .map(|v| json!(v))
                .unwrap_or(Value::Null),
            Type::JSON | Type::JSONB => row
                .try_get::<_, Option<Value>>(idx)
                .ok()
                .flatten()
                .unwrap_or(Value::Null),
            _ => row
                .try_get::<_, Option<String>>(idx)
                .ok()
                .flatten()
                .map(Value::String)
                .unwrap_or(Value::Null),
        };
        map.insert(name, val);
    }
    Value::Object(map)
}

/// Async buffered log queue forwarding scrubbed log batches to Cloudflare Worker `/log`.
#[derive(Clone)]
pub struct LogQueue {
    http: reqwest::Client,
    endpoint: String,
    host_id: String,
    is_bot2: bool,
    buf: Arc<Mutex<Vec<Value>>>,
}

impl LogQueue {
    pub fn new(cfg: &Config) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .connect_timeout(Duration::from_secs(5))
            .user_agent("AmirToolsRust/10.0")
            .build()
            .unwrap_or_default();
        let endpoint = if cfg.cf_worker_url.trim().is_empty() {
            String::new()
        } else {
            format!("{}/log", cfg.cf_worker_url.trim_end_matches('/'))
        };
        Self {
            http,
            endpoint,
            host_id: cfg.host_instance_id.clone(),
            is_bot2: cfg.is_bot2,
            buf: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn enqueue(&self, level: &str, msg: &str) {
        if self.endpoint.is_empty() {
            return;
        }
        let clean = scrub_secrets_text(msg);
        if let Ok(mut g) = self.buf.lock() {
            if g.len() < 500 {
                g.push(json!({
                    "ts": now_secs() as i64,
                    "level": level,
                    "bot": if self.is_bot2 { 2 } else { 1 },
                    "host": self.host_id,
                    "msg": clean,
                }));
            }
        }
    }

    pub async fn flush_once(&self) -> usize {
        if self.endpoint.is_empty() {
            return 0;
        }
        let batch: Vec<Value> = {
            let Ok(mut g) = self.buf.lock() else {
                return 0;
            };
            if g.is_empty() {
                return 0;
            }
            g.drain(..).collect()
        };
        let count = batch.len();
        let _ = self
            .http
            .post(&self.endpoint)
            .json(&json!({ "logs": batch }))
            .send()
            .await;
        count
    }

    pub async fn flush_loop(&self, mut shutdown_rx: tokio::sync::watch::Receiver<bool>) {
        loop {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(15)) => {
                    let _ = self.flush_once().await;
                }
                _ = shutdown_rx.changed() => {
                    let _ = self.flush_once().await;
                    break;
                }
            }
        }
    }
}

#[derive(Clone)]
pub struct CloudDb {
    http: reqwest::Client,
    cfg: Config,
    pub is_leader: Arc<AtomicBool>,
    pub active_db_idx: Arc<Mutex<usize>>,
    pub last_sync_err: Arc<Mutex<String>>,
    last_cloud_ok_ts: Arc<Mutex<f64>>,
    mirror_failures: Arc<Mutex<Vec<u32>>>,
    sync_hashes: Arc<Mutex<HashMap<String, u64>>>,
    active_file_path: PathBuf,
}

impl CloudDb {
    pub fn new(cfg: Config) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .connect_timeout(Duration::from_secs(6))
            .user_agent("AmirToolsRust/10.0")
            .build()
            .unwrap_or_default();
        let has_cloud = !cfg.all_db_urls().is_empty()
            || !cfg.neon_http_url.is_empty()
            || !cfg.d1_db_id.is_empty();
        let init_leader = cfg.force_leader || !has_cloud;
        let active_file_path = cfg
            .db_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.join("db_active.json"))
            .unwrap_or_else(|| PathBuf::from("db_active.json"));
        let start_idx = read_active_db_idx(&active_file_path).unwrap_or(0);
        let mirror_count = cfg.all_db_urls().len().max(1);
        Self {
            http,
            cfg,
            is_leader: Arc::new(AtomicBool::new(init_leader)),
            active_db_idx: Arc::new(Mutex::new(start_idx)),
            last_sync_err: Arc::new(Mutex::new(String::new())),
            last_cloud_ok_ts: Arc::new(Mutex::new(0.0)),
            mirror_failures: Arc::new(Mutex::new(vec![0; mirror_count])),
            sync_hashes: Arc::new(Mutex::new(HashMap::new())),
            active_file_path,
        }
    }

    /// Instance-method wrapper around [`bot2_write_blocked`].
    pub fn is_bot2_write_blocked(&self, sql: &str, params: &[Value]) -> bool {
        bot2_write_blocked(self.cfg.is_bot2, sql, params)
    }

    pub fn am_i_leader(&self) -> bool {
        self.is_leader.load(Ordering::SeqCst)
    }

    pub fn active_db_file(&self) -> &Path {
        &self.active_file_path
    }

    fn set_err(&self, msg: String) {
        if let Ok(mut e) = self.last_sync_err.lock() {
            *e = scrub_secrets_text(&msg);
        }
    }

    fn mark_cloud_ok(&self) {
        if let Ok(mut g) = self.last_cloud_ok_ts.lock() {
            *g = now_secs();
        }
    }

    fn last_cloud_ok(&self) -> f64 {
        self.last_cloud_ok_ts.lock().map(|g| *g).unwrap_or(0.0)
    }

    fn bump_mirror_failure(&self, idx: usize) -> u32 {
        if let Ok(mut g) = self.mirror_failures.lock() {
            if idx >= g.len() {
                g.resize(idx + 1, 0);
            }
            g[idx] = g[idx].saturating_add(1);
            return g[idx];
        }
        0
    }

    fn reset_mirror_failure(&self, idx: usize) {
        if let Ok(mut g) = self.mirror_failures.lock() {
            if idx < g.len() {
                g[idx] = 0;
            }
        }
    }

    /// Executes SQL against a single Postgres DSN using `tokio-postgres` over TLS (`rustls`).
    async fn pg_tcp_exec(&self, dsn: &str, query: &str, params: &[Value]) -> Result<Vec<Value>> {
        let tls = build_pg_tls();
        let (client, connection) =
            tokio::time::timeout(Duration::from_secs(8), tokio_postgres::connect(dsn, tls))
                .await
                .context("postgres connect timeout")?
                .context("postgres connect failed")?;
        tokio::spawn(async move {
            let _ = connection.await;
        });
        let dyn_params: Vec<DynParam> = params.iter().cloned().map(DynParam).collect();
        let param_refs: Vec<&(dyn ToSql + Sync)> =
            dyn_params.iter().map(|p| p as &(dyn ToSql + Sync)).collect();
        let rows = tokio::time::timeout(
            Duration::from_secs(12),
            client.query(query, &param_refs),
        )
        .await
        .context("postgres query timeout")?
        .context("postgres query failed")?;
        Ok(rows.iter().map(pg_row_to_json).collect())
    }

    /// Executes SQL against a Neon Serverless HTTPS `/sql` endpoint (or `neon_http_url` override).
    async fn neon_http_post(
        &self,
        endpoint: &str,
        dsn: &str,
        query: &str,
        params: &[Value],
    ) -> std::result::Result<Vec<Value>, (bool, String)> {
        let mut body = json!({ "query": query });
        if !params.is_empty() {
            body["params"] = Value::Array(params.to_vec());
        }
        let mut req = self.http.post(endpoint).json(&body);
        if !dsn.is_empty() {
            req = req.header("Neon-Connection-String", dsn);
        }
        match req.send().await {
            Ok(resp) if resp.status().is_success() => match resp.json::<Value>().await {
                Ok(j) => Ok(j
                    .get("rows")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default()),
                Err(e) => Err((false, e.to_string())),
            },
            Ok(resp) => {
                let st = resp.status();
                let is_4xx = st.is_client_error();
                Err((is_4xx, format!("HTTP {}", st)))
            }
            Err(e) => Err((false, e.to_string())),
        }
    }

    /// Dual Postgres executor:
    /// 1. If `cfg.neon_http_url` is set, POST directly to that override (offline E2E mock).
    /// 2. Else for `*.neon.tech` hosts, use Neon Serverless HTTPS `/sql`.
    /// 3. Else for generic `postgres://` / `postgresql://` URLs, use native `tokio-postgres-rustls`.
    pub async fn pg_exec(&self, query: &str, params: Vec<Value>) -> Option<Vec<Value>> {
        if self.is_bot2_write_blocked(query, &params) {
            return None;
        }
        let clean_q = query.trim().trim_end_matches(';').trim().to_string();

        // Explicit offline HTTP override (E2E tests / proxy)
        if !self.cfg.neon_http_url.trim().is_empty() {
            let endpoint = self.cfg.neon_http_url.trim();
            match self.neon_http_post(endpoint, &self.cfg.neon_database_url, &clean_q, &params).await {
                Ok(rows) => {
                    self.mark_cloud_ok();
                    return Some(rows);
                }
                Err((_, err)) => {
                    self.set_err(err);
                    return None;
                }
            }
        }

        let urls = self.cfg.all_db_urls();
        if urls.is_empty() {
            return None;
        }
        let start_idx = self.active_db_idx.lock().map(|g| *g).unwrap_or(0) % urls.len();

        for offset in 0..urls.len() {
            let idx = (start_idx + offset) % urls.len();
            let dsn = &urls[idx];
            let Ok(parsed) = Url::parse(dsn) else {
                continue;
            };
            let Some(host) = parsed.host_str() else {
                continue;
            };

            let res = if host.to_ascii_lowercase().ends_with(".neon.tech") {
                let endpoint = format!("https://{}/sql", host);
                self.neon_http_post(&endpoint, dsn, &clean_q, &params).await
            } else {
                self.pg_tcp_exec(dsn, &clean_q, &params)
                    .await
                    .map_err(|e| (false, e.to_string()))
            };

            match res {
                Ok(rows) => {
                    self.reset_mirror_failure(idx);
                    self.mark_cloud_ok();
                    let prev = self.active_db_idx.lock().map(|g| *g).unwrap_or(0);
                    if prev != idx {
                        if let Ok(mut g) = self.active_db_idx.lock() {
                            *g = idx;
                        }
                        let _ = write_active_db_idx(&self.active_file_path, idx);
                    }
                    return Some(rows);
                }
                Err((is_sql_4xx, err)) => {
                    self.set_err(err);
                    if is_sql_4xx {
                        // SQL-level error: never replay writes on another mirror.
                        return None;
                    }
                    self.bump_mirror_failure(idx);
                }
            }
        }
        None
    }

    /// Backwards-compatible alias for [`CloudDb::pg_exec`].
    pub async fn neon_exec(&self, query: &str, params: Vec<Value>) -> Option<Vec<Value>> {
        self.pg_exec(query, params).await
    }

    pub async fn d1_query(&self, sql: &str, params: Vec<Value>) -> Option<Vec<Value>> {
        if self.is_bot2_write_blocked(sql, &params) {
            return None;
        }
        if self.cfg.cf_account_id.is_empty()
            || self.cfg.cf_api_token.is_empty()
            || self.cfg.d1_db_id.is_empty()
        {
            return None;
        }
        let base = if self.cfg.d1_api_base.trim().is_empty() {
            "https://api.cloudflare.com"
        } else {
            self.cfg.d1_api_base.trim_end_matches('/')
        };
        let endpoint = format!(
            "{}/client/v4/accounts/{}/d1/database/{}/query",
            base, self.cfg.cf_account_id, self.cfg.d1_db_id
        );
        let resp = self
            .http
            .post(&endpoint)
            .bearer_auth(&self.cfg.cf_api_token)
            .json(&json!({ "sql": sql, "params": params }))
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            self.set_err(format!("D1 HTTP {}", resp.status()));
            return None;
        }
        let val = resp.json::<Value>().await.ok()?;
        let rows = val
            .get("result")
            .and_then(|r| r.as_array())
            .and_then(|a| a.first())
            .and_then(|f| f.get("results"))
            .and_then(|r| r.as_array())
            .cloned()?;
        self.mark_cloud_ok();
        Some(rows)
    }

    /// Pushes a single configuration key to Neon/PG and Cloudflare D1 (respecting Bot 2 guard).
    pub async fn push_cfg_key(&self, k: &str, v: &str) {
        if k.trim().is_empty() {
            return;
        }
        let _ = self
            .pg_exec(
                "INSERT INTO cfg (k, v) VALUES ($1, $2) ON CONFLICT(k) DO UPDATE SET v = EXCLUDED.v",
                vec![json!(k), json!(v)],
            )
            .await;
        let _ = self
            .d1_query(
                "INSERT INTO cfg (k, v) VALUES (?1, ?2) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
                vec![json!(k), json!(v)],
            )
            .await;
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
            "CREATE TABLE IF NOT EXISTS user_state (user_id BIGINT PRIMARY KEY, state TEXT DEFAULT '', data TEXT DEFAULT '')",
            "CREATE TABLE IF NOT EXISTS user_reminders (id BIGINT PRIMARY KEY, user_id BIGINT, chat_id BIGINT, note TEXT, due_ts DOUBLE PRECISION, sent INT DEFAULT 0, created_at TEXT DEFAULT '')",
            "CREATE TABLE IF NOT EXISTS price_alerts (id BIGINT PRIMARY KEY, user_id BIGINT, chat_id BIGINT, sym TEXT, direction TEXT, target_val DOUBLE PRECISION, unit TEXT DEFAULT 'IRT', created_at BIGINT DEFAULT 0, active INT DEFAULT 1)",
            "CREATE TABLE IF NOT EXISTS ai_permanent_memory (id BIGINT PRIMARY KEY, scope TEXT, chat_id BIGINT DEFAULT 0, user_id BIGINT DEFAULT 0, category TEXT DEFAULT '', key_fact TEXT, importance INT DEFAULT 1, created_at DOUBLE PRECISION DEFAULT 0)",
            "CREATE TABLE IF NOT EXISTS ai_group_rules (chat_id BIGINT PRIMARY KEY, rules TEXT, set_by BIGINT DEFAULT 0, updated_at TEXT DEFAULT '')",
            "CREATE TABLE IF NOT EXISTS stolen_media (uid TEXT, bot TEXT, fid TEXT, kind TEXT, emoji TEXT DEFAULT '', pack TEXT DEFAULT '', ctx TEXT DEFAULT '', seen DOUBLE PRECISION DEFAULT 0, uses BIGINT DEFAULT 0, ocr TEXT DEFAULT '', PRIMARY KEY (uid, bot))",
            "CREATE TABLE IF NOT EXISTS agent_forged_tools (name TEXT PRIMARY KEY, title_fa TEXT DEFAULT '', description TEXT DEFAULT '', params_hint TEXT DEFAULT '', triggers TEXT DEFAULT '', code TEXT, created_by BIGINT DEFAULT 0, uses BIGINT DEFAULT 0, created_at DOUBLE PRECISION DEFAULT 0, updated_at DOUBLE PRECISION DEFAULT 0)",
        ];
        for s in stmts {
            let _ = self.pg_exec(s, vec![]).await;
        }
        let _ = self
            .d1_query(
                "CREATE TABLE IF NOT EXISTS cluster_leader (id INTEGER PRIMARY KEY, leader_id TEXT, last_heartbeat REAL)",
                vec![],
            )
            .await;
        let _ = self
            .d1_query(
                "CREATE TABLE IF NOT EXISTS d1_backup_blobs (tbl TEXT PRIMARY KEY, payload TEXT, updated_at INTEGER)",
                vec![],
            )
            .await;
    }

    /// 8-table boot pull from Neon/PG with Cloudflare D1 fallback for `cfg`.
    /// Bot 2 pulls `cfg` only to preserve strict read-only isolation.
    pub async fn pull_all_from_neon(&self, store: &Store) -> bool {
        let mut ok_any = false;
        let cfg_rows = match self.pg_exec("SELECT k, v FROM cfg", vec![]).await {
            Some(rows) => Some(rows),
            None => self.d1_query("SELECT k, v FROM cfg", vec![]).await,
        };
        if let Some(rows) = cfg_rows {
            ok_any = true;
            for r in rows {
                let k = r.get("k").and_then(|v| v.as_str()).unwrap_or("");
                let v = r.get("v").and_then(|v| {
                    if v.is_null() {
                        None
                    } else {
                        Some(
                            v.as_str()
                                .map(|s| s.to_string())
                                .unwrap_or_else(|| v.to_string()),
                        )
                    }
                });
                if !k.is_empty() {
                    if let Some(val) = v {
                        store.set_cfg_local_only(k, &val);
                    }
                }
            }
        }
        if self.cfg.is_bot2 {
            return ok_any;
        }
        if let Some(rows) = self
            .pg_exec(
                "SELECT id, u, s, b, last_spin, selected_ai_model FROM users",
                vec![],
            )
            .await
        {
            ok_any = true;
            for r in rows {
                if let Some(id) = r.get("id").and_then(|v| v.as_i64()) {
                    let u = r.get("u").and_then(|v| v.as_str()).unwrap_or("");
                    let s = r.get("s").and_then(|v| v.as_i64()).unwrap_or(0);
                    let b = r.get("b").and_then(|v| v.as_i64()).unwrap_or(0);
                    let ls = r.get("last_spin").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let m = r
                        .get("selected_ai_model")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    store.upsert_user_from_cloud(id, u, s, b, ls, m);
                }
            }
        }
        if let Some(rows) = self
            .pg_exec(
                "SELECT chat_id, title, username, owner_id, is_active, is_banned, ai_group_enabled, last_active FROM group_settings",
                vec![],
            )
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
        if let Some(rows) = self
            .pg_exec("SELECT user_id, reason, banned_by FROM ghost_banned_users", vec![])
            .await
        {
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
        if let Some(rows) = self
            .pg_exec("SELECT user_id, state, data FROM user_state", vec![])
            .await
        {
            for r in rows {
                if let Some(uid) = r.get("user_id").and_then(|v| v.as_i64()) {
                    let st = r.get("state").and_then(|v| v.as_str()).unwrap_or("");
                    let dt = r.get("data").and_then(|v| v.as_str()).unwrap_or("");
                    if !st.is_empty() {
                        store.set_state(uid, Some(st), dt);
                    }
                }
            }
        }
        if let Some(rows) = self
            .pg_exec(
                "SELECT id, user_id, chat_id, note, due_ts, sent, created_at FROM user_reminders WHERE sent = 0",
                vec![],
            )
            .await
        {
            for r in rows {
                if let Some(id) = r.get("id").and_then(|v| v.as_i64()) {
                    store.upsert_reminder_from_cloud(
                        id,
                        r.get("user_id").and_then(|v| v.as_i64()).unwrap_or(0),
                        r.get("chat_id").and_then(|v| v.as_i64()).unwrap_or(0),
                        r.get("note").and_then(|v| v.as_str()).unwrap_or(""),
                        r.get("due_ts").and_then(|v| v.as_f64()).unwrap_or(0.0),
                        r.get("sent").and_then(|v| v.as_i64()).unwrap_or(0),
                        r.get("created_at").and_then(|v| v.as_str()).unwrap_or(""),
                    );
                }
            }
        }
        if let Some(rows) = self
            .pg_exec(
                "SELECT id, user_id, chat_id, sym, direction, target_val, unit, created_at, active FROM price_alerts WHERE active = 1",
                vec![],
            )
            .await
        {
            for r in rows {
                if let Some(id) = r.get("id").and_then(|v| v.as_i64()) {
                    store.upsert_price_alert_from_cloud(
                        id,
                        r.get("user_id").and_then(|v| v.as_i64()).unwrap_or(0),
                        r.get("chat_id").and_then(|v| v.as_i64()).unwrap_or(0),
                        r.get("sym").and_then(|v| v.as_str()).unwrap_or(""),
                        r.get("direction").and_then(|v| v.as_str()).unwrap_or(""),
                        r.get("target_val").and_then(|v| v.as_f64()).unwrap_or(0.0),
                        r.get("unit").and_then(|v| v.as_str()).unwrap_or("IRT"),
                        r.get("created_at").and_then(|v| v.as_i64()).unwrap_or(0),
                        r.get("active").and_then(|v| v.as_i64()).unwrap_or(1),
                    );
                }
            }
        }
        if let Some(rows) = self
            .pg_exec(
                "SELECT uid, bot, fid, kind, emoji, pack, ctx, seen, uses, ocr FROM stolen_media",
                vec![],
            )
            .await
        {
            for r in rows {
                let uid = r.get("uid").and_then(|v| v.as_str()).unwrap_or("");
                let bot = r.get("bot").and_then(|v| v.as_str()).unwrap_or("");
                if !uid.is_empty() && !bot.is_empty() {
                    store.upsert_stolen_media_from_cloud(
                        uid,
                        bot,
                        r.get("fid").and_then(|v| v.as_str()).unwrap_or(""),
                        r.get("kind").and_then(|v| v.as_str()).unwrap_or(""),
                        r.get("emoji").and_then(|v| v.as_str()).unwrap_or(""),
                        r.get("pack").and_then(|v| v.as_str()).unwrap_or(""),
                        r.get("ctx").and_then(|v| v.as_str()).unwrap_or(""),
                        r.get("seen").and_then(|v| v.as_f64()).unwrap_or(0.0),
                        r.get("uses").and_then(|v| v.as_i64()).unwrap_or(0),
                        r.get("ocr").and_then(|v| v.as_str()).unwrap_or(""),
                    );
                }
            }
        }
        store.reload_caches();
        ok_any
    }

    fn should_sync_table(&self, table: &str, hash: u64) -> bool {
        if let Ok(g) = self.sync_hashes.lock() {
            if g.get(table) == Some(&hash) {
                return false;
            }
        }
        true
    }

    fn record_synced_table(&self, table: &str, hash: u64) {
        if let Ok(mut g) = self.sync_hashes.lock() {
            g.insert(table.to_string(), hash);
        }
    }

    /// 11-table hash-skip batched sync from local SQLite to Neon/PG (Bot 1 only).
    pub async fn sync_local_to_neon(&self, store: &Store) -> (usize, usize) {
        if self.cfg.is_bot2 {
            return (0, 0);
        }
        let mut u_ok = 0usize;
        let mut c_ok = 0usize;

        // 1. users
        let users = store.export_users_for_sync();
        let u_hash = digest_of(&serde_json::to_string(&users).unwrap_or_default());
        if self.should_sync_table("users", u_hash) {
            let mut all_ok = true;
            for chunk in users.chunks(SYNC_BATCH_SIZE) {
                for (id, u, s, b, ls, m) in chunk {
                    if self
                        .pg_exec(
                            "INSERT INTO users (id, u, s, b, last_spin, selected_ai_model) VALUES ($1,$2,$3,$4,$5,$6) \
                             ON CONFLICT(id) DO UPDATE SET u=EXCLUDED.u, s=EXCLUDED.s, b=EXCLUDED.b, last_spin=EXCLUDED.last_spin, selected_ai_model=EXCLUDED.selected_ai_model",
                            vec![json!(id), json!(u), json!(s), json!(b), json!(ls), json!(m)],
                        )
                        .await
                        .is_some()
                    {
                        u_ok += 1;
                    } else {
                        all_ok = false;
                    }
                }
            }
            if all_ok {
                self.record_synced_table("users", u_hash);
            }
        }

        // 2. cfg
        let cfgs = store.export_cfg_for_sync();
        let c_hash = digest_of(&cfgs);
        if self.should_sync_table("cfg", c_hash) {
            let mut all_ok = true;
            for chunk in cfgs.chunks(SYNC_BATCH_SIZE) {
                for (k, v) in chunk {
                    if self
                        .pg_exec(
                            "INSERT INTO cfg (k, v) VALUES ($1,$2) ON CONFLICT(k) DO UPDATE SET v=EXCLUDED.v",
                            vec![json!(k), json!(v)],
                        )
                        .await
                        .is_some()
                    {
                        c_ok += 1;
                    } else {
                        all_ok = false;
                    }
                }
            }
            if all_ok {
                self.record_synced_table("cfg", c_hash);
            }
        }

        // 3. group_settings (meta)
        let groups = store.export_group_meta_for_sync();
        let g_hash = digest_of(&serde_json::to_string(&groups).unwrap_or_default());
        if self.should_sync_table("group_settings", g_hash) {
            let mut all_ok = true;
            for chunk in groups.chunks(SYNC_BATCH_SIZE) {
                for (cid, title, uname, oid, act, ban, aig, la) in chunk {
                    if self
                        .pg_exec(
                            "INSERT INTO group_settings (chat_id, title, username, owner_id, is_active, is_banned, ai_group_enabled, last_active) \
                             VALUES ($1,$2,$3,$4,$5,$6,$7,$8) \
                             ON CONFLICT(chat_id) DO UPDATE SET title=EXCLUDED.title, username=EXCLUDED.username, owner_id=EXCLUDED.owner_id, \
                             is_active=EXCLUDED.is_active, is_banned=EXCLUDED.is_banned, ai_group_enabled=EXCLUDED.ai_group_enabled, last_active=EXCLUDED.last_active",
                            vec![json!(cid), json!(title), json!(uname), json!(oid), json!(act), json!(ban), json!(aig), json!(la)],
                        )
                        .await
                        .is_none()
                    {
                        all_ok = false;
                    }
                }
            }
            if all_ok {
                self.record_synced_table("group_settings", g_hash);
            }
        }

        // 4. ghost_banned_users
        let gbans = store.export_ghost_bans_for_sync();
        let gb_hash = digest_of(&gbans);
        if self.should_sync_table("ghost_banned_users", gb_hash) {
            let mut all_ok = true;
            for chunk in gbans.chunks(SYNC_BATCH_SIZE) {
                for (uid, reason, bat, bby) in chunk {
                    if self
                        .pg_exec(
                            "INSERT INTO ghost_banned_users (user_id, reason, banned_at, banned_by) VALUES ($1,$2,$3,$4) \
                             ON CONFLICT(user_id) DO UPDATE SET reason=EXCLUDED.reason, banned_at=EXCLUDED.banned_at, banned_by=EXCLUDED.banned_by",
                            vec![json!(uid), json!(reason), json!(bat), json!(bby)],
                        )
                        .await
                        .is_none()
                    {
                        all_ok = false;
                    }
                }
            }
            if all_ok {
                self.record_synced_table("ghost_banned_users", gb_hash);
            }
        }

        // 5. user_state
        let states = store.export_user_states_for_sync();
        let st_hash = digest_of(&states);
        if self.should_sync_table("user_state", st_hash) {
            let mut all_ok = true;
            for chunk in states.chunks(SYNC_BATCH_SIZE) {
                for (uid, st, dt) in chunk {
                    if self
                        .pg_exec(
                            "INSERT INTO user_state (user_id, state, data) VALUES ($1,$2,$3) \
                             ON CONFLICT(user_id) DO UPDATE SET state=EXCLUDED.state, data=EXCLUDED.data",
                            vec![json!(uid), json!(st), json!(dt)],
                        )
                        .await
                        .is_none()
                    {
                        all_ok = false;
                    }
                }
            }
            if all_ok {
                self.record_synced_table("user_state", st_hash);
            }
        }

        // 6. user_reminders
        let rems = store.export_reminders_for_sync();
        let rm_hash = digest_of(&serde_json::to_string(&rems).unwrap_or_default());
        if self.should_sync_table("user_reminders", rm_hash) {
            let mut all_ok = true;
            for chunk in rems.chunks(SYNC_BATCH_SIZE) {
                for (id, uid, cid, note, due, sent, cat) in chunk {
                    if self
                        .pg_exec(
                            "INSERT INTO user_reminders (id, user_id, chat_id, note, due_ts, sent, created_at) \
                             VALUES ($1,$2,$3,$4,$5,$6,$7) \
                             ON CONFLICT(id) DO UPDATE SET note=EXCLUDED.note, due_ts=EXCLUDED.due_ts, sent=EXCLUDED.sent",
                            vec![json!(id), json!(uid), json!(cid), json!(note), json!(due), json!(sent), json!(cat)],
                        )
                        .await
                        .is_none()
                    {
                        all_ok = false;
                    }
                }
            }
            if all_ok {
                self.record_synced_table("user_reminders", rm_hash);
            }
        }

        // 7. price_alerts
        let alerts = store.export_price_alerts_for_sync();
        let al_hash = digest_of(&serde_json::to_string(&alerts).unwrap_or_default());
        if self.should_sync_table("price_alerts", al_hash) {
            let mut all_ok = true;
            for chunk in alerts.chunks(SYNC_BATCH_SIZE) {
                for (id, uid, cid, sym, dir, tval, unit, cat, act) in chunk {
                    if self
                        .pg_exec(
                            "INSERT INTO price_alerts (id, user_id, chat_id, sym, direction, target_val, unit, created_at, active) \
                             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9) \
                             ON CONFLICT(id) DO UPDATE SET active=EXCLUDED.active, target_val=EXCLUDED.target_val",
                            vec![json!(id), json!(uid), json!(cid), json!(sym), json!(dir), json!(tval), json!(unit), json!(cat), json!(act)],
                        )
                        .await
                        .is_none()
                    {
                        all_ok = false;
                    }
                }
            }
            if all_ok {
                self.record_synced_table("price_alerts", al_hash);
            }
        }

        // 8. ai_permanent_memory
        let perms = store.export_permanent_memory_for_sync();
        let pm_hash = digest_of(&serde_json::to_string(&perms).unwrap_or_default());
        if self.should_sync_table("ai_permanent_memory", pm_hash) {
            let mut all_ok = true;
            for chunk in perms.chunks(SYNC_BATCH_SIZE) {
                for (id, scope, cid, uid, cat, fact, imp, ts) in chunk {
                    if self
                        .pg_exec(
                            "INSERT INTO ai_permanent_memory (id, scope, chat_id, user_id, category, key_fact, importance, created_at) \
                             VALUES ($1,$2,$3,$4,$5,$6,$7,$8) \
                             ON CONFLICT(id) DO UPDATE SET scope=EXCLUDED.scope, chat_id=EXCLUDED.chat_id, key_fact=EXCLUDED.key_fact, importance=EXCLUDED.importance",
                            vec![json!(id), json!(scope), json!(cid), json!(uid), json!(cat), json!(fact), json!(imp), json!(ts)],
                        )
                        .await
                        .is_none()
                    {
                        all_ok = false;
                    }
                }
            }
            if all_ok {
                self.record_synced_table("ai_permanent_memory", pm_hash);
            }
        }

        // 9. ai_group_rules
        let rules = store.export_ai_group_rules_for_sync();
        let rl_hash = digest_of(&rules);
        if self.should_sync_table("ai_group_rules", rl_hash) {
            let mut all_ok = true;
            for chunk in rules.chunks(SYNC_BATCH_SIZE) {
                for (cid, rtxt, sby, uat) in chunk {
                    if self
                        .pg_exec(
                            "INSERT INTO ai_group_rules (chat_id, rules, set_by, updated_at) VALUES ($1,$2,$3,$4) \
                             ON CONFLICT(chat_id) DO UPDATE SET rules=EXCLUDED.rules, set_by=EXCLUDED.set_by, updated_at=EXCLUDED.updated_at",
                            vec![json!(cid), json!(rtxt), json!(sby), json!(uat)],
                        )
                        .await
                        .is_none()
                    {
                        all_ok = false;
                    }
                }
            }
            if all_ok {
                self.record_synced_table("ai_group_rules", rl_hash);
            }
        }

        // 10. stolen_media
        let sm = store.export_stolen_media_for_sync();
        let sm_hash = digest_of(&serde_json::to_string(&sm).unwrap_or_default());
        if self.should_sync_table("stolen_media", sm_hash) {
            let mut all_ok = true;
            for chunk in sm.chunks(SYNC_BATCH_SIZE) {
                for (uid, bot, fid, kind, emoji, pack, ctx, seen, uses, ocr) in chunk {
                    if self
                        .pg_exec(
                            "INSERT INTO stolen_media (uid, bot, fid, kind, emoji, pack, ctx, seen, uses, ocr) \
                             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) \
                             ON CONFLICT(uid, bot) DO UPDATE SET fid=EXCLUDED.fid, emoji=EXCLUDED.emoji, pack=EXCLUDED.pack, \
                             ctx=EXCLUDED.ctx, seen=EXCLUDED.seen, uses=EXCLUDED.uses, ocr=EXCLUDED.ocr",
                            vec![json!(uid), json!(bot), json!(fid), json!(kind), json!(emoji), json!(pack), json!(ctx), json!(seen), json!(uses), json!(ocr)],
                        )
                        .await
                        .is_none()
                    {
                        all_ok = false;
                    }
                }
            }
            if all_ok {
                self.record_synced_table("stolen_media", sm_hash);
            }
        }

        // 11. agent_forged_tools
        let forged = store.list_forged_tools();
        let fg_hash = digest_str(
            &forged
                .iter()
                .map(|t| format!("{}:{}:{}", t.name, t.uses, t.updated_at))
                .collect::<Vec<_>>()
                .join("|"),
        );
        if self.should_sync_table("agent_forged_tools", fg_hash) {
            let mut all_ok = true;
            for chunk in forged.chunks(SYNC_BATCH_SIZE) {
                for t in chunk {
                    if self
                        .pg_exec(
                            "INSERT INTO agent_forged_tools (name, title_fa, description, params_hint, triggers, code, created_by, uses, created_at, updated_at) \
                             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) \
                             ON CONFLICT(name) DO UPDATE SET title_fa=EXCLUDED.title_fa, description=EXCLUDED.description, params_hint=EXCLUDED.params_hint, \
                             triggers=EXCLUDED.triggers, code=EXCLUDED.code, uses=EXCLUDED.uses, updated_at=EXCLUDED.updated_at",
                            vec![
                                json!(t.name),
                                json!(t.title_fa),
                                json!(t.description),
                                json!(t.params_hint),
                                json!(t.triggers),
                                json!(t.code),
                                json!(t.created_by),
                                json!(t.uses),
                                json!(t.created_at),
                                json!(t.updated_at),
                            ],
                        )
                        .await
                        .is_none()
                    {
                        all_ok = false;
                    }
                }
            }
            if all_ok {
                self.record_synced_table("agent_forged_tools", fg_hash);
            }
        }

        if u_ok > 0 || c_ok > 0 {
            store.set_cfg("last_neon_sync_time", &(now_secs() as i64).to_string());
        }
        (u_ok, c_ok)
    }

    /// Probes mirror health after `MDB_FAIL_THRESHOLD` consecutive failures (or dead DNS)
    /// and fails over to the healthiest mirror with the most users, persisting `db_active.json`.
    pub async fn mdb_health_check_and_failover(&self) -> Option<usize> {
        let urls = self.cfg.all_db_urls();
        if urls.len() < 2 {
            return None;
        }
        let cur_idx = self.active_db_idx.lock().map(|g| *g).unwrap_or(0) % urls.len();
        let cur_fails = self
            .mirror_failures
            .lock()
            .ok()
            .and_then(|g| g.get(cur_idx).copied())
            .unwrap_or(0);
        if cur_fails < MDB_FAIL_THRESHOLD {
            return None;
        }

        let mut best: Option<(usize, i64)> = None;
        for (idx, dsn) in urls.iter().enumerate() {
            let Ok(parsed) = Url::parse(dsn) else { continue };
            let Some(host) = parsed.host_str() else { continue };
            let rows = if host.to_ascii_lowercase().ends_with(".neon.tech") {
                let ep = format!("https://{}/sql", host);
                self.neon_http_post(&ep, dsn, "SELECT COUNT(*) AS cnt FROM users", &[])
                    .await
                    .ok()
            } else {
                self.pg_tcp_exec(dsn, "SELECT COUNT(*) AS cnt FROM users", &[])
                    .await
                    .ok()
            };
            if let Some(r) = rows {
                let cnt = r
                    .first()
                    .and_then(|row| row.get("cnt"))
                    .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
                    .unwrap_or(0);
                self.reset_mirror_failure(idx);
                if best.is_none_or(|(_, bcnt)| cnt > bcnt) {
                    best = Some((idx, cnt));
                }
            }
        }
        if let Some((best_idx, _)) = best {
            if let Ok(mut g) = self.active_db_idx.lock() {
                *g = best_idx;
            }
            let _ = write_active_db_idx(&self.active_file_path, best_idx);
            return Some(best_idx);
        }
        None
    }

    /// 6h keepalive ping (`SELECT 1`) across all configured database mirrors.
    pub async fn mdb_keepalive_all(&self) {
        for (idx, dsn) in self.cfg.all_db_urls().iter().enumerate() {
            let Ok(parsed) = Url::parse(dsn) else { continue };
            let Some(host) = parsed.host_str() else { continue };
            let ok = if host.to_ascii_lowercase().ends_with(".neon.tech") {
                let ep = format!("https://{}/sql", host);
                self.neon_http_post(&ep, dsn, "SELECT 1", &[]).await.is_ok()
            } else {
                self.pg_tcp_exec(dsn, "SELECT 1", &[]).await.is_ok()
            };
            if ok {
                self.reset_mirror_failure(idx);
            } else {
                self.bump_mirror_failure(idx);
            }
        }
    }

    /// Union-merges `users` and `cfg` from every reachable mirror into local SQLite.
    pub async fn mdb_restore_union(&self, store: &Store) -> usize {
        if self.cfg.is_bot2 {
            return 0;
        }
        let mut merged = 0usize;
        for dsn in self.cfg.all_db_urls() {
            let Ok(parsed) = Url::parse(&dsn) else { continue };
            let Some(host) = parsed.host_str() else { continue };
            let u_rows = if host.to_ascii_lowercase().ends_with(".neon.tech") {
                let ep = format!("https://{}/sql", host);
                self.neon_http_post(
                    &ep,
                    &dsn,
                    "SELECT id, u, s, b, last_spin, selected_ai_model FROM users",
                    &[],
                )
                .await
                .ok()
            } else {
                self.pg_tcp_exec(
                    &dsn,
                    "SELECT id, u, s, b, last_spin, selected_ai_model FROM users",
                    &[],
                )
                .await
                .ok()
            };
            if let Some(rows) = u_rows {
                for r in rows {
                    if let Some(id) = r.get("id").and_then(|v| v.as_i64()) {
                        store.upsert_user_from_cloud(
                            id,
                            r.get("u").and_then(|v| v.as_str()).unwrap_or(""),
                            r.get("s").and_then(|v| v.as_i64()).unwrap_or(0),
                            r.get("b").and_then(|v| v.as_i64()).unwrap_or(0),
                            r.get("last_spin").and_then(|v| v.as_f64()).unwrap_or(0.0),
                            r.get("selected_ai_model")
                                .and_then(|v| v.as_str())
                                .unwrap_or(""),
                        );
                        merged += 1;
                    }
                }
            }
            let c_rows = if host.to_ascii_lowercase().ends_with(".neon.tech") {
                let ep = format!("https://{}/sql", host);
                self.neon_http_post(&ep, &dsn, "SELECT k, v FROM cfg", &[])
                    .await
                    .ok()
            } else {
                self.pg_tcp_exec(&dsn, "SELECT k, v FROM cfg", &[])
                    .await
                    .ok()
            };
            if let Some(rows) = c_rows {
                for r in rows {
                    let k = r.get("k").and_then(|v| v.as_str()).unwrap_or("");
                    let v = r.get("v").and_then(|v| v.as_str()).unwrap_or("");
                    if !k.is_empty() {
                        store.set_cfg_local_only(k, v);
                    }
                }
            }
        }
        store.reload_caches();
        merged
    }

    /// Pushes a JSON snapshot of `D1BK_TABLES` into Cloudflare D1 `d1_backup_blobs`.
    pub async fn d1bk_backup(&self, store: &Store) -> Result<usize> {
        if self.cfg.is_bot2 {
            return Err(anyhow!("Bot 2 cannot write D1 backups"));
        }
        let mut total_rows = 0usize;
        let ts = now_secs() as i64;
        for tbl in D1BK_TABLES {
            let rows = store.export_table_rows_json(tbl);
            total_rows += rows.len();
            let payload = serde_json::to_string(&rows)?;
            let res = self
                .d1_query(
                    "INSERT INTO d1_backup_blobs (tbl, payload, updated_at) VALUES (?1, ?2, ?3) \
                     ON CONFLICT(tbl) DO UPDATE SET payload = excluded.payload, updated_at = excluded.updated_at",
                    vec![json!(tbl), json!(payload), json!(ts)],
                )
                .await;
            if res.is_none() {
                return Err(anyhow!("D1 backup write failed for table {}", tbl));
            }
        }
        store.set_cfg("last_d1_backup_time", &ts.to_string());
        Ok(total_rows)
    }

    /// Creates a pre-restore SQLite backup in `backups/pre_restore_<ts>.db` and retains only the 5 newest.
    fn snapshot_before_restore(&self, store: &Store) -> Result<()> {
        if !store.db_path.exists() {
            return Ok(());
        }
        let bk_dir = store
            .db_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.join("backups"))
            .unwrap_or_else(|| PathBuf::from("backups"));
        std::fs::create_dir_all(&bk_dir)?;
        let dst = bk_dir.join(format!("pre_restore_{}.db", now_secs() as i64));
        let _ = std::fs::copy(&store.db_path, &dst)?;
        let mut files: Vec<_> = std::fs::read_dir(&bk_dir)?
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("pre_restore_")
            })
            .collect();
        files.sort_by_key(|e| e.file_name());
        while files.len() > 5 {
            let oldest = files.remove(0);
            let _ = std::fs::remove_file(oldest.path());
        }
        Ok(())
    }

    /// Restores scoped tables (`all`/`users`/`cfg`/`mem`) from D1 `d1_backup_blobs`.
    pub async fn d1bk_restore(&self, store: &Store, scope: &str) -> Result<usize> {
        if self.cfg.is_bot2 {
            return Err(anyhow!("Bot 2 cannot restore D1 backups"));
        }
        let tables: Vec<&str> = match scope.trim().to_ascii_lowercase().as_str() {
            "all" | "" => D1BK_TABLES.to_vec(),
            "users" => vec!["users"],
            "cfg" => vec!["cfg"],
            "mem" => vec!["ai_permanent_memory", "ai_group_rules"],
            other => return Err(anyhow!("unknown restore scope: {}", other)),
        };
        self.snapshot_before_restore(store)?;
        let mut restored = 0usize;
        for tbl in tables {
            let rows = self
                .d1_query(
                    "SELECT payload FROM d1_backup_blobs WHERE tbl = ?1",
                    vec![json!(tbl)],
                )
                .await
                .ok_or_else(|| anyhow!("D1 restore query failed for {}", tbl))?;
            let Some(payload) = rows
                .first()
                .and_then(|r| r.get("payload"))
                .and_then(|v| v.as_str())
            else {
                continue;
            };
            let arr: Vec<Value> = serde_json::from_str(payload)?;
            for item in arr {
                match tbl {
                    "cfg" => {
                        if let (Some(k), Some(v)) = (
                            item.get("k").and_then(|x| x.as_str()),
                            item.get("v").and_then(|x| x.as_str()),
                        ) {
                            store.set_cfg_local_only(k, v);
                            restored += 1;
                        }
                    }
                    "users" => {
                        if let Some(id) = item.get("id").and_then(|x| x.as_i64()) {
                            store.upsert_user_from_cloud(
                                id,
                                item.get("u").and_then(|x| x.as_str()).unwrap_or(""),
                                item.get("s").and_then(|x| x.as_i64()).unwrap_or(0),
                                item.get("b").and_then(|x| x.as_i64()).unwrap_or(0),
                                item.get("last_spin").and_then(|x| x.as_f64()).unwrap_or(0.0),
                                item.get("selected_ai_model")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or(""),
                            );
                            restored += 1;
                        }
                    }
                    "group_settings" => {
                        if let Some(cid) = item.get("chat_id").and_then(|x| x.as_i64()) {
                            store.upsert_group_meta_only(
                                cid,
                                item.get("title").and_then(|x| x.as_str()).unwrap_or(""),
                                item.get("username").and_then(|x| x.as_str()).unwrap_or(""),
                                item.get("owner_id").and_then(|x| x.as_i64()).unwrap_or(0),
                                item.get("is_active").and_then(|x| x.as_i64()).unwrap_or(0),
                                item.get("is_banned").and_then(|x| x.as_i64()).unwrap_or(0),
                                item.get("ai_group_enabled")
                                    .and_then(|x| x.as_i64())
                                    .unwrap_or(1),
                                item.get("last_active").and_then(|x| x.as_f64()).unwrap_or(0.0),
                            );
                            restored += 1;
                        }
                    }
                    "ghost_banned_users" => {
                        if let Some(uid) = item.get("user_id").and_then(|x| x.as_i64()) {
                            store.ghost_ban_permanent(
                                uid,
                                item.get("reason").and_then(|x| x.as_str()).unwrap_or("d1"),
                                item.get("banned_by").and_then(|x| x.as_i64()).unwrap_or(0),
                                self.cfg.owner_id,
                            );
                            restored += 1;
                        }
                    }
                    "ai_permanent_memory" => {
                        if let (Some(uid), Some(fact)) = (
                            item.get("user_id").and_then(|x| x.as_i64()),
                            item.get("key_fact").and_then(|x| x.as_str()),
                        ) {
                            let scope = item.get("scope").and_then(|x| x.as_str()).unwrap_or("user");
                            let norm_scope = if scope == "group" { "user" } else { scope };
                            let cat = item.get("category").and_then(|x| x.as_str()).unwrap_or("");
                            let imp = item.get("importance").and_then(|x| x.as_i64()).unwrap_or(1);
                            if store
                                .save_permanent_memory(uid, norm_scope, cat, fact, imp)
                                .unwrap_or(false)
                            {
                                restored += 1;
                            }
                        }
                    }
                    "ai_group_rules" => {
                        if let (Some(cid), Some(rules)) = (
                            item.get("chat_id").and_then(|x| x.as_i64()),
                            item.get("rules").and_then(|x| x.as_str()),
                        ) {
                            let sby = item.get("set_by").and_then(|x| x.as_i64()).unwrap_or(0);
                            if store.set_ai_group_rules(cid, rules, sby).is_ok() {
                                restored += 1;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        store.reload_caches();
        Ok(restored)
    }

    /// Exports `D1BK_TABLES` as secret-scrubbed JSON compressed with gzip (`flate2`).
    pub fn d1bk_export_gzip(&self, store: &Store) -> Result<Vec<u8>> {
        let mut root = serde_json::Map::new();
        for tbl in D1BK_TABLES {
            let mut rows = store.export_table_rows_json(tbl);
            for r in &mut rows {
                scrub_json_value(r);
            }
            root.insert((*tbl).to_string(), Value::Array(rows));
        }
        let doc = json!({
            "exported_at": now_secs() as i64,
            "version": "10.0.0-rust",
            "tables": Value::Object(root),
        });
        let raw = serde_json::to_vec(&doc)?;
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&raw)?;
        Ok(enc.finish()?)
    }

    /// Atomic CAS cluster leader lease election & renewal with Neon/PG → D1 fallback,
    /// Bot 2 `id = 2` mirror fix (NEVER hardcoded `1`), `force_leader`, and `2 * TTL` grace.
    pub async fn acquire_or_renew_leader_atomic(&self) -> LeaderLeaseResult {
        let now = now_secs();
        let lid = self.cfg.cluster_leader_row_id();
        let ttl = self.cfg.leader_lease_ttl.max(10.0);
        let cutoff = now - ttl;
        let grace = 2.0 * ttl;
        let me = &self.cfg.host_instance_id;

        let pg_sql = if self.cfg.force_leader {
            "INSERT INTO cluster_leader (id, leader_id, last_heartbeat) VALUES ($1, $2, $3) \
             ON CONFLICT (id) DO UPDATE SET leader_id = EXCLUDED.leader_id, last_heartbeat = EXCLUDED.last_heartbeat \
             RETURNING leader_id, last_heartbeat"
        } else {
            "INSERT INTO cluster_leader (id, leader_id, last_heartbeat) VALUES ($1, $2, $3) \
             ON CONFLICT (id) DO UPDATE SET leader_id = EXCLUDED.leader_id, last_heartbeat = EXCLUDED.last_heartbeat \
             WHERE cluster_leader.leader_id = EXCLUDED.leader_id OR cluster_leader.last_heartbeat < $4 \
             RETURNING leader_id, last_heartbeat"
        };
        let pg_params = if self.cfg.force_leader {
            vec![json!(lid), json!(me), json!(now)]
        } else {
            vec![json!(lid), json!(me), json!(now), json!(cutoff)]
        };

        let mut resolved: Option<LeaderLeaseResult> = None;

        // 1. Primary path: Neon/PG atomic CAS
        if !self.cfg.all_db_urls().is_empty() || !self.cfg.neon_http_url.trim().is_empty() {
            if let Some(rows) = self.pg_exec(pg_sql, pg_params).await {
                if let Some(row) = rows.first() {
                    let owner = row
                        .get("leader_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let won = owner == *me;
                    self.is_leader.store(won, Ordering::SeqCst);
                    // Mirror EXACT `lid` (1 for Bot 1, 2 for Bot 2) to D1!
                    if won {
                        let _ = self
                            .d1_query(
                                "INSERT INTO cluster_leader (id, leader_id, last_heartbeat) VALUES (?1, ?2, ?3) \
                                 ON CONFLICT(id) DO UPDATE SET leader_id = excluded.leader_id, last_heartbeat = excluded.last_heartbeat",
                                vec![json!(lid), json!(me), json!(now)],
                            )
                            .await;
                    }
                    resolved = Some(LeaderLeaseResult {
                        is_leader: won,
                        leader_id: owner,
                        backend: "postgres".to_string(),
                        renewed: won,
                    });
                } else {
                    // CAS WHERE predicate rejected us -> read current holder.
                    let cur_owner = self
                        .pg_exec(
                            "SELECT leader_id FROM cluster_leader WHERE id = $1",
                            vec![json!(lid)],
                        )
                        .await
                        .and_then(|v| {
                            v.first()
                                .and_then(|r| r.get("leader_id"))
                                .and_then(|x| x.as_str())
                                .map(|s| s.to_string())
                        })
                        .unwrap_or_default();
                    let won = cur_owner == *me;
                    self.is_leader.store(won, Ordering::SeqCst);
                    resolved = Some(LeaderLeaseResult {
                        is_leader: won,
                        leader_id: cur_owner,
                        backend: "postgres".to_string(),
                        renewed: false,
                    });
                }
            }
        }

        // 2. Fallback path: Cloudflare D1 atomic CAS
        if resolved.is_none()
            && !self.cfg.cf_account_id.is_empty()
            && !self.cfg.cf_api_token.is_empty()
            && !self.cfg.d1_db_id.is_empty()
        {
            let d1_cas_sql = if self.cfg.force_leader {
                "INSERT INTO cluster_leader (id, leader_id, last_heartbeat) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(id) DO UPDATE SET leader_id = excluded.leader_id, last_heartbeat = excluded.last_heartbeat"
            } else {
                "INSERT INTO cluster_leader (id, leader_id, last_heartbeat) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(id) DO UPDATE SET leader_id = excluded.leader_id, last_heartbeat = excluded.last_heartbeat \
                 WHERE leader_id = excluded.leader_id OR last_heartbeat < ?4"
            };
            let d1_params = if self.cfg.force_leader {
                vec![json!(lid), json!(me), json!(now)]
            } else {
                vec![json!(lid), json!(me), json!(now), json!(cutoff)]
            };
            if self.d1_query(d1_cas_sql, d1_params).await.is_some() {
                if let Some(rows) = self
                    .d1_query(
                        "SELECT leader_id FROM cluster_leader WHERE id = ?1",
                        vec![json!(lid)],
                    )
                    .await
                {
                    let owner = rows
                        .first()
                        .and_then(|r| r.get("leader_id"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let won = owner == *me;
                    self.is_leader.store(won, Ordering::SeqCst);
                    resolved = Some(LeaderLeaseResult {
                        is_leader: won,
                        leader_id: owner,
                        backend: "d1".to_string(),
                        renewed: won,
                    });
                }
            }
        }

        // 3. Offline grace handling (2 * TTL) when both Neon/PG & D1 are unreachable
        let result = match resolved {
            Some(r) => r,
            None => {
                let has_cloud = !self.cfg.all_db_urls().is_empty()
                    || !self.cfg.neon_http_url.trim().is_empty()
                    || !self.cfg.d1_db_id.is_empty();
                if !has_cloud {
                    self.is_leader.store(true, Ordering::SeqCst);
                    LeaderLeaseResult {
                        is_leader: true,
                        leader_id: me.clone(),
                        backend: "local".to_string(),
                        renewed: true,
                    }
                } else {
                    let prev_leader = self.am_i_leader();
                    let last_ok = self.last_cloud_ok();
                    let within_grace = last_ok > 0.0 && (now - last_ok) <= grace;
                    let keep = if prev_leader && within_grace {
                        true
                    } else if !prev_leader {
                        false
                    } else {
                        self.cfg.force_leader
                    };
                    self.is_leader.store(keep, Ordering::SeqCst);
                    LeaderLeaseResult {
                        is_leader: keep,
                        leader_id: if keep { me.clone() } else { String::new() },
                        backend: "grace".to_string(),
                        renewed: false,
                    }
                }
            }
        };

        if !self.cfg.is_bot2 {
            let _ = self
                .pg_exec(
                    "INSERT INTO cluster_nodes (node_id, node_name, last_heartbeat, is_leader, host_id, hostname, last_seen, ip, latency, started_at) \
                     VALUES ($1,$2,$3,$4,$5,$6,$7,'',0.0,$8) \
                     ON CONFLICT(node_id) DO UPDATE SET last_heartbeat=EXCLUDED.last_heartbeat, is_leader=EXCLUDED.is_leader, last_seen=EXCLUDED.last_seen",
                    vec![
                        json!(me),
                        json!(format!("Rust v10.0 ({})", me)),
                        json!(now as i64),
                        json!(if result.is_leader { 1 } else { 0 }),
                        json!(me),
                        json!(me),
                        json!(now),
                        json!(now),
                    ],
                )
                .await;
        }
        result
    }

    pub async fn heartbeat_and_election(&self) -> bool {
        self.acquire_or_renew_leader_atomic().await.is_leader
    }

    /// 1-click admin cluster switch: assigns active leader lease row `lid` to `new_leader`.
    pub async fn set_active_cluster_leader(&self, lid: i32, new_leader: &str) -> bool {
        let now = now_secs();
        let pg_ok = self
            .pg_exec(
                "INSERT INTO cluster_leader (id, leader_id, last_heartbeat) VALUES ($1, $2, $3) \
                 ON CONFLICT (id) DO UPDATE SET leader_id = EXCLUDED.leader_id, last_heartbeat = EXCLUDED.last_heartbeat",
                vec![json!(lid), json!(new_leader), json!(now)],
            )
            .await
            .is_some();
        let d1_ok = self
            .d1_query(
                "INSERT INTO cluster_leader (id, leader_id, last_heartbeat) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(id) DO UPDATE SET leader_id = excluded.leader_id, last_heartbeat = excluded.last_heartbeat",
                vec![json!(lid), json!(new_leader), json!(now)],
            )
            .await
            .is_some();
        if lid == self.cfg.cluster_leader_row_id() {
            self.is_leader
                .store(new_leader == self.cfg.host_instance_id, Ordering::SeqCst);
        }
        pg_ok || d1_ok
    }

    /// Releases leadership lease on BOTH Neon/PG and Cloudflare D1 on graceful shutdown.
    pub async fn release_leadership(&self) {
        let lid = self.cfg.cluster_leader_row_id();
        let me = self.cfg.host_instance_id.clone();
        let _ = self
            .pg_exec(
                "UPDATE cluster_leader SET last_heartbeat = 0 WHERE id = $1 AND leader_id = $2",
                vec![json!(lid), json!(me)],
            )
            .await;
        let _ = self
            .d1_query(
                "UPDATE cluster_leader SET last_heartbeat = 0 WHERE id = ?1 AND leader_id = ?2",
                vec![json!(lid), json!(me)],
            )
            .await;
        self.is_leader.store(false, Ordering::SeqCst);
    }

    pub async fn cluster_status_text(&self) -> String {
        let lid = self.cfg.cluster_leader_row_id();
        let ldr = self
            .pg_exec(
                "SELECT leader_id, last_heartbeat FROM cluster_leader WHERE id = $1",
                vec![json!(lid)],
            )
            .await;
        let nodes = self
            .pg_exec(
                "SELECT node_id, node_name, last_heartbeat, is_leader FROM cluster_nodes ORDER BY last_heartbeat DESC LIMIT 12",
                vec![],
            )
            .await
            .unwrap_or_default();
        let now = now_secs() as i64;
        let mut out = format!(
            "🌐 <b>وضعیت کلاستر و دیتابیس‌های ابری (Rust v10.0)</b>\n\n• نود جاری: <code>{}</code>\n• نقش: <b>{}</b>\n• تعداد آینه‌های دیتابیس: <b>{}</b>\n",
            self.cfg.host_instance_id,
            if self.am_i_leader() { "👑 لیدر فعال" } else { "💤 آماده به کار (Standby)" },
            self.cfg.all_db_urls().len()
        );
        if let Some(r) = ldr.and_then(|v| v.first().cloned()) {
            let l_id = r.get("leader_id").and_then(|v| v.as_str()).unwrap_or("?");
            let l_hb = r.get("last_heartbeat").and_then(|v| v.as_f64()).unwrap_or(0.0) as i64;
            out.push_str(&format!(
                "• لیدر ثبت‌شده: <code>{}</code> ({} ثانیه پیش)\n",
                l_id,
                (now - l_hb).max(0)
            ));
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
    use flate2::read::GzDecoder;
    use std::io::Read;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn test_bot2_write_guard_literal_and_parameterized() {
        assert!(!bot2_write_blocked(true, "SELECT * FROM users", &[]));
        assert!(bot2_write_blocked(
            true,
            "INSERT INTO users (id) VALUES ($1)",
            &[json!(1)]
        ));
        assert!(!bot2_write_blocked(
            true,
            "UPDATE cfg SET v=$1 WHERE k=$2",
            &[json!("v"), json!("bot2_pemoji")]
        ));
        assert!(bot2_write_blocked(
            true,
            "UPDATE cfg SET v=$1 WHERE k=$2",
            &[json!("v"), json!("status_ai")]
        ));
        // Literal id=2 allowed, id=1 blocked
        assert!(!bot2_write_blocked(
            true,
            "INSERT INTO cluster_leader (id, leader_id) VALUES (2, 'b2')",
            &[]
        ));
        assert!(bot2_write_blocked(
            true,
            "INSERT INTO cluster_leader (id, leader_id) VALUES (1, 'b1')",
            &[]
        ));
        // Parameterized $1=2 allowed, $1=1 blocked
        assert!(!bot2_write_blocked(
            true,
            "INSERT INTO cluster_leader (id, leader_id, last_heartbeat) VALUES ($1, $2, $3) ON CONFLICT (id) DO UPDATE SET leader_id=EXCLUDED.leader_id",
            &[json!(2), json!("node-b2"), json!(100.0), json!(40.0)]
        ));
        assert!(bot2_write_blocked(
            true,
            "INSERT INTO cluster_leader (id, leader_id, last_heartbeat) VALUES ($1, $2, $3)",
            &[json!(1), json!("node-b1"), json!(100.0)]
        ));
        assert!(!bot2_write_blocked(
            true,
            "UPDATE cluster_leader SET last_heartbeat = 0 WHERE id = ?1 AND leader_id = ?2",
            &[json!(2), json!("node-b2")]
        ));
        assert!(bot2_write_blocked(
            true,
            "UPDATE cluster_leader SET last_heartbeat = 0 WHERE id = ?1 AND leader_id = ?2",
            &[json!(1), json!("node-b1")]
        ));
        assert!(!bot2_write_blocked(
            false,
            "INSERT INTO users (id) VALUES ($1)",
            &[json!(1)]
        ));
    }

    #[test]
    fn test_db_active_json_roundtrip() {
        let dir = std::env::temp_dir().join(format!("amir_dbact_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("db_active.json");
        assert!(read_active_db_idx(&path).is_none());
        write_active_db_idx(&path, 2).unwrap();
        assert_eq!(read_active_db_idx(&path), Some(2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_d1bk_export_gzip_scrubs_secrets() {
        let store = Store::open_memory().unwrap();
        let fake_tok = format!("{}:{}", "1111111111", "AAFakeTestTokenForRedactionCheck00001");
        store.set_cfg("some_key", &format!("token={}", fake_tok));
        let cfg = Config {
            host_instance_id: "test".to_string(),
            ..Config::default()
        };
        let cloud = CloudDb::new(cfg);
        let gz = cloud.d1bk_export_gzip(&store).unwrap();
        let mut dec = GzDecoder::new(&gz[..]);
        let mut out = String::new();
        dec.read_to_string(&mut out).unwrap();
        assert!(out.contains("\"tables\""));
        assert!(!out.contains(&fake_tok));
    }

    async fn spawn_mock_cloud_server(
        neon_fail_500: bool,
    ) -> (String, String, Arc<Mutex<Vec<(String, Value)>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let recorded = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
        let rec_clone = recorded.clone();
        let leader_state: Arc<Mutex<HashMap<i64, (String, f64)>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let ls_clone = leader_state.clone();

        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let rec = rec_clone.clone();
                let ls = ls_clone.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 65536];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let first_line = req.lines().next().unwrap_or("");
                    let path = first_line.split_whitespace().nth(1).unwrap_or("/");
                    let body_str = req.split("\r\n\r\n").nth(1).unwrap_or("{}");
                    let body: Value = serde_json::from_str(body_str).unwrap_or(json!({}));
                    rec.lock().unwrap().push((path.to_string(), body.clone()));

                    if path == "/sql" {
                        if neon_fail_500 {
                            let resp = "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                            let _ = sock.write_all(resp.as_bytes()).await;
                            return;
                        }
                        let q = body.get("query").and_then(|v| v.as_str()).unwrap_or("");
                        let params = body
                            .get("params")
                            .and_then(|v| v.as_array())
                            .cloned()
                            .unwrap_or_default();
                        let mut rows = Vec::new();
                        if q.to_uppercase().contains("CLUSTER_LEADER") {
                            if q.to_uppercase().starts_with("INSERT") {
                                let id = params.first().and_then(|v| v.as_i64()).unwrap_or(1);
                                let owner = params
                                    .get(1)
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string();
                                let hb = params.get(2).and_then(|v| v.as_f64()).unwrap_or(0.0);
                                let mut map = ls.lock().unwrap();
                                let can_claim = match map.get(&id) {
                                    None => true,
                                    Some((cur_o, cur_hb)) => {
                                        cur_o == &owner
                                            || params
                                                .get(3)
                                                .and_then(|v| v.as_f64())
                                                .is_none_or(|cut| *cur_hb < cut)
                                    }
                                };
                                if can_claim {
                                    map.insert(id, (owner.clone(), hb));
                                    rows.push(json!({"leader_id": owner, "last_heartbeat": hb}));
                                }
                            } else if q.to_uppercase().starts_with("UPDATE") {
                                let id = params.first().and_then(|v| v.as_i64()).unwrap_or(1);
                                ls.lock().unwrap().remove(&id);
                            } else if q.to_uppercase().starts_with("SELECT") {
                                let id = params.first().and_then(|v| v.as_i64()).unwrap_or(1);
                                if let Some((o, hb)) = ls.lock().unwrap().get(&id) {
                                    rows.push(json!({"leader_id": o, "last_heartbeat": hb}));
                                }
                            }
                        }
                        let resp_body = serde_json::to_string(&json!({ "rows": rows })).unwrap();
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            resp_body.len(),
                            resp_body
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    } else if path.contains("/d1/database/") {
                        let sql = body.get("sql").and_then(|v| v.as_str()).unwrap_or("");
                        let params = body
                            .get("params")
                            .and_then(|v| v.as_array())
                            .cloned()
                            .unwrap_or_default();
                        let mut results = Vec::new();
                        if sql.to_uppercase().contains("CLUSTER_LEADER") {
                            if sql.to_uppercase().starts_with("INSERT") {
                                let id = params.first().and_then(|v| v.as_i64()).unwrap_or(1);
                                let owner = params
                                    .get(1)
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string();
                                let hb = params.get(2).and_then(|v| v.as_f64()).unwrap_or(0.0);
                                ls.lock().unwrap().insert(id, (owner, hb));
                            } else if sql.to_uppercase().starts_with("SELECT") {
                                let id = params.first().and_then(|v| v.as_i64()).unwrap_or(1);
                                if let Some((o, hb)) = ls.lock().unwrap().get(&id) {
                                    results.push(json!({"leader_id": o, "last_heartbeat": hb}));
                                }
                            } else if sql.to_uppercase().starts_with("UPDATE") {
                                let id = params.first().and_then(|v| v.as_i64()).unwrap_or(1);
                                ls.lock().unwrap().remove(&id);
                            }
                        }
                        let resp_body = serde_json::to_string(
                            &json!({ "success": true, "result": [{ "results": results }] }),
                        )
                        .unwrap();
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            resp_body.len(),
                            resp_body
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    }
                });
            }
        });

        (
            format!("http://{}/sql", addr),
            format!("http://{}", addr),
            recorded,
        )
    }

    #[tokio::test]
    async fn test_atomic_cas_lease_bot1_bot2_and_d1_mirror_and_release() {
        let (neon_url, d1_base, recorded) = spawn_mock_cloud_server(false).await;
        let cfg_b2 = Config {
            is_bot2: true,
            host_instance_id: "node-b2".to_string(),
            neon_http_url: neon_url.clone(),
            d1_api_base: d1_base.clone(),
            cf_account_id: "acc".to_string(),
            cf_api_token: "tok".to_string(),
            d1_db_id: "db1".to_string(),
            leader_lease_ttl: 30.0,
            ..Config::default()
        };
        let c2 = CloudDb::new(cfg_b2);
        assert!(!c2.am_i_leader(), "must start standby when cloud is configured");

        let res = c2.acquire_or_renew_leader_atomic().await;
        assert!(res.is_leader);
        assert_eq!(res.backend, "postgres");
        assert_eq!(res.leader_id, "node-b2");

        // Verify D1 mirror used id=2 (NOT hardcoded id=1!)
        let recs = recorded.lock().unwrap().clone();
        let d1_mirror = recs
            .iter()
            .find(|(p, b)| {
                p.contains("/d1/database/")
                    && b.get("sql")
                        .and_then(|s| s.as_str())
                        .is_some_and(|s| s.to_uppercase().contains("INSERT INTO CLUSTER_LEADER"))
            })
            .expect("expected D1 cluster_leader mirror");
        assert_eq!(
            d1_mirror.1.get("params").and_then(|a| a.as_array()).and_then(|a| a.first()),
            Some(&json!(2))
        );

        // Competing Bot 2 node must NOT steal active lease
        let cfg_b2_rival = Config {
            is_bot2: true,
            host_instance_id: "node-b2-rival".to_string(),
            neon_http_url: neon_url,
            d1_api_base: d1_base,
            cf_account_id: "acc".to_string(),
            cf_api_token: "tok".to_string(),
            d1_db_id: "db1".to_string(),
            leader_lease_ttl: 30.0,
            ..Config::default()
        };
        let rival = CloudDb::new(cfg_b2_rival);
        let rres = rival.acquire_or_renew_leader_atomic().await;
        assert!(!rres.is_leader);
        assert_eq!(rres.leader_id, "node-b2");

        // Release clears leadership on both Neon and D1
        c2.release_leadership().await;
        assert!(!c2.am_i_leader());
        let recs2 = recorded.lock().unwrap().clone();
        assert!(recs2.iter().any(|(p, b)| {
            p.contains("/d1/database/")
                && b.get("sql")
                    .and_then(|s| s.as_str())
                    .is_some_and(|s| s.to_uppercase().contains("UPDATE CLUSTER_LEADER"))
        }));
    }

    #[tokio::test]
    async fn test_atomic_cas_d1_fallback_when_neon_500() {
        let (neon_url, d1_base, _recorded) = spawn_mock_cloud_server(true).await;
        let cfg = Config {
            is_bot2: false,
            host_instance_id: "node-b1".to_string(),
            neon_http_url: neon_url,
            d1_api_base: d1_base,
            cf_account_id: "acc".to_string(),
            cf_api_token: "tok".to_string(),
            d1_db_id: "db1".to_string(),
            leader_lease_ttl: 30.0,
            ..Config::default()
        };
        let c1 = CloudDb::new(cfg);
        let res = c1.acquire_or_renew_leader_atomic().await;
        assert!(res.is_leader);
        assert_eq!(res.backend, "d1");
        assert_eq!(res.leader_id, "node-b1");
    }
}
