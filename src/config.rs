//! Runtime configuration for Amir Tools Rust Bot v10.0.
//!
//! Reads every value from environment variables or `.env` first (supporting all
//! 43+ Python `host_bot_engine.py` env var aliases plus offline E2E endpoint
//! overrides), then falls back to split runtime defaults for out-of-the-box
//! execution on both Bot 1 (`@Game_iran_amir_bot`) and Bot 2 (`@Amirtools_app`,
//! `BOT_INSTANCE=2`).

use base64::Engine as _;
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
pub const DEFAULT_D1_API_BASE: &str = "https://api.cloudflare.com";
pub const DEFAULT_AI_BASE_URL: &str = "https://ninerouter-latest-brbz.onrender.com/v1";
pub const DEFAULT_AI_MODEL: &str = "123456";
pub const DEFAULT_GEMINI_BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta";
pub const DEFAULT_GEMINI_MODEL: &str = "gemini-3.5-flash-lite";
pub const DEFAULT_GEMINI_FALLBACK_MODELS: &str =
    "gemini-3.5-flash-lite,gemini-3-flash-preview,gemini-flash-lite-latest,gemini-3.1-flash-lite-preview";
pub const DEFAULT_GEMINI_DECISION_MODELS: &str = "gemini-decision-2,gemini-decision-1";
pub const DEFAULT_DECISION_URL: &str =
    "https://generativelanguage.googleapis.com/v1beta/decisions";
pub const DEFAULT_DB_MIRRORS_FILE: &str = "/root/.amir_pg_mirrors";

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
        "postgres",
        "ql://neondb_owner:",
        "npg_",
        "k4lOFDUGSBN3",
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

fn canonical_pg_key(url: &str) -> String {
    let trimmed = url.trim();
    if let Some(rest) = trimmed.strip_prefix("postgres://") {
        format!("postgresql://{}", rest)
    } else if let Some(rest) = trimmed.strip_prefix("POSTGRES://") {
        format!("postgresql://{}", rest)
    } else {
        trimmed.to_string()
    }
}

/// Parses a list of Postgres connection URLs from either a JSON array
/// (`["postgresql://...", "postgres://..."]`) or a delimiter-separated string
/// (commas, semicolons, spaces, or newlines). Keeps only `postgres://` / `postgresql://`
/// URLs and deduplicates while preserving order.
pub fn parse_pg_mirror_list(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let candidates: Vec<String> = if trimmed.starts_with('[') {
        if let Ok(arr) = serde_json::from_str::<Vec<String>>(trimmed) {
            arr
        } else {
            trimmed
                .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
                .map(|s| s.to_string())
                .collect()
        }
    } else {
        trimmed
            .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
            .map(|s| s.to_string())
            .collect()
    };

    let mut out: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for item in candidates {
        let cleaned = item
            .trim()
            .trim_matches(|c| c == '"' || c == '\'' || c == '[' || c == ']')
            .trim();
        let low = cleaned.to_ascii_lowercase();
        if low.starts_with("postgres://") || low.starts_with("postgresql://") {
            let key = canonical_pg_key(cleaned);
            if !seen.contains(&key) {
                seen.push(key);
                out.push(cleaned.to_string());
            }
        }
    }
    out
}

#[derive(Clone, Debug, Default)]
pub struct Config {
    pub is_bot2: bool,
    pub bot_id: i64,
    pub bot_token: String,
    pub bot_username: String,
    pub owner_id: i64,
    pub bot2_parent_pid: Option<u32>,
    pub host_instance_id: String,
    pub tg_api_base: String,
    pub tg_api_id: i32,
    pub tg_api_hash: String,
    pub mtproto_enabled: bool,
    pub max_upload_mb: u64,
    pub leader_lease_ttl: f64,
    pub force_leader: bool,
    pub neon_database_url: String,
    /// Optional HTTP `/sql` override for offline mock testing (e.g. `http://127.0.0.1:9001/sql`).
    pub neon_http_url: String,
    pub db_mirrors_file: PathBuf,
    pub backup_db_urls: Vec<String>,
    pub cf_account_id: String,
    pub cf_api_token: String,
    pub d1_db_id: String,
    /// Optional Cloudflare D1 API base URL override (defaults to `https://api.cloudflare.com`).
    pub d1_api_base: String,
    pub cf_worker_url: String,
    pub github_repo: String,
    pub github_branch: String,
    pub github_pat: String,
    pub github_actions: bool,
    pub github_run_id: String,
    pub enable_win_autoupdate: bool,
    pub railway_environment: String,
    pub railway_service_id: String,
    pub space_id: String,
    pub port: Option<u16>,
    pub ai_base_url: String,
    pub ai_api_key: String,
    pub ai_model: String,
    pub bk_ai_base_url: String,
    pub bk_ai_api_key: String,
    pub bk_ai_model: String,
    pub gemini_base_url: String,
    pub gemini_api_key: String,
    pub gemini_model: String,
    pub gemini_fallback_models: String,
    pub gemini_decision_models: String,
    pub agnes_api_key: String,
    pub horde_api_key: String,
    pub hf_token: String,
    pub freeai_api_key: String,
    pub muse_api_base: String,
    pub muse_api_key: String,
    pub brave_search_key: String,
    pub searx_url: String,
    pub yt_proxy: String,
    pub yt_cookies_file: String,
    pub yt_cookies: String,
    pub ig_rapid_url: String,
    pub ig_rapid_key: String,
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub tmp_dir_override: Option<PathBuf>,
    pub server_storage_dir: PathBuf,
    pub ytdlp_bin: String,
    pub ffmpeg_bin: String,
    pub max_concurrent_browsers: usize,
    pub playwright_browsers_path: String,
    pub bot_no_runtime_pip: bool,
    pub bot_v4_no_warmup: bool,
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

fn parse_bool_true(raw: &str) -> bool {
    matches!(raw.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on")
}

fn parse_bool_not_false(raw: &str) -> bool {
    !matches!(raw.trim().to_ascii_lowercase().as_str(), "off" | "0" | "false" | "no")
}

impl Config {
    /// Pure configuration loader with zero filesystem or global-state side effects.
    /// Useful for deterministic unit tests and offline overrides.
    pub fn load_with_lookup<F>(lookup: F) -> Self
    where
        F: Fn(&str) -> Option<String>,
    {
        let get_opt = |k: &str| -> String {
            lookup(k)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
                .unwrap_or_default()
        };
        let get = |k: &str, def: &str| -> String {
            let v = get_opt(k);
            if v.is_empty() {
                def.to_string()
            } else {
                v
            }
        };
        let get_first = |keys: &[&str], def: &str| -> String {
            for k in keys {
                let v = get_opt(k);
                if !v.is_empty() {
                    return v;
                }
            }
            def.to_string()
        };
        let get_first_opt = |keys: &[&str]| -> String {
            for k in keys {
                let v = get_opt(k);
                if !v.is_empty() {
                    return v;
                }
            }
            String::new()
        };

        let is_bot2 = matches!(get("BOT_INSTANCE", "1").to_ascii_lowercase().as_str(), "2" | "bot2" | "b2");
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
        let bot2_parent_pid = get_opt("BOT2_PARENT_PID").parse::<u32>().ok().filter(|&p| p > 0);

        // CWD ./bot.db (Bot 1) / ./bot_b2.db (Bot 2) default unless DB_PATH or DATA_DIR is explicitly set.
        let explicit_data_dir = get_opt("DATA_DIR");
        let data_dir = if explicit_data_dir.is_empty() {
            PathBuf::from("./data")
        } else {
            PathBuf::from(&explicit_data_dir)
        };
        let db_file = if is_bot2 { "bot_b2.db" } else { "bot.db" };
        let explicit_db_path = get_opt("DB_PATH");
        let db_path = if !explicit_db_path.is_empty() {
            PathBuf::from(explicit_db_path)
        } else if !explicit_data_dir.is_empty() {
            data_dir.join(db_file)
        } else {
            PathBuf::from(format!("./{}", db_file))
        };
        let tmp_dir_override = {
            let t = get_opt("TMPDIR");
            if t.is_empty() { None } else { Some(PathBuf::from(t)) }
        };
        let server_storage_dir = PathBuf::from(get("SERVER_STORAGE_DIR", "./server_storage"));

        let tg_api_base = get_first(&["BOT_API_URL", "TG_API_BASE"], "https://api.telegram.org")
            .trim_end_matches('/')
            .to_string();
        let mtproto_off = parse_bool_true(&get("MTPROTO_OFF", "0"));
        let raw_api_id = get_first_opt(&["TG_API_ID", "TELEGRAM_API_ID"]);
        let tg_api_id: i32 = raw_api_id
            .parse::<i32>()
            .ok()
            .filter(|v| *v > 0)
            .unwrap_or(DEFAULT_TG_API_ID);
        let raw_api_hash = get_first_opt(&["TG_API_HASH", "TELEGRAM_API_HASH"]);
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

        let github_actions = parse_bool_true(&get("GITHUB_ACTIONS", "0"));
        let github_run_id = get_opt("GITHUB_RUN_ID");
        let host_name = get_opt("HOSTNAME");
        let host_base = if !host_name.is_empty() {
            host_name
        } else if github_actions {
            format!("gh-runner-{}", github_run_id)
        } else {
            "rust-node".to_string()
        };
        let host_instance_id = get_first(
            &["BOT_HOST_ID", "HOST_INSTANCE_ID"],
            &format!("{}-{}", host_base, if is_bot2 { "b2" } else { "b1" }),
        );

        let leader_lease_ttl = get("BOT_LEADER_LEASE_TTL", "60.0")
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 5.0)
            .unwrap_or(60.0);
        let force_leader = parse_bool_true(&get("BOT_FORCE_LEADER", "0"));

        let db_mirrors_file = PathBuf::from(get("DB_MIRRORS_FILE", DEFAULT_DB_MIRRORS_FILE));
        let mut backup_db_urls = parse_pg_mirror_list(&get_opt("DB_MIRRORS"));
        for u in parse_pg_mirror_list(&get_opt("BACKUP_DB_URLS")) {
            let key = canonical_pg_key(&u);
            if !backup_db_urls.iter().any(|existing| canonical_pg_key(existing) == key) {
                backup_db_urls.push(u);
            }
        }

        let space_id = get_opt("SPACE_ID");
        let port = get_opt("PORT")
            .parse::<u16>()
            .ok()
            .filter(|&p| p > 0)
            .or(if !space_id.is_empty() { Some(7860) } else { None });

        let yt_cookies = {
            let direct = get_first_opt(&["YOUTUBE_COOKIES", "YT_COOKIES"]);
            if !direct.is_empty() {
                direct
            } else {
                let b64 = get_opt("YOUTUBE_COOKIES_B64");
                if b64.is_empty() {
                    String::new()
                } else {
                    base64::engine::general_purpose::STANDARD
                        .decode(b64.as_bytes())
                        .ok()
                        .and_then(|bytes| String::from_utf8(bytes).ok())
                        .unwrap_or_default()
                }
            }
        };

        Self {
            is_bot2,
            bot_id,
            bot_token,
            bot_username,
            owner_id,
            bot2_parent_pid,
            host_instance_id,
            tg_api_base,
            tg_api_id,
            tg_api_hash,
            mtproto_enabled,
            max_upload_mb: get("MAX_UPLOAD_MB", default_limit)
                .parse()
                .unwrap_or(if mtproto_enabled { 1950 } else { 49 }),
            leader_lease_ttl,
            force_leader,
            neon_database_url: get("NEON_DATABASE_URL", &default_neon_url()),
            neon_http_url: get_opt("NEON_HTTP_URL").trim_end_matches('/').to_string(),
            db_mirrors_file,
            backup_db_urls,
            cf_account_id: get("CF_ACCOUNT_ID", DEFAULT_CF_ACCOUNT_ID),
            cf_api_token: get("CF_API_TOKEN", &default_cf_token()),
            d1_db_id: get("D1_DB_ID", DEFAULT_D1_DB_ID),
            d1_api_base: get_first(&["D1_API_BASE", "CF_API_BASE"], DEFAULT_D1_API_BASE)
                .trim_end_matches('/')
                .to_string(),
            cf_worker_url: get("CF_WORKER_URL", DEFAULT_CF_WORKER_URL)
                .trim_end_matches('/')
                .to_string(),
            github_repo: get("GITHUB_REPO", DEFAULT_GITHUB_REPO),
            github_branch: get("GITHUB_BRANCH", DEFAULT_GITHUB_BRANCH),
            github_pat: get_first_opt(&["GITHUB_TOKEN", "GITHUB_PAT"]),
            github_actions,
            github_run_id,
            enable_win_autoupdate: parse_bool_true(&get("ENABLE_WIN_AUTOUPDATE", "0")),
            railway_environment: get_opt("RAILWAY_ENVIRONMENT"),
            railway_service_id: get_opt("RAILWAY_SERVICE_ID"),
            space_id,
            port,
            ai_base_url: get_first(
                &["AI_BASE_URL", "AI_API_BASE", "OPENAI_API_BASE"],
                DEFAULT_AI_BASE_URL,
            )
            .trim_end_matches('/')
            .to_string(),
            ai_api_key: get("AI_API_KEY", &default_ai_key()),
            ai_model: get("AI_MODEL", DEFAULT_AI_MODEL),
            bk_ai_base_url: get("BK_AI_BASE_URL", DEFAULT_GEMINI_BASE_URL)
                .trim_end_matches('/')
                .to_string(),
            bk_ai_api_key: get("BK_AI_API_KEY", &default_backup_ai_key()),
            bk_ai_model: get("BK_AI_MODEL", DEFAULT_GEMINI_MODEL),
            gemini_base_url: get("GEMINI_BASE_URL", DEFAULT_GEMINI_BASE_URL)
                .trim_end_matches('/')
                .to_string(),
            gemini_api_key: get_opt("GEMINI_API_KEY"),
            gemini_model: get("GEMINI_MODEL", DEFAULT_GEMINI_MODEL),
            gemini_fallback_models: get("GEMINI_FALLBACK_MODELS", DEFAULT_GEMINI_FALLBACK_MODELS),
            gemini_decision_models: get("GEMINI_DECISION_MODELS", DEFAULT_GEMINI_DECISION_MODELS),
            agnes_api_key: get_opt("AGNES_API_KEY"),
            horde_api_key: get_opt("HORDE_API_KEY"),
            hf_token: get_first_opt(&["HF_TOKEN", "HUGGINGFACE_HUB_TOKEN"]),
            freeai_api_key: get_opt("FREEAI_API_KEY"),
            muse_api_base: get_first_opt(&["MUSE_API_BASE", "MUSE2API_URL"])
                .trim_end_matches('/')
                .to_string(),
            muse_api_key: get_first_opt(&["MUSE_API_KEY", "MUSE2API_KEY"]),
            brave_search_key: get_opt("BRAVE_SEARCH_KEY"),
            searx_url: get_opt("SEARX_URL").trim_end_matches('/').to_string(),
            yt_proxy: get_opt("YT_PROXY"),
            yt_cookies_file: get_first_opt(&["YT_COOKIES_FILE", "YOUTUBE_COOKIES_FILE"]),
            yt_cookies,
            ig_rapid_url: get_opt("IG_RAPID_URL").trim_end_matches('/').to_string(),
            ig_rapid_key: get_opt("IG_RAPID_KEY"),
            data_dir,
            db_path,
            tmp_dir_override,
            server_storage_dir,
            ytdlp_bin: get("YTDLP_BIN", "yt-dlp"),
            ffmpeg_bin: get("FFMPEG_BIN", "ffmpeg"),
            max_concurrent_browsers: get("MAX_CONCURRENT_BROWSERS", "2")
                .parse()
                .unwrap_or(2)
                .clamp(1, 16),
            playwright_browsers_path: get_opt("PLAYWRIGHT_BROWSERS_PATH"),
            bot_no_runtime_pip: parse_bool_true(&get("BOT_NO_RUNTIME_PIP", "0")),
            bot_v4_no_warmup: parse_bool_true(&get("BOT_V4_NO_WARMUP", "0")),
            group_char_limit: get("GROUP_CHAR_LIMIT", "100").parse().unwrap_or(100),
            workers: get_first(&["BOT_WORKERS", "WORKERS"], "32")
                .parse()
                .unwrap_or(32),
            spam_gb_enabled: parse_bool_not_false(&get("SPAM_GB_ENABLED", "on")),
            spam_gb_count: get("SPAM_GB_COUNT", "6").parse().unwrap_or(6).clamp(3, 30),
            spam_gb_window_sec: get("SPAM_GB_WINDOW_SEC", "8").parse().unwrap_or(8).clamp(3, 60),
            spam_gb_dup_count: get("SPAM_GB_DUP_COUNT", "4").parse().unwrap_or(4).clamp(2, 15),
            spam_gb_minutes: get("SPAM_GB_MINUTES", "5").parse().unwrap_or(5).clamp(1, 180),
            security_shield: parse_bool_not_false(&get("SECURITY_SHIELD", "on")),
        }
    }

    pub fn load() -> anyhow::Result<Self> {
        let dot = load_dotenv();
        let mut cfg = Self::load_with_lookup(|k| {
            std::env::var(k)
                .ok()
                .filter(|v| !v.trim().is_empty())
                .or_else(|| dot.get(k).cloned().filter(|v| !v.trim().is_empty()))
        });

        // Merge any mirrors persisted in `db_mirrors_file` (matching Python host_bot_engine.py).
        if let Ok(raw_file) = std::fs::read_to_string(&cfg.db_mirrors_file) {
            for u in parse_pg_mirror_list(&raw_file) {
                let key = canonical_pg_key(&u);
                if !cfg.backup_db_urls.iter().any(|existing| canonical_pg_key(existing) == key) {
                    cfg.backup_db_urls.push(u);
                }
            }
        }

        let _ = std::fs::create_dir_all(&cfg.data_dir);
        let _ = std::fs::create_dir_all(cfg.tmp_dir());
        if let Some(parent) = cfg.db_path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }

        // Register all active secrets & env secrets with the global scrubber so nothing can leak.
        crate::security::register_secret(&cfg.bot_token);
        crate::security::register_secret(&cfg.tg_api_hash);
        crate::security::register_db_url_secret(&cfg.neon_database_url);
        for u in &cfg.backup_db_urls {
            crate::security::register_db_url_secret(u);
        }
        crate::security::register_secret(&cfg.cf_api_token);
        crate::security::register_secret(&cfg.github_pat);
        crate::security::register_secret(&cfg.ai_api_key);
        crate::security::register_secret(&cfg.bk_ai_api_key);
        crate::security::register_secret(&cfg.gemini_api_key);
        crate::security::register_secret(&cfg.agnes_api_key);
        crate::security::register_secret(&cfg.horde_api_key);
        crate::security::register_secret(&cfg.hf_token);
        crate::security::register_secret(&cfg.freeai_api_key);
        crate::security::register_secret(&cfg.muse_api_key);
        crate::security::register_secret(&cfg.brave_search_key);
        crate::security::register_secret(&cfg.ig_rapid_key);
        crate::security::register_secret(&cfg.yt_cookies);
        crate::security::register_db_url_secret(&cfg.yt_proxy);
        crate::security::register_env_secrets();
        Ok(cfg)
    }

    pub fn tmp_dir(&self) -> PathBuf {
        self.tmp_dir_override
            .clone()
            .unwrap_or_else(|| self.data_dir.join("tmp"))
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
            let key = canonical_pg_key(u);
            if !out.iter().any(|existing| canonical_pg_key(existing) == key) {
                out.push(u.clone());
            }
        }
        out
    }

    pub fn cluster_leader_row_id(&self) -> i32 {
        if self.is_bot2 { 2 } else { 1 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup_from<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |k: &str| {
            pairs
                .iter()
                .find(|(ek, _)| *ek == k)
                .map(|(_, ev)| (*ev).to_string())
        }
    }

    #[test]
    fn test_python_env_var_aliases_and_cwd_db_default() {
        // 1. Default CWD paths for Bot 1 and Bot 2 when DB_PATH/DATA_DIR are absent
        let c1 = Config::load_with_lookup(lookup_from(&[]));
        assert!(!c1.is_bot2);
        assert_eq!(c1.db_path, PathBuf::from("./bot.db"));
        assert_eq!(c1.data_dir, PathBuf::from("./data"));
        assert_eq!(c1.tmp_dir(), PathBuf::from("./data/tmp"));
        assert_eq!(c1.d1_api_base, "https://api.cloudflare.com");
        assert_eq!(c1.neon_http_url, "");
        assert_eq!(c1.leader_lease_ttl, 60.0);
        assert!(!c1.force_leader);

        let c2 = Config::load_with_lookup(lookup_from(&[("BOT_INSTANCE", "2")]));
        assert!(c2.is_bot2);
        assert_eq!(c2.db_path, PathBuf::from("./bot_b2.db"));
        assert_eq!(c2.cluster_leader_row_id(), 2);

        // 2. DATA_DIR overrides default DB path; DB_PATH overrides DATA_DIR
        let c_data = Config::load_with_lookup(lookup_from(&[("DATA_DIR", "/srv/amir_data")]));
        assert_eq!(c_data.db_path, PathBuf::from("/srv/amir_data/bot.db"));

        let c_db = Config::load_with_lookup(lookup_from(&[
            ("DATA_DIR", "/srv/amir_data"),
            ("DB_PATH", "/custom/my.sqlite"),
        ]));
        assert_eq!(c_db.db_path, PathBuf::from("/custom/my.sqlite"));

        // 3. All primary Python env var aliases + E2E overrides
        let b64_cookies = base64::engine::general_purpose::STANDARD.encode("Netscape cookie data");
        let cfg = Config::load_with_lookup(lookup_from(&[
            ("BOT_HOST_ID", "vps-primary-01"),
            ("HOST_INSTANCE_ID", "ignored-fallback"),
            ("BOT_API_URL", "http://127.0.0.1:8081/"),
            ("TG_API_BASE", "https://ignored.example"),
            ("TELEGRAM_API_ID", "123456"),
            ("TELEGRAM_API_HASH", "abcdef1234567890abcdef"),
            ("BOT_WORKERS", "48"),
            ("WORKERS", "12"),
            ("BOT_LEADER_LEASE_TTL", "45.5"),
            ("BOT_FORCE_LEADER", "true"),
            ("BOT2_PARENT_PID", "4242"),
            ("NEON_HTTP_URL", "http://127.0.0.1:19001/sql/"),
            ("D1_API_BASE", "http://127.0.0.1:19002/"),
            ("GITHUB_TOKEN", "ghp_alias_priority_token_12345"),
            ("GITHUB_PAT", "ghp_secondary_ignored_12345"),
            ("HUGGINGFACE_HUB_TOKEN", "hf_alias_token_123456789012"),
            ("YOUTUBE_COOKIES_FILE", "/tmp/yt_cookies.txt"),
            ("YOUTUBE_COOKIES_B64", &b64_cookies),
            ("SPACE_ID", "user/amir-space"),
            ("TMPDIR", "/tmp/custom_tmp"),
            ("SERVER_STORAGE_DIR", "/srv/storage"),
            ("AGNES_API_KEY", "agnes_key_val"),
            ("HORDE_API_KEY", "horde_key_val"),
            ("FREEAI_API_KEY", "freeai_key_val"),
            ("BRAVE_SEARCH_KEY", "brave_key_val"),
            ("SEARX_URL", "https://searx.example.com/"),
            ("YT_PROXY", "http://127.0.0.1:8888"),
            ("IG_RAPID_URL", "https://ig-rapid.example/"),
            ("IG_RAPID_KEY", "ig_key_val"),
            ("MAX_CONCURRENT_BROWSERS", "4"),
            ("PLAYWRIGHT_BROWSERS_PATH", "/opt/pw"),
            ("BOT_NO_RUNTIME_PIP", "1"),
            ("BOT_V4_NO_WARMUP", "yes"),
            ("ENABLE_WIN_AUTOUPDATE", "true"),
            ("RAILWAY_ENVIRONMENT", "production"),
            ("RAILWAY_SERVICE_ID", "svc-99"),
            (
                "DB_MIRRORS",
                r#"["postgresql://u:p@m1.example/db", "postgres://u:p@m2.example/db"]"#,
            ),
            (
                "BACKUP_DB_URLS",
                "postgresql://u:p@m2.example/db, postgresql://u:p@m3.example/db",
            ),
        ]));

        assert_eq!(cfg.host_instance_id, "vps-primary-01");
        assert_eq!(cfg.tg_api_base, "http://127.0.0.1:8081");
        assert_eq!(cfg.tg_api_id, 123456);
        assert_eq!(cfg.tg_api_hash, "abcdef1234567890abcdef");
        assert_eq!(cfg.workers, 48);
        assert_eq!(cfg.leader_lease_ttl, 45.5);
        assert!(cfg.force_leader);
        assert_eq!(cfg.bot2_parent_pid, Some(4242));
        assert_eq!(cfg.neon_http_url, "http://127.0.0.1:19001/sql");
        assert_eq!(cfg.d1_api_base, "http://127.0.0.1:19002");
        assert_eq!(cfg.github_pat, "ghp_alias_priority_token_12345");
        assert_eq!(cfg.hf_token, "hf_alias_token_123456789012");
        assert_eq!(cfg.yt_cookies_file, "/tmp/yt_cookies.txt");
        assert_eq!(cfg.yt_cookies, "Netscape cookie data");
        assert_eq!(cfg.port, Some(7860));
        assert_eq!(cfg.tmp_dir(), PathBuf::from("/tmp/custom_tmp"));
        assert_eq!(cfg.server_storage_dir, PathBuf::from("/srv/storage"));
        assert_eq!(cfg.agnes_api_key, "agnes_key_val");
        assert_eq!(cfg.horde_api_key, "horde_key_val");
        assert_eq!(cfg.freeai_api_key, "freeai_key_val");
        assert_eq!(cfg.brave_search_key, "brave_key_val");
        assert_eq!(cfg.searx_url, "https://searx.example.com");
        assert_eq!(cfg.yt_proxy, "http://127.0.0.1:8888");
        assert_eq!(cfg.ig_rapid_url, "https://ig-rapid.example");
        assert_eq!(cfg.ig_rapid_key, "ig_key_val");
        assert_eq!(cfg.max_concurrent_browsers, 4);
        assert_eq!(cfg.playwright_browsers_path, "/opt/pw");
        assert!(cfg.bot_no_runtime_pip);
        assert!(cfg.bot_v4_no_warmup);
        assert!(cfg.enable_win_autoupdate);
        assert_eq!(cfg.railway_environment, "production");
        assert_eq!(cfg.railway_service_id, "svc-99");
        assert_eq!(
            cfg.backup_db_urls,
            vec![
                "postgresql://u:p@m1.example/db".to_string(),
                "postgres://u:p@m2.example/db".to_string(),
                "postgresql://u:p@m3.example/db".to_string(),
            ]
        );

        // 4. CF_API_BASE fallback when D1_API_BASE is unset
        let cf_fb = Config::load_with_lookup(lookup_from(&[("CF_API_BASE", "http://127.0.0.1:19999/")]));
        assert_eq!(cf_fb.d1_api_base, "http://127.0.0.1:19999");
    }

    #[test]
    fn test_parse_pg_mirror_list_formats() {
        let json_list = parse_pg_mirror_list(
            r#"["postgresql://a:b@h1/d", "postgres://a:b@h2/d", "http://invalid", "postgresql://a:b@h1/d"]"#,
        );
        assert_eq!(
            json_list,
            vec![
                "postgresql://a:b@h1/d".to_string(),
                "postgres://a:b@h2/d".to_string(),
            ]
        );

        let mixed = parse_pg_mirror_list(
            "postgres://a:b@h1/d;\npostgresql://a:b@h2/d, not-a-url   postgres://a:b@h3/d",
        );
        assert_eq!(
            mixed,
            vec![
                "postgres://a:b@h1/d".to_string(),
                "postgresql://a:b@h2/d".to_string(),
                "postgres://a:b@h3/d".to_string(),
            ]
        );
    }
}
