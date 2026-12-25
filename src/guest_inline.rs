//! Supercharged Guest Mode (`guest_message` + `answerGuestQuery`) and
//! Inline Mode (`@bot_username + text`) with LIVE AI editing via `inline_message_id`.
//!
//! Strictly honors:
//! - Req A: zero passive group memory pollution; replied-to message is passed solely as
//!   ephemeral `[پیام ریپلای‌شده از <نام>]` context.
//! - Zero secret leakage: every output is scrubbed before sending.
//! - Bot 2 Iranian Premium Emojis & `copy_text` + `?start=inl_<tok>` / `?start=gst_<tok>` continuation.

use crate::ai;
use crate::config::Config;
use crate::db::Store;
use crate::innovations;
use crate::market;
use crate::premium;
use crate::security;
use crate::tg::{html_escape, truncate_str, ChosenInlineResult, GuestMessage, InlineBtn, Keyboard, TgClient};
use crate::web_tools;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SESSION_TTL_SECS: f64 = 1800.0;
const SESSION_MAX_ITEMS: usize = 2000;

#[derive(Debug, Clone)]
pub struct GuestInlineSession {
    pub uid: i64,
    pub mode: String, // "ai" | "search" | "tr" | "rewrite" | "guest"
    pub query: String,
    pub last_answer: String,
    pub created_at: f64,
}

static SESSIONS: OnceLock<Mutex<HashMap<String, GuestInlineSession>>> = OnceLock::new();

fn sessions() -> &'static Mutex<HashMap<String, GuestInlineSession>> {
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn now_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn save_session(prefix: &str, uid: i64, mode: &str, query: &str, last_answer: &str) -> String {
    let hex = uuid::Uuid::new_v4().simple().to_string();
    let tok = format!("{}_{}", prefix, &hex[..8]);
    let now = now_f64();
    if let Ok(mut map) = sessions().lock() {
        if map.len() >= SESSION_MAX_ITEMS {
            map.retain(|_, v| now - v.created_at < SESSION_TTL_SECS);
            if map.len() >= SESSION_MAX_ITEMS {
                let oldest_key = map
                    .iter()
                    .min_by(|a, b| a.1.created_at.total_cmp(&b.1.created_at))
                    .map(|(k, _)| k.clone());
                if let Some(k) = oldest_key {
                    map.remove(&k);
                }
            }
        }
        map.insert(
            tok.clone(),
            GuestInlineSession {
                uid,
                mode: mode.to_string(),
                query: truncate_str(query, 2000),
                last_answer: truncate_str(last_answer, 3500),
                created_at: now,
            },
        );
    }
    tok
}

pub fn get_session(tok: &str) -> Option<GuestInlineSession> {
    let now = now_f64();
    let mut map = sessions().lock().ok()?;
    let rec = map.get(tok)?.clone();
    if now - rec.created_at > SESSION_TTL_SECS {
        map.remove(tok);
        return None;
    }
    Some(rec)
}

pub fn update_session_answer(tok: &str, answer: &str) {
    if let Ok(mut map) = sessions().lock() {
        if let Some(rec) = map.get_mut(tok) {
            rec.last_answer = truncate_str(answer, 3500);
        }
    }
}

/// Parses inline shortcut prefixes like `ai: ...`, `tr: ...`, `s: ...`, `img: ...`, `calc: ...`, `p: ...`.
pub fn parse_inline_prefix(raw: &str) -> (&'static str, String) {
    let t = raw.trim();
    let lower = t.to_ascii_lowercase();
    for (prefixes, mode) in [
        (&["ai:", "هوش:"][..], "ai"),
        (&["tr:", "ترجمه:"][..], "tr"),
        (&["s:", "search:", "جستجو:"][..], "search"),
        (&["rw:", "rewrite:", "بازنویسی:"][..], "rewrite"),
        (&["img:", "عکس:"][..], "img"),
        (&["calc:", "محاسبه:"][..], "calc"),
        (&["p:", "price:", "قیمت:"][..], "price"),
    ] {
        for pfx in prefixes {
            if lower.starts_with(pfx) {
                let rest = t[pfx.len()..].trim().to_string();
                return (mode, rest);
            }
        }
    }
    ("auto", t.to_string())
}

fn build_inline_action_kb(tok: &str, bot_username: &str, plain_copy: &str) -> Keyboard {
    let bu = bot_username.trim_start_matches('@');
    let mut row1 = vec![
        InlineBtn::cb("🔄 جدید", format!("inl_regen:{}", tok)),
        InlineBtn::cb("✂️ خلاصه‌تر", format!("inl_short:{}", tok)),
        InlineBtn::cb("📖 مفصل‌تر", format!("inl_more:{}", tok)),
    ];
    let copy_txt = truncate_str(plain_copy, 250);
    if !copy_txt.is_empty() {
        row1.push(InlineBtn::copy("📋 کپی", copy_txt));
    }
    vec![
        row1,
        vec![InlineBtn::url("🤖 ادامه در ربات", format!("https://t.me/{}?start={}", bu, tok))],
    ]
}

fn build_guest_kb(tok: &str, bot_username: &str, plain_copy: &str) -> Keyboard {
    let bu = bot_username.trim_start_matches('@');
    let mut row = Vec::new();
    let copy_txt = truncate_str(plain_copy, 250);
    if !copy_txt.is_empty() {
        row.push(InlineBtn::copy("📋 کپی", copy_txt));
    }
    row.push(InlineBtn::url("🤖 ادامه در ربات", format!("https://t.me/{}?start={}", bu, tok)));
    vec![row]
}

/// Fast sub-second local answer for price/calc/date/abjad/fal/weather inside Guest or Inline mode.
pub async fn try_fast_tool_answer(
    http: &reqwest::Client,
    text: &str,
) -> Option<String> {
    let q = text.trim();
    if q.is_empty() {
        return None;
    }
    let low = q.to_lowercase();
    if matches!(low.as_str(), "تاریخ" | "ساعت" | "امروز" | "date" | "time") {
        return Some(format!("📅 <b>تاریخ و ساعت ایران:</b>\n<code>{}</code>", innovations::now_jalali_str()));
    }
    if matches!(low.as_str(), "فال" | "فال حافظ" | "fal") {
        return Some(innovations::hafez_fal());
    }
    if let Some(rest) = low.strip_prefix("ابجد ").or_else(|| low.strip_prefix("abjad ")) {
        return Some(innovations::abjad_calc(rest.trim()));
    }
    if let Some(city) = low.strip_prefix("هوا ").or_else(|| low.strip_prefix("weather ")) {
        return Some(innovations::weather_report(http, city.trim()).await);
    }
    if let Ok(val) = innovations::eval_safe_math(q) {
        if q.chars().any(|c| "+-*/^()".contains(c)) {
            return Some(format!("🧮 <code>{}</code> = <b>{}</b>", html_escape(q), market::fmt_num(val)));
        }
    }
    if let Some(sym) = market::parse_price_trigger(q).or_else(|| market::parse_coin_alias(q)) {
        let snap = market::fetch_market_snapshot(http).await;
        let pu = if matches!(sym, "USD" | "USDT") { 1.0 } else { snap.coins_usd.get(sym).copied().unwrap_or(0.0) };
        let pi = match sym {
            "USD" => snap.usd_free_irt,
            "USDT" => snap.usdt_irt,
            "GOLD18" => snap.gold18_irt,
            _ => snap.coins_irt.get(sym).copied().unwrap_or(pu * snap.usdt_irt),
        };
        return Some(format!(
            "🪙 <b>{} ({})</b>\n💰 <code>{}</code> تومان\n💵 <code>${}</code>",
            html_escape(market::coin_persian_name(sym)),
            sym,
            market::fmt_num(pi),
            market::fmt_num(pu)
        ));
    }
    None
}

/// Build smart inline query results with instant tools + LIVE AI cards carrying `inline_message_id` keyboards.
pub fn build_smart_inline_results(
    cfg: &Config,
    store: &Store,
    uid: i64,
    raw_query: &str,
    snap: &market::MarketSnapshot,
) -> Vec<Value> {
    let bu = cfg.bot_username.trim_start_matches('@');
    let b_link = format!("<a href=\"https://t.me/{}\">@{}</a>", html_escape(bu), html_escape(bu));
    let (mode, q) = parse_inline_prefix(raw_query);
    let mut results = Vec::new();

    if !q.is_empty() {
        // 1. Live AI card (instant edit via chosen_inline_result OR fallback button inl_go:<tok>)
        let primary_mode = if matches!(mode, "ai" | "tr" | "search" | "rewrite") { mode } else { "ai" };
        let tok_ai = save_session("inl", uid, primary_mode, &q, "");
        let (title, desc) = match primary_mode {
            "tr" => (format!("🌐 ترجمه زنده: «{}»", truncate_str(&q, 32)), "ترجمه فوری فارسی ⇄ انگلیسی داخل همین چت"),
            "search" => (format!("🔎 جستجو و خلاصه وب: «{}»", truncate_str(&q, 30)), "جستجوی آنلاین و خلاصه‌سازی هوشمند در همین چت"),
            "rewrite" => (format!("✍️ بازنویسی حرفه‌ای: «{}»", truncate_str(&q, 30)), "اصلاح و بازنویسی روان متن در همین چت"),
            _ => (format!("🤖 پاسخ زنده هوش مصنوعی: «{}»", truncate_str(&q, 30)), "ارسال و تکمیل خودکار پاسخ AI داخل همین چت"),
        };
        let placeholder_kb = vec![vec![
            InlineBtn::cb("✨ دریافت پاسخ فوری", format!("inl_go:{}", tok_ai)),
            InlineBtn::url("🤖 باز کردن ربات", format!("https://t.me/{}?start={}", bu, tok_ai)),
        ]];
        results.push(json!({
            "type": "article",
            "id": format!("{}:{}", primary_mode, tok_ai),
            "title": title,
            "description": desc,
            "input_message_content": {
                "message_text": format!("⏳ <b>در حال پاسخ‌گویی به:</b>\n«{}»\n\n<i>اگر خودکار تکمیل نشد، روی دکمه زیر بزنید.</i>", html_escape(&truncate_str(&q, 350))),
                "parse_mode": "HTML"
            },
            "reply_markup": { "inline_keyboard": placeholder_kb }
        }));

        // Secondary live modes when in auto mode
        if mode == "auto" {
            let tok_s = save_session("inl", uid, "search", &q, "");
            results.push(json!({
                "type": "article",
                "id": format!("search:{}", tok_s),
                "title": format!("🔎 جستجوی وب + خلاصه: «{}»", truncate_str(&q, 30)),
                "description": "نتیجه زنده جستجوی وب و جمع‌بندی فارسی",
                "input_message_content": {
                    "message_text": format!("⏳ <b>در حال جستجو برای:</b> «{}»...", html_escape(&truncate_str(&q, 300))),
                    "parse_mode": "HTML"
                },
                "reply_markup": { "inline_keyboard": [[
                    { "text": "🔎 نمایش نتیجه", "callback_data": format!("inl_go:{}", tok_s) },
                    { "text": "🤖 ربات", "url": format!("https://t.me/{}?start={}", bu, tok_s) }
                ]] }
            }));
            let tok_tr = save_session("inl", uid, "tr", &q, "");
            results.push(json!({
                "type": "article",
                "id": format!("tr:{}", tok_tr),
                "title": format!("🌐 ترجمه هوشمند: «{}»", truncate_str(&q, 30)),
                "description": "ترجمه فارسی ⇄ انگلیسی در همین چت",
                "input_message_content": {
                    "message_text": format!("⏳ <b>در حال ترجمه:</b> «{}»...", html_escape(&truncate_str(&q, 300))),
                    "parse_mode": "HTML"
                },
                "reply_markup": { "inline_keyboard": [[
                    { "text": "🌐 نمایش ترجمه", "callback_data": format!("inl_go:{}", tok_tr) },
                    { "text": "🤖 ربات", "url": format!("https://t.me/{}?start={}", bu, tok_tr) }
                ]] }
            }));
        }

        // Math instant result
        if let Ok(val) = innovations::eval_safe_math(&q) {
            results.insert(
                0,
                json!({
                    "type": "article",
                    "id": "inline_math",
                    "title": format!("🧮 {} = {}", q, market::fmt_num(val)),
                    "description": "ارسال فوری نتیجه محاسبه",
                    "input_message_content": {
                        "message_text": format!("🧮 <code>{}</code> = <b>{}</b>\n\n⚡️ {}", html_escape(&q), market::fmt_num(val), b_link),
                        "parse_mode": "HTML"
                    }
                }),
            );
        }

        // Image generation handoff card (strictly media-only in bot PV)
        if mode == "img" || q.contains("عکس") || q.contains("تصویر") {
            results.push(json!({
                "type": "article",
                "id": "inline_img_handoff",
                "title": format!("🎨 ساخت تصویر: «{}»", truncate_str(&q, 32)),
                "description": "باز کردن ربات برای تولید تصویر با کیفیت",
                "input_message_content": {
                    "message_text": format!("🎨 <b>درخواست ساخت تصویر:</b>\n<code>{}</code>\n\n⚡️ {}", html_escape(&q), b_link),
                    "parse_mode": "HTML"
                },
                "reply_markup": { "inline_keyboard": [[
                    { "text": "🎨 ساخت تصویر در ربات", "url": format!("https://t.me/{}?start=img", bu) }
                ]] }
            }));
        }
    }

    // Price cards
    if let Some(sym) = market::parse_coin_alias(&q).or_else(|| market::parse_price_trigger(&q)) {
        let pu = if matches!(sym, "USD" | "USDT") { 1.0 } else { snap.coins_usd.get(sym).copied().unwrap_or(0.0) };
        let pi = match sym {
            "USD" => snap.usd_free_irt,
            "USDT" => snap.usdt_irt,
            "GOLD18" => snap.gold18_irt,
            _ => snap.coins_irt.get(sym).copied().unwrap_or(pu * snap.usdt_irt),
        };
        results.insert(
            0,
            json!({
                "type": "article",
                "id": format!("coin_{}", sym),
                "title": format!("💵 {}: {} تومان", market::coin_persian_name(sym), market::fmt_num(pi)),
                "description": format!("${} USD | نرخ لحظه‌ای", market::fmt_num(pu)),
                "input_message_content": {
                    "message_text": format!(
                        "🪙 <b>نرخ لحظه‌ای {} ({}):</b>\n💸 <code>{}</code> تومان\n💵 <code>${}</code> USD\n\n⚡️ {}",
                        html_escape(market::coin_persian_name(sym)), sym, market::fmt_num(pi), market::fmt_num(pu), b_link
                    ),
                    "parse_mode": "HTML"
                },
                "reply_markup": { "inline_keyboard": [[
                    { "text": format!("📊 نمودار {}", sym), "url": format!("https://t.me/{}?start=price_{}", bu, sym) }
                ]] }
            }),
        );
    }

    // Quick utility cards
    results.push(json!({
        "type": "article",
        "id": "usd_free",
        "title": format!("💵 دلار آزاد: {} تومان", market::fmt_num(snap.usd_free_irt)),
        "description": format!("تتر: {} تومان | طلا ۱۸: {} تومان", market::fmt_num(snap.usdt_irt), market::fmt_num(snap.gold18_irt)),
        "input_message_content": {
            "message_text": format!(
                "📊 <b>نرخ لحظه‌ای بازار:</b>\n💵 دلار آزاد: <code>{}</code> تومان\n💲 تتر: <code>{}</code> تومان\n🥇 طلا ۱۸ عیار: <code>{}</code> تومان\n\n⚡️ {}",
                market::fmt_num(snap.usd_free_irt), market::fmt_num(snap.usdt_irt), market::fmt_num(snap.gold18_irt), b_link
            ),
            "parse_mode": "HTML"
        }
    }));

    let anon_tok = store.get_or_create_anon_token(uid);
    results.push(json!({
        "type": "article",
        "id": "inline_anon",
        "title": "📩 لینک پیام ناشناس من",
        "description": "ارسال لینک دریافت پیام ناشناس",
        "input_message_content": {
            "message_text": format!("📩 برای ارسال پیام ناشناس بزنید:\nhttps://t.me/{}?start=anon_{}", bu, anon_tok),
            "disable_web_page_preview": true
        }
    }));

    results.truncate(15);
    results
}

/// Execute a live inline AI request and edit `inline_message_id` in place.
pub async fn execute_inline_ai(
    tg: &TgClient,
    cfg: &Config,
    store: &Store,
    inline_message_id: &str,
    tok: &str,
    uid: i64,
    modifier: &str, // "go" | "regen" | "short" | "more"
) {
    let Some(sess) = get_session(tok) else {
        let _ = tg
            .edit_inline_html(inline_message_id, "⏳ نشست منقضی شده است. دوباره با آیدی ربات جستجو کنید.", None)
            .await;
        return;
    };
    let is_bot_admin = uid > 0 && store.is_admin_user(uid, cfg.owner_id);
    let mut prompt = match sess.mode.as_str() {
        "tr" => format!("متن زیر را بسیار روان و دقیق به فارسی (یا اگر فارسی است به انگلیسی) ترجمه کن:\n\n{}", sess.query),
        "rewrite" => format!("متن زیر را حرفه‌ای، روان و بدون غلط نگارشی بازنویسی کن:\n\n{}", sess.query),
        "search" => {
            let hits = web_tools::ddg_search(&tg.http, &sess.query, 5).await;
            let ctx: String = hits
                .iter()
                .map(|(t, u, s)| format!("- {} ({}): {}", t, u, s))
                .collect::<Vec<_>>()
                .join("\n");
            format!(
                "بر اساس نتایج جستجوی وب زیر به پرسش «{}» کوتاه، دقیق و فارسی پاسخ بده:\n\n{}",
                sess.query, ctx
            )
        }
        _ => sess.query.clone(),
    };
    match modifier {
        "short" => prompt.push_str("\n\n[دستور: پاسخ را خیلی خلاصه در حداکثر ۳ خط بده]"),
        "more" => prompt.push_str("\n\n[دستور: پاسخ کامل‌تر، دقیق‌تر و ساختارمندتر بده]"),
        "regen" => prompt.push_str("\n\n[دستور: با لحن و ساختار متفاوت پاسخ تازه‌ای بده]"),
        _ => {}
    }

    let raw_ans = match tokio::time::timeout(
        Duration::from_secs(12),
        ai::core_run_agent_v3(
            &tg.http, cfg, store, sess.uid, "inline", sess.uid, &prompt, true, is_bot_admin, false,
        ),
    )
    .await
    {
        Ok(s) if !s.trim().is_empty() => s,
        _ => "⚠️ الان نتونستم پاسخ بدم؛ چند لحظه بعد دوباره دکمه «🔄 جدید» رو بزن.".to_string(),
    };

    let clean = security::scrub_secrets_text(raw_ans.trim());
    let plain_copy: String = clean.chars().take(250).collect();
    update_session_answer(tok, &clean);
    let body_html = ai::format_llm_to_telegram_html(&clean);
    let final_html = truncate_str(
        &format!(
            "💬 <i>{}</i>\n\n{}",
            html_escape(&truncate_str(&sess.query, 180)),
            body_html
        ),
        3800,
    );
    let kb = build_inline_action_kb(tok, &cfg.bot_username, &plain_copy);
    let _ = tg.edit_inline_html(inline_message_id, &final_html, Some(kb)).await;
}

/// Handle `chosen_inline_result` update to auto-populate live AI answers in place.
pub async fn handle_chosen_inline(tg: &TgClient, cfg: &Config, store: &Store, cir: ChosenInlineResult) {
    let Some(imid) = cir.inline_message_id.as_deref().filter(|s| !s.is_empty()) else {
        return;
    };
    if let Some((_, tok)) = cir.result_id.split_once(':') {
        if tok.starts_with("inl_") {
            execute_inline_ai(tg, cfg, store, imid, tok, cir.from.id, "go").await;
        }
    }
}

/// Handle inline callback buttons (`inl_go:`, `inl_regen:`, `inl_short:`, `inl_more:`).
pub async fn handle_inline_callback(
    tg: &TgClient,
    cfg: &Config,
    store: &Store,
    cb_id: &str,
    inline_message_id: &str,
    uid: i64,
    data: &str,
) -> bool {
    let (modifier, tok) = if let Some(t) = data.strip_prefix("inl_go:") {
        ("go", t)
    } else if let Some(t) = data.strip_prefix("inl_regen:") {
        ("regen", t)
    } else if let Some(t) = data.strip_prefix("inl_short:") {
        ("short", t)
    } else if let Some(t) = data.strip_prefix("inl_more:") {
        ("more", t)
    } else {
        return false;
    };
    tg.answer_cb(cb_id, Some("✨ در حال آماده‌سازی پاسخ..."), false).await;
    execute_inline_ai(tg, cfg, store, inline_message_id, tok, uid, modifier).await;
    true
}

/// Supercharged Native Guest Mode (`guest_message` -> `answerGuestQuery`).
/// Req A safe: zero passive group memory ingestion; replied message is ephemeral only.
pub async fn handle_guest_message_v2(tg: &TgClient, cfg: &Config, store: &Store, gm: GuestMessage) {
    if store.get_cfg("bot2_ai_guest", "on") == "off" {
        return;
    }
    let Some(qid) = gm.guest_query_id.as_deref().filter(|s| !s.trim().is_empty()) else {
        return;
    };
    let uid = gm.from.as_ref().map(|u| u.id).unwrap_or(0);
    if uid > 0 && (store.is_banned(uid, cfg.owner_id) || store.is_ghost_banned(uid, cfg.owner_id)) {
        return;
    }
    let bu = cfg.bot_username.trim_start_matches('@');
    let raw_txt = gm.text.as_deref().or(gm.caption.as_deref()).unwrap_or("").trim();
    let mention_tag = format!("@{}", bu.to_lowercase());
    let cleaned_txt: String = raw_txt
        .split_whitespace()
        .filter(|w| w.to_lowercase() != mention_tag)
        .collect::<Vec<_>>()
        .join(" ");

    let reply_info = gm.reply_to_message.as_ref().and_then(|r| {
        let body = r.body().trim();
        if body.is_empty() {
            return None;
        }
        let sender = r
            .from
            .as_ref()
            .map(|u| u.first_name.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "کاربر".to_string());
        Some((sender, truncate_str(body, 700)))
    });

    // Sub-second fast tools path (no LLM latency for prices/calc/date/fal/weather)
    let ans_html = if reply_info.is_none() && !cleaned_txt.is_empty() {
        if let Some(fast) = try_fast_tool_answer(&tg.http, &cleaned_txt).await {
            fast
        } else {
            run_guest_ai(tg, cfg, store, uid, &cleaned_txt, None).await
        }
    } else {
        run_guest_ai(tg, cfg, store, uid, &cleaned_txt, reply_info.as_ref()).await
    };

    let clean = security::scrub_secrets_text(&ans_html);
    let plain_copy: String = clean
        .replace("<b>", "")
        .replace("</b>", "")
        .replace("<code>", "")
        .replace("</code>", "")
        .replace("<i>", "")
        .replace("</i>", "");
    let tok = save_session("gst", uid, "guest", &cleaned_txt, &plain_copy);
    let kb = build_guest_kb(&tok, bu, &plain_copy);
    let ok = tg.answer_guest_query_rich(qid, &clean, Some(kb)).await.is_ok();
    premium::b2_record_guest(ok);
}

async fn run_guest_ai(
    tg: &TgClient,
    cfg: &Config,
    store: &Store,
    uid: i64,
    txt: &str,
    reply_info: Option<&(String, String)>,
) -> String {
    let prompt = match (reply_info, txt.is_empty()) {
        (Some((sender, body)), false) => {
            format!("{}\n\n[پیام ریپلای‌شده از {}]: {}", txt, sender, body)
        }
        (Some((sender, body)), true) => {
            format!("این پیام را کوتاه و دقیق توضیح یا پاسخ بده:\n[پیام ریپلای‌شده از {}]: {}", sender, body)
        }
        (None, false) => txt.to_string(),
        (None, true) => "سلام! چطور می‌تونم کمکت کنم؟".to_string(),
    };
    let is_bot_admin = uid > 0 && store.is_admin_user(uid, cfg.owner_id);
    let ans = match tokio::time::timeout(
        Duration::from_secs(10),
        ai::core_run_agent_v3(
            &tg.http, cfg, store, uid, "guest", uid, &prompt, true, is_bot_admin, false,
        ),
    )
    .await
    {
        Ok(s) if !s.trim().is_empty() => s,
        _ => "⚠️ الان نتونستم جواب بدم؛ چند لحظه دیگه دوباره صدام کن.".to_string(),
    };
    ai::format_llm_to_telegram_html(ans.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_inline_prefix() {
        assert_eq!(parse_inline_prefix("ai: سلام خوبی؟"), ("ai", "سلام خوبی؟".to_string()));
        assert_eq!(parse_inline_prefix("ترجمه: hello world"), ("tr", "hello world".to_string()));
        assert_eq!(parse_inline_prefix("s: rust async"), ("search", "rust async".to_string()));
        assert_eq!(parse_inline_prefix("سلام ربات"), ("auto", "سلام ربات".to_string()));
    }

    #[test]
    fn test_session_save_get_update() {
        let tok = save_session("inl", 99, "ai", "سوال تستی", "");
        assert!(tok.starts_with("inl_"));
        let s = get_session(&tok).unwrap();
        assert_eq!(s.uid, 99);
        assert_eq!(s.query, "سوال تستی");
        update_session_answer(&tok, "پاسخ تستی");
        assert_eq!(get_session(&tok).unwrap().last_answer, "پاسخ تستی");
    }

    #[test]
    fn test_build_smart_inline_results_includes_live_ai_kb() {
        let cfg = Config {
            bot_username: "TestBot".to_string(),
            ..Config::default()
        };
        let store = Store::open_memory().unwrap();
        let snap = market::MarketSnapshot::default();
        let res = build_smart_inline_results(&cfg, &store, 7, "توضیح کوانتوم", &snap);
        assert!(!res.is_empty());
        let first = &res[0];
        assert!(first["id"].as_str().unwrap().starts_with("ai:inl_"));
        assert!(first["reply_markup"]["inline_keyboard"].is_array());
    }
}
