//! Full Group Management v2:
//! - Caption-aware locks (link, forward, @id, sticker, gif, photo, video, voice,
//!   audio, file, badwords, custom filters, lock_all)
//! - Unified warn limit & punishment (mute / kick / ban + week duration parser!)
//! - Global ghost-ban strictly restricted to bot admin / owner (never mere group admins!)
//! - Recursion-safe group message purge & Persian admin triggers

use crate::db::{GroupSettings, Store};
use crate::innovations::normalize_digits;
use crate::tg::{html_escape, InlineBtn, Keyboard, Message, TgClient};
use regex::Regex;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

const BAD_WORDS: &[&str] = &["فحش_تست"];

pub fn now_i64() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Parses mute durations like `10m`, `2h`, `3d`, `2w`, `۲ هفته`, `۳۰ دقیقه`.
pub fn parse_duration_seconds(raw: &str) -> Option<i64> {
    let s = normalize_digits(raw).to_lowercase();
    static DUR_RE: OnceLock<Regex> = OnceLock::new();
    let re = DUR_RE.get_or_init(|| {
        Regex::new(r"(\d+)\s*(w|week|weeks|هفته|d|day|days|روز|h|hr|hrs|hour|hours|ساعت|m|min|mins|minute|minutes|دقیقه)").unwrap()
    });
    let mut total = 0i64;
    for cap in re.captures_iter(&s) {
        let n: i64 = cap[1].parse().ok()?;
        let mult = match &cap[2] {
            "w" | "week" | "weeks" | "هفته" => 7 * 86400,
            "d" | "day" | "days" | "روز" => 86400,
            "h" | "hr" | "hrs" | "hour" | "hours" | "ساعت" => 3600,
            _ => 60,
        };
        total = total.saturating_add(n.saturating_mul(mult));
    }
    if total > 0 { Some(total) } else { None }
}

pub fn has_link(text: &str) -> bool {
    static LINK_RE: OnceLock<Regex> = OnceLock::new();
    let re = LINK_RE.get_or_init(|| Regex::new(r"(?i)(?:https?://|t\.me/|www\.)\S+").unwrap());
    re.is_match(text)
}

pub fn has_mention(text: &str) -> bool {
    static M_RE: OnceLock<Regex> = OnceLock::new();
    let re = M_RE.get_or_init(|| Regex::new(r"@[A-Za-z0-9_]{3,}").unwrap());
    re.is_match(text)
}

/// Returns `true` when the message violated an active group lock and was deleted.
pub async fn enforce_group_locks(
    tg: &TgClient,
    store: &Store,
    msg: &Message,
    owner_id: i64,
) -> bool {
    if msg.chat.kind == "private" {
        return false;
    }
    let Some(ref user) = msg.from else { return false };
    if user.id == owner_id || store.is_admin_user(user.id, owner_id) {
        return false;
    }
    let gs = store.get_group(msg.chat.id, msg.chat.title.as_deref().unwrap_or(""));
    if !gs.is_active {
        return false;
    }
    if tg.is_admin(msg.chat.id, user.id).await {
        return false;
    }

    let body = msg.body();
    let low = body.to_lowercase();
    let filters = store.list_filters(msg.chat.id);

    let violated = gs.lock_all
        || (gs.lock_forward && msg.is_forwarded())
        || (gs.lock_sticker && msg.sticker.is_some())
        || (gs.lock_gif && msg.animation.is_some())
        || (gs.lock_photo && msg.photo.is_some())
        || (gs.lock_video && msg.video.is_some())
        || (gs.lock_voice && msg.voice.is_some())
        || (gs.lock_audio && msg.audio.is_some())
        || (gs.lock_file && msg.document.is_some())
        || (gs.lock_link && !body.is_empty() && has_link(body))
        || (gs.lock_id && !body.is_empty() && has_mention(body))
        || (gs.lock_badwords && !body.is_empty() && BAD_WORDS.iter().any(|w| low.contains(w)))
        || (!body.is_empty() && filters.iter().any(|f| !f.is_empty() && low.contains(f)));

    if violated {
        tg.delete(msg.chat.id, msg.message_id).await;
        return true;
    }
    false
}

pub fn build_group_panel_kb(chat_id: i64, gs: &GroupSettings) -> Keyboard {
    let icon = |b: bool| if b { "🔴" } else { "🟢" };
    vec![
        vec![
            InlineBtn::cb(format!("{} لینک", icon(gs.lock_link)), format!("gp_tog_link_{}", chat_id)),
            InlineBtn::cb(format!("{} فوروارد", icon(gs.lock_forward)), format!("gp_tog_fwd_{}", chat_id)),
        ],
        vec![
            InlineBtn::cb(format!("{} آیدی/@", icon(gs.lock_id)), format!("gp_tog_id_{}", chat_id)),
            InlineBtn::cb(format!("{} استیکر", icon(gs.lock_sticker)), format!("gp_tog_stk_{}", chat_id)),
        ],
        vec![
            InlineBtn::cb(format!("{} گیف", icon(gs.lock_gif)), format!("gp_tog_gif_{}", chat_id)),
            InlineBtn::cb(format!("{} عکس", icon(gs.lock_photo)), format!("gp_tog_pic_{}", chat_id)),
        ],
        vec![
            InlineBtn::cb(format!("{} ویدیو", icon(gs.lock_video)), format!("gp_tog_vid_{}", chat_id)),
            InlineBtn::cb(format!("{} وویس", icon(gs.lock_voice)), format!("gp_tog_voc_{}", chat_id)),
        ],
        vec![
            InlineBtn::cb(format!("{} فایل", icon(gs.lock_file)), format!("gp_tog_fil_{}", chat_id)),
            InlineBtn::cb(format!("{} کل چت", icon(gs.lock_all)), format!("gp_tog_all_{}", chat_id)),
        ],
        vec![
            InlineBtn::cb(format!("{} هوش مصنوعی گروه", icon(!gs.ai_group_enabled)), format!("gp_tog_ai_{}", chat_id)),
            InlineBtn::cb("✖️ بستن", format!("gp_cls_{}", chat_id)),
        ],
    ]
}

pub fn toggle_group_lock(store: &Store, chat_id: i64, key: &str) -> GroupSettings {
    let mut gs = store.get_group(chat_id, "");
    match key {
        "link" => gs.lock_link = !gs.lock_link,
        "fwd" => gs.lock_forward = !gs.lock_forward,
        "id" => gs.lock_id = !gs.lock_id,
        "stk" => gs.lock_sticker = !gs.lock_sticker,
        "gif" => gs.lock_gif = !gs.lock_gif,
        "pic" => gs.lock_photo = !gs.lock_photo,
        "vid" => gs.lock_video = !gs.lock_video,
        "voc" => gs.lock_voice = !gs.lock_voice,
        "fil" => gs.lock_file = !gs.lock_file,
        "all" => gs.lock_all = !gs.lock_all,
        "ai" => gs.ai_group_enabled = !gs.ai_group_enabled,
        _ => {}
    }
    store.upsert_group_settings(&gs);
    gs
}

pub async fn handle_group_admin_text(
    tg: &TgClient,
    store: &Store,
    msg: &Message,
    owner_id: i64,
) -> bool {
    let Some(ref user) = msg.from else { return false };
    let chat_id = msg.chat.id;
    let text = msg.body().trim();
    let low = text.to_lowercase();

    if matches!(text, "فعال" | "فعالسازی" | "/setup" | "/activate") {
        if !(user.id == owner_id || tg.is_admin(chat_id, user.id).await) {
            let _ = tg.send_html(chat_id, "⛔ فقط ادمین گروه می‌تواند مدیریت گروه را فعال کند.", Some(msg.message_id), None).await;
            return true;
        }
        let mut gs = store.get_group(chat_id, msg.chat.title.as_deref().unwrap_or(""));
        gs.title = msg.chat.title.clone().unwrap_or_default();
        gs.owner_id = user.id;
        gs.is_active = true;
        gs.last_active = now_i64() as f64;
        store.upsert_group_settings(&gs);
        let _ = tg
            .send_html(
                chat_id,
                "✅ <b>مدیریت گروه فعال شد!</b>\nبرای دیدن قفل‌ها و تنظیمات بنویسید: <code>پنل</code>",
                Some(msg.message_id),
                Some(build_group_panel_kb(chat_id, &gs)),
            )
            .await;
        return true;
    }

    if matches!(low.as_str(), "پنل" | "/panel" | "تنظیمات" | "/settings") && chat_id < 0 {
        if !(user.id == owner_id || tg.is_admin(chat_id, user.id).await) {
            let _ = tg.send_html(chat_id, "⛔ این پنل ویژه ادمین‌های گروه است.", Some(msg.message_id), None).await;
            return true;
        }
        let gs = store.get_group(chat_id, msg.chat.title.as_deref().unwrap_or(""));
        let _ = tg
            .send_html(
                chat_id,
                &format!("⚙️ <b>پنل مدیریت گروه «{}»</b>\n🔴 قفل  |  🟢 آزاد\nسقف اخطار: <b>{}</b> ({})", html_escape(&gs.title), gs.max_warns, html_escape(&gs.warn_punishment)),
                Some(msg.message_id),
                Some(build_group_panel_kb(chat_id, &gs)),
            )
            .await;
        return true;
    }

    let is_grp_adm = user.id == owner_id || store.is_admin_user(user.id, owner_id) || tg.is_admin(chat_id, user.id).await;
    if !is_grp_adm {
        return false;
    }

    let reply_uid = msg.reply_to_message.as_ref().and_then(|r| r.from.as_ref()).map(|u| u.id);

    if matches!(low.as_str(), "اخطار" | "/warn") {
        let Some(tid) = reply_uid else { return false };
        if tid == owner_id || tg.is_admin(chat_id, tid).await {
            let _ = tg.send_html(chat_id, "❌ نمی‌توان به ادمین اخطار داد.", Some(msg.message_id), None).await;
            return true;
        }
        let gs = store.get_group(chat_id, "");
        let w = store.add_warn(chat_id, tid);
        if w >= gs.max_warns {
            store.clear_warns(chat_id, tid);
            match gs.warn_punishment.as_str() {
                "ban" | "kick" => {
                    let _ = tg.ban_member(chat_id, tid).await;
                    let _ = tg.send_html(chat_id, &format!("🚫 کاربر <code>{}</code> به سقف اخطار ({}) رسید و اخراج/بن شد.", tid, gs.max_warns), Some(msg.message_id), None).await;
                }
                _ => {
                    let _ = tg.mute_member(chat_id, tid, false, Some(now_i64() + 86400)).await;
                    let _ = tg.send_html(chat_id, &format!("🔇 کاربر <code>{}</code> به سقف اخطار ({}) رسید و ۲۴ ساعت سکوت شد.", tid, gs.max_warns), Some(msg.message_id), None).await;
                }
            }
        } else {
            let _ = tg.send_html(chat_id, &format!("⚠️ اخطار <b>{}</b> از <b>{}</b> برای کاربر <code>{}</code> ثبت شد.", w, gs.max_warns, tid), Some(msg.message_id), None).await;
        }
        return true;
    }

    if low.starts_with("سکوت") || low.starts_with("میوت") || low.starts_with("/mute") {
        let Some(tid) = reply_uid else { return false };
        if tid == owner_id || tg.is_admin(chat_id, tid).await {
            let _ = tg.send_html(chat_id, "❌ نمی‌توان ادمین را سکوت کرد.", Some(msg.message_id), None).await;
            return true;
        }
        let dur = parse_duration_seconds(text).unwrap_or(3600);
        let _ = tg.mute_member(chat_id, tid, false, Some(now_i64() + dur)).await;
        let _ = tg.send_html(chat_id, &format!("🔇 کاربر <code>{}</code> به مدت {} دقیقه سکوت شد.", tid, (dur / 60).max(1)), Some(msg.message_id), None).await;
        return true;
    }

    if matches!(low.as_str(), "آزاد" | "لغو سکوت" | "/unmute") {
        if let Some(tid) = reply_uid {
            let _ = tg.mute_member(chat_id, tid, true, None).await;
            let _ = tg.send_html(chat_id, &format!("🔊 سکوت کاربر <code>{}</code> برداشته شد.", tid), Some(msg.message_id), None).await;
            return true;
        }
    }

    if matches!(low.as_str(), "بن" | "اخراج" | "/ban") {
        if let Some(tid) = reply_uid {
            if tid == owner_id || tg.is_admin(chat_id, tid).await {
                let _ = tg.send_html(chat_id, "❌ نمی‌توان ادمین را بن کرد.", Some(msg.message_id), None).await;
                return true;
            }
            let _ = tg.ban_member(chat_id, tid).await;
            let _ = tg.send_html(chat_id, &format!("🚫 کاربر <code>{}</code> از گروه اخراج شد.", tid), Some(msg.message_id), None).await;
            return true;
        }
    }

    if matches!(low.as_str(), "پاکسازی" | "/purge") {
        if let Some(tid) = reply_uid {
            if tid == owner_id || tg.is_admin(chat_id, tid).await {
                let _ = tg.send_html(chat_id, "❌ پیام‌های ادمین قابل پاکسازی نیست.", Some(msg.message_id), None).await;
                return true;
            }
            let mids = store.take_user_group_msg_ids(chat_id, tid, 150);
            let cnt = mids.len();
            for mid in mids {
                tg.delete(chat_id, mid).await;
            }
            let _ = tg.send_html(chat_id, &format!("🧹 تعداد <b>{}</b> پیام از کاربر <code>{}</code> پاکسازی شد.", cnt, tid), Some(msg.message_id), None).await;
            return true;
        }
    }

    if matches!(low.as_str(), "پین" | "سنجاق" | "/pin") {
        if let Some(ref rep) = msg.reply_to_message {
            let _ = tg.pin_message(chat_id, rep.message_id).await;
            let _ = tg.send_html(chat_id, "📌 پیام سنجاق شد.", Some(msg.message_id), None).await;
            return true;
        }
    }

    if let Some(word) = text.strip_prefix("فیلتر ").or_else(|| text.strip_prefix("/filter ")) {
        store.add_filter(chat_id, word);
        let _ = tg.send_html(chat_id, &format!("🚫 کلمه <code>{}</code> به فیلتر گروه اضافه شد.", html_escape(word.trim())), Some(msg.message_id), None).await;
        return true;
    }

    if let Some(word) = text.strip_prefix("حذف فیلتر ").or_else(|| text.strip_prefix("/unfilter ")) {
        store.del_filter(chat_id, word);
        let _ = tg.send_html(chat_id, &format!("✅ کلمه <code>{}</code> از فیلتر گروه حذف شد.", html_escape(word.trim())), Some(msg.message_id), None).await;
        return true;
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_week_duration_and_links() {
        assert_eq!(parse_duration_seconds("۲ هفته"), Some(14 * 86400));
        assert_eq!(parse_duration_seconds("1w 2h"), Some(7 * 86400 + 7200));
        assert_eq!(parse_duration_seconds("30m"), Some(1800));
        assert!(has_link("check https://example.com"));
        assert!(has_link("join t.me/test"));
        assert!(has_mention("hi @amir_test"));
    }
}
