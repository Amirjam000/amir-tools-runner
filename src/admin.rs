//! Owner/Admin Super-Panel, central RBAC, 14 feature/maintenance toggles (`tog_*`),
//! broadcast engine, appeals & feedbacks review, DB/D1 backup & gzip export,
//! spam-shield controls, system info, release notes, Antigravity CLI (image-only)
//! & Muse2API (image/video-only) panels, and strictly owner-only `/sh` terminal.

use crate::cloud_db::CloudDb;
use crate::config::Config;
use crate::db::Store;
use crate::security::scrub_secrets_text;
use crate::spam::{SpamConfig, SpamGuard};
use crate::tg::{html_escape, tidy_inline_rows, truncate_str, InlineBtn, Keyboard, TgClient};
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
        "بازطراحی کامل بنرهای قیمت نسخه Rust v7.4.0 با ابعاد ۱۵۳۶×۱۰۲۴، قاب سه‌بعدی هخامنشی و نشان فروهر.",
    ),
    (
        "2026-12-21-v7.5.0-mtproto-2gb",
        "2026-12-21",
        "فعال‌سازی موتور نیتیو MTProto در نسخه Rust v7.5.0 جهت ارسال مستقیم فایل‌ها و ویدیوهای بالای ۵۰ مگابایت تا سقف ۲ گیگابایت.",
    ),
    (
        "2026-12-21-v8.0.0-agent-core-v3",
        "2026-12-21",
        "نسخه Rust v8.0.0: بازنویسی کامل هسته دستیار هوشمند (نسل ۳).",
    ),
    (
        "2026-12-22-v9.0.0-clarify-and-self-forging-tools",
        "2026-12-22",
        "نسخه Rust v9.0.0 (هسته نسل ۴): شفاف‌سازی هوشمند تعاملی و موتور خودکار ساخت امن ابزارها.",
    ),
    (
        "2026-12-23-v9.3.0-stability-decisions-bot2-premium",
        "2026-12-23",
        "نسخه Rust v9.3.0 (هسته نسل ۴.۳): تثبیت پایداری و قابلیت‌های پریمیوم بات دوم.",
    ),
    (
        "2026-12-25-v10.0.0-rust",
        "2026-12-25",
        "نسخه Rust v10.0.0: دیتابیس کامل ۵۰ جدولی، کلاستر اتمی با رفع باگ ربات دوم، ایزوله‌سازی کامل حافظه گروهی، مهارت‌های 9Router، مدیریت گروه پیشرفته (۳۶ قفل)، سوپرپنل مدیریت و ساخت رسانه.",
    ),
];

/// All 14 admin feature & maintenance switches: `(cfg_key, default_on, persian_label)`.
pub const FEATURE_TOGGLES: &[(&str, bool, &str)] = &[
    ("status_bot", true, "حالت عملیاتی ربات (تعمیر)"),
    ("status_ai", true, "هوش مصنوعی"),
    ("status_dl", true, "دانلودر رسانه"),
    ("status_img", true, "ساخت تصویر"),
    ("status_sec_shield", true, "سپر امنیتی"),
    ("auto_compress_video", false, "فشرده‌سازی خودکار ویدیو"),
    ("core_decision_enabled", false, "مدل تصمیم‌گیری هسته"),
    ("bot2_autostart", false, "اجرای خودکار ربات دوم"),
    ("auto_update", false, "آپدیت خودکار گیت‌هاب"),
    ("mtproto_upload_off", false, "توقف MTProto"),
    ("bot2_ai_guest", true, "پاسخ حالت مهمان"),
    ("bot2_ai_copy", true, "دکمه کپی کد"),
    ("bot2_rich", true, "پیام غنی (Rich)"),
    ("bot2_pemoji", true, "ایموجی پریمیوم ایرانی"),
];

pub fn build_admin_panel_kb() -> Keyboard {
    vec![
        vec![InlineBtn::cb("📊 آمار و وضعیت", "adm_stats"), InlineBtn::cb("🌐 کلاستر", "adm_cluster")],
        vec![InlineBtn::cb("🎚 کلیدهای قابلیت (۱۴)", "adm_toggles"), InlineBtn::cb("🖥 وضعیت سرور", "adm_sysinfo")],
        vec![InlineBtn::cb("👥 کاربران و VIP", "adm_users_menu"), InlineBtn::cb("📣 پیام همگانی", "adm_bc_menu")],
        vec![InlineBtn::cb("🗄 دیتابیس و D1", "adm_dbs_menu"), InlineBtn::cb("💾 بکاپ دیتابیس", "adm_backup_db")],
        vec![InlineBtn::cb("🛡 گروه‌ها", "adm_groups_list"), InlineBtn::cb("📜 لاگ مدیریت", "adm_v4_modlog")],
        vec![InlineBtn::cb("📨 درخواست رفع بن", "adm_appeals_menu"), InlineBtn::cb("💬 بازخوردها", "adm_fbs_menu")],
        vec![InlineBtn::cb("🛡 لیست اسپم (موقت)", "adm_spamlist"), InlineBtn::cb("📈 آمار هسته", "adm_corestat")],
        vec![InlineBtn::cb("🩺 سلامت هسته v4.3", "adm_corehealth"), InlineBtn::cb("👑 پریمیوم بات ۲", "adm_b2premium")],
        vec![InlineBtn::cb("🎨 Antigravity CLI (عکس)", "adm_agy_panel"), InlineBtn::cb("🎬 Muse2API (عکس/ویدیو)", "adm_muse_panel")],
        vec![InlineBtn::cb("🆕 آخرین آپدیت", "adm_whatsnew"), InlineBtn::cb("🏠 منوی اصلی", "ui_main")],
    ]
}

pub fn build_toggles_kb(store: &Store) -> Keyboard {
    let btns: Vec<InlineBtn> = FEATURE_TOGGLES
        .iter()
        .map(|(key, def_on, label)| {
            let def_s = if *def_on { "on" } else { "off" };
            let is_on = store.get_cfg(key, def_s) != "off";
            let icon = if is_on { "🟢" } else { "🔴" };
            InlineBtn::cb(format!("{} {}", icon, label), format!("tog_{}", key))
        })
        .collect();
    let mut rows = tidy_inline_rows(btns, 2);
    rows.push(vec![InlineBtn::cb("🔙 پنل مدیریت", "adm_panel")]);
    rows
}

/// Toggles one of the 14 canonical switches, returning `(new_is_on, label)`.
pub fn toggle_feature_switch(store: &Store, key: &str) -> Option<(bool, &'static str)> {
    let (_, def_on, label) = FEATURE_TOGGLES.iter().find(|(k, _, _)| *k == key)?;
    let def_s = if *def_on { "on" } else { "off" };
    let cur = store.get_cfg(key, def_s) != "off";
    let nxt = !cur;
    store.set_cfg(key, if nxt { "on" } else { "off" });
    Some((nxt, *label))
}

/// Reads basic Linux `/proc` telemetry + SQLite DB size cleanly without extra deps.
pub fn build_sysinfo_text(cfg: &Config, store: &Store) -> String {
    let uptime_sec = std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok())
        .unwrap_or(0.0) as u64;
    let up_h = uptime_sec / 3600;
    let up_m = (uptime_sec % 3600) / 60;

    let mut mem_total_mb = 0u64;
    let mut mem_avail_mb = 0u64;
    if let Ok(mi) = std::fs::read_to_string("/proc/meminfo") {
        for line in mi.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                mem_total_mb = rest.split_whitespace().next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) / 1024;
            } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
                mem_avail_mb = rest.split_whitespace().next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) / 1024;
            }
        }
    }
    let db_kb = std::fs::metadata(&store.db_path)
        .map(|m| m.len() / 1024)
        .unwrap_or(0);
    let (u, g, b, d) = store.counts();
    format!(
        "🖥 <b>وضعیت سیستم و سرور (Rust v10.0.0)</b>\n\n\
         • نود: <code>{}</code>\n\
         • نمونه: <b>{}</b>\n\
         • آپتایم سرور: <b>{} ساعت و {} دقیقه</b>\n\
         • حافظه آزاد / کل: <b>{} MB / {} MB</b>\n\
         • حجم دیتابیس SQLite: <b>{} KB</b>\n\
         • کاربران / گروه‌ها / مسدود / دانلود: <b>{} / {} / {} / {}</b>",
        html_escape(&cfg.host_instance_id),
        if cfg.is_bot2 { "Bot 2" } else { "Bot 1" },
        up_h,
        up_m,
        mem_avail_mb,
        mem_total_mb,
        db_kb,
        u,
        g,
        b,
        d
    )
}

/// Sends a broadcast message to all users or active groups with gentle rate pacing.
pub async fn broadcast_to_users(
    tg: &TgClient,
    store: &Store,
    text: &str,
    groups_only: bool,
) -> (usize, usize) {
    let clean = scrub_secrets_text(text.trim());
    if clean.is_empty() {
        return (0, 0);
    }
    let targets: Vec<i64> = if groups_only {
        store
            .list_groups(500)
            .into_iter()
            .filter(|(_, _, act, ban)| *act != 0 && *ban == 0)
            .map(|(cid, _, _, _)| cid)
            .collect()
    } else {
        store.all_user_ids()
    };
    let mut ok = 0usize;
    let mut fail = 0usize;
    for tid in targets {
        if tg.send_html(tid, &html_escape(&clean), None, None).await.is_ok() {
            ok += 1;
        } else {
            fail += 1;
        }
        tokio::time::sleep(Duration::from_millis(45)).await;
    }
    (ok, fail)
}

#[allow(clippy::too_many_arguments)]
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
    // Public appeal initiation / cancellation
    if data == "btn_appeal" {
        store.set_state(uid, Some("waiting_appeal"), "");
        tg.answer_cb(cb_id, None, false).await;
        let _ = tg
            .send_html(
                chat_id,
                "📨 <b>لطفاً متن درخواست رفع مسدودیت خود را بفرستید:</b>",
                None,
                Some(vec![vec![InlineBtn::cb("✖️ لغو", "ui_cancel_appeal")]]),
            )
            .await;
        return true;
    }
    if data == "ui_cancel_appeal" {
        store.set_state(uid, None, "");
        tg.answer_cb(cb_id, Some("لغو شد."), false).await;
        let _ = tg.edit_html(chat_id, msg_id, "درخواست رفع مسدودیت لغو شد.", None).await;
        return true;
    }

    if !(data.starts_with("adm_") || data.starts_with("tog_") || data.starts_with("fb_rep_")) {
        return false;
    }
    if !store.is_admin_user(uid, cfg.owner_id) {
        tg.answer_cb(cb_id, Some("⛔ دسترسی ویژه مدیریت ربات است."), true).await;
        return true;
    }

    // 14 Feature toggles
    if let Some(key) = data.strip_prefix("tog_") {
        if let Some((nxt, label)) = toggle_feature_switch(store, key) {
            tg.answer_cb(
                cb_id,
                Some(&format!("{}: {}", label, if nxt { "روشن 🟢" } else { "خاموش 🔴" })),
                false,
            )
            .await;
            let _ = tg
                .edit_html(chat_id, msg_id, "🎚 <b>کلیدهای قابلیت و نگهداری (۱۴ سوییچ)</b>", Some(build_toggles_kb(store)))
                .await;
        } else {
            tg.answer_cb(cb_id, Some("⚠️ کلید ناشناخته."), true).await;
        }
        return true;
    }

    // Feedback reply shortcut
    if let Some(rest) = data.strip_prefix("fb_rep_") {
        if let Ok(fb_id) = rest.parse::<i64>() {
            store.set_state(uid, Some(&format!("replying_feedback_{}", fb_id)), "");
            tg.answer_cb(cb_id, None, false).await;
            let _ = tg
                .send_html(chat_id, &format!("💬 پاسخ خود به بازخورد #{} را بفرستید:", fb_id), None, None)
                .await;
        }
        return true;
    }

    // Appeals review
    if let Some(rest) = data.strip_prefix("adm_unban_app_") {
        if let Ok(app_id) = rest.parse::<i64>() {
            if let Some(tuid) = store.resolve_appeal(app_id, "approved") {
                store.unban_user(tuid);
                let _ = tg.send_html(tuid, "✅ درخواست رفع مسدودیت شما تأیید شد.", None, None).await;
            }
            tg.answer_cb(cb_id, Some("✅ تأیید و آنبن شد."), false).await;
            let _ = tg.edit_html(chat_id, msg_id, &format!("✅ درخواست #{} تأیید شد.", app_id), Some(build_admin_panel_kb())).await;
        }
        return true;
    }
    if let Some(rest) = data.strip_prefix("adm_rej_app_") {
        if let Ok(app_id) = rest.parse::<i64>() {
            let _ = store.resolve_appeal(app_id, "rejected");
            tg.answer_cb(cb_id, Some("❌ رد شد."), false).await;
            let _ = tg.edit_html(chat_id, msg_id, &format!("❌ درخواست #{} رد شد.", app_id), Some(build_admin_panel_kb())).await;
        }
        return true;
    }

    // Cluster 1-click leader switch
    if let Some(new_leader) = data.strip_prefix("adm_sw_") {
        let lid = cfg.cluster_leader_row_id();
        let ok = cloud.set_active_cluster_leader(lid, new_leader).await;
        tg.answer_cb(cb_id, Some(if ok { "✅ لیدر تغییر کرد." } else { "⚠️ خطا در تغییر لیدر." }), false).await;
        let txt = cloud.cluster_status_text().await;
        let _ = tg.edit_html(chat_id, msg_id, &txt, Some(build_admin_panel_kb())).await;
        return true;
    }

    // Temp ghost-ban controls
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
                "👑 <b>پنل مدیریت Amir Tools (Rust v10.0.0)</b>\n\n👥 کاربران: <b>{}</b>\n🛡 گروه‌های فعال: <b>{}</b>\n🚫 مسدود: <b>{}</b>\n📥 کل دانلودها: <b>{}</b>\n🚀 ارسال >50MB (MTProto): <b>{}</b>\n🧠 هسته هوشمند: <b>Core v4.3</b>\n🤖 نمونه: <b>{}</b>",
                u, g, b, d, mt_s, if cfg.is_bot2 { "Bot 2" } else { "Bot 1" }
            );
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(build_admin_panel_kb())).await;
        }
        "adm_toggles" => {
            tg.answer_cb(cb_id, None, false).await;
            let _ = tg
                .edit_html(chat_id, msg_id, "🎚 <b>کلیدهای قابلیت و نگهداری (۱۴ سوییچ)</b>", Some(build_toggles_kb(store)))
                .await;
        }
        "adm_sysinfo" => {
            tg.answer_cb(cb_id, None, false).await;
            let txt = build_sysinfo_text(cfg, store);
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(build_admin_panel_kb())).await;
        }
        "adm_users_menu" => {
            tg.answer_cb(cb_id, None, false).await;
            let (u, _, b, _) = store.counts();
            let kb = vec![
                vec![InlineBtn::cb("🔍 جستجوی کاربر", "adm_find_user")],
                vec![InlineBtn::cb("🔙 پنل مدیریت", "adm_panel")],
            ];
            let txt = format!(
                "👥 <b>مدیریت کاربران و VIP</b>\n\nکل کاربران: <b>{}</b> | مسدود: <b>{}</b>\n\nدستورات:\n• <code>/user ID</code>\n• <code>/setvip ID</code> / <code>/delvip ID</code>\n• <code>/resetquota ID</code>\n• <code>/addscore ID N</code> / <code>/remscore ID N</code>\n• <code>/resetuser ID</code> / <code>/purgeuser ID</code>",
                u, b
            );
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(kb)).await;
        }
        "adm_find_user" => {
            store.set_state(uid, Some("waiting_adm_find_user"), "");
            tg.answer_cb(cb_id, None, false).await;
            let _ = tg.send_html(chat_id, "🔍 آیدی عددی یا @username کاربر را بفرستید:", None, None).await;
        }
        "adm_bc_menu" => {
            tg.answer_cb(cb_id, None, false).await;
            let kb = vec![
                vec![
                    InlineBtn::cb("📣 پیام همگانی به کاربران", "adm_bc_users"),
                    InlineBtn::cb("🛡 پیام همگانی به گروه‌ها", "adm_bc_groups"),
                ],
                vec![InlineBtn::cb("🔙 پنل مدیریت", "adm_panel")],
            ];
            let _ = tg.edit_html(chat_id, msg_id, "📣 <b>بخش ارسال همگانی</b>\nیا از دستور <code>/broadcast متن</code> و <code>/broadcast_groups متن</code> استفاده کنید.", Some(kb)).await;
        }
        "adm_bc_users" => {
            store.set_state(uid, Some("waiting_adm_broadcast"), "users");
            tg.answer_cb(cb_id, None, false).await;
            let _ = tg.send_html(chat_id, "📣 متن پیام همگانی برای همه کاربران را بفرستید:", None, None).await;
        }
        "adm_bc_groups" => {
            store.set_state(uid, Some("waiting_adm_broadcast"), "groups");
            tg.answer_cb(cb_id, None, false).await;
            let _ = tg.send_html(chat_id, "🛡 متن پیام همگانی برای گروه‌های فعال را بفرستید:", None, None).await;
        }
        "adm_dbs_menu" => {
            tg.answer_cb(cb_id, None, false).await;
            let kb = vec![
                vec![
                    InlineBtn::cb("🔄 همگام‌سازی Neon", "adm_sync_neon_now"),
                    InlineBtn::cb("☁️ بکاپ D1", "adm_d1bk_backup"),
                ],
                vec![
                    InlineBtn::cb("📦 خروجی Gzip امن", "adm_d1bk_export"),
                    InlineBtn::cb("🔙 پنل مدیریت", "adm_panel"),
                ],
            ];
            let txt = format!(
                "🗄 <b>مدیریت دیتابیس‌های ابری (Multi-DB & D1)</b>\n\nآینه‌های پیکربندی‌شده: <b>{}</b>\nآخرین خطای همگام‌سازی: <code>{}</code>",
                cfg.all_db_urls().len(),
                html_escape(&cloud.last_sync_err.lock().map(|g| g.clone()).unwrap_or_default())
            );
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(kb)).await;
        }
        "adm_sync_neon_now" => {
            tg.answer_cb(cb_id, Some("🔄 در حال همگام‌سازی..."), false).await;
            let (u, c) = cloud.sync_local_to_neon(store).await;
            let _ = tg.edit_html(chat_id, msg_id, &format!("✅ همگام‌سازی انجام شد: {} کاربر | {} کلید تنظیمات.", u, c), Some(build_admin_panel_kb())).await;
        }
        "adm_d1bk_backup" => {
            tg.answer_cb(cb_id, Some("☁️ در حال بکاپ به D1..."), false).await;
            let res = match cloud.d1bk_backup(store).await {
                Ok(n) => format!("✅ بکاپ D1 انجام شد ({} ردیف).", n),
                Err(e) => format!("⚠️ خطای بکاپ D1: <code>{}</code>", html_escape(&scrub_secrets_text(&e.to_string()))),
            };
            let _ = tg.edit_html(chat_id, msg_id, &res, Some(build_admin_panel_kb())).await;
        }
        "adm_d1bk_export" => {
            if uid != cfg.owner_id {
                tg.answer_cb(cb_id, Some("⛔ فقط مالک اصلی مجاز است."), true).await;
                return true;
            }
            tg.answer_cb(cb_id, Some("📦 در حال ساخت خروجی Gzip امن..."), false).await;
            match cloud.d1bk_export_gzip(store) {
                Ok(gz) => {
                    let tmp = cfg.tmp_dir().join(format!("export_{}.json.gz", uuid::Uuid::new_v4()));
                    let _ = std::fs::create_dir_all(cfg.tmp_dir());
                    if tokio::fs::write(&tmp, &gz).await.is_ok() {
                        let _ = tg
                            .send_file(chat_id, "sendDocument", "document", &tmp, "amir_export_masked.json.gz", "📦 خروجی امن دیتابیس (بدون اسرار)", Some(msg_id), None)
                            .await;
                        let _ = tokio::fs::remove_file(&tmp).await;
                    }
                }
                Err(e) => {
                    let _ = tg.send_html(chat_id, &format!("⚠️ خطا: <code>{}</code>", html_escape(&e.to_string())), Some(msg_id), None).await;
                }
            }
        }
        "adm_groups_list" => {
            tg.answer_cb(cb_id, None, false).await;
            let rows = store.list_groups(20);
            let mut txt = String::from("🛡 <b>لیست گروه‌های ثبت‌شده:</b>\n\n");
            if rows.is_empty() {
                txt.push_str("گروهی ثبت نشده است.");
            } else {
                for (cid, title, act, ban) in rows {
                    let st = if ban != 0 { "🚫" } else if act != 0 { "🟢" } else { "⚪" };
                    txt.push_str(&format!("{} <code>{}</code> — {}\n", st, cid, html_escape(if title.is_empty() { "بدون نام" } else { &title })));
                }
            }
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(build_admin_panel_kb())).await;
        }
        "adm_v4_modlog" => {
            tg.answer_cb(cb_id, None, false).await;
            let logs = store.list_group_mod_log(0, 20);
            let mut txt = String::from("📜 <b>آخرین لاگ‌های مدیریتی کل گروه‌ها:</b>\n\n");
            if logs.is_empty() {
                txt.push_str("موردی ثبت نشده است.");
            } else {
                for (cid, actor, target, act, rsn, _) in logs {
                    txt.push_str(&format!("• [<code>{}</code>] {}→<code>{}</code> <b>{}</b> ({})\n", cid, actor, target, html_escape(&act), html_escape(&rsn)));
                }
            }
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(build_admin_panel_kb())).await;
        }
        "adm_appeals_menu" => {
            tg.answer_cb(cb_id, None, false).await;
            let apps = store.list_pending_appeals(5);
            if apps.is_empty() {
                let _ = tg.edit_html(chat_id, msg_id, "📭 درخواست رفع بن در انتظاری وجود ندارد.", Some(build_admin_panel_kb())).await;
            } else {
                let mut txt = String::from("📨 <b>درخواست‌های رفع بن در انتظار:</b>\n\n");
                let mut kb = Vec::new();
                for (aid, auid, uname, body) in apps {
                    txt.push_str(&format!("#{} — <code>{}</code> @{}: {}\n", aid, auid, html_escape(&uname), html_escape(&truncate_str(&body, 120))));
                    kb.push(vec![
                        InlineBtn::cb(format!("✅ آنبن #{}", aid), format!("adm_unban_app_{}", aid)),
                        InlineBtn::cb(format!("❌ رد #{}", aid), format!("adm_rej_app_{}", aid)),
                    ]);
                }
                kb.push(vec![InlineBtn::cb("🔙 پنل مدیریت", "adm_panel")]);
                let _ = tg.edit_html(chat_id, msg_id, &txt, Some(kb)).await;
            }
        }
        "adm_fbs_menu" => {
            tg.answer_cb(cb_id, None, false).await;
            let fbs = store.list_pending_feedbacks(6);
            if fbs.is_empty() {
                let _ = tg.edit_html(chat_id, msg_id, "📭 بازخورد در انتظاری وجود ندارد.", Some(build_admin_panel_kb())).await;
            } else {
                let mut txt = String::from("💬 <b>بازخوردهای در انتظار:</b>\n\n");
                let mut kb = Vec::new();
                for (fid, fuid, uname, body, _) in fbs {
                    txt.push_str(&format!("#{} — <code>{}</code> @{}: {}\n", fid, fuid, html_escape(&uname), html_escape(&truncate_str(&body, 120))));
                    kb.push(vec![InlineBtn::cb(format!("↩️ پاسخ به #{}", fid), format!("fb_rep_{}", fid))]);
                }
                kb.push(vec![InlineBtn::cb("🔙 پنل مدیریت", "adm_panel")]);
                let _ = tg.edit_html(chat_id, msg_id, &txt, Some(kb)).await;
            }
        }
        "adm_b2premium" => {
            tg.answer_cb(cb_id, None, false).await;
            let txt = crate::premium::build_b2premium_dashboard(cfg.is_bot2, store);
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(build_admin_panel_kb())).await;
        }
        "adm_agy_panel" => {
            tg.answer_cb(cb_id, None, false).await;
            let (txt, kb) = crate::agy_image::build_adm_agy_panel_view(store);
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(kb)).await;
        }
        "adm_agy_toggle" => {
            let cur = store.get_cfg("img_agy_enabled", "on") != "off";
            store.set_cfg("img_agy_enabled", if cur { "off" } else { "on" });
            tg.answer_cb(cb_id, Some(if cur { "⏸ خاموش شد." } else { "🟢 روشن شد." }), false).await;
            let (txt, kb) = crate::agy_image::build_adm_agy_panel_view(store);
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(kb)).await;
        }
        "adm_agy_tmo_cycle" => {
            let steps = ["60", "90", "120", "150"];
            let cur = store.get_cfg("img_agy_timeout", "90");
            let idx = steps.iter().position(|s| *s == cur).unwrap_or(1);
            let nxt = steps[(idx + 1) % steps.len()];
            store.set_cfg("img_agy_timeout", nxt);
            tg.answer_cb(cb_id, Some(&format!("⏱ سقف زمان: {}s", nxt)), false).await;
            let (txt, kb) = crate::agy_image::build_adm_agy_panel_view(store);
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(kb)).await;
        }
        "adm_agy_quota" => {
            tg.answer_cb(cb_id, Some("📊 در حال بررسی سهمیه..."), false).await;
            let rep = crate::agy_image::agy_check_usage(cfg, store).await;
            let (_, kb) = crate::agy_image::build_adm_agy_panel_view(store);
            let _ = tg.edit_html(chat_id, msg_id, &rep, Some(kb)).await;
        }
        "adm_agy_install" => {
            tg.answer_cb(cb_id, Some("📦 در حال بررسی/نصب agy..."), false).await;
            let rep = crate::agy_image::agy_install_binary(cfg).await;
            let (_, kb) = crate::agy_image::build_adm_agy_panel_view(store);
            let _ = tg.edit_html(chat_id, msg_id, &rep, Some(kb)).await;
        }
        "adm_agy_set_apikey" => {
            store.set_state(uid, Some("adm_agy_wait_apikey"), "");
            tg.answer_cb(cb_id, None, false).await;
            let _ = tg
                .edit_html(
                    chat_id,
                    msg_id,
                    "🔑 <b>کلید API برای Antigravity CLI (فقط عکس) را بفرستید.</b>\nپیام شما بلافاصله پس از ذخیره حذف می‌شود.",
                    Some(vec![vec![InlineBtn::cb("🔙 لغو", "adm_agy_panel")]]),
                )
                .await;
        }
        "adm_agy_test_img" => {
            tg.answer_cb(cb_id, Some("🧪 در حال تست ساخت عکس..."), false).await;
            match crate::agy_image::generate_image_agy(
                cfg,
                store,
                "a minimalist Persian turquoise teacup on a wooden table, soft morning light",
                "1:1",
                Some(90),
            )
            .await
            {
                Ok(bytes) => {
                    let tmp = cfg.tmp_dir().join(format!("agy_test_{}.png", uuid::Uuid::new_v4()));
                    let _ = std::fs::create_dir_all(cfg.tmp_dir());
                    if tokio::fs::write(&tmp, &bytes).await.is_ok() {
                        let _ = tg
                            .send_file(chat_id, "sendPhoto", "photo", &tmp, "agy_test.png", "✅ تست ساخت عکس با Antigravity CLI موفق بود.", Some(msg_id), None)
                            .await;
                        let _ = tokio::fs::remove_file(&tmp).await;
                    }
                }
                Err(e) => {
                    let (_, kb) = crate::agy_image::build_adm_agy_panel_view(store);
                    let _ = tg
                        .edit_html(chat_id, msg_id, &format!("⚠️ تست عکس ناموفق:\n<code>{}</code>", html_escape(&scrub_secrets_text(&e))), Some(kb))
                        .await;
                }
            }
        }
        "adm_agy_logout" => {
            let rep = crate::agy_image::agy_logout(store);
            tg.answer_cb(cb_id, Some(&rep), false).await;
            let (txt, kb) = crate::agy_image::build_adm_agy_panel_view(store);
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(kb)).await;
        }
        "adm_muse_panel" => {
            tg.answer_cb(cb_id, None, false).await;
            let (txt, kb) = crate::muse_media::build_adm_muse_panel_view(cfg, store);
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(kb)).await;
        }
        "adm_muse_toggle" => {
            let cur = store.get_cfg("muse_enabled", "on") != "off";
            store.set_cfg("muse_enabled", if cur { "off" } else { "on" });
            tg.answer_cb(cb_id, Some(if cur { "⏸ خاموش شد." } else { "🟢 روشن شد." }), false).await;
            let (txt, kb) = crate::muse_media::build_adm_muse_panel_view(cfg, store);
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(kb)).await;
        }
        "adm_muse_dur_cycle" => {
            let steps = ["4", "6", "10", "15", "20", "30"];
            let cur = store.get_cfg("muse_video_duration", "6");
            let idx = steps.iter().position(|s| *s == cur).unwrap_or(1);
            let nxt = steps[(idx + 1) % steps.len()];
            store.set_cfg("muse_video_duration", nxt);
            tg.answer_cb(cb_id, Some(&format!("⏱ مدت ویدیو: {}s", nxt)), false).await;
            let (txt, kb) = crate::muse_media::build_adm_muse_panel_view(cfg, store);
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(kb)).await;
        }
        "adm_muse_set_url" => {
            store.set_state(uid, Some("adm_muse_wait_url"), "");
            tg.answer_cb(cb_id, None, false).await;
            let _ = tg
                .edit_html(
                    chat_id,
                    msg_id,
                    "🌐 <b>آدرس پایه درگاه Muse2API را ارسال کنید</b> (مثلاً <code>https://muse.example.com</code>):",
                    Some(vec![vec![InlineBtn::cb("🔙 لغو", "adm_muse_panel")]]),
                )
                .await;
        }
        "adm_muse_set_key" => {
            store.set_state(uid, Some("adm_muse_wait_key"), "");
            tg.answer_cb(cb_id, None, false).await;
            let _ = tg
                .edit_html(
                    chat_id,
                    msg_id,
                    "🔑 <b>کلید API درگاه Muse2API را بفرستید.</b>\nپیام شما بلافاصله پس از ذخیره حذف می‌شود.",
                    Some(vec![vec![InlineBtn::cb("🔙 لغو", "adm_muse_panel")]]),
                )
                .await;
        }
        "adm_muse_health" => {
            tg.answer_cb(cb_id, Some("🩺 در حال بررسی درگاه..."), false).await;
            let rep = crate::muse_media::muse_check_health(&tg.http, cfg, store).await;
            let (_, kb) = crate::muse_media::build_adm_muse_panel_view(cfg, store);
            let _ = tg.edit_html(chat_id, msg_id, &rep, Some(kb)).await;
        }
        "adm_muse_test_img" => {
            tg.answer_cb(cb_id, Some("🧪 در حال تست عکس Muse..."), false).await;
            match crate::muse_media::generate_image_muse(
                &tg.http,
                cfg,
                store,
                "a cozy Persian garden courtyard at sunset, architectural photography",
                "1:1",
                None,
            )
            .await
            {
                Ok(bytes) => {
                    let tmp = cfg.tmp_dir().join(format!("muse_test_{}.png", uuid::Uuid::new_v4()));
                    let _ = std::fs::create_dir_all(cfg.tmp_dir());
                    if tokio::fs::write(&tmp, &bytes).await.is_ok() {
                        let _ = tg
                            .send_file(chat_id, "sendPhoto", "photo", &tmp, "muse_test.png", "✅ تست ساخت عکس با Muse2API موفق بود.", Some(msg_id), None)
                            .await;
                        let _ = tokio::fs::remove_file(&tmp).await;
                    }
                }
                Err(e) => {
                    let (_, kb) = crate::muse_media::build_adm_muse_panel_view(cfg, store);
                    let _ = tg
                        .edit_html(chat_id, msg_id, &format!("⚠️ تست عکس Muse ناموفق:\n<code>{}</code>", html_escape(&scrub_secrets_text(&e))), Some(kb))
                        .await;
                }
            }
        }
        "adm_muse_test_vid" => {
            tg.answer_cb(cb_id, Some("🎬 در حال تست ویدیو Muse..."), false).await;
            match crate::muse_media::generate_video_muse(
                &tg.http,
                cfg,
                store,
                "calm turquoise waves gently hitting a sandy shore at golden hour",
                6,
                "16:9",
                None,
                None,
            )
            .await
            {
                Ok(bytes) => {
                    let tmp = cfg.tmp_dir().join(format!("muse_vtest_{}.mp4", uuid::Uuid::new_v4()));
                    let _ = std::fs::create_dir_all(cfg.tmp_dir());
                    if tokio::fs::write(&tmp, &bytes).await.is_ok() {
                        let _ = tg
                            .send_file(chat_id, "sendVideo", "video", &tmp, "muse_test.mp4", "✅ تست ساخت ویدیو با Muse2API موفق بود.", Some(msg_id), None)
                            .await;
                        let _ = tokio::fs::remove_file(&tmp).await;
                    }
                }
                Err(e) => {
                    let (_, kb) = crate::muse_media::build_adm_muse_panel_view(cfg, store);
                    let _ = tg
                        .edit_html(chat_id, msg_id, &format!("⚠️ تست ویدیو Muse ناموفق:\n<code>{}</code>", html_escape(&scrub_secrets_text(&e))), Some(kb))
                        .await;
                }
            }
        }
        "adm_cluster" => {
            tg.answer_cb(cb_id, None, false).await;
            let txt = cloud.cluster_status_text().await;
            let kb = vec![
                vec![InlineBtn::cb("👑 انتقال لیدر به این نود", format!("adm_sw_{}", cfg.host_instance_id))],
                vec![InlineBtn::cb("🔙 پنل مدیریت", "adm_panel")],
            ];
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(kb)).await;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_all_14_feature_toggles_roundtrip() {
        assert_eq!(FEATURE_TOGGLES.len(), 14);
        let store = Store::open_memory().unwrap();
        for (key, def_on, _) in FEATURE_TOGGLES {
            let initial = store.get_cfg(key, if *def_on { "on" } else { "off" }) != "off";
            let (after, _) = toggle_feature_switch(&store, key).unwrap();
            assert_eq!(after, !initial, "toggle did not flip {}", key);
            let (restored, _) = toggle_feature_switch(&store, key).unwrap();
            assert_eq!(restored, initial, "toggle did not restore {}", key);
        }
        assert!(toggle_feature_switch(&store, "nonexistent").is_none());
        let kb = build_toggles_kb(&store);
        assert!(kb.len() >= 8);
    }

    #[test]
    fn test_sysinfo_text_contains_version_and_host() {
        let store = Store::open_memory().unwrap();
        let cfg = Config {
            host_instance_id: "node-sys".to_string(),
            ..Config::default()
        };
        let txt = build_sysinfo_text(&cfg, &store);
        assert!(txt.contains("v10.0.0"));
        assert!(txt.contains("node-sys"));
    }

    #[tokio::test]
    async fn test_non_admin_rbac_rejected() {
        let store = Store::open_memory().unwrap();
        let cfg = Config {
            owner_id: 7243980602,
            tg_api_base: "http://127.0.0.1:9".to_string(),
            ..Config::default()
        };
        let tg = TgClient::new(&cfg.tg_api_base, "123:TEST").unwrap();
        let cloud = CloudDb::new(cfg.clone());
        let spam = SpamGuard::new();
        // Non-admin clicking tog_status_bot must NOT change status_bot
        let handled = handle_admin_callback(&tg, &cfg, &store, &cloud, &spam, "cb1", 999, 1, 999, "tog_status_bot").await;
        assert!(handled);
        assert_eq!(store.get_cfg("status_bot", "on"), "on");
    }
}
