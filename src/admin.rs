//! Owner/Admin panel, central RBAC, DB backup (active `db_path`), spam-shield
//! controls, release notes, and strictly owner-only `/sh` terminal.

use crate::cloud_db::CloudDb;
use crate::config::Config;
use crate::db::Store;
use crate::security::scrub_secrets_text;
use crate::spam::{SpamConfig, SpamGuard};
use crate::tg::{html_escape, InlineBtn, Keyboard, TgClient};
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::process::Command;

pub const RELEASE_NOTES: &[(&str, &str, &str)] = &[
    (
        "2026-12-20-major-audit-fix",
        "2026-12-20",
        "بازبینی کامل امنیتی، دیتابیس، کلاستر، ربات دوم، هسته و رسانه.",
    ),
    (
        "2026-12-21-rust-v7-and-innovations",
        "2026-12-21",
        "نسخه ماژولار Rust v7.0 با دیتابیس واقعی SQLite + چند دیتابیس ابری، ضداسپم بن خاموش موقت خودکار، کارت و دکمه‌های اختصاصی هر ارز، هشدار قیمت، تحلیل حباب طلا/اختلاف دلار و تتر، خلاصه روزانه، محاسبه دونگ و قسط وام و تایمر تمرکز.",
    ),
    (
        "2026-12-21-v7.4.0-achaemenid-banners",
        "2026-12-21",
        "بازطراحی کامل بنرهای قیمت نسخه Rust v7.4.0 با ابعاد ۱۵۳۶×۱۰۲۴، قاب سه‌بعدی هخامنشی و نشان فروهر، پس‌زمینه مات اسکناس دلار و خزانه اختصاصی هر ارز پشت شیشه نیمه‌شفاف، تایپوگرافی فارسی روان و تفکیک کامل طلای ۱۸ عیار از انس جهانی.",
    ),
    (
        "2026-12-21-v7.5.0-mtproto-2gb",
        "2026-12-21",
        "فعال‌سازی موتور نیتیو MTProto در نسخه Rust v7.5.0 با شناسه اختصاصی برای هر دو ربات جهت ارسال مستقیم فایل‌ها و ویدیوهای بالای ۵۰ مگابایت تا سقف ۲ گیگابایت بدون نیاز به سرور جداگانه.",
    ),
    (
        "2026-12-21-v8.0.0-agent-core-v3",
        "2026-12-21",
        "نسخه Rust v8.0.0: بازنویسی کامل هسته دستیار هوشمند (نسل ۳) با مسیر فوق‌سریع ریاضی/تاریخ/تبدیل واحد، حافظه شخصی ماندگار (/memory)، تغییر شخصیت و لحن (/persona)، تحقیق عمیق چندمنبعی (/deep)، خلاصه‌ساز فوری لینک و متن (/tldr)، روتین‌های یک‌کلیکی (/routine)، مدار محافظ ابزارها و داشبورد سلامت (/corehealth).",
    ),
    (
        "2026-12-21-v8.1.0-minimal-persian-heritage-banners",
        "2026-12-21",
        "نسخه Rust v8.1.0: بازطراحی مینیمال، خلوت و هماهنگ بنرهای قیمت با نمادهای تمام دوره‌های تاریخ ایران (عیلامی، هخامنشی، اشکانی، ساسانی، سلجوقی و تیموری، صفوی، زندیه و قاجار و ایران معاصر)، پالت رنگی تیره و متعادل اختصاصی برای هر ارز، حذف شلوغی کادرها و قاب خطوط طلایی ظریف با پس‌زمینه مات هماهنگ.",
    ),
    (
        "2026-12-22-v9.0.0-clarify-and-self-forging-tools",
        "2026-12-22",
        "نسخه Rust v9.0.0 (هسته نسل ۴): شفاف‌سازی هوشمند تعاملی (Clarify) با دکمه‌های تمام‌عرض انتخاب و انصراف + ادامه خودکار با کلیک یا ریپلای، کارت وضعیت زنده با دکمه لغو فوری، و موتور خودکار ساخت و اجرای امن ابزارهای جدید توسط ایجنت (با سندباکس ایزوله، ساخت و ارسال فایل/نمودار، خواندن امن وب و مدیریت با /tools).",
    ),
    (
        "2026-12-22-v9.1.0-html-fix-and-safe-self-extension",
        "2026-12-22",
        "نسخه Rust v9.1.0 (هسته نسل ۴.۱): رفع کامل باگ نمایش تگ‌های خام و غیرمجاز مانند <h>، <h1>..<h6>، <p> و <br> در پاسخ‌ها (تبدیل تمیز به قالب استاندارد تلگرام با حفظ کامل بلوک‌های کد) + قابلیت افزودن ابزارهای جدید به ایجنت با دستور مستقیم کاربر یا /addtool همراه با ممیزی امنیتی ۵لایه و کلیدواژه‌های یادآوری خودکار.",
    ),
    (
        "2026-12-23-v9.2.0-decisions-fulltools-multimsg",
        "2026-12-23",
        "نسخه Rust v9.2.0 (هسته نسل ۴.۲): رفع کامل باگ ارسال چند پیام مجزا (پشتیبانی بومی از آرایه چندپیامی، ادغام تمام پاسخ‌ها و ابزار send_chat_message)، موتور تصمیم‌گیری هوشمند نسل جدید برای انتخاب دقیق از میان تمام ابزارهای ربات، دسترسی ۱۰۰٪ ایجنت به ۳۲+ ابزار داخلی و تمام ابزارهای خودساخته، و دروازه ابزارسازی خودکار هنگام نبود قابلیت.",
    ),
    (
        "2026-12-23-v9.3.0-stability-decisions-bot2-premium",
        "2026-12-23",
        "نسخه Rust v9.3.0 (هسته نسل ۴.۳): رفع قطعی مشکل پاسخ‌ندادن و تاخیر (سوئیچ خودکار چندمدلی با مدار محافظ و Cooldown)، تثبیت موتور تصمیم‌گیری هوشمند همراه با فال‌بک آنی و دستور تست /coredecide، و پیاده‌سازی کامل تمام قابلیت‌های پریمیوم بات دوم و ۶ پک ایموجی پریمیوم ایرانی (تزیین خودکار متن و دکمه‌ها، استریم زنده با دکمه توقف، واکنش ایموجی پریمیوم، چک‌لیست تعاملی، پیام غنی، دکمه کپی یک‌ضربه، حالت مهمان و داشبورد /b2premium).",
    ),
];

pub fn build_admin_panel_kb() -> Keyboard {
    vec![
        vec![InlineBtn::cb("📊 آمار و وضعیت", "adm_stats"), InlineBtn::cb("🌐 کلاستر", "adm_cluster")],
        vec![InlineBtn::cb("🛡 لیست اسپم (موقت)", "adm_spamlist"), InlineBtn::cb("💾 بکاپ دیتابیس", "adm_backup_db")],
        vec![InlineBtn::cb("📈 آمار هسته", "adm_corestat"), InlineBtn::cb("🩺 سلامت هسته v4.3", "adm_corehealth")],
        vec![InlineBtn::cb("👑 پریمیوم بات ۲", "adm_b2premium"), InlineBtn::cb("🆕 آخرین آپدیت", "adm_whatsnew")],
        vec![InlineBtn::cb("🏠 منوی اصلی", "ui_main")],
    ]
}

pub async fn handle_admin_callback(
    tg: &TgClient,
    cfg: &Config,
    store: &Store,
    cloud: &CloudDb,
    spam: &SpamGuard,
    cb_id: &str,
    chat_id: i64,
    msg_id: i64,
    uid: i64,
    data: &str,
) -> bool {
    if !data.starts_with("adm_") {
        return false;
    }
    if !store.is_admin_user(uid, cfg.owner_id) {
        tg.answer_cb(cb_id, Some("⛔ دسترسی ویژه مدیریت ربات است."), true).await;
        return true;
    }

    if let Some(rest) = data.strip_prefix("adm_tgb_unban_") {
        if let Ok(t_uid) = rest.parse::<i64>() {
            store.clear_temp_ghost_ban(t_uid);
            spam.reset_user(t_uid);
            tg.answer_cb(cb_id, Some("✅ بن موقت برداشته شد."), false).await;
            let _ = tg.edit_html(chat_id, msg_id, &format!("✅ بن خاموش موقت کاربر <code>{}</code> برداشته شد.", t_uid), None).await;
        }
        return true;
    }
    if let Some(rest) = data.strip_prefix("adm_tgb_perm_") {
        if let Ok(t_uid) = rest.parse::<i64>() {
            if t_uid == cfg.owner_id || store.is_admin_user(t_uid, cfg.owner_id) {
                tg.answer_cb(cb_id, Some("⛔ مالک/ادمین قابل بن نیست."), true).await;
                return true;
            }
            store.clear_temp_ghost_ban(t_uid);
            store.ghost_ban_permanent(t_uid, "ارتقا از بن اسپم موقت", uid, cfg.owner_id);
            tg.answer_cb(cb_id, Some("♾ به بن خاموش دائمی منتقل شد."), false).await;
            let _ = tg.edit_html(chat_id, msg_id, &format!("♾ کاربر <code>{}</code> به بن خاموش دائمی افزوده شد.", t_uid), None).await;
        }
        return true;
    }

    match data {
        "adm_stats" | "adm_panel" => {
            tg.answer_cb(cb_id, None, false).await;
            let (u, g, b, d) = store.counts();
            let mt_s = if cfg.mtproto_enabled {
                format!("🟢 فعال (تا {} MB)", cfg.max_upload_mb)
            } else {
                "⚪ غیرفعال".to_string()
            };
            let txt = format!(
                "👑 <b>پنل مدیریت Amir Tools (Rust v9.3.0)</b>\n\n👥 کاربران: <b>{}</b>\n🛡 گروه‌های فعال: <b>{}</b>\n🚫 مسدود: <b>{}</b>\n📥 کل دانلودها: <b>{}</b>\n🚀 ارسال >50MB (MTProto): <b>{}</b>\n🧠 هسته هوشمند: <b>Core v4.3</b>\n🤖 نمونه: <b>{}</b>",
                u, g, b, d, mt_s, if cfg.is_bot2 { "Bot 2 (Premium)" } else { "Bot 1" }
            );
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(build_admin_panel_kb())).await;
        }
        "adm_b2premium" => {
            tg.answer_cb(cb_id, None, false).await;
            let txt = crate::premium::build_b2premium_dashboard(cfg.is_bot2, store);
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(build_admin_panel_kb())).await;
        }
        "adm_cluster" => {
            tg.answer_cb(cb_id, None, false).await;
            let txt = cloud.cluster_status_text().await;
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(build_admin_panel_kb())).await;
        }
        "adm_corestat" => {
            tg.answer_cb(cb_id, None, false).await;
            let txt = store.core_stats_text();
            let _ = tg.edit_html(chat_id, msg_id, &html_escape(&txt), Some(build_admin_panel_kb())).await;
        }
        "adm_corehealth" => {
            tg.answer_cb(cb_id, None, false).await;
            let txt = crate::ai::core_health_report_text(store);
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(build_admin_panel_kb())).await;
        }
        "adm_spamlist" => {
            tg.answer_cb(cb_id, None, false).await;
            let rows = store.list_temp_ghost_bans(20);
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
            let txt = if rows.is_empty() {
                "📭 هیچ کاربری در بن خاموش موقت ضداسپم نیست.".to_string()
            } else {
                let mut s = String::from("🛡 <b>لیست بن خاموش موقت ضداسپم:</b>\n\n");
                for r in rows {
                    let rem = ((r.until_ts - now + 59) / 60).max(1);
                    s.push_str(&format!("• <code>{}</code> | باقی‌مانده: <b>{} دقیقه</b> | تکرار: {} | {}\n", r.user_id, rem, r.hits, html_escape(&r.reason)));
                }
                s
            };
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(build_admin_panel_kb())).await;
        }
        "adm_backup_db" => {
            if uid != cfg.owner_id {
                tg.answer_cb(cb_id, Some("⛔ فقط مالک اصلی مجاز است."), true).await;
                return true;
            }
            tg.answer_cb(cb_id, Some("💾 در حال ارسال فایل دیتابیس..."), false).await;
            if store.db_path.is_file() {
                let _ = tg
                    .send_file(chat_id, "sendDocument", "document", &store.db_path, "backup.db", "💾 پشتیبان دیتابیس SQLite", Some(msg_id), None)
                    .await;
            }
        }
        "adm_whatsnew" => {
            tg.answer_cb(cb_id, None, false).await;
            if let Some((_, dt, desc)) = RELEASE_NOTES.last() {
                let _ = tg
                    .edit_html(chat_id, msg_id, &format!("🆕 <b>آخرین نسخه ({})</b>\n\n{}", dt, html_escape(desc)), Some(build_admin_panel_kb()))
                    .await;
            }
        }
        _ => {
            tg.answer_cb(cb_id, None, false).await;
        }
    }
    true
}

pub async fn run_owner_shell(tg: &TgClient, cfg: &Config, chat_id: i64, uid: i64, cmd: &str, reply_to: i64) {
    if uid != cfg.owner_id {
        let _ = tg.send_html(chat_id, "⛔ دستور /sh فقط برای مالک اصلی ربات است.", Some(reply_to), None).await;
        return;
    }
    let out = tokio::time::timeout(
        Duration::from_secs(30),
        Command::new("sh")
            .arg("-c")
            .arg(cmd)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output(),
    )
    .await;
    let body = match out {
        Ok(Ok(res)) => {
            let so = String::from_utf8_lossy(&res.stdout);
            let se = String::from_utf8_lossy(&res.stderr);
            let combined = format!("{}{}", so, if se.is_empty() { String::new() } else { format!("\n[stderr]\n{}", se) });
            scrub_secrets_text(combined.trim())
        }
        Ok(Err(e)) => format!("error: {}", e),
        Err(_) => "timeout (30s)".to_string(),
    };
    let clipped: String = body.chars().take(3500).collect();
    let _ = tg
        .send_html(chat_id, &format!("<pre>{}</pre>", html_escape(if clipped.is_empty() { "(no output)" } else { &clipped })), Some(reply_to), None)
        .await;
}

pub fn format_spam_cfg(store: &Store, defaults: &SpamConfig, spam: &SpamGuard) -> String {
    let c = spam.config_from_store(store, defaults);
    format!(
        "🛡 <b>تنظیمات ضداسپم (بن خاموش موقت)</b>\n\n• وضعیت: <b>{}</b>\n• سقف پیام: <b>{}</b> در <b>{:.0}</b> ثانیه\n• سقف تکراری: <b>{}</b> در ۱۲ ثانیه\n• مدت بن: <b>{} دقیقه</b>\n\nتغییر: <code>/spamcfg پیام ثانیه دقیقه</code> یا <code>/spamcfg off|on</code>",
        if c.enabled { "فعال" } else { "خاموش" }, c.max_count, c.window_sec, c.dup_limit, c.ban_minutes
    )
}
