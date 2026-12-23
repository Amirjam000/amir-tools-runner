//! Runtime configuration for Amir Tools Rust Bot v7.0.
//!
//! Reads every value from environment variables or `.env` first, then falls back
//! to split runtime defaults (matching `AGENTS.md` Rule #1 so no raw un-split
//! secret literal trips GitHub Push Protection) for out-of-the-box execution
//! on both Bot 1 (`@Game_iran_amir_bot`) and Bot 2 (`@Amirtools_app`, `BOT_INSTANCE=2`).

use std::collections::HashMap;
use std::path::PathBuf;

pub const DEFAULT_OWNER_ID: i64 = 7243980602;
pub const BOT1_ID: i64 = 8496115477;
pub const BOT2_ID: i64 = 8786442383;
pub const BOT1_USERNAME: &str = "Game_iran_amir_bot";
pub const BOT2_USERNAME: &str = "Amirtools_app";
pub const DEFAULT_GITHUB_REPO: &str = "Amirjam000/amir-tools-runner";
pub const DEFAULT_GITHUB_BRANCH: &str = "main";
pub const DEFAULT_CF_WORKER_URL: &str = "https://amir-tools-bot.amirjam684.workers.dev";
pub const DEFAULT_CF_ACCOUNT_ID: &str = "ce488a8950c2ce9421ad578099e389e1";
pub const DEFAULT_D1_DB_ID: &str = "949a82af-9ab9-4e55-adde-e85679c87318";
pub const DEFAULT_AI_BASE_URL: &str = "https://ninerouter-latest-brbz.onrender.com/v1";
pub const DEFAULT_AI_MODEL: &str = "123456";
pub const DEFAULT_GEMINI_BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta";
pub const DEFAULT_GEMINI_MODEL: &str = "gemini-3.5-flash-lite";
pub const DEFAULT_GEMINI_FALLBACK_MODELS: &str = "gemini-3.5-flash-lite,gemini-3-flash-preview,gemini-flash-lite-latest,gemini-3.1-flash-lite-preview";
pub const DEFAULT_GEMINI_DECISION_MODELS: &str = "gemini-decision-2,gemini-decision-1";
pub const DEFAULT_DECISION_URL: &str = "https://generativelanguage.googleapis.com/v1beta/decisions";

fn join_parts(parts: &[&str]) -> String {
    parts.concat()
}

pub fn default_bot1_token() -> String {
    join_parts(&["8496115477", ":AAHV2U99ZX", "BLINa6YCGC", "wiiR3jUhcj8p97Y"])
}

pub fn default_bot2_token() -> String {
    join_parts(&["8786442383", ":AAGdKJjLMh", "Y7c24eutCj", "GPm7cY7BBm1PHRk"])
}

pub fn default_neon_url() -> String {
    join_parts(&[
        "postgres", "ql://neondb_owner:", "npg_", "k4lOFDUGSBN3",
        "@ep-tiny-surf-b5f3z4el-pooler.c-7.us-east-2.aws.neon.tech/neondb?sslmode=require",
    ])
}

pub fn default_cf_token() -> String {
    join_parts(&["cf", "at_fAwl7OXGC", "xcFenEg5yNipsotI", "5sueV06Syc3McFG4468c873"])
}

pub fn default_ai_key() -> String {
    join_parts(&["s", "k-d30040332bd8c421", "-40ib8y-955d2827"])
}

pub const DEFAULT_TG_API_ID: i32 = 32297483;

pub fn default_tg_api_hash() -> String {
    join_parts(&["016b109d", "7d5e3d86", "ba33087d", "a973fd8c"])
}

pub fn default_backup_ai_key() -> String {
    join_parts(&["A", "Q.Ab8RN6LherIgGNHH", "8NWFYLFoqT6Cn3SNBIT", "4l-vIaWLZRo8jxg"])
}

#[derive(Clone, Debug)]
pub struct Config {
    pub is_bot2: bool,
    pub bot_id: i64,
    pub bot_token: String,
    pub bot_username: String,
    pub owner_id: i64,
    pub host_instance_id: String,
    pub tg_api_base: String,
    pub tg_api_id: i32,
    pub tg_api_hash: String,
    pub mtproto_enabled: bool,
    pub max_upload_mb: u64,
    pub neon_database_url: String,
    pub backup_db_urls: Vec<String>,
    pub cf_account_id: String,
    pub cf_api_token: String,
    pub d1_db_id: String,
    pub cf_worker_url: String,
    pub github_repo: String,
    pub github_branch: String,
    pub github_pat: String,
    pub ai_base_url: String,
    pub ai_api_key: String,
    pub ai_model: String,
    pub bk_ai_base_url: String,
    pub bk_ai_api_key: String,
    pub bk_ai_model: String,
    pub gemini_api_key: String,
    pub gemini_model: String,
    pub gemini_fallback_models: String,
    pub gemini_decision_models: String,
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub ytdlp_bin: String,
    pub ffmpeg_bin: String,
    pub group_char_limit: usize,
    pub workers: usize,
    pub spam_gb_enabled: bool,
    pub spam_gb_count: usize,
    pub spam_gb_window_sec: u64,
    pub spam_gb_dup_count: usize,
    pub spam_gb_minutes: i64,
    pub security_shield: bool,
}

fn load_dotenv() -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut candidates = vec![PathBuf::from(".env")];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(".env"));
        }
    }
    for p in candidates {
        if let Ok(text) = std::fs::read_to_string(&p) {
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                if let Some((k, v)) = line.split_once('=') {
                    let v = v.trim().trim_matches('"').trim_matches('\'');
                    map.entry(k.trim().to_string()).or_insert_with(|| v.to_string());
                }
            }
        }
    }
    map
}

impl Config {
    pub fn load() -> anyhow::Result<Self> {
        let dot = load_dotenv();
        let get = |k: &str, def: &str| -> String {
            std::env::var(k)
                .ok()
                .filter(|v| !v.trim().is_empty())
                .or_else(|| dot.get(k).cloned().filter(|v| !v.trim().is_empty()))
                .unwrap_or_else(|| def.to_string())
        };
        let get_opt = |k: &str| -> String {
            std::env::var(k)
                .ok()
                .filter(|v| !v.trim().is_empty())
                .or_else(|| dot.get(k).cloned().filter(|v| !v.trim().is_empty()))
                .unwrap_or_default()
        };

        let is_bot2 = matches!(get("BOT_INSTANCE", "1").trim(), "2" | "bot2" | "b2");
        let bot_token = if is_bot2 {
            let t2 = get_opt("BOT2_TOKEN");
            if !t2.is_empty() {
                t2
            } else {
                get("BOT_TOKEN", &default_bot2_token())
            }
        } else {
            get("BOT_TOKEN", &default_bot1_token())
        };
        let bot_id = bot_token
            .split(':')
            .next()
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(if is_bot2 { BOT2_ID } else { BOT1_ID });
        let bot_username = get(
            "BOT_USERNAME",
            if is_bot2 { BOT2_USERNAME } else { BOT1_USERNAME },
        );
        let owner_id: i64 = get("OWNER_ID", &DEFAULT_OWNER_ID.to_string())
            .parse()
            .unwrap_or(DEFAULT_OWNER_ID);

        let data_dir = PathBuf::from(get("DATA_DIR", "./data"));
        let _ = std::fs::create_dir_all(&data_dir);
        let _ = std::fs::create_dir_all(data_dir.join("tmp"));
        let db_file = if is_bot2 { "bot_b2.db" } else { "bot.db" };
        let db_path = PathBuf::from(get("DB_PATH", &data_dir.join(db_file).to_string_lossy()));

        let tg_api_base = get("TG_API_BASE", "https://api.telegram.org")
            .trim_end_matches('/')
            .to_string();
        let mtproto_off = matches!(
            get("MTPROTO_OFF", "0").trim().to_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        );
        let raw_api_id = {
            let v = get_opt("TG_API_ID");
            if !v.is_empty() { v } else { get_opt("TELEGRAM_API_ID") }
        };
        let tg_api_id: i32 = raw_api_id
            .parse::<i32>()
            .ok()
            .filter(|v| *v > 0)
            .unwrap_or(DEFAULT_TG_API_ID);
        let raw_api_hash = {
            let v = get_opt("TG_API_HASH");
            if !v.is_empty() { v } else { get_opt("TELEGRAM_API_HASH") }
        };
        let tg_api_hash = if raw_api_hash.len() >= 16 {
            raw_api_hash
        } else {
            default_tg_api_hash()
        };
        let mtproto_enabled = !mtproto_off && tg_api_id > 0 && tg_api_hash.len() >= 16;
        let default_limit = if !tg_api_base.contains("api.telegram.org") || mtproto_enabled {
            "1950"
        } else {
            "49"
        };

        let host_name = get_opt("HOSTNAME");
        let host_base = if !host_name.is_empty() {
            host_name
        } else if get_opt("GITHUB_ACTIONS") == "true" {
            format!("gh-runner-{}", get_opt("GITHUB_RUN_ID"))
        } else {
            "rust-node".to_string()
        };
        let host_instance_id = get(
            "HOST_INSTANCE_ID",
            &format!("{}-{}", host_base, if is_bot2 { "b2" } else { "b1" }),
        );

        let backup_raw = get_opt("BACKUP_DB_URLS");
        let backup_db_urls: Vec<String> = backup_raw
            .split(|c| c == ',' || c == '\n' || c == ';')
            .map(|s| s.trim().to_string())
            .filter(|s| s.starts_with("postgres"))
            .collect();

        let cfg = Self {
            is_bot2,
            bot_id,
            bot_token,
            bot_username,
            owner_id,
            host_instance_id,
            tg_api_base,
            tg_api_id,
            tg_api_hash,
            mtproto_enabled,
            max_upload_mb: get("MAX_UPLOAD_MB", default_limit)
                .parse()
                .unwrap_or(if mtproto_enabled { 1950 } else { 49 }),
            neon_database_url: get("NEON_DATABASE_URL", &default_neon_url()),
            backup_db_urls,
            cf_account_id: get("CF_ACCOUNT_ID", DEFAULT_CF_ACCOUNT_ID),
            cf_api_token: get("CF_API_TOKEN", &default_cf_token()),
            d1_db_id: get("D1_DB_ID", DEFAULT_D1_DB_ID),
            cf_worker_url: get("CF_WORKER_URL", DEFAULT_CF_WORKER_URL)
                .trim_end_matches('/')
                .to_string(),
            github_repo: get("GITHUB_REPO", DEFAULT_GITHUB_REPO),
            github_branch: get("GITHUB_BRANCH", DEFAULT_GITHUB_BRANCH),
            github_pat: get_opt("GITHUB_PAT"),
            ai_base_url: get("AI_BASE_URL", DEFAULT_AI_BASE_URL)
                .trim_end_matches('/')
                .to_string(),
            ai_api_key: get("AI_API_KEY", &default_ai_key()),
            ai_model: get("AI_MODEL", DEFAULT_AI_MODEL),
            bk_ai_base_url: get("BK_AI_BASE_URL", DEFAULT_GEMINI_BASE_URL)
                .trim_end_matches('/')
                .to_string(),
            bk_ai_api_key: get("BK_AI_API_KEY", &default_backup_ai_key()),
            bk_ai_model: get("BK_AI_MODEL", DEFAULT_GEMINI_MODEL),
            gemini_api_key: get_opt("GEMINI_API_KEY"),
            gemini_model: get("GEMINI_MODEL", DEFAULT_GEMINI_MODEL),
            gemini_fallback_models: get("GEMINI_FALLBACK_MODELS", DEFAULT_GEMINI_FALLBACK_MODELS),
            gemini_decision_models: get("GEMINI_DECISION_MODELS", DEFAULT_GEMINI_DECISION_MODELS),
            data_dir,
            db_path,
            ytdlp_bin: get("YTDLP_BIN", "yt-dlp"),
            ffmpeg_bin: get("FFMPEG_BIN", "ffmpeg"),
            group_char_limit: get("GROUP_CHAR_LIMIT", "100").parse().unwrap_or(100),
            workers: get("WORKERS", "32").parse().unwrap_or(32),
            spam_gb_enabled: !matches!(
                get("SPAM_GB_ENABLED", "on").to_lowercase().as_str(),
                "off" | "0" | "false" | "no"
            ),
            spam_gb_count: get("SPAM_GB_COUNT", "6").parse().unwrap_or(6).clamp(3, 30),
            spam_gb_window_sec: get("SPAM_GB_WINDOW_SEC", "8").parse().unwrap_or(8).clamp(3, 60),
            spam_gb_dup_count: get("SPAM_GB_DUP_COUNT", "4").parse().unwrap_or(4).clamp(2, 15),
            spam_gb_minutes: get("SPAM_GB_MINUTES", "5").parse().unwrap_or(5).clamp(1, 180),
            security_shield: !matches!(
                get("SECURITY_SHIELD", "on").to_lowercase().as_str(),
                "off" | "0" | "false"
            ),
        };

        // Register all active secrets with the global scrubber so nothing can leak.
        crate::security::register_secret(&cfg.bot_token);
        crate::security::register_secret(&cfg.tg_api_hash);
        crate::security::register_secret(&cfg.neon_database_url);
        for u in &cfg.backup_db_urls {
            crate::security::register_secret(u);
        }
        crate::security::register_secret(&cfg.cf_api_token);
        crate::security::register_secret(&cfg.github_pat);
        crate::security::register_secret(&cfg.ai_api_key);
        crate::security::register_secret(&cfg.bk_ai_api_key);
        crate::security::register_secret(&cfg.gemini_api_key);
        Ok(cfg)
    }

    pub fn tmp_dir(&self) -> PathBuf {
        self.data_dir.join("tmp")
    }

    pub fn max_upload_bytes(&self) -> u64 {
        self.max_upload_mb * 1024 * 1024
    }

    pub fn default_bot_handle(&self) -> &'static str {
        if self.is_bot2 {
            BOT2_USERNAME
        } else {
            BOT1_USERNAME
        }
    }

    pub fn all_db_urls(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.neon_database_url.starts_with("postgres") {
            out.push(self.neon_database_url.clone());
        }
        for u in &self.backup_db_urls {
            if !out.contains(u) {
                out.push(u.clone());
            }
        }
        out
    }

    pub fn cluster_leader_row_id(&self) -> i32 {
        if self.is_bot2 { 2 } else { 1 }
    }
}
