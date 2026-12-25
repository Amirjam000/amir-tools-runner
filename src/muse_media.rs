//! Muse2API (Web-to-API for `muse.ai`) client strictly scoped to
//! **IMAGE & VIDEO GENERATION ONLY** (`muse-image-2.0` & `muse-video-2.0`).
//!
//! Per owner directive: NEVER wire Muse2API into `call_llm_raw` or text chat!
//! Supports:
//! - All 6 Muse 2.0 aspect ratios (`21:9`, `16:9`, `4:3`, `1:1`, `3:4`, `9:16`)
//! - Video durations clamped to `4..=30` seconds (default `6`s)
//! - Text-to-image, reference-image editing (`"image"` data URL), `b64_json` &
//!   relative `/v1/media/...` URL downloads, and async task polling
//! - Async text-to-video / image-to-video (`POST /v1/videos` → poll
//!   `GET /v1/videos/{id}` → download `result.url` or `/v1/videos/{id}/content`)
//! - Gateway health probe (`/healthz` + `/v1/models`), cooldowns, secret
//!   scrubbing, and Persian admin control panel (`adm_muse_*`)

use crate::agy_image::detect_image_magic;
use crate::config::Config;
use crate::db::Store;
use crate::security::scrub_secrets_text;
use crate::tg::{html_escape, InlineBtn, Keyboard};
use base64::Engine as _;
use serde_json::{json, Value};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static MUSE_COOLDOWN_UNTIL: OnceLock<Mutex<f64>> = OnceLock::new();
static MUSE_LAST_ERR: OnceLock<Mutex<String>> = OnceLock::new();

fn cooldown_slot() -> &'static Mutex<f64> {
    MUSE_COOLDOWN_UNTIL.get_or_init(|| Mutex::new(0.0))
}

fn last_err_slot() -> &'static Mutex<String> {
    MUSE_LAST_ERR.get_or_init(|| Mutex::new(String::new()))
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

fn record_err(err: &str) {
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

/// Resolves `(base_url, api_key)` preferring live DB `cfg` over env defaults.
pub fn muse_base_and_key(cfg: &Config, store: &Store) -> (String, String) {
    let base_cfg = store.get_cfg("muse_api_base", "");
    let base = if !base_cfg.trim().is_empty() {
        base_cfg
    } else {
        cfg.muse_api_base.clone()
    };
    let key_cfg = store.get_cfg("muse_api_key", "");
    let key = if !key_cfg.trim().is_empty() {
        key_cfg
    } else {
        cfg.muse_api_key.clone()
    };
    (base.trim().trim_end_matches('/').to_string(), key.trim().to_string())
}

/// Returns `true` only when Muse2API is enabled and a gateway URL is configured.
pub fn muse_enabled(cfg: &Config, store: &Store) -> bool {
    if store.get_cfg("muse_enabled", "on") == "off" {
        return false;
    }
    let (base, _) = muse_base_and_key(cfg, store);
    base.starts_with("http://") || base.starts_with("https://")
}

/// Normalizes any aspect ratio hint into one of the 6 Muse 2.0 supported ratios.
pub fn normalize_muse_aspect(aspect: &str, default_ratio: &'static str) -> &'static str {
    match aspect.trim().to_ascii_lowercase().as_str() {
        "21:9" | "ultrawide" | "cinema" => "21:9",
        "16:9" | "landscape" | "wide" => "16:9",
        "4:3" => "4:3",
        "1:1" | "square" => "1:1",
        "3:4" => "3:4",
        "9:16" | "portrait" | "vertical" | "story" | "reel" | "reels" => "9:16",
        _ => default_ratio,
    }
}

/// Clamps requested video duration into Muse Video 2.0's valid `4..=30`s range.
pub fn clamp_muse_duration(secs: i64) -> u32 {
    if secs <= 0 {
        6
    } else {
        secs.clamp(4, 30) as u32
    }
}

/// Detects MP4/MOV (`ftyp`) or WebM/MKV (`\x1a\x45\xdf\xa3`) magic signatures.
pub fn detect_video_magic(head: &[u8]) -> bool {
    (head.len() >= 8 && &head[4..8] == b"ftyp")
        || (head.len() >= 4 && &head[..4] == b"\x1a\x45\xdf\xa3")
}

fn resolve_media_url(base: &str, raw_url: &str) -> String {
    let u = raw_url.trim();
    if u.starts_with("http://") || u.starts_with("https://") {
        u.to_string()
    } else if u.starts_with('/') {
        format!("{}{}", base.trim_end_matches('/'), u)
    } else {
        format!("{}/{}", base.trim_end_matches('/'), u)
    }
}

fn auth_req(req: reqwest::RequestBuilder, key: &str) -> reqwest::RequestBuilder {
    if key.is_empty() {
        req
    } else {
        req.bearer_auth(key)
    }
}

fn apply_http_cooldown(status: u16, msg: &str) {
    let cd = match status {
        401 | 403 => 1800,
        429 | 503 => 300,
        _ => 120,
    };
    set_cooldown(cd);
    record_err(msg);
}

fn extract_image_url_or_b64(val: &Value) -> (Option<String>, Option<String>) {
    if let Some(arr) = val.get("data").and_then(|v| v.as_array()) {
        if let Some(first) = arr.first() {
            let b64 = first
                .get("b64_json")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let url = first
                .get("url")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            if b64.is_some() || url.is_some() {
                return (b64, url);
            }
        }
    }
    let url = val
        .get("result")
        .and_then(|r| r.get("url"))
        .or_else(|| val.get("url"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let b64 = val
        .get("result")
        .and_then(|r| r.get("b64_json"))
        .or_else(|| val.get("b64_json"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    (b64, url)
}

async fn download_and_check_image(
    http: &reqwest::Client,
    base: &str,
    key: &str,
    raw_url: &str,
) -> std::result::Result<Vec<u8>, String> {
    let full = resolve_media_url(base, raw_url);
    let resp = tokio::time::timeout(
        Duration::from_secs(60),
        auth_req(http.get(&full), key).send(),
    )
    .await
    .map_err(|_| "muse image download timeout".to_string())?
    .map_err(|e| format!("muse image download error: {}", scrub_secrets_text(&e.to_string())))?;
    if !resp.status().is_success() {
        return Err(format!("muse image download HTTP {}", resp.status()));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("muse image bytes error: {}", scrub_secrets_text(&e.to_string())))?
        .to_vec();
    if bytes.len() < 2000 || detect_image_magic(&bytes).is_none() {
        return Err("muse returned invalid/small image bytes".to_string());
    }
    Ok(bytes)
}

/// Generates (or edits with optional `ref_image`) an image via Muse2API.
pub async fn generate_image_muse(
    http: &reqwest::Client,
    cfg: &Config,
    store: &Store,
    prompt: &str,
    aspect: &str,
    ref_image: Option<&[u8]>,
) -> std::result::Result<Vec<u8>, String> {
    if !muse_enabled(cfg, store) {
        return Err("muse disabled or not configured".to_string());
    }
    let (base, key) = muse_base_and_key(cfg, store);
    let model = store.get_cfg("muse_img_model", "muse-image-2.0");
    let size = normalize_muse_aspect(aspect, "1:1");
    let mut body = json!({
        "model": if model.trim().is_empty() { "muse-image-2.0".to_string() } else { model },
        "prompt": prompt.trim(),
        "size": size,
        "response_format": "url",
    });
    if let Some(img) = ref_image {
        let b64 = base64::engine::general_purpose::STANDARD.encode(img);
        body["image"] = json!(format!("data:image/png;base64,{}", b64));
    }

    let endpoint = format!("{}/v1/images/generations", base);
    let resp = tokio::time::timeout(
        Duration::from_secs(120),
        auth_req(http.post(&endpoint).json(&body), &key).send(),
    )
    .await
    .map_err(|_| {
        record_err("muse image timeout");
        "muse image timeout".to_string()
    })?
    .map_err(|e| {
        let m = format!("muse image error: {}", scrub_secrets_text(&e.to_string()));
        record_err(&m);
        m
    })?;

    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        let m = format!("muse image HTTP {}", status);
        apply_http_cooldown(status, &m);
        return Err(m);
    }
    let mut val: Value = resp
        .json()
        .await
        .map_err(|e| format!("muse image invalid JSON: {}", scrub_secrets_text(&e.to_string())))?;

    // Handle async task response (`queued` / `running` / `pending` / `in_progress`)
    let st_low = val
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(st_low.as_str(), "queued" | "running" | "pending" | "in_progress") {
        let Some(task_id) = val.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()) else {
            return Err("muse image async task missing id".to_string());
        };
        let poll_url = format!("{}/v1/images/generations/{}", base, task_id);
        let deadline = now_secs() + 120.0;
        loop {
            if now_secs() >= deadline {
                return Err("muse image task timeout".to_string());
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
            let Ok(pr) = auth_req(http.get(&poll_url), &key).send().await else {
                continue;
            };
            if !pr.status().is_success() {
                continue;
            }
            let Ok(pv) = pr.json::<Value>().await else {
                continue;
            };
            let pst = pv
                .get("status")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if matches!(pst.as_str(), "failed" | "error" | "cancelled") {
                let err_txt = pv
                    .get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or("task failed");
                let m = format!("muse image task failed: {}", scrub_secrets_text(err_txt));
                record_err(&m);
                return Err(m);
            }
            if matches!(pst.as_str(), "completed" | "succeeded" | "done")
                || extract_image_url_or_b64(&pv).0.is_some()
                || extract_image_url_or_b64(&pv).1.is_some()
            {
                val = pv;
                break;
            }
        }
    }

    let (b64_opt, url_opt) = extract_image_url_or_b64(&val);
    if let Some(b64) = b64_opt {
        let clean_b64 = b64.split(',').next_back().unwrap_or(&b64).trim();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(clean_b64)
            .map_err(|e| format!("muse b64 decode failed: {}", e))?;
        if bytes.len() < 2000 || detect_image_magic(&bytes).is_none() {
            return Err("muse b64 image invalid/too small".to_string());
        }
        clear_cooldown();
        return Ok(bytes);
    }
    if let Some(url) = url_opt {
        let bytes = download_and_check_image(http, &base, &key, &url).await?;
        clear_cooldown();
        return Ok(bytes);
    }
    let m = "muse image response missing url and b64_json".to_string();
    record_err(&m);
    Err(m)
}

fn extract_video_url(val: &Value) -> Option<String> {
    val.get("result")
        .and_then(|r| r.get("url").or_else(|| r.get("video_url")))
        .or_else(|| val.get("video_url"))
        .or_else(|| val.get("url"))
        .or_else(|| {
            val.get("data")
                .and_then(|d| d.as_array())
                .and_then(|a| a.first())
                .and_then(|f| f.get("url"))
        })
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

async fn download_and_check_video(
    http: &reqwest::Client,
    url: &str,
    key: &str,
) -> std::result::Result<Vec<u8>, String> {
    let resp = tokio::time::timeout(
        Duration::from_secs(120),
        auth_req(http.get(url), key).send(),
    )
    .await
    .map_err(|_| "muse video download timeout".to_string())?
    .map_err(|e| format!("muse video download error: {}", scrub_secrets_text(&e.to_string())))?;
    if !resp.status().is_success() {
        return Err(format!("muse video download HTTP {}", resp.status()));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("muse video bytes error: {}", scrub_secrets_text(&e.to_string())))?
        .to_vec();
    if bytes.len() < 4096 || !detect_video_magic(&bytes) {
        return Err("muse returned invalid/small video bytes".to_string());
    }
    Ok(bytes)
}

/// Generates a video via Muse2API (`POST /v1/videos` + async polling + download).
#[allow(clippy::too_many_arguments)]
pub async fn generate_video_muse(
    http: &reqwest::Client,
    cfg: &Config,
    store: &Store,
    prompt: &str,
    duration_sec: i64,
    aspect: &str,
    ref_image: Option<&[u8]>,
    video_mode: Option<&str>,
) -> std::result::Result<Vec<u8>, String> {
    let clean_p = prompt.trim();
    if clean_p.is_empty() {
        return Err("پرامپت ویدیو خالی است.".to_string());
    }
    if !muse_enabled(cfg, store) {
        return Err("سرویس Muse2API برای ساخت ویدیو تنظیم یا فعال نیست.".to_string());
    }
    if is_cooling() {
        return Err(format!(
            "سرویس ویدیو موقتاً در استراحت است ({} ثانیه دیگر).",
            cooldown_remaining_secs()
        ));
    }
    let (base, key) = muse_base_and_key(cfg, store);
    let model = store.get_cfg("muse_vid_model", "muse-video-2.0");
    let dur = if duration_sec > 0 {
        clamp_muse_duration(duration_sec)
    } else {
        clamp_muse_duration(store.get_cfg("muse_video_duration", "6").parse::<i64>().unwrap_or(6))
    };
    let size = normalize_muse_aspect(aspect, "16:9");
    let timeout_sec = store
        .get_cfg("muse_video_timeout", "300")
        .parse::<u64>()
        .unwrap_or(300)
        .clamp(60, 600);

    let mut body = json!({
        "model": if model.trim().is_empty() { "muse-video-2.0".to_string() } else { model },
        "prompt": clean_p,
        "duration": dur,
        "size": size,
    });
    if let Some(img) = ref_image {
        let b64 = base64::engine::general_purpose::STANDARD.encode(img);
        body["image"] = json!(format!("data:image/png;base64,{}", b64));
    }
    if let Some(vm) = video_mode.map(str::trim).filter(|m| matches!(*m, "edit" | "extend")) {
        body["video_mode"] = json!(vm);
    }

    let endpoint = format!("{}/v1/videos", base);
    let resp = tokio::time::timeout(
        Duration::from_secs(60),
        auth_req(http.post(&endpoint).json(&body), &key).send(),
    )
    .await
    .map_err(|_| {
        record_err("muse video submit timeout");
        "muse video submit timeout".to_string()
    })?
    .map_err(|e| {
        let m = format!("muse video submit error: {}", scrub_secrets_text(&e.to_string()));
        record_err(&m);
        m
    })?;

    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        let m = format!("muse video HTTP {}", status);
        apply_http_cooldown(status, &m);
        return Err(m);
    }

    let mut val: Value = resp
        .json()
        .await
        .map_err(|e| format!("muse video invalid JSON: {}", scrub_secrets_text(&e.to_string())))?;

    let task_id = val
        .get("id")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_default();

    let st_low = val
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if extract_video_url(&val).is_none()
        && !task_id.is_empty()
        && matches!(st_low.as_str(), "queued" | "running" | "pending" | "in_progress" | "")
    {
        let poll_url = format!("{}/v1/videos/{}", base, task_id);
        let deadline = now_secs() + timeout_sec as f64;
        loop {
            if now_secs() >= deadline {
                let m = format!("muse video timeout after {}s", timeout_sec);
                record_err(&m);
                return Err(m);
            }
            tokio::time::sleep(Duration::from_secs(4)).await;
            let Ok(pr) = auth_req(http.get(&poll_url), &key).send().await else {
                continue;
            };
            if !pr.status().is_success() {
                continue;
            }
            let Ok(pv) = pr.json::<Value>().await else {
                continue;
            };
            let pst = pv
                .get("status")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if matches!(pst.as_str(), "failed" | "error" | "cancelled") {
                let err_txt = pv
                    .get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or("video task failed");
                let m = format!("muse video failed: {}", scrub_secrets_text(err_txt));
                record_err(&m);
                return Err(m);
            }
            if matches!(pst.as_str(), "completed" | "succeeded" | "done")
                || extract_video_url(&pv).is_some()
            {
                val = pv;
                break;
            }
        }
    }

    if let Some(u) = extract_video_url(&val) {
        let full = resolve_media_url(&base, &u);
        let bytes = download_and_check_video(http, &full, &key).await?;
        clear_cooldown();
        return Ok(bytes);
    }
    if !task_id.is_empty() {
        let content_url = format!("{}/v1/videos/{}/content", base, task_id);
        let bytes = download_and_check_video(http, &content_url, &key).await?;
        clear_cooldown();
        return Ok(bytes);
    }

    let m = "muse video response missing url and task id".to_string();
    record_err(&m);
    Err(m)
}

/// Probes Muse2API `/healthz` and `/v1/models`.
pub async fn muse_check_health(http: &reqwest::Client, cfg: &Config, store: &Store) -> String {
    let (base, key) = muse_base_and_key(cfg, store);
    if base.is_empty() {
        return "⚠️ آدرس درگاه Muse2API تنظیم نشده است.".to_string();
    }
    let hz = tokio::time::timeout(
        Duration::from_secs(10),
        auth_req(http.get(format!("{}/healthz", base)), &key).send(),
    )
    .await;
    let hz_txt = match hz {
        Ok(Ok(r)) => format!("HTTP {}", r.status().as_u16()),
        Ok(Err(e)) => scrub_secrets_text(&e.to_string()),
        Err(_) => "timeout".to_string(),
    };
    let models = tokio::time::timeout(
        Duration::from_secs(10),
        auth_req(http.get(format!("{}/v1/models", base)), &key).send(),
    )
    .await;
    let m_txt = match models {
        Ok(Ok(r)) if r.status().is_success() => {
            if let Ok(v) = r.json::<Value>().await {
                let cnt = v
                    .get("data")
                    .and_then(|d| d.as_array())
                    .map(|a| a.len())
                    .unwrap_or(0);
                format!("{} مدل فعال", cnt)
            } else {
                "200 OK (JSON نامعتبر)".to_string()
            }
        }
        Ok(Ok(r)) => format!("HTTP {}", r.status().as_u16()),
        Ok(Err(e)) => scrub_secrets_text(&e.to_string()),
        Err(_) => "timeout".to_string(),
    };
    format!(
        "🩺 <b>وضعیت درگاه Muse2API:</b>\n• آدرس: <code>{}</code>\n• healthz: <b>{}</b>\n• models: <b>{}</b>",
        html_escape(&base),
        html_escape(&hz_txt),
        html_escape(&m_txt)
    )
}

/// Builds the admin control panel view strictly scoped to image & video generation.
pub fn build_adm_muse_panel_view(cfg: &Config, store: &Store) -> (String, Keyboard) {
    let enabled = store.get_cfg("muse_enabled", "on") != "off";
    let (base, key) = muse_base_and_key(cfg, store);
    let dur = store.get_cfg("muse_video_duration", "6");
    let cool = cooldown_remaining_secs();
    let err = last_error();

    let mut txt = format!(
        "🎬 <b>Muse2API (فقط ساخت عکس و ویدیو — غیرفعال برای متن)</b>\n\n\
         • وضعیت موتور: <b>{}</b>\n\
         • آدرس درگاه: <b>{}</b>\n\
         • کلید API: <b>{}</b>\n\
         • مدت پیش‌فرض ویدیو: <b>{} ثانیه</b> (۴ تا ۳۰)\n\
         • Cooldown فعلی: <b>{}</b>\n\
         • استفاده برای چت/متن: <b>🔒 همیشه خاموش</b>",
        if enabled { "🟢 روشن" } else { "🔴 خاموش" },
        if base.is_empty() {
            "❌ تنظیم نشده".to_string()
        } else {
            format!("<code>{}</code>", html_escape(&base))
        },
        if key.is_empty() { "⚪ تنظیم نشده" } else { "✅ تنظیم شده" },
        html_escape(&dur),
        if cool > 0 { format!("⏳ {}s", cool) } else { "✅ آماده".to_string() },
    );
    if !err.is_empty() {
        txt.push_str(&format!("\n• آخرین خطا: <code>{}</code>", html_escape(&err)));
    }

    let kb = vec![
        vec![
            InlineBtn::cb(
                if enabled { "⏸ خاموش کردن" } else { "▶️ روشن کردن" },
                "adm_muse_toggle",
            ),
            InlineBtn::cb(format!("⏱ مدت ویدیو: {}s", dur), "adm_muse_dur_cycle"),
        ],
        vec![
            InlineBtn::cb("🌐 تنظیم آدرس درگاه", "adm_muse_set_url"),
            InlineBtn::cb("🔑 تنظیم API Key", "adm_muse_set_key"),
        ],
        vec![
            InlineBtn::cb("🩺 بررسی سلامت", "adm_muse_health"),
            InlineBtn::cb("🧪 تست عکس", "adm_muse_test_img"),
        ],
        vec![
            InlineBtn::cb("🎬 تست ویدیو", "adm_muse_test_vid"),
            InlineBtn::cb("🔙 پنل مدیریت", "adm_panel"),
        ],
    ];
    (txt, kb)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn test_muse_aspect_and_duration_clamping() {
        assert_eq!(normalize_muse_aspect("21:9", "16:9"), "21:9");
        assert_eq!(normalize_muse_aspect("16:9", "1:1"), "16:9");
        assert_eq!(normalize_muse_aspect("4:3", "1:1"), "4:3");
        assert_eq!(normalize_muse_aspect("1:1", "16:9"), "1:1");
        assert_eq!(normalize_muse_aspect("3:4", "1:1"), "3:4");
        assert_eq!(normalize_muse_aspect("9:16", "1:1"), "9:16");
        assert_eq!(normalize_muse_aspect("unknown", "16:9"), "16:9");
        assert_eq!(clamp_muse_duration(0), 6);
        assert_eq!(clamp_muse_duration(1), 4);
        assert_eq!(clamp_muse_duration(15), 15);
        assert_eq!(clamp_muse_duration(99), 30);
        assert!(detect_video_magic(b"\x00\x00\x00\x18ftypmp42"));
        assert!(detect_video_magic(b"\x1a\x45\xdf\xa3xxxx"));
        assert!(!detect_video_magic(b"not a video"));
    }

    #[tokio::test]
    async fn test_muse_image_b64_and_url_modes() {
        let mut fake_png = b"\x89PNG\r\n\x1a\n".to_vec();
        fake_png.resize(2400, 0x33);
        let b64_png = base64::engine::general_purpose::STANDARD.encode(&fake_png);
        let png_clone = fake_png.clone();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mode = Arc::new(AtomicUsize::new(0));
        let seen_auth = Arc::new(Mutex::new(false));
        let mode_c = mode.clone();
        let auth_c = seen_auth.clone();

        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { break };
                let mc = mode_c.clone();
                let ac = auth_c.clone();
                let pb = b64_png.clone();
                let pc = png_clone.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16384];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    if req.to_ascii_lowercase().contains("authorization: bearer muse-secret") {
                        *ac.lock().unwrap() = true;
                    }
                    let path = req.lines().next().unwrap_or("").split_whitespace().nth(1).unwrap_or("/");
                    if path == "/v1/media/out.png" {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            pc.len()
                        );
                        let _ = sock.write_all(hdr.as_bytes()).await;
                        let _ = sock.write_all(&pc).await;
                    } else {
                        let m = mc.fetch_add(1, Ordering::SeqCst);
                        let body = if m == 0 {
                            serde_json::to_string(&json!({ "data": [{ "b64_json": pb }] })).unwrap()
                        } else {
                            serde_json::to_string(&json!({ "data": [{ "url": "/v1/media/out.png" }] })).unwrap()
                        };
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    }
                });
            }
        });

        let store = Store::open_memory().unwrap();
        let cfg = Config {
            muse_api_base: format!("http://{}", addr),
            muse_api_key: "muse-secret".to_string(),
            ..Config::default()
        };
        let http = reqwest::Client::new();

        let img1 = generate_image_muse(&http, &cfg, &store, "cat", "1:1", None).await.unwrap();
        assert_eq!(img1.len(), 2400);
        let img2 = generate_image_muse(&http, &cfg, &store, "dog", "16:9", None).await.unwrap();
        assert_eq!(img2.len(), 2400);
        assert!(*seen_auth.lock().unwrap(), "expected Bearer Authorization header");
    }

    #[tokio::test]
    async fn test_muse_video_async_poll_and_content_download() {
        let mut fake_mp4 = b"\x00\x00\x00\x18ftypmp42".to_vec();
        fake_mp4.resize(5000, 0x55);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let polls = Arc::new(AtomicUsize::new(0));
        let polls_c = polls.clone();

        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { break };
                let pc = polls_c.clone();
                let mp4 = fake_mp4.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16384];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let first = req.lines().next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("GET");
                    let path = parts.next().unwrap_or("/");
                    if method == "POST" && path == "/v1/videos" {
                        let body = r#"{"id":"task_1","status":"queued"}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    } else if path == "/v1/videos/task_1" {
                        let k = pc.fetch_add(1, Ordering::SeqCst);
                        let body = if k == 0 {
                            r#"{"id":"task_1","status":"queued"}"#
                        } else {
                            r#"{"id":"task_1","status":"completed"}"#
                        };
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    } else if path == "/v1/videos/task_1/content" {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            mp4.len()
                        );
                        let _ = sock.write_all(hdr.as_bytes()).await;
                        let _ = sock.write_all(&mp4).await;
                    }
                });
            }
        });

        let store = Store::open_memory().unwrap();
        let cfg = Config {
            muse_api_base: format!("http://{}", addr),
            muse_api_key: "muse-vid-key".to_string(),
            ..Config::default()
        };
        let http = reqwest::Client::new();

        let vid = generate_video_muse(&http, &cfg, &store, "sunset", 10, "16:9", None, None)
            .await
            .unwrap();
        assert_eq!(vid.len(), 5000);
        assert!(detect_video_magic(&vid));
        assert!(polls.load(Ordering::SeqCst) >= 2);
    }
}
