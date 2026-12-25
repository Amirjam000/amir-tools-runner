//! Thread-safe bundled SQLite (WAL mode) persistence layer matching the full
//! 50-table Python `host_bot_engine.py` schema (+ 2 cloud tables in `cloud_db.rs`
//! = 52 tables total), 23 indexes, idempotent startup migrations for both Python
//! and legacy Rust `bot.db` files, `DEFAULT_SYSTEM_CFG` auto-seeding (with
//! `core_decision_enabled = "off"`), async `_cfg_sync` channel hook, and strict
//! per-user AI memory isolation (Req A).

use anyhow::{anyhow, Result};
use rand::Rng;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub const CFG_CLEARED_SENTINEL: &str = "__CLEARED__";

/// Default system configuration keys auto-seeded via `INSERT OR IGNORE` on boot.
/// Note: `"ai_global_rules"` is intentionally NOT pre-seeded so unset lookups
/// return caller fallback / sentinel cleanly.
pub const DEFAULT_SYSTEM_CFG: &[(&str, &str)] = &[
    ("status_ai", "on"),
    ("status_bot", "on"),
    ("require_ch_approval", "on"),
    ("status_challenges", "on"),
    ("status_anon", "on"),
    ("status_ftol", "on"),
    ("def_image_model", "@cf/black-forest-labs/flux-1-schnell"),
    ("image_default_model", "agnes-image-2.5-flash"),
    ("def_voice", "fa-IR-DilaraNeural"),
    ("admin", "7243980602"),
    ("core_decision_enabled", "off"),
];

fn now_ts() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UserRec {
    pub id: i64,
    pub username: String,
    pub score: i64,
    pub banned: bool,
    pub last_spin: f64,
    pub ai_model: String,
    pub image_model: String,
    pub tts_voice: String,
    pub state: String,
    pub state_data: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiTurn {
    pub chat_id: i64,
    pub user_id: i64,
    pub sender_name: String,
    pub role: String,
    pub content: String,
    pub ts: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermanentMemoryRec {
    pub id: i64,
    pub scope: String,
    pub chat_id: i64,
    pub user_id: i64,
    pub category: String,
    pub fact: String,
    pub importance: i64,
    pub uses: i64,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupSettings {
    pub chat_id: i64,
    pub title: String,
    pub username: String,
    pub members_count: i64,
    pub owner_id: i64,
    pub is_active: bool,
    pub is_banned: bool,
    pub ai_group_enabled: bool,
    pub last_active: f64,
    pub lock_link: bool,
    pub lock_forward: bool,
    pub lock_id: bool,
    pub lock_sticker: bool,
    pub lock_gif: bool,
    pub lock_photo: bool,
    pub lock_video: bool,
    pub lock_voice: bool,
    pub lock_audio: bool,
    pub lock_file: bool,
    pub lock_video_note: bool,
    pub lock_tgservice: bool,
    pub lock_badwords: bool,
    pub lock_emoji: bool,
    pub lock_bot: bool,
    pub lock_flood: bool,
    pub lock_all: bool,
    pub flood_limit: i32,
    pub night_lock_start: String,
    pub night_lock_end: String,
    pub required_channel: String,
    pub rules: String,
    pub max_warns: i32,
    pub warn_action: String,
    pub welcome_enabled: bool,
    pub welcome_text: String,
}

impl GroupSettings {
    pub fn default_for(chat_id: i64, title: &str) -> Self {
        Self {
            chat_id,
            title: title.to_string(),
            username: String::new(),
            members_count: 0,
            owner_id: 0,
            is_active: false,
            is_banned: false,
            ai_group_enabled: true,
            last_active: now_ts() as f64,
            lock_link: false,
            lock_forward: false,
            lock_id: false,
            lock_sticker: false,
            lock_gif: false,
            lock_photo: false,
            lock_video: false,
            lock_voice: false,
            lock_audio: false,
            lock_file: false,
            lock_video_note: false,
            lock_tgservice: false,
            lock_badwords: false,
            lock_emoji: false,
            lock_bot: false,
            lock_flood: false,
            lock_all: false,
            flood_limit: 6,
            night_lock_start: String::new(),
            night_lock_end: String::new(),
            required_channel: String::new(),
            rules: String::new(),
            max_warns: 3,
            warn_action: "mute".to_string(),
            welcome_enabled: true,
            welcome_text: String::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PriceAlert {
    pub id: i64,
    pub user_id: i64,
    pub chat_id: i64,
    pub sym: String,
    pub direction: String,
    pub target_val: f64,
    pub unit: String,
}

#[derive(Debug, Clone)]
pub struct DueReminder {
    pub id: i64,
    pub user_id: i64,
    pub chat_id: i64,
    pub note: String,
}

#[derive(Debug, Clone)]
pub struct TempGhostBan {
    pub user_id: i64,
    pub until_ts: i64,
    pub reason: String,
    pub hits: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingClarification {
    pub token: String,
    pub chat_id: i64,
    pub user_id: i64,
    pub orig_msg_id: i64,
    pub clar_msg_id: i64,
    pub original_prompt: String,
    pub question: String,
    pub options: Vec<String>,
    pub context_summary: String,
    pub scope: String,
    pub is_group: bool,
    pub created_at: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForgedToolRec {
    pub name: String,
    pub title_fa: String,
    pub description: String,
    pub params_hint: String,
    pub triggers: String,
    pub code: String,
    pub created_by: i64,
    pub uses: i64,
    pub created_at: f64,
    pub updated_at: f64,
}

type CfgSyncSender = tokio::sync::mpsc::UnboundedSender<(String, String)>;

#[derive(Clone)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
    pub db_path: PathBuf,
    cfg_cache: Arc<Mutex<HashMap<String, String>>>,
    cfg_sync_tx: Arc<Mutex<Option<CfgSyncSender>>>,
    banned_cache: Arc<Mutex<HashSet<i64>>>,
    ghost_cache: Arc<Mutex<HashSet<i64>>>,
    temp_ghost_cache: Arc<Mutex<HashMap<i64, i64>>>,
    url_stash: Arc<Mutex<HashMap<String, String>>>,
    pub is_bot2: bool,
}

fn table_columns(conn: &Connection, table: &str) -> HashSet<String> {
    let mut cols = HashSet::new();
    let sql = format!("PRAGMA table_info({})", table);
    if let Ok(mut stmt) = conn.prepare(&sql) {
        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(1)) {
            for col in rows.flatten() {
                cols.insert(col.to_ascii_lowercase());
            }
        }
    }
    cols
}

fn ensure_column(conn: &Connection, table: &str, col: &str, col_ddl: &str) -> Result<bool> {
    let cols = table_columns(conn, table);
    if cols.contains(&col.to_ascii_lowercase()) {
        return Ok(false);
    }
    let sql = format!("ALTER TABLE {} ADD COLUMN {} {}", table, col, col_ddl);
    conn.execute(&sql, [])?;
    Ok(true)
}

impl Store {
    fn from_conn(conn: Connection, db_path: PathBuf, is_bot2: bool) -> Result<Self> {
        Self::init_schema(&conn)?;
        let store = Self {
            conn: Arc::new(Mutex::new(conn)),
            db_path,
            cfg_cache: Arc::new(Mutex::new(HashMap::new())),
            cfg_sync_tx: Arc::new(Mutex::new(None)),
            banned_cache: Arc::new(Mutex::new(HashSet::new())),
            ghost_cache: Arc::new(Mutex::new(HashSet::new())),
            temp_ghost_cache: Arc::new(Mutex::new(HashMap::new())),
            url_stash: Arc::new(Mutex::new(HashMap::new())),
            is_bot2,
        };
        store.reload_caches();
        Ok(store)
    }

    pub fn open(db_path: &Path, is_bot2: bool) -> Result<Self> {
        if let Some(parent) = db_path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        let conn = Connection::open(db_path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA cache_size = -64000;
             PRAGMA temp_store = MEMORY;
             PRAGMA busy_timeout = 15000;",
        )?;
        Self::from_conn(conn, db_path.to_path_buf(), is_bot2)
    }

    pub fn open_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(
            "PRAGMA synchronous = NORMAL;
             PRAGMA cache_size = -64000;
             PRAGMA temp_store = MEMORY;
             PRAGMA busy_timeout = 15000;",
        )?;
        Self::from_conn(conn, PathBuf::from(":memory:"), false)
    }

    fn init_schema(conn: &Connection) -> Result<()> {
        // 1. Create all 50 canonical SQLite tables matching host_bot_engine.py
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS users (
                id INTEGER PRIMARY KEY,
                u TEXT DEFAULT '',
                s INTEGER DEFAULT 0,
                b INTEGER DEFAULT 0,
                last_spin REAL DEFAULT 0,
                selected_ai_model TEXT DEFAULT '',
                selected_image_model TEXT DEFAULT '',
                selected_tts_voice TEXT DEFAULT 'fa-IR-DilaraNeural',
                downloads INTEGER DEFAULT 0,
                messages INTEGER DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS cfg (k TEXT PRIMARY KEY, v TEXT);
            CREATE TABLE IF NOT EXISTS user_state (user_id INTEGER PRIMARY KEY, state TEXT, data TEXT);
            CREATE TABLE IF NOT EXISTS feedbacks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                user_id INTEGER,
                username TEXT,
                msg_id INTEGER,
                text TEXT,
                reply TEXT DEFAULT '',
                created_at TEXT,
                status TEXT DEFAULT 'pending'
            );
            CREATE TABLE IF NOT EXISTS appeals (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                user_id INTEGER,
                username TEXT,
                text TEXT,
                created_at TEXT,
                status TEXT DEFAULT 'pending'
            );
            CREATE TABLE IF NOT EXISTS anon_tokens (token TEXT PRIMARY KEY, user_id INTEGER UNIQUE);
            CREATE TABLE IF NOT EXISTS anon_messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                sender_id INTEGER,
                receiver_id INTEGER,
                msg_type TEXT,
                content TEXT,
                created_at TEXT
            );
            CREATE TABLE IF NOT EXISTS challenges (
                id TEXT PRIMARY KEY,
                creator_id INTEGER,
                creator_name TEXT,
                title TEXT,
                winners_count INTEGER DEFAULT 1,
                status TEXT DEFAULT 'active',
                created_at TEXT,
                result TEXT DEFAULT '',
                channel TEXT DEFAULT '',
                target_participants INTEGER DEFAULT 0,
                auto_draw_time REAL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS challenge_participants (
                challenge_id TEXT,
                user_id INTEGER,
                username TEXT,
                joined_at TEXT,
                PRIMARY KEY (challenge_id, user_id)
            );
            CREATE TABLE IF NOT EXISTS hosting_tokens (
                provider TEXT PRIMARY KEY,
                token TEXT,
                extra_config TEXT DEFAULT '',
                status TEXT DEFAULT 'active',
                last_tested REAL DEFAULT 0,
                details TEXT DEFAULT '',
                updated_at REAL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS ai_memory (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                user_id INTEGER,
                role TEXT,
                content TEXT,
                created_at REAL
            );
            CREATE TABLE IF NOT EXISTS ai_models (
                id TEXT PRIMARY KEY,
                display_name TEXT,
                latency REAL DEFAULT 0,
                is_active INTEGER DEFAULT 1,
                last_tested REAL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS ai_chat_memory (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                scope TEXT DEFAULT 'pv',
                chat_id INTEGER DEFAULT 0,
                user_id INTEGER DEFAULT 0,
                user_name TEXT DEFAULT '',
                role TEXT,
                content TEXT,
                created_at REAL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS ai_permanent_memory (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                scope TEXT,
                chat_id INTEGER DEFAULT 0,
                user_id INTEGER DEFAULT 0,
                category TEXT DEFAULT '',
                key_fact TEXT,
                importance INTEGER DEFAULT 1,
                created_at REAL DEFAULT 0,
                uses INTEGER DEFAULT 0,
                last_used REAL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS ai_group_rules (
                chat_id INTEGER PRIMARY KEY,
                rules TEXT,
                set_by INTEGER DEFAULT 0,
                updated_at TEXT DEFAULT ''
            );
            CREATE TABLE IF NOT EXISTS agent_action_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                scope TEXT,
                chat_id INTEGER,
                user_id INTEGER,
                user_name TEXT,
                query TEXT,
                tool_name TEXT,
                tool_args TEXT,
                steps_log TEXT,
                result_summary TEXT,
                status TEXT DEFAULT 'ok',
                elapsed_sec REAL DEFAULT 0,
                is_admin_only INTEGER DEFAULT 0,
                created_at REAL
            );
            CREATE TABLE IF NOT EXISTS user_daily_quota (
                user_id INTEGER,
                day_key TEXT,
                dl_bytes INTEGER DEFAULT 0,
                img_used INTEGER DEFAULT 0,
                motion_used INTEGER DEFAULT 0,
                updated_at REAL DEFAULT 0,
                PRIMARY KEY (user_id, day_key)
            );
            CREATE TABLE IF NOT EXISTS user_quota_override (
                user_id INTEGER PRIMARY KEY,
                is_vip INTEGER DEFAULT 0,
                custom_dl_mb INTEGER DEFAULT -1,
                custom_img_limit INTEGER DEFAULT -1,
                note TEXT DEFAULT '',
                updated_at REAL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS user_prefs (
                user_id INTEGER PRIMARY KEY,
                notif_on INTEGER DEFAULT 1,
                ai_style TEXT DEFAULT 'mashti',
                auto_voice INTEGER DEFAULT 0,
                onboarded INTEGER DEFAULT 0,
                streak_days INTEGER DEFAULT 0,
                last_daily_claim TEXT DEFAULT ''
            );
            CREATE TABLE IF NOT EXISTS user_bookmarks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                user_id INTEGER,
                title TEXT,
                content TEXT,
                created_at TEXT
            );
            CREATE TABLE IF NOT EXISTS user_reminders (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                user_id INTEGER,
                chat_id INTEGER,
                note TEXT,
                due_ts REAL,
                sent INTEGER DEFAULT 0,
                created_at TEXT DEFAULT ''
            );
            CREATE TABLE IF NOT EXISTS system_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                host_id TEXT,
                level TEXT,
                source TEXT,
                message TEXT,
                details TEXT,
                created_at REAL
            );
            CREATE TABLE IF NOT EXISTS group_settings (
                chat_id INTEGER PRIMARY KEY,
                title TEXT DEFAULT '',
                username TEXT DEFAULT '',
                members_count INTEGER DEFAULT 0,
                last_active REAL DEFAULT 0,
                lock_link INTEGER DEFAULT 0,
                lock_forward INTEGER DEFAULT 0,
                lock_id INTEGER DEFAULT 0,
                lock_sticker INTEGER DEFAULT 0,
                lock_gif INTEGER DEFAULT 0,
                lock_photo INTEGER DEFAULT 0,
                lock_video INTEGER DEFAULT 0,
                lock_voice INTEGER DEFAULT 0,
                lock_audio INTEGER DEFAULT 0,
                lock_file INTEGER DEFAULT 0,
                lock_video_note INTEGER DEFAULT 0,
                lock_tgservice INTEGER DEFAULT 0,
                lock_badwords INTEGER DEFAULT 0,
                lock_emoji INTEGER DEFAULT 0,
                lock_bot INTEGER DEFAULT 0,
                lock_all INTEGER DEFAULT 0,
                lock_flood INTEGER DEFAULT 0,
                flood_limit INTEGER DEFAULT 6,
                night_lock_start TEXT DEFAULT '',
                night_lock_end TEXT DEFAULT '',
                welcome_enabled INTEGER DEFAULT 1,
                welcome_text TEXT DEFAULT '',
                required_channel TEXT DEFAULT '',
                rules TEXT DEFAULT '',
                max_warns INTEGER DEFAULT 3,
                warn_action TEXT DEFAULT 'mute',
                owner_id INTEGER DEFAULT 0,
                is_active INTEGER DEFAULT 0,
                is_banned INTEGER DEFAULT 0,
                ai_group_enabled INTEGER DEFAULT 1
            );
            CREATE TABLE IF NOT EXISTS group_warns (
                chat_id INTEGER,
                user_id INTEGER,
                warns_count INTEGER DEFAULT 1,
                last_warn_at TEXT DEFAULT '',
                PRIMARY KEY (chat_id, user_id)
            );
            CREATE TABLE IF NOT EXISTS group_filters (
                chat_id INTEGER,
                word TEXT,
                PRIMARY KEY (chat_id, word)
            );
            CREATE TABLE IF NOT EXISTS ghost_banned_users (
                user_id INTEGER PRIMARY KEY,
                reason TEXT DEFAULT '',
                banned_at INTEGER DEFAULT 0,
                banned_by INTEGER DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS group_user_messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                chat_id INTEGER,
                user_id INTEGER,
                msg_id INTEGER,
                created_at INTEGER
            );
            CREATE TABLE IF NOT EXISTS temp_ghost_bans (
                user_id INTEGER PRIMARY KEY,
                until_ts INTEGER DEFAULT 0,
                reason TEXT DEFAULT '',
                hits INTEGER DEFAULT 1,
                banned_at INTEGER DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS price_alerts (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                user_id INTEGER,
                chat_id INTEGER,
                sym TEXT,
                direction TEXT,
                target_val REAL,
                unit TEXT DEFAULT 'IRT',
                created_at INTEGER DEFAULT 0,
                active INTEGER DEFAULT 1
            );
            CREATE TABLE IF NOT EXISTS group_msg_archive (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                chat_id INTEGER,
                user_id INTEGER,
                user_name TEXT,
                content TEXT,
                created_at REAL
            );
            CREATE TABLE IF NOT EXISTS fid_tokens (
                tok TEXT PRIMARY KEY,
                fid TEXT,
                created_at INTEGER
            );
            CREATE TABLE IF NOT EXISTS user_group_titles (
                chat_id INTEGER,
                user_id INTEGER,
                title TEXT,
                updated_at INTEGER,
                PRIMARY KEY (chat_id, user_id)
            );
            CREATE TABLE IF NOT EXISTS group_mod_log (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                chat_id INTEGER,
                user_id INTEGER,
                action TEXT,
                until_ts REAL DEFAULT 0,
                by_uid INTEGER DEFAULT 0,
                reason TEXT DEFAULT '',
                created_at REAL
            );
            CREATE TABLE IF NOT EXISTS group_restrictions (
                chat_id INTEGER,
                user_id INTEGER,
                kind TEXT,
                until_ts REAL DEFAULT 0,
                by_uid INTEGER DEFAULT 0,
                created_at REAL,
                PRIMARY KEY (chat_id, user_id, kind)
            );
            CREATE TABLE IF NOT EXISTS user_seen (
                user_id INTEGER PRIMARY KEY,
                first_seen REAL,
                last_seen REAL
            );
            CREATE TABLE IF NOT EXISTS mp_game_stats (
                user_id INTEGER,
                game_type TEXT,
                wins INTEGER DEFAULT 0,
                losses INTEGER DEFAULT 0,
                draws INTEGER DEFAULT 0,
                PRIMARY KEY (user_id, game_type)
            );
            CREATE TABLE IF NOT EXISTS gm2_cfg (
                chat_id INTEGER PRIMARY KEY,
                data TEXT
            );
            CREATE TABLE IF NOT EXISTS gm2_ranks (
                chat_id INTEGER,
                user_id INTEGER,
                rank TEXT,
                until_ts REAL DEFAULT 0,
                by_uid INTEGER DEFAULT 0,
                created_at REAL,
                PRIMARY KEY (chat_id, user_id, rank)
            );
            CREATE TABLE IF NOT EXISTS gm2_stats (
                chat_id INTEGER,
                user_id INTEGER,
                day TEXT,
                n INTEGER DEFAULT 0,
                PRIMARY KEY (chat_id, user_id, day)
            );
            CREATE TABLE IF NOT EXISTS gm2_adds (
                chat_id INTEGER,
                user_id INTEGER,
                n INTEGER DEFAULT 0,
                PRIMARY KEY (chat_id, user_id)
            );
            CREATE TABLE IF NOT EXISTS gm2_replies (
                chat_id INTEGER,
                trig TEXT,
                resp TEXT,
                PRIMARY KEY (chat_id, trig)
            );
            CREATE TABLE IF NOT EXISTS gm2_members (
                chat_id INTEGER,
                user_id INTEGER,
                joined_at REAL,
                added_by INTEGER DEFAULT 0,
                PRIMARY KEY (chat_id, user_id)
            );
            CREATE TABLE IF NOT EXISTS gm2_users (
                user_id INTEGER PRIMARY KEY,
                username TEXT,
                first_name TEXT,
                last_name TEXT,
                is_premium INTEGER DEFAULT 0,
                first_seen REAL,
                last_seen REAL
            );
            CREATE TABLE IF NOT EXISTS stolen_media (
                uid TEXT,
                bot TEXT,
                fid TEXT,
                kind TEXT,
                emoji TEXT DEFAULT '',
                pack TEXT DEFAULT '',
                ctx TEXT DEFAULT '',
                seen REAL DEFAULT 0,
                uses INTEGER DEFAULT 0,
                ocr TEXT DEFAULT '',
                descr TEXT DEFAULT '',
                tags TEXT DEFAULT '',
                tagged INTEGER DEFAULT 0,
                keys TEXT DEFAULT '',
                vmsg INTEGER DEFAULT 0,
                vfid TEXT DEFAULT '',
                PRIMARY KEY (uid, bot)
            );
            CREATE TABLE IF NOT EXISTS user_persona (
                user_id INTEGER PRIMARY KEY,
                mode TEXT DEFAULT 'default',
                updated_at REAL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS user_routines (
                user_id INTEGER,
                name TEXT,
                prompt TEXT,
                created_at REAL DEFAULT 0,
                PRIMARY KEY (user_id, name)
            );
            CREATE TABLE IF NOT EXISTS core_log (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts REAL,
                uid INTEGER,
                question TEXT,
                steps INTEGER,
                tools TEXT,
                outcome TEXT,
                elapsed REAL
            );
            CREATE TABLE IF NOT EXISTS core_options (
                name TEXT PRIMARY KEY,
                kind TEXT,
                spec TEXT,
                creator INTEGER,
                status TEXT,
                uses INTEGER DEFAULT 0,
                ts REAL
            );
            CREATE TABLE IF NOT EXISTS pending_clarifications (
                token TEXT PRIMARY KEY,
                chat_id INTEGER,
                user_id INTEGER,
                orig_msg_id INTEGER DEFAULT 0,
                clar_msg_id INTEGER DEFAULT 0,
                original_prompt TEXT,
                question TEXT,
                options_json TEXT,
                context_summary TEXT DEFAULT '',
                scope TEXT DEFAULT 'pv',
                is_group INTEGER DEFAULT 0,
                created_at REAL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS agent_forged_tools (
                name TEXT PRIMARY KEY,
                title_fa TEXT DEFAULT '',
                description TEXT DEFAULT '',
                params_hint TEXT DEFAULT '',
                triggers TEXT DEFAULT '',
                code TEXT,
                created_by INTEGER DEFAULT 0,
                uses INTEGER DEFAULT 0,
                created_at REAL DEFAULT 0,
                updated_at REAL DEFAULT 0
            );",
        )?;

        // 2. Run idempotent column migrations + legacy backfills BEFORE creating indexes
        Self::run_migrations(conn)?;

        // 3. Create all 22 Python indexes + Req A composite index (= 23 indexes)
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_agent_logs_lookup ON agent_action_logs(scope, chat_id, user_id, created_at);
             CREATE INDEX IF NOT EXISTS idx_ai_chat ON ai_chat_memory(scope, chat_id);
             CREATE INDEX IF NOT EXISTS idx_ai_user ON ai_chat_memory(user_id);
             CREATE INDEX IF NOT EXISTS idx_ai_chat_user ON ai_chat_memory(chat_id, user_id, id);
             CREATE INDEX IF NOT EXISTS idx_ai_perm ON ai_permanent_memory(scope, chat_id, user_id);
             CREATE INDEX IF NOT EXISTS idx_users_b ON users(b);
             CREATE INDEX IF NOT EXISTS idx_challenges_st ON challenges(status, auto_draw_time);
             CREATE INDEX IF NOT EXISTS idx_challenges_creator ON challenges(creator_id);
             CREATE INDEX IF NOT EXISTS idx_challenges_status ON challenges(status);
             CREATE INDEX IF NOT EXISTS idx_ch_part ON challenge_participants(challenge_id, user_id);
             CREATE INDEX IF NOT EXISTS idx_ch_participants_ch ON challenge_participants(challenge_id);
             CREATE INDEX IF NOT EXISTS idx_an_tok ON anon_tokens(token);
             CREATE INDEX IF NOT EXISTS idx_anon_receiver ON anon_messages(receiver_id);
             CREATE INDEX IF NOT EXISTS idx_anon_tokens_uid ON anon_tokens(user_id);
             CREATE INDEX IF NOT EXISTS idx_fb_u ON feedbacks(user_id, status);
             CREATE INDEX IF NOT EXISTS idx_feedbacks_user ON feedbacks(user_id);
             CREATE INDEX IF NOT EXISTS idx_gp_set ON group_settings(chat_id);
             CREATE INDEX IF NOT EXISTS idx_ai_memory_uid ON ai_memory(user_id);
             CREATE INDEX IF NOT EXISTS idx_appeals_uid ON appeals(user_id);
             CREATE INDEX IF NOT EXISTS idx_gum_chat_user ON group_user_messages(chat_id, user_id, msg_id);
             CREATE INDEX IF NOT EXISTS idx_price_alerts_active ON price_alerts(active, sym);
             CREATE INDEX IF NOT EXISTS idx_gml_chat ON group_mod_log(chat_id, created_at);
             CREATE INDEX IF NOT EXISTS idx_gm2u_un ON gm2_users(username);",
        )?;

        // 4. Seed DEFAULT_SYSTEM_CFG via INSERT OR IGNORE (never overwriting existing values)
        Self::seed_default_cfg(conn)?;
        Ok(())
    }

    fn run_migrations(conn: &Connection) -> Result<()> {
        // users
        ensure_column(conn, "users", "selected_ai_model", "TEXT DEFAULT ''")?;
        ensure_column(conn, "users", "last_spin", "REAL DEFAULT 0")?;
        ensure_column(conn, "users", "selected_image_model", "TEXT DEFAULT ''")?;
        ensure_column(conn, "users", "selected_tts_voice", "TEXT DEFAULT 'fa-IR-DilaraNeural'")?;
        ensure_column(conn, "users", "downloads", "INTEGER DEFAULT 0")?;
        ensure_column(conn, "users", "messages", "INTEGER DEFAULT 0")?;

        // challenges
        ensure_column(conn, "challenges", "channel", "TEXT DEFAULT ''")?;
        ensure_column(conn, "challenges", "auto_draw_time", "REAL DEFAULT 0")?;
        ensure_column(conn, "challenges", "target_participants", "INTEGER DEFAULT 0")?;

        // user_daily_quota
        ensure_column(conn, "user_daily_quota", "motion_used", "INTEGER DEFAULT 0")?;

        // ai_chat_memory
        ensure_column(conn, "ai_chat_memory", "scope", "TEXT DEFAULT 'pv'")?;
        ensure_column(conn, "ai_chat_memory", "user_name", "TEXT DEFAULT ''")?;

        // ai_permanent_memory + deduped normalization of legacy personal scopes ('pv'/'group_user' -> 'user', chat_id=0)
        ensure_column(conn, "ai_permanent_memory", "uses", "INTEGER DEFAULT 0")?;
        ensure_column(conn, "ai_permanent_memory", "last_used", "REAL DEFAULT 0")?;
        ensure_column(conn, "ai_permanent_memory", "category", "TEXT DEFAULT ''")?;
        ensure_column(conn, "ai_permanent_memory", "importance", "INTEGER DEFAULT 1")?;
        Self::normalize_legacy_permanent_memory(conn)?;

        // group_settings (canonical Python columns + backfill from legacy Rust warn_punishment / lock_night)
        let gs_cols_before = table_columns(conn, "group_settings");
        for (col, ddl) in [
            ("title", "TEXT DEFAULT ''"),
            ("username", "TEXT DEFAULT ''"),
            ("members_count", "INTEGER DEFAULT 0"),
            ("last_active", "REAL DEFAULT 0"),
            ("lock_link", "INTEGER DEFAULT 0"),
            ("lock_forward", "INTEGER DEFAULT 0"),
            ("lock_id", "INTEGER DEFAULT 0"),
            ("lock_sticker", "INTEGER DEFAULT 0"),
            ("lock_gif", "INTEGER DEFAULT 0"),
            ("lock_photo", "INTEGER DEFAULT 0"),
            ("lock_video", "INTEGER DEFAULT 0"),
            ("lock_voice", "INTEGER DEFAULT 0"),
            ("lock_audio", "INTEGER DEFAULT 0"),
            ("lock_file", "INTEGER DEFAULT 0"),
            ("lock_video_note", "INTEGER DEFAULT 0"),
            ("lock_tgservice", "INTEGER DEFAULT 0"),
            ("lock_badwords", "INTEGER DEFAULT 0"),
            ("lock_emoji", "INTEGER DEFAULT 0"),
            ("lock_bot", "INTEGER DEFAULT 0"),
            ("lock_all", "INTEGER DEFAULT 0"),
            ("lock_flood", "INTEGER DEFAULT 0"),
            ("flood_limit", "INTEGER DEFAULT 6"),
            ("night_lock_start", "TEXT DEFAULT ''"),
            ("night_lock_end", "TEXT DEFAULT ''"),
            ("welcome_enabled", "INTEGER DEFAULT 1"),
            ("welcome_text", "TEXT DEFAULT ''"),
            ("required_channel", "TEXT DEFAULT ''"),
            ("rules", "TEXT DEFAULT ''"),
            ("max_warns", "INTEGER DEFAULT 3"),
            ("warn_action", "TEXT DEFAULT 'mute'"),
            ("owner_id", "INTEGER DEFAULT 0"),
            ("is_active", "INTEGER DEFAULT 0"),
            ("is_banned", "INTEGER DEFAULT 0"),
            ("ai_group_enabled", "INTEGER DEFAULT 1"),
        ] {
            ensure_column(conn, "group_settings", col, ddl)?;
        }
        if gs_cols_before.contains("warn_punishment") && !gs_cols_before.contains("warn_action") {
            let _ = conn.execute(
                "UPDATE group_settings SET warn_action = COALESCE(NULLIF(warn_punishment, ''), 'mute')",
                [],
            );
        }
        if gs_cols_before.contains("lock_night") && !gs_cols_before.contains("night_lock_start") {
            let _ = conn.execute(
                "UPDATE group_settings SET night_lock_start = '00:00', night_lock_end = '07:00' WHERE COALESCE(lock_night, 0) != 0",
                [],
            );
        }

        // group_warns (canonical warns_count + last_warn_at + backfill from legacy Rust warns)
        let gw_cols_before = table_columns(conn, "group_warns");
        let added_wc = ensure_column(conn, "group_warns", "warns_count", "INTEGER DEFAULT 1")?;
        ensure_column(conn, "group_warns", "last_warn_at", "TEXT DEFAULT ''")?;
        if added_wc && gw_cols_before.contains("warns") {
            let _ = conn.execute("UPDATE group_warns SET warns_count = COALESCE(warns, 0)", []);
        }

        // stolen_media (all 7 OCR/vault columns)
        ensure_column(conn, "stolen_media", "ocr", "TEXT DEFAULT ''")?;
        ensure_column(conn, "stolen_media", "descr", "TEXT DEFAULT ''")?;
        ensure_column(conn, "stolen_media", "tags", "TEXT DEFAULT ''")?;
        ensure_column(conn, "stolen_media", "tagged", "INTEGER DEFAULT 0")?;
        ensure_column(conn, "stolen_media", "keys", "TEXT DEFAULT ''")?;
        ensure_column(conn, "stolen_media", "vmsg", "INTEGER DEFAULT 0")?;
        ensure_column(conn, "stolen_media", "vfid", "TEXT DEFAULT ''")?;

        // pending_clarifications
        ensure_column(conn, "pending_clarifications", "context_summary", "TEXT DEFAULT ''")?;
        let added_scope = ensure_column(conn, "pending_clarifications", "scope", "TEXT DEFAULT 'pv'")?;
        if added_scope {
            let _ = conn.execute(
                "UPDATE pending_clarifications SET scope = CASE WHEN COALESCE(is_group, 0) != 0 THEN 'group' ELSE 'pv' END",
                [],
            );
        }

        // agent_forged_tools
        ensure_column(conn, "agent_forged_tools", "triggers", "TEXT DEFAULT ''")?;

        Ok(())
    }

    fn normalize_legacy_permanent_memory(conn: &Connection) -> Result<()> {
        let mut stmt = conn.prepare(
            "SELECT id, scope, user_id, COALESCE(key_fact, '') FROM ai_permanent_memory \
             WHERE scope IN ('user', 'pv', 'group_user') AND user_id > 0 ORDER BY id ASC",
        )?;
        let rows: Vec<(i64, String, i64, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .flatten()
            .collect();
        drop(stmt);

        let mut seen: HashSet<(i64, String)> = HashSet::new();
        let mut dup_ids: Vec<i64> = Vec::new();
        for (id, _scope, uid, fact) in &rows {
            let key = (*uid, fact.trim().to_lowercase());
            if !seen.insert(key) {
                dup_ids.push(*id);
            }
        }
        for id in dup_ids {
            let _ = conn.execute("DELETE FROM ai_permanent_memory WHERE id = ?1", params![id]);
        }
        let _ = conn.execute(
            "UPDATE ai_permanent_memory SET scope = 'user', chat_id = 0 \
             WHERE scope IN ('pv', 'group_user') AND user_id > 0",
            [],
        );
        Ok(())
    }

    fn seed_default_cfg(conn: &Connection) -> Result<()> {
        for &(k, v) in DEFAULT_SYSTEM_CFG {
            conn.execute(
                "INSERT OR IGNORE INTO cfg (k, v) VALUES (?1, ?2)",
                params![k, v],
            )?;
        }
        Ok(())
    }

    pub fn reload_caches(&self) {
        let now = now_ts();
        if let Ok(conn) = self.conn.lock() {
            if let Ok(mut stmt) = conn.prepare("SELECT k, v FROM cfg") {
                if let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))) {
                    if let Ok(mut cc) = self.cfg_cache.lock() {
                        for item in rows.flatten() {
                            cc.insert(item.0, item.1);
                        }
                    }
                }
            }
            if let Ok(mut stmt) = conn.prepare("SELECT id FROM users WHERE b=1") {
                if let Ok(rows) = stmt.query_map([], |r| r.get::<_, i64>(0)) {
                    if let Ok(mut bc) = self.banned_cache.lock() {
                        bc.clear();
                        for uid in rows.flatten() {
                            bc.insert(uid);
                        }
                    }
                }
            }
            if let Ok(mut stmt) = conn.prepare("SELECT user_id FROM ghost_banned_users") {
                if let Ok(rows) = stmt.query_map([], |r| r.get::<_, i64>(0)) {
                    if let Ok(mut gc) = self.ghost_cache.lock() {
                        gc.clear();
                        for uid in rows.flatten() {
                            gc.insert(uid);
                        }
                    }
                }
            }
            let _ = conn.execute("DELETE FROM temp_ghost_bans WHERE until_ts <= ?1", params![now]);
            if let Ok(mut stmt) = conn.prepare("SELECT user_id, until_ts FROM temp_ghost_bans WHERE until_ts > ?1") {
                if let Ok(rows) = stmt.query_map(params![now], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))) {
                    if let Ok(mut tc) = self.temp_ghost_cache.lock() {
                        tc.clear();
                        for (u, ts) in rows.flatten() {
                            tc.insert(u, ts);
                        }
                    }
                }
            }
        }
    }

    // ---- Config & Async Sync Hook ----
    pub fn set_cfg_sync_sender(&self, tx: CfgSyncSender) {
        if let Ok(mut slot) = self.cfg_sync_tx.lock() {
            *slot = Some(tx);
        }
    }

    pub fn get_cfg(&self, key: &str, default: &str) -> String {
        if let Ok(cc) = self.cfg_cache.lock() {
            if let Some(v) = cc.get(key) {
                if v == CFG_CLEARED_SENTINEL {
                    return default.to_string();
                }
                if !v.is_empty() && v != "ثبت نشده" {
                    return v.clone();
                }
            }
        }
        let val: Option<String> = self
            .conn
            .lock()
            .ok()
            .and_then(|c| c.query_row("SELECT v FROM cfg WHERE k=?1", params![key], |r| r.get(0)).optional().ok().flatten());
        if let Some(v) = val {
            if let Ok(mut cc) = self.cfg_cache.lock() {
                cc.insert(key.to_string(), v.clone());
            }
            if v == CFG_CLEARED_SENTINEL {
                return default.to_string();
            }
            if !v.is_empty() && v != "ثبت نشده" {
                return v;
            }
        }
        default.to_string()
    }

    /// Writes a config key locally (cache + SQLite) WITHOUT emitting on `cfg_sync_tx`.
    /// Used when pulling cfg rows from cloud databases to avoid sync loops.
    pub fn set_cfg_local_only(&self, key: &str, value: &str) {
        if let Ok(mut cc) = self.cfg_cache.lock() {
            cc.insert(key.to_string(), value.to_string());
        }
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute("INSERT OR REPLACE INTO cfg (k, v) VALUES (?1, ?2)", params![key, value]);
        }
    }

    /// Writes a config key locally and then notifies the async cloud-sync channel (after dropping SQLite lock).
    pub fn set_cfg(&self, key: &str, value: &str) {
        self.set_cfg_local_only(key, value);
        let tx = self.cfg_sync_tx.lock().ok().and_then(|g| g.clone());
        if let Some(sender) = tx {
            let _ = sender.send((key.to_string(), value.to_string()));
        }
    }

    pub fn clear_cfg_with_sentinel(&self, key: &str) {
        self.set_cfg(key, CFG_CLEARED_SENTINEL);
    }

    pub fn is_admin_user(&self, uid: i64, owner_id: i64) -> bool {
        if uid == owner_id {
            return true;
        }
        let adm = self.get_cfg("admin", "");
        !adm.is_empty() && adm == uid.to_string()
    }

    // ---- Users ----
    pub fn touch_user(&self, id: i64, username: &str) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT OR IGNORE INTO users (id, u, s, b, last_spin) VALUES (?1, ?2, 0, 0, 0)",
                params![id, username],
            );
            if !username.is_empty() {
                let _ = c.execute(
                    "UPDATE users SET u=?1, messages=COALESCE(messages, 0)+1 WHERE id=?2",
                    params![username, id],
                );
            } else {
                let _ = c.execute(
                    "UPDATE users SET messages=COALESCE(messages, 0)+1 WHERE id=?1",
                    params![id],
                );
            }
        }
    }

    pub fn get_user(&self, id: i64) -> Option<UserRec> {
        let c = self.conn.lock().ok()?;
        let row = c
            .query_row(
                "SELECT id, u, s, b, last_spin, selected_ai_model, selected_image_model, selected_tts_voice FROM users WHERE id=?1",
                params![id],
                |r| {
                    Ok(UserRec {
                        id: r.get(0)?,
                        username: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                        score: r.get::<_, Option<i64>>(2)?.unwrap_or(0),
                        banned: r.get::<_, Option<i64>>(3)?.unwrap_or(0) != 0,
                        last_spin: r.get::<_, Option<f64>>(4)?.unwrap_or(0.0),
                        ai_model: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                        image_model: r.get::<_, Option<String>>(6)?.unwrap_or_default(),
                        tts_voice: r.get::<_, Option<String>>(7)?.unwrap_or_else(|| "fa-IR-DilaraNeural".to_string()),
                        state: String::new(),
                        state_data: String::new(),
                    })
                },
            )
            .optional()
            .ok()??;
        Some(row)
    }

    pub fn lookup_uid_by_username(&self, uname: &str) -> Option<i64> {
        let clean = uname.trim().trim_start_matches('@').to_lowercase();
        if clean.len() < 2 {
            return None;
        }
        let c = self.conn.lock().ok()?;
        c.query_row(
            "SELECT id FROM users WHERE LOWER(u)=?1 AND id > 0 LIMIT 1",
            params![clean],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn inc_download(&self, uid: i64) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "UPDATE users SET downloads=COALESCE(downloads, 0)+1 WHERE id=?1",
                params![uid],
            );
        }
    }

    pub fn add_score(&self, uid: i64, delta: i64) -> i64 {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT OR IGNORE INTO users (id, u, s, b, last_spin) VALUES (?1, '', 0, 0, 0)",
                params![uid],
            );
            let _ = c.execute("UPDATE users SET s=COALESCE(s, 0)+?1 WHERE id=?2", params![delta, uid]);
            return c
                .query_row("SELECT s FROM users WHERE id=?1", params![uid], |r| r.get(0))
                .unwrap_or(0);
        }
        0
    }

    pub fn top_users(&self, limit: usize) -> Vec<(i64, String, i64)> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare("SELECT id, u, s FROM users ORDER BY s DESC LIMIT ?1") else {
            return Vec::new();
        };
        stmt.query_map(params![limit as i64], |r| {
            Ok((r.get(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_default(), r.get::<_, Option<i64>>(2)?.unwrap_or(0)))
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    pub fn all_user_ids(&self) -> Vec<i64> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare("SELECT id FROM users WHERE b=0") else {
            return Vec::new();
        };
        stmt.query_map([], |r| r.get(0))
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    }

    pub fn counts(&self) -> (i64, i64, i64, i64) {
        let Ok(c) = self.conn.lock() else { return (0, 0, 0, 0) };
        let users: i64 = c.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0)).unwrap_or(0);
        let groups: i64 = c.query_row("SELECT COUNT(*) FROM group_settings WHERE is_active=1", [], |r| r.get(0)).unwrap_or(0);
        let banned: i64 = c.query_row("SELECT COUNT(*) FROM users WHERE b=1", [], |r| r.get(0)).unwrap_or(0);
        let dls: i64 = c.query_row("SELECT COALESCE(SUM(downloads),0) FROM users", [], |r| r.get(0)).unwrap_or(0);
        (users, groups, banned, dls)
    }

    pub fn set_user_pref(&self, uid: i64, col: &str, val: &str) {
        if !matches!(col, "selected_ai_model" | "selected_image_model" | "selected_tts_voice") {
            return;
        }
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                &format!("UPDATE users SET {}=?1 WHERE id=?2", col),
                params![val, uid],
            );
        }
    }

    // ---- Bans & Ghost Bans (permanent + temporary auto-expiry) ----
    pub fn is_banned(&self, uid: i64, owner_id: i64) -> bool {
        if uid == owner_id {
            return false;
        }
        self.banned_cache.lock().map(|s| s.contains(&uid)).unwrap_or(false)
    }

    pub fn ban_and_purge_user(&self, uid: i64, owner_id: i64) -> bool {
        if uid == owner_id {
            return false;
        }
        if let Ok(mut bc) = self.banned_cache.lock() {
            bc.insert(uid);
        }
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute("INSERT OR IGNORE INTO users (id, u, s, b, last_spin) VALUES (?1, '', 0, 1, 0)", params![uid]);
            let _ = c.execute("UPDATE users SET b=1, s=0 WHERE id=?1", params![uid]);
            let _ = c.execute("DELETE FROM feedbacks WHERE user_id=?1", params![uid]);
            let _ = c.execute("DELETE FROM anon_tokens WHERE user_id=?1", params![uid]);
            let _ = c.execute("DELETE FROM challenge_participants WHERE user_id=?1", params![uid]);
            let _ = c.execute("DELETE FROM user_state WHERE user_id=?1", params![uid]);
            // Strict per-user purge across both PV and group turns + personal memories (never touches other users or group rules).
            let _ = c.execute("DELETE FROM ai_chat_memory WHERE user_id=?1", params![uid]);
            let _ = c.execute("DELETE FROM ai_memory WHERE user_id=?1", params![uid]);
            let _ = c.execute(
                "DELETE FROM ai_permanent_memory WHERE user_id=?1 AND scope IN ('user', 'pv', 'group_user')",
                params![uid],
            );
        }
        true
    }

    pub fn unban_user(&self, uid: i64) {
        if let Ok(mut bc) = self.banned_cache.lock() {
            bc.remove(&uid);
        }
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute("UPDATE users SET b=0 WHERE id=?1", params![uid]);
        }
    }

    pub fn reset_user_data(&self, uid: i64, owner_id: i64) -> bool {
        if uid == owner_id {
            return false;
        }
        self.unban_user(uid);
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute("UPDATE users SET s=0, b=0 WHERE id=?1", params![uid]);
            let _ = c.execute("DELETE FROM feedbacks WHERE user_id=?1", params![uid]);
            let _ = c.execute("DELETE FROM anon_tokens WHERE user_id=?1", params![uid]);
            let _ = c.execute("DELETE FROM challenge_participants WHERE user_id=?1", params![uid]);
            let _ = c.execute("DELETE FROM user_state WHERE user_id=?1", params![uid]);
            let _ = c.execute("DELETE FROM ai_chat_memory WHERE user_id=?1", params![uid]);
            let _ = c.execute("DELETE FROM ai_memory WHERE user_id=?1", params![uid]);
            let _ = c.execute(
                "DELETE FROM ai_permanent_memory WHERE user_id=?1 AND scope IN ('user', 'pv', 'group_user')",
                params![uid],
            );
            let _ = c.execute("DELETE FROM appeals WHERE user_id=?1", params![uid]);
        }
        true
    }

    pub fn is_ghost_banned(&self, uid: i64, owner_id: i64) -> bool {
        if uid == owner_id {
            return false;
        }
        if self.ghost_cache.lock().map(|g| g.contains(&uid)).unwrap_or(false) {
            return true;
        }
        let maybe_until = self.temp_ghost_cache.lock().ok().and_then(|t| t.get(&uid).copied());
        if let Some(until) = maybe_until {
            if now_ts() < until {
                return true;
            }
            self.clear_temp_ghost_ban(uid);
        }
        false
    }

    pub fn ghost_ban_permanent(&self, uid: i64, reason: &str, admin_id: i64, owner_id: i64) -> bool {
        if uid == owner_id {
            return false;
        }
        if let Ok(mut gc) = self.ghost_cache.lock() {
            gc.insert(uid);
        }
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT OR REPLACE INTO ghost_banned_users (user_id, reason, banned_at, banned_by) VALUES (?1, ?2, ?3, ?4)",
                params![uid, reason, now_ts(), admin_id],
            );
        }
        true
    }

    pub fn unghost_ban_permanent(&self, uid: i64) {
        if let Ok(mut gc) = self.ghost_cache.lock() {
            gc.remove(&uid);
        }
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute("DELETE FROM ghost_banned_users WHERE user_id=?1", params![uid]);
        }
    }

    pub fn temp_ghost_ban(&self, uid: i64, minutes: i64, reason: &str, owner_id: i64) -> i64 {
        if uid == owner_id {
            return 0;
        }
        let mins = minutes.clamp(1, 1440);
        let now = now_ts();
        let until = now + mins * 60;
        if let Ok(mut tc) = self.temp_ghost_cache.lock() {
            tc.insert(uid, until);
        }
        if let Ok(c) = self.conn.lock() {
            let prev: i64 = c
                .query_row("SELECT hits FROM temp_ghost_bans WHERE user_id=?1", params![uid], |r| r.get(0))
                .unwrap_or(0);
            let _ = c.execute(
                "INSERT OR REPLACE INTO temp_ghost_bans (user_id, until_ts, reason, hits, banned_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![uid, until, reason, prev + 1, now],
            );
        }
        until
    }

    pub fn clear_temp_ghost_ban(&self, uid: i64) {
        if let Ok(mut tc) = self.temp_ghost_cache.lock() {
            tc.remove(&uid);
        }
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute("DELETE FROM temp_ghost_bans WHERE user_id=?1", params![uid]);
        }
    }

    pub fn cleanup_expired_temp_ghost_bans(&self) {
        let now = now_ts();
        if let Ok(mut tc) = self.temp_ghost_cache.lock() {
            tc.retain(|_, until| *until > now);
        }
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute("DELETE FROM temp_ghost_bans WHERE until_ts <= ?1", params![now]);
        }
    }

    pub fn list_temp_ghost_bans(&self, limit: usize) -> Vec<TempGhostBan> {
        let now = now_ts();
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare(
            "SELECT user_id, until_ts, reason, hits FROM temp_ghost_bans WHERE until_ts > ?1 ORDER BY until_ts DESC LIMIT ?2",
        ) else {
            return Vec::new();
        };
        stmt.query_map(params![now, limit as i64], |r| {
            Ok(TempGhostBan {
                user_id: r.get(0)?,
                until_ts: r.get(1)?,
                reason: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                hits: r.get::<_, Option<i64>>(3)?.unwrap_or(1),
            })
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    // ---- State ----
    pub fn set_state(&self, uid: i64, state: Option<&str>, data: &str) {
        if let Ok(c) = self.conn.lock() {
            match state {
                Some(s) => {
                    let _ = c.execute(
                        "INSERT OR REPLACE INTO user_state (user_id, state, data) VALUES (?1, ?2, ?3)",
                        params![uid, s, data],
                    );
                }
                None => {
                    let _ = c.execute("DELETE FROM user_state WHERE user_id=?1", params![uid]);
                }
            }
        }
    }

    pub fn get_state(&self, uid: i64) -> Option<(String, String)> {
        let c = self.conn.lock().ok()?;
        c.query_row(
            "SELECT state, data FROM user_state WHERE user_id=?1",
            params![uid],
            |r| Ok((r.get(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_default())),
        )
        .optional()
        .ok()
        .flatten()
    }

    // ---- Req A: Strictly Isolated Per-User AI Memory ----
    /// Saves a single AI conversation turn strictly scoped to `(chat_id, user_id)`.
    /// Rejects `user_id <= 0` and any `role` other than `"user"` or `"assistant"`
    /// (specifically preventing passive `"group_chat"` chatter ingestion).
    pub fn save_ai_chat_turn(
        &self,
        chat_id: i64,
        user_id: i64,
        sender_name: &str,
        role: &str,
        content: &str,
    ) -> Result<()> {
        if user_id <= 0 {
            return Err(anyhow!("user_id must be positive for AI chat turn"));
        }
        if !matches!(role, "user" | "assistant") {
            return Err(anyhow!(
                "invalid AI chat role '{}': only 'user' and 'assistant' are permitted",
                role
            ));
        }
        let scope = if chat_id < 0 { "group" } else { "pv" };
        let clean_sender: String = sender_name.trim().chars().take(60).collect();
        let clean_content: String = content.chars().take(4000).collect();
        let ts = now_ts() as f64;
        let c = self
            .conn
            .lock()
            .map_err(|_| anyhow!("sqlite lock poisoned"))?;
        c.execute(
            "INSERT INTO ai_chat_memory (scope, chat_id, user_id, user_name, role, content, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![scope, chat_id, user_id, clean_sender, role, clean_content, ts],
        )?;
        c.execute(
            "DELETE FROM ai_chat_memory \
             WHERE chat_id = ?1 AND user_id = ?2 \
               AND id NOT IN ( \
                   SELECT id FROM ai_chat_memory \
                   WHERE chat_id = ?1 AND user_id = ?2 \
                   ORDER BY id DESC LIMIT 20 \
               )",
            params![chat_id, user_id],
        )?;
        Ok(())
    }

    /// Returns chronological AI conversation turns strictly for `(chat_id, user_id)`.
    /// Filters out any legacy `role = 'group_chat'` rows from migrated Python DBs.
    pub fn get_ai_chat_history(&self, chat_id: i64, user_id: i64, limit: usize) -> Vec<AiTurn> {
        if user_id <= 0 || limit == 0 {
            return Vec::new();
        }
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare(
            "SELECT chat_id, user_id, COALESCE(user_name, ''), role, content, COALESCE(created_at, 0) \
             FROM ai_chat_memory \
             WHERE chat_id = ?1 AND user_id = ?2 AND role IN ('user', 'assistant') \
             ORDER BY id DESC LIMIT ?3",
        ) else {
            return Vec::new();
        };
        let mut rows: Vec<AiTurn> = stmt
            .query_map(params![chat_id, user_id, limit as i64], |r| {
                Ok(AiTurn {
                    chat_id: r.get(0)?,
                    user_id: r.get(1)?,
                    sender_name: r.get(2)?,
                    role: r.get(3)?,
                    content: r.get(4)?,
                    ts: r.get::<_, f64>(5)? as i64,
                })
            })
            .map(|it| it.flatten().collect())
            .unwrap_or_default();
        rows.reverse();
        rows
    }

    /// Backward-compatible wrapper delegating strictly to [`Store::save_ai_chat_turn`].
    pub fn push_chat_turn(&self, _scope: &str, chat_id: i64, uid: i64, role: &str, content: &str) {
        let _ = self.save_ai_chat_turn(chat_id, uid, "", role, content);
    }

    /// Backward-compatible wrapper delegating strictly to [`Store::get_ai_chat_history`].
    pub fn get_chat_history(&self, _scope: &str, chat_id: i64, uid: i64, limit: usize) -> Vec<(String, String)> {
        self.get_ai_chat_history(chat_id, uid, limit)
            .into_iter()
            .map(|t| (t.role, t.content))
            .collect()
    }

    /// Saves a permanent memory fact with strict Req A isolation:
    /// - Rejects shared `"group"` scope (`Err`) — group directives belong in `ai_group_rules`.
    /// - Normalizes personal scopes (`"user"`, `"pv"`, `"group_user"`, `""`) to `scope = "user", chat_id = 0`
    ///   keyed strictly by `user_id > 0` (cap 40).
    /// - Supports `"global"` (cap 80) and `"global_cand"` (cap 200) separately with `chat_id = 0`.
    pub fn save_permanent_memory(
        &self,
        user_id: i64,
        scope: &str,
        category: &str,
        fact: &str,
        importance: i64,
    ) -> Result<bool> {
        let scope_norm = scope.trim().to_ascii_lowercase();
        if scope_norm == "group" {
            return Err(anyhow!(
                "shared 'group' scope is forbidden for permanent memory; use set_ai_group_rules instead"
            ));
        }
        let (canonical_scope, target_uid, cap): (&str, i64, i64) = match scope_norm.as_str() {
            "" | "user" | "pv" | "group_user" => {
                if user_id <= 0 {
                    return Err(anyhow!("user_id must be positive for personal permanent memory"));
                }
                ("user", user_id, 40)
            }
            "global" => ("global", 0, 80),
            "global_cand" => ("global_cand", user_id.max(0), 200),
            other => {
                return Err(anyhow!("unsupported permanent memory scope '{}'", other));
            }
        };

        let clean_fact: String = fact.trim().chars().take(280).collect();
        if clean_fact.chars().count() < 3 {
            return Ok(false);
        }
        let clean_cat: String = category.trim().chars().take(60).collect();
        let imp = importance.clamp(1, 10);
        let low = clean_fact.to_lowercase();

        let c = self
            .conn
            .lock()
            .map_err(|_| anyhow!("sqlite lock poisoned"))?;

        let existing: Vec<String> = if canonical_scope == "user" {
            c.prepare("SELECT COALESCE(key_fact, '') FROM ai_permanent_memory WHERE scope = 'user' AND user_id = ?1")?
                .query_map(params![target_uid], |r| r.get::<_, String>(0))?
                .flatten()
                .collect()
        } else {
            c.prepare("SELECT COALESCE(key_fact, '') FROM ai_permanent_memory WHERE scope = ?1")?
                .query_map(params![canonical_scope], |r| r.get::<_, String>(0))?
                .flatten()
                .collect()
        };
        if existing.iter().any(|e| e.trim().to_lowercase() == low) {
            return Ok(false);
        }

        c.execute(
            "INSERT INTO ai_permanent_memory (scope, chat_id, user_id, category, key_fact, importance, created_at, uses, last_used) \
             VALUES (?1, 0, ?2, ?3, ?4, ?5, ?6, 0, 0)",
            params![canonical_scope, target_uid, clean_cat, clean_fact, imp, now_ts() as f64],
        )?;

        if canonical_scope == "user" {
            let _ = c.execute(
                "DELETE FROM ai_permanent_memory \
                 WHERE scope = 'user' AND user_id = ?1 \
                   AND id NOT IN ( \
                       SELECT id FROM ai_permanent_memory \
                       WHERE scope = 'user' AND user_id = ?1 \
                       ORDER BY COALESCE(importance, 1) DESC, id DESC LIMIT ?2 \
                   )",
                params![target_uid, cap],
            );
        } else {
            let _ = c.execute(
                "DELETE FROM ai_permanent_memory \
                 WHERE scope = ?1 \
                   AND id NOT IN ( \
                       SELECT id FROM ai_permanent_memory \
                       WHERE scope = ?1 \
                       ORDER BY COALESCE(importance, 1) DESC, id DESC LIMIT ?2 \
                   )",
                params![canonical_scope, cap],
            );
        }
        Ok(true)
    }

    /// Retrieves permanent memories strictly belonging to `user_id` (`scope = 'user'`).
    pub fn get_permanent_memories_for_user(&self, user_id: i64, limit: usize) -> Vec<PermanentMemoryRec> {
        if user_id <= 0 || limit == 0 {
            return Vec::new();
        }
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare(
            "SELECT id, scope, COALESCE(chat_id, 0), user_id, COALESCE(category, ''), \
                    COALESCE(key_fact, ''), COALESCE(importance, 1), COALESCE(uses, 0), COALESCE(created_at, 0) \
             FROM ai_permanent_memory \
             WHERE user_id = ?1 AND scope = 'user' \
             ORDER BY COALESCE(importance, 1) DESC, id DESC LIMIT ?2",
        ) else {
            return Vec::new();
        };
        stmt.query_map(params![user_id, limit as i64], |r| {
            Ok(PermanentMemoryRec {
                id: r.get(0)?,
                scope: r.get(1)?,
                chat_id: r.get(2)?,
                user_id: r.get(3)?,
                category: r.get(4)?,
                fact: r.get(5)?,
                importance: r.get(6)?,
                uses: r.get(7)?,
                created_at: r.get::<_, f64>(8)? as i64,
            })
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    // ---- Separate Group Rules CRUD (ai_group_rules) ----
    pub fn get_ai_group_rules(&self, chat_id: i64) -> Option<String> {
        let c = self.conn.lock().ok()?;
        c.query_row(
            "SELECT rules FROM ai_group_rules WHERE chat_id = ?1",
            params![chat_id],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())
    }

    pub fn set_ai_group_rules(&self, chat_id: i64, rules: &str, set_by: i64) -> Result<()> {
        let clean: String = rules.trim().chars().take(4000).collect();
        let c = self
            .conn
            .lock()
            .map_err(|_| anyhow!("sqlite lock poisoned"))?;
        c.execute(
            "INSERT INTO ai_group_rules (chat_id, rules, set_by, updated_at) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(chat_id) DO UPDATE SET rules = excluded.rules, set_by = excluded.set_by, updated_at = excluded.updated_at",
            params![chat_id, clean, set_by, now_ts().to_string()],
        )?;
        Ok(())
    }

    pub fn delete_ai_group_rules(&self, chat_id: i64) -> Result<()> {
        let c = self
            .conn
            .lock()
            .map_err(|_| anyhow!("sqlite lock poisoned"))?;
        c.execute("DELETE FROM ai_group_rules WHERE chat_id = ?1", params![chat_id])?;
        Ok(())
    }

    pub fn reset_user_ai_memory(&self, uid: i64) {
        if let Ok(c) = self.conn.lock() {
            // Deletes ONLY this user's PV + group AI turns and personal facts; never touches other users or ai_group_rules.
            let _ = c.execute("DELETE FROM ai_chat_memory WHERE user_id=?1", params![uid]);
            let _ = c.execute("DELETE FROM ai_memory WHERE user_id=?1", params![uid]);
            let _ = c.execute(
                "DELETE FROM ai_permanent_memory WHERE scope IN ('user', 'pv', 'group_user') AND user_id=?1",
                params![uid],
            );
        }
    }

    pub fn get_user_persona(&self, uid: i64) -> String {
        if uid <= 0 {
            return "default".to_string();
        }
        if let Ok(c) = self.conn.lock() {
            if let Ok(Some(mode)) = c
                .query_row("SELECT mode FROM user_persona WHERE user_id=?1", params![uid], |r| r.get::<_, String>(0))
                .optional()
            {
                if !mode.trim().is_empty() {
                    return mode;
                }
            }
        }
        "default".to_string()
    }

    pub fn set_user_persona(&self, uid: i64, mode: &str) {
        if uid <= 0 {
            return;
        }
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT OR REPLACE INTO user_persona (user_id, mode, updated_at) VALUES (?1, ?2, ?3)",
                params![uid, mode, now_ts() as f64],
            );
        }
    }

    pub fn add_user_memory_fact(&self, uid: i64, fact: &str) -> bool {
        self.save_permanent_memory(uid, "user", "", fact, 1)
            .unwrap_or(false)
    }

    pub fn list_user_memory_facts(&self, uid: i64) -> Vec<(i64, String)> {
        if uid <= 0 {
            return Vec::new();
        }
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare(
            "SELECT id, key_fact FROM ai_permanent_memory WHERE scope = 'user' AND user_id=?1 ORDER BY id ASC LIMIT 40",
        ) else {
            return Vec::new();
        };
        stmt.query_map(params![uid], |r| Ok((r.get(0)?, r.get(1)?)))
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    }

    pub fn delete_user_memory_fact_by_index(&self, uid: i64, one_based_idx: usize) -> bool {
        if one_based_idx == 0 {
            return false;
        }
        let facts = self.list_user_memory_facts(uid);
        let Some((id, _)) = facts.get(one_based_idx - 1) else {
            return false;
        };
        if let Ok(c) = self.conn.lock() {
            return c
                .execute(
                    "DELETE FROM ai_permanent_memory WHERE id=?1 AND user_id=?2 AND scope='user'",
                    params![id, uid],
                )
                .unwrap_or(0)
                > 0;
        }
        false
    }

    pub fn save_user_routine(&self, uid: i64, name: &str, prompt: &str) -> bool {
        let nm: String = name.trim().to_lowercase().chars().take(24).collect();
        let pr: String = prompt.trim().chars().take(1000).collect();
        if uid <= 0 || nm.chars().count() < 2 || pr.chars().count() < 4 {
            return false;
        }
        if let Ok(c) = self.conn.lock() {
            return c
                .execute(
                    "INSERT OR REPLACE INTO user_routines (user_id, name, prompt, created_at) VALUES (?1, ?2, ?3, ?4)",
                    params![uid, nm, pr, now_ts() as f64],
                )
                .is_ok();
        }
        false
    }

    pub fn get_user_routine(&self, uid: i64, name: &str) -> Option<String> {
        let nm = name.trim().to_lowercase();
        let c = self.conn.lock().ok()?;
        c.query_row(
            "SELECT prompt FROM user_routines WHERE user_id=?1 AND lower(name)=?2",
            params![uid, nm],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn list_user_routines(&self, uid: i64) -> Vec<String> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare("SELECT name FROM user_routines WHERE user_id=?1 ORDER BY name LIMIT 10") else {
            return Vec::new();
        };
        stmt.query_map(params![uid], |r| r.get::<_, String>(0))
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    }

    pub fn delete_user_routine(&self, uid: i64, name: &str) -> bool {
        let nm = name.trim().to_lowercase();
        if let Ok(c) = self.conn.lock() {
            return c
                .execute("DELETE FROM user_routines WHERE user_id=?1 AND lower(name)=?2", params![uid, nm])
                .unwrap_or(0)
                > 0;
        }
        false
    }

    pub fn log_core_run(&self, uid: i64, question: &str, steps: i32, tools: &str, outcome: &str, elapsed: f64) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT INTO core_log (ts, uid, question, steps, tools, outcome, elapsed) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![now_ts() as f64, uid, question.chars().take(200).collect::<String>(), steps, tools, outcome, elapsed],
            );
        }
    }

    pub fn core_stats_text(&self) -> String {
        let Ok(c) = self.conn.lock() else { return "خطا در خواندن آمار.".to_string() };
        let Ok(mut stmt) = c.prepare("SELECT question, steps, tools, outcome, elapsed FROM core_log ORDER BY id DESC LIMIT 150") else {
            return "هنوز اجرایی ثبت نشده است.".to_string();
        };
        let rows: Vec<(String, i32, String, String, f64)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, Option<String>>(2)?.unwrap_or_default(), r.get(3)?, r.get(4)?)))
            .map(|it| it.flatten().collect())
            .unwrap_or_default();
        if rows.is_empty() {
            return "هنوز اجرایی از هسته ثبت نشده است.".to_string();
        }
        let n = rows.len() as f64;
        let avg_t = rows.iter().map(|r| r.4).sum::<f64>() / n;
        let avg_s = rows.iter().map(|r| r.1 as f64).sum::<f64>() / n;
        let mut el: Vec<f64> = rows.iter().map(|r| r.4).collect();
        el.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let p50 = el[el.len() / 2];
        let p90 = el[((el.len() * 9) / 10).min(el.len() - 1)];
        let fp_cnt = rows.iter().filter(|r| r.3 == "fast_path").count();
        let mut out = format!(
            "📊 آمار هسته Core v3 ({} اجرا | میانگین {:.1}s | میانه {:.1}s | ۹۰٪ {:.1}s | {:.1} گام | مسیر فوق‌سریع: {}):\n\n",
            rows.len(), avg_t, p50, p90, avg_s, fp_cnt
        );
        for (q, st, tl, oc, el_i) in rows.iter().take(10) {
            out.push_str(&format!("• {} → {} گام ({}) | {} | {:.1}s\n", q.chars().take(45).collect::<String>(), st, if tl.is_empty() { "-" } else { tl }, oc, el_i));
        }
        out
    }

    // ---- Groups (canonical Python columns) ----
    pub fn get_group(&self, chat_id: i64, title: &str) -> GroupSettings {
        if let Ok(c) = self.conn.lock() {
            if let Ok(Some(gs)) = c
                .query_row(
                    "SELECT chat_id, title, username, members_count, owner_id, is_active, is_banned, ai_group_enabled, last_active,
                            lock_link, lock_forward, lock_id, lock_sticker, lock_gif, lock_photo, lock_video,
                            lock_voice, lock_audio, lock_file, lock_video_note, lock_tgservice, lock_badwords,
                            lock_emoji, lock_bot, lock_flood, lock_all, flood_limit, night_lock_start, night_lock_end,
                            required_channel, rules, max_warns, warn_action, welcome_enabled, welcome_text
                     FROM group_settings WHERE chat_id=?1",
                    params![chat_id],
                    |r| {
                        Ok(GroupSettings {
                            chat_id: r.get(0)?,
                            title: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                            username: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                            members_count: r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                            owner_id: r.get::<_, Option<i64>>(4)?.unwrap_or(0),
                            is_active: r.get::<_, Option<i64>>(5)?.unwrap_or(0) != 0,
                            is_banned: r.get::<_, Option<i64>>(6)?.unwrap_or(0) != 0,
                            ai_group_enabled: r.get::<_, Option<i64>>(7)?.unwrap_or(1) != 0,
                            last_active: r.get::<_, Option<f64>>(8)?.unwrap_or(0.0),
                            lock_link: r.get::<_, Option<i64>>(9)?.unwrap_or(0) != 0,
                            lock_forward: r.get::<_, Option<i64>>(10)?.unwrap_or(0) != 0,
                            lock_id: r.get::<_, Option<i64>>(11)?.unwrap_or(0) != 0,
                            lock_sticker: r.get::<_, Option<i64>>(12)?.unwrap_or(0) != 0,
                            lock_gif: r.get::<_, Option<i64>>(13)?.unwrap_or(0) != 0,
                            lock_photo: r.get::<_, Option<i64>>(14)?.unwrap_or(0) != 0,
                            lock_video: r.get::<_, Option<i64>>(15)?.unwrap_or(0) != 0,
                            lock_voice: r.get::<_, Option<i64>>(16)?.unwrap_or(0) != 0,
                            lock_audio: r.get::<_, Option<i64>>(17)?.unwrap_or(0) != 0,
                            lock_file: r.get::<_, Option<i64>>(18)?.unwrap_or(0) != 0,
                            lock_video_note: r.get::<_, Option<i64>>(19)?.unwrap_or(0) != 0,
                            lock_tgservice: r.get::<_, Option<i64>>(20)?.unwrap_or(0) != 0,
                            lock_badwords: r.get::<_, Option<i64>>(21)?.unwrap_or(0) != 0,
                            lock_emoji: r.get::<_, Option<i64>>(22)?.unwrap_or(0) != 0,
                            lock_bot: r.get::<_, Option<i64>>(23)?.unwrap_or(0) != 0,
                            lock_flood: r.get::<_, Option<i64>>(24)?.unwrap_or(0) != 0,
                            lock_all: r.get::<_, Option<i64>>(25)?.unwrap_or(0) != 0,
                            flood_limit: r.get::<_, Option<i32>>(26)?.unwrap_or(6),
                            night_lock_start: r.get::<_, Option<String>>(27)?.unwrap_or_default(),
                            night_lock_end: r.get::<_, Option<String>>(28)?.unwrap_or_default(),
                            required_channel: r.get::<_, Option<String>>(29)?.unwrap_or_default(),
                            rules: r.get::<_, Option<String>>(30)?.unwrap_or_default(),
                            max_warns: r.get::<_, Option<i32>>(31)?.unwrap_or(3),
                            warn_action: r.get::<_, Option<String>>(32)?.unwrap_or_else(|| "mute".to_string()),
                            welcome_enabled: r.get::<_, Option<i64>>(33)?.unwrap_or(1) != 0,
                            welcome_text: r.get::<_, Option<String>>(34)?.unwrap_or_default(),
                        })
                    },
                )
                .optional()
            {
                return gs;
            }
        }
        GroupSettings::default_for(chat_id, title)
    }

    pub fn upsert_group_settings(&self, gs: &GroupSettings) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT INTO group_settings (
                    chat_id, title, username, members_count, owner_id, is_active, is_banned, ai_group_enabled, last_active,
                    lock_link, lock_forward, lock_id, lock_sticker, lock_gif, lock_photo, lock_video,
                    lock_voice, lock_audio, lock_file, lock_video_note, lock_tgservice, lock_badwords,
                    lock_emoji, lock_bot, lock_flood, lock_all, flood_limit, night_lock_start, night_lock_end,
                    required_channel, rules, max_warns, warn_action, welcome_enabled, welcome_text
                 ) VALUES (
                    ?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,
                    ?21,?22,?23,?24,?25,?26,?27,?28,?29,?30,?31,?32,?33,?34,?35
                 )
                 ON CONFLICT(chat_id) DO UPDATE SET
                    title=excluded.title, username=excluded.username, members_count=excluded.members_count,
                    owner_id=excluded.owner_id, is_active=excluded.is_active, is_banned=excluded.is_banned,
                    ai_group_enabled=excluded.ai_group_enabled, last_active=excluded.last_active,
                    lock_link=excluded.lock_link, lock_forward=excluded.lock_forward, lock_id=excluded.lock_id,
                    lock_sticker=excluded.lock_sticker, lock_gif=excluded.lock_gif, lock_photo=excluded.lock_photo,
                    lock_video=excluded.lock_video, lock_voice=excluded.lock_voice, lock_audio=excluded.lock_audio,
                    lock_file=excluded.lock_file, lock_video_note=excluded.lock_video_note,
                    lock_tgservice=excluded.lock_tgservice, lock_badwords=excluded.lock_badwords,
                    lock_emoji=excluded.lock_emoji, lock_bot=excluded.lock_bot, lock_flood=excluded.lock_flood,
                    lock_all=excluded.lock_all, flood_limit=excluded.flood_limit,
                    night_lock_start=excluded.night_lock_start, night_lock_end=excluded.night_lock_end,
                    required_channel=excluded.required_channel, rules=excluded.rules,
                    max_warns=excluded.max_warns, warn_action=excluded.warn_action,
                    welcome_enabled=excluded.welcome_enabled, welcome_text=excluded.welcome_text",
                params![
                    gs.chat_id,
                    gs.title,
                    gs.username,
                    gs.members_count,
                    gs.owner_id,
                    gs.is_active as i64,
                    gs.is_banned as i64,
                    gs.ai_group_enabled as i64,
                    gs.last_active,
                    gs.lock_link as i64,
                    gs.lock_forward as i64,
                    gs.lock_id as i64,
                    gs.lock_sticker as i64,
                    gs.lock_gif as i64,
                    gs.lock_photo as i64,
                    gs.lock_video as i64,
                    gs.lock_voice as i64,
                    gs.lock_audio as i64,
                    gs.lock_file as i64,
                    gs.lock_video_note as i64,
                    gs.lock_tgservice as i64,
                    gs.lock_badwords as i64,
                    gs.lock_emoji as i64,
                    gs.lock_bot as i64,
                    gs.lock_flood as i64,
                    gs.lock_all as i64,
                    gs.flood_limit,
                    gs.night_lock_start,
                    gs.night_lock_end,
                    gs.required_channel,
                    gs.rules,
                    gs.max_warns,
                    gs.warn_action,
                    gs.welcome_enabled as i64,
                    gs.welcome_text
                ],
            );
        }
    }

    /// Preserves local lock/warn/welcome columns when syncing metadata from Neon.
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_group_meta_only(
        &self,
        chat_id: i64,
        title: &str,
        username: &str,
        owner_id: i64,
        is_active: i64,
        is_banned: i64,
        ai_enabled: i64,
        last_active: f64,
    ) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT INTO group_settings (chat_id, title, username, owner_id, is_active, is_banned, ai_group_enabled, last_active)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
                 ON CONFLICT(chat_id) DO UPDATE SET
                   title=excluded.title, username=excluded.username, owner_id=excluded.owner_id,
                   is_active=excluded.is_active, is_banned=excluded.is_banned,
                   ai_group_enabled=excluded.ai_group_enabled, last_active=excluded.last_active",
                params![chat_id, title, username, owner_id, is_active, is_banned, ai_enabled, last_active],
            );
        }
    }

    pub fn add_warn(&self, chat_id: i64, user_id: i64) -> i32 {
        if let Ok(c) = self.conn.lock() {
            let ts = now_ts().to_string();
            let _ = c.execute(
                "INSERT INTO group_warns (chat_id, user_id, warns_count, last_warn_at) VALUES (?1, ?2, 1, ?3)
                 ON CONFLICT(chat_id, user_id) DO UPDATE SET warns_count=COALESCE(warns_count, 0)+1, last_warn_at=excluded.last_warn_at",
                params![chat_id, user_id, ts],
            );
            return c
                .query_row(
                    "SELECT COALESCE(warns_count, 0) FROM group_warns WHERE chat_id=?1 AND user_id=?2",
                    params![chat_id, user_id],
                    |r| r.get(0),
                )
                .unwrap_or(1);
        }
        1
    }

    pub fn get_warns(&self, chat_id: i64, user_id: i64) -> i32 {
        let Ok(c) = self.conn.lock() else { return 0 };
        c.query_row(
            "SELECT COALESCE(warns_count, 0) FROM group_warns WHERE chat_id=?1 AND user_id=?2",
            params![chat_id, user_id],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten()
        .unwrap_or(0)
    }

    pub fn clear_warns(&self, chat_id: i64, user_id: i64) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute("DELETE FROM group_warns WHERE chat_id=?1 AND user_id=?2", params![chat_id, user_id]);
        }
    }

    pub fn add_filter(&self, chat_id: i64, word: &str) {
        let w = word.trim().to_lowercase();
        if w.is_empty() {
            return;
        }
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute("INSERT OR IGNORE INTO group_filters (chat_id, word) VALUES (?1, ?2)", params![chat_id, w]);
        }
    }

    pub fn del_filter(&self, chat_id: i64, word: &str) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute("DELETE FROM group_filters WHERE chat_id=?1 AND word=?2", params![chat_id, word.trim().to_lowercase()]);
        }
    }

    pub fn list_filters(&self, chat_id: i64) -> Vec<String> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare("SELECT word FROM group_filters WHERE chat_id=?1") else { return Vec::new() };
        stmt.query_map(params![chat_id], |r| r.get(0))
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    }

    pub fn track_group_message(&self, chat_id: i64, user_id: i64, msg_id: i64) {
        if chat_id >= 0 {
            return;
        }
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT INTO group_user_messages (chat_id, user_id, msg_id, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![chat_id, user_id, msg_id, now_ts()],
            );
        }
    }

    pub fn take_user_group_msg_ids(&self, chat_id: i64, user_id: i64, limit: usize) -> Vec<i64> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let mut out = Vec::new();
        if let Ok(mut stmt) = c.prepare(
            "SELECT msg_id FROM group_user_messages WHERE chat_id=?1 AND user_id=?2 ORDER BY msg_id DESC LIMIT ?3",
        ) {
            if let Ok(rows) = stmt.query_map(params![chat_id, user_id, limit as i64], |r| r.get::<_, i64>(0)) {
                out = rows.flatten().collect();
            }
        }
        let _ = c.execute("DELETE FROM group_user_messages WHERE chat_id=?1 AND user_id=?2", params![chat_id, user_id]);
        out
    }

    // ---- Price Alerts ----
    pub fn add_price_alert(&self, uid: i64, chat_id: i64, sym: &str, direction: &str, target_val: f64, unit: &str) -> i64 {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT INTO price_alerts (user_id, chat_id, sym, direction, target_val, unit, created_at, active) VALUES (?1,?2,?3,?4,?5,?6,?7,1)",
                params![uid, chat_id, sym.to_uppercase(), direction, target_val, unit, now_ts()],
            );
            return c.last_insert_rowid();
        }
        0
    }

    pub fn list_active_price_alerts(&self, uid: Option<i64>) -> Vec<PriceAlert> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let map_row = |r: &rusqlite::Row<'_>| {
            Ok(PriceAlert {
                id: r.get(0)?,
                user_id: r.get(1)?,
                chat_id: r.get(2)?,
                sym: r.get(3)?,
                direction: r.get(4)?,
                target_val: r.get(5)?,
                unit: r.get(6)?,
            })
        };
        if let Some(u) = uid {
            c.prepare("SELECT id, user_id, chat_id, sym, direction, target_val, unit FROM price_alerts WHERE active=1 AND user_id=?1 ORDER BY id DESC LIMIT 30")
                .ok()
                .and_then(|mut s| s.query_map(params![u], map_row).ok().map(|it| it.flatten().collect()))
                .unwrap_or_default()
        } else {
            c.prepare("SELECT id, user_id, chat_id, sym, direction, target_val, unit FROM price_alerts WHERE active=1 LIMIT 200")
                .ok()
                .and_then(|mut s| s.query_map([], map_row).ok().map(|it| it.flatten().collect()))
                .unwrap_or_default()
        }
    }

    pub fn deactivate_price_alert(&self, id: i64) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute("UPDATE price_alerts SET active=0 WHERE id=?1", params![id]);
        }
    }

    pub fn delete_price_alert(&self, id: i64, uid: i64) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute("DELETE FROM price_alerts WHERE id=?1 AND user_id=?2", params![id, uid]);
        }
    }

    // ---- Reminders & Focus Timers ----
    pub fn add_reminder(&self, uid: i64, chat_id: i64, note: &str, due_ts: f64) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT INTO user_reminders (user_id, chat_id, note, due_ts, sent, created_at) VALUES (?1,?2,?3,?4,0,?5)",
                params![uid, chat_id, note, due_ts, now_ts().to_string()],
            );
        }
    }

    pub fn take_due_reminders(&self) -> Vec<DueReminder> {
        let now = now_ts() as f64;
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let due: Vec<DueReminder> = c
            .prepare("SELECT id, user_id, chat_id, note FROM user_reminders WHERE sent=0 AND due_ts <= ?1")
            .ok()
            .and_then(|mut s| {
                s.query_map(params![now], |r| {
                    Ok(DueReminder {
                        id: r.get(0)?,
                        user_id: r.get(1)?,
                        chat_id: r.get(2)?,
                        note: r.get(3)?,
                    })
                })
                .ok()
                .map(|it| it.flatten().collect())
            })
            .unwrap_or_default();
        for rm in &due {
            let _ = c.execute("UPDATE user_reminders SET sent=1 WHERE id=?1", params![rm.id]);
        }
        due
    }

    pub fn count_pending_reminders(&self, uid: i64) -> i64 {
        self.conn
            .lock()
            .ok()
            .and_then(|c| c.query_row("SELECT COUNT(*) FROM user_reminders WHERE user_id=?1 AND sent=0", params![uid], |r| r.get(0)).ok())
            .unwrap_or(0)
    }

    // ---- Anonymous tokens ----
    pub fn get_or_create_anon_token(&self, uid: i64) -> String {
        if let Ok(c) = self.conn.lock() {
            if let Ok(Some(t)) = c.query_row("SELECT token FROM anon_tokens WHERE user_id=?1", params![uid], |r| r.get::<_, String>(0)).optional() {
                return t;
            }
            let tok: String = (0..10)
                .map(|_| {
                    let cs = b"abcdefghijklmnopqrstuvwxyz0123456789";
                    cs[rand::thread_rng().gen_range(0..cs.len())] as char
                })
                .collect();
            let _ = c.execute("INSERT OR REPLACE INTO anon_tokens (token, user_id) VALUES (?1, ?2)", params![tok, uid]);
            return tok;
        }
        String::new()
    }

    pub fn resolve_anon_token(&self, tok: &str) -> Option<i64> {
        let c = self.conn.lock().ok()?;
        c.query_row("SELECT user_id FROM anon_tokens WHERE token=?1", params![tok], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    // ---- Feedbacks ----
    pub fn add_feedback(&self, uid: i64, uname: &str, text: &str) -> i64 {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT INTO feedbacks (user_id, username, msg_id, text, created_at, status) VALUES (?1,?2,0,?3,?4,'pending')",
                params![uid, uname, text, now_ts().to_string()],
            );
            return c.last_insert_rowid();
        }
        0
    }

    // ---- URL stash ----
    pub fn stash_url(&self, url: &str) -> String {
        let key = &uuid::Uuid::new_v4().simple().to_string()[..10];
        if let Ok(mut map) = self.url_stash.lock() {
            if map.len() > 1000 {
                map.clear();
            }
            map.insert(key.to_string(), url.to_string());
        }
        key.to_string()
    }

    pub fn recall_url(&self, key: &str) -> Option<String> {
        self.url_stash.lock().ok()?.get(key).cloned()
    }

    // ---- Challenges ----
    pub fn join_challenge(&self, chid: &str, uid: i64, uname: &str) -> (bool, i64) {
        let Ok(c) = self.conn.lock() else { return (false, 0) };
        let inserted = c
            .execute(
                "INSERT OR IGNORE INTO challenge_participants (challenge_id, user_id, username, joined_at) VALUES (?1,?2,?3,?4)",
                params![chid, uid, uname, now_ts().to_string()],
            )
            .unwrap_or(0)
            > 0;
        let cnt: i64 = c
            .query_row("SELECT COUNT(*) FROM challenge_participants WHERE challenge_id=?1", params![chid], |r| r.get(0))
            .unwrap_or(0);
        (inserted, cnt)
    }

    /// Upserts user fields synced from cloud WITHOUT clobbering local-only columns
    /// (`downloads`, `messages`, `selected_image_model`, `selected_tts_voice`).
    pub fn upsert_user_from_cloud(&self, id: i64, u: &str, s: i64, b: i64, ls: f64, model: &str) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT INTO users (id, u, s, b, last_spin, selected_ai_model) VALUES (?1,?2,?3,?4,?5,?6)
                 ON CONFLICT(id) DO UPDATE SET
                   u = excluded.u,
                   s = excluded.s,
                   b = excluded.b,
                   last_spin = excluded.last_spin,
                   selected_ai_model = CASE WHEN excluded.selected_ai_model != '' THEN excluded.selected_ai_model ELSE users.selected_ai_model END",
                params![id, u, s, b, ls, model],
            );
        }
    }

    pub fn export_users_for_sync(&self) -> Vec<(i64, String, i64, i64, f64, String)> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare("SELECT id, u, s, b, last_spin, selected_ai_model FROM users") else {
            return Vec::new();
        };
        stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                r.get::<_, Option<i64>>(2)?.unwrap_or(0),
                r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                r.get::<_, Option<f64>>(4)?.unwrap_or(0.0),
                r.get::<_, Option<String>>(5)?.unwrap_or_default(),
            ))
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    pub fn export_cfg_for_sync(&self) -> Vec<(String, String)> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare("SELECT k, v FROM cfg") else { return Vec::new() };
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    }

    #[allow(clippy::type_complexity)]
    pub fn export_group_meta_for_sync(&self) -> Vec<(i64, String, String, i64, i64, i64, i64, f64)> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare(
            "SELECT chat_id, COALESCE(title,''), COALESCE(username,''), COALESCE(owner_id,0), \
             COALESCE(is_active,0), COALESCE(is_banned,0), COALESCE(ai_group_enabled,1), COALESCE(last_active,0) \
             FROM group_settings",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
            ))
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    pub fn export_ghost_bans_for_sync(&self) -> Vec<(i64, String, i64, i64)> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare(
            "SELECT user_id, COALESCE(reason,''), COALESCE(banned_at,0), COALESCE(banned_by,0) FROM ghost_banned_users",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    }

    pub fn export_user_states_for_sync(&self) -> Vec<(i64, String, String)> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) =
            c.prepare("SELECT user_id, COALESCE(state,''), COALESCE(data,'') FROM user_state")
        else {
            return Vec::new();
        };
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    }

    pub fn export_reminders_for_sync(&self) -> Vec<(i64, i64, i64, String, f64, i64, String)> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare(
            "SELECT id, COALESCE(user_id,0), COALESCE(chat_id,0), COALESCE(note,''), \
             COALESCE(due_ts,0), COALESCE(sent,0), COALESCE(created_at,'') FROM user_reminders",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    #[allow(clippy::type_complexity)]
    pub fn export_price_alerts_for_sync(&self) -> Vec<(i64, i64, i64, String, String, f64, String, i64, i64)> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare(
            "SELECT id, COALESCE(user_id,0), COALESCE(chat_id,0), COALESCE(sym,''), \
             COALESCE(direction,''), COALESCE(target_val,0), COALESCE(unit,'IRT'), \
             COALESCE(created_at,0), COALESCE(active,1) FROM price_alerts",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
            ))
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    #[allow(clippy::type_complexity)]
    pub fn export_permanent_memory_for_sync(&self) -> Vec<(i64, String, i64, i64, String, String, i64, f64)> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare(
            "SELECT id, COALESCE(scope,'user'), COALESCE(chat_id,0), COALESCE(user_id,0), \
             COALESCE(category,''), COALESCE(key_fact,''), COALESCE(importance,1), COALESCE(created_at,0) \
             FROM ai_permanent_memory",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
            ))
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    pub fn export_ai_group_rules_for_sync(&self) -> Vec<(i64, String, i64, String)> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare(
            "SELECT chat_id, COALESCE(rules,''), COALESCE(set_by,0), COALESCE(updated_at,'') FROM ai_group_rules",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    }

    #[allow(clippy::type_complexity)]
    pub fn export_stolen_media_for_sync(&self) -> Vec<(String, String, String, String, String, String, String, f64, i64, String)> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare(
            "SELECT COALESCE(uid,''), COALESCE(bot,''), COALESCE(fid,''), COALESCE(kind,''), \
             COALESCE(emoji,''), COALESCE(pack,''), COALESCE(ctx,''), COALESCE(seen,0), \
             COALESCE(uses,0), COALESCE(ocr,'') FROM stolen_media",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
                r.get(9)?,
            ))
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_reminder_from_cloud(
        &self,
        id: i64,
        uid: i64,
        chat_id: i64,
        note: &str,
        due_ts: f64,
        sent: i64,
        created_at: &str,
    ) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT INTO user_reminders (id, user_id, chat_id, note, due_ts, sent, created_at) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7) \
                 ON CONFLICT(id) DO UPDATE SET note=excluded.note, due_ts=excluded.due_ts, sent=excluded.sent",
                params![id, uid, chat_id, note, due_ts, sent, created_at],
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_price_alert_from_cloud(
        &self,
        id: i64,
        uid: i64,
        chat_id: i64,
        sym: &str,
        direction: &str,
        target_val: f64,
        unit: &str,
        created_at: i64,
        active: i64,
    ) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT INTO price_alerts (id, user_id, chat_id, sym, direction, target_val, unit, created_at, active) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9) \
                 ON CONFLICT(id) DO UPDATE SET active=excluded.active, target_val=excluded.target_val",
                params![id, uid, chat_id, sym, direction, target_val, unit, created_at, active],
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_stolen_media_from_cloud(
        &self,
        uid: &str,
        bot: &str,
        fid: &str,
        kind: &str,
        emoji: &str,
        pack: &str,
        ctx: &str,
        seen: f64,
        uses: i64,
        ocr: &str,
    ) {
        if uid.is_empty() || bot.is_empty() {
            return;
        }
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT INTO stolen_media (uid, bot, fid, kind, emoji, pack, ctx, seen, uses, ocr) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10) \
                 ON CONFLICT(uid, bot) DO UPDATE SET fid=excluded.fid, emoji=excluded.emoji, pack=excluded.pack, \
                 ctx=excluded.ctx, seen=excluded.seen, uses=excluded.uses, ocr=excluded.ocr",
                params![uid, bot, fid, kind, emoji, pack, ctx, seen, uses, ocr],
            );
        }
    }

    pub fn export_table_rows_json(&self, table: &str) -> Vec<serde_json::Value> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let allowed = [
            "cfg",
            "users",
            "group_settings",
            "ghost_banned_users",
            "ai_permanent_memory",
            "ai_group_rules",
        ];
        if !allowed.contains(&table) {
            return Vec::new();
        }
        let sql = format!("SELECT * FROM {}", table);
        let Ok(mut stmt) = c.prepare(&sql) else { return Vec::new() };
        let col_names: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
        let Ok(rows) = stmt.query_map([], |row| {
            let mut map = serde_json::Map::new();
            for (i, name) in col_names.iter().enumerate() {
                let v = match row.get_ref(i)? {
                    rusqlite::types::ValueRef::Null => serde_json::Value::Null,
                    rusqlite::types::ValueRef::Integer(n) => serde_json::json!(n),
                    rusqlite::types::ValueRef::Real(f) => serde_json::json!(f),
                    rusqlite::types::ValueRef::Text(b) => {
                        serde_json::Value::String(String::from_utf8_lossy(b).into_owned())
                    }
                    rusqlite::types::ValueRef::Blob(b) => {
                        serde_json::Value::String(format!("<blob:{}B>", b.len()))
                    }
                };
                map.insert(name.clone(), v);
            }
            Ok(serde_json::Value::Object(map))
        }) else {
            return Vec::new();
        };
        rows.flatten().collect()
    }

    // ---- Interactive Clarifications (Clarify) ----
    pub fn save_clarification(&self, rec: &PendingClarification) -> bool {
        let Ok(c) = self.conn.lock() else { return false };
        let opts_json = serde_json::to_string(&rec.options).unwrap_or_else(|_| "[]".to_string());
        let cutoff = now_ts() as f64 - 900.0;
        let _ = c.execute("DELETE FROM pending_clarifications WHERE created_at < ?1", params![cutoff]);
        c.execute(
            "INSERT OR REPLACE INTO pending_clarifications \
             (token, chat_id, user_id, orig_msg_id, clar_msg_id, original_prompt, question, options_json, context_summary, scope, is_group, created_at) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            params![
                rec.token,
                rec.chat_id,
                rec.user_id,
                rec.orig_msg_id,
                rec.clar_msg_id,
                rec.original_prompt,
                rec.question,
                opts_json,
                rec.context_summary,
                rec.scope,
                if rec.is_group { 1i64 } else { 0i64 },
                rec.created_at,
            ],
        )
        .is_ok()
    }

    pub fn set_clarification_msg_id(&self, token: &str, clar_msg_id: i64) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "UPDATE pending_clarifications SET clar_msg_id=?1 WHERE token=?2",
                params![clar_msg_id, token],
            );
        }
    }

    pub fn get_clarification(&self, token: &str) -> Option<PendingClarification> {
        let c = self.conn.lock().ok()?;
        let cutoff = now_ts() as f64 - 900.0;
        c.query_row(
            "SELECT token, chat_id, user_id, orig_msg_id, clar_msg_id, original_prompt, question, options_json, \
                    COALESCE(context_summary, ''), COALESCE(scope, 'pv'), is_group, created_at \
             FROM pending_clarifications WHERE token=?1 AND created_at >= ?2",
            params![token, cutoff],
            |r| {
                let oj: String = r.get(7)?;
                let options: Vec<String> = serde_json::from_str(&oj).unwrap_or_default();
                Ok(PendingClarification {
                    token: r.get(0)?,
                    chat_id: r.get(1)?,
                    user_id: r.get(2)?,
                    orig_msg_id: r.get(3)?,
                    clar_msg_id: r.get(4)?,
                    original_prompt: r.get(5)?,
                    question: r.get(6)?,
                    options,
                    context_summary: r.get(8)?,
                    scope: r.get(9)?,
                    is_group: r.get::<_, i64>(10)? != 0,
                    created_at: r.get(11)?,
                })
            },
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn consume_clarification(&self, token: &str) -> Option<PendingClarification> {
        let rec = self.get_clarification(token);
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute("DELETE FROM pending_clarifications WHERE token=?1", params![token]);
        }
        rec
    }

    pub fn find_clarification_by_msg(&self, chat_id: i64, clar_msg_id: i64, user_id: i64) -> Option<PendingClarification> {
        let tok: Option<String> = {
            let c = self.conn.lock().ok()?;
            let cutoff = now_ts() as f64 - 900.0;
            c.query_row(
                "SELECT token FROM pending_clarifications WHERE chat_id=?1 AND clar_msg_id=?2 AND user_id=?3 AND created_at >= ?4 LIMIT 1",
                params![chat_id, clar_msg_id, user_id, cutoff],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
        };
        tok.and_then(|t| self.get_clarification(&t))
    }

    // ---- Self-Forging Dynamic Tools (agent_forged_tools) ----
    pub fn save_forged_tool(&self, rec: &ForgedToolRec) -> bool {
        let Ok(c) = self.conn.lock() else { return false };
        c.execute(
            "INSERT OR REPLACE INTO agent_forged_tools \
             (name, title_fa, description, params_hint, triggers, code, created_by, uses, created_at, updated_at) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![
                rec.name,
                rec.title_fa,
                rec.description,
                rec.params_hint,
                rec.triggers,
                rec.code,
                rec.created_by,
                rec.uses,
                rec.created_at,
                rec.updated_at,
            ],
        )
        .is_ok()
    }

    pub fn get_forged_tool(&self, name: &str) -> Option<ForgedToolRec> {
        let nm = name.trim().to_lowercase();
        let nm = nm.strip_prefix("forged_").unwrap_or(&nm);
        let c = self.conn.lock().ok()?;
        c.query_row(
            "SELECT name, title_fa, description, params_hint, COALESCE(triggers, ''), code, created_by, uses, created_at, updated_at \
             FROM agent_forged_tools WHERE name=?1",
            params![nm],
            |r| {
                Ok(ForgedToolRec {
                    name: r.get(0)?,
                    title_fa: r.get(1)?,
                    description: r.get(2)?,
                    params_hint: r.get(3)?,
                    triggers: r.get(4)?,
                    code: r.get(5)?,
                    created_by: r.get(6)?,
                    uses: r.get(7)?,
                    created_at: r.get(8)?,
                    updated_at: r.get(9)?,
                })
            },
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn list_forged_tools(&self) -> Vec<ForgedToolRec> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare(
            "SELECT name, title_fa, description, params_hint, COALESCE(triggers, ''), code, created_by, uses, created_at, updated_at \
             FROM agent_forged_tools ORDER BY uses DESC, name ASC LIMIT 80",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], |r| {
            Ok(ForgedToolRec {
                name: r.get(0)?,
                title_fa: r.get(1)?,
                description: r.get(2)?,
                params_hint: r.get(3)?,
                triggers: r.get(4)?,
                code: r.get(5)?,
                created_by: r.get(6)?,
                uses: r.get(7)?,
                created_at: r.get(8)?,
                updated_at: r.get(9)?,
            })
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    pub fn inc_forged_tool_use(&self, name: &str) {
        let nm = name.trim().to_lowercase();
        let nm = nm.strip_prefix("forged_").unwrap_or(&nm);
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "UPDATE agent_forged_tools SET uses = uses + 1, updated_at=?1 WHERE name=?2",
                params![now_ts() as f64, nm],
            );
        }
    }

    pub fn delete_forged_tool(&self, name: &str) -> bool {
        let nm = name.trim().to_lowercase();
        let nm = nm.strip_prefix("forged_").unwrap_or(&nm);
        let Ok(c) = self.conn.lock() else { return false };
        c.execute("DELETE FROM agent_forged_tools WHERE name=?1", params![nm])
            .unwrap_or(0)
            > 0
    }

    // ---- Group Management v2 (GM2) & Super-Admin Helpers ----

    pub fn get_gm2_cfg(&self, chat_id: i64) -> serde_json::Value {
        let Ok(c) = self.conn.lock() else {
            return serde_json::json!({});
        };
        c.query_row(
            "SELECT data FROM gm2_cfg WHERE chat_id = ?1",
            params![chat_id],
            |r| r.get::<_, String>(0),
        )
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .filter(|v| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}))
    }

    pub fn set_gm2_cfg(&self, chat_id: i64, cfg: &serde_json::Value) {
        let raw = serde_json::to_string(cfg).unwrap_or_else(|_| "{}".to_string());
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT INTO gm2_cfg (chat_id, data) VALUES (?1, ?2) \
                 ON CONFLICT(chat_id) DO UPDATE SET data = excluded.data",
                params![chat_id, raw],
            );
        }
    }

    pub fn set_gm2_rank(&self, chat_id: i64, user_id: i64, rank: i32, expires_at: f64) {
        let rank_key = rank.to_string();
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "DELETE FROM gm2_ranks WHERE chat_id = ?1 AND user_id = ?2",
                params![chat_id, user_id],
            );
            if rank > 0 {
                let _ = c.execute(
                    "INSERT OR REPLACE INTO gm2_ranks (chat_id, user_id, rank, until_ts, by_uid, created_at) \
                     VALUES (?1, ?2, ?3, ?4, 0, ?5)",
                    params![chat_id, user_id, rank_key, expires_at, now_ts() as f64],
                );
            }
        }
    }

    pub fn get_gm2_rank(&self, chat_id: i64, user_id: i64) -> i32 {
        let Ok(c) = self.conn.lock() else { return 0 };
        let now = now_ts() as f64;
        let Ok(mut stmt) = c.prepare(
            "SELECT rank, COALESCE(until_ts, 0) FROM gm2_ranks WHERE chat_id = ?1 AND user_id = ?2",
        ) else {
            return 0;
        };
        let rows: Vec<(String, f64)> = stmt
            .query_map(params![chat_id, user_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .map(|it| it.flatten().collect())
            .unwrap_or_default();
        drop(stmt);

        let mut best = 0i32;
        for (rk, until) in rows {
            if until > 0.0 && until <= now {
                let _ = c.execute(
                    "DELETE FROM gm2_ranks WHERE chat_id = ?1 AND user_id = ?2 AND rank = ?3",
                    params![chat_id, user_id, rk],
                );
                continue;
            }
            let level = match rk.trim().to_ascii_lowercase().as_str() {
                "6" | "boss" => 6,
                "5" | "creator" => 5,
                "4" | "owner" => 4,
                "3" | "admin" => 3,
                "2" | "mod" => 2,
                "1" | "vip" | "exempt" => 1,
                other => other.parse::<i32>().unwrap_or(0).clamp(0, 6),
            };
            if level > best {
                best = level;
            }
        }
        best
    }

    pub fn list_gm2_ranks(&self, chat_id: i64) -> Vec<(i64, i32, f64)> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let now = now_ts() as f64;
        let Ok(mut stmt) = c.prepare(
            "SELECT user_id, rank, COALESCE(until_ts, 0) FROM gm2_ranks WHERE chat_id = ?1",
        ) else {
            return Vec::new();
        };
        stmt.query_map(params![chat_id], |r| {
            let uid: i64 = r.get(0)?;
            let rk: String = r.get(1)?;
            let until: f64 = r.get(2)?;
            Ok((uid, rk, until))
        })
        .map(|it| {
            it.flatten()
                .filter(|(_, _, until)| *until <= 0.0 || *until > now)
                .map(|(uid, rk, until)| {
                    let level = match rk.trim().to_ascii_lowercase().as_str() {
                        "6" | "boss" => 6,
                        "5" | "creator" => 5,
                        "4" | "owner" => 4,
                        "3" | "admin" => 3,
                        "2" | "mod" => 2,
                        "1" | "vip" | "exempt" => 1,
                        other => other.parse::<i32>().unwrap_or(0).clamp(0, 6),
                    };
                    (uid, level, until)
                })
                .filter(|(_, lv, _)| *lv > 0)
                .collect()
        })
        .unwrap_or_default()
    }

    pub fn inc_gm2_stat(&self, chat_id: i64, user_id: i64, day_key: &str) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT INTO gm2_stats (chat_id, user_id, day, n) VALUES (?1, ?2, ?3, 1) \
                 ON CONFLICT(chat_id, user_id, day) DO UPDATE SET n = n + 1",
                params![chat_id, user_id, day_key],
            );
        }
    }

    pub fn top_gm2_stats(&self, chat_id: i64, since_day: Option<&str>, limit: usize) -> Vec<(i64, i64)> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let lim = limit.max(1) as i64;
        if let Some(day) = since_day {
            let Ok(mut stmt) = c.prepare(
                "SELECT user_id, SUM(n) AS tot FROM gm2_stats \
                 WHERE chat_id = ?1 AND day >= ?2 GROUP BY user_id ORDER BY tot DESC LIMIT ?3",
            ) else {
                return Vec::new();
            };
            stmt.query_map(params![chat_id, day, lim], |r| Ok((r.get(0)?, r.get(1)?)))
                .map(|it| it.flatten().collect())
                .unwrap_or_default()
        } else {
            let Ok(mut stmt) = c.prepare(
                "SELECT user_id, SUM(n) AS tot FROM gm2_stats \
                 WHERE chat_id = ?1 GROUP BY user_id ORDER BY tot DESC LIMIT ?2",
            ) else {
                return Vec::new();
            };
            stmt.query_map(params![chat_id, lim], |r| Ok((r.get(0)?, r.get(1)?)))
                .map(|it| it.flatten().collect())
                .unwrap_or_default()
        }
    }

    pub fn inc_gm2_adds(&self, chat_id: i64, inviter_id: i64, delta: i64) -> i64 {
        let Ok(c) = self.conn.lock() else { return 0 };
        let _ = c.execute(
            "INSERT INTO gm2_adds (chat_id, user_id, n) VALUES (?1, ?2, ?3) \
             ON CONFLICT(chat_id, user_id) DO UPDATE SET n = MAX(0, n + excluded.n)",
            params![chat_id, inviter_id, delta.max(0)],
        );
        c.query_row(
            "SELECT COALESCE(n, 0) FROM gm2_adds WHERE chat_id = ?1 AND user_id = ?2",
            params![chat_id, inviter_id],
            |r| r.get(0),
        )
        .unwrap_or(0)
    }

    pub fn get_gm2_adds(&self, chat_id: i64, user_id: i64) -> i64 {
        let Ok(c) = self.conn.lock() else { return 0 };
        c.query_row(
            "SELECT COALESCE(n, 0) FROM gm2_adds WHERE chat_id = ?1 AND user_id = ?2",
            params![chat_id, user_id],
            |r| r.get(0),
        )
        .unwrap_or(0)
    }

    pub fn reset_gm2_adds(&self, chat_id: i64) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute("DELETE FROM gm2_adds WHERE chat_id = ?1", params![chat_id]);
        }
    }

    pub fn upsert_gm2_user(&self, _chat_id: i64, user_id: i64, username: &str, full_name: &str) {
        let now = now_ts() as f64;
        let clean_un = username.trim().trim_start_matches('@').to_ascii_lowercase();
        let (first, last) = match full_name.trim().split_once(' ') {
            Some((a, b)) => (a.to_string(), b.trim().to_string()),
            None => (full_name.trim().to_string(), String::new()),
        };
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT INTO gm2_users (user_id, username, first_name, last_name, is_premium, first_seen, last_seen) \
                 VALUES (?1, ?2, ?3, ?4, 0, ?5, ?5) \
                 ON CONFLICT(user_id) DO UPDATE SET \
                   username = CASE WHEN excluded.username != '' THEN excluded.username ELSE gm2_users.username END, \
                   first_name = CASE WHEN excluded.first_name != '' THEN excluded.first_name ELSE gm2_users.first_name END, \
                   last_name = CASE WHEN excluded.last_name != '' THEN excluded.last_name ELSE gm2_users.last_name END, \
                   last_seen = excluded.last_seen",
                params![user_id, clean_un, first, last, now],
            );
        }
    }

    pub fn resolve_gm2_username(&self, _chat_id: i64, username: &str) -> Option<i64> {
        let clean_un = username.trim().trim_start_matches('@').to_ascii_lowercase();
        if clean_un.is_empty() {
            return None;
        }
        let c = self.conn.lock().ok()?;
        c.query_row(
            "SELECT user_id FROM gm2_users WHERE LOWER(username) = ?1 ORDER BY last_seen DESC LIMIT 1",
            params![clean_un],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn set_gm2_reply(&self, chat_id: i64, trigger: &str, reply: &str) {
        let trig = trigger.trim().to_lowercase();
        if trig.is_empty() {
            return;
        }
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT INTO gm2_replies (chat_id, trig, resp) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(chat_id, trig) DO UPDATE SET resp = excluded.resp",
                params![chat_id, trig, reply.trim()],
            );
        }
    }

    pub fn del_gm2_reply(&self, chat_id: i64, trigger: &str) -> bool {
        let trig = trigger.trim().to_lowercase();
        let Ok(c) = self.conn.lock() else { return false };
        c.execute(
            "DELETE FROM gm2_replies WHERE chat_id = ?1 AND trig = ?2",
            params![chat_id, trig],
        )
        .unwrap_or(0)
            > 0
    }

    pub fn list_gm2_replies(&self, chat_id: i64) -> Vec<(String, String)> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare(
            "SELECT trig, resp FROM gm2_replies WHERE chat_id = ?1 ORDER BY trig ASC LIMIT 80",
        ) else {
            return Vec::new();
        };
        stmt.query_map(params![chat_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    }

    pub fn match_gm2_reply(&self, chat_id: i64, text: &str) -> Option<String> {
        let low = text.trim().to_lowercase();
        if low.is_empty() {
            return None;
        }
        let c = self.conn.lock().ok()?;
        c.query_row(
            "SELECT resp FROM gm2_replies WHERE chat_id = ?1 AND trig = ?2 LIMIT 1",
            params![chat_id, low],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn set_group_title(&self, chat_id: i64, user_id: i64, title: &str) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT INTO user_group_titles (chat_id, user_id, title, updated_at) VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT(chat_id, user_id) DO UPDATE SET title = excluded.title, updated_at = excluded.updated_at",
                params![chat_id, user_id, title.trim(), now_ts()],
            );
        }
    }

    pub fn del_group_title(&self, chat_id: i64, user_id: i64) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "DELETE FROM user_group_titles WHERE chat_id = ?1 AND user_id = ?2",
                params![chat_id, user_id],
            );
        }
    }

    pub fn get_group_title(&self, chat_id: i64, user_id: i64) -> Option<String> {
        let c = self.conn.lock().ok()?;
        c.query_row(
            "SELECT title FROM user_group_titles WHERE chat_id = ?1 AND user_id = ?2",
            params![chat_id, user_id],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn log_group_mod(&self, chat_id: i64, actor_id: i64, target_id: i64, action: &str, reason: &str) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT INTO group_mod_log (chat_id, user_id, action, until_ts, by_uid, reason, created_at) \
                 VALUES (?1, ?2, ?3, 0, ?4, ?5, ?6)",
                params![chat_id, target_id, action, actor_id, reason, now_ts() as f64],
            );
        }
    }

    #[allow(clippy::type_complexity)]
    pub fn list_group_mod_log(&self, chat_id: i64, limit: usize) -> Vec<(i64, i64, i64, String, String, String)> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let lim = limit.max(1) as i64;
        let sql = if chat_id == 0 {
            "SELECT chat_id, COALESCE(by_uid,0), COALESCE(user_id,0), COALESCE(action,''), COALESCE(reason,''), CAST(COALESCE(created_at,0) AS TEXT) \
             FROM group_mod_log ORDER BY id DESC LIMIT ?1"
        } else {
            "SELECT chat_id, COALESCE(by_uid,0), COALESCE(user_id,0), COALESCE(action,''), COALESCE(reason,''), CAST(COALESCE(created_at,0) AS TEXT) \
             FROM group_mod_log WHERE chat_id = ?2 ORDER BY id DESC LIMIT ?1"
        };
        let Ok(mut stmt) = c.prepare(sql) else {
            return Vec::new();
        };
        let mapper = |r: &rusqlite::Row<'_>| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
        };
        if chat_id == 0 {
            stmt.query_map(params![lim], mapper)
                .map(|it| it.flatten().collect())
                .unwrap_or_default()
        } else {
            stmt.query_map(params![lim, chat_id], mapper)
                .map(|it| it.flatten().collect())
                .unwrap_or_default()
        }
    }

    pub fn list_groups(&self, limit: usize) -> Vec<(i64, String, i64, i64)> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare(
            "SELECT chat_id, COALESCE(title,''), COALESCE(is_active,0), COALESCE(is_banned,0) \
             FROM group_settings ORDER BY last_active DESC LIMIT ?1",
        ) else {
            return Vec::new();
        };
        stmt.query_map(params![limit.max(1) as i64], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    pub fn list_user_admin_groups(&self, uid: i64) -> Vec<(i64, String)> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare(
            "SELECT g.chat_id, COALESCE(g.title,'') FROM group_settings g \
             LEFT JOIN gm2_ranks r ON r.chat_id = g.chat_id AND r.user_id = ?1 \
             WHERE g.owner_id = ?1 OR r.user_id IS NOT NULL \
             GROUP BY g.chat_id ORDER BY g.last_active DESC LIMIT 30",
        ) else {
            return Vec::new();
        };
        stmt.query_map(params![uid], |r| Ok((r.get(0)?, r.get(1)?)))
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    }

    pub fn list_pending_feedbacks(&self, limit: usize) -> Vec<(i64, i64, String, String, String)> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare(
            "SELECT id, COALESCE(user_id,0), COALESCE(username,''), COALESCE(text,''), COALESCE(created_at,'') \
             FROM feedbacks WHERE COALESCE(status,'pending') = 'pending' ORDER BY id DESC LIMIT ?1",
        ) else {
            return Vec::new();
        };
        stmt.query_map(params![limit.max(1) as i64], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    pub fn mark_feedback_replied(&self, fb_id: i64, reply: &str) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "UPDATE feedbacks SET reply = ?1, status = 'replied' WHERE id = ?2",
                params![reply.trim(), fb_id],
            );
        }
    }

    pub fn add_appeal(&self, uid: i64, username: &str, text: &str) -> i64 {
        let Ok(c) = self.conn.lock() else { return 0 };
        let _ = c.execute(
            "INSERT INTO appeals (user_id, username, text, created_at, status) VALUES (?1, ?2, ?3, ?4, 'pending')",
            params![uid, username, text.trim(), now_ts().to_string()],
        );
        c.last_insert_rowid()
    }

    pub fn list_pending_appeals(&self, limit: usize) -> Vec<(i64, i64, String, String)> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare(
            "SELECT id, COALESCE(user_id,0), COALESCE(username,''), COALESCE(text,'') \
             FROM appeals WHERE COALESCE(status,'pending') = 'pending' ORDER BY id DESC LIMIT ?1",
        ) else {
            return Vec::new();
        };
        stmt.query_map(params![limit.max(1) as i64], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    pub fn resolve_appeal(&self, app_id: i64, status: &str) -> Option<i64> {
        let c = self.conn.lock().ok()?;
        let uid: Option<i64> = c
            .query_row(
                "SELECT user_id FROM appeals WHERE id = ?1",
                params![app_id],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        let _ = c.execute(
            "UPDATE appeals SET status = ?1 WHERE id = ?2",
            params![status, app_id],
        );
        uid
    }

    pub fn set_vip_override(&self, uid: i64, is_vip: bool, dl_limit: i64, img_limit: i64) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT INTO user_quota_override (user_id, is_vip, custom_dl_mb, custom_img_limit, note, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, '', ?5) \
                 ON CONFLICT(user_id) DO UPDATE SET is_vip=excluded.is_vip, custom_dl_mb=excluded.custom_dl_mb, \
                 custom_img_limit=excluded.custom_img_limit, updated_at=excluded.updated_at",
                params![uid, if is_vip { 1i64 } else { 0i64 }, dl_limit, img_limit, now_ts() as f64],
            );
        }
    }

    pub fn is_vip(&self, uid: i64) -> bool {
        let Ok(c) = self.conn.lock() else { return false };
        c.query_row(
            "SELECT COALESCE(is_vip, 0) FROM user_quota_override WHERE user_id = ?1",
            params![uid],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0)
            != 0
    }

    pub fn reset_user_daily_quota(&self, uid: i64) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute("DELETE FROM user_daily_quota WHERE user_id = ?1", params![uid]);
        }
    }

    pub fn checkpoint_wal(&self) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute_batch("PRAGMA wal_checkpoint(PASSIVE);");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sqlite_cfg_sentinel_and_owner_protection() {
        let s = Store::open_memory().unwrap();
        assert_eq!(s.get_cfg("ai_global_rules", "FALLBACK"), "FALLBACK");
        s.set_cfg("ai_global_rules", "CUSTOM");
        assert_eq!(s.get_cfg("ai_global_rules", "FALLBACK"), "CUSTOM");
        s.clear_cfg_with_sentinel("ai_global_rules");
        assert_eq!(s.get_cfg("ai_global_rules", "EMPTY"), "EMPTY");

        assert!(!s.ban_and_purge_user(7243980602, 7243980602));
        assert!(!s.is_banned(7243980602, 7243980602));
        assert!(s.ban_and_purge_user(12345, 7243980602));
        assert!(s.is_banned(12345, 7243980602));
        s.unban_user(12345);
        assert!(!s.is_banned(12345, 7243980602));
    }

    #[test]
    fn test_group_meta_sync_preserves_locks() {
        let s = Store::open_memory().unwrap();
        let mut gs = GroupSettings::default_for(-1001, "G");
        gs.lock_link = true;
        gs.max_warns = 5;
        gs.is_active = true;
        s.upsert_group_settings(&gs);
        s.upsert_group_meta_only(-1001, "G-new", "g_user", 111, 1, 0, 1, 999.0);
        let after = s.get_group(-1001, "");
        assert_eq!(after.title, "G-new");
        assert!(after.lock_link);
        assert_eq!(after.max_warns, 5);
    }

    #[test]
    fn test_temp_ghost_ban_expiry() {
        let s = Store::open_memory().unwrap();
        assert_eq!(s.temp_ghost_ban(7243980602, 5, "x", 7243980602), 0);
        let until = s.temp_ghost_ban(42, 5, "spam", 7243980602);
        assert!(until > now_ts());
        assert!(s.is_ghost_banned(42, 7243980602));
        s.temp_ghost_cache.lock().unwrap().insert(42, now_ts() - 10);
        assert!(!s.is_ghost_banned(42, 7243980602));
    }

    #[test]
    fn test_persona_memory_and_routines() {
        let s = Store::open_memory().unwrap();
        assert_eq!(s.get_user_persona(501), "default");
        s.set_user_persona(501, "pro");
        assert_eq!(s.get_user_persona(501), "pro");

        assert!(s.add_user_memory_fact(501, "شهر من اصفهان است"));
        assert!(!s.add_user_memory_fact(501, "شهر من اصفهان است")); // dedupe
        assert!(s.add_user_memory_fact(501, "برنامه‌نویس Rust هستم"));
        assert_eq!(s.list_user_memory_facts(501).len(), 2);
        assert!(s.delete_user_memory_fact_by_index(501, 1));
        assert_eq!(s.list_user_memory_facts(501).len(), 1);
        s.reset_user_ai_memory(501);
        assert!(s.list_user_memory_facts(501).is_empty());

        assert!(s.save_user_routine(501, "ورزش", "برنامه تمرینی ۱۵ دقیقه‌ای بده"));
        assert_eq!(s.get_user_routine(501, "ورزش").as_deref(), Some("برنامه تمرینی ۱۵ دقیقه‌ای بده"));
        assert_eq!(s.list_user_routines(501), vec!["ورزش".to_string()]);
        assert!(s.delete_user_routine(501, "ورزش"));
        assert!(s.get_user_routine(501, "ورزش").is_none());
    }

    #[test]
    fn test_clarifications_and_forged_tools_crud() {
        let s = Store::open_memory().unwrap();
        let clar = PendingClarification {
            token: "abc1234567".to_string(),
            chat_id: -10099,
            user_id: 777,
            orig_msg_id: 10,
            clar_msg_id: 0,
            original_prompt: "عکس یه بازیگر دانلود کن".to_string(),
            question: "کدام بازیگر؟".to_string(),
            options: vec!["Scarlett Johansson".to_string(), "Zendaya".to_string()],
            context_summary: "ctx".to_string(),
            scope: "group".to_string(),
            is_group: true,
            created_at: now_ts() as f64,
        };
        assert!(s.save_clarification(&clar));
        s.set_clarification_msg_id("abc1234567", 55);
        let found = s.find_clarification_by_msg(-10099, 55, 777).unwrap();
        assert_eq!(found.options.len(), 2);
        assert_eq!(found.context_summary, "ctx");
        assert!(s.find_clarification_by_msg(-10099, 55, 888).is_none());
        let consumed = s.consume_clarification("abc1234567").unwrap();
        assert_eq!(consumed.question, "کدام بازیگر؟");
        assert!(s.get_clarification("abc1234567").is_none());

        let tool = ForgedToolRec {
            name: "bmi_calc".to_string(),
            title_fa: "محاسبه BMI".to_string(),
            description: "شاخص توده بدنی را حساب می‌کند".to_string(),
            params_hint: "weight_kg: float, height_cm: float".to_string(),
            triggers: "bmi, شاخص توده بدنی".to_string(),
            code: "def run(args, ctx):\n    return 'ok'".to_string(),
            created_by: 777,
            uses: 1,
            created_at: now_ts() as f64,
            updated_at: now_ts() as f64,
        };
        assert!(s.save_forged_tool(&tool));
        s.inc_forged_tool_use("forged_bmi_calc");
        let got = s.get_forged_tool("forged_bmi_calc").unwrap();
        assert_eq!(got.uses, 2);
        assert!(got.triggers.contains("bmi"));
        assert_eq!(s.list_forged_tools().len(), 1);
        assert!(s.delete_forged_tool("bmi_calc"));
        assert!(s.get_forged_tool("bmi_calc").is_none());
    }

    #[test]
    fn test_all_50_sqlite_tables_and_all_indexes_exist() {
        let s = Store::open_memory().unwrap();
        let c = s.conn.lock().unwrap();

        let tables: HashSet<String> = c
            .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'")
            .unwrap()
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .flatten()
            .collect();

        let expected_tables = [
            "users", "cfg", "user_state", "feedbacks", "appeals",
            "anon_tokens", "anon_messages", "challenges", "challenge_participants", "hosting_tokens",
            "ai_memory", "ai_models", "ai_chat_memory", "ai_permanent_memory", "ai_group_rules",
            "agent_action_logs", "user_daily_quota", "user_quota_override", "user_prefs", "user_bookmarks",
            "user_reminders", "system_logs", "group_settings", "group_warns", "group_filters",
            "ghost_banned_users", "group_user_messages", "temp_ghost_bans", "price_alerts", "group_msg_archive",
            "fid_tokens", "user_group_titles", "group_mod_log", "group_restrictions", "user_seen",
            "mp_game_stats", "gm2_cfg", "gm2_ranks", "gm2_stats", "gm2_adds",
            "gm2_replies", "gm2_members", "gm2_users", "stolen_media", "user_persona",
            "user_routines", "core_log", "core_options", "pending_clarifications", "agent_forged_tools",
        ];
        assert_eq!(expected_tables.len(), 50);
        for t in expected_tables {
            assert!(tables.contains(t), "missing expected table: {}", t);
        }
        assert_eq!(tables.len(), 50);

        let indexes: HashSet<String> = c
            .prepare("SELECT name FROM sqlite_master WHERE type='index' AND name NOT LIKE 'sqlite_%'")
            .unwrap()
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .flatten()
            .collect();

        let expected_indexes = [
            "idx_agent_logs_lookup",
            "idx_ai_chat",
            "idx_ai_user",
            "idx_ai_chat_user",
            "idx_ai_perm",
            "idx_users_b",
            "idx_challenges_st",
            "idx_challenges_creator",
            "idx_challenges_status",
            "idx_ch_part",
            "idx_ch_participants_ch",
            "idx_an_tok",
            "idx_anon_receiver",
            "idx_anon_tokens_uid",
            "idx_fb_u",
            "idx_feedbacks_user",
            "idx_gp_set",
            "idx_ai_memory_uid",
            "idx_appeals_uid",
            "idx_gum_chat_user",
            "idx_price_alerts_active",
            "idx_gml_chat",
            "idx_gm2u_un",
        ];
        assert_eq!(expected_indexes.len(), 23);
        for idx in expected_indexes {
            assert!(indexes.contains(idx), "missing expected index: {}", idx);
        }
    }

    #[test]
    fn test_python_bot_db_fixture_migration_preserves_rows() {
        let dir = std::env::temp_dir().join(format!("amir_py_mig_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_file = dir.join("bot.db");

        // Build a realistic older Python SQLite fixture missing newer columns & containing legacy group_chat / pv rows.
        {
            let conn = Connection::open(&db_file).unwrap();
            conn.execute_batch(
                "CREATE TABLE users (id INTEGER PRIMARY KEY, u TEXT, s INTEGER, b INTEGER);
                 INSERT INTO users (id, u, s, b) VALUES (101, 'ali_py', 55, 0);
                 CREATE TABLE cfg (k TEXT PRIMARY KEY, v TEXT);
                 INSERT INTO cfg (k, v) VALUES ('status_ai', 'off');
                 CREATE TABLE challenges (id TEXT PRIMARY KEY, creator_id INTEGER, creator_name TEXT, title TEXT, winners_count INTEGER, status TEXT, created_at TEXT, result TEXT);
                 INSERT INTO challenges VALUES ('ch1', 101, 'ali', 'Giveaway', 1, 'active', '2026-01-01', '');
                 CREATE TABLE ai_chat_memory (id INTEGER PRIMARY KEY AUTOINCREMENT, chat_id INTEGER, user_id INTEGER, role TEXT, content TEXT, created_at REAL);
                 INSERT INTO ai_chat_memory (chat_id, user_id, role, content, created_at) VALUES (-10050, 101, 'group_chat', 'unrelated chatter', 100.0);
                 INSERT INTO ai_chat_memory (chat_id, user_id, role, content, created_at) VALUES (-10050, 101, 'user', 'سلام ربات', 101.0);
                 INSERT INTO ai_chat_memory (chat_id, user_id, role, content, created_at) VALUES (-10050, 101, 'assistant', 'سلام علی جان!', 102.0);
                 CREATE TABLE ai_permanent_memory (id INTEGER PRIMARY KEY AUTOINCREMENT, scope TEXT, chat_id INTEGER, user_id INTEGER, key_fact TEXT, created_at REAL);
                 INSERT INTO ai_permanent_memory (scope, chat_id, user_id, key_fact, created_at) VALUES ('pv', 101, 101, 'علاقه‌مند به راست', 100.0);
                 INSERT INTO ai_permanent_memory (scope, chat_id, user_id, key_fact, created_at) VALUES ('group_user', -10050, 101, 'علاقه‌مند به راست', 101.0);
                 INSERT INTO ai_permanent_memory (scope, chat_id, user_id, key_fact, created_at) VALUES ('group_user', -10050, 101, 'ساکن شیراز', 102.0);
                 CREATE TABLE group_settings (chat_id INTEGER PRIMARY KEY, title TEXT, max_warns INTEGER, warn_action TEXT);
                 INSERT INTO group_settings VALUES (-10050, 'گروه تست', 4, 'ban');
                 CREATE TABLE group_warns (chat_id INTEGER, user_id INTEGER, warns_count INTEGER, last_warn_at TEXT, PRIMARY KEY (chat_id, user_id));
                 INSERT INTO group_warns VALUES (-10050, 202, 2, '2026-01-01');
                 CREATE TABLE stolen_media (uid TEXT, bot TEXT, fid TEXT, kind TEXT, PRIMARY KEY (uid, bot));
                 INSERT INTO stolen_media VALUES ('u1', 'b1', 'f1', 'sticker');",
            )
            .unwrap();
        }

        let store = Store::open(&db_file, false).unwrap();

        // Existing user preserved + COALESCE increment works even on NULL messages/downloads
        store.touch_user(101, "ali_py");
        store.inc_download(101);
        let u = store.get_user(101).unwrap();
        assert_eq!(u.username, "ali_py");
        assert_eq!(u.score, 55);
        // Upsert from cloud preserves local downloads/messages
        store.upsert_user_from_cloud(101, "ali_cloud", 99, 0, 1.0, "m1");
        let (dl, msgs): (i64, i64) = store
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT downloads, messages FROM users WHERE id=101", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!(dl, 1);
        assert_eq!(msgs, 1);

        // Existing cfg not overwritten; new default seeded
        assert_eq!(store.get_cfg("status_ai", "on"), "off");
        assert_eq!(store.get_cfg("core_decision_enabled", "unset"), "off");

        // Legacy group_chat turn filtered out; valid user/assistant turns preserved
        let hist = store.get_ai_chat_history(-10050, 101, 10);
        assert_eq!(hist.len(), 2);
        assert_eq!(hist[0].role, "user");
        assert_eq!(hist[0].content, "سلام ربات");
        assert_eq!(hist[1].role, "assistant");

        // Legacy pv/group_user permanent facts normalized & deduped to scope='user', chat_id=0
        let mems = store.get_permanent_memories_for_user(101, 10);
        assert_eq!(mems.len(), 2);
        assert!(mems.iter().all(|m| m.scope == "user" && m.chat_id == 0));

        // Group settings & warns preserved
        let gs = store.get_group(-10050, "");
        assert_eq!(gs.title, "گروه تست");
        assert_eq!(gs.max_warns, 4);
        assert_eq!(gs.warn_action, "ban");
        assert_eq!(store.get_warns(-10050, 202), 2);
        assert_eq!(store.add_warn(-10050, 202), 3);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_legacy_rust_bot_db_migration_preserves_rows() {
        let dir = std::env::temp_dir().join(format!("amir_rust_mig_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_file = dir.join("bot.db");

        // Create legacy v9.3.0 Rust schema with warn_punishment, lock_night, and group_warns.warns
        {
            let conn = Connection::open(&db_file).unwrap();
            conn.execute_batch(
                "CREATE TABLE group_settings (
                    chat_id INTEGER PRIMARY KEY,
                    title TEXT DEFAULT '',
                    lock_night INTEGER DEFAULT 0,
                    warn_punishment TEXT DEFAULT 'mute',
                    max_warns INTEGER DEFAULT 3
                 );
                 INSERT INTO group_settings (chat_id, title, lock_night, warn_punishment, max_warns)
                 VALUES (-10077, 'گروه قدیمی راست', 1, 'ban', 5);
                 CREATE TABLE group_warns (
                    chat_id INTEGER,
                    user_id INTEGER,
                    warns INTEGER DEFAULT 0,
                    PRIMARY KEY (chat_id, user_id)
                 );
                 INSERT INTO group_warns (chat_id, user_id, warns) VALUES (-10077, 303, 2);",
            )
            .unwrap();
        }

        let store = Store::open(&db_file, false).unwrap();
        let gs = store.get_group(-10077, "");
        assert_eq!(gs.title, "گروه قدیمی راست");
        assert_eq!(gs.warn_action, "ban");
        assert_eq!(gs.night_lock_start, "00:00");
        assert_eq!(gs.night_lock_end, "07:00");
        assert_eq!(gs.max_warns, 5);
        assert_eq!(store.get_warns(-10077, 303), 2);
        assert_eq!(store.add_warn(-10077, 303), 3);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_req_a_strict_per_user_isolation_in_groups() {
        let s = Store::open_memory().unwrap();
        let group_id = -100_123456;
        let user_a = 1001;
        let user_b = 2002;

        // 1. Reject passive group_chat role and invalid user_id
        assert!(s.save_ai_chat_turn(group_id, user_a, "Ali", "group_chat", "random chatter").is_err());
        assert!(s.save_ai_chat_turn(group_id, 0, "Anon", "user", "hello").is_err());

        // 2. Save turns for User A and User B in the exact same group
        s.save_ai_chat_turn(group_id, user_a, "Ali", "user", "رمز خصوصی علی A123").unwrap();
        s.save_ai_chat_turn(group_id, user_a, "Bot", "assistant", "یادداشت شد علی جان").unwrap();
        s.save_ai_chat_turn(group_id, user_b, "Sara", "user", "پروژه محرمانه سارا B999").unwrap();
        s.save_ai_chat_turn(group_id, user_b, "Bot", "assistant", "پاسخ اختصاصی سارا").unwrap();

        let hist_a = s.get_ai_chat_history(group_id, user_a, 10);
        let hist_b = s.get_ai_chat_history(group_id, user_b, 10);
        assert_eq!(hist_a.len(), 2);
        assert_eq!(hist_b.len(), 2);
        assert!(hist_a.iter().all(|t| t.user_id == user_a && !t.content.contains("سارا")));
        assert!(hist_b.iter().all(|t| t.user_id == user_b && !t.content.contains("علی")));
        assert_eq!(hist_a[0].sender_name, "Ali");
        assert_eq!(hist_b[0].sender_name, "Sara");

        // 3. Permanent memory rejects shared group scope and isolates User A vs User B strictly
        assert!(s.save_permanent_memory(user_a, "group", "bio", "shared leak", 5).is_err());
        assert!(s.save_permanent_memory(user_a, "user", "bio", "علی مهندس نرم‌افزار است", 8).unwrap());
        assert!(s.save_permanent_memory(user_b, "user", "bio", "سارا طراح گرافیک است", 7).unwrap());

        let mem_a = s.get_permanent_memories_for_user(user_a, 10);
        let mem_b = s.get_permanent_memories_for_user(user_b, 10);
        assert_eq!(mem_a.len(), 1);
        assert_eq!(mem_b.len(), 1);
        assert_eq!(mem_a[0].fact, "علی مهندس نرم‌افزار است");
        assert_eq!(mem_a[0].scope, "user");
        assert_eq!(mem_a[0].chat_id, 0);
        assert_eq!(mem_b[0].fact, "سارا طراح گرافیک است");

        // 4. Resetting User A leaves User B completely intact
        s.reset_user_ai_memory(user_a);
        assert!(s.get_ai_chat_history(group_id, user_a, 10).is_empty());
        assert!(s.get_permanent_memories_for_user(user_a, 10).is_empty());
        assert_eq!(s.get_ai_chat_history(group_id, user_b, 10).len(), 2);
        assert_eq!(s.get_permanent_memories_for_user(user_b, 10).len(), 1);
    }

    #[test]
    fn test_ai_group_rules_strictly_separated_from_user_memory() {
        let s = Store::open_memory().unwrap();
        let group_id = -100_987654;
        let user_a = 3003;

        assert!(s.get_ai_group_rules(group_id).is_none());
        s.set_ai_group_rules(group_id, "فقط به فارسی رسمی پاسخ بده", 7243980602).unwrap();
        assert_eq!(
            s.get_ai_group_rules(group_id).as_deref(),
            Some("فقط به فارسی رسمی پاسخ بده")
        );

        // User memory stays completely separate from group rules
        s.save_permanent_memory(user_a, "user", "pref", "عاشق قهوه ترک", 5).unwrap();
        assert_eq!(s.get_permanent_memories_for_user(user_a, 10).len(), 1);
        s.reset_user_ai_memory(user_a);
        assert!(s.get_permanent_memories_for_user(user_a, 10).is_empty());
        assert_eq!(
            s.get_ai_group_rules(group_id).as_deref(),
            Some("فقط به فارسی رسمی پاسخ بده")
        );

        s.delete_ai_group_rules(group_id).unwrap();
        assert!(s.get_ai_group_rules(group_id).is_none());
    }

    #[test]
    fn test_core_decision_default_off_and_cfg_sync_channel() {
        let s = Store::open_memory().unwrap();
        assert_eq!(s.get_cfg("core_decision_enabled", "unset"), "off");
        assert_eq!(s.get_cfg("status_bot", "off"), "on");

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        s.set_cfg_sync_sender(tx);

        // set_cfg_local_only must NOT fire on the sync channel
        s.set_cfg_local_only("test_local_key", "local_val");
        assert_eq!(s.get_cfg("test_local_key", ""), "local_val");
        assert!(rx.try_recv().is_err());

        // set_cfg MUST fire on the sync channel
        s.set_cfg("core_decision_enabled", "on");
        assert_eq!(s.get_cfg("core_decision_enabled", "off"), "on");
        let (k, v) = rx.try_recv().expect("expected cfg_sync event");
        assert_eq!(k, "core_decision_enabled");
        assert_eq!(v, "on");
    }
}
