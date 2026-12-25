//! Group Management v2 (`gm2_*` / `v4m:*` / `gp_*` / `gmem:` / `abr::`)
//! implementing all 36 locks, real Persian/English profanity lexicon,
//! 5 punishment modes, sliding-window anti-flood, anti-attack raid lock,
//! Tehran-time (`UTC+03:30`) night lock, min/max message length limits,
//! force-add & force-channel checks, 7-tier timed ranks, join/leave/welcome
//! & anti-bot handling, auto-replies, titles, stats, mod logs, and inline panels.

use crate::db::Store;
use crate::group::{now_i64, parse_duration_seconds};
use crate::tg::{html_escape, tidy_inline_rows, truncate_str, InlineBtn, Keyboard, Message, TgClient};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};

pub const RANK_USER: i32 = 0;
pub const RANK_VIP: i32 = 1;
pub const RANK_MOD: i32 = 2;
pub const RANK_ADMIN: i32 = 3;
pub const RANK_OWNER: i32 = 4;
pub const RANK_CREATOR: i32 = 5;
pub const RANK_BOSS: i32 = 6;

pub fn rank_label(r: i32) -> &'static str {
    match r {
        RANK_BOSS => "👑 مالک اصلی",
        RANK_CREATOR => "💎 سازنده گروه",
        RANK_OWNER => "🛡 مالک گروه",
        RANK_ADMIN => "⚡️ ادمین گروه",
        RANK_MOD => "🔧 ناظر (Mod)",
        RANK_VIP => "⭐️ ویژه / معاف",
        _ => "👤 کاربر عادی",
    }
}

/// Complete catalog of all 36 GM2 lock keys and Persian labels.
pub const GM2_LOCKS: &[(&str, &str)] = &[
    ("link", "لینک"),
    ("forward", "فوروارد"),
    ("id", "آیدی (@)"),
    ("mention", "منشن"),
    ("hashtag", "هشتگ (#)"),
    ("text", "متن"),
    ("english", "انگلیسی"),
    ("persian", "فارسی"),
    ("russian", "روسی"),
    ("chinese", "چینی"),
    ("phone", "شماره تماس"),
    ("badwords", "فحش"),
    ("emoji", "ایموجی"),
    ("command", "دستور (/)"),
    ("spoiler", "اسپویلر"),
    ("reply", "ریپلای"),
    ("caption", "کپشن"),
    ("edit", "ویرایش پیام"),
    ("inline", "دکمه/اینلاین"),
    ("game", "بازی"),
    ("photo", "عکس"),
    ("video", "ویدیو"),
    ("gif", "گیف"),
    ("sticker", "استیکر"),
    ("voice", "ویس"),
    ("audio", "موسیقی/صوت"),
    ("file", "فایل"),
    ("video_note", "ویدیومسیج"),
    ("location", "لوکیشن"),
    ("contact", "مخاطب"),
    ("poll", "نظرسنجی"),
    ("dice", "تاس"),
    ("story", "استوری"),
    ("tgservice", "پیام سرویس"),
    ("bot", "ورود ربات"),
    ("all", "قفل همه"),
];

pub const PUNISH_MODES: &[&str] = &["delete", "warn", "mute", "kick", "ban"];

const BAD_WORDS: &[&str] = &[
    // Persian
    "کیر", "کسکش", "کصکش", "کونی", "جنده", "مادرجنده", "گایید", "بگا", "خارکس", "خوارکس",
    "بیناموس", "بی ناموس", "پدرسگ", "دیوث", "لاشی", "حرومزاده", "حرامزاده", "گوه خور",
    "عنتر", "کثافت", "مرتیکه آشغال", "کس ننت", "کص ننت", "کیرم",
    // English
    "fuck", "fucking", "motherfucker", "bitch", "asshole", "bastard", "dickhead", "slut",
    "whore", "cunt", "nigger", "faggot",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Gm2Config {
    pub active: bool,
    pub locks: HashMap<String, bool>,
    pub action: String, // delete | warn | mute | kick | ban
    pub max_warns: i32,
    pub flood_on: bool,
    pub flood_limit: usize,
    pub flood_window: i64,
    pub flood_mute: i64,
    pub min_chars: usize,
    pub max_chars: usize,
    pub night_start: String,
    pub night_end: String,
    pub required_channel: String,
    pub force_add_on: bool,
    pub force_add_n: i64,
    pub force_add_mode: String, // new | all
    pub force_add_text: String,
    pub welcome_on: bool,
    pub welcome_text: String,
    pub rules: String,
    pub anti_attack: bool,
    pub attack_until: i64,
    pub bio_check: bool,
}

impl Default for Gm2Config {
    fn default() -> Self {
        Self {
            active: false,
            locks: HashMap::new(),
            action: "delete".to_string(),
            max_warns: 3,
            flood_on: false,
            flood_limit: 6,
            flood_window: 8,
            flood_mute: 300,
            min_chars: 0,
            max_chars: 0,
            night_start: String::new(),
            night_end: String::new(),
            required_channel: String::new(),
            force_add_on: false,
            force_add_n: 3,
            force_add_mode: "new".to_string(),
            force_add_text: "برای ارسال پیام در گروه لطفاً {n} عضو جدید اضافه کنید.".to_string(),
            welcome_on: false,
            welcome_text: "خوش آمدی {name} به گروه {title}! 🌹".to_string(),
            rules: String::new(),
            anti_attack: false,
            attack_until: 0,
            bio_check: false,
        }
    }
}

impl Gm2Config {
    pub fn is_locked(&self, key: &str) -> bool {
        self.locks.get(key).copied().unwrap_or(false)
    }
    pub fn set_lock(&mut self, key: &str, on: bool) {
        self.locks.insert(key.to_string(), on);
    }
    pub fn toggle_lock(&mut self, key: &str) -> bool {
        let nxt = !self.is_locked(key);
        self.locks.insert(key.to_string(), nxt);
        nxt
    }
}

pub fn load_gm2(store: &Store, chat_id: i64) -> Gm2Config {
    let v = store.get_gm2_cfg(chat_id);
    let mut cfg: Gm2Config = serde_json::from_value(v).unwrap_or_default();
    let gs = store.get_group(chat_id, "");
    if gs.is_active {
        cfg.active = true;
    }
    if cfg.rules.is_empty() && !gs.rules.is_empty() {
        cfg.rules = gs.rules;
    }
    if cfg.night_start.is_empty() && !gs.night_lock_start.is_empty() {
        cfg.night_start = gs.night_lock_start;
        cfg.night_end = gs.night_lock_end;
    }
    if cfg.required_channel.is_empty() && !gs.required_channel.is_empty() {
        cfg.required_channel = gs.required_channel;
    }
    if cfg.locks.is_empty() {
        if gs.lock_link { cfg.set_lock("link", true); }
        if gs.lock_forward { cfg.set_lock("forward", true); }
        if gs.lock_id { cfg.set_lock("id", true); }
        if gs.lock_sticker { cfg.set_lock("sticker", true); }
        if gs.lock_gif { cfg.set_lock("gif", true); }
        if gs.lock_photo { cfg.set_lock("photo", true); }
        if gs.lock_video { cfg.set_lock("video", true); }
        if gs.lock_voice { cfg.set_lock("voice", true); }
        if gs.lock_audio { cfg.set_lock("audio", true); }
        if gs.lock_file { cfg.set_lock("file", true); }
        if gs.lock_badwords { cfg.set_lock("badwords", true); }
        if gs.lock_all { cfg.set_lock("all", true); }
    }
    cfg
}

pub fn save_gm2(store: &Store, chat_id: i64, cfg: &Gm2Config) {
    if let Ok(v) = serde_json::to_value(cfg) {
        store.set_gm2_cfg(chat_id, &v);
    }
}

pub fn tehran_day_key(utc_ts: i64) -> String {
    let tehran = utc_ts + 3 * 3600 + 30 * 60;
    let days = tehran.div_euclid(86400);
    format!("{}", days)
}

fn parse_hhmm(raw: &str) -> Option<u32> {
    let (h, m) = raw.trim().split_once(':')?;
    let hh = h.trim().parse::<u32>().ok()?;
    let mm = m.trim().parse::<u32>().ok()?;
    if hh < 24 && mm < 60 {
        Some(hh * 60 + mm)
    } else {
        None
    }
}

/// Checks whether Tehran local time (`UTC+03:30`) falls inside `[start_hhmm, end_hhmm)`,
/// properly supporting overnight wrap-around ranges like `23:00`–`07:00`.
pub fn is_night_lock_active(start_hhmm: &str, end_hhmm: &str, utc_ts: i64) -> bool {
    let (Some(start), Some(end)) = (parse_hhmm(start_hhmm), parse_hhmm(end_hhmm)) else {
        return false;
    };
    if start == end {
        return false;
    }
    let tehran_sec = (utc_ts + 3 * 3600 + 30 * 60).rem_euclid(86400);
    let cur_min = (tehran_sec / 60) as u32;
    if start < end {
        cur_min >= start && cur_min < end
    } else {
        cur_min >= start || cur_min < end
    }
}

fn has_link_text(text: &str) -> bool {
    static LINK_RE: OnceLock<Regex> = OnceLock::new();
    let re = LINK_RE.get_or_init(|| {
        Regex::new(r"(?i)(https?://|t\.me/|telegram\.me/|www\.|\b[a-z0-9-]+\.(ir|com|net|org|io|me|org|xyz|info)\b)").unwrap()
    });
    re.is_match(text)
}

fn has_phone(text: &str) -> bool {
    static PHONE_RE: OnceLock<Regex> = OnceLock::new();
    let re = PHONE_RE.get_or_init(|| Regex::new(r"(?:\+98|0098|0)9\d{9}|\+\d{9,14}").unwrap());
    re.is_match(text)
}

fn has_emoji(text: &str) -> bool {
    text.chars().any(|c| {
        let cp = c as u32;
        (0x1F300..=0x1FAFF).contains(&cp) || (0x2600..=0x27BF).contains(&cp)
    })
}

fn has_script_en(text: &str) -> bool {
    text.chars().any(|c| c.is_ascii_alphabetic())
}
fn has_script_fa(text: &str) -> bool {
    text.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c))
}
fn has_script_ru(text: &str) -> bool {
    text.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c))
}
fn has_script_zh(text: &str) -> bool {
    text.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))
}

fn has_badword(text: &str, custom_filters: &[String]) -> bool {
    let low = text.to_lowercase();
    for w in BAD_WORDS {
        if low.contains(w) {
            return true;
        }
    }
    for f in custom_filters {
        let fl = f.trim().to_lowercase();
        if !fl.is_empty() && low.contains(&fl) {
            return true;
        }
    }
    false
}

/// Pure lock detector covering all 36 GM2 locks across text, caption, entities,
/// media types, unicode scripts, edits, spoilers, inline bots, and custom filters.
pub fn detect_violated_lock(
    msg: &Message,
    cfg: &Gm2Config,
    custom_filters: &[String],
    is_edited: bool,
) -> Option<&'static str> {
    if cfg.is_locked("all") {
        return Some("all");
    }
    if is_edited && cfg.is_locked("edit") {
        return Some("edit");
    }
    if cfg.is_locked("forward") && msg.is_forwarded() {
        return Some("forward");
    }
    if cfg.is_locked("tgservice")
        && (msg.new_chat_members.is_some() || msg.left_chat_member.is_some())
    {
        return Some("tgservice");
    }
    if cfg.is_locked("inline") && msg.via_bot.is_some() {
        return Some("inline");
    }
    if cfg.is_locked("game") && msg.game.is_some() {
        return Some("game");
    }
    if cfg.is_locked("story") && msg.story.is_some() {
        return Some("story");
    }
    if cfg.is_locked("dice") && msg.dice.is_some() {
        return Some("dice");
    }
    if cfg.is_locked("contact") && msg.contact.is_some() {
        return Some("contact");
    }
    if cfg.is_locked("location") && (msg.location.is_some() || msg.venue.is_some()) {
        return Some("location");
    }
    if cfg.is_locked("video_note") && msg.video_note.is_some() {
        return Some("video_note");
    }
    if cfg.is_locked("sticker") && msg.sticker.is_some() {
        return Some("sticker");
    }
    if cfg.is_locked("gif") && msg.animation.is_some() {
        return Some("gif");
    }
    if cfg.is_locked("photo") && msg.photo.is_some() {
        return Some("photo");
    }
    if cfg.is_locked("video") && msg.video.is_some() {
        return Some("video");
    }
    if cfg.is_locked("voice") && msg.voice.is_some() {
        return Some("voice");
    }
    if cfg.is_locked("audio") && msg.audio.is_some() {
        return Some("audio");
    }
    if cfg.is_locked("file") && msg.document.is_some() {
        return Some("file");
    }
    if cfg.is_locked("spoiler") && msg.has_media_spoiler.unwrap_or(false) {
        return Some("spoiler");
    }
    if cfg.is_locked("reply") && msg.reply_to_message.is_some() {
        return Some("reply");
    }
    if cfg.is_locked("caption") && msg.caption.as_deref().is_some_and(|c| !c.trim().is_empty()) {
        return Some("caption");
    }
    if cfg.is_locked("text") && msg.text.as_deref().is_some_and(|t| !t.trim().is_empty()) {
        return Some("text");
    }

    let body = msg.body();
    if !body.is_empty() {
        let ent_has_link = msg
            .entities
            .iter()
            .chain(msg.caption_entities.iter())
            .flatten()
            .any(|e| {
                matches!(
                    e.get("type").and_then(|v| v.as_str()).unwrap_or(""),
                    "url" | "text_link"
                )
            });
        if cfg.is_locked("link") && (ent_has_link || has_link_text(body)) {
            return Some("link");
        }
        if cfg.is_locked("id") && body.contains('@') {
            return Some("id");
        }
        if cfg.is_locked("mention") && body.contains('@') {
            return Some("mention");
        }
        if cfg.is_locked("hashtag") && body.contains('#') {
            return Some("hashtag");
        }
        if cfg.is_locked("command") && body.trim_start().starts_with('/') {
            return Some("command");
        }
        if cfg.is_locked("phone") && has_phone(body) {
            return Some("phone");
        }
        if cfg.is_locked("emoji") && has_emoji(body) {
            return Some("emoji");
        }
        if cfg.is_locked("english") && has_script_en(body) {
            return Some("english");
        }
        if cfg.is_locked("persian") && has_script_fa(body) {
            return Some("persian");
        }
        if cfg.is_locked("russian") && has_script_ru(body) {
            return Some("russian");
        }
        if cfg.is_locked("chinese") && has_script_zh(body) {
            return Some("chinese");
        }
        if cfg.is_locked("badwords") && has_badword(body, custom_filters) {
            return Some("badwords");
        }
    }
    None
}

type FloodMap = Mutex<HashMap<(i64, i64), VecDeque<i64>>>;
static FLOOD_MAP: OnceLock<FloodMap> = OnceLock::new();

pub fn check_flood(chat_id: i64, user_id: i64, limit: usize, window_sec: i64, now: i64) -> bool {
    if limit == 0 || window_sec <= 0 {
        return false;
    }
    let map = FLOOD_MAP.get_or_init(|| Mutex::new(HashMap::new()));
    let Ok(mut g) = map.lock() else { return false };
    let q = g.entry((chat_id, user_id)).or_default();
    while q.front().is_some_and(|&t| now - t > window_sec) {
        q.pop_front();
    }
    q.push_back(now);
    q.len() > limit
}

pub async fn effective_rank(
    tg: &TgClient,
    store: &Store,
    chat_id: i64,
    uid: i64,
    owner_id: i64,
) -> i32 {
    if uid == owner_id {
        return RANK_BOSS;
    }
    if store.is_admin_user(uid, owner_id) {
        return RANK_CREATOR;
    }
    let db_rank = store.get_gm2_rank(chat_id, uid);
    if db_rank >= RANK_ADMIN {
        return db_rank;
    }
    if let Ok(v) = tg
        .call("getChatMember", &json!({ "chat_id": chat_id, "user_id": uid }))
        .await
    {
        match v.get("status").and_then(|s| s.as_str()).unwrap_or("") {
            "creator" => return RANK_CREATOR,
            "administrator" => return db_rank.max(RANK_ADMIN),
            _ => {}
        }
    }
    db_rank
}

#[allow(clippy::too_many_arguments)]
async fn apply_punishment(
    tg: &TgClient,
    store: &Store,
    chat_id: i64,
    msg_id: i64,
    uid: i64,
    action: &str,
    max_warns: i32,
    reason: &str,
) {
    tg.delete(chat_id, msg_id).await;
    store.log_group_mod(chat_id, 0, uid, action, reason);
    match action {
        "warn" => {
            let w = store.add_warn(chat_id, uid);
            if w >= max_warns {
                let _ = tg.mute_member(chat_id, uid, false, Some(now_i64() + 3600)).await;
                store.clear_warns(chat_id, uid);
                let _ = tg
                    .send_html(chat_id, &format!("🔇 کاربر <code>{}</code> به دلیل رسیدن به سقف اخطار ({}/{}) ۱ ساعت سکوت شد.", uid, w, max_warns), None, None)
                    .await;
            }
        }
        "mute" => {
            let _ = tg.mute_member(chat_id, uid, false, Some(now_i64() + 1800)).await;
        }
        "kick" => {
            let _ = tg.ban_member(chat_id, uid).await;
            let _ = tg.unban_member(chat_id, uid).await;
        }
        "ban" => {
            let _ = tg.ban_member(chat_id, uid).await;
        }
        _ => {}
    }
}

/// Full GM2 enforcement on incoming/edited group messages.
/// Returns `true` when the message was deleted/blocked.
pub async fn enforce_group_v2(
    tg: &TgClient,
    store: &Store,
    msg: &Message,
    owner_id: i64,
    is_edited: bool,
) -> bool {
    let chat_id = msg.chat.id;
    if chat_id >= 0 {
        return false;
    }
    let Some(ref from) = msg.from else { return false };
    let uid = from.id;
    let full_name = match from.last_name.as_deref() {
        Some(ln) if !ln.trim().is_empty() => format!("{} {}", from.first_name, ln),
        _ => from.first_name.clone(),
    };
    store.upsert_gm2_user(
        chat_id,
        uid,
        from.username.as_deref().unwrap_or(""),
        &full_name,
    );
    let now = now_i64();
    store.inc_gm2_stat(chat_id, uid, &tehran_day_key(now));

    let cfg = load_gm2(store, chat_id);
    if !cfg.active {
        return false;
    }

    let rank = effective_rank(tg, store, chat_id, uid, owner_id).await;
    if rank >= RANK_VIP {
        return false;
    }

    // 1. Anti-attack raid mode
    if cfg.anti_attack && (cfg.attack_until == 0 || now < cfg.attack_until) {
        tg.delete(chat_id, msg.message_id).await;
        return true;
    }

    // 2. Tehran night lock
    if is_night_lock_active(&cfg.night_start, &cfg.night_end, now) {
        tg.delete(chat_id, msg.message_id).await;
        return true;
    }

    // 3. Anti-flood sliding window
    if cfg.flood_on && check_flood(chat_id, uid, cfg.flood_limit, cfg.flood_window, now) {
        tg.delete(chat_id, msg.message_id).await;
        let _ = tg
            .mute_member(chat_id, uid, false, Some(now + cfg.flood_mute.max(30)))
            .await;
        store.log_group_mod(chat_id, 0, uid, "flood_mute", "anti-flood");
        return true;
    }

    // 4. Min / Max message length
    let len = msg.body().chars().count();
    if len > 0 {
        if cfg.min_chars > 0 && len < cfg.min_chars {
            tg.delete(chat_id, msg.message_id).await;
            return true;
        }
        if cfg.max_chars > 0 && len > cfg.max_chars {
            tg.delete(chat_id, msg.message_id).await;
            return true;
        }
    }

    // 5. Force-channel membership check
    if !cfg.required_channel.trim().is_empty() {
        let ch = cfg.required_channel.trim();
        let ch_ref = if ch.starts_with('@') || ch.starts_with('-') {
            ch.to_string()
        } else {
            format!("@{}", ch)
        };
        if let Ok(m) = tg
            .call("getChatMember", &json!({ "chat_id": ch_ref, "user_id": uid }))
            .await
        {
            let st = m.get("status").and_then(|v| v.as_str()).unwrap_or("");
            if matches!(st, "left" | "kicked") {
                tg.delete(chat_id, msg.message_id).await;
                let _ = tg
                    .send_html(
                        chat_id,
                        &format!("📢 برای ارسال پیام ابتدا در کانال {} عضو شوید.", html_escape(&ch_ref)),
                        None,
                        None,
                    )
                    .await;
                return true;
            }
        }
    }

    // 6. Force-add check
    if cfg.force_add_on && cfg.force_add_n > 0 {
        let adds = store.get_gm2_adds(chat_id, uid);
        if adds < cfg.force_add_n {
            tg.delete(chat_id, msg.message_id).await;
            return true;
        }
    }

    // 7. All 36 locks + custom filters
    let filters = store.list_filters(chat_id);
    if let Some(viol) = detect_violated_lock(msg, &cfg, &filters, is_edited) {
        apply_punishment(tg, store, chat_id, msg.message_id, uid, &cfg.action, cfg.max_warns, viol).await;
        return true;
    }

    // 8. Custom exact auto-reply (non-blocking)
    if let Some(resp) = store.match_gm2_reply(chat_id, msg.body()) {
        let _ = tg.send_html(chat_id, &html_escape(&resp), Some(msg.message_id), None).await;
    }
    false
}

/// Handles `new_chat_members`: bot onboarding, inviter `gm2_adds`, anti-bot, `lock_tgservice`, welcome.
pub async fn handle_new_chat_members(
    tg: &TgClient,
    store: &Store,
    msg: &Message,
    owner_id: i64,
    bot_id: i64,
) {
    let chat_id = msg.chat.id;
    let Some(ref members) = msg.new_chat_members else { return };
    let title = msg.chat.title.as_deref().unwrap_or("");
    let cfg = load_gm2(store, chat_id);
    let inviter_id = msg.from.as_ref().map(|u| u.id).unwrap_or(0);

    if cfg.is_locked("tgservice") {
        tg.delete(chat_id, msg.message_id).await;
    }

    for m in members {
        if m.id == bot_id {
            store.upsert_group_meta_only(chat_id, title, msg.chat.username.as_deref().unwrap_or(""), inviter_id, 1, 0, 1, now_i64() as f64);
            let _ = tg
                .send_html(
                    chat_id,
                    "سلام! برای شروع مدیریت گروه دستور <code>فعال</code> یا <code>/panel</code> را بفرستید. 🛡",
                    None,
                    None,
                )
                .await;
            continue;
        }
        if m.is_bot && cfg.is_locked("bot") && inviter_id != owner_id {
            let _ = tg.ban_member(chat_id, m.id).await;
            store.log_group_mod(chat_id, 0, m.id, "anti_bot", "lock_bot");
            continue;
        }
        if inviter_id > 0 && inviter_id != m.id && !m.is_bot {
            store.inc_gm2_adds(chat_id, inviter_id, 1);
        }
        if cfg.welcome_on && !cfg.welcome_text.trim().is_empty() {
            let text = cfg
                .welcome_text
                .replace("{name}", &html_escape(&m.first_name))
                .replace("{id}", &m.id.to_string())
                .replace("{title}", &html_escape(title));
            let _ = tg.send_html(chat_id, &text, None, None).await;
        }
    }
}

/// Handles `left_chat_member`: auto-deletes service message when `lock_tgservice` is on.
pub async fn handle_left_chat_member(tg: &TgClient, store: &Store, msg: &Message) {
    let cfg = load_gm2(store, msg.chat.id);
    if cfg.is_locked("tgservice") {
        tg.delete(msg.chat.id, msg.message_id).await;
    }
}

pub fn build_g2_home_kb(chat_id: i64, cfg: &Gm2Config) -> Keyboard {
    vec![
        vec![
            InlineBtn::cb("🔒 قفل‌ها (۱)", format!("g2:locks:{}", chat_id)),
            InlineBtn::cb("🔐 قفل‌ها (۲)", format!("g2:locks2:{}", chat_id)),
        ],
        vec![
            InlineBtn::cb("🛡 امنیت و فلود", format!("g2:sec:{}", chat_id)),
            InlineBtn::cb("👥 اد اجباری", format!("g2:fadd:{}", chat_id)),
        ],
        vec![
            InlineBtn::cb("👑 مقام‌ها", format!("g2:ranks:{}", chat_id)),
            InlineBtn::cb("📊 آمار امروز", format!("g2:stats:{}", chat_id)),
        ],
        vec![
            InlineBtn::cb(format!("⚡️ مجازات: {}", cfg.action), format!("g2:wa:{}", chat_id)),
            InlineBtn::cb("🌙 قفل شبانه", format!("v4m:night:{}", chat_id)),
        ],
        vec![
            InlineBtn::cb("📢 کانال اجباری", format!("v4m:chan:{}", chat_id)),
            InlineBtn::cb("📜 لاگ مدیریت", format!("v4m:modlog:{}", chat_id)),
        ],
        vec![InlineBtn::cb("✖️ بستن", format!("gp_cls_{}", chat_id))],
    ]
}

pub fn build_g2_locks_kb(chat_id: i64, cfg: &Gm2Config, page: usize) -> Keyboard {
    let start = page * 18;
    let slice = &GM2_LOCKS[start.min(GM2_LOCKS.len())..(start + 18).min(GM2_LOCKS.len())];
    let btns: Vec<InlineBtn> = slice
        .iter()
        .map(|(k, label)| {
            let icon = if cfg.is_locked(k) { "🔴" } else { "🟢" };
            InlineBtn::cb(format!("{} {}", icon, label), format!("g2:lk:{}:{}", chat_id, k))
        })
        .collect();
    let mut rows = tidy_inline_rows(btns, 2);
    rows.push(vec![
        InlineBtn::cb("صفحه ۱", format!("g2:locks:{}", chat_id)),
        InlineBtn::cb("صفحه ۲", format!("g2:locks2:{}", chat_id)),
    ]);
    rows.push(vec![InlineBtn::cb("🔙 بازگشت", format!("g2:home:{}", chat_id))]);
    rows
}

fn build_g2_sec_kb(chat_id: i64, cfg: &Gm2Config) -> Keyboard {
    vec![
        vec![
            InlineBtn::cb(
                format!("{} ضد فلود", if cfg.flood_on { "🔴" } else { "🟢" }),
                format!("g2:tg:{}:flood", chat_id),
            ),
            InlineBtn::cb(
                format!("سقف فلود: {}", cfg.flood_limit),
                format!("g2:fl:{}", chat_id),
            ),
        ],
        vec![
            InlineBtn::cb(
                format!("پنجره: {}s", cfg.flood_window),
                format!("g2:fw:{}", chat_id),
            ),
            InlineBtn::cb(
                format!("سکوت فلود: {}s", cfg.flood_mute),
                format!("g2:fm:{}", chat_id),
            ),
        ],
        vec![
            InlineBtn::cb(
                format!("{} ضد اتک", if cfg.anti_attack { "🔴" } else { "🟢" }),
                format!("g2:tg:{}:attack", chat_id),
            ),
            InlineBtn::cb(
                format!("{} خوش‌آمد", if cfg.welcome_on { "🟢" } else { "⚪" }),
                format!("g2:tg:{}:welcome", chat_id),
            ),
        ],
        vec![
            InlineBtn::cb(
                format!("حداقل طول: {}", cfg.min_chars),
                format!("g2:mn:{}", chat_id),
            ),
            InlineBtn::cb(
                format!("حداکثر طول: {}", cfg.max_chars),
                format!("g2:mx:{}", chat_id),
            ),
        ],
        vec![
            InlineBtn::cb(
                format!("سقف اخطار: {}", cfg.max_warns),
                format!("g2:mw:{}", chat_id),
            ),
            InlineBtn::cb("🔙 بازگشت", format!("g2:home:{}", chat_id)),
        ],
    ]
}

fn lock_page_of(key: &str) -> usize {
    GM2_LOCKS
        .iter()
        .position(|(k, _)| *k == key)
        .map(|i| if i >= 18 { 1 } else { 0 })
        .unwrap_or(0)
}

/// Handles `g2:*`, `v4m:*`, `gp_pv_panel_*`, `ui_my_groups`, `gmem:*`, and `abr::*` callbacks.
#[allow(clippy::too_many_arguments)]
pub async fn handle_gm2_callback(
    tg: &TgClient,
    store: &Store,
    owner_id: i64,
    cb_id: &str,
    chat_id: i64,
    msg_id: i64,
    uid: i64,
    data: &str,
) -> bool {
    if data == "ui_my_groups" {
        tg.answer_cb(cb_id, None, false).await;
        let groups = store.list_user_admin_groups(uid);
        if groups.is_empty() {
            let _ = tg
                .edit_html(chat_id, msg_id, "📭 شما در هیچ گروه فعالی مالک یا دارای مقام ثبت‌شده نیستید.", Some(vec![vec![InlineBtn::cb("🏠 منوی اصلی", "ui_main")]]))
                .await;
        } else {
            let btns: Vec<InlineBtn> = groups
                .into_iter()
                .map(|(gcid, title)| {
                    InlineBtn::cb(
                        format!("🛡 {}", truncate_str(if title.is_empty() { "گروه" } else { &title }, 24)),
                        format!("gp_pv_panel_{}", gcid),
                    )
                })
                .collect();
            let mut kb = tidy_inline_rows(btns, 1);
            kb.push(vec![InlineBtn::cb("🏠 منوی اصلی", "ui_main")]);
            let _ = tg.edit_html(chat_id, msg_id, "🛡 <b>گروه‌های قابل مدیریت شما:</b>", Some(kb)).await;
        }
        return true;
    }

    if let Some(rest) = data.strip_prefix("gp_pv_panel_") {
        if let Ok(gcid) = rest.parse::<i64>() {
            let rank = effective_rank(tg, store, gcid, uid, owner_id).await;
            if rank < RANK_MOD {
                tg.answer_cb(cb_id, Some("⛔ دسترسی ادمین ندارید."), true).await;
                return true;
            }
            tg.answer_cb(cb_id, None, false).await;
            let cfg = load_gm2(store, gcid);
            let _ = tg
                .edit_html(chat_id, msg_id, &format!("⚙️ <b>پنل مدیریت گروه</b> (<code>{}</code>)", gcid), Some(build_g2_home_kb(gcid, &cfg)))
                .await;
        }
        return true;
    }

    if data.starts_with("gmem:") {
        let gcid = data.split(':').nth(1).and_then(|s| s.parse::<i64>().ok()).unwrap_or(chat_id);
        let rank = effective_rank(tg, store, gcid, uid, owner_id).await;
        if rank < RANK_ADMIN {
            tg.answer_cb(cb_id, Some("⛔ فقط ادمین."), true).await;
            return true;
        }
        if data.contains(":clear:") {
            let _ = store.delete_ai_group_rules(gcid);
            tg.answer_cb(cb_id, Some("🗑 قوانین هوش مصنوعی گروه پاک شد."), false).await;
        } else {
            tg.answer_cb(cb_id, None, false).await;
        }
        return true;
    }

    if data.starts_with("abr::") {
        let rank = effective_rank(tg, store, chat_id, uid, owner_id).await;
        if rank < RANK_MOD {
            tg.answer_cb(cb_id, Some("⛔ دسترسی ندارید."), true).await;
            return true;
        }
        tg.answer_cb(cb_id, Some("✅ بررسی ثبت شد."), false).await;
        return true;
    }

    if let Some(rest) = data.strip_prefix("v4m:") {
        let parts: Vec<&str> = rest.split(':').collect();
        let sub = parts.first().copied().unwrap_or("");
        let gcid = parts.get(1).and_then(|s| s.parse::<i64>().ok()).unwrap_or(chat_id);
        let rank = effective_rank(tg, store, gcid, uid, owner_id).await;
        if rank < RANK_MOD {
            tg.answer_cb(cb_id, Some("⛔ فقط ادمین/ناظر گروه."), true).await;
            return true;
        }
        let mut cfg = load_gm2(store, gcid);
        match sub {
            "night" => {
                if cfg.night_start.is_empty() {
                    cfg.night_start = "00:00".to_string();
                    cfg.night_end = "07:00".to_string();
                    tg.answer_cb(cb_id, Some("🌙 قفل شبانه ۰ تا ۷ فعال شد."), false).await;
                } else {
                    cfg.night_start.clear();
                    cfg.night_end.clear();
                    tg.answer_cb(cb_id, Some("☀️ قفل شبانه خاموش شد."), false).await;
                }
                save_gm2(store, gcid, &cfg);
                let _ = tg.edit_html(chat_id, msg_id, &format!("🌙 وضعیت قفل شبانه (تهران): <b>{}</b>", if cfg.night_start.is_empty() { "خاموش" } else { "۰۰:۰۰ تا ۰۷:۰۰" }), Some(build_g2_home_kb(gcid, &cfg))).await;
            }
            "chan" => {
                tg.answer_cb(cb_id, None, false).await;
                let cur = if cfg.required_channel.is_empty() { "تنظیم نشده".to_string() } else { cfg.required_channel.clone() };
                let _ = tg.edit_html(chat_id, msg_id, &format!("📢 کانال اجباری فعلی: <code>{}</code>\n\nبرای تنظیم در گروه بنویسید: <code>تنظیم کانال @channel</code>\nبرای حذف: <code>حذف کانال</code>", html_escape(&cur)), Some(build_g2_home_kb(gcid, &cfg))).await;
            }
            "chdel" => {
                cfg.required_channel.clear();
                save_gm2(store, gcid, &cfg);
                tg.answer_cb(cb_id, Some("🗑 کانال اجباری حذف شد."), false).await;
            }
            "modlog" => {
                tg.answer_cb(cb_id, None, false).await;
                let logs = store.list_group_mod_log(gcid, 15);
                let mut out = String::from("📜 <b>آخرین اقدامات مدیریتی گروه:</b>\n\n");
                if logs.is_empty() {
                    out.push_str("موردی ثبت نشده است.");
                } else {
                    for (_, _, tuid, act, rsn, _) in logs {
                        out.push_str(&format!("• <code>{}</code> | <b>{}</b> ({})\n", tuid, html_escape(&act), html_escape(&rsn)));
                    }
                }
                let _ = tg.edit_html(chat_id, msg_id, &out, Some(build_g2_home_kb(gcid, &cfg))).await;
            }
            _ => tg.answer_cb(cb_id, None, false).await,
        }
        return true;
    }

    let Some(rest) = data.strip_prefix("g2:") else {
        return false;
    };
    let parts: Vec<&str> = rest.split(':').collect();
    let sub = parts.first().copied().unwrap_or("noop");
    if sub == "noop" {
        tg.answer_cb(cb_id, None, false).await;
        return true;
    }
    let gcid = parts.get(1).and_then(|s| s.parse::<i64>().ok()).unwrap_or(chat_id);
    let rank = effective_rank(tg, store, gcid, uid, owner_id).await;
    if rank < RANK_MOD {
        tg.answer_cb(cb_id, Some("⛔ فقط ادمین یا ناظر گروه."), true).await;
        return true;
    }
    let mut cfg = load_gm2(store, gcid);
    match sub {
        "home" => {
            tg.answer_cb(cb_id, None, false).await;
            let _ = tg.edit_html(chat_id, msg_id, "⚙️ <b>پنل مدیریت پیشرفته گروه (GM2)</b>", Some(build_g2_home_kb(gcid, &cfg))).await;
        }
        "locks" => {
            tg.answer_cb(cb_id, None, false).await;
            let _ = tg.edit_html(chat_id, msg_id, "🔒 <b>قفل‌های گروه (صفحه ۱ از ۲)</b>\n🔴 قفل | 🟢 آزاد", Some(build_g2_locks_kb(gcid, &cfg, 0))).await;
        }
        "locks2" => {
            tg.answer_cb(cb_id, None, false).await;
            let _ = tg.edit_html(chat_id, msg_id, "🔐 <b>قفل‌های گروه (صفحه ۲ از ۲)</b>\n🔴 قفل | 🟢 آزاد", Some(build_g2_locks_kb(gcid, &cfg, 1))).await;
        }
        "lk" => {
            let key = parts.get(2).copied().unwrap_or("");
            if GM2_LOCKS.iter().any(|(k, _)| *k == key) {
                let on = cfg.toggle_lock(key);
                save_gm2(store, gcid, &cfg);
                tg.answer_cb(cb_id, Some(if on { "🔴 قفل شد" } else { "🟢 باز شد" }), false).await;
                let pg = lock_page_of(key);
                let _ = tg.edit_html(chat_id, msg_id, &format!("🔒 <b>قفل‌های گروه (صفحه {} از ۲)</b>\n🔴 قفل | 🟢 آزاد", pg + 1), Some(build_g2_locks_kb(gcid, &cfg, pg))).await;
            }
        }
        "la" => {
            let turn_on = !cfg.is_locked("all");
            cfg.set_lock("all", turn_on);
            save_gm2(store, gcid, &cfg);
            tg.answer_cb(cb_id, Some(if turn_on { "🔴 کل گروه قفل شد" } else { "🟢 گروه باز شد" }), false).await;
            let _ = tg.edit_html(chat_id, msg_id, "⚙️ <b>پنل مدیریت پیشرفته گروه (GM2)</b>", Some(build_g2_home_kb(gcid, &cfg))).await;
        }
        "sec" => {
            tg.answer_cb(cb_id, None, false).await;
            let _ = tg.edit_html(chat_id, msg_id, "🛡 <b>امنیت، ضد فلود، ضد اتک و طول پیام</b>", Some(build_g2_sec_kb(gcid, &cfg))).await;
        }
        "tg" => {
            match parts.get(2).copied().unwrap_or("") {
                "flood" => cfg.flood_on = !cfg.flood_on,
                "attack" => cfg.anti_attack = !cfg.anti_attack,
                "welcome" => cfg.welcome_on = !cfg.welcome_on,
                _ => {}
            }
            save_gm2(store, gcid, &cfg);
            tg.answer_cb(cb_id, Some("✅ بروزرسانی شد"), false).await;
            let _ = tg.edit_html(chat_id, msg_id, "🛡 <b>امنیت، ضد فلود، ضد اتک و طول پیام</b>", Some(build_g2_sec_kb(gcid, &cfg))).await;
        }
        "fl" => {
            cfg.flood_limit = match cfg.flood_limit { 4 => 6, 6 => 8, 8 => 12, _ => 4 };
            save_gm2(store, gcid, &cfg);
            tg.answer_cb(cb_id, Some(&format!("سقف فلود: {}", cfg.flood_limit)), false).await;
            let _ = tg.edit_html(chat_id, msg_id, "🛡 <b>امنیت، ضد فلود، ضد اتک و طول پیام</b>", Some(build_g2_sec_kb(gcid, &cfg))).await;
        }
        "fw" => {
            cfg.flood_window = match cfg.flood_window { 5 => 8, 8 => 12, 12 => 20, _ => 5 };
            save_gm2(store, gcid, &cfg);
            tg.answer_cb(cb_id, Some(&format!("پنجره فلود: {}s", cfg.flood_window)), false).await;
            let _ = tg.edit_html(chat_id, msg_id, "🛡 <b>امنیت، ضد فلود، ضد اتک و طول پیام</b>", Some(build_g2_sec_kb(gcid, &cfg))).await;
        }
        "fm" => {
            cfg.flood_mute = match cfg.flood_mute { 60 => 300, 300 => 900, 900 => 3600, _ => 60 };
            save_gm2(store, gcid, &cfg);
            tg.answer_cb(cb_id, Some(&format!("سکوت فلود: {}s", cfg.flood_mute)), false).await;
            let _ = tg.edit_html(chat_id, msg_id, "🛡 <b>امنیت، ضد فلود، ضد اتک و طول پیام</b>", Some(build_g2_sec_kb(gcid, &cfg))).await;
        }
        "mn" => {
            cfg.min_chars = match cfg.min_chars { 0 => 3, 3 => 10, _ => 0 };
            save_gm2(store, gcid, &cfg);
            tg.answer_cb(cb_id, Some(&format!("حداقل طول: {}", cfg.min_chars)), false).await;
            let _ = tg.edit_html(chat_id, msg_id, "🛡 <b>امنیت، ضد فلود، ضد اتک و طول پیام</b>", Some(build_g2_sec_kb(gcid, &cfg))).await;
        }
        "mx" => {
            cfg.max_chars = match cfg.max_chars { 0 => 300, 300 => 800, 800 => 1500, _ => 0 };
            save_gm2(store, gcid, &cfg);
            tg.answer_cb(cb_id, Some(&format!("حداکثر طول: {}", cfg.max_chars)), false).await;
            let _ = tg.edit_html(chat_id, msg_id, "🛡 <b>امنیت، ضد فلود، ضد اتک و طول پیام</b>", Some(build_g2_sec_kb(gcid, &cfg))).await;
        }
        "mw" => {
            cfg.max_warns = match cfg.max_warns { 3 => 5, 5 => 7, _ => 3 };
            save_gm2(store, gcid, &cfg);
            tg.answer_cb(cb_id, Some(&format!("سقف اخطار: {}", cfg.max_warns)), false).await;
            let _ = tg.edit_html(chat_id, msg_id, "🛡 <b>امنیت، ضد فلود، ضد اتک و طول پیام</b>", Some(build_g2_sec_kb(gcid, &cfg))).await;
        }
        "wa" => {
            let idx = PUNISH_MODES.iter().position(|m| *m == cfg.action).unwrap_or(0);
            cfg.action = PUNISH_MODES[(idx + 1) % PUNISH_MODES.len()].to_string();
            save_gm2(store, gcid, &cfg);
            tg.answer_cb(cb_id, Some(&format!("مجازات قفل: {}", cfg.action)), false).await;
            let _ = tg.edit_html(chat_id, msg_id, "⚙️ <b>پنل مدیریت پیشرفته گروه (GM2)</b>", Some(build_g2_home_kb(gcid, &cfg))).await;
        }
        "fadd" | "fa" | "fmode" => {
            if sub == "fa" {
                cfg.force_add_on = !cfg.force_add_on;
                save_gm2(store, gcid, &cfg);
            } else if sub == "fmode" {
                cfg.force_add_mode = if cfg.force_add_mode == "new" { "all".to_string() } else { "new".to_string() };
                save_gm2(store, gcid, &cfg);
            }
            tg.answer_cb(cb_id, None, false).await;
            let kb = vec![
                vec![
                    InlineBtn::cb(format!("{} اد اجباری", if cfg.force_add_on { "🔴" } else { "🟢" }), format!("g2:fa:{}", gcid)),
                    InlineBtn::cb(format!("حالت: {}", cfg.force_add_mode), format!("g2:fmode:{}", gcid)),
                ],
                vec![InlineBtn::cb("🔙 بازگشت", format!("g2:home:{}", gcid))],
            ];
            let _ = tg.edit_html(chat_id, msg_id, &format!("👥 <b>تنظیمات اد اجباری</b>\nتعداد مورد نیاز: <b>{}</b>", cfg.force_add_n), Some(kb)).await;
        }
        "ranks" => {
            tg.answer_cb(cb_id, None, false).await;
            let list = store.list_gm2_ranks(gcid);
            let mut out = String::from("👑 <b>مقام‌های ثبت‌شده گروه:</b>\n\n");
            if list.is_empty() {
                out.push_str("مقام دستی ثبت نشده است.");
            } else {
                for (ruid, lv, exp) in list {
                    let exp_s = if exp > 0.0 { " (موقت)" } else { "" };
                    out.push_str(&format!("• <code>{}</code> — {}{}\n", ruid, rank_label(lv), exp_s));
                }
            }
            let _ = tg.edit_html(chat_id, msg_id, &out, Some(vec![vec![InlineBtn::cb("🔙 بازگشت", format!("g2:home:{}", gcid))]])).await;
        }
        "stats" | "stats7" | "statsall" => {
            tg.answer_cb(cb_id, None, false).await;
            let today = tehran_day_key(now_i64());
            let since = match sub {
                "stats" => Some(today),
                "stats7" => Some(format!("{}", now_i64() / 86400 - 7)),
                _ => None,
            };
            let rows = store.top_gm2_stats(gcid, since.as_deref(), 15);
            let mut out = format!("📊 <b>آمار فعالیت ({})</b>\n\n", match sub { "stats" => "امروز", "stats7" => "۷ روز", _ => "کل" });
            if rows.is_empty() {
                out.push_str("هنوز پیامی ثبت نشده است.");
            } else {
                for (i, (suid, cnt)) in rows.into_iter().enumerate() {
                    out.push_str(&format!("{}. <code>{}</code> — <b>{}</b> پیام\n", i + 1, suid, cnt));
                }
            }
            let kb = vec![
                vec![
                    InlineBtn::cb("امروز", format!("g2:stats:{}", gcid)),
                    InlineBtn::cb("۷ روز", format!("g2:stats7:{}", gcid)),
                    InlineBtn::cb("کل", format!("g2:statsall:{}", gcid)),
                ],
                vec![InlineBtn::cb("🔙 بازگشت", format!("g2:home:{}", gcid))],
            ];
            let _ = tg.edit_html(chat_id, msg_id, &out, Some(kb)).await;
        }
        _ => {
            tg.answer_cb(cb_id, None, false).await;
        }
    }
    true
}

/// Resolves a moderation target user ID from reply, `@username`, or numeric ID.
pub fn resolve_target_user(store: &Store, chat_id: i64, msg: &Message, arg: &str) -> Option<i64> {
    if let Some(ref rep) = msg.reply_to_message {
        if let Some(ref u) = rep.from {
            return Some(u.id);
        }
    }
    let tok = arg.split_whitespace().next()?.trim();
    if let Ok(id) = tok.parse::<i64>() {
        return Some(id);
    }
    if tok.starts_with('@') {
        return store.resolve_gm2_username(chat_id, tok);
    }
    None
}

/// Handles GM2 slash & Persian commands inside groups (returns `true` if handled).
pub async fn handle_gm2_command(
    tg: &TgClient,
    store: &Store,
    msg: &Message,
    owner_id: i64,
) -> bool {
    let chat_id = msg.chat.id;
    let body = msg.body().trim();
    if body.is_empty() {
        return false;
    }
    let low = body.to_lowercase();
    let uid = msg.from.as_ref().map(|u| u.id).unwrap_or(0);

    // Public commands in groups
    if matches!(low.as_str(), "/mytitle" | "لقب من") {
        let t = store.get_group_title(chat_id, uid).unwrap_or_else(|| "لقبی ثبت نشده است.".to_string());
        let _ = tg.send_html(chat_id, &format!("🏷 لقب شما: <b>{}</b>", html_escape(&t)), Some(msg.message_id), None).await;
        return true;
    }
    if matches!(low.as_str(), "/rules" | "قوانین") {
        let cfg = load_gm2(store, chat_id);
        let txt = if cfg.rules.is_empty() { "قوانینی ثبت نشده است." } else { &cfg.rules };
        let _ = tg.send_html(chat_id, &format!("📜 <b>قوانین گروه:</b>\n\n{}", html_escape(txt)), Some(msg.message_id), None).await;
        return true;
    }
    if matches!(low.as_str(), "/rank" | "مقام من") {
        let r = effective_rank(tg, store, chat_id, uid, owner_id).await;
        let _ = tg.send_html(chat_id, &format!("🎖 مقام شما: <b>{}</b>", rank_label(r)), Some(msg.message_id), None).await;
        return true;
    }
    if chat_id < 0 {
        if let Some(rest) = body.strip_prefix("قانون هوش مصنوعی:") {
            let rank = effective_rank(tg, store, chat_id, uid, owner_id).await;
            if rank < RANK_ADMIN {
                return true;
            }
            let _ = store.set_ai_group_rules(chat_id, rest.trim(), uid);
            let _ = tg.send_html(chat_id, "✅ قانون اختصاصی هوش مصنوعی این گروه ثبت شد.", Some(msg.message_id), None).await;
            return true;
        }
    }
    if matches!(low.as_str(), "/delairule" | "حذف قانون ai") && chat_id < 0 {
        let rank = effective_rank(tg, store, chat_id, uid, owner_id).await;
        if rank >= RANK_ADMIN {
            let _ = store.delete_ai_group_rules(chat_id);
            let _ = tg.send_html(chat_id, "🗑 قانون اختصاصی هوش مصنوعی گروه حذف شد.", Some(msg.message_id), None).await;
        }
        return true;
    }

    if chat_id >= 0 {
        return false;
    }

    let (cmd, rest) = match body.split_once(char::is_whitespace) {
        Some((a, b)) => (a.to_lowercase(), b.trim()),
        None => (low.clone(), ""),
    };
    let cmd_clean = cmd.split('@').next().unwrap_or(&cmd);

    let need_mod = matches!(
        cmd_clean,
        "/setup" | "/activate" | "فعال" | "/panel" | "/grouppanel" | "/settings" | "پنل"
            | "/lock" | "/unlock" | "قفل" | "باز"
            | "/warn" | "/unwarn" | "/clearwarns" | "اخطار"
            | "/mute" | "/unmute" | "سکوت"
            | "/ban" | "/unban" | "/kick" | "بن" | "کیک"
            | "/purge" | "/del" | "پاکسازی"
            | "/pin" | "/unpin" | "پین" | "انپین"
            | "/filter" | "/unfilter" | "/airule" | "/settitle" | "/deltitle"
            | "/gmem" | "/groupdump"
    ) || low.starts_with("تنظیم کانال")
        || low == "حذف کانال"
        || low.starts_with("تنظیم خوش‌آمد")
        || low.starts_with("ثبت قوانین")
        || low == "حذف قوانین"
        || low.starts_with("قفل شبانه")
        || low == "اتک"
        || low == "پایان اتک"
        || low.starts_with("پاسخ خودکار ");

    if !need_mod {
        return false;
    }
    let rank = effective_rank(tg, store, chat_id, uid, owner_id).await;
    if rank < RANK_MOD {
        let _ = tg.send_html(chat_id, "⛔ این دستور مخصوص مدیران/ناظران گروه است.", Some(msg.message_id), None).await;
        return true;
    }

    let mut cfg = load_gm2(store, chat_id);
    if matches!(cmd_clean, "/setup" | "/activate" | "فعال") {
        cfg.active = true;
        save_gm2(store, chat_id, &cfg);
        let title = msg.chat.title.as_deref().unwrap_or("");
        store.upsert_group_meta_only(chat_id, title, "", uid, 1, 0, 1, now_i64() as f64);
        let _ = tg.send_html(chat_id, "✅ مدیریت پیشرفته گروه (GM2 — ۳۶ قفل) فعال شد.", Some(msg.message_id), Some(build_g2_home_kb(chat_id, &cfg))).await;
        return true;
    }
    if matches!(cmd_clean, "/panel" | "/grouppanel" | "/settings" | "پنل") {
        let _ = tg.send_html(chat_id, "⚙️ <b>پنل مدیریت پیشرفته گروه (GM2)</b>", Some(msg.message_id), Some(build_g2_home_kb(chat_id, &cfg))).await;
        return true;
    }
    if matches!(cmd_clean, "/lock" | "قفل") && !rest.is_empty() {
        let target = rest.trim().to_lowercase();
        let matched = GM2_LOCKS
            .iter()
            .find(|(k, fa)| *k == target || fa.to_lowercase() == target)
            .map(|(k, _)| *k);
        if let Some(k) = matched {
            cfg.set_lock(k, true);
            save_gm2(store, chat_id, &cfg);
            let _ = tg.send_html(chat_id, &format!("🔴 قفل <b>{}</b> فعال شد.", html_escape(k)), Some(msg.message_id), None).await;
        }
        return true;
    }
    if matches!(cmd_clean, "/unlock" | "باز") && !rest.is_empty() {
        let target = rest.trim().to_lowercase();
        let matched = GM2_LOCKS
            .iter()
            .find(|(k, fa)| *k == target || fa.to_lowercase() == target)
            .map(|(k, _)| *k);
        if let Some(k) = matched {
            cfg.set_lock(k, false);
            save_gm2(store, chat_id, &cfg);
            let _ = tg.send_html(chat_id, &format!("🟢 قفل <b>{}</b> آزاد شد.", html_escape(k)), Some(msg.message_id), None).await;
        }
        return true;
    }
    if low == "اتک" {
        cfg.anti_attack = true;
        cfg.attack_until = now_i64() + 1800;
        save_gm2(store, chat_id, &cfg);
        let _ = tg.send_html(chat_id, "🚨 حالت ضد اتک به مدت ۳۰ دقیقه فعال شد.", Some(msg.message_id), None).await;
        return true;
    }
    if low == "پایان اتک" {
        cfg.anti_attack = false;
        cfg.attack_until = 0;
        save_gm2(store, chat_id, &cfg);
        let _ = tg.send_html(chat_id, "✅ حالت ضد اتک غیرفعال شد.", Some(msg.message_id), None).await;
        return true;
    }
    if let Some(ch) = body.strip_prefix("تنظیم کانال") {
        cfg.required_channel = ch.trim().to_string();
        save_gm2(store, chat_id, &cfg);
        let _ = tg.send_html(chat_id, &format!("📢 کانال اجباری روی <code>{}</code> تنظیم شد.", html_escape(&cfg.required_channel)), Some(msg.message_id), None).await;
        return true;
    }
    if low == "حذف کانال" {
        cfg.required_channel.clear();
        save_gm2(store, chat_id, &cfg);
        let _ = tg.send_html(chat_id, "🗑 کانال اجباری حذف شد.", Some(msg.message_id), None).await;
        return true;
    }
    if let Some(wt) = body.strip_prefix("تنظیم خوش‌آمد") {
        cfg.welcome_on = true;
        cfg.welcome_text = wt.trim().to_string();
        save_gm2(store, chat_id, &cfg);
        let _ = tg.send_html(chat_id, "✅ پیام خوش‌آمد ذخیره و فعال شد.", Some(msg.message_id), None).await;
        return true;
    }
    if let Some(rt) = body.strip_prefix("ثبت قوانین") {
        cfg.rules = rt.trim().to_string();
        save_gm2(store, chat_id, &cfg);
        let _ = tg.send_html(chat_id, "✅ قوانین گروه ثبت شد.", Some(msg.message_id), None).await;
        return true;
    }
    if low == "حذف قوانین" {
        cfg.rules.clear();
        save_gm2(store, chat_id, &cfg);
        let _ = tg.send_html(chat_id, "🗑 قوانین گروه حذف شد.", Some(msg.message_id), None).await;
        return true;
    }
    if let Some(spec) = body.strip_prefix("پاسخ خودکار ") {
        if let Some((trig, resp)) = spec.split_once('|').or_else(|| spec.split_once('=')) {
            store.set_gm2_reply(chat_id, trig, resp);
            let _ = tg.send_html(chat_id, "✅ پاسخ خودکار ثبت شد.", Some(msg.message_id), None).await;
            return true;
        }
    }
    if cmd_clean == "/airule" && !rest.is_empty() {
        let _ = store.set_ai_group_rules(chat_id, rest, uid);
        let _ = tg.send_html(chat_id, "✅ قانون اختصاصی هوش مصنوعی گروه ثبت شد.", Some(msg.message_id), None).await;
        return true;
    }
    if cmd_clean == "/settitle" && !rest.is_empty() {
        if let Some(tuid) = resolve_target_user(store, chat_id, msg, "") {
            store.set_group_title(chat_id, tuid, rest);
            let _ = tg.send_html(chat_id, &format!("🏷 لقب کاربر <code>{}</code> ثبت شد.", tuid), Some(msg.message_id), None).await;
        }
        return true;
    }
    if cmd_clean == "/deltitle" {
        if let Some(tuid) = resolve_target_user(store, chat_id, msg, rest) {
            store.del_group_title(chat_id, tuid);
            let _ = tg.send_html(chat_id, "🗑 لقب کاربر حذف شد.", Some(msg.message_id), None).await;
        }
        return true;
    }
    if cmd_clean == "/gmem" {
        let rules = store.get_ai_group_rules(chat_id).unwrap_or_else(|| "(تنظیم نشده)".to_string());
        let kb = vec![vec![InlineBtn::cb("🗑 پاکسازی قوانین AI گروه", format!("gmem:{}:clear:1", chat_id))]];
        let _ = tg.send_html(chat_id, &format!("🧠 <b>حافظه/قوانین گروه:</b>\n{}", html_escape(&rules)), Some(msg.message_id), Some(kb)).await;
        return true;
    }
    if matches!(cmd_clean, "/warn" | "اخطار") {
        if let Some(tuid) = resolve_target_user(store, chat_id, msg, rest) {
            let w = store.add_warn(chat_id, tuid);
            store.log_group_mod(chat_id, uid, tuid, "warn", rest);
            let _ = tg.send_html(chat_id, &format!("⚠️ اخطار {}/{} برای کاربر <code>{}</code> ثبت شد.", w, cfg.max_warns, tuid), Some(msg.message_id), None).await;
        }
        return true;
    }
    if matches!(cmd_clean, "/unwarn" | "/clearwarns") {
        if let Some(tuid) = resolve_target_user(store, chat_id, msg, rest) {
            store.clear_warns(chat_id, tuid);
            let _ = tg.send_html(chat_id, &format!("✅ اخطارهای کاربر <code>{}</code> پاک شد.", tuid), Some(msg.message_id), None).await;
        }
        return true;
    }
    if matches!(cmd_clean, "/mute" | "سکوت") {
        if let Some(tuid) = resolve_target_user(store, chat_id, msg, rest) {
            let dur = parse_duration_seconds(rest).unwrap_or(3600);
            let _ = tg.mute_member(chat_id, tuid, false, Some(now_i64() + dur)).await;
            store.log_group_mod(chat_id, uid, tuid, "mute", rest);
            let _ = tg.send_html(chat_id, &format!("🔇 کاربر <code>{}</code> سکوت شد.", tuid), Some(msg.message_id), None).await;
        }
        return true;
    }
    if matches!(cmd_clean, "/unmute") {
        if let Some(tuid) = resolve_target_user(store, chat_id, msg, rest) {
            let _ = tg.mute_member(chat_id, tuid, true, None).await;
            store.log_group_mod(chat_id, uid, tuid, "unmute", "");
            let _ = tg.send_html(chat_id, &format!("🔊 سکوت کاربر <code>{}</code> برداشته شد.", tuid), Some(msg.message_id), None).await;
        }
        return true;
    }
    if matches!(cmd_clean, "/ban" | "بن") {
        if let Some(tuid) = resolve_target_user(store, chat_id, msg, rest) {
            let _ = tg.ban_member(chat_id, tuid).await;
            store.log_group_mod(chat_id, uid, tuid, "ban", rest);
            let _ = tg.send_html(chat_id, &format!("🚫 کاربر <code>{}</code> بن شد.", tuid), Some(msg.message_id), None).await;
        }
        return true;
    }
    if matches!(cmd_clean, "/unban") {
        if let Some(tuid) = resolve_target_user(store, chat_id, msg, rest) {
            let _ = tg.unban_member(chat_id, tuid).await;
            store.log_group_mod(chat_id, uid, tuid, "unban", "");
            let _ = tg.send_html(chat_id, &format!("✅ بن کاربر <code>{}</code> برداشته شد.", tuid), Some(msg.message_id), None).await;
        }
        return true;
    }
    if matches!(cmd_clean, "/kick" | "کیک") {
        if let Some(tuid) = resolve_target_user(store, chat_id, msg, rest) {
            let _ = tg.ban_member(chat_id, tuid).await;
            let _ = tg.unban_member(chat_id, tuid).await;
            store.log_group_mod(chat_id, uid, tuid, "kick", rest);
            let _ = tg.send_html(chat_id, &format!("👢 کاربر <code>{}</code> اخراج شد.", tuid), Some(msg.message_id), None).await;
        }
        return true;
    }
    if matches!(cmd_clean, "/del") {
        if let Some(ref rep) = msg.reply_to_message {
            tg.delete(chat_id, rep.message_id).await;
            tg.delete(chat_id, msg.message_id).await;
        }
        return true;
    }
    if matches!(cmd_clean, "/unpin") {
        let _ = tg.call("unpinChatMessage", &json!({ "chat_id": chat_id })).await;
        return true;
    }
    false
}

pub fn handle_gm2_command_summary(store: &Store, chat_id: i64, cmd: &str) -> String {
    let logs = store.list_group_mod_log(chat_id, 30);
    let wanted = match cmd {
        "banlist" => "ban",
        "mutelist" => "mute",
        _ => "warn",
    };
    let lines: Vec<String> = logs
        .into_iter()
        .filter(|(_, _, _, act, _, _)| act.to_ascii_lowercase().contains(wanted))
        .take(15)
        .map(|(_, _, target, act, reason, ts)| {
            format!(
                "• <code>{}</code> | <b>{}</b> — {} (<i>{}</i>)",
                target,
                html_escape(&act),
                html_escape(&reason),
                html_escape(&ts)
            )
        })
        .collect();
    if lines.is_empty() {
        format!("ℹ️ موردی در فهرست <code>{}</code> این گروه ثبت نشده است.", html_escape(cmd))
    } else {
        format!("📋 <b>فهرست {}:</b>\n\n{}", html_escape(cmd), lines.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tg::User;

    fn mk_msg(text: &str) -> Message {
        Message {
            text: Some(text.to_string()),
            ..Default::default()
        }
    }

    #[test]
    fn test_all_36_gm2_locks_and_detection() {
        assert_eq!(GM2_LOCKS.len(), 36);
        let mut cfg = Gm2Config::default();

        cfg.set_lock("link", true);
        assert_eq!(detect_violated_lock(&mk_msg("check https://example.com"), &cfg, &[], false), Some("link"));
        cfg.set_lock("link", false);

        cfg.set_lock("english", true);
        assert_eq!(detect_violated_lock(&mk_msg("hello"), &cfg, &[], false), Some("english"));
        assert_eq!(detect_violated_lock(&mk_msg("سلام"), &cfg, &[], false), None);
        cfg.set_lock("english", false);

        cfg.set_lock("persian", true);
        assert_eq!(detect_violated_lock(&mk_msg("سلام"), &cfg, &[], false), Some("persian"));
        cfg.set_lock("persian", false);

        cfg.set_lock("russian", true);
        assert_eq!(detect_violated_lock(&mk_msg("привет"), &cfg, &[], false), Some("russian"));
        cfg.set_lock("russian", false);

        cfg.set_lock("chinese", true);
        assert_eq!(detect_violated_lock(&mk_msg("你好"), &cfg, &[], false), Some("chinese"));
        cfg.set_lock("chinese", false);

        cfg.set_lock("phone", true);
        assert_eq!(detect_violated_lock(&mk_msg("09123456789"), &cfg, &[], false), Some("phone"));
        cfg.set_lock("phone", false);

        cfg.set_lock("badwords", true);
        assert_eq!(detect_violated_lock(&mk_msg("تو خیلی fuck هستی"), &cfg, &[], false), Some("badwords"));
        assert_eq!(detect_violated_lock(&mk_msg("کلمه_ممنوع"), &cfg, &["کلمه_ممنوع".to_string()], false), Some("badwords"));
        cfg.set_lock("badwords", false);

        cfg.set_lock("edit", true);
        assert_eq!(detect_violated_lock(&mk_msg("edited"), &cfg, &[], true), Some("edit"));
        assert_eq!(detect_violated_lock(&mk_msg("normal"), &cfg, &[], false), None);
        cfg.set_lock("edit", false);

        cfg.set_lock("inline", true);
        let inline_msg = Message { via_bot: Some(User { id: 9, is_bot: true, ..Default::default() }), ..Default::default() };
        assert_eq!(detect_violated_lock(&inline_msg, &cfg, &[], false), Some("inline"));
        cfg.set_lock("inline", false);

        cfg.set_lock("all", true);
        assert_eq!(detect_violated_lock(&mk_msg("anything"), &cfg, &[], false), Some("all"));
    }

    #[test]
    fn test_tehran_night_lock_wraparound() {
        // 23:30 Tehran == 20:00 UTC
        let utc_20 = 20 * 3600;
        assert!(is_night_lock_active("23:00", "07:00", utc_20));
        assert!(!is_night_lock_active("01:00", "05:00", utc_20));
        // 02:30 Tehran == 23:00 UTC
        let utc_23 = 23 * 3600;
        assert!(is_night_lock_active("23:00", "07:00", utc_23));
        assert!(is_night_lock_active("01:00", "05:00", utc_23));
        // 12:00 Tehran == 08:30 UTC
        let utc_830 = 8 * 3600 + 30 * 60;
        assert!(!is_night_lock_active("23:00", "07:00", utc_830));
    }

    #[test]
    fn test_ranks_flood_and_auto_replies() {
        let store = Store::open_memory().unwrap();
        let cid = -100555;
        store.set_gm2_rank(cid, 42, RANK_ADMIN, 0.0);
        assert_eq!(store.get_gm2_rank(cid, 42), RANK_ADMIN);
        // Expired rank returns 0
        store.set_gm2_rank(cid, 43, RANK_MOD, 100.0);
        assert_eq!(store.get_gm2_rank(cid, 43), 0);

        store.set_gm2_reply(cid, "سلام", "علیک سلام دوست عزیز!");
        assert_eq!(store.match_gm2_reply(cid, "سلام").as_deref(), Some("علیک سلام دوست عزیز!"));
        assert!(store.del_gm2_reply(cid, "سلام"));
        assert!(store.match_gm2_reply(cid, "سلام").is_none());

        assert!(!check_flood(cid, 7, 2, 10, 100));
        assert!(!check_flood(cid, 7, 2, 10, 101));
        assert!(check_flood(cid, 7, 2, 10, 102));
    }
}
