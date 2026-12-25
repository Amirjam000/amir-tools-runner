//! Antigravity CLI (`agy`) integration strictly scoped to **IMAGE GENERATION & EDITING ONLY**.
//!
//! Per owner directive: `agy` MUST NEVER be wired into text/LLM chat (`call_llm_raw`)
//! or general reasoning pipelines. It is invoked exclusively for `generate_image` /
//! `edit_image` (with automatic fallback to Pollinations) and admin CLI management
//! (`adm_agy_*`).

use crate::config::Config;
use crate::db::Store;
use crate::security::scrub_secrets_text;
use crate::tg::{html_escape, InlineBtn, Keyboard};
use anyhow::Result;
use regex::Regex;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::process::Command;

static AGY_IMG_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
static AGY_COOLDOWN_UNTIL: OnceLock<Mutex<f64>> = OnceLock::new();
static AGY_LAST_ERR: OnceLock<Mutex<String>> = OnceLock::new();

fn img_lock() -> &'static tokio::sync::Mutex<()> {
    AGY_IMG_LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn cooldown_slot() -> &'static Mutex<f64> {
    AGY_COOLDOWN_UNTIL.get_or_init(|| Mutex::new(0.0))
}

fn last_err_slot() -> &'static Mutex<String> {
    AGY_LAST_ERR.get_or_init(|| Mutex::new(String::new()))
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn is_cooling() -> bool {
    cooldown_slot()
        .lock()
        .map(|g| *g > now_secs())
        .unwrap_or(false)
}

pub fn cooldown_remaining_secs() -> u64 {
    cooldown_slot()
        .lock()
        .map(|g| (*g - now_secs()).max(0.0) as u64)
        .unwrap_or(0)
}

pub fn set_cooldown(secs: u64) {
    if let Ok(mut g) = cooldown_slot().lock() {
        *g = now_secs() + secs as f64;
    }
}

pub fn clear_cooldown() {
    if let Ok(mut g) = cooldown_slot().lock() {
        *g = 0.0;
    }
    if let Ok(mut e) = last_err_slot().lock() {
        e.clear();
    }
}

fn record_last_err(err: &str) {
    if let Ok(mut e) = last_err_slot().lock() {
        *e = scrub_secrets_text(err).chars().take(180).collect();
    }
}

pub fn last_error() -> String {
    last_err_slot()
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default()
}

fn agy_home_dir() -> PathBuf {
    if let Ok(h) = std::env::var("HOME") {
        let p = PathBuf::from(h.trim());
        if !p.as_os_str().is_empty() {
            return p;
        }
    }
    PathBuf::from("/root")
}

/// Returns an isolated empty workspace directory so `agy` never sees repo/secrets.
pub fn agy_safe_workdir(cfg: &Config) -> PathBuf {
    let base = if !cfg.server_storage_dir.as_os_str().is_empty() {
        cfg.server_storage_dir.clone()
    } else {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    };
    let ws = base.join(".agy_safe_ws");
    let _ = std::fs::create_dir_all(&ws);
    ws
}

/// Locates the `agy` binary across `PATH` and standard install directories.
pub fn find_agy_binary() -> Option<PathBuf> {
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let cand = dir.join("agy");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    let home = agy_home_dir();
    let candidates = [
        home.join(".local/bin/agy"),
        PathBuf::from("/root/.local/bin/agy"),
        PathBuf::from("/usr/local/bin/agy"),
        home.join("bin/agy"),
    ];
    candidates.into_iter().find(|c| c.is_file())
}

/// Enforces strict tool permissions in `<home>/.gemini/antigravity/settings.json`
/// so `agy` cannot execute arbitrary shell commands or edit repo files.
pub fn ensure_agy_safe_settings(home_dir: &Path, auth_mode: &str) -> Result<()> {
    let dir = home_dir.join(".gemini/antigravity");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("settings.json");
    let mut data: Value = if path.is_file() {
        std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .filter(|v: &Value| v.is_object())
            .unwrap_or_else(|| json!({}))
    } else {
        json!({})
    };
    let obj = data.as_object_mut().expect("settings root is object");
    obj.insert("toolPermission".to_string(), json!("strict"));
    if !auth_mode.trim().is_empty() {
        obj.insert("modelProvider".to_string(), json!(auth_mode.trim()));
    }
    let perms = obj
        .entry("permissions".to_string())
        .or_insert_with(|| json!({}));
    if !perms.is_object() {
        *perms = json!({});
    }
    let deny = perms
        .as_object_mut()
        .expect("perms is object")
        .entry("deny".to_string())
        .or_insert_with(|| json!([]));
    if !deny.is_array() {
        *deny = json!([]);
    }
    let arr = deny.as_array_mut().expect("deny is array");
    for rule in ["command(*)", "write_file(*)", "edit_file(*)"] {
        if !arr.iter().any(|v| v.as_str() == Some(rule)) {
            arr.push(json!(rule));
        }
    }
    std::fs::write(&path, serde_json::to_string_pretty(&data)?)?;
    Ok(())
}

/// Returns `true` only when `agy` image engine is enabled, installed, and authenticated.
pub fn agy_image_enabled(store: &Store) -> bool {
    if store.get_cfg("img_agy_enabled", "on") == "off" {
        return false;
    }
    if find_agy_binary().is_none() {
        return false;
    }
    let has_key = !store.get_cfg("agy_api_key", "").trim().is_empty();
    let logged_in = store.get_cfg("agy_logged_in", "0") == "1";
    let home = agy_home_dir();
    let has_oauth = home.join(".gemini/antigravity/oauth_creds.json").is_file()
        || home.join(".gemini/oauth_creds.json").is_file();
    has_key || logged_in || has_oauth
}

/// Instruction sent to `agy` strictly for image generation.
pub fn agy_image_instruction(prompt: &str, aspect: &str) -> String {
    let ar = normalize_aspect(aspect);
    format!(
        "Generate an image using your built-in image generation tool matching this prompt verbatim (aspect ratio {}):\n{}\nSave the generated image as a PNG file named out.png in the current directory. Reply only with DONE.",
        ar,
        prompt.trim()
    )
}

/// Instruction sent to `agy` strictly for editing `input.png` into `out.png`.
pub fn agy_image_edit_instruction(instruction: &str) -> String {
    format!(
        "Edit the image file input.png in the current directory with your image generation/editing tool. Apply exactly this instruction and keep everything else in the image unchanged:\n{}\nSave the edited image as a PNG file named out.png in the current directory. Reply only with DONE.",
        instruction.trim()
    )
}

pub fn normalize_aspect(aspect: &str) -> &'static str {
    match aspect.trim() {
        "16:9" | "landscape" | "wide" => "16:9",
        "9:16" | "portrait" | "story" | "vertical" => "9:16",
        "4:3" => "4:3",
        "3:4" => "3:4",
        _ => "1:1",
    }
}

pub fn aspect_dimensions(aspect: &str) -> (u32, u32) {
    match normalize_aspect(aspect) {
        "16:9" => (1280, 720),
        "9:16" => (720, 1280),
        "4:3" => (1024, 768),
        "3:4" => (768, 1024),
        _ => (1024, 1024),
    }
}

fn strip_ansi(s: &str) -> String {
    static ANSI_RE: OnceLock<Regex> = OnceLock::new();
    let re = ANSI_RE.get_or_init(|| Regex::new(r"\x1b\[[0-9;]*[A-Za-z]").unwrap());
    re.replace_all(s, "").into_owned()
}

/// Parses `(response, error)` from an `agy --output-format json` invocation.
pub fn agy_parse_output(rc: i32, raw_stdout: &str, raw_stderr: &str) -> (String, String) {
    let out = strip_ansi(raw_stdout).trim().to_string();
    let err_s = strip_ansi(raw_stderr).trim().to_string();

    let parsed: Option<Value> = if !out.is_empty() {
        serde_json::from_str::<Value>(&out).ok().or_else(|| {
            static JSON_TAIL_RE: OnceLock<Regex> = OnceLock::new();
            let re = JSON_TAIL_RE.get_or_init(|| Regex::new(r"(?s)(\{.*\})\s*$").unwrap());
            re.captures(&out)
                .and_then(|c| c.get(1))
                .and_then(|m| serde_json::from_str::<Value>(m.as_str()).ok())
        })
    } else {
        None
    };

    if let Some(Value::Object(map)) = parsed {
        let st = map
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_uppercase();
        let resp = map
            .get("response")
            .or_else(|| map.get("text"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let err = map
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if st == "SUCCESS" && !resp.is_empty() {
            return (resp, String::new());
        }
        let combined = if !err.is_empty() {
            err
        } else if !err_s.is_empty() {
            err_s
        } else if !st.is_empty() {
            format!("status={}", st)
        } else if !out.is_empty() {
            out
        } else {
            format!("exit={}", rc)
        };
        return (resp, combined);
    }

    if rc == 0 && !out.is_empty() {
        (out, String::new())
    } else {
        let err = if !err_s.is_empty() {
            err_s
        } else if !out.is_empty() {
            out
        } else {
            format!("exit={}", rc)
        };
        (String::new(), err)
    }
}

pub fn agy_is_auth_error(err_text: &str) -> bool {
    let low = err_text.to_ascii_lowercase();
    [
        "authentication required",
        "not logged in",
        "please sign in",
        "invalid_grant",
        "secret keyring",
        "gemini_api_key is not set",
        "api key not valid",
        "permission denied",
        "unauthenticated",
        "not eligible",
    ]
    .iter()
    .any(|tok| low.contains(tok))
}

pub fn agy_img_cooldown_secs(err_text: &str) -> u64 {
    let low = err_text.to_ascii_lowercase();
    if low.contains("auth") || agy_is_auth_error(&low) {
        1800
    } else if low.contains("no image file") || low.contains("invalid") {
        900
    } else if low.contains("busy") {
        30
    } else if low.contains("timeout") {
        600
    } else {
        300
    }
}

/// Inspects magic bytes and returns the image extension if valid PNG, JPEG, or WebP.
pub fn detect_image_magic(head: &[u8]) -> Option<&'static str> {
    if head.len() >= 8 && &head[..8] == b"\x89PNG\r\n\x1a\n" {
        Some("png")
    } else if head.len() >= 3 && &head[..3] == b"\xff\xd8\xff" {
        Some("jpg")
    } else if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

fn is_img_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp"))
}

fn file_mtime_secs(path: &Path) -> f64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn collect_images_recursive(dir: &Path, since_ts: f64, out: &mut Vec<(f64, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_images_recursive(&p, since_ts, out);
        } else if p.is_file() && is_img_ext(&p) {
            let mt = file_mtime_secs(&p);
            if since_ts <= 0.0 || mt >= since_ts - 2.0 {
                out.push((mt, p));
            }
        }
    }
}

/// Locates and validates the image file generated by `agy`.
pub fn agy_pick_image_file(
    work_dir: &Path,
    stdout_text: &str,
    since_ts: f64,
    extra_dirs: &[PathBuf],
) -> std::result::Result<(Vec<u8>, PathBuf), String> {
    let mut cands: Vec<(f64, PathBuf)> = Vec::new();
    collect_images_recursive(work_dir, 0.0, &mut cands);

    if cands.is_empty() && !stdout_text.is_empty() {
        static PATH_RE: OnceLock<Regex> = OnceLock::new();
        let re = PATH_RE.get_or_init(|| {
            Regex::new(r#"(?i)((?:/|[A-Za-z]:\\)[^\s"'`<>|]+?\.(?:png|jpe?g|webp))"#).unwrap()
        });
        for cap in re.captures_iter(stdout_text) {
            if let Some(m) = cap.get(1) {
                let p = PathBuf::from(m.as_str().trim_end_matches(['.', ',', ';', ':', ')']));
                if p.is_file() && is_img_ext(&p) {
                    let mt = file_mtime_secs(&p);
                    if since_ts <= 0.0 || mt >= since_ts - 2.0 {
                        cands.push((mt, p));
                    }
                }
            }
        }
    }

    if cands.is_empty() && since_ts > 0.0 {
        for d in extra_dirs {
            collect_images_recursive(d, since_ts, &mut cands);
        }
    }

    if cands.is_empty() {
        return Err("no image file produced".to_string());
    }

    cands.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    for (_, path) in cands {
        if let Ok(bytes) = std::fs::read(&path) {
            if (2000..=30_000_000).contains(&bytes.len()) && detect_image_magic(&bytes).is_some() {
                return Ok((bytes, path));
            }
        }
    }
    Err("image file invalid/too small".to_string())
}

fn agy_extra_artifact_dirs() -> Vec<PathBuf> {
    let home = agy_home_dir();
    vec![
        home.join(".gemini/antigravity/brain"),
        home.join(".gemini/jetski/brain"),
    ]
}

fn apply_agy_env(cmd: &mut Command, store: &Store) {
    let home = agy_home_dir();
    cmd.env("HOME", &home);
    let key = store.get_cfg("agy_api_key", "");
    if !key.trim().is_empty() {
        cmd.env("GEMINI_API_KEY", key.trim());
    }
}

async fn run_agy_image_job(
    cfg: &Config,
    store: &Store,
    input_img: Option<&[u8]>,
    instruction: String,
    timeout_sec: Option<u64>,
) -> std::result::Result<Vec<u8>, String> {
    if !agy_image_enabled(store) {
        return Err("agy image engine off / not signed in".to_string());
    }
    let Some(agy_bin) = find_agy_binary() else {
        return Err("agy binary not found".to_string());
    };
    let t_sec = timeout_sec
        .unwrap_or_else(|| {
            store
                .get_cfg("img_agy_timeout", "90")
                .parse::<u64>()
                .unwrap_or(90)
        })
        .clamp(30, 180);

    let _guard = tokio::time::timeout(Duration::from_secs(5), img_lock().lock())
        .await
        .map_err(|_| "agy busy (another image job)".to_string())?;

    let ws_root = agy_safe_workdir(cfg);
    let prefix = if input_img.is_some() { "imgedit_" } else { "img_" };
    let work_dir = ws_root.join(format!("{}{}", prefix, uuid::Uuid::new_v4()));
    if let Err(e) = std::fs::create_dir_all(&work_dir) {
        return Err(format!("agy mkdir failed: {}", e));
    }

    let in_path = work_dir.join("input.png");
    if let Some(bytes) = input_img {
        if let Err(e) = std::fs::write(&in_path, bytes) {
            let _ = std::fs::remove_dir_all(&work_dir);
            return Err(format!("agy write input failed: {}", e));
        }
    }

    let auth_mode = store.get_cfg("agy_auth_mode", "apikey");
    let _ = ensure_agy_safe_settings(&agy_home_dir(), if auth_mode == "apikey" { "gemini" } else { "oauth" });

    let mut cmd = Command::new(&agy_bin);
    cmd.arg("-p")
        .arg(&instruction)
        .arg("--output-format")
        .arg("json")
        .arg("--print-timeout")
        .arg(format!("{}s", t_sec.saturating_sub(3)))
        .current_dir(&work_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mdl = store.get_cfg("img_agy_model", "");
    if !mdl.trim().is_empty() {
        cmd.arg("--model").arg(mdl.trim());
    }
    apply_agy_env(&mut cmd, store);

    let t0 = now_secs();
    let run_res = tokio::time::timeout(Duration::from_secs(t_sec), cmd.output()).await;

    // Always delete input.png BEFORE scanning so the original can never be returned as output.
    if input_img.is_some() {
        let _ = std::fs::remove_file(&in_path);
    }

    let result = match run_res {
        Ok(Ok(out)) => {
            let rc = out.status.code().unwrap_or(-1);
            let so = String::from_utf8_lossy(&out.stdout).into_owned();
            let se = String::from_utf8_lossy(&out.stderr).into_owned();
            let (resp, perr) = agy_parse_output(rc, &so, &se);
            let combined = format!("{}\n{}", resp, so);
            match agy_pick_image_file(&work_dir, &combined, t0, &agy_extra_artifact_dirs()) {
                Ok((bytes, _)) => {
                    clear_cooldown();
                    Ok(bytes)
                }
                Err(info) => {
                    let msg = if !perr.is_empty() && agy_is_auth_error(&perr) {
                        format!("agy auth error: {}", scrub_secrets_text(&perr))
                    } else {
                        format!("{}; rc={} {}", info, rc, scrub_secrets_text(&perr))
                    };
                    let cd = agy_img_cooldown_secs(&msg);
                    set_cooldown(cd);
                    record_last_err(&msg);
                    Err(msg)
                }
            }
        }
        Ok(Err(e)) => {
            let msg = format!("agy spawn error: {}", scrub_secrets_text(&e.to_string()));
            set_cooldown(agy_img_cooldown_secs(&msg));
            record_last_err(&msg);
            Err(msg)
        }
        Err(_) => {
            let msg = format!("agy image timeout after {}s", t_sec);
            set_cooldown(agy_img_cooldown_secs(&msg));
            record_last_err(&msg);
            Err(msg)
        }
    };

    let _ = std::fs::remove_dir_all(&work_dir);
    result
}

/// Generates an image using Antigravity CLI (`agy`) ONLY.
pub async fn generate_image_agy(
    cfg: &Config,
    store: &Store,
    prompt: &str,
    aspect: &str,
    timeout_sec: Option<u64>,
) -> std::result::Result<Vec<u8>, String> {
    run_agy_image_job(cfg, store, None, agy_image_instruction(prompt, aspect), timeout_sec).await
}

/// Edits an existing image using Antigravity CLI (`agy`) ONLY.
pub async fn edit_image_agy(
    cfg: &Config,
    store: &Store,
    input_img: &[u8],
    instruction: &str,
    timeout_sec: Option<u64>,
) -> std::result::Result<Vec<u8>, String> {
    run_agy_image_job(
        cfg,
        store,
        Some(input_img),
        agy_image_edit_instruction(instruction),
        timeout_sec,
    )
    .await
}

/// Multi-tier image generation (strictly media-only — NEVER used for text chat):
/// - If `preferred_engine == Some("muse")`: tries Muse2API -> `agy` -> Pollinations.
/// - If `preferred_engine == Some("agy")`: tries `agy` -> Muse2API -> Pollinations.
/// - Default (`None`): tries `agy` -> Muse2API -> Pollinations fallback.
pub async fn generate_image_bytes(
    http: &reqwest::Client,
    cfg: &Config,
    store: &Store,
    prompt: &str,
    aspect: &str,
    preferred_engine: Option<&str>,
) -> std::result::Result<(Vec<u8>, &'static str), String> {
    let clean_p = prompt.trim();
    if clean_p.is_empty() {
        return Err("پرامپت تصویر خالی است.".to_string());
    }
    let pref = preferred_engine.unwrap_or("").trim().to_ascii_lowercase();
    let order: &[&str] = if pref == "muse" || pref == "muse2api" {
        &["muse", "agy"]
    } else {
        &["agy", "muse"]
    };
    for eng in order {
        match *eng {
            "agy" if agy_image_enabled(store) && !is_cooling() => {
                if let Ok(bytes) = generate_image_agy(cfg, store, clean_p, aspect, None).await {
                    return Ok((bytes, "agy"));
                }
            }
            "muse" if crate::muse_media::muse_enabled(cfg, store) && !crate::muse_media::is_cooling() => {
                if let Ok(bytes) =
                    crate::muse_media::generate_image_muse(http, cfg, store, clean_p, aspect, None)
                        .await
                {
                    return Ok((bytes, "muse"));
                }
            }
            _ => {}
        }
    }
    let (w, h) = aspect_dimensions(aspect);
    let url = format!(
        "https://image.pollinations.ai/prompt/{}?width={}&height={}&nologo=true",
        urlencoding::encode(clean_p),
        w,
        h
    );
    let resp = tokio::time::timeout(Duration::from_secs(45), http.get(&url).send())
        .await
        .map_err(|_| "مهلت تولید تصویر به پایان رسید.".to_string())?
        .map_err(|e| format!("خطا در تولید تصویر: {}", scrub_secrets_text(&e.to_string())))?;
    if !resp.status().is_success() {
        return Err(format!("سرویس ساخت تصویر در دسترس نبود (HTTP {}).", resp.status()));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("خواندن تصویر ناموفق بود: {}", scrub_secrets_text(&e.to_string())))?
        .to_vec();
    if bytes.len() < 2000 || detect_image_magic(&bytes).is_none() {
        return Err("خروجی سرویس تصویر معتبر نبود.".to_string());
    }
    Ok((bytes, "fallback"))
}

/// Checks `agy -p "/usage"` quota status (admin diagnostic only).
pub async fn agy_check_usage(_cfg: &Config, store: &Store) -> String {
    let Some(bin) = find_agy_binary() else {
        return "⚠️ باینری <code>agy</code> روی سرور نصب نیست.".to_string();
    };
    let mut cmd = Command::new(bin);
    cmd.arg("-p")
        .arg("/usage")
        .arg("--output-format")
        .arg("json")
        .arg("--print-timeout")
        .arg("25s")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    apply_agy_env(&mut cmd, store);
    match tokio::time::timeout(Duration::from_secs(30), cmd.output()).await {
        Ok(Ok(out)) => {
            let rc = out.status.code().unwrap_or(-1);
            let so = String::from_utf8_lossy(&out.stdout);
            let se = String::from_utf8_lossy(&out.stderr);
            let (resp, err) = agy_parse_output(rc, &so, &se);
            if !resp.is_empty() {
                format!("📊 <b>وضعیت سهمیه Antigravity CLI:</b>\n<pre>{}</pre>", html_escape(&scrub_secrets_text(&resp)))
            } else {
                format!("⚠️ دریافت سهمیه ناموفق بود:\n<pre>{}</pre>", html_escape(&scrub_secrets_text(&err)))
            }
        }
        Ok(Err(e)) => format!("⚠️ خطا در اجرای agy: <code>{}</code>", html_escape(&e.to_string())),
        Err(_) => "⚠️ مهلت اجرای <code>/usage</code> تمام شد.".to_string(),
    }
}

/// Reports installed `agy` binary status or runs official installer when missing.
pub async fn agy_install_binary(_cfg: &Config) -> String {
    if let Some(p) = find_agy_binary() {
        return format!("✅ باینری <code>agy</code> نصب است:\n<code>{}</code>", html_escape(&p.display().to_string()));
    }
    let out = tokio::time::timeout(
        Duration::from_secs(90),
        Command::new("sh")
            .arg("-c")
            .arg("curl -fsSL https://antigravity.google/install.sh | sh")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output(),
    )
    .await;
    match out {
        Ok(Ok(res)) if res.status.success() => {
            if let Some(p) = find_agy_binary() {
                format!("✅ Antigravity CLI نصب شد:\n<code>{}</code>", html_escape(&p.display().to_string()))
            } else {
                "⚠️ اسکریپت نصب اجرا شد اما باینری <code>agy</code> در مسیرهای استاندارد پیدا نشد.".to_string()
            }
        }
        Ok(Ok(res)) => {
            let se = scrub_secrets_text(&String::from_utf8_lossy(&res.stderr));
            let clipped: String = se.chars().take(300).collect();
            format!("⚠️ نصب ناموفق بود:\n<pre>{}</pre>", html_escape(&clipped))
        }
        Ok(Err(e)) => format!("⚠️ خطای اجرا: <code>{}</code>", html_escape(&e.to_string())),
        Err(_) => "⚠️ مهلت نصب (۹۰ ثانیه) به پایان رسید.".to_string(),
    }
}

/// Clears stored `agy` credentials and cooldown state.
pub fn agy_logout(store: &Store) -> String {
    store.set_cfg("agy_api_key", "");
    store.set_cfg("agy_logged_in", "0");
    clear_cooldown();
    "🚪 اطلاعات اتصال Antigravity CLI پاک شد.".to_string()
}

/// Builds the admin control panel view strictly scoped to image generation/editing.
pub fn build_adm_agy_panel_view(store: &Store) -> (String, Keyboard) {
    let enabled = store.get_cfg("img_agy_enabled", "on") != "off";
    let bin_path = find_agy_binary();
    let has_key = !store.get_cfg("agy_api_key", "").trim().is_empty();
    let tmo = store.get_cfg("img_agy_timeout", "90");
    let cool = cooldown_remaining_secs();
    let err = last_error();

    let mut txt = format!(
        "🎨 <b>Antigravity CLI (فقط ساخت و ویرایش عکس — غیرفعال برای متن)</b>\n\n\
         • وضعیت موتور: <b>{}</b>\n\
         • باینری <code>agy</code>: <b>{}</b>\n\
         • احراز هویت (API Key): <b>{}</b>\n\
         • سقف زمان: <b>{} ثانیه</b>\n\
         • Cooldown فعلی: <b>{}</b>\n\
         • استفاده برای چت/متن: <b>🔒 همیشه خاموش</b>",
        if enabled { "🟢 روشن" } else { "🔴 خاموش" },
        bin_path
            .as_ref()
            .map(|p| format!("✅ {}", html_escape(&p.display().to_string())))
            .unwrap_or_else(|| "❌ نصب نیست".to_string()),
        if has_key { "✅ تنظیم شده" } else { "⚪ تنظیم نشده" },
        html_escape(&tmo),
        if cool > 0 { format!("⏳ {}s", cool) } else { "✅ آماده".to_string() },
    );
    if !err.is_empty() {
        txt.push_str(&format!("\n• آخرین خطا: <code>{}</code>", html_escape(&err)));
    }

    let kb = vec![
        vec![
            InlineBtn::cb(
                if enabled { "⏸ خاموش کردن" } else { "▶️ روشن کردن" },
                "adm_agy_toggle",
            ),
            InlineBtn::cb("🔑 ثبت API Key", "adm_agy_set_apikey"),
        ],
        vec![
            InlineBtn::cb(format!("⏱ سقف زمان: {}s", tmo), "adm_agy_tmo_cycle"),
            InlineBtn::cb("📊 سهمیه (/usage)", "adm_agy_quota"),
        ],
        vec![
            InlineBtn::cb("📦 نصب / بررسی agy", "adm_agy_install"),
            InlineBtn::cb("🧪 تست ساخت عکس", "adm_agy_test_img"),
        ],
        vec![
            InlineBtn::cb("🚪 خروج (Logout)", "adm_agy_logout"),
            InlineBtn::cb("🔙 پنل مدیریت", "adm_panel"),
        ],
    ];
    (txt, kb)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_agy_parse_output_and_auth_and_cooldown() {
        let (resp, err) = agy_parse_output(0, r#"{"status":"SUCCESS","response":"DONE"}"#, "");
        assert_eq!(resp, "DONE");
        assert!(err.is_empty());

        let (resp2, err2) = agy_parse_output(
            1,
            "\x1b[32mlog line\x1b[0m\n{\"status\":\"ERROR\",\"error\":\"Authentication required\"}",
            "",
        );
        assert!(resp2.is_empty());
        assert!(agy_is_auth_error(&err2));
        assert_eq!(agy_img_cooldown_secs(&err2), 1800);
        assert_eq!(agy_img_cooldown_secs("no image file produced"), 900);
        assert_eq!(agy_img_cooldown_secs("agy busy"), 30);
        assert_eq!(agy_img_cooldown_secs("timeout after 90s"), 600);
    }

    #[test]
    fn test_detect_image_magic_and_pick_file() {
        assert_eq!(detect_image_magic(b"\x89PNG\r\n\x1a\nxxxx"), Some("png"));
        assert_eq!(detect_image_magic(b"\xff\xd8\xff\xe0xxx"), Some("jpg"));
        assert_eq!(detect_image_magic(b"RIFF1234WEBP"), Some("webp"));
        assert_eq!(detect_image_magic(b"hello world"), None);

        let dir = std::env::temp_dir().join(format!("amir_agy_pick_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        // Too-small invalid file rejected
        let tiny = dir.join("tiny.png");
        std::fs::write(&tiny, b"\x89PNG\r\n\x1a\n").unwrap();
        assert!(agy_pick_image_file(&dir, "", 0.0, &[]).is_err());

        // Valid PNG >=2000 bytes picked cleanly
        let mut fake_png = b"\x89PNG\r\n\x1a\n".to_vec();
        fake_png.resize(2500, 0x42);
        let good = dir.join("out.png");
        std::fs::write(&good, &fake_png).unwrap();
        let (data, picked) = agy_pick_image_file(&dir, "", 0.0, &[]).unwrap();
        assert_eq!(picked, good);
        assert_eq!(data.len(), 2500);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_ensure_agy_safe_settings_preserves_keys_and_denies_shell() {
        let dir = std::env::temp_dir().join(format!("amir_agy_cfg_{}", uuid::Uuid::new_v4()));
        let agy_dir = dir.join(".gemini/antigravity");
        std::fs::create_dir_all(&agy_dir).unwrap();
        std::fs::write(agy_dir.join("settings.json"), r#"{"customFlag":true}"#).unwrap();

        ensure_agy_safe_settings(&dir, "gemini").unwrap();
        let v: Value =
            serde_json::from_str(&std::fs::read_to_string(agy_dir.join("settings.json")).unwrap())
                .unwrap();
        assert_eq!(v["customFlag"], json!(true));
        assert_eq!(v["toolPermission"], json!("strict"));
        assert_eq!(v["modelProvider"], json!("gemini"));
        let deny = v["permissions"]["deny"].as_array().unwrap();
        assert!(deny.contains(&json!("command(*)")));
        assert!(deny.contains(&json!("write_file(*)")));
        assert!(deny.contains(&json!("edit_file(*)")));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
