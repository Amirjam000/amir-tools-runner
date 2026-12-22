//! Thread-safe bundled SQLite (WAL mode) persistence layer matching the Python
//! `host_bot_engine.py` schema (users, cfg with cleared sentinel, AI memory &
//! permanent memory, group_settings v2 with all locks/warn/flood/welcome flags,
//! group warns/filters, challenges, feedbacks, appeals, permanent & temporary
//! ghost-bans with auto-expiry, user_reminders, price_alerts, anon_tokens,
//! core_log, url_stash, hosting_tokens, stolen_media, system_logs).

use anyhow::Result;
use rand::Rng;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub const CFG_CLEARED_SENTINEL: &str = "__CLEARED__";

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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupSettings {
    pub chat_id: i64,
    pub title: String,
    pub username: String,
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
    pub lock_badwords: bool,
    pub lock_emoji: bool,
    pub lock_bot: bool,
    pub lock_flood: bool,
    pub lock_night: bool,
    pub lock_all: bool,
    pub flood_limit: i32,
    pub max_warns: i32,
    pub warn_punishment: String,
    pub welcome_enabled: bool,
    pub welcome_text: String,
}

impl GroupSettings {
    pub fn default_for(chat_id: i64, title: &str) -> Self {
        Self {
            chat_id,
            title: title.to_string(),
            username: String::new(),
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
            lock_badwords: false,
            lock_emoji: false,
            lock_bot: false,
            lock_flood: false,
            lock_night: false,
            lock_all: false,
            flood_limit: 6,
            max_warns: 3,
            warn_punishment: "mute".to_string(),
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

#[derive(Clone)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
    pub db_path: PathBuf,
    cfg_cache: Arc<Mutex<HashMap<String, String>>>,
    banned_cache: Arc<Mutex<HashSet<i64>>>,
    ghost_cache: Arc<Mutex<HashSet<i64>>>,
    temp_ghost_cache: Arc<Mutex<HashMap<i64, i64>>>,
    url_stash: Arc<Mutex<HashMap<String, String>>>,
    pub is_bot2: bool,
}

impl Store {
    pub fn open(db_path: &Path, is_bot2: bool) -> Result<Self> {
        if let Some(parent) = db_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(db_path)?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             PRAGMA busy_timeout=15000;",
        )?;
        Self::init_schema(&conn)?;
        let store = Self {
            conn: Arc::new(Mutex::new(conn)),
            db_path: db_path.to_path_buf(),
            cfg_cache: Arc::new(Mutex::new(HashMap::new())),
            banned_cache: Arc::new(Mutex::new(HashSet::new())),
            ghost_cache: Arc::new(Mutex::new(HashSet::new())),
            temp_ghost_cache: Arc::new(Mutex::new(HashMap::new())),
            url_stash: Arc::new(Mutex::new(HashMap::new())),
            is_bot2,
        };
        store.reload_caches();
        Ok(store)
    }

    #[cfg(test)]
    pub fn open_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init_schema(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            db_path: PathBuf::from(":memory:"),
            cfg_cache: Arc::new(Mutex::new(HashMap::new())),
            banned_cache: Arc::new(Mutex::new(HashSet::new())),
            ghost_cache: Arc::new(Mutex::new(HashSet::new())),
            temp_ghost_cache: Arc::new(Mutex::new(HashMap::new())),
            url_stash: Arc::new(Mutex::new(HashMap::new())),
            is_bot2: false,
        })
    }

    fn init_schema(conn: &Connection) -> Result<()> {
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
            CREATE TABLE IF NOT EXISTS ai_chat_memory (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                scope TEXT DEFAULT 'pv',
                chat_id INTEGER DEFAULT 0,
                user_id INTEGER DEFAULT 0,
                role TEXT,
                content TEXT,
                created_at REAL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS ai_permanent_memory (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                scope TEXT,
                chat_id INTEGER,
                user_id INTEGER,
                key_fact TEXT,
                created_at REAL
            );
            CREATE TABLE IF NOT EXISTS group_settings (
                chat_id INTEGER PRIMARY KEY,
                title TEXT DEFAULT '',
                username TEXT DEFAULT '',
                owner_id INTEGER DEFAULT 0,
                is_active INTEGER DEFAULT 0,
                is_banned INTEGER DEFAULT 0,
                ai_group_enabled INTEGER DEFAULT 1,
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
                lock_badwords INTEGER DEFAULT 0,
                lock_emoji INTEGER DEFAULT 0,
                lock_bot INTEGER DEFAULT 0,
                lock_flood INTEGER DEFAULT 0,
                lock_night INTEGER DEFAULT 0,
                lock_all INTEGER DEFAULT 0,
                flood_limit INTEGER DEFAULT 6,
                max_warns INTEGER DEFAULT 3,
                warn_punishment TEXT DEFAULT 'mute',
                welcome_enabled INTEGER DEFAULT 1,
                welcome_text TEXT DEFAULT ''
            );
            CREATE TABLE IF NOT EXISTS group_warns (
                chat_id INTEGER,
                user_id INTEGER,
                warns INTEGER DEFAULT 0,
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
            CREATE TABLE IF NOT EXISTS temp_ghost_bans (
                user_id INTEGER PRIMARY KEY,
                until_ts INTEGER DEFAULT 0,
                reason TEXT DEFAULT '',
                hits INTEGER DEFAULT 1,
                banned_at INTEGER DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS group_user_messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                chat_id INTEGER,
                user_id INTEGER,
                msg_id INTEGER,
                created_at INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_gum_chat_user ON group_user_messages(chat_id, user_id, msg_id);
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
            CREATE TABLE IF NOT EXISTS user_reminders (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                user_id INTEGER,
                chat_id INTEGER,
                note TEXT,
                due_ts REAL,
                sent INTEGER DEFAULT 0,
                created_at INTEGER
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
            CREATE INDEX IF NOT EXISTS idx_price_alerts_active ON price_alerts(active, sym);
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
            CREATE TABLE IF NOT EXISTS hosting_tokens (
                provider TEXT PRIMARY KEY,
                token TEXT,
                extra_config TEXT DEFAULT '',
                status TEXT DEFAULT 'active',
                last_tested REAL DEFAULT 0,
                details TEXT DEFAULT '',
                updated_at REAL DEFAULT 0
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
            CREATE TABLE IF NOT EXISTS pending_clarifications (
                token TEXT PRIMARY KEY,
                chat_id INTEGER,
                user_id INTEGER,
                orig_msg_id INTEGER DEFAULT 0,
                clar_msg_id INTEGER DEFAULT 0,
                original_prompt TEXT,
                question TEXT,
                options_json TEXT,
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
        let _ = conn.execute("ALTER TABLE agent_forged_tools ADD COLUMN triggers TEXT DEFAULT ''", []);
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

    // ---- Config ----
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

    pub fn set_cfg(&self, key: &str, value: &str) {
        if let Ok(mut cc) = self.cfg_cache.lock() {
            cc.insert(key.to_string(), value.to_string());
        }
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute("INSERT OR REPLACE INTO cfg (k, v) VALUES (?1, ?2)", params![key, value]);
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
                let _ = c.execute("UPDATE users SET u=?1, messages=messages+1 WHERE id=?2", params![username, id]);
            } else {
                let _ = c.execute("UPDATE users SET messages=messages+1 WHERE id=?1", params![id]);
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
            let _ = c.execute("UPDATE users SET downloads=downloads+1 WHERE id=?1", params![uid]);
        }
    }

    pub fn add_score(&self, uid: i64, delta: i64) -> i64 {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT OR IGNORE INTO users (id, u, s, b, last_spin) VALUES (?1, '', 0, 0, 0)",
                params![uid],
            );
            let _ = c.execute("UPDATE users SET s=s+?1 WHERE id=?2", params![delta, uid]);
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
            let _ = c.execute("DELETE FROM ai_chat_memory WHERE user_id=?1 AND scope='pv'", params![uid]);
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
            let _ = c.execute("DELETE FROM ai_chat_memory WHERE user_id=?1 AND scope='pv'", params![uid]);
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

    // ---- AI Memory ----
    pub fn push_chat_turn(&self, scope: &str, chat_id: i64, uid: i64, role: &str, content: &str) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT INTO ai_chat_memory (scope, chat_id, user_id, role, content, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![scope, chat_id, uid, role, content.chars().take(4000).collect::<String>(), now_ts() as f64],
            );
            let _ = c.execute(
                "DELETE FROM ai_chat_memory WHERE id NOT IN (SELECT id FROM ai_chat_memory WHERE scope=?1 AND chat_id=?2 AND user_id=?3 ORDER BY id DESC LIMIT 20) AND scope=?1 AND chat_id=?2 AND user_id=?3",
                params![scope, chat_id, uid],
            );
        }
    }

    pub fn get_chat_history(&self, scope: &str, chat_id: i64, uid: i64, limit: usize) -> Vec<(String, String)> {
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare(
            "SELECT role, content FROM ai_chat_memory WHERE scope=?1 AND chat_id=?2 AND user_id=?3 ORDER BY id DESC LIMIT ?4",
        ) else {
            return Vec::new();
        };
        let mut rows: Vec<(String, String)> = stmt
            .query_map(params![scope, chat_id, uid, limit as i64], |r| Ok((r.get(0)?, r.get(1)?)))
            .map(|it| it.flatten().collect())
            .unwrap_or_default();
        rows.reverse();
        rows
    }

    pub fn reset_user_ai_memory(&self, uid: i64) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute("DELETE FROM ai_chat_memory WHERE scope='pv' AND (chat_id=?1 OR user_id=?1)", params![uid]);
            let _ = c.execute("DELETE FROM ai_permanent_memory WHERE scope IN ('pv','user') AND user_id=?1", params![uid]);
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
        let clean: String = fact.trim().chars().take(280).collect();
        if uid <= 0 || clean.chars().count() < 3 {
            return false;
        }
        let Ok(c) = self.conn.lock() else { return false };
        let low = clean.to_lowercase();
        let existing: Vec<String> = c
            .prepare("SELECT key_fact FROM ai_permanent_memory WHERE scope IN ('user','pv','group_user') AND user_id=?1")
            .ok()
            .and_then(|mut s| {
                s.query_map(params![uid], |r| r.get::<_, String>(0))
                    .ok()
                    .map(|it| it.flatten().collect())
            })
            .unwrap_or_default();
        if existing.iter().any(|e| e.trim().to_lowercase() == low) {
            return false;
        }
        let _ = c.execute(
            "INSERT INTO ai_permanent_memory (scope, chat_id, user_id, key_fact, created_at) VALUES ('user', 0, ?1, ?2, ?3)",
            params![uid, clean, now_ts() as f64],
        );
        let _ = c.execute(
            "DELETE FROM ai_permanent_memory WHERE id NOT IN (SELECT id FROM ai_permanent_memory WHERE scope IN ('user','pv','group_user') AND user_id=?1 ORDER BY id DESC LIMIT 30) AND scope IN ('user','pv','group_user') AND user_id=?1",
            params![uid],
        );
        true
    }

    pub fn list_user_memory_facts(&self, uid: i64) -> Vec<(i64, String)> {
        if uid <= 0 {
            return Vec::new();
        }
        let Ok(c) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = c.prepare(
            "SELECT id, key_fact FROM ai_permanent_memory WHERE scope IN ('user','pv','group_user') AND user_id=?1 ORDER BY id ASC LIMIT 30",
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
                .execute("DELETE FROM ai_permanent_memory WHERE id=?1 AND user_id=?2", params![id, uid])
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

    // ---- Groups ----
    pub fn get_group(&self, chat_id: i64, title: &str) -> GroupSettings {
        if let Ok(c) = self.conn.lock() {
            if let Ok(Some(gs)) = c
                .query_row(
                    "SELECT chat_id, title, username, owner_id, is_active, is_banned, ai_group_enabled, last_active,
                            lock_link, lock_forward, lock_id, lock_sticker, lock_gif, lock_photo, lock_video,
                            lock_voice, lock_audio, lock_file, lock_badwords, lock_emoji, lock_bot, lock_flood,
                            lock_night, lock_all, flood_limit, max_warns, warn_punishment, welcome_enabled, welcome_text
                     FROM group_settings WHERE chat_id=?1",
                    params![chat_id],
                    |r| {
                        Ok(GroupSettings {
                            chat_id: r.get(0)?,
                            title: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                            username: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                            owner_id: r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                            is_active: r.get::<_, Option<i64>>(4)?.unwrap_or(0) != 0,
                            is_banned: r.get::<_, Option<i64>>(5)?.unwrap_or(0) != 0,
                            ai_group_enabled: r.get::<_, Option<i64>>(6)?.unwrap_or(1) != 0,
                            last_active: r.get::<_, Option<f64>>(7)?.unwrap_or(0.0),
                            lock_link: r.get::<_, Option<i64>>(8)?.unwrap_or(0) != 0,
                            lock_forward: r.get::<_, Option<i64>>(9)?.unwrap_or(0) != 0,
                            lock_id: r.get::<_, Option<i64>>(10)?.unwrap_or(0) != 0,
                            lock_sticker: r.get::<_, Option<i64>>(11)?.unwrap_or(0) != 0,
                            lock_gif: r.get::<_, Option<i64>>(12)?.unwrap_or(0) != 0,
                            lock_photo: r.get::<_, Option<i64>>(13)?.unwrap_or(0) != 0,
                            lock_video: r.get::<_, Option<i64>>(14)?.unwrap_or(0) != 0,
                            lock_voice: r.get::<_, Option<i64>>(15)?.unwrap_or(0) != 0,
                            lock_audio: r.get::<_, Option<i64>>(16)?.unwrap_or(0) != 0,
                            lock_file: r.get::<_, Option<i64>>(17)?.unwrap_or(0) != 0,
                            lock_badwords: r.get::<_, Option<i64>>(18)?.unwrap_or(0) != 0,
                            lock_emoji: r.get::<_, Option<i64>>(19)?.unwrap_or(0) != 0,
                            lock_bot: r.get::<_, Option<i64>>(20)?.unwrap_or(0) != 0,
                            lock_flood: r.get::<_, Option<i64>>(21)?.unwrap_or(0) != 0,
                            lock_night: r.get::<_, Option<i64>>(22)?.unwrap_or(0) != 0,
                            lock_all: r.get::<_, Option<i64>>(23)?.unwrap_or(0) != 0,
                            flood_limit: r.get::<_, Option<i32>>(24)?.unwrap_or(6),
                            max_warns: r.get::<_, Option<i32>>(25)?.unwrap_or(3),
                            warn_punishment: r.get::<_, Option<String>>(26)?.unwrap_or_else(|| "mute".to_string()),
                            welcome_enabled: r.get::<_, Option<i64>>(27)?.unwrap_or(1) != 0,
                            welcome_text: r.get::<_, Option<String>>(28)?.unwrap_or_default(),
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
                    chat_id, title, username, owner_id, is_active, is_banned, ai_group_enabled, last_active,
                    lock_link, lock_forward, lock_id, lock_sticker, lock_gif, lock_photo, lock_video,
                    lock_voice, lock_audio, lock_file, lock_badwords, lock_emoji, lock_bot, lock_flood,
                    lock_night, lock_all, flood_limit, max_warns, warn_punishment, welcome_enabled, welcome_text
                 ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28,?29)
                 ON CONFLICT(chat_id) DO UPDATE SET
                    title=excluded.title, username=excluded.username, owner_id=excluded.owner_id,
                    is_active=excluded.is_active, is_banned=excluded.is_banned, ai_group_enabled=excluded.ai_group_enabled,
                    last_active=excluded.last_active, lock_link=excluded.lock_link, lock_forward=excluded.lock_forward,
                    lock_id=excluded.lock_id, lock_sticker=excluded.lock_sticker, lock_gif=excluded.lock_gif,
                    lock_photo=excluded.lock_photo, lock_video=excluded.lock_video, lock_voice=excluded.lock_voice,
                    lock_audio=excluded.lock_audio, lock_file=excluded.lock_file, lock_badwords=excluded.lock_badwords,
                    lock_emoji=excluded.lock_emoji, lock_bot=excluded.lock_bot, lock_flood=excluded.lock_flood,
                    lock_night=excluded.lock_night, lock_all=excluded.lock_all, flood_limit=excluded.flood_limit,
                    max_warns=excluded.max_warns, warn_punishment=excluded.warn_punishment,
                    welcome_enabled=excluded.welcome_enabled, welcome_text=excluded.welcome_text",
                params![
                    gs.chat_id, gs.title, gs.username, gs.owner_id, gs.is_active as i64, gs.is_banned as i64,
                    gs.ai_group_enabled as i64, gs.last_active, gs.lock_link as i64, gs.lock_forward as i64,
                    gs.lock_id as i64, gs.lock_sticker as i64, gs.lock_gif as i64, gs.lock_photo as i64,
                    gs.lock_video as i64, gs.lock_voice as i64, gs.lock_audio as i64, gs.lock_file as i64,
                    gs.lock_badwords as i64, gs.lock_emoji as i64, gs.lock_bot as i64, gs.lock_flood as i64,
                    gs.lock_night as i64, gs.lock_all as i64, gs.flood_limit, gs.max_warns, gs.warn_punishment,
                    gs.welcome_enabled as i64, gs.welcome_text
                ],
            );
        }
    }

    /// Preserves local lock/warn/welcome columns when syncing metadata from Neon.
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
            let _ = c.execute(
                "INSERT INTO group_warns (chat_id, user_id, warns) VALUES (?1, ?2, 1)
                 ON CONFLICT(chat_id, user_id) DO UPDATE SET warns=warns+1",
                params![chat_id, user_id],
            );
            return c
                .query_row("SELECT warns FROM group_warns WHERE chat_id=?1 AND user_id=?2", params![chat_id, user_id], |r| r.get(0))
                .unwrap_or(1);
        }
        1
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
                params![uid, chat_id, note, due_ts, now_ts()],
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

    pub fn upsert_user_from_cloud(&self, id: i64, u: &str, s: i64, b: i64, ls: f64, model: &str) {
        if let Ok(c) = self.conn.lock() {
            let _ = c.execute(
                "INSERT OR REPLACE INTO users (id, u, s, b, last_spin, selected_ai_model) VALUES (?1,?2,?3,?4,?5,?6)",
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

    // ---- v9.0.0 Interactive Clarifications (Clarify) ----
    pub fn save_clarification(&self, rec: &PendingClarification) -> bool {
        let Ok(c) = self.conn.lock() else { return false };
        let opts_json = serde_json::to_string(&rec.options).unwrap_or_else(|_| "[]".to_string());
        let cutoff = now_ts() as f64 - 900.0;
        let _ = c.execute("DELETE FROM pending_clarifications WHERE created_at < ?1", params![cutoff]);
        c.execute(
            "INSERT OR REPLACE INTO pending_clarifications \
             (token, chat_id, user_id, orig_msg_id, clar_msg_id, original_prompt, question, options_json, scope, is_group, created_at) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            params![
                rec.token,
                rec.chat_id,
                rec.user_id,
                rec.orig_msg_id,
                rec.clar_msg_id,
                rec.original_prompt,
                rec.question,
                opts_json,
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
            "SELECT token, chat_id, user_id, orig_msg_id, clar_msg_id, original_prompt, question, options_json, scope, is_group, created_at \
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
                    scope: r.get(8)?,
                    is_group: r.get::<_, i64>(9)? != 0,
                    created_at: r.get(10)?,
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

    // ---- v9.0.0 / v9.1.0 Self-Forging Dynamic Tools (agent_forged_tools) ----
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
            scope: "group".to_string(),
            is_group: true,
            created_at: now_ts() as f64,
        };
        assert!(s.save_clarification(&clar));
        s.set_clarification_msg_id("abc1234567", 55);
        let found = s.find_clarification_by_msg(-10099, 55, 777).unwrap();
        assert_eq!(found.options.len(), 2);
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
}
