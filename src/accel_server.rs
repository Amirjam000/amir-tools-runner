//! Persistent Unix Domain Socket Rust Accelerator Daemon (`--accel-server <sock_path>`).
//!
//! Architecture (inspired by `erkamyaman/rust-anything` & `jlevy/rust-porting-playbook`):
//! Python stays the full-featured bot orchestrator (100% of commands, Playwright, yt-dlp,
//! PDF, scrapers), while hot paths run in-memory inside this single persistent Rust process
//! over a local Unix Domain Socket (`<0.3ms` RTT, newline-delimited JSON RPC, zero fork overhead,
//! transparent fallback to Python if unavailable).

use crate::agy_image;
use crate::ai;
use crate::config::Config;
use crate::db::Store;
use crate::group_v2::{self, Gm2Config};
use crate::innovations;
use crate::market;
use crate::muse_media;
use crate::premium;
use crate::security;
use crate::skills_9router;
use crate::spam::{SpamConfig, SpamGuard};
use crate::tg::{tg_html_split, Message};
use crate::web_tools;
use base64::Engine as _;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{lookup_host, TcpStream, UnixListener, UnixStream};

#[derive(Debug, Deserialize)]
struct AccelRequest {
    #[serde(default)]
    id: Value,
    op: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct AccelResponse {
    id: Value,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

pub struct AccelState {
    pub cfg: Config,
    pub store: Store,
    pub http: Client,
    pub spam: SpamGuard,
    pub spam_defaults: SpamConfig,
    pub started: Instant,
}

impl AccelState {
    pub fn new(cfg: Config, store: Store) -> Self {
        let http = Client::builder()
            .timeout(Duration::from_secs(25))
            .user_agent("AmirTools-Accel/10.0")
            .build()
            .unwrap_or_default();
        Self {
            cfg,
            store,
            http,
            spam: SpamGuard::default(),
            spam_defaults: SpamConfig {
                enabled: true,
                max_count: 10,
                window_sec: 12.0,
                dup_limit: 4,
                ban_minutes: 15,
            },
            started: Instant::now(),
        }
    }
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn p_str<'a>(p: &'a Value, k: &str) -> &'a str {
    p.get(k).and_then(|v| v.as_str()).unwrap_or("")
}

fn p_i64(p: &Value, k: &str, default: i64) -> i64 {
    p.get(k).and_then(|v| v.as_i64()).unwrap_or(default)
}

fn p_u64(p: &Value, k: &str, default: u64) -> u64 {
    p.get(k).and_then(|v| v.as_u64()).unwrap_or(default)
}

fn p_bool(p: &Value, k: &str, default: bool) -> bool {
    p.get(k).and_then(|v| v.as_bool()).unwrap_or(default)
}

/// Dispatch one JSON-RPC operation against the persistent Rust accelerator state.
pub async fn dispatch_op(state: &AccelState, op: &str, p: &Value) -> Result<Value, String> {
    match op {
        "ping" => Ok(json!({
            "pong": true,
            "version": "10.0.0-hybrid",
            "uptime_ms": state.started.elapsed().as_millis() as u64,
        })),

        // ---- Fast text / HTML / Security hot paths ----
        "tg_html_split" => {
            let html = p_str(p, "html");
            let max_utf16 = p_u64(p, "max_utf16", 3900).clamp(64, 4096) as usize;
            let parts = tg_html_split(html, max_utf16);
            Ok(json!({ "parts": parts, "count": parts.len() }))
        }
        "format_llm_html" => {
            let raw = p_str(p, "text");
            Ok(json!({ "html": ai::format_llm_to_telegram_html(raw) }))
        }
        "scrub_secrets" => {
            let text = p_str(p, "text");
            Ok(json!({ "text": security::scrub_secrets_text(text) }))
        }
        "ssrf_check" => {
            let url = p_str(p, "url");
            let is_admin = p_bool(p, "is_admin", false);
            let shield_on = p_bool(p, "shield_on", true);
            match security::validate_safe_external_url(url, is_admin, shield_on) {
                Ok(u) => Ok(json!({ "safe": true, "url": u.to_string() })),
                Err(e) => Ok(json!({ "safe": false, "reason": e })),
            }
        }
        "pe_decorate_html" => {
            let html = p_str(p, "html");
            let custom_map: Option<HashMap<String, String>> = p
                .get("map")
                .and_then(|v| serde_json::from_value(v.clone()).ok());
            let out = if let Some(m) = custom_map.filter(|m| !m.is_empty()) {
                premium::pe_decorate_html_with_map(html, &m)
            } else {
                premium::pe_decorate_html(html)
            };
            Ok(json!({ "html": out }))
        }

        // ---- Group Management v2 36-lock + badwords + night-lock + flood + spam ----
        "group_v2_check" => {
            let chat_id = p_i64(p, "chat_id", 0);
            let user_id = p_i64(p, "user_id", 0);
            let text = p_str(p, "text");
            let is_edited = p_bool(p, "edited", false);
            let flood_limit = p_i64(p, "flood_limit", 0).max(0) as usize;
            let flood_win = p_i64(p, "flood_window_sec", 10).max(1);
            let night_start = p_str(p, "night_start");
            let night_end = p_str(p, "night_end");
            let now = p_i64(p, "now_ts", now_secs());

            if !night_start.is_empty()
                && !night_end.is_empty()
                && group_v2::is_night_lock_active(night_start, night_end, now)
            {
                return Ok(json!({ "blocked": true, "lock": "night", "reason": "قفل شبانه فعال است" }));
            }

            if flood_limit > 0 && chat_id != 0 && user_id != 0
                && group_v2::check_flood(chat_id, user_id, flood_limit, flood_win, now)
            {
                return Ok(json!({ "blocked": true, "lock": "flood", "reason": "ارسال پیام بیش از حد مجاز (فلاد)" }));
            }

            let mut gm_cfg = Gm2Config::default();
            if let Some(locks_arr) = p.get("locks").and_then(|v| v.as_array()) {
                for l in locks_arr {
                    if let Some(s) = l.as_str() {
                        gm_cfg.set_lock(s, true);
                    }
                }
            }
            if let Some(locks_obj) = p.get("locks").and_then(|v| v.as_object()) {
                for (k, v) in locks_obj {
                    let on = v.as_bool().unwrap_or_else(|| v.as_i64().unwrap_or(0) != 0);
                    gm_cfg.set_lock(k, on);
                }
            }
            let custom_filters: Vec<String> = p
                .get("filters")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();

            let msg: Message = if let Some(raw_msg) = p.get("message") {
                serde_json::from_value(raw_msg.clone()).unwrap_or_else(|_| synthetic_msg(chat_id, user_id, text))
            } else {
                synthetic_msg(chat_id, user_id, text)
            };

            if let Some(lk) = group_v2::detect_violated_lock(&msg, &gm_cfg, &custom_filters, is_edited) {
                return Ok(json!({ "blocked": true, "lock": lk, "reason": format!("نقض قفل {}", lk) }));
            }

            if p_bool(p, "check_spam", false) && user_id > 0 {
                let is_private = p_bool(p, "is_private", false);
                if let Some((reason, mins, notify)) = state.spam.check_and_record(
                    &state.store,
                    state.cfg.owner_id,
                    user_id,
                    msg.body(),
                    is_private,
                    &state.spam_defaults,
                ) {
                    return Ok(json!({
                        "blocked": true,
                        "lock": "spam",
                        "reason": reason,
                        "minutes": mins,
                        "notify": notify,
                    }));
                }
            }

            Ok(json!({ "blocked": false, "lock": Value::Null, "reason": "" }))
        }

        // ---- Market & 3D Heritage Price Cards (~35x faster than Pillow) ----
        "market_snapshot" => {
            let snap = market::fetch_market_snapshot(&state.http).await;
            Ok(json!({
                "usd_free_irt": snap.usd_free_irt,
                "usdt_irt": snap.usdt_irt,
                "gold18_irt": snap.gold18_irt,
                "coins_usd": snap.coins_usd,
                "coins_irt": snap.coins_irt,
            }))
        }
        "render_price_card" => {
            let sym = p_str(p, "sym");
            let sym = if sym.is_empty() { "USD" } else { sym };
            let prices: Vec<f64> = p
                .get("prices")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_f64()).collect())
                .unwrap_or_default();
            let chg = p.get("chg").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let cur_price = p.get("cur_price").and_then(|v| v.as_f64());
            let high_p = p.get("high_p").and_then(|v| v.as_f64());
            let low_p = p.get("low_p").and_then(|v| v.as_f64());
            let bot_user = {
                let u = p_str(p, "bot_user");
                if u.is_empty() { state.cfg.bot_username.as_str() } else { u }
            };
            let png = market::render_price_card_png_for_bot(
                sym,
                &prices,
                chg,
                cur_price,
                high_p,
                low_p,
                None,
                bot_user,
            )
            .ok_or_else(|| format!("failed to render price card for {}", sym))?;
            let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
            Ok(json!({ "png_b64": b64, "bytes": png.len(), "sym": sym }))
        }

        // ---- Req B: All 10 Embedded 9Router Skills ----
        "skills_9router_list" => {
            let items: Vec<Value> = skills_9router::all_skills()
                .iter()
                .map(|s| {
                    json!({
                        "slug": s.slug,
                        "title": s.title,
                        "summary": s.summary,
                        "keywords": s.keywords,
                    })
                })
                .collect();
            Ok(json!({
                "count": items.len(),
                "skills": items,
                "summary": skills_9router::list_skills_summary(),
            }))
        }
        "skills_9router_read" => {
            let slug = p_str(p, "slug");
            let is_owner = p_bool(p, "is_owner", false);
            let max_chars = p_u64(p, "max_chars", 4000).clamp(200, 16000) as usize;
            let sk = skills_9router::get_skill(slug)
                .ok_or_else(|| format!("unknown 9router skill: {}", slug))?;
            Ok(json!({
                "slug": sk.slug,
                "title": sk.title,
                "content": skills_9router::render_skill_for_agent(sk, is_owner, max_chars),
            }))
        }
        "skills_9router_match" => {
            let query = p_str(p, "query");
            let max_results = p_u64(p, "max_results", 2).clamp(1, 5) as usize;
            let is_owner = p_bool(p, "is_owner", false);
            let matched = skills_9router::match_relevant_skills(query, max_results);
            let items: Vec<Value> = matched
                .into_iter()
                .map(|s| {
                    json!({
                        "slug": s.slug,
                        "title": s.title,
                        "content": skills_9router::render_skill_for_agent(s, is_owner, 2200),
                    })
                })
                .collect();
            Ok(json!({ "skills": items, "count": items.len() }))
        }

        // ---- Strictly Media-Only: Antigravity CLI (image-only) ----
        "agy_generate_image" => {
            let prompt = p_str(p, "prompt");
            let aspect = {
                let a = p_str(p, "aspect");
                if a.is_empty() { "1:1" } else { a }
            };
            let timeout = p.get("timeout_sec").and_then(|v| v.as_u64());
            if let Some(k) = p.get("api_key").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                security::register_secret(k);
                state.store.set_cfg("agy_api_key", k);
                state.store.set_cfg("agy_auth_mode", "apikey");
            }
            let bytes = agy_image::generate_image_agy(&state.cfg, &state.store, prompt, aspect, timeout).await?;
            let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
            Ok(json!({ "image_b64": b64, "bytes": bytes.len(), "engine": "agy" }))
        }
        "agy_edit_image" => {
            let prompt = p_str(p, "prompt");
            let input_b64 = p_str(p, "input_b64");
            let input = base64::engine::general_purpose::STANDARD
                .decode(input_b64)
                .map_err(|e| format!("invalid input_b64: {}", e))?;
            let timeout = p.get("timeout_sec").and_then(|v| v.as_u64());
            let bytes = agy_image::edit_image_agy(&state.cfg, &state.store, &input, prompt, timeout).await?;
            let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
            Ok(json!({ "image_b64": b64, "bytes": bytes.len(), "engine": "agy" }))
        }

        // ---- Strictly Media-Only: Muse2API (image & video only) ----
        "muse_generate_image" => {
            let prompt = p_str(p, "prompt");
            let aspect = {
                let a = p_str(p, "aspect");
                if a.is_empty() { "1:1" } else { a }
            };
            let ref_bytes: Option<Vec<u8>> = p
                .get("ref_image_b64")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok());
            apply_muse_overrides(state, p);
            let bytes = muse_media::generate_image_muse(
                &state.http,
                &state.cfg,
                &state.store,
                prompt,
                aspect,
                ref_bytes.as_deref(),
            )
            .await?;
            let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
            Ok(json!({ "image_b64": b64, "bytes": bytes.len(), "engine": "muse" }))
        }
        "muse_generate_video" => {
            let prompt = p_str(p, "prompt");
            let duration = p_i64(p, "duration", 5).clamp(4, 30);
            let aspect = {
                let a = p_str(p, "aspect");
                if a.is_empty() { "16:9" } else { a }
            };
            let mode = p.get("mode").and_then(|v| v.as_str());
            let ref_bytes: Option<Vec<u8>> = p
                .get("ref_image_b64")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok());
            apply_muse_overrides(state, p);
            let bytes = muse_media::generate_video_muse(
                &state.http,
                &state.cfg,
                &state.store,
                prompt,
                duration,
                aspect,
                ref_bytes.as_deref(),
                mode,
            )
            .await?;
            let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
            Ok(json!({ "video_b64": b64, "bytes": bytes.len(), "engine": "muse" }))
        }
        "muse_health" => {
            apply_muse_overrides(state, p);
            let status = muse_media::muse_check_health(&state.http, &state.cfg, &state.store).await;
            Ok(json!({ "status": status }))
        }

        // ---- Fast in-process utilities (replaces subprocess rust_agent spawns) ----
        "math_eval" => {
            let expr = p_str(p, "expr");
            let val = innovations::eval_safe_math(expr).map_err(|e| e.to_string())?;
            Ok(json!({ "value": val, "formatted": market::fmt_num(val) }))
        }
        "abjad" => {
            let text = p_str(p, "text");
            Ok(json!({ "html": innovations::abjad_calc(text) }))
        }
        "jalali_now" => Ok(json!({ "jalali": innovations::now_jalali_str() })),
        "sha256" => {
            let text = p_str(p, "text");
            Ok(json!({ "hex": innovations::sha256_hex(text) }))
        }
        "qr_png" => {
            let content = p_str(p, "content");
            let bytes = innovations::make_qr_png(content).map_err(|e| e.to_string())?;
            let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
            Ok(json!({ "png_b64": b64, "bytes": bytes.len() }))
        }
        "ddg_search" => {
            let query = p_str(p, "query");
            let max = p_u64(p, "max", 6).clamp(1, 15) as usize;
            let hits = web_tools::ddg_search(&state.http, query, max).await;
            let arr: Vec<Value> = hits
                .into_iter()
                .map(|(title, url, snippet)| json!({ "title": title, "url": url, "snippet": snippet }))
                .collect();
            Ok(json!({ "results": arr }))
        }
        "fetch_webpage" => {
            let url = p_str(p, "url");
            let is_admin = p_bool(p, "is_admin", false);
            let shield_on = p_bool(p, "shield_on", true);
            let text = web_tools::fetch_readable_webpage(&state.http, url, is_admin, shield_on)
                .await
                .map_err(|e| e.to_string())?;
            Ok(json!({ "text": text }))
        }
        "weather" => {
            let city = p_str(p, "city");
            let txt = innovations::weather_report(&state.http, city).await;
            Ok(json!({ "html": txt }))
        }
        "wiki" => {
            let term = p_str(p, "term");
            let txt = innovations::wikipedia_summary(&state.http, term).await;
            Ok(json!({ "html": txt }))
        }
        "ip_lookup" => {
            let target = p_str(p, "target");
            let is_admin = p_bool(p, "is_admin", false);
            let shield_on = p_bool(p, "shield_on", true);
            let txt = innovations::ip_lookup(&state.http, target, is_admin, shield_on).await;
            Ok(json!({ "html": txt }))
        }
        "dns_lookup" => {
            let domain = p_str(p, "domain").trim().to_string();
            if domain.is_empty() {
                return Err("empty domain".to_string());
            }
            let addrs = lookup_host((domain.as_str(), 80))
                .await
                .map_err(|e| format!("dns error: {}", e))?;
            let ips: Vec<String> = addrs.map(|a| a.ip().to_string()).collect();
            Ok(json!({ "domain": domain, "ips": ips }))
        }
        "port_check" => {
            let host = p_str(p, "host").trim().to_string();
            let port = p_u64(p, "port", 80).clamp(1, 65535) as u16;
            let t0 = Instant::now();
            let ok = tokio::time::timeout(
                Duration::from_secs(4),
                TcpStream::connect((host.as_str(), port)),
            )
            .await
            .map(|r| r.is_ok())
            .unwrap_or(false);
            Ok(json!({
                "host": host,
                "port": port,
                "open": ok,
                "latency_ms": t0.elapsed().as_millis() as u64,
            }))
        }
        "http_check" => {
            let url = p_str(p, "url");
            let is_admin = p_bool(p, "is_admin", false);
            let safe_url = security::validate_safe_external_url(url, is_admin, true)?;
            let t0 = Instant::now();
            let resp = state
                .http
                .get(safe_url.as_str())
                .timeout(Duration::from_secs(8))
                .send()
                .await
                .map_err(|e| format!("http error: {}", e))?;
            Ok(json!({
                "url": safe_url.to_string(),
                "status": resp.status().as_u16(),
                "latency_ms": t0.elapsed().as_millis() as u64,
            }))
        }

        _ => Err(format!("unknown accel op: {}", op)),
    }
}

fn apply_muse_overrides(state: &AccelState, p: &Value) {
    if let Some(base) = p.get("base_url").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
        state.store.set_cfg("muse_api_base", base.trim_end_matches('/'));
    }
    if let Some(key) = p.get("api_key").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
        security::register_secret(key);
        state.store.set_cfg("muse_api_key", key);
    }
}

fn synthetic_msg(chat_id: i64, user_id: i64, text: &str) -> Message {
    serde_json::from_value(json!({
        "message_id": 1,
        "chat": { "id": chat_id, "type": if chat_id < 0 { "supergroup" } else { "private" } },
        "from": { "id": user_id, "is_bot": false, "first_name": "u" },
        "text": text,
    }))
    .expect("valid synthetic Message")
}

async fn handle_client(stream: UnixStream, state: Arc<AccelState>) {
    let (rd, mut wr) = stream.into_split();
    let mut lines = BufReader::new(rd).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<AccelRequest>(trimmed) {
            Ok(req) => match dispatch_op(&state, &req.op, &req.params).await {
                Ok(result) => AccelResponse {
                    id: req.id,
                    ok: true,
                    result: Some(result),
                    error: None,
                },
                Err(e) => AccelResponse {
                    id: req.id,
                    ok: false,
                    result: None,
                    error: Some(security::scrub_secrets_text(&e)),
                },
            },
            Err(e) => AccelResponse {
                id: Value::Null,
                ok: false,
                result: None,
                error: Some(format!("bad json request: {}", e)),
            },
        };
        if let Ok(mut out) = serde_json::to_string(&resp) {
            out.push('\n');
            if wr.write_all(out.as_bytes()).await.is_err() {
                break;
            }
            if wr.flush().await.is_err() {
                break;
            }
        }
    }
}

/// Bind and serve the persistent Unix Domain Socket accelerator until SIGINT/SIGTERM.
pub async fn run_unix_server(sock_path: &str, cfg: Config, store: Store) -> anyhow::Result<()> {
    let p = Path::new(sock_path);
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::remove_file(p);
    let listener = UnixListener::bind(p)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600));
    }
    let state = Arc::new(AccelState::new(cfg, store));
    println!("⚡ Amir Tools Rust Accelerator v10.0.0-hybrid listening on {}", sock_path);

    let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
    tokio::spawn(async move {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{signal, SignalKind};
            let mut sigterm = signal(SignalKind::terminate()).ok();
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = async {
                    if let Some(ref mut s) = sigterm {
                        let _ = s.recv().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {}
            }
        }
        #[cfg(not(unix))]
        {
            let _ = tokio::signal::ctrl_c().await;
        }
        let _ = stop_tx.send(true);
    });

    loop {
        tokio::select! {
            _ = stop_rx.changed() => break,
            res = listener.accept() => {
                match res {
                    Ok((stream, _)) => {
                        let st = state.clone();
                        tokio::spawn(handle_client(stream, st));
                    }
                    Err(e) => {
                        eprintln!("[accel_server] accept error: {}", e);
                    }
                }
            }
        }
    }
    let _ = std::fs::remove_file(p);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixStream;

    #[tokio::test]
    async fn test_accel_dispatch_core_ops() {
        let state = AccelState::new(Config::default(), Store::open_memory().unwrap());

        let pong = dispatch_op(&state, "ping", &json!({})).await.unwrap();
        assert_eq!(pong["pong"], true);

        let split = dispatch_op(&state, "tg_html_split", &json!({"html": "<b>سلام</b> ".repeat(100), "max_utf16": 200})).await.unwrap();
        assert!(split["count"].as_u64().unwrap() >= 2);

        let fake_tok = format!("{}:{}", "1111111111", "AAFakeAccelTestTokenRedactionCheck001");
        let scrub = dispatch_op(&state, "scrub_secrets", &json!({"text": format!("k={}", fake_tok)})).await.unwrap();
        assert!(!scrub["text"].as_str().unwrap().contains("AAFakeAccelTestTokenRedactionCheck001"));

        let g2_block = dispatch_op(&state, "group_v2_check", &json!({
            "chat_id": -1001,
            "user_id": 42,
            "text": "check https://spam.example.com",
            "locks": ["link"]
        })).await.unwrap();
        assert_eq!(g2_block["blocked"], true);
        assert_eq!(g2_block["lock"], "link");

        let g2_ok = dispatch_op(&state, "group_v2_check", &json!({
            "chat_id": -1001,
            "user_id": 42,
            "text": "سلام رفقا",
            "locks": ["link"]
        })).await.unwrap();
        assert_eq!(g2_ok["blocked"], false);

        let sk_list = dispatch_op(&state, "skills_9router_list", &json!({})).await.unwrap();
        assert_eq!(sk_list["count"], 10);

        let math = dispatch_op(&state, "math_eval", &json!({"expr": "(12+8)*3"})).await.unwrap();
        assert_eq!(math["value"], 60.0);

        let abj = dispatch_op(&state, "abjad", &json!({"text": "علی"})).await.unwrap();
        assert!(abj["html"].as_str().unwrap().contains("110"));

        let card = dispatch_op(&state, "render_price_card", &json!({
            "sym": "USD",
            "prices": [100000.0, 101000.0, 102000.0],
            "chg": 2.0,
            "cur_price": 102000.0,
        })).await.unwrap();
        assert!(card["bytes"].as_u64().unwrap() > 10_000);
    }

    #[tokio::test]
    async fn test_unix_socket_roundtrip() {
        let sock = format!("/tmp/amir_accel_test_{}.sock", uuid::Uuid::new_v4().simple());
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();
        let state = Arc::new(AccelState::new(Config::default(), Store::open_memory().unwrap()));
        let srv = tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                handle_client(stream, state).await;
            }
        });
        let client = UnixStream::connect(&sock).await.unwrap();
        let (rd, mut wr) = client.into_split();
        let mut lines = BufReader::new(rd).lines();
        wr.write_all(b"{\"id\":7,\"op\":\"ping\",\"params\":{}}\n").await.unwrap();
        let resp_line = lines.next_line().await.unwrap().unwrap();
        let v: Value = serde_json::from_str(&resp_line).unwrap();
        assert_eq!(v["id"], 7);
        assert_eq!(v["ok"], true);
        assert_eq!(v["result"]["pong"], true);
        drop(wr);
        let _ = srv.await;
        let _ = std::fs::remove_file(&sock);
    }
}
