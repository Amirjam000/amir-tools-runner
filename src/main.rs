//! ============================================================================
//! 🦀 AMIR TOOLS ULTIMATE BOT — NATIVE RUST v10.0.0-rust EDITION (AGENT CORE v4.3)
//! ============================================================================
//! Complete modular native Rust implementation featuring:
//! - Bot 2 Telegram Bot Premium & Iranian Premium Emojis (`src/premium.rs`: 6 curated Iranian packs +
//!   auto HTML/caption/button `icon_custom_emoji_id` decoration, `sendMessageDraft` + Stop,
//!   `setMessageReaction` custom emoji, `sendChecklist`, `sendRichMessage`, `copy_text`, `answerGuestQuery`, `/b2premium`, `/pemoji`)
//! - Agent Core v4.3: Hardened 4-Tier failover (Primary cooldown, Gemini multi-model fallback, fast-first CF/Keyless),
//!   Sub-second decision router (default OFF, `/coredecide on|off` + `/corehealth`),
//!   multi-message sequential delivery (`{"messages": [...]}` / `<<<MSG>>>` / `send_chat_message`),
//!   full access to ALL 33 built-in bot tools + all persisted `forged_<name>` tools,
//!   guaranteed autonomous self-forging (`/addtool` + Layer-0 `audit_capability_safety`
//!   + Anti-Refusal Critic Gate + 4-layer AST env-wiped sandbox + `/tools`),
//!     Telegram HTML sanitizer (`format_llm_to_telegram_html` fixing `<h>`/`<h1>`/`<p>`/`<br>`),
//!     interactive clarification (`clarify` full-width buttons + Cancel + auto-resume),
//!     live cancelable status card (`🚀 Amir Tools · Agent`), adaptive fast-path,
//!     per-user AI personas (/persona), episodic memory (/memory), deep multi-source research (/deep),
//!     instant URL/text summarizer (/tldr), one-tap routines (/routine),
//!     per-tool circuit breaker + 20s TTL cache + /corehealth telemetry
//! - Real bundled SQLite (WAL) + multi-DB Postgres/Neon TLS+HTTPS failover + D1
//! - Dual-instance isolation (Bot 1 `@Game_iran_amir_bot` / Bot 2 `@Amirtools_app`)
//! - Atomic CAS cluster leader lease election, heartbeat & graceful SIGTERM/SIGINT release
//! - Automatic temporary Ghost-Ban anti-spam shield (DB-persisted, auto-expiry)
//! - Minimalist Multi-Era Persian Heritage 3D price banners across all 8 Iranian historical eras (1536x1024 RGB PNG)
//! - Native MTProto (`grammers-client`) direct >50MB up to 2GB file uploads for both bots
//! - Price Alerts, Dollar/Tether Spread & Gold 18K Bubble, Daily Digest,
//!   Bill Splitter, Loan Calculator, Focus/Pomodoro Timer, Unit/Date/Math/QR
//! - Full Group Management v2 (caption-aware locks, warns, filters, purge)
//! - Multiplayer/solo games, anonymous chat, feedbacks, inline mode, admin panel & `/sh`
//!
//! ============================================================================

use amir_tools_bot::{
    accel_server, admin, agy_image, ai, cloud_db, config, daemons, db, games, group, group_v2,
    guest_inline, innovations, market, muse_media, premium, router_cb, router_cmd, router_media,
    security, spam, state_machine, tg, ui_hubs, web_tools,
};

use anyhow::Result;
use cloud_db::{CloudDb, LogQueue};
use config::Config;
use daemons::DaemonContext;
use db::Store;
use games::GameHub;
use serde_json::json;
use spam::{SpamConfig, SpamGuard};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tg::{
    html_escape, is_message_addressed_to_bot, truncate_str, CallbackQuery,
    InlineBtn, InlineQuery, Keyboard, Message, TgClient, EFFECT_FIRE, EFFECT_HEART, EFFECT_PARTY,
};
use tokio::sync::Semaphore;

fn extract_ephemeral_reply_context(msg: &Message) -> Option<String> {
    let rep = msg.reply_to_message.as_ref()?;
    let txt = rep.body().trim();
    if txt.is_empty() {
        return None;
    }
    let sender = rep
        .from
        .as_ref()
        .map(|u| {
            let full = match u.last_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(ln) => format!("{} {}", u.first_name.trim(), ln),
                None => u.first_name.trim().to_string(),
            };
            if !full.is_empty() {
                full
            } else {
                u.username
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("کاربر")
                    .to_string()
            }
        })
        .unwrap_or_else(|| "کاربر".to_string());
    Some(format!(
        "[پیام ریپلای‌شده از {}]: {}",
        sender,
        truncate_str(txt, 800)
    ))
}

#[derive(Clone)]
pub struct App {
    pub tg: TgClient,
    pub cfg: Config,
    pub store: Store,
    pub cloud: CloudDb,
    pub spam: SpamGuard,
    pub spam_defaults: SpamConfig,
    pub games: GameHub,
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn main_menu_kb(is_admin: bool) -> Keyboard {
    let mut rows = vec![
        vec![InlineBtn::cb("💹 بازار و قیمت‌ها", "cpri_board"), InlineBtn::cb("🫧 حباب طلا / اختلاف", "cpri_bubble")],
        vec![InlineBtn::cb("⚡ روتین هوشمند", "ui_routine"), InlineBtn::cb("🎭 شخصیت دستیار", "ui_persona")],
        vec![InlineBtn::cb("🗞 خلاصه امروز", "ui_digest"), InlineBtn::cb("🌤 هواشناسی", "ui_weather")],
        vec![InlineBtn::cb("🎮 بازی‌ها", "ui_games"), InlineBtn::cb("📜 فال حافظ", "ui_fal")],
        vec![InlineBtn::cb("📩 پیام ناشناس", "ui_anon"), InlineBtn::cb("💡 راهنمای ابزارها", "ui_help")],
    ];
    if is_admin {
        rows.push(vec![InlineBtn::cb("👑 پنل مدیریت", "adm_panel")]);
    }
    rows
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--accel-server") {
        let sock_path = args
            .get(pos + 1)
            .cloned()
            .unwrap_or_else(|| "/tmp/amir_accel.sock".to_string());
        security::register_env_secrets();
        let cfg = Config::load().unwrap_or_else(|_| {
            let mut c = Config::default();
            if let Ok(u) = std::env::var("BOT_USERNAME") { c.bot_username = u; }
            if let Ok(o) = std::env::var("OWNER_ID").and_then(|s| s.parse::<i64>().map_err(|_| std::env::VarError::NotPresent)) {
                c.owner_id = o;
            }
            if let Ok(b) = std::env::var("MUSE_API_BASE").or_else(|_| std::env::var("MUSE2API_URL")) {
                c.muse_api_base = b;
            }
            if let Ok(k) = std::env::var("MUSE_API_KEY").or_else(|_| std::env::var("MUSE2API_KEY")) {
                c.muse_api_key = k;
            }
            c
        });
        let store = Store::open_memory()?;
        return accel_server::run_unix_server(&sock_path, cfg, store).await;
    }

    let cfg = Config::load()?;
    let store = Store::open(&cfg.db_path, cfg.is_bot2)?;
    let (cfg_sync_tx, cfg_sync_rx) = tokio::sync::mpsc::unbounded_channel();
    store.set_cfg_sync_sender(cfg_sync_tx);

    let tg = TgClient::new_with_mtproto(
        &cfg.tg_api_base,
        &cfg.bot_token,
        cfg.tg_api_id,
        &cfg.tg_api_hash,
        cfg.mtproto_enabled,
    )?
    .with_bot2(cfg.is_bot2);
    let cloud = CloudDb::new(cfg.clone());
    let log_queue = Arc::new(LogQueue::new(&cfg));
    let spam = SpamGuard::new();
    let spam_defaults = SpamConfig {
        enabled: cfg.spam_gb_enabled,
        max_count: cfg.spam_gb_count,
        window_sec: cfg.spam_gb_window_sec as f64,
        dup_limit: cfg.spam_gb_dup_count,
        ban_minutes: cfg.spam_gb_minutes,
    };

    let app = Arc::new(App {
        tg,
        cfg: cfg.clone(),
        store,
        cloud,
        spam,
        spam_defaults,
        games: GameHub::new(),
    });

    println!(
        "🦀 Amir Tools Rust v10.0.0-rust (Core v4.3) starting ({} | DB: {} | MTProto >50MB: {} [max {} MB])",
        if cfg.is_bot2 { "Bot 2 Premium" } else { "Bot 1" },
        cfg.db_path.display(),
        if cfg.mtproto_enabled { "ON" } else { "OFF" },
        cfg.max_upload_mb
    );

    if let Ok(me) = app.tg.get_me().await {
        println!("✅ Connected as @{} ({})", me.username.unwrap_or_default(), me.id);
    }

    // Pull latest cloud state & ensure cloud tables on Bot 1
    app.cloud.ensure_cloud_schema().await;
    let _ = app.cloud.pull_all_from_neon(&app.store).await;
    let _ = app.cloud.heartbeat_and_election().await;
    app.tg.remove_webhook().await;

    // Bot API 10.x settings on BOTH bots; Premium Iranian emojis remain Bot 2 only
    {
        let a_pe = app.clone();
        let is_b2 = cfg.is_bot2;
        if is_b2 {
            premium::init_bot2_mode(true, &app.store);
        }
        tokio::spawn(async move {
            let loaded = if is_b2 {
                premium::pe_load_all(&a_pe.tg, &a_pe.store).await
            } else {
                0
            };
            let supports_guest = a_pe.store.get_cfg("bot2_ai_guest", "on") != "off";
            let rep = a_pe.tg.apply_bot2_settings(supports_guest).await;
            println!(
                "✨ Bot API 10.x ready ({} | premium emojis: {} | settings: {})",
                if is_b2 { "Bot 2" } else { "Bot 1" },
                loaded,
                rep
            );
        });
    }

    // Spawn all 19 background daemons with cooperative shutdown
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);
    let daemon_handles = daemons::spawn_all_daemons(
        DaemonContext {
            tg: app.tg.clone(),
            cfg: app.cfg.clone(),
            store: app.store.clone(),
            cloud: app.cloud.clone(),
            log_queue: log_queue.clone(),
        },
        cfg_sync_rx,
        shutdown_rx.clone(),
        shutdown_tx.clone(),
    );

    // Unified SIGINT + Unix SIGTERM graceful shutdown trigger
    {
        let stx = shutdown_tx.clone();
        tokio::spawn(async move {
            #[cfg(unix)]
            {
                let mut sigterm =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                        .expect("failed to register SIGTERM handler");
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = sigterm.recv() => {}
                }
            }
            #[cfg(not(unix))]
            {
                let _ = tokio::signal::ctrl_c().await;
            }
            let _ = stx.send(true);
        });
    }

    let sem = Arc::new(Semaphore::new(cfg.workers.max(4)));
    let mut offset = 0i64;

    loop {
        if *shutdown_rx.borrow() {
            break;
        }
        if !app.cloud.am_i_leader() {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(6)) => {}
                _ = shutdown_rx.changed() => break,
            }
            continue;
        }
        let poll_res = tokio::select! {
            r = app.tg.get_updates(offset, 25) => r,
            _ = shutdown_rx.changed() => break,
        };
        match poll_res {
            Ok(updates) => {
                for upd in updates {
                    offset = offset.max(upd.update_id + 1);
                    let permit = match sem.clone().acquire_owned().await {
                        Ok(p) => p,
                        Err(_) => continue,
                    };
                    let a = app.clone();
                    tokio::spawn(async move {
                        let _p = permit;
                        if let Some(smg) = upd.stopped_message_generation {
                            if let Some((_cid, rid)) = premium::b2_take_draft(smg.draft_id) {
                                premium::b2_record_stop();
                                ai::cancel_active_run_by_id(&rid);
                            }
                        } else if let Some(gm) = upd.guest_message {
                            guest_inline::handle_guest_message_v2(&a.tg, &a.cfg, &a.store, gm).await;
                        } else if let Some(msg) = upd.message {
                            handle_message(&a, msg).await;
                        } else if let Some(emsg) = upd.edited_message {
                            if emsg.chat.id < 0 && emsg.from.as_ref().is_some_and(|u| !u.is_bot) {
                                // Apply group moderation locks to edited messages (zero passive AI ingestion).
                                let _ = group_v2::enforce_group_v2(&a.tg, &a.store, &emsg, a.cfg.owner_id, true).await;
                            }
                        } else if let Some(cp) = upd.channel_post.or(upd.edited_channel_post) {
                            let _ = cp.chat.id;
                        } else if let Some(cb) = upd.callback_query {
                            handle_callback(&a, cb).await;
                        } else if let Some(iq) = upd.inline_query {
                            handle_inline_query(&a, iq).await;
                        } else if let Some(cir) = upd.chosen_inline_result {
                            guest_inline::handle_chosen_inline(&a.tg, &a.cfg, &a.store, cir).await;
                        } else if let Some(mcm) = upd.my_chat_member {
                            if let Some(cid) = mcm.get("chat").and_then(|c| c.get("id")).and_then(|v| v.as_i64()) {
                                let title = mcm.get("chat").and_then(|c| c.get("title")).and_then(|v| v.as_str()).unwrap_or("");
                                let status = mcm.get("new_chat_member").and_then(|m| m.get("status")).and_then(|v| v.as_str()).unwrap_or("");
                                let active = matches!(status, "member" | "administrator" | "creator");
                                if cid < 0 {
                                    a.store.upsert_group_meta_only(cid, title, "", 0, if active { 1 } else { 0 }, 0, 1, now_secs());
                                }
                            }
                        } else if upd.chat_join_request.is_some()
                            || upd.poll.is_some()
                            || upd.poll_answer.is_some()
                            || upd.widget_query.is_some()
                            || upd.shared_widget_query.is_some()
                        {
                            // Acknowledged update types wired cleanly.
                        }
                    });
                }
            }
            Err(e) => {
                let es = e.to_string();
                if es.contains("409") || es.to_lowercase().contains("conflict") {
                    let _ = app.cloud.heartbeat_and_election().await;
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(8)) => {}
                        _ = shutdown_rx.changed() => break,
                    }
                } else {
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(3)) => {}
                        _ = shutdown_rx.changed() => break,
                    }
                }
            }
        }
    }

    // Graceful shutdown: stop supervised daemons (including Bot 2 child), release lease on Neon+D1.
    let _ = shutdown_tx.send(true);
    daemon_handles.join_all(Duration::from_secs(5)).await;
    app.cloud.release_leadership().await;
    app.store.checkpoint_wal();
    println!("🛑 Amir Tools Rust v10.0.0-rust shut down cleanly.");
    Ok(())
}

async fn handle_inline_query(app: &App, iq: InlineQuery) {
    if app.store.is_banned(iq.from.id, app.cfg.owner_id)
        || app.store.is_ghost_banned(iq.from.id, app.cfg.owner_id)
    {
        app.tg.answer_inline(&iq.id, json!([]), 5).await;
        return;
    }
    let snap = market::fetch_market_snapshot(&app.tg.http).await;
    let q = iq.query.trim();
    let mut results = guest_inline::build_smart_inline_results(&app.cfg, &app.store, iq.from.id, q, &snap);
    if results.len() < 15 {
        if let Some(extra) = ui_hubs::build_inline_results(&app.store, &app.cfg.bot_username, iq.from.id, q).as_array() {
            for item in extra {
                if results.len() >= 15 {
                    break;
                }
                let id_s = item.get("id").and_then(|v| v.as_str()).unwrap_or("");
                if !results.iter().any(|r| r.get("id").and_then(|v| v.as_str()) == Some(id_s)) {
                    results.push(item.clone());
                }
            }
        }
    }
    app.tg.answer_inline(&iq.id, json!(results), 5).await;
}

async fn send_ai_html_parts(
    app: &App,
    chat_id: i64,
    raw_reply: &str,
    reply_to: Option<i64>,
    effect: Option<&str>,
) {
    if raw_reply.trim().is_empty() {
        return;
    }
    let formatted = ai::format_llm_to_telegram_html(raw_reply);
    let parts = ai::split_ai_reply_parts(&formatted);
    let copy_on = app.store.get_cfg("bot2_ai_copy", "on") != "off";
    let rich_on = app.store.get_cfg("bot2_rich", "on") != "off";
    let total_parts = parts.len();
    for (idx, part) in parts.into_iter().enumerate() {
        if part.trim().is_empty() {
            continue;
        }
        if idx > 0 {
            app.tg.send_action(chat_id, "typing").await;
            tokio::time::sleep(Duration::from_millis(450)).await;
        }
        let rep = if idx == 0 { reply_to } else { None };
        let kb = if idx + 1 == total_parts {
            premium::b2ai_attach_copy_btn(&formatted, None, true, copy_on)
        } else {
            None
        };
        if idx == 0 && effect.is_some() {
            let _ = app
                .tg
                .send_html_full(chat_id, &part, rep, kb, effect, true)
                .await;
        } else if rich_on && total_parts == 1 && part.chars().count() >= 550 && part.contains('\n') {
            let _ = app.tg.send_rich_message(chat_id, &part, rep, kb).await;
        } else {
            let _ = app.tg.send_html(chat_id, &part, rep, kb).await;
        }
    }
}

fn spawn_clarify_resume(app: App, rec: db::PendingClarification, chosen: String, is_bot_admin: bool) {
    tokio::spawn(async move {
        let resumed_q = format!(
            "{}\n\n[پاسخ کاربر به سوال شفاف‌سازی «{}»]: کاربر گزینه «{}» را انتخاب کرد. \
             همین الان درخواست اصلی را دقیقاً برای «{}» اجرا کن و دوباره clarify نپرس.",
            rec.original_prompt, rec.question, chosen, chosen
        );
        let scope = if rec.is_group { "group" } else { "pv" };
        let is_grp_adm = if rec.is_group {
            app.tg.is_admin(rec.chat_id, rec.user_id).await
        } else {
            false
        };
        let rep = if rec.orig_msg_id > 0 { Some(rec.orig_msg_id) } else { None };
        match ai::core_run_agent_live(
            &app.tg.http,
            &app.cfg,
            &app.store,
            Some(&app.tg),
            rep,
            rec.user_id,
            scope,
            rec.chat_id,
            &resumed_q,
            rec.is_group,
            is_bot_admin,
            is_grp_adm,
        )
        .await
        {
            ai::AgentTurnOutcome::Reply(ans) => {
                send_ai_html_parts(&app, rec.chat_id, &ans, rep, None).await;
            }
            ai::AgentTurnOutcome::Clarified | ai::AgentTurnOutcome::Cancelled => {}
        }
    });
}

async fn handle_callback(app: &App, cb: CallbackQuery) {
    let uid = cb.from.id;
    let data = cb.data.clone().unwrap_or_default();
    if app.store.is_ghost_banned(uid, app.cfg.owner_id) {
        app.tg.answer_cb(&cb.id, None, false).await;
        return;
    }
    if app.store.is_banned(uid, app.cfg.owner_id) && !matches!(data.as_str(), "btn_appeal" | "ui_cancel_appeal") {
        app.tg.answer_cb(&cb.id, Some("🚫 حساب شما مسدود است."), true).await;
        return;
    }
    // Live inline AI callbacks (inl_go:, inl_regen:, inl_short:, inl_more:) have inline_message_id and no cb.message.
    if let Some(ref imid) = cb.inline_message_id {
        if guest_inline::handle_inline_callback(&app.tg, &app.cfg, &app.store, &cb.id, imid, uid, &data).await {
            return;
        }
        app.tg.answer_cb(&cb.id, None, false).await;
        return;
    }

    let Some(ref msg) = cb.message else {
        app.tg.answer_cb(&cb.id, None, false).await;
        return;
    };
    let chat_id = msg.chat.id;
    let msg_id = msg.message_id;

    if admin::handle_admin_callback(&app.tg, &app.cfg, &app.store, &app.cloud, &app.spam, &cb.id, chat_id, msg_id, uid, &data).await {
        return;
    }
    if premium::handle_pemoji_callback(&app.tg, &app.store, &cb.id, chat_id, msg_id, &data).await {
        return;
    }
    if group_v2::handle_gm2_callback(&app.tg, &app.store, app.cfg.owner_id, &cb.id, chat_id, msg_id, uid, &data).await {
        return;
    }

    // Group panel callbacks
    if let Some(rest) = data.strip_prefix("gp_tog_") {
        if let Some((key, cid_s)) = rest.rsplit_once('_') {
            if let Ok(gcid) = cid_s.parse::<i64>() {
                if !(uid == app.cfg.owner_id || app.tg.is_admin(gcid, uid).await) {
                    app.tg.answer_cb(&cb.id, Some("⛔ ویژه ادمین گروه است."), true).await;
                    return;
                }
                let gs = group::toggle_group_lock(&app.store, gcid, key);
                app.tg.answer_cb(&cb.id, Some("✅ تنظیم اعمال شد."), false).await;
                let _ = app.tg.edit_html(chat_id, msg_id, &format!("⚙️ <b>پنل مدیریت گروه «{}»</b>\n🔴 قفل | 🟢 آزاد", html_escape(&gs.title)), Some(group::build_group_panel_kb(gcid, &gs))).await;
                return;
            }
        }
    }
    if data.starts_with("gp_cls_") {
        app.tg.answer_cb(&cb.id, None, false).await;
        app.tg.delete(chat_id, msg_id).await;
        return;
    }

    // Doz game move
    if let Some(rest) = data.strip_prefix("doz_") {
        if let Some((gid, cell_s)) = rest.rsplit_once('_') {
            if let Ok(cell) = cell_s.parse::<usize>() {
                if let Some((txt, kb, _done)) = app.games.move_doz(gid, uid, cell) {
                    app.tg.answer_cb(&cb.id, None, false).await;
                    let _ = app.tg.edit_html(chat_id, msg_id, &txt, Some(kb)).await;
                } else {
                    app.tg.answer_cb(&cb.id, Some("نوبت شما نیست یا خانه پر است."), false).await;
                }
                return;
            }
        }
    }

    // Per-coin custom price buttons
    if let Some(sym) = data.strip_prefix("get_") {
        app.tg.answer_cb(&cb.id, Some("⏳ در حال دریافت نرخ لحظه‌ای..."), false).await;
        market::send_coin_card(&app.tg, chat_id, sym, Some(msg_id), &app.cfg.bot_username).await;
        return;
    }
    if data == "cpri_board" {
        app.tg.answer_cb(&cb.id, None, false).await;
        let snap = market::fetch_market_snapshot(&app.tg.http).await;
        let _ = app.tg.send_html(chat_id, &market::format_full_market_board(&snap), Some(msg_id), None).await;
        return;
    }
    if data == "cpri_spread" || data == "cpri_bubble" {
        app.tg.answer_cb(&cb.id, None, false).await;
        let snap = market::fetch_market_snapshot(&app.tg.http).await;
        let kb = vec![vec![InlineBtn::cb("🔄 بروزرسانی", "cpri_bubble"), InlineBtn::cb("📋 تابلوی بازار", "cpri_board")]];
        let _ = app.tg.send_html(chat_id, &market::format_spread_bubble_html(&snap), Some(msg_id), Some(kb)).await;
        return;
    }
    if data == "cpri_g2m" {
        app.tg.answer_cb(&cb.id, None, false).await;
        let snap = market::fetch_market_snapshot(&app.tg.http).await;
        if snap.gold18_irt <= 0.0 {
            let _ = app.tg.send_html(chat_id, "⚠️ نرخ طلای ۱۸ عیار الان در دسترس نیست.", Some(msg_id), None).await;
        } else {
            let mithqal = snap.gold18_irt * 4.3318;
            let txt = format!(
                "⚖️ <b>تبدیل گرم ↔ مثقال طلای ۱۸ عیار</b>\n\n• ۱ گرم: <code>{}</code> تومان\n• ۱ مثقال: <code>{}</code> تومان\n• ۱۰ گرم: <code>{}</code> تومان",
                market::fmt_num(snap.gold18_irt), market::fmt_num(mithqal), market::fmt_num(snap.gold18_irt * 10.0)
            );
            let _ = app.tg.send_html(chat_id, &txt, Some(msg_id), Some(market::build_coin_custom_kb("GOLD18"))).await;
        }
        return;
    }
    if let Some(sym) = data.strip_prefix("cpri_conv_") {
        app.tg.answer_cb(&cb.id, None, false).await;
        let snap = market::fetch_market_snapshot(&app.tg.http).await;
        let unit_t = match sym {
            "USD" => snap.usd_free_irt,
            "USDT" => snap.usdt_irt,
            "GOLD18" => snap.gold18_irt,
            _ => snap.coins_irt.get(sym).copied().unwrap_or_else(|| snap.coins_usd.get(sym).copied().unwrap_or(0.0) * snap.usdt_irt),
        };
        if unit_t <= 0.0 {
            let _ = app.tg.send_html(chat_id, "⚠️ نرخ این ارز الان در دسترس نیست.", Some(msg_id), None).await;
        } else {
            let samples: &[f64] = if sym == "GOLD18" { &[1.0, 2.0, 4.3318, 5.0, 10.0] } else if matches!(sym, "BTC" | "ETH") { &[0.1, 0.5, 1.0, 2.0] } else { &[1.0, 10.0, 50.0, 100.0, 1000.0] };
            let mut out = format!("🧮 <b>تبدیل سریع {} به تومان:</b>\n\n", html_escape(sym));
            for q in samples {
                out.push_str(&format!("• <code>{} {}</code> = <code>{}</code> تومان\n", q, html_escape(sym), market::fmt_num(q * unit_t)));
            }
            let _ = app.tg.send_html(chat_id, &out, Some(msg_id), Some(market::build_coin_custom_kb(sym))).await;
        }
        return;
    }
    if let Some(rest) = data.strip_prefix("cpri_cmp_") {
        app.tg.answer_cb(&cb.id, None, false).await;
        if let Some((s1, s2)) = rest.split_once('_') {
            let snap = market::fetch_market_snapshot(&app.tg.http).await;
            let p1 = if s1 == "USDT" { 1.0 } else { snap.coins_usd.get(s1).copied().unwrap_or(0.0) };
            let p2 = if s2 == "USDT" { 1.0 } else { snap.coins_usd.get(s2).copied().unwrap_or(0.0) };
            if p1 > 0.0 && p2 > 0.0 {
                let txt = format!(
                    "📈 <b>مقایسه {} و {}:</b>\n\n• <code>1 {}</code> = <code>{:.6} {}</code>\n• {}: <code>${}</code> | {}: <code>${}</code>",
                    s1, s2, s1, p1 / p2, s2, s1, market::fmt_num(p1), s2, market::fmt_num(p2)
                );
                let _ = app.tg.send_html(chat_id, &txt, Some(msg_id), Some(market::build_coin_custom_kb(s1))).await;
            }
        }
        return;
    }
    if let Some(sym) = data.strip_prefix("cpri_alert_") {
        app.tg.answer_cb(&cb.id, None, false).await;
        let u = if matches!(sym, "USD" | "USDT" | "GOLD18") { "تومان" } else { "دلار" };
        let txt = format!(
            "🔔 <b>تنظیم هشدار قیمت {}</b>\n\n<code>/alert {} &gt; قیمت</code>\n<code>/alert {} &lt; قیمت</code>\nواحد پیش‌فرض: <b>{}</b>",
            html_escape(sym), html_escape(sym), html_escape(sym), u
        );
        let _ = app.tg.send_html(chat_id, &txt, Some(msg_id), None).await;
        return;
    }

    // Agent Core v4 interactive callbacks (live Cancel, Clarify choices, Forged tools delete)
    let is_bot_admin = app.store.is_admin_user(uid, app.cfg.owner_id);
    if let Some(run_id) = data.strip_prefix("c4x:") {
        match ai::cancel_active_run(run_id, uid, is_bot_admin) {
            Ok((rcid, rmid)) => {
                app.tg.answer_cb(&cb.id, Some("🚫 عملیات لغو شد."), false).await;
                let target_mid = if rmid > 0 { rmid } else { msg_id };
                let _ = app
                    .tg
                    .edit_html(
                        rcid,
                        target_mid,
                        "🚀 <b>Amir Tools · Agent</b>\n<blockquote>🚫 عملیات با درخواست شما لغو شد.</blockquote>",
                        None,
                    )
                    .await;
            }
            Err(why) => {
                app.tg.answer_cb(&cb.id, Some(why), true).await;
            }
        }
        return;
    }
    if let Some(rest) = data.strip_prefix("c4c:") {
        if let Some((tok, sel)) = rest.split_once(':') {
            let Some(rec) = app.store.get_clarification(tok) else {
                app.tg.answer_cb(&cb.id, Some("⏳ زمان این انتخاب به پایان رسیده است."), true).await;
                return;
            };
            if rec.user_id != uid && !is_bot_admin {
                app.tg
                    .answer_cb(&cb.id, Some("⛔ این دکمه‌ها فقط برای درخواست‌کننده اصلی فعال است."), true)
                    .await;
                return;
            }
            app.store.consume_clarification(tok);
            if sel == "cancel" {
                app.tg.answer_cb(&cb.id, Some("🚫 انصراف ثبت شد"), false).await;
                let _ = app
                    .tg
                    .edit_html(
                        chat_id,
                        msg_id,
                        &format!("<b>{}</b>\n\n🚫 عملیات با درخواست شما لغو شد.", html_escape(&rec.question)),
                        None,
                    )
                    .await;
                return;
            }
            if let Ok(idx) = sel.parse::<usize>() {
                if let Some(chosen) = rec.options.get(idx).cloned() {
                    app.tg
                        .answer_cb(&cb.id, Some(&format!("✅ انتخاب شد: {}", truncate_str(&chosen, 48))), false)
                        .await;
                    let _ = app
                        .tg
                        .edit_html(
                            chat_id,
                            msg_id,
                            &format!(
                                "<b>{}</b>\n\n✅ <b>انتخاب شما:</b> {}",
                                html_escape(&rec.question),
                                html_escape(&chosen)
                            ),
                            None,
                        )
                        .await;
                    spawn_clarify_resume(app.clone(), rec, chosen, is_bot_admin);
                    return;
                }
            }
        }
        app.tg.answer_cb(&cb.id, None, false).await;
        return;
    }
    if let Some(nm) = data.strip_prefix("c4f:del:") {
        match ai::delete_forged_tool_checked(&app.store, nm, uid, is_bot_admin) {
            Ok(true) => {
                let txt = format!("🗑 ابزار <code>forged_{}</code> با موفقیت حذف شد.", html_escape(nm));
                app.tg.answer_cb(&cb.id, Some("🗑 ابزار حذف شد"), false).await;
                let _ = app.tg.edit_html(chat_id, msg_id, &txt, None).await;
            }
            Ok(false) => {
                app.tg.answer_cb(&cb.id, Some("❌ این ابزار پیدا نشد."), true).await;
            }
            Err(e) => {
                app.tg.answer_cb(&cb.id, Some(&truncate_str(&e, 120)), true).await;
            }
        }
        return;
    }

    // Agent Core v3/v4 interactive callbacks (persona, memory, routines)
    if let Some(mode) = data.strip_prefix("c3p:") {
        if let Some(norm) = ai::normalize_persona(mode) {
            app.store.set_user_persona(uid, norm);
            let ps = ai::persona_spec(norm);
            app.tg.answer_cb(&cb.id, Some(&format!("✅ حالت {} فعال شد", ps.short)), false).await;
            let _ = app.tg.edit_html(
                chat_id,
                msg_id,
                &format!(
                    "🎭 <b>شخصیت دستیار هوشمند (نسل ۴.۲)</b>\n\n✅ حالت فعال شما: <b>{}</b>\n<i>{}</i>",
                    ps.title,
                    html_escape(ps.guide)
                ),
                Some(ai::build_persona_kb(norm)),
            ).await;
            return;
        }
    }
    if let Some(act) = data.strip_prefix("c3m:") {
        if act == "clear" {
            let txt = ai::run_user_memory_action(&app.store, uid, "clear", "", 0);
            app.tg.answer_cb(&cb.id, Some("🧹 حافظه پاک شد"), false).await;
            let _ = app.tg.send_html(chat_id, &html_escape(&txt), Some(msg_id), None).await;
            return;
        } else if act == "persona" {
            let cur = app.store.get_user_persona(uid);
            let ps = ai::persona_spec(&cur);
            app.tg.answer_cb(&cb.id, None, false).await;
            let _ = app.tg.send_html(chat_id, &format!("🎭 حالت فعلی: <b>{}</b>", ps.title), Some(msg_id), Some(ai::build_persona_kb(&cur))).await;
            return;
        }
    }
    if let Some(preset) = data.strip_prefix("c3r:") {
        app.tg.answer_cb(&cb.id, Some("⚡ در حال اجرای روتین..."), false).await;
        let txt = ai::run_smart_routine(&app.tg.http, &app.cfg, &app.store, uid, preset).await;
        let _ = app.tg.send_html(chat_id, &txt, Some(msg_id), Some(ai::build_routine_kb(&app.store, uid))).await;
        return;
    }

    app.tg.answer_cb(&cb.id, None, false).await;
    match data.as_str() {
        "ui_main" => {
            let _ = app.tg.edit_html(chat_id, msg_id, "🏠 <b>منوی اصلی Amir Tools (Rust v9.2.0)</b>", Some(main_menu_kb(is_bot_admin))).await;
        }
        "ui_persona" => {
            let cur = app.store.get_user_persona(uid);
            let ps = ai::persona_spec(&cur);
            let _ = app.tg.send_html(
                chat_id,
                &format!("🎭 <b>شخصیت و لحن دستیار (نسل ۴.۲)</b>\n\nحالت فعلی شما: <b>{}</b>\n<i>{}</i>", ps.title, html_escape(ps.guide)),
                Some(msg_id),
                Some(ai::build_persona_kb(&cur)),
            ).await;
        }
        "ui_routine" => {
            let _ = app.tg.send_html(
                chat_id,
                "⚡ <b>روتین‌های هوشمند یک‌کلیکی (v9.2.0)</b>\n\nیکی را بزنید یا با <code>/routine save نام | دستور</code> روتین شخصی بسازید:",
                Some(msg_id),
                Some(ai::build_routine_kb(&app.store, uid)),
            ).await;
        }
        "ui_digest" => {
            let txt = innovations::build_daily_digest(&app.tg.http, &app.store, uid).await;
            let _ = app.tg.send_html(chat_id, &txt, Some(msg_id), None).await;
        }
        "ui_weather" => {
            let txt = innovations::weather_report(&app.tg.http, "Tehran").await;
            let _ = app.tg.send_html(chat_id, &txt, Some(msg_id), None).await;
        }
        "ui_fal" => {
            let _ = app.tg.send_html(chat_id, &innovations::hafez_fal(), Some(msg_id), None).await;
        }
        "ui_games" => {
            let (_id, txt, kb) = app.games.new_doz(uid);
            let _ = app.tg.send_html(chat_id, &txt, Some(msg_id), Some(kb)).await;
        }
        "ui_anon" => {
            let tok = app.store.get_or_create_anon_token(uid);
            let link = format!("https://t.me/{}?start=anon_{}", app.cfg.bot_username, tok);
            let _ = app.tg.send_html(chat_id, &format!("📩 <b>لینک پیام ناشناس شما:</b>\n<code>{}</code>", html_escape(&link)), Some(msg_id), None).await;
        }
        "ui_help" => {
            let _ = app.tg.send_html(chat_id, help_text(), Some(msg_id), None).await;
        }
        _ => {
            let _ = router_cb::handle_extended_callback(
                &app.tg,
                &app.cfg,
                &app.store,
                &app.cloud,
                &app.spam,
                &app.games,
                &cb.id,
                chat_id,
                msg_id,
                uid,
                &data,
            )
            .await;
        }
    }
}

fn help_text() -> &'static str {
    "📚 <b>راهنمای سریع دستورات Amir Tools (Rust v9.2.0 — هسته نسل ۴.۲)</b>\n\n\
     🧠 <b>هسته هوشمند نسل ۴.۲ و نوآوری‌های v9.2.0:</b>\n\
     • <b>مسیریاب تصمیم‌گیر هوشمند + دسترسی کامل به تمام ۳۲+ ابزار ربات</b> — دستیار به همه ابزارهای بازار، بنر سه‌بعدی، هشدار قیمت، یادآور، QR، IP، رمز/هش، ایمیل موقت، سرگرمی و ابزارهای خودساخته دسترسی مستقیم دارد\n\
     • <b>ارسال چندپیامه پشت سر هم</b> — اگر بگویید «در یه پیام بنویس ... و در پیام بعدی بنویس ...»، تمام پیام‌ها کامل و به‌ترتیب ارسال می‌شوند\n\
     • <b>ساخت خودکار قابلیت جدید</b> — هر وقت قابلیتی موجود نباشد (یا با <code>/addtool شرح قابلیت</code>)، در صورت ایمن بودن، ایجنت خودش ابزار پایتون آن را در سندباکس می‌سازد، تست و برای همیشه ذخیره می‌کند!\n\
     • <b>شفاف‌سازی تعاملی (Clarify)</b> — وقتی درخواست مبهم باشد، ایجنت دکمه‌های انتخاب و انصراف نمایش می‌دهد و با کلیک یا ریپلای ادامه می‌دهد\n\
     • <code>/addtool شرح</code> — درخواست مستقیم افزودن قابلیت ایمن به ایجنت (ممیزی امنیتی لایه صفر + سندباکس)\n\
     • <code>/tools</code> — لیست و مدیریت ابزارهای خودساخته ایجنت (<code>/tools del نام</code>)\n\
     • <code>/persona</code> — تغییر شخصیت و لحن دستیار (عادی، فنی، آموزشی، تحلیلگر، خلاصه، خلاق)\n\
     • <code>/memory</code> — مشاهده، افزودن یا حذف حافظه شخصی (<code>/memory add متن</code>)\n\
     • <code>/deep موضوع</code> — تحقیق عمیق چندمنبعی موازی با گزارش اجرایی و منابع\n\
     • <code>/tldr لینک یا ریپلای</code> — خلاصه‌ساز فوق‌سریع مقاله و پیام‌های طولانی\n\
     • <code>/routine</code> — روتین‌های یک‌کلیکی (صبح‌بخیر، نبض بازار، تمرکز و روتین شخصی)\n\
     • <code>/agent سوال</code> — اجرای مستقیم هسته دستیار با دسترسی به همه ۳۲+ ابزار زنده و کارت وضعیت قابل لغو\n\n\
     💹 <b>بازار و ابزارهای مالی:</b>\n\
     • <code>قیمت دلار</code> | <code>قیمت تتر</code> | <code>قیمت طلا</code> | <code>قیمت BTC</code> — بنر سه‌بعدی میراث ایران\n\
     • <code>/bubble</code> — تحلیل اختلاف دلار آزاد/تتر و حباب طلای ۱۸\n\
     • <code>/alert BTC &gt; 105000</code> | <code>/split 1250000 4</code> | <code>/loan 100000000 23 36</code>\n\n\
     ✨ <b>ابزارهای روزمره:</b>\n\
     • <code>/digest</code> | <code>/focus 25 کار</code> | <code>/date</code> | <code>/remind دقیقه متن</code>\n\
     • <code>/weather شهر</code> | <code>/news</code> | <code>/wiki موضوع</code> | <code>/ip آدرس</code>\n\
     • <code>/calc عبارت</code> | <code>/unit 5 جریب m2</code> | <code>/qr متن</code> | <code>/pass 16</code> | <code>/sha متن</code> | <code>/abjad متن</code>\n\
     • <code>/search عبارت</code> | <code>/dl لینک</code> | <code>/gh owner/repo</code> | <code>/tempmail</code>\n\
     • <code>/fal</code> | <code>/joke</code> | <code>/quote</code> | <code>/doz</code> | <code>/rps سنگ</code> | <code>/flip</code> | <code>/dice</code> | <code>/quiz</code>\n\n\
     🛡 <b>مدیریت و ضداسپم:</b>\n\
     • گروه: <code>فعال</code>، <code>پنل</code>، <code>اخطار</code>، <code>سکوت</code>، <code>بن</code>، <code>پاکسازی</code>، <code>فیلتر</code>\n\
     • مدیر: <code>/panel</code>، <code>/corestat</code>، <code>/corehealth</code>، <code>/spamcfg</code>، <code>/spamlist</code>، <code>/ban</code>، <code>/ghostban</code>، <code>/sh</code>"
}

async fn handle_message(app: &App, msg: Message) {
    let Some(ref user) = msg.from else { return };
    if user.is_bot {
        return;
    }
    let uid = user.id;
    let chat_id = msg.chat.id;
    let is_private = msg.chat.kind == "private";
    let uname = user.username.as_deref().unwrap_or(&user.first_name);
    let body = msg.body().trim().to_string();

    // 1. Existing permanent or temporary Ghost-Ban -> complete silence
    if app.store.is_ghost_banned(uid, app.cfg.owner_id) {
        return;
    }

    // 2. Automatic Anti-Spam Temp Ghost-Ban shield (exempts owner & bot admins)
    if let Some((reason, mins, notify)) = app.spam.check_and_record(
        &app.store,
        app.cfg.owner_id,
        uid,
        &body,
        is_private,
        &app.spam_defaults,
    ) {
        if notify {
            let kb = vec![vec![
                InlineBtn::cb("✅ رفع بن فوری", format!("adm_tgb_unban_{}", uid)),
                InlineBtn::cb("♾ دائمی کردن", format!("adm_tgb_perm_{}", uid)),
            ]];
            let _ = app
                .tg
                .send_html(
                    app.cfg.owner_id,
                    &format!(
                        "🛡 <b>بن خاموش موقت خودکار (ضداسپم)</b>\n\n👤 کاربر: <code>{}</code>\n⏳ مدت: <b>{} دقیقه</b>\n📝 دلیل: {}",
                        uid, mins, html_escape(&reason)
                    ),
                    None,
                    Some(kb),
                )
                .await;
        }
        return;
    }

    // 3. Regular ban check (groups ignore silently)
    if app.store.is_banned(uid, app.cfg.owner_id) {
        if is_private {
            let _ = app.tg.send_html(chat_id, "🚫 حساب کاربری شما در ربات مسدود شده است.", Some(msg.message_id), None).await;
        }
        return;
    }

    let is_bot_admin = app.store.is_admin_user(uid, app.cfg.owner_id);

    // 3.1 Global maintenance mode (`status_bot == "off"` blocks non-admins)
    if !is_bot_admin && app.store.get_cfg("status_bot", "on") == "off" {
        if is_private {
            let _ = app
                .tg
                .send_html(chat_id, "🛠 ربات موقتاً در حال بروزرسانی و نگهداری است. لطفاً کمی بعد دوباره تلاش کنید.", Some(msg.message_id), None)
                .await;
        }
        return;
    }

    // 3.2 Group join / leave service events
    if !is_private {
        if msg.new_chat_members.is_some() {
            group_v2::handle_new_chat_members(&app.tg, &app.store, &msg, app.cfg.owner_id, app.cfg.bot_id).await;
            return;
        }
        if msg.left_chat_member.is_some() {
            group_v2::handle_left_chat_member(&app.tg, &app.store, &msg).await;
            return;
        }
    }

    app.store.touch_user(uid, uname);
    if app.cfg.is_bot2 && is_private {
        premium::b2_note_private_thread(chat_id, msg.message_thread_id, msg.is_topic_message.unwrap_or(false));
    }
    if !is_private {
        app.store.track_group_message(chat_id, uid, msg.message_id);
        if group_v2::enforce_group_v2(&app.tg, &app.store, &msg, app.cfg.owner_id, false).await {
            return;
        }
        if group_v2::handle_gm2_command(&app.tg, &app.store, &msg, app.cfg.owner_id).await {
            return;
        }
        if group::handle_group_admin_text(&app.tg, &app.store, &msg, app.cfg.owner_id).await {
            return;
        }
    } else if group_v2::handle_gm2_command(&app.tg, &app.store, &msg, app.cfg.owner_id).await {
        return;
    }

    // 3.5 Unified media message router (`h_media`) + all 85 interactive FSM states
    if router_media::handle_media_message(&app.tg, &app.cfg, &app.store, &msg, uid, chat_id, is_private).await {
        return;
    }
    if state_machine::handle_fsm_text(&app.tg, &app.cfg, &app.store, &msg, uid, chat_id, uname, &body, is_bot_admin).await {
        return;
    }

    // 4. Interactive states (anon, appeal, broadcast, find-user, feedback reply, admin creds)
    if let Some((st, data)) = app.store.get_state(uid) {
        if st == "waiting_anon" && !body.starts_with('/') {
            app.store.set_state(uid, None, "");
            if let Ok(target) = data.parse::<i64>() {
                let _ = app.tg.send_html(target, &format!("📩 <b>پیام ناشناس جدید:</b>\n\n{}", html_escape(&body)), None, None).await;
                let _ = app.tg.send_html(chat_id, "✅ پیام ناشناس ارسال شد.", Some(msg.message_id), None).await;
            }
            return;
        }
        if st == "waiting_appeal" && !body.starts_with('/') {
            app.store.set_state(uid, None, "");
            let aid = app.store.add_appeal(uid, uname, &body);
            let _ = app.tg.send_html(chat_id, &format!("✅ درخواست رفع مسدودیت شما (#{}) ثبت شد.", aid), Some(msg.message_id), None).await;
            return;
        }
        if is_bot_admin && st == "waiting_adm_broadcast" && !body.starts_with('/') {
            app.store.set_state(uid, None, "");
            let groups_only = data == "groups";
            let (ok, fail) = admin::broadcast_to_users(&app.tg, &app.store, &body, groups_only).await;
            let _ = app.tg.send_html(chat_id, &format!("📣 ارسال همگانی پایان یافت: ✅ {} | ⚠️ {}", ok, fail), Some(msg.message_id), None).await;
            return;
        }
        if is_bot_admin && st == "waiting_adm_find_user" && !body.starts_with('/') {
            app.store.set_state(uid, None, "");
            let q = body.trim();
            let tuid = q.parse::<i64>().ok().or_else(|| app.store.lookup_uid_by_username(q));
            if let Some(tid) = tuid {
                let info = match app.store.get_user(tid) {
                    Some(u) => format!(
                        "👤 <b>اطلاعات کاربر</b>\n• ID: <code>{}</code>\n• یوزرنیم: @{}\n• امتیاز: <b>{}</b>\n• VIP: <b>{}</b>\n• مسدود: <b>{}</b>",
                        u.id, html_escape(&u.username), u.score,
                        if app.store.is_vip(u.id) { "بله" } else { "خیر" },
                        if app.store.is_banned(u.id, app.cfg.owner_id) { "بله" } else { "خیر" }
                    ),
                    None => format!("کاربر <code>{}</code> در دیتابیس یافت نشد.", tid),
                };
                let _ = app.tg.send_html(chat_id, &info, Some(msg.message_id), None).await;
            } else {
                let _ = app.tg.send_html(chat_id, "⚠️ کاربر یافت نشد.", Some(msg.message_id), None).await;
            }
            return;
        }
        if is_bot_admin && st.starts_with("replying_feedback_") && !body.starts_with('/') {
            app.store.set_state(uid, None, "");
            if let Ok(fb_id) = st["replying_feedback_".len()..].parse::<i64>() {
                app.store.mark_feedback_replied(fb_id, &body);
                let _ = app.tg.send_html(chat_id, &format!("✅ پاسخ بازخورد #{} ثبت شد.", fb_id), Some(msg.message_id), None).await;
            }
            return;
        }
        if is_bot_admin && st == "adm_agy_wait_apikey" && !body.starts_with('/') {
            app.store.set_state(uid, None, "");
            let key = body.trim().to_string();
            security::register_secret(&key);
            app.store.set_cfg("agy_api_key", &key);
            app.store.set_cfg("agy_auth_mode", "apikey");
            agy_image::clear_cooldown();
            app.tg.delete(chat_id, msg.message_id).await;
            let (txt, kb) = agy_image::build_adm_agy_panel_view(&app.store);
            let _ = app
                .tg
                .send_html(chat_id, &format!("✅ کلید Antigravity CLI ذخیره و پیام حاوی کلید حذف شد.\n\n{}", txt), None, Some(kb))
                .await;
            return;
        }
        if is_bot_admin && st == "adm_muse_wait_url" && !body.starts_with('/') {
            app.store.set_state(uid, None, "");
            let url = body.trim().trim_end_matches('/').to_string();
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                let _ = app.tg.send_html(chat_id, "⚠️ آدرس باید با <code>http://</code> یا <code>https://</code> شروع شود.", Some(msg.message_id), None).await;
                return;
            }
            app.store.set_cfg("muse_api_base", &url);
            muse_media::clear_cooldown();
            let (txt, kb) = muse_media::build_adm_muse_panel_view(&app.cfg, &app.store);
            let _ = app.tg.send_html(chat_id, &format!("✅ آدرس درگاه Muse2API ذخیره شد.\n\n{}", txt), None, Some(kb)).await;
            return;
        }
        if is_bot_admin && st == "adm_muse_wait_key" && !body.starts_with('/') {
            app.store.set_state(uid, None, "");
            let key = body.trim().to_string();
            security::register_secret(&key);
            app.store.set_cfg("muse_api_key", &key);
            muse_media::clear_cooldown();
            app.tg.delete(chat_id, msg.message_id).await;
            let (txt, kb) = muse_media::build_adm_muse_panel_view(&app.cfg, &app.store);
            let _ = app
                .tg
                .send_html(chat_id, &format!("✅ کلید Muse2API ذخیره و پیام حاوی کلید حذف شد.\n\n{}", txt), None, Some(kb))
                .await;
            return;
        }
    }

    // 4.5 Custom text reply to a pending clarification card -> consume & resume agent
    if !body.is_empty() && !body.starts_with('/') {
        if let Some(ref rep) = msg.reply_to_message {
            if let Some(rec) = app.store.find_clarification_by_msg(chat_id, rep.message_id, uid) {
                app.store.consume_clarification(&rec.token);
                let chosen = truncate_str(&body, 300);
                let _ = app
                    .tg
                    .edit_html(
                        chat_id,
                        rep.message_id,
                        &format!(
                            "<b>{}</b>\n\n✅ <b>پاسخ شما:</b> {}",
                            html_escape(&rec.question),
                            html_escape(&chosen)
                        ),
                        None,
                    )
                    .await;
                spawn_clarify_resume(app.clone(), rec, chosen, is_bot_admin);
                return;
            }
        }
    }

    let low = body.to_lowercase();
    let parts: Vec<&str> = body.split_whitespace().collect();
    let cmd = parts.first().map(|s| s.split('@').next().unwrap_or(s).to_lowercase()).unwrap_or_default();
    let args = if parts.len() > 1 { parts[1..].join(" ") } else { String::new() };

    // 5. Commands
    match cmd.as_str() {
        "/start" => {
            if let Some(tok) = args.strip_prefix("anon_") {
                if let Some(target) = app.store.resolve_anon_token(tok) {
                    app.store.set_state(uid, Some("waiting_anon"), &target.to_string());
                    let _ = app.tg.send_html(chat_id, "✍️ پیام ناشناس خود را بنویسید:", Some(msg.message_id), None).await;
                    return;
                }
            }
            if args.starts_with("inl_") || args.starts_with("gst_") {
                if let Some(sess) = guest_inline::get_session(args.trim()) {
                    let intro = format!(
                        "🔄 <b>ادامه گفتگو از حالت {}:</b>\n\n💬 <b>پرسش:</b> {}\n\n{}\n\n<i>می‌توانید ادامه سوال خود را همین‌جا بنویسید.</i>",
                        if args.starts_with("gst_") { "مهمان" } else { "اینلاین" },
                        html_escape(&truncate_str(&sess.query, 400)),
                        if sess.last_answer.is_empty() {
                            "<i>(پاسخ قبلی هنوز ذخیره نشده است)</i>".to_string()
                        } else {
                            ai::format_llm_to_telegram_html(&sess.last_answer)
                        }
                    );
                    let _ = app.tg.send_html(chat_id, &intro, Some(msg.message_id), None).await;
                    return;
                }
            }
            if args == "img" {
                app.store.set_state(uid, Some("waiting_ai_image"), "");
                let _ = app.tg.send_html(chat_id, "🎨 توضیح تصویر مورد نظرتان را بنویسید (/cancel لغو):", Some(msg.message_id), None).await;
                return;
            }
            let _ = app
                .tg
                .send_html_full(
                    chat_id,
                    "سلام! به <b>Amir Tools (نسخه v10.0.0-hybrid — هسته هوشمند + شتاب‌دهنده Rust)</b> خوش آمدید.\nاز منوی زیر یا دستورات سریع استفاده کنید.",
                    Some(msg.message_id),
                    Some(main_menu_kb(is_bot_admin)),
                    Some(EFFECT_PARTY),
                    true,
                )
                .await;
            return;
        }
        "/help" => {
            let _ = app.tg.send_html(chat_id, help_text(), Some(msg.message_id), Some(main_menu_kb(is_bot_admin))).await;
            return;
        }
        "/panel" | "/admin" if is_private => {
            if !is_bot_admin {
                let _ = app.tg.send_html(chat_id, "⛔ دسترسی ویژه مدیریت ربات است.", Some(msg.message_id), None).await;
                return;
            }
            let (u, g, b, d) = app.store.counts();
            let txt = format!("👑 <b>پنل مدیریت Amir Tools (Rust v9.2.0)</b>\n\n👥 کاربران: <b>{}</b> | گروه‌ها: <b>{}</b> | بن: <b>{}</b> | دانلود: <b>{}</b>", u, g, b, d);
            let _ = app.tg.send_html(chat_id, &txt, Some(msg.message_id), Some(admin::build_admin_panel_kb())).await;
            return;
        }
        "/sh" => {
            admin::run_owner_shell(&app.tg, &app.cfg, chat_id, uid, &args, msg.message_id).await;
            return;
        }
        "/spamlist" if is_bot_admin => {
            let rows = app.store.list_temp_ghost_bans(20);
            let now = now_secs() as i64;
            let txt = if rows.is_empty() {
                "📭 لیست بن خاموش موقت خالی است.".to_string()
            } else {
                rows.iter()
                    .map(|r| format!("• <code>{}</code> | {} دقیقه | {} ({})", r.user_id, ((r.until_ts - now + 59) / 60).max(1), r.hits, html_escape(&r.reason)))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let _ = app.tg.send_html(chat_id, &txt, Some(msg.message_id), None).await;
            return;
        }
        "/spamcfg" if is_bot_admin => {
            if parts.len() == 1 {
                let _ = app.tg.send_html(chat_id, &admin::format_spam_cfg(&app.store, &app.spam_defaults, &app.spam), Some(msg.message_id), None).await;
            } else if matches!(parts[1].to_lowercase().as_str(), "on" | "off") {
                app.store.set_cfg("spam_gb_enabled", &parts[1].to_lowercase());
                let _ = app.tg.send_html(chat_id, "✅ وضعیت ضداسپم به‌روزرسانی شد.", Some(msg.message_id), None).await;
            } else if parts.len() >= 4 {
                if let (Some(c), Some(w), Some(m)) = (innovations::parse_num_fa(parts[1]), innovations::parse_num_fa(parts[2]), innovations::parse_num_fa(parts[3])) {
                    app.store.set_cfg("spam_gb_count", &(c as i64).clamp(3, 30).to_string());
                    app.store.set_cfg("spam_gb_window_sec", &(w as i64).clamp(3, 60).to_string());
                    app.store.set_cfg("spam_gb_minutes", &(m as i64).clamp(1, 180).to_string());
                    let _ = app.tg.send_html(chat_id, "✅ تنظیمات ضداسپم ذخیره شد.", Some(msg.message_id), None).await;
                }
            }
            return;
        }
        "/ban" if is_bot_admin => {
            if let Ok(t) = args.parse::<i64>() {
                if !app.store.ban_and_purge_user(t, app.cfg.owner_id) {
                    let _ = app.tg.send_html(chat_id, "❌ مالک ربات قابل مسدودسازی نیست.", Some(msg.message_id), None).await;
                } else {
                    let _ = app.tg.send_html(chat_id, &format!("🚫 کاربر <code>{}</code> مسدود و پاکسازی شد.", t), Some(msg.message_id), None).await;
                }
            }
            return;
        }
        "/unban" if is_bot_admin => {
            if let Ok(t) = args.parse::<i64>() {
                app.store.unban_user(t);
                let _ = app.tg.send_html(chat_id, &format!("✅ کاربر <code>{}</code> رفع مسدودیت شد.", t), Some(msg.message_id), None).await;
            }
            return;
        }
        "/ghostban" if is_bot_admin => {
            let tid = args.parse::<i64>().ok().or_else(|| app.store.lookup_uid_by_username(&args));
            if let Some(t) = tid {
                if !app.store.ghost_ban_permanent(t, "دستور ادمین", uid, app.cfg.owner_id) {
                    let _ = app.tg.send_html(chat_id, "❌ مالک ربات قابل بن خاموش نیست.", Some(msg.message_id), None).await;
                } else {
                    let _ = app.tg.send_html(chat_id, &format!("👻 کاربر <code>{}</code> به بن خاموش دائمی افزوده شد.", t), Some(msg.message_id), None).await;
                }
            }
            return;
        }
        "/unghostban" if is_bot_admin => {
            if let Ok(t) = args.parse::<i64>() {
                app.store.unghost_ban_permanent(t);
                app.store.clear_temp_ghost_ban(t);
                let _ = app.tg.send_html(chat_id, &format!("✅ کاربر <code>{}</code> از بن خاموش خارج شد.", t), Some(msg.message_id), None).await;
            }
            return;
        }
        "/bubble" => {
            let snap = market::fetch_market_snapshot(&app.tg.http).await;
            let _ = app.tg.send_html(chat_id, &market::format_spread_bubble_html(&snap), Some(msg.message_id), None).await;
            return;
        }
        "/digest" => {
            let txt = innovations::build_daily_digest(&app.tg.http, &app.store, uid).await;
            let _ = app.tg.send_html(chat_id, &txt, Some(msg.message_id), None).await;
            return;
        }
        "/alert" => {
            if parts.len() == 1 || parts[1].eq_ignore_ascii_case("list") {
                let list = app.store.list_active_price_alerts(Some(uid));
                let txt = if list.is_empty() {
                    "🔔 هشدار فعالی ندارید. نمونه: <code>/alert BTC &gt; 105000</code>".to_string()
                } else {
                    list.iter()
                        .map(|a| format!("• #{} <b>{}</b> {} <code>{}</code> {}", a.id, a.sym, if a.direction == "above" { "≥" } else { "≤" }, market::fmt_num(a.target_val), a.unit))
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                let _ = app.tg.send_html(chat_id, &txt, Some(msg.message_id), None).await;
            } else if parts[1].eq_ignore_ascii_case("del") && parts.len() >= 3 {
                if let Some(id) = innovations::parse_num_fa(parts[2]) {
                    app.store.delete_price_alert(id as i64, uid);
                    let _ = app.tg.send_html(chat_id, "🗑 هشدار حذف شد.", Some(msg.message_id), None).await;
                }
            } else if parts.len() >= 4 {
                if let (Some(sym), Some(tv)) = (market::parse_coin_alias(parts[1]), innovations::parse_num_fa(parts[3])) {
                    if tv > 0.0 {
                        let dir = if matches!(parts[2], ">" | ">=" | "بالا") { "above" } else { "below" };
                        let unit = if matches!(sym, "USD" | "USDT" | "GOLD18") { "IRT" } else { "USDT" };
                        app.store.add_price_alert(uid, chat_id, sym, dir, tv, unit);
                        let _ = app.tg.send_html(chat_id, &format!("✅ هشدار ثبت شد: <b>{}</b> {} <code>{}</code> {}", sym, if dir == "above" { "≥" } else { "≤" }, market::fmt_num(tv), unit), Some(msg.message_id), None).await;
                    }
                }
            }
            return;
        }
        "/split" => {
            if parts.len() >= 3 {
                if let (Some(tot), Some(ppl)) = (innovations::parse_num_fa(parts[1]), innovations::parse_num_fa(parts[2])) {
                    let (t, n, each, rem) = innovations::calc_bill_split(tot, ppl.max(1.0) as usize);
                    let txt = format!("🧾 <b>محاسبه دونگ:</b>\n• کل: <code>{}</code> تومان\n• نفرات: <b>{}</b>\n• سهم هر نفر: <code>{}</code> تومان{}", market::fmt_num(t as f64), n, market::fmt_num(each as f64), if rem != 0 { format!("\n(اختلاف گرد کردن: {} ت)", rem) } else { String::new() });
                    let _ = app.tg.send_html(chat_id, &txt, Some(msg.message_id), None).await;
                    return;
                }
            }
            let _ = app.tg.send_html(chat_id, "نمونه: <code>/split 1250000 4</code>", Some(msg.message_id), None).await;
            return;
        }
        "/loan" => {
            if parts.len() >= 4 {
                if let (Some(p), Some(r), Some(m)) = (innovations::parse_num_fa(parts[1]), innovations::parse_num_fa(parts[2]), innovations::parse_num_fa(parts[3])) {
                    let (mo, tot, intr) = innovations::calc_loan_installment(p, r, m.max(1.0) as usize);
                    let txt = format!("🏦 <b>قسط وام:</b>\n• ماهانه: <code>{}</code> تومان\n• بازپرداخت کل: <code>{}</code> تومان\n• سود کل: <code>{}</code> تومان", market::fmt_num(mo as f64), market::fmt_num(tot as f64), market::fmt_num(intr as f64));
                    let _ = app.tg.send_html(chat_id, &txt, Some(msg.message_id), None).await;
                    return;
                }
            }
            let _ = app.tg.send_html(chat_id, "نمونه: <code>/loan 100000000 23 36</code>", Some(msg.message_id), None).await;
            return;
        }
        "/focus" => {
            let mins = parts.get(1).and_then(|s| innovations::parse_num_fa(s)).unwrap_or(25.0).clamp(1.0, 180.0);
            let lbl = if parts.len() > 2 { parts[2..].join(" ") } else { "پایان جلسه تمرکز".to_string() };
            app.store.add_reminder(uid, chat_id, &format!("⏱ {}", lbl), now_secs() + mins * 60.0);
            let _ = app.tg.send_html(chat_id, &format!("⏱ تایمر تمرکز <b>{} دقیقه</b> تنظیم شد.", mins as i64), Some(msg.message_id), None).await;
            return;
        }
        "/unit" => {
            if parts.len() >= 4 {
                if let Some(v) = innovations::parse_num_fa(parts[1]) {
                    if let Some(res) = innovations::convert_unit(v, parts[2], parts[3]) {
                        let _ = app.tg.send_html(chat_id, &format!("📐 <code>{} {}</code> = <code>{} {}</code>", v, html_escape(parts[2]), market::fmt_num(res), html_escape(parts[3])), Some(msg.message_id), None).await;
                        return;
                    }
                }
            }
            let _ = app.tg.send_html(chat_id, "نمونه: <code>/unit 2 جریب m2</code>", Some(msg.message_id), None).await;
            return;
        }
        "/calc" => {
            let res = innovations::eval_safe_math(&args)
                .map(|v| format!("🧮 <code>{}</code> = <b>{}</b>", html_escape(&args), v))
                .unwrap_or_else(|_| "⚠️ عبارت ریاضی نامعتبر است.".to_string());
            let _ = app.tg.send_html(chat_id, &res, Some(msg.message_id), None).await;
            return;
        }
        "/weather" => {
            let city = if args.is_empty() { "Tehran" } else { &args };
            let _ = app.tg.send_html(chat_id, &innovations::weather_report(&app.tg.http, city).await, Some(msg.message_id), None).await;
            return;
        }
        "/news" => {
            let txt = innovations::fetch_latest_news_text(&app.tg.http, 6).await;
            let _ = app.tg.send_html(chat_id, if txt.is_empty() { "خبری در دسترس نیست." } else { &txt }, Some(msg.message_id), None).await;
            return;
        }
        "/wiki" => {
            let _ = app.tg.send_html(chat_id, &innovations::wikipedia_summary(&app.tg.http, &args).await, Some(msg.message_id), None).await;
            return;
        }
        "/ip" => {
            let _ = app.tg.send_html(chat_id, &innovations::ip_lookup(&app.tg.http, &args, is_bot_admin, app.cfg.security_shield).await, Some(msg.message_id), None).await;
            return;
        }
        "/qr" => {
            if let Ok(png) = innovations::make_qr_png(&args) {
                let _ = app.tg.send_photo_bytes(chat_id, png, "qr.png", "📱 کد QR شما", Some(msg.message_id), None).await;
            }
            return;
        }
        "/pass" => {
            let len = args.parse::<usize>().unwrap_or(16);
            let _ = app.tg.send_html(chat_id, &format!("🔐 <code>{}</code>", html_escape(&innovations::generate_password(len))), Some(msg.message_id), None).await;
            return;
        }
        "/sha" => {
            let _ = app.tg.send_html(chat_id, &format!("<code>{}</code>", innovations::sha256_hex(&args)), Some(msg.message_id), None).await;
            return;
        }
        "/abjad" => {
            let _ = app.tg.send_html(chat_id, &innovations::abjad_calc(&args), Some(msg.message_id), None).await;
            return;
        }
        "/search" => {
            let res = web_tools::ddg_search(&app.tg.http, &args, 5).await;
            let txt = if res.is_empty() {
                "نتیجه‌ای یافت نشد.".to_string()
            } else {
                res.iter()
                    .map(|(t, u, _s)| format!("• <a href=\"{}\">{}</a>", html_escape(u), html_escape(t)))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let _ = app.tg.send_html(chat_id, &txt, Some(msg.message_id), None).await;
            return;
        }
        "/gh" => {
            let repo = parts.get(1).copied().unwrap_or("");
            let path = parts.get(2).copied().unwrap_or("");
            let _ = app.tg.send_html(chat_id, &web_tools::gh_list_repo(&app.tg.http, &app.cfg, repo, path, is_bot_admin).await, Some(msg.message_id), None).await;
            return;
        }
        "/tempmail" => {
            match web_tools::create_ephemeral_tempmail().await {
                Ok((email, _sid)) => {
                    let _ = app.tg.send_html(chat_id, &format!("📧 ایمیل موقت اختصاصی:\n<code>{}</code>", html_escape(&email)), Some(msg.message_id), None).await;
                }
                Err(_) => {
                    let _ = app.tg.send_html(chat_id, "⚠️ سرویس ایمیل موقت الان در دسترس نیست.", Some(msg.message_id), None).await;
                }
            }
            return;
        }
        "/dl" => {
            app.tg.send_action(chat_id, "upload_document").await;
            let res = if web_tools::detect_media_url(&args).is_some() {
                web_tools::download_media_ytdlp(&app.tg, &app.cfg, chat_id, &args, false, is_bot_admin, Some(msg.message_id)).await
            } else {
                web_tools::download_url_and_send(&app.tg, &app.cfg, chat_id, &args, is_bot_admin, Some(msg.message_id)).await
            };
            match res {
                Ok(()) => app.store.inc_download(uid),
                Err(e) => {
                    let _ = app.tg.send_html(chat_id, &html_escape(&e.to_string()), Some(msg.message_id), None).await;
                }
            }
            return;
        }
        "/fal" => { let _ = app.tg.send_html(chat_id, &innovations::hafez_fal(), Some(msg.message_id), None).await; return; }
        "/joke" => { let _ = app.tg.send_html(chat_id, innovations::persian_joke(), Some(msg.message_id), None).await; return; }
        "/quote" => { let _ = app.tg.send_html(chat_id, innovations::persian_quote(), Some(msg.message_id), None).await; return; }
        "/rps" => { let _ = app.tg.send_html(chat_id, &games::play_rps(&args), Some(msg.message_id), None).await; return; }
        "/flip" => { let _ = app.tg.send_html(chat_id, games::coin_flip(), Some(msg.message_id), None).await; return; }
        "/quiz" => { let (q, _) = games::random_quiz(); let _ = app.tg.send_html(chat_id, &q, Some(msg.message_id), None).await; return; }
        "/doz" => { let (_id, t, kb) = app.games.new_doz(uid); let _ = app.tg.send_html(chat_id, &t, Some(msg.message_id), Some(kb)).await; return; }
        "/dice" => {
            let left = app.games.dice_cooldown_left(uid, 8.0);
            if left > 0 {
                let _ = app.tg.send_html(chat_id, &format!("⏳ لطفاً {} ثانیه صبر کنید.", left), Some(msg.message_id), None).await;
                return;
            }
            let _ = app.tg.call("sendDice", &json!({"chat_id": chat_id, "reply_parameters": {"message_id": msg.message_id, "allow_sending_without_reply": true}})).await;
            return;
        }
        "/tools" | "/forged" | "/mytools" => {
            let sub = parts.get(1).map(|s| s.to_lowercase()).unwrap_or_default();
            let target = parts.get(2).copied().unwrap_or("");
            if matches!(sub.as_str(), "del" | "delete" | "rm") && !target.is_empty() {
                let txt = match ai::delete_forged_tool_checked(&app.store, target, uid, is_bot_admin) {
                    Ok(true) => format!("🗑 ابزار <code>forged_{}</code> حذف شد.", html_escape(target.trim_start_matches("forged_"))),
                    Ok(false) => "❌ ابزاری با این نام پیدا نشد.".to_string(),
                    Err(e) => html_escape(&e),
                };
                let _ = app.tg.send_html(chat_id, &txt, Some(msg.message_id), None).await;
                return;
            }
            let (txt, kb) = ai::build_forged_tools_panel(&app.store, uid, is_bot_admin);
            let _ = app.tg.send_html(chat_id, &txt, Some(msg.message_id), kb).await;
            return;
        }
        "/addtool" | "/addfeature" | "/addcap" => {
            if args.trim().is_empty() {
                let _ = app
                    .tg
                    .send_html(
                        chat_id,
                        "🛠 <b>افزودن قابلیت جدید و ایمن به ایجنت (v9.2.0)</b>\n\n\
                         شرح قابلیتی که می‌خواهید به ایجنت اضافه شود را بنویسید (یا مستقیم در چت بگویید «به خودت قابلیت ... اضافه کن»).\n\
                         نمونه:\n<code>/addtool محاسبه شاخص BMI و وضعیت وزن با قد و وزن</code>\n\n\
                         🛡 <i>تمام درخواست‌ها پیش از ساخت توسط ممیزی امنیتی لایه صفر بررسی می‌شوند و در سندباکس ایزوله تست می‌گردند.</i>",
                        Some(msg.message_id),
                        None,
                    )
                    .await;
                return;
            }
            if let Err((risk_cat, reason)) = ai::audit_capability_safety("", &args, "", &args) {
                let _ = app
                    .tg
                    .send_html(
                        chat_id,
                        &format!(
                            "🛡 <b>درخواست افزودن این قابلیت به دلایل امنیتی رد شد</b> (<code>{}</code>)\n\n{}",
                            html_escape(risk_cat),
                            html_escape(reason)
                        ),
                        Some(msg.message_id),
                        None,
                    )
                    .await;
                return;
            }
            let is_grp_adm = if is_private { false } else { app.tg.is_admin(chat_id, uid).await };
            let scope = if is_private { "pv" } else { "group" };
            let forge_prompt = format!(
                "کاربر درخواست افزودن یک قابلیت جدید به خودت داده است: «{}»\n\
                 ابتدا ایمن بودن آن را بررسی کن؛ چون از ممیزی اولیه عبور کرده، با ابزار forge_tool یک ابزار پایتون دقیق، کاربردی و ایمن با نام انگلیسی مناسب، title_fa، description، triggers (کلیدواژه‌های فارسی و انگلیسی) و کد کامل def run(args, ctx): بساز، با یک ورودی نمونه تست کن، ذخیره کن و نتیجه را کوتاه و شفاف به فارسی گزارش بده.",
                args.trim()
            );
            match ai::core_run_agent_live(
                &app.tg.http,
                &app.cfg,
                &app.store,
                Some(&app.tg),
                Some(msg.message_id),
                uid,
                scope,
                chat_id,
                &forge_prompt,
                !is_private,
                is_bot_admin,
                is_grp_adm,
            )
            .await
            {
                ai::AgentTurnOutcome::Reply(ans) => {
                    send_ai_html_parts(app, chat_id, &ans, Some(msg.message_id), Some(EFFECT_FIRE)).await;
                }
                ai::AgentTurnOutcome::Clarified | ai::AgentTurnOutcome::Cancelled => {}
            }
            return;
        }
        "/agent" | "/hermes" if !args.is_empty() => {
            let is_grp_adm = if is_private { false } else { app.tg.is_admin(chat_id, uid).await };
            let scope = if is_private { "pv" } else { "group" };
            let reply_ctx = extract_ephemeral_reply_context(&msg);
            match ai::core_run_agent_live_with_reply(
                &app.tg.http,
                &app.cfg,
                &app.store,
                Some(&app.tg),
                Some(msg.message_id),
                uid,
                scope,
                chat_id,
                &args,
                !is_private,
                is_bot_admin,
                is_grp_adm,
                reply_ctx.as_deref(),
            )
            .await
            {
                ai::AgentTurnOutcome::Reply(ans) => {
                    send_ai_html_parts(app, chat_id, &ans, Some(msg.message_id), Some(EFFECT_FIRE)).await;
                }
                ai::AgentTurnOutcome::Clarified | ai::AgentTurnOutcome::Cancelled => {}
            }
            return;
        }
        "/img" | "/draw" if !args.is_empty() => {
            app.tg.send_action(chat_id, "upload_photo").await;
            match agy_image::generate_image_bytes(&app.tg.http, &app.cfg, &app.store, &args, "1:1", None).await {
                Ok((bytes, _)) => {
                    let tmp = app.cfg.tmp_dir().join(format!("img_{}.png", uuid::Uuid::new_v4()));
                    let _ = std::fs::create_dir_all(app.cfg.tmp_dir());
                    if tokio::fs::write(&tmp, &bytes).await.is_ok() {
                        let _ = app
                            .tg
                            .send_file(
                                chat_id,
                                "sendPhoto",
                                "photo",
                                &tmp,
                                "image.png",
                                &format!("🎨 <b>{}</b>", html_escape(&truncate_str(args.trim(), 200))),
                                Some(msg.message_id),
                                None,
                            )
                            .await;
                        let _ = tokio::fs::remove_file(&tmp).await;
                    }
                }
                Err(e) => {
                    let _ = app.tg.send_html(chat_id, &format!("⚠️ {}", html_escape(&security::scrub_secrets_text(&e))), Some(msg.message_id), None).await;
                }
            }
            return;
        }
        "/vid" | "/video" if !args.is_empty() => {
            app.tg.send_action(chat_id, "upload_video").await;
            let dur = app.store.get_cfg("muse_video_duration", "6").parse::<i64>().unwrap_or(6);
            match muse_media::generate_video_muse(&app.tg.http, &app.cfg, &app.store, &args, dur, "16:9", None, None).await {
                Ok(bytes) => {
                    let tmp = app.cfg.tmp_dir().join(format!("vid_{}.mp4", uuid::Uuid::new_v4()));
                    let _ = std::fs::create_dir_all(app.cfg.tmp_dir());
                    if tokio::fs::write(&tmp, &bytes).await.is_ok() {
                        let _ = app
                            .tg
                            .send_file(
                                chat_id,
                                "sendVideo",
                                "video",
                                &tmp,
                                "video.mp4",
                                &format!("🎬 <b>{}</b>", html_escape(&truncate_str(args.trim(), 200))),
                                Some(msg.message_id),
                                None,
                            )
                            .await;
                        let _ = tokio::fs::remove_file(&tmp).await;
                    }
                }
                Err(e) => {
                    let _ = app.tg.send_html(chat_id, &format!("⚠️ {}", html_escape(&security::scrub_secrets_text(&e))), Some(msg.message_id), None).await;
                }
            }
            return;
        }
        "/persona" | "/tone" => {
            if !args.is_empty() {
                if let Some(norm) = ai::normalize_persona(&args) {
                    app.store.set_user_persona(uid, norm);
                    let ps = ai::persona_spec(norm);
                    let _ = app.tg.send_html(chat_id, &format!("🎭 شخصیت دستیار برای شما روی <b>{}</b> تنظیم شد.", ps.title), Some(msg.message_id), Some(ai::build_persona_kb(norm))).await;
                    return;
                }
            }
            let cur = app.store.get_user_persona(uid);
            let ps = ai::persona_spec(&cur);
            let _ = app.tg.send_html(
                chat_id,
                &format!("🎭 <b>شخصیت و لحن دستیار هوشمند (نسل ۴.۲)</b>\n\nحالت فعلی شما: <b>{}</b>\n<i>{}</i>\n\nیکی از حالت‌های زیر را انتخاب کنید:", ps.title, html_escape(ps.guide)),
                Some(msg.message_id),
                Some(ai::build_persona_kb(&cur)),
            ).await;
            return;
        }
        "/memory" | "/mem" => {
            let sub = parts.get(1).map(|s| s.to_lowercase()).unwrap_or_else(|| "list".to_string());
            let rest = if parts.len() > 2 { parts[2..].join(" ") } else { String::new() };
            let txt = match sub.as_str() {
                "add" | "save" | "افزودن" => ai::run_user_memory_action(&app.store, uid, "add", &rest, 0),
                "del" | "delete" | "rm" | "حذف" => {
                    let idx = innovations::parse_num_fa(&rest).unwrap_or(0.0).max(0.0) as usize;
                    ai::run_user_memory_action(&app.store, uid, "delete", "", idx)
                }
                "clear" | "wipe" | "پاکسازی" => ai::run_user_memory_action(&app.store, uid, "clear", "", 0),
                "list" | "ls" | "show" => ai::run_user_memory_action(&app.store, uid, "list", "", 0),
                _ => ai::run_user_memory_action(&app.store, uid, "add", &args, 0),
            };
            let kb = vec![vec![
                InlineBtn::cb("🧹 پاکسازی حافظه من", "c3m:clear"),
                InlineBtn::cb("🎭 تغییر شخصیت", "c3m:persona"),
            ]];
            let _ = app.tg.send_html(chat_id, &html_escape(&txt), Some(msg.message_id), Some(kb)).await;
            return;
        }
        "/deep" | "/research" => {
            let topic = if !args.is_empty() {
                args.clone()
            } else {
                msg.reply_to_message.as_ref().map(|r| r.body().trim().to_string()).unwrap_or_default()
            };
            if topic.is_empty() {
                let _ = app.tg.send_html(chat_id, "🔬 <b>تحقیق عمیق چندمنبعی</b>\n\nنمونه:\n<code>/deep مقایسه قیمت و مشخصات آیفون ۱۶ و گلکسی S25</code>", Some(msg.message_id), None).await;
                return;
            }
            app.tg.send_action(chat_id, "typing").await;
            let ans = ai::run_deep_research(&app.tg.http, &app.cfg, &app.store, &topic).await;
            send_ai_html_parts(app, chat_id, &ans, Some(msg.message_id), None).await;
            return;
        }
        "/tldr" | "/summary" => {
            let src_txt = if !args.is_empty() {
                args.clone()
            } else {
                msg.reply_to_message.as_ref().map(|r| r.body().trim().to_string()).unwrap_or_default()
            };
            if src_txt.is_empty() {
                let _ = app.tg.send_html(chat_id, "⚡ <b>خلاصه‌ساز فوری (TL;DR)</b>\n\nروی یک پیام طولانی ریپلای کنید و <code>/tldr</code> بزنید، یا لینک بدهید:\n<code>/tldr https://example.com/article</code>", Some(msg.message_id), None).await;
                return;
            }
            app.tg.send_action(chat_id, "typing").await;
            let ans = ai::run_tldr_summarize(&app.tg.http, &app.cfg, &app.store, &src_txt, is_bot_admin).await;
            send_ai_html_parts(app, chat_id, &ans, Some(msg.message_id), None).await;
            return;
        }
        "/routine" | "/macro" => {
            let sub = parts.get(1).map(|s| s.to_lowercase()).unwrap_or_default();
            let rest = if parts.len() > 2 { parts[2..].join(" ") } else { String::new() };
            if sub == "save" {
                if let Some((rn, rp)) = rest.split_once('|') {
                    if app.store.save_user_routine(uid, rn.trim(), rp.trim()) {
                        let _ = app.tg.send_html(chat_id, &format!("✅ روتین شخصی <b>{}</b> ذخیره شد.\nاجرا: <code>/routine run {}</code>", html_escape(rn.trim()), html_escape(rn.trim())), Some(msg.message_id), Some(ai::build_routine_kb(&app.store, uid))).await;
                        return;
                    }
                }
                let _ = app.tg.send_html(chat_id, "⚠️ نمونه: <code>/routine save ورزش | برنامه تمرین ۱۵ دقیقه‌ای صبح بده</code>", Some(msg.message_id), None).await;
                return;
            }
            if sub == "del" && !rest.is_empty() {
                let ok = app.store.delete_user_routine(uid, &rest);
                let _ = app.tg.send_html(chat_id, if ok { "🗑 روتین حذف شد." } else { "⚠️ روتینی با این نام پیدا نشد." }, Some(msg.message_id), None).await;
                return;
            }
            if sub == "run" && !rest.is_empty() {
                app.tg.send_action(chat_id, "typing").await;
                let txt = ai::run_smart_routine(&app.tg.http, &app.cfg, &app.store, uid, &rest).await;
                let _ = app.tg.send_html(chat_id, &txt, Some(msg.message_id), Some(ai::build_routine_kb(&app.store, uid))).await;
                return;
            }
            if matches!(sub.as_str(), "morning" | "market" | "focus") {
                app.tg.send_action(chat_id, "typing").await;
                let txt = ai::run_smart_routine(&app.tg.http, &app.cfg, &app.store, uid, &sub).await;
                let _ = app.tg.send_html(chat_id, &txt, Some(msg.message_id), Some(ai::build_routine_kb(&app.store, uid))).await;
                return;
            }
            let _ = app.tg.send_html(
                chat_id,
                "⚡ <b>روتین‌های هوشمند یک‌کلیکی (v9.2.0)</b>\n\nیکی را انتخاب کنید یا روتین شخصی بسازید:\n• <code>/routine save نام | دستور دلخواه</code>\n• <code>/routine run نام</code> · <code>/routine del نام</code>",
                Some(msg.message_id),
                Some(ai::build_routine_kb(&app.store, uid)),
            ).await;
            return;
        }
        "/corestat" if is_bot_admin => {
            let _ = app.tg.send_html(chat_id, &html_escape(&app.store.core_stats_text()), Some(msg.message_id), None).await;
            return;
        }
        "/corehealth" if is_bot_admin => {
            if args.eq_ignore_ascii_case("reset") {
                ai::core_health_reset();
                let _ = app.tg.send_html(chat_id, "✅ کش خواندنی، مدار محافظ و Cooldown مدل‌ها و موتور تصمیم‌گیری ریست شد.", Some(msg.message_id), None).await;
            } else {
                let _ = app.tg.send_html(chat_id, &ai::core_health_report_text(&app.store), Some(msg.message_id), None).await;
            }
            return;
        }
        "/coredecide" if is_bot_admin => {
            let arg_trim = args.trim();
            if arg_trim.eq_ignore_ascii_case("on") {
                app.store.set_cfg("core_decision_enabled", "on");
                let _ = app
                    .tg
                    .send_html(
                        chat_id,
                        "✅ موتور تصمیم‌گیری هسته <b>روشن</b> شد (<code>core_decision_enabled = on</code>).",
                        Some(msg.message_id),
                        None,
                    )
                    .await;
                return;
            }
            if arg_trim.eq_ignore_ascii_case("off") {
                app.store.set_cfg("core_decision_enabled", "off");
                let _ = app
                    .tg
                    .send_html(
                        chat_id,
                        "⏸ موتور تصمیم‌گیری هسته <b>خاموش</b> شد (<code>core_decision_enabled = off</code>).",
                        Some(msg.message_id),
                        None,
                    )
                    .await;
                return;
            }
            let sample_q = if arg_trim.is_empty() { "قیمت دلار چنده؟" } else { arg_trim };
            let forged_list = app.store.list_forged_tools();
            if let Some(d) = ai::core_google_decide(&app.tg.http, &app.cfg, &app.store, sample_q, true, &forged_list).await {
                let top_r: String = d
                    .ranked_tools
                    .iter()
                    .take(4)
                    .map(|(nm, p)| format!("{} ({:.0}%)", nm, p * 100.0))
                    .collect::<Vec<_>>()
                    .join("، ");
                let (lcode, lerr) = ai::last_decision_error_info();
                let err_line = if lerr.is_empty() {
                    String::new()
                } else {
                    format!("\n• آخرین خطا ({}): <code>{}</code>", lcode, html_escape(&lerr))
                };
                let txt = format!(
                    "🧭 <b>تست زنده موتور تصمیم‌گیری (<code>{}</code>)</b>\n\
                     • منبع: <code>{}</code> | زمان: <b>{}ms</b>\n\
                     • ابزار منتخب: <code>{}</code> ({:.0}%)\n\
                     • کاندیداها: <code>{}</code>\n\
                     • نیاز به ابزار: <b>{:.0}%</b> | چندپیامی: <b>{:.0}%</b> | ابزارسازی: <b>{:.0}%</b> | ایمنی: <b>{:.0}%</b>{}",
                    html_escape(&d.model),
                    html_escape(&d.source),
                    d.latency_ms,
                    html_escape(&d.primary_tool),
                    d.primary_confidence * 100.0,
                    html_escape(if top_r.is_empty() { "-" } else { &top_r }),
                    d.needs_tool * 100.0,
                    d.needs_multi_message * 100.0,
                    d.needs_forge * 100.0,
                    d.capability_safe * 100.0,
                    err_line
                );
                let _ = app.tg.send_html(chat_id, &txt, Some(msg.message_id), None).await;
            } else {
                let _ = app
                    .tg
                    .send_html(
                        chat_id,
                        "⏸ موتور تصمیم‌گیری خاموش است (<code>core_decision_enabled = off</code>).\nبرای فعال‌سازی: <code>/coredecide on</code>",
                        Some(msg.message_id),
                        None,
                    )
                    .await;
            }
            return;
        }
        "/b2premium" if is_bot_admin => {
            let txt = premium::build_b2premium_dashboard(app.cfg.is_bot2, &app.store);
            let eff = if app.cfg.is_bot2 && is_private { Some(EFFECT_PARTY) } else { None };
            let _ = app.tg.send_html_full(chat_id, &txt, Some(msg.message_id), None, eff, true).await;
            return;
        }
        "/bot2" if is_bot_admin => {
            match args.trim().to_ascii_lowercase().as_str() {
                "on" | "start" => {
                    app.store.set_cfg("bot2_autostart", "on");
                    let _ = app.tg.send_html(chat_id, "🟢 اجرای خودکار ربات دوم فعال شد.", Some(msg.message_id), None).await;
                }
                "off" | "stop" => {
                    app.store.set_cfg("bot2_autostart", "off");
                    let _ = app.tg.send_html(chat_id, "⏸ اجرای خودکار ربات دوم متوقف شد.", Some(msg.message_id), None).await;
                }
                "restart" => {
                    app.store.set_cfg("bot2_autostart", "off");
                    app.store.set_cfg("bot2_autostart", "on");
                    let _ = app.tg.send_html(chat_id, "🔄 درخواست راه‌اندازی مجدد ربات دوم ثبت شد.", Some(msg.message_id), None).await;
                }
                _ => {
                    let st = app.store.get_cfg("bot2_autostart", "off");
                    let _ = app.tg.send_html(chat_id, &format!("🤖 وضعیت ربات دوم: <b>{}</b>\nدستورات: <code>/bot2 status|on|off|restart</code>", html_escape(&st)), Some(msg.message_id), None).await;
                }
            }
            return;
        }
        "/sysinfo" if is_bot_admin => {
            let txt = admin::build_sysinfo_text(&app.cfg, &app.store);
            let _ = app.tg.send_html(chat_id, &txt, Some(msg.message_id), None).await;
            return;
        }
        "/ping" => {
            let _ = app.tg.send_html(chat_id, "🏓 Pong! (Rust v10.0.0)", Some(msg.message_id), None).await;
            return;
        }
        "/id" | "/info" | "/whois" => {
            let target = msg.reply_to_message.as_ref().and_then(|r| r.from.as_ref()).unwrap_or_else(|| msg.from.as_ref().unwrap());
            let title = if !is_private {
                app.store.get_group_title(chat_id, target.id).unwrap_or_default()
            } else {
                String::new()
            };
            let txt = format!(
                "🪪 <b>شناسه کاربر</b>\n• ID: <code>{}</code>\n• نام: <b>{}</b>\n• یوزرنیم: @{}\n• چت: <code>{}</code>{}",
                target.id,
                html_escape(&target.first_name),
                html_escape(target.username.as_deref().unwrap_or("-")),
                chat_id,
                if title.is_empty() { String::new() } else { format!("\n• لقب: <b>{}</b>", html_escape(&title)) }
            );
            let _ = app.tg.send_html(chat_id, &txt, Some(msg.message_id), None).await;
            return;
        }
        "/dbs" if is_bot_admin => {
            let txt = app.cloud.cluster_status_text().await;
            let _ = app.tg.send_html(chat_id, &txt, Some(msg.message_id), None).await;
            return;
        }
        "/sync" | "/syncdb" if is_bot_admin => {
            let (u, c) = app.cloud.sync_local_to_neon(&app.store).await;
            let _ = app.tg.send_html(chat_id, &format!("✅ همگام‌سازی انجام شد: {} کاربر | {} کلید تنظیمات.", u, c), Some(msg.message_id), None).await;
            return;
        }
        "/syncd1" if is_bot_admin => {
            let txt = match app.cloud.d1bk_backup(&app.store).await {
                Ok(n) => format!("☁️ بکاپ D1 انجام شد ({} ردیف).", n),
                Err(e) => format!("⚠️ خطا: <code>{}</code>", html_escape(&security::scrub_secrets_text(&e.to_string()))),
            };
            let _ = app.tg.send_html(chat_id, &txt, Some(msg.message_id), None).await;
            return;
        }
        "/getfile" if uid == app.cfg.owner_id && !args.is_empty() => {
            match security::resolve_safe_server_path(args.trim(), std::slice::from_ref(&app.cfg.server_storage_dir)) {
                Ok(p) if p.is_file() => {
                    let fname = p.file_name().and_then(|n| n.to_str()).unwrap_or("file.bin");
                    let _ = app.tg.send_file(chat_id, "sendDocument", "document", &p, fname, "", Some(msg.message_id), None).await;
                }
                _ => {
                    let _ = app.tg.send_html(chat_id, "⚠️ فایل مجاز یا موجود نیست.", Some(msg.message_id), None).await;
                }
            }
            return;
        }
        "/cat" if uid == app.cfg.owner_id && !args.is_empty() => {
            match security::resolve_safe_server_path(args.trim(), std::slice::from_ref(&app.cfg.server_storage_dir)) {
                Ok(p) if p.is_file() => {
                    let raw = std::fs::read_to_string(&p).unwrap_or_default();
                    let safe: String = security::scrub_secrets_text(&raw).chars().take(3400).collect();
                    let _ = app.tg.send_html(chat_id, &format!("<pre>{}</pre>", html_escape(&safe)), Some(msg.message_id), None).await;
                }
                _ => {
                    let _ = app.tg.send_html(chat_id, "⚠️ فایل مجاز یا موجود نیست.", Some(msg.message_id), None).await;
                }
            }
            return;
        }
        "/bugs" | "/coreopts" | "/corereport" if is_bot_admin => {
            let txt = ai::core_health_report_text(&app.store);
            let _ = app.tg.send_html(chat_id, &txt, Some(msg.message_id), None).await;
            return;
        }
        "/setvip" if is_bot_admin => {
            if let Ok(tuid) = args.trim().parse::<i64>() {
                app.store.set_vip_override(tuid, true, -1, -1);
                let _ = app.tg.send_html(chat_id, &format!("⭐️ کاربر <code>{}</code> ویژه (VIP) شد.", tuid), Some(msg.message_id), None).await;
            }
            return;
        }
        "/delvip" if is_bot_admin => {
            if let Ok(tuid) = args.trim().parse::<i64>() {
                app.store.set_vip_override(tuid, false, -1, -1);
                let _ = app.tg.send_html(chat_id, &format!("✅ وضعیت VIP کاربر <code>{}</code> برداشته شد.", tuid), Some(msg.message_id), None).await;
            }
            return;
        }
        "/resetquota" if is_bot_admin => {
            if let Ok(tuid) = args.trim().parse::<i64>() {
                app.store.reset_user_daily_quota(tuid);
                let _ = app.tg.send_html(chat_id, &format!("🔄 سهمیه روزانه کاربر <code>{}</code> صفر شد.", tuid), Some(msg.message_id), None).await;
            }
            return;
        }
        "/addscore" | "/remscore" if is_bot_admin => {
            let mut sp = args.split_whitespace();
            if let (Some(u_s), Some(d_s)) = (sp.next(), sp.next()) {
                if let (Ok(tuid), Ok(delta)) = (u_s.parse::<i64>(), d_s.parse::<i64>()) {
                    let signed = if cmd == "/remscore" { -delta.abs() } else { delta };
                    let ns = app.store.add_score(tuid, signed);
                    let _ = app.tg.send_html(chat_id, &format!("✅ امتیاز جدید کاربر <code>{}</code>: <b>{}</b>", tuid, ns), Some(msg.message_id), None).await;
                }
            }
            return;
        }
        "/broadcast" | "/broadcast_groups" if is_bot_admin && !args.is_empty() => {
            let groups_only = cmd == "/broadcast_groups";
            let (ok, fail) = admin::broadcast_to_users(&app.tg, &app.store, &args, groups_only).await;
            let _ = app.tg.send_html(chat_id, &format!("📣 ارسال همگانی پایان یافت: ✅ {} | ⚠️ {}", ok, fail), Some(msg.message_id), None).await;
            return;
        }
        "/reply" if is_bot_admin => {
            if let Some((u_s, txt)) = args.split_once(' ') {
                if let Ok(tuid) = u_s.trim().parse::<i64>() {
                    let _ = app.tg.send_html(tuid, &html_escape(txt.trim()), None, None).await;
                    let _ = app.tg.send_html(chat_id, "✅ پیام ارسال شد.", Some(msg.message_id), None).await;
                }
            }
            return;
        }
        "/user" if is_bot_admin => {
            let q = args.trim();
            if let Some(tuid) = q.parse::<i64>().ok().or_else(|| app.store.lookup_uid_by_username(q)) {
                let txt = match app.store.get_user(tuid) {
                    Some(u) => format!("👤 <code>{}</code> @{}\nامتیاز: <b>{}</b> | VIP: <b>{}</b> | مسدود: <b>{}</b>", u.id, html_escape(&u.username), u.score, if app.store.is_vip(u.id) { "بله" } else { "خیر" }, if app.store.is_banned(u.id, app.cfg.owner_id) { "بله" } else { "خیر" }),
                    None => "کاربر یافت نشد.".to_string(),
                };
                let _ = app.tg.send_html(chat_id, &txt, Some(msg.message_id), None).await;
            }
            return;
        }
        "/resetuser" if is_bot_admin => {
            if let Ok(tuid) = args.trim().parse::<i64>() {
                let ok = app.store.reset_user_data(tuid, app.cfg.owner_id);
                let _ = app.tg.send_html(chat_id, if ok { "✅ اطلاعات کاربر ریست شد." } else { "⛔ غیرمجاز." }, Some(msg.message_id), None).await;
            }
            return;
        }
        "/purgeuser" if is_bot_admin => {
            if let Ok(tuid) = args.trim().parse::<i64>() {
                let ok = app.store.ban_and_purge_user(tuid, app.cfg.owner_id);
                let _ = app.tg.send_html(chat_id, if ok { "🚫 کاربر مسدود و پاکسازی شد." } else { "⛔ غیرمجاز." }, Some(msg.message_id), None).await;
            }
            return;
        }
        "/setglobal" if is_bot_admin && !args.is_empty() => {
            app.store.set_cfg("ai_global_rules", args.trim());
            let _ = app.tg.send_html(chat_id, "✅ قانون سراسری هوش مصنوعی ذخیره شد.", Some(msg.message_id), None).await;
            return;
        }
        "/clearglobal" if is_bot_admin => {
            app.store.clear_cfg_with_sentinel("ai_global_rules");
            let _ = app.tg.send_html(chat_id, "🗑 قانون سراسری هوش مصنوعی پاک شد.", Some(msg.message_id), None).await;
            return;
        }
        "/viewglobal" if is_bot_admin => {
            let r = app.store.get_cfg("ai_global_rules", "(تنظیم نشده)");
            let _ = app.tg.send_html(chat_id, &format!("📜 <b>قانون سراسری AI:</b>\n{}", html_escape(&r)), Some(msg.message_id), None).await;
            return;
        }
        "/pemoji" if is_bot_admin => {
            if !app.cfg.is_bot2 {
                let _ = app.tg.send_html(chat_id, "👑 ایموجی‌های پریمیوم و پک‌های ایرانی ویژه ربات دوم (@Amirtools_app) است.", Some(msg.message_id), None).await;
                return;
            }
            let sub = parts.get(1).map(|s| s.to_ascii_lowercase()).unwrap_or_default();
            let arg2 = parts.get(2).map(|s| s.trim()).unwrap_or("");
            let reply_txt = match sub.as_str() {
                "on" => {
                    app.store.set_cfg("bot2_premium_off", "0");
                    premium::pe_set_off(false);
                    let n = premium::pe_load_all(&app.tg, &app.store).await;
                    format!("✅ ایموجی‌های پریمیوم و ایرانی فعال شد ({} ایموجی بارگذاری شد).", n)
                }
                "off" => {
                    app.store.set_cfg("bot2_premium_off", "1");
                    premium::pe_set_off(true);
                    "⏸ تزیین خودکار ایموجی‌های پریمیوم خاموش شد.".to_string()
                }
                "reload" => {
                    let n = premium::pe_load_all(&app.tg, &app.store).await;
                    format!("🔄 پک‌های ایموجی پریمیوم و ایرانی بازخوانی شد: <b>{}</b> ایموجی فعال.", n)
                }
                "iran" => {
                    let turn_on = !matches!(arg2.to_ascii_lowercase().as_str(), "off" | "0" | "no" | "خاموش");
                    app.store.set_cfg("bot2_pemoji_iran", if turn_on { "1" } else { "0" });
                    let n = premium::pe_load_all(&app.tg, &app.store).await;
                    format!(
                        "🇮🇷 پک‌های ایموجی پریمیوم ایرانی <b>{}</b> شد (کل ایموجی‌های فعال: <b>{}</b>).",
                        if turn_on { "روشن ✅" } else { "خاموش ⏸" },
                        n
                    )
                }
                "packs" => premium::format_packs_catalog(&app.store),
                "style" if !arg2.is_empty() => {
                    app.store.set_cfg("bot2_pemoji_primary", arg2);
                    let n = premium::pe_load_all(&app.tg, &app.store).await;
                    format!("⭐ سبک اصلی ایموجی به <code>{}</code> تغییر کرد ({} ایموجی فعال).", html_escape(arg2), n)
                }
                "pack" if !arg2.is_empty() => {
                    let cur = app.store.get_cfg("bot2_pemoji_packs", "");
                    let mut list: Vec<String> = cur.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                    if !list.iter().any(|x| x == arg2) {
                        list.push(arg2.to_string());
                        app.store.set_cfg("bot2_pemoji_packs", &list.join(","));
                    }
                    let n = premium::pe_load_all(&app.tg, &app.store).await;
                    format!("📦 پک <code>{}</code> اضافه و بارگذاری شد (کل: <b>{}</b> ایموجی).", html_escape(arg2), n)
                }
                "find" if !arg2.is_empty() => {
                    let vars = premium::pe_find_variants(arg2);
                    if vars.is_empty() {
                        format!("🔎 نسخه‌ای برای {} در پک‌های بارگذاری‌شده پیدا نشد.", html_escape(arg2))
                    } else {
                        let lines: Vec<String> = vars
                            .iter()
                            .take(10)
                            .map(|(pk, cid)| format!("• <tg-emoji emoji-id=\"{}\">{}</tg-emoji> — <code>{}</code> (<code>{}</code>)", cid, html_escape(arg2), html_escape(pk), cid))
                            .collect();
                        format!("🎨 <b>نسخه‌های پریمیوم برای {}</b>:\n\n{}", html_escape(arg2), lines.join("\n"))
                    }
                }
                "clear" => {
                    app.store.set_cfg("bot2_pemoji_map", "{}");
                    let n = premium::pe_load_all(&app.tg, &app.store).await;
                    format!("🧹 جایگزینی‌های دستی ایموجی پاک شد ({} ایموجی از پک‌ها فعال).", n)
                }
                "set" if !arg2.is_empty() => {
                    let arg3 = parts.get(3).map(|s| s.trim()).unwrap_or("");
                    if !arg3.is_empty() && premium::pe_apply_single_override(&app.store, arg2, arg3) {
                        format!(
                            "✅ ایموجی {} به <tg-emoji emoji-id=\"{}\">{}</tg-emoji> (<code>{}</code>) متصل شد.",
                            html_escape(arg2),
                            html_escape(arg3),
                            html_escape(arg2),
                            html_escape(arg3)
                        )
                    } else {
                        "⚠️ نمونه: <code>/pemoji set 🔥 5310000000001</code>".to_string()
                    }
                }
                _ => premium::build_b2premium_dashboard(app.cfg.is_bot2, &app.store),
            };
            let _ = app.tg.send_html(chat_id, &reply_txt, Some(msg.message_id), None).await;
            return;
        }
        "/date" => {
            let _ = app.tg.send_html(chat_id, &format!("📅 <b>تاریخ و ساعت ایران:</b>\n<code>{}</code>", innovations::now_jalali_str()), Some(msg.message_id), None).await;
            return;
        }
        "/remind" => {
            if let Some(mins) = parts.get(1).and_then(|s| innovations::parse_num_fa(s)).filter(|v| *v > 0.0 && *v <= 43200.0) {
                let note = if parts.len() > 2 { parts[2..].join(" ") } else { "یادآور".to_string() };
                app.store.add_reminder(uid, chat_id, &note, now_secs() + mins * 60.0);
                let _ = app.tg.send_html(chat_id, &format!("⏰ یادآور برای <b>{} دقیقه</b> دیگر ثبت شد.", mins as i64), Some(msg.message_id), None).await;
            } else {
                let _ = app.tg.send_html(chat_id, "نمونه: <code>/remind 30 چک کردن گزارش</code>", Some(msg.message_id), None).await;
            }
            return;
        }
        "/feedback" if !args.is_empty() => {
            app.store.add_feedback(uid, uname, &args);
            let _ = app.tg.send_html_full(chat_id, "✅ نظر شما ثبت شد.", Some(msg.message_id), None, Some(EFFECT_HEART), true).await;
            let _ = app.tg.send_html(app.cfg.owner_id, &format!("📩 <b>نظر جدید</b> از <code>{}</code>:\n{}", uid, html_escape(&args)), None, None).await;
            return;
        }
        _ => {
            if cmd.starts_with('/')
                && router_cmd::handle_extended_command(
                    &app.tg,
                    &app.cfg,
                    &app.store,
                    &app.cloud,
                    &app.games,
                    &msg,
                    &cmd,
                    &args,
                    uid,
                    chat_id,
                    uname,
                    is_bot_admin,
                )
                .await
            {
                return;
            }
        }
    }

    // 6. «قیمت <ارز>» / Persian market shortcuts
    if let Some(sym) = market::parse_price_trigger(&body) {
        market::send_coin_card(&app.tg, chat_id, sym, Some(msg.message_id), &app.cfg.bot_username).await;
        return;
    }
    if matches!(low.as_str(), "حباب طلا" | "اختلاف دلار") {
        let snap = market::fetch_market_snapshot(&app.tg.http).await;
        let _ = app.tg.send_html(chat_id, &market::format_spread_bubble_html(&snap), Some(msg.message_id), None).await;
        return;
    }
    if low == "خلاصه امروز" {
        let txt = innovations::build_daily_digest(&app.tg.http, &app.store, uid).await;
        let _ = app.tg.send_html(chat_id, &txt, Some(msg.message_id), None).await;
        return;
    }

    // 7. Auto-detect YouTube / Instagram / TikTok link in PV
    if is_private {
        if let Some(url) = web_tools::detect_media_url(&body) {
            app.tg.send_action(chat_id, "upload_video").await;
            let res = web_tools::download_media_ytdlp(&app.tg, &app.cfg, chat_id, &url, false, is_bot_admin, Some(msg.message_id)).await;
            match res {
                Ok(()) => app.store.inc_download(uid),
                Err(e) => { let _ = app.tg.send_html(chat_id, &html_escape(&e.to_string()), Some(msg.message_id), None).await; }
            }
            return;
        }
    }

    // 8. Group addressing rule (Req A): reply/record ONLY when explicitly addressed to this bot
    if !is_private && !is_message_addressed_to_bot(&msg, &app.cfg.bot_username, app.cfg.bot_id) {
        return;
    }
    if body.is_empty() {
        return;
    }

    // 9. Multi-tier Agent Core v4.3 live reply (strictly isolated memory + ephemeral single-reply ctx + 9Router skills + media-only agy/muse tools)
    let is_grp_adm = if is_private { false } else { app.tg.is_admin(chat_id, uid).await };
    let scope = if is_private { "pv" } else { "group" };
    let reply_ctx = extract_ephemeral_reply_context(&msg);
    match ai::core_run_agent_live_with_reply(
        &app.tg.http,
        &app.cfg,
        &app.store,
        Some(&app.tg),
        Some(msg.message_id),
        uid,
        scope,
        chat_id,
        &body,
        !is_private,
        is_bot_admin,
        is_grp_adm,
        reply_ctx.as_deref(),
    )
    .await
    {
        ai::AgentTurnOutcome::Reply(reply) => {
            send_ai_html_parts(app, chat_id, &reply, Some(msg.message_id), None).await;
            app.tg.set_reaction_premium(chat_id, msg.message_id, "👌").await;
        }
        ai::AgentTurnOutcome::Clarified | ai::AgentTurnOutcome::Cancelled => {}
    }
}
