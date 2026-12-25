//! Categorized UI Hubs (all 9 inline hubs), account/social views, and rich Inline Mode.

use crate::config::Config;
use crate::db::Store;
use crate::games::GameHub;
use crate::innovations;
use crate::market;
use crate::tg::{html_escape, InlineBtn, Keyboard, TgClient};
use serde_json::{json, Value};

/// All 9 canonical hub identifiers.
pub const UI_HUB_IDS: &[&str] = &[
    "ui_main",
    "ui_ai_hub",
    "ui_dl_hub",
    "ui_tools_hub",
    "ui_market_hub",
    "ui_fun_hub",
    "ui_account_hub",
    "ui_help_hub",
    "ui_widget_hub",
];

pub fn build_main_hub_kb(is_admin: bool) -> Keyboard {
    let mut rows = vec![
        vec![
            InlineBtn::cb("🤖 هوش مصنوعی", "ui_ai_hub"),
            InlineBtn::cb("📥 دانلودر و مدیا", "ui_dl_hub"),
        ],
        vec![
            InlineBtn::cb("🛠 ابزارهای کاربردی", "ui_tools_hub"),
            InlineBtn::cb("💹 بازار و ارز", "ui_market_hub"),
        ],
        vec![
            InlineBtn::cb("🎮 بازی و سرگرمی", "ui_fun_hub"),
            InlineBtn::cb("👤 حساب کاربری", "ui_account_hub"),
        ],
        vec![
            InlineBtn::cb("🧩 ویجت و HTML5", "ui_widget_hub"),
            InlineBtn::cb("❓ راهنما و تنظیمات", "ui_help_hub"),
        ],
    ];
    if is_admin {
        rows.push(vec![InlineBtn::cb("👑 پنل مدیریت کل", "adm_main")]);
    }
    rows
}

pub fn build_hub_view(
    hub: &str,
    store: &Store,
    cfg: &Config,
    uid: i64,
    is_admin: bool,
) -> (String, Keyboard) {
    match hub {
        "ui_main" | "main" => (
            format!(
                "🚀 <b>{}</b> — مرکز فرمان هوشمند\n\n\
                 یکی از دسته‌بندی‌های زیر را انتخاب کنید یا مستقیم پیام/لینک خود را ارسال نمایید:",
                if cfg.is_bot2 { "Amir Tools Pro" } else { "Amir Tools" }
            ),
            build_main_hub_kb(is_admin),
        ),
        "ui_ai_hub" => (
            "🤖 <b>هاب هوش مصنوعی و استودیو</b>\n\n\
             • گفتگو، برنامه‌نویسی، تحقیق عمیق، ایده‌پردازی و دستیار هوشمند\n\
             • تولید و ویرایش تصویر، ساخت ویدیو، تبدیل متن به صدا و بالعکس\n\
             • خلاصه‌سازی سریع و دستیار عامل (Agent Core)".to_string(),
            vec![
                vec![
                    InlineBtn::cb("💬 چت هوشمند", "ui_all_caps_p_ai"),
                    InlineBtn::cb("🎨 ساخت تصویر", "ui_all_caps_p_image"),
                ],
                vec![
                    InlineBtn::cb("👨‍💻 کدنویس", "ui_all_caps_p_coder"),
                    InlineBtn::cb("🔎 تحقیق عمیق", "ui_all_caps_p_search"),
                ],
                vec![
                    InlineBtn::cb("📚 دستیار درسی", "ui_all_caps_p_study"),
                    InlineBtn::cb("💡 ایده‌پرداز", "ui_all_caps_p_idea"),
                ],
                vec![
                    InlineBtn::cb("🎙 تبدیل متن به ویس", "ui_all_caps_p_tts"),
                    InlineBtn::cb("📝 ویس به متن (STT)", "ui_all_caps_p_stt"),
                ],
                vec![
                    InlineBtn::cb("🎭 تغییر شخصیت", "ui_persona"),
                    InlineBtn::cb("🏠 منوی اصلی", "ui_main"),
                ],
            ],
        ),
        "ui_dl_hub" => (
            "📥 <b>هاب دانلودر و رسانه</b>\n\n\
             لینک یوتیوب، اینستاگرام، تیک‌تاک یا فایل مستقیم را بفرستید؛ \
             یا از دکمه‌های زیر ابزار مورد نیاز را فعال کنید:".to_string(),
            vec![
                vec![
                    InlineBtn::cb("▶️ یوتیوب حرفه‌ای", "ui_all_caps_p_yt"),
                    InlineBtn::cb("📸 اینستاگرام", "ui_all_caps_p_ig"),
                ],
                vec![
                    InlineBtn::cb("🎵 جستجوی موزیک", "ui_all_caps_p_music"),
                    InlineBtn::cb("🎶 موزیک اینستا", "ui_all_caps_p_igmusic"),
                ],
                vec![
                    InlineBtn::cb("🕵️ شکارچی فایل", "ui_all_caps_p_hunt"),
                    InlineBtn::cb("🗜 دانلود گروهی ZIP", "ui_all_caps_p_zip"),
                ],
                vec![
                    InlineBtn::cb("📉 فشرده‌سازی ویدیو", "ui_all_caps_p_vcomp"),
                    InlineBtn::cb("📄 ابزارهای PDF", "ui_all_caps_p_pdf"),
                ],
                vec![InlineBtn::cb("🏠 منوی اصلی", "ui_main")],
            ],
        ),
        "ui_tools_hub" => (
            "🛠 <b>هاب ابزارهای کاربردی و وب</b>\n\n\
             محاسبات، تبدیل، امنیت، QR، مرورگر زنده و ابزارهای روزمره ایرانی:".to_string(),
            vec![
                vec![
                    InlineBtn::cb("🌤 هواشناسی", "ui_weather"),
                    InlineBtn::cb("🗞 خلاصه امروز", "ui_digest"),
                ],
                vec![
                    InlineBtn::cb("🧮 ماشین حساب", "ui_all_caps_p_calc"),
                    InlineBtn::cb("🔢 ابجد", "ui_all_caps_p_abjad"),
                ],
                vec![
                    InlineBtn::cb("🌐 ترجمه هوشمند", "ui_all_caps_p_tr"),
                    InlineBtn::cb("✍️ بازنویسی متن", "ui_all_caps_p_rewrite"),
                ],
                vec![
                    InlineBtn::cb("📱 ساخت QR", "ui_all_caps_p_qr"),
                    InlineBtn::cb("📷 خواندن QR", "ui_all_caps_p_qrread"),
                ],
                vec![
                    InlineBtn::cb("📧 ایمیل موقت", "tmail_new"),
                    InlineBtn::cb("🌐 مرورگر تعاملی", "sbr_open_home"),
                ],
                vec![InlineBtn::cb("🏠 منوی اصلی", "ui_main")],
            ],
        ),
        "ui_market_hub" => (
            "💹 <b>هاب بازار، ارز دیجیتال، طلا و سکه</b>\n\n\
             نرخ لحظه‌ای بازار آزاد، تتر، طلا ۱۸ عیار، سکه و کارت‌های گرافیکی سه‌بعدی:".to_string(),
            vec![
                vec![
                    InlineBtn::cb("📊 تابلوی کامل بازار", "ui_market_board"),
                    InlineBtn::cb("💵 قیمت‌ها و کارت ۳D", "ui_prices"),
                ],
                vec![
                    InlineBtn::cb("🫧 حباب طلا و اختلاف", "cpri_bubble"),
                    InlineBtn::cb("💱 مبدل ارز", "ui_all_caps_p_conv"),
                ],
                vec![InlineBtn::cb("🏠 منوی اصلی", "ui_main")],
            ],
        ),
        "ui_fun_hub" => (
            "🎮 <b>هاب بازی، چالش و سرگرمی</b>\n\n\
             بازی‌های دونفره، کوئیز، فال حافظ، چرخه شانس و قرعه‌کشی:".to_string(),
            vec![
                vec![
                    InlineBtn::cb("🎮 منوی بازی‌ها", "ui_games"),
                    InlineBtn::cb("🎁 چالش و قرعه‌کشی", "ui_challenge"),
                ],
                vec![
                    InlineBtn::cb("🎰 چرخ شانس روزانه", "ui_daily_spin"),
                    InlineBtn::cb("📜 فال حافظ", "ui_fal"),
                ],
                vec![
                    InlineBtn::cb("📩 پیام ناشناس", "ui_anon"),
                    InlineBtn::cb("🏠 منوی اصلی", "ui_main"),
                ],
            ],
        ),
        "ui_account_hub" => {
            let score = store.get_user(uid).map(|u| u.score).unwrap_or(0);
            let vip = if store.is_vip(uid) { "VIP ⭐️" } else { "عادی" };
            (
                format!(
                    "👤 <b>حساب کاربری من</b>\n\n\
                     • شناسه: <code>{}</code>\n\
                     • امتیاز: <b>{}</b>\n\
                     • وضعیت اشتراک: <b>{}</b>",
                    uid, score, vip
                ),
                vec![
                    vec![
                        InlineBtn::cb("👤 پروفایل کامل", "ui_profile"),
                        InlineBtn::cb("🎁 پاداش روزانه", "ui_daily_bonus"),
                    ],
                    vec![
                        InlineBtn::cb("📊 آمار من", "ui_my_analytics"),
                        InlineBtn::cb("🚧 سهمیه و محدودیت", "ui_my_limits"),
                    ],
                    vec![
                        InlineBtn::cb("🔖 نشانک‌ها", "ui_bookmarks"),
                        InlineBtn::cb("⏰ یادآورها", "ui_reminders"),
                    ],
                    vec![
                        InlineBtn::cb("👥 گروه‌های من", "ui_my_groups"),
                        InlineBtn::cb("⚙️ تنظیمات من", "ui_settings"),
                    ],
                    vec![InlineBtn::cb("🏠 منوی اصلی", "ui_main")],
                ],
            )
        }
        "ui_widget_hub" => (
            "🧩 <b>هاب ویجت‌ها و بازی‌های HTML5</b>\n\n\
             تولید ویجت‌های تعاملی، داشبوردها و بازی‌های تحت‌وب داخل تلگرام:".to_string(),
            vec![
                vec![
                    InlineBtn::cb("🧩 ویجت تعاملی", "wgp:new_widget"),
                    InlineBtn::cb("🕹 بازی HTML5", "wgp:new_game"),
                ],
                vec![
                    InlineBtn::cb("🎭 استیکر و گیف", "mg:home"),
                    InlineBtn::cb("🏠 منوی اصلی", "ui_main"),
                ],
            ],
        ),
        _ => (
            "❓ <b>راهنما و تور آشنایی</b>\n\n\
             <b>دستورات پرکاربرد:</b>\n\
             • <code>/ai</code> پرسش هوش مصنوعی | <code>/agent</code> عامل ابزاردار\n\
             • <code>/img</code> ساخت تصویر | <code>/vid</code> ساخت ویدیو\n\
             • <code>/yt</code> دانلود یوتیوب | <code>/ig</code> اینستاگرام | <code>/music</code> موزیک\n\
             • <code>/prices</code> بازار | <code>/calc</code> ماشین حساب | <code>/weather</code> هوا\n\
             • <code>/games</code> بازی‌ها | <code>/anon</code> لینک ناشناس | <code>/cancel</code> لغو وضعیت\n\
             • <code>/help_group</code> مدیریت پیشرفته گروه (۳۶ قفل و ۷ رتبه)".to_string(),
            vec![
                vec![
                    InlineBtn::cb("🚀 تور آشنایی", "ui_onboarding_tour"),
                    InlineBtn::cb("💬 ارسال بازخورد", "ui_feedback"),
                ],
                vec![
                    InlineBtn::cb("👥 راهنمای گروه", "gp_cls_0"),
                    InlineBtn::cb("🏠 منوی اصلی", "ui_main"),
                ],
            ],
        ),
    }
}

pub fn build_profile_text(store: &Store, uid: i64) -> String {
    let u = store.get_user(uid);
    let score = u.as_ref().map(|x| x.score).unwrap_or(0);
    let uname = u.as_ref().map(|x| x.username.as_str()).unwrap_or("-");
    let vip = if store.is_vip(uid) { "VIP فعال ⭐️" } else { "عادی" };
    let persona = store.get_user_persona(uid);
    let rems = store.count_pending_reminders(uid);
    let rank_name = if score >= 5000 {
        "افسانه‌ای 👑"
    } else if score >= 2000 {
        "مشتیِ درجه یک 🔥"
    } else if score >= 500 {
        "حرفه‌ای ⭐️"
    } else if score >= 100 {
        "فعال ✨"
    } else {
        "تازه‌وارد 🌱"
    };
    format!(
        "👤 <b>پروفایل کاربری</b>\n\n\
         • شناسه: <code>{}</code>\n\
         • نام کاربری: @{}\n\
         • امتیاز کل: <b>{}</b> ({})\n\
         • سطح حساب: <b>{}</b>\n\
         • شخصیت AI: <code>{}</code>\n\
         • یادآورهای فعال: <b>{}</b>\n\
         • تاریخ: <code>{}</code>",
        uid,
        html_escape(uname),
        score,
        rank_name,
        vip,
        html_escape(&persona),
        rems,
        innovations::now_jalali_str()
    )
}

pub fn build_limits_text(store: &Store, uid: i64, is_admin: bool) -> String {
    let vip = store.is_vip(uid);
    if is_admin {
        return "♾ <b>سهمیه و محدودیت‌ها:</b>\nشما ادمین ربات هستید — بدون محدودیت روزانه ✅".to_string();
    }
    let dl_lim = store.get_cfg("quota_dl_daily", if vip { "100" } else { "20" });
    let img_lim = store.get_cfg("quota_img_daily", if vip { "50" } else { "10" });
    format!(
        "🚧 <b>سهمیه و محدودیت‌های روزانه</b>\n\n\
         • وضعیت حساب: <b>{}</b>\n\
         • دانلود روزانه: سقف <b>{}</b>\n\
         • ساخت تصویر روزانه: سقف <b>{}</b>\n\
         • پیام هوش مصنوعی: منصفانه (ضداسپم فعال)",
        if vip { "VIP ⭐️" } else { "عادی" },
        html_escape(&dl_lim),
        html_escape(&img_lim)
    )
}

pub fn build_user_settings_view(store: &Store, uid: i64) -> (String, Keyboard) {
    let notif = store.get_cfg(&format!("u_notif_{}", uid), "on");
    let style = store.get_cfg(&format!("u_style_{}", uid), "balanced");
    let autovoice = store.get_cfg(&format!("u_autovoice_{}", uid), "off");
    let vidpreset = store.get_cfg(&format!("u_vidpreset_{}", uid), "balanced");
    let txt = format!(
        "⚙️ <b>تنظیمات شخصی</b>\n\n\
         • اعلان‌ها: <b>{}</b>\n\
         • سبک پاسخ AI: <b>{}</b>\n\
         • پاسخ صوتی خودکار: <b>{}</b>\n\
         • پیش‌تنظیم فشرده‌سازی ویدیو: <b>{}</b>",
        if notif == "on" { "روشن 🔔" } else { "خاموش 🔕" },
        html_escape(&style),
        if autovoice == "on" { "روشن 🎙" } else { "خاموش" },
        html_escape(&vidpreset)
    );
    let kb = vec![
        vec![
            InlineBtn::cb(format!("🔔 اعلان: {}", if notif == "on" { "✅" } else { "⏸" }), "tog_u_notif"),
            InlineBtn::cb(format!("🎙 ویس خودکار: {}", if autovoice == "on" { "✅" } else { "⏸" }), "tog_u_autovoice"),
        ],
        vec![
            InlineBtn::cb(format!("📝 سبک: {}", style), "tog_u_style"),
            InlineBtn::cb(format!("🎬 فشرده‌سازی: {}", vidpreset), "tog_vidpreset"),
        ],
        vec![InlineBtn::cb("🔙 بازگشت", "ui_account_hub")],
    ];
    (txt, kb)
}

pub fn build_inline_results(
    store: &Store,
    bot_username: &str,
    uid: i64,
    query: &str,
) -> Value {
    let q = query.trim();
    let mut results = Vec::new();
    let tok = store.get_or_create_anon_token(uid);
    let anon_link = format!("https://t.me/{}?start=anon_{}", bot_username.trim_start_matches('@'), tok);

    results.push(json!({
        "type": "article",
        "id": "inline_anon",
        "title": "📩 لینک پیام ناشناس من",
        "description": "ارسال لینک دریافت پیام ناشناس در این چت",
        "input_message_content": {
            "message_text": format!("📩 برای ارسال پیام ناشناس روی لینک زیر بزنید:\n{}", anon_link),
            "disable_web_page_preview": true
        }
    }));

    results.push(json!({
        "type": "article",
        "id": "inline_jalali",
        "title": "📅 تاریخ و ساعت ایران",
        "description": innovations::now_jalali_str(),
        "input_message_content": {
            "message_text": format!("📅 <b>تاریخ و ساعت ایران:</b>\n<code>{}</code>", innovations::now_jalali_str()),
            "parse_mode": "HTML"
        }
    }));

    results.push(json!({
        "type": "article",
        "id": "inline_fal",
        "title": "📜 فال حافظ",
        "description": "ارسال یک فال حافظ تصادفی",
        "input_message_content": {
            "message_text": innovations::hafez_fal(),
            "parse_mode": "HTML"
        }
    }));

    if !q.is_empty() {
        if let Ok(val) = innovations::eval_safe_math(q) {
            results.insert(
                0,
                json!({
                    "type": "article",
                    "id": "inline_calc",
                    "title": format!("🧮 {} = {}", q, market::fmt_num(val)),
                    "description": "ارسال نتیجه محاسبه ریاضی",
                    "input_message_content": {
                        "message_text": format!("🧮 <code>{}</code> = <b>{}</b>", html_escape(q), market::fmt_num(val)),
                        "parse_mode": "HTML"
                    }
                }),
            );
        }
        let abj = innovations::abjad_calc(q);
        results.push(json!({
            "type": "article",
            "id": "inline_abjad",
            "title": format!("🔢 محاسبه ابجد «{}»", q),
            "description": "ارسال نتیجه ابجد کبیر",
            "input_message_content": {
                "message_text": abj,
                "parse_mode": "HTML"
            }
        }));
    }

    Value::Array(results)
}

#[allow(clippy::too_many_arguments)]
pub async fn handle_ui_callback(
    tg: &TgClient,
    cfg: &Config,
    store: &Store,
    _games: &GameHub,
    cb_id: &str,
    chat_id: i64,
    msg_id: i64,
    uid: i64,
    data: &str,
) -> bool {
    let is_admin = store.is_admin_user(uid, cfg.owner_id);

    if UI_HUB_IDS.contains(&data) {
        tg.answer_cb(cb_id, None, false).await;
        let (txt, kb) = build_hub_view(data, store, cfg, uid, is_admin);
        let _ = tg.edit_html(chat_id, msg_id, &txt, Some(kb)).await;
        return true;
    }

    match data {
        "ui_profile" => {
            tg.answer_cb(cb_id, None, false).await;
            let kb = vec![vec![InlineBtn::cb("🔙 بازگشت", "ui_account_hub")]];
            let _ = tg.edit_html(chat_id, msg_id, &build_profile_text(store, uid), Some(kb)).await;
            true
        }
        "ui_my_limits" => {
            tg.answer_cb(cb_id, None, false).await;
            let kb = vec![vec![InlineBtn::cb("🔙 بازگشت", "ui_account_hub")]];
            let _ = tg.edit_html(chat_id, msg_id, &build_limits_text(store, uid, is_admin), Some(kb)).await;
            true
        }
        "ui_my_analytics" => {
            tg.answer_cb(cb_id, None, false).await;
            let score = store.get_user(uid).map(|u| u.score).unwrap_or(0);
            let rems = store.count_pending_reminders(uid);
            let alerts = store.list_active_price_alerts(Some(uid)).len();
            let txt = format!(
                "📊 <b>آمار فعالیت من</b>\n\n\
                 • امتیاز فعلی: <b>{}</b>\n\
                 • یادآورهای فعال: <b>{}</b>\n\
                 • هشدارهای قیمت فعال: <b>{}</b>",
                score, rems, alerts
            );
            let kb = vec![vec![InlineBtn::cb("🔙 بازگشت", "ui_account_hub")]];
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(kb)).await;
            true
        }
        "ui_bookmarks" => {
            tg.answer_cb(cb_id, None, false).await;
            let raw = store.get_cfg(&format!("u_bkm_{}", uid), "");
            let lines: Vec<String> = raw
                .lines()
                .filter(|l| !l.trim().is_empty())
                .enumerate()
                .map(|(i, l)| format!("{}. {}", i + 1, html_escape(l)))
                .collect();
            let body = if lines.is_empty() {
                "هنوز نشانکی ذخیره نکرده‌اید.".to_string()
            } else {
                lines.join("\n")
            };
            let kb = vec![
                vec![InlineBtn::cb("➕ افزودن نشانک", "ui_bkm_add")],
                vec![InlineBtn::cb("🔙 بازگشت", "ui_account_hub")],
            ];
            let _ = tg.edit_html(chat_id, msg_id, &format!("🔖 <b>نشانک‌های من</b>\n\n{}", body), Some(kb)).await;
            true
        }
        "ui_bkm_add" => {
            tg.answer_cb(cb_id, None, false).await;
            store.set_state(uid, Some("waiting_bkm_add"), "");
            let _ = tg.send_html(chat_id, "🔖 متن یا لینک نشانک جدید را بفرستید (برای لغو: /cancel):", None, None).await;
            true
        }
        "ui_reminders" => {
            tg.answer_cb(cb_id, None, false).await;
            let n = store.count_pending_reminders(uid);
            let txt = format!("⏰ <b>یادآورهای فعال:</b> <b>{}</b> مورد\n\nبرای ثبت سریع: <code>/remind 30 پیام</code>", n);
            let kb = vec![
                vec![InlineBtn::cb("➕ ثبت یادآور سفارشی", "ui_rem_new")],
                vec![InlineBtn::cb("🔙 بازگشت", "ui_account_hub")],
            ];
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(kb)).await;
            true
        }
        "ui_rem_new" => {
            tg.answer_cb(cb_id, None, false).await;
            store.set_state(uid, Some("waiting_rem_custom"), "");
            let _ = tg.send_html(chat_id, "⏰ مثال: <code>30 چک کردن گزارش</code> را بفرستید (/cancel لغو):", None, None).await;
            true
        }
        "ui_settings" => {
            tg.answer_cb(cb_id, None, false).await;
            let (txt, kb) = build_user_settings_view(store, uid);
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(kb)).await;
            true
        }
        "tog_u_notif" => {
            let k = format!("u_notif_{}", uid);
            let nxt = if store.get_cfg(&k, "on") == "on" { "off" } else { "on" };
            store.set_cfg(&k, nxt);
            tg.answer_cb(cb_id, Some(if nxt == "on" { "اعلان‌ها روشن شد 🔔" } else { "اعلان‌ها خاموش شد 🔕" }), false).await;
            let (txt, kb) = build_user_settings_view(store, uid);
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(kb)).await;
            true
        }
        "tog_u_autovoice" => {
            let k = format!("u_autovoice_{}", uid);
            let nxt = if store.get_cfg(&k, "off") == "on" { "off" } else { "on" };
            store.set_cfg(&k, nxt);
            tg.answer_cb(cb_id, Some(if nxt == "on" { "پاسخ صوتی روشن شد 🎙" } else { "پاسخ صوتی خاموش شد" }), false).await;
            let (txt, kb) = build_user_settings_view(store, uid);
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(kb)).await;
            true
        }
        "tog_u_style" => {
            let k = format!("u_style_{}", uid);
            let nxt = match store.get_cfg(&k, "balanced").as_str() {
                "balanced" => "concise",
                "concise" => "detailed",
                _ => "balanced",
            };
            store.set_cfg(&k, nxt);
            tg.answer_cb(cb_id, Some(&format!("سبک پاسخ: {}", nxt)), false).await;
            let (txt, kb) = build_user_settings_view(store, uid);
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(kb)).await;
            true
        }
        "tog_vidpreset" => {
            let k = format!("u_vidpreset_{}", uid);
            let nxt = match store.get_cfg(&k, "balanced").as_str() {
                "balanced" => "high",
                "high" => "ultra",
                "ultra" => "extreme",
                _ => "balanced",
            };
            store.set_cfg(&k, nxt);
            tg.answer_cb(cb_id, Some(&format!("پیش‌تنظیم ویدیو: {}", nxt)), false).await;
            let (txt, kb) = build_user_settings_view(store, uid);
            let _ = tg.edit_html(chat_id, msg_id, &txt, Some(kb)).await;
            true
        }
        "ui_daily_bonus" => {
            let today = innovations::now_jalali_str();
            let day_key = today.split_whitespace().next().unwrap_or(&today).to_string();
            let ck = format!("daily_claim_{}", uid);
            if store.get_cfg(&ck, "") == day_key {
                tg.answer_cb(cb_id, Some("امروز قبلاً پاداش روزانه را گرفته‌اید!"), true).await;
            } else {
                store.set_cfg(&ck, &day_key);
                let new_score = store.add_score(uid, 50);
                tg.answer_cb(cb_id, Some("🎉 +۵۰ امتیاز روزانه اضافه شد!"), false).await;
                let _ = tg.send_html(chat_id, &format!("🎁 پاداش روزانه ثبت شد! امتیاز فعلی: <b>{}</b>", new_score), None, None).await;
            }
            true
        }
        "ui_daily_spin" => {
            let today = innovations::now_jalali_str();
            let day_key = today.split_whitespace().next().unwrap_or(&today).to_string();
            let ck = format!("spin_claim_{}", uid);
            if store.get_cfg(&ck, "") == day_key {
                tg.answer_cb(cb_id, Some("چرخ شانس امروز را قبلاً چرخانده‌اید!"), true).await;
            } else {
                store.set_cfg(&ck, &day_key);
                let prizes = [20_i64, 35, 50, 75, 100, 150];
                let idx = ((uid.unsigned_abs() as usize) + (chrono_like_now_sec() as usize)) % prizes.len();
                let won = prizes[idx];
                let new_score = store.add_score(uid, won);
                tg.answer_cb(cb_id, Some(&format!("🎰 برنده +{} امتیاز!", won)), false).await;
                let _ = tg.send_html(chat_id, &format!("🎰 تبریک! در چرخ شانس <b>+{}</b> امتیاز بردید.\nامتیاز کل: <b>{}</b>", won, new_score), None, None).await;
            }
            true
        }
        "ui_onboarding_tour" => {
            tg.answer_cb(cb_id, None, false).await;
            let txt = "🚀 <b>تور آشنایی سریع با ربات (گام ۱ از ۳)</b>\n\n\
                       ۱. برای پرسش از هوش مصنوعی کافیست پیام بفرستید یا از <code>/agent</code> استفاده کنید.\n\
                       ۲. برای دانلود لینک یوتیوب/اینستاگرام، فقط لینک را در پی‌وی بفرستید.\n\
                       ۳. برای مدیریت گروه خودتان، ربات را ادمین کرده و <code>/setup</code> بزنید.";
            let kb = vec![
                vec![InlineBtn::cb("گام ۲ از ۳ ➡️", "onb_step_2")],
                vec![InlineBtn::cb("🏠 منوی اصلی", "ui_main")],
            ];
            let _ = tg.edit_html(chat_id, msg_id, txt, Some(kb)).await;
            true
        }
        "ui_market_board" => {
            tg.answer_cb(cb_id, None, false).await;
            let snap = market::fetch_market_snapshot(&tg.http).await;
            let kb = vec![
                vec![InlineBtn::cb("🔄 بروزرسانی", "ui_market_board"), InlineBtn::cb("🫧 حباب طلا", "cpri_bubble")],
                vec![InlineBtn::cb("🔙 بازگشت", "ui_market_hub")],
            ];
            let _ = tg.edit_html(chat_id, msg_id, &market::format_full_market_board(&snap), Some(kb)).await;
            true
        }
        "ui_prices" => {
            tg.answer_cb(cb_id, None, false).await;
            let kb = vec![
                vec![InlineBtn::cb("💵 دلار", "cpri_USD"), InlineBtn::cb("₮ تتر", "cpri_USDT"), InlineBtn::cb("🥇 طلا ۱۸", "cpri_GOLD18")],
                vec![InlineBtn::cb("₿ بیت‌کوین", "cpri_BTC"), InlineBtn::cb("Ξ اتریوم", "cpri_ETH"), InlineBtn::cb("◎ سولانا", "cpri_SOL")],
                vec![InlineBtn::cb("🔙 بازگشت", "ui_market_hub")],
            ];
            let _ = tg.edit_html(chat_id, msg_id, "💹 ارز مورد نظر را برای کارت قیمت ۳D انتخاب کنید:", Some(kb)).await;
            true
        }
        "ui_challenge" => {
            tg.answer_cb(cb_id, None, false).await;
            let txt = "🎁 <b>سیستم چالش و قرعه‌کشی</b>\n\n\
                       برای ساخت قرعه‌کشی جدید در کانال یا گروه، روی دکمه زیر بزنید:";
            let kb = vec![
                vec![InlineBtn::cb("➕ ساخت قرعه‌کشی", "ch_create")],
                vec![InlineBtn::cb("📋 قرعه‌کشی‌های من", "ch_my")],
                vec![InlineBtn::cb("🔙 بازگشت", "ui_fun_hub")],
            ];
            let _ = tg.edit_html(chat_id, msg_id, txt, Some(kb)).await;
            true
        }
        "ui_feedback" => {
            tg.answer_cb(cb_id, None, false).await;
            store.set_state(uid, Some("waiting_feedback"), "");
            let kb = vec![vec![InlineBtn::cb("❌ لغو", "ui_cancel_fb")]];
            let _ = tg.send_html(chat_id, "💬 پیام یا پیشنهاد خود را بنویسید:", None, Some(kb)).await;
            true
        }
        "ui_cancel_fb" | "ui_cancel_anon" => {
            store.set_state(uid, None, "");
            tg.answer_cb(cb_id, Some("لغو شد."), false).await;
            true
        }
        _ if data.starts_with("onb_step_") => {
            tg.answer_cb(cb_id, None, false).await;
            let step = &data["onb_step_".len()..];
            let (txt, kb) = if step == "2" {
                (
                    "🚀 <b>تور آشنایی (گام ۲ از ۳)</b>\n\n\
                     از ابزارهای بازار، مبدل‌ها، ماشین‌حساب، QR، ایمیل موقت و ساخت تصویر/ویدیو از منو استفاده کنید.",
                    vec![vec![InlineBtn::cb("گام ۳ از ۳ ➡️", "onb_step_3")]],
                )
            } else {
                (
                    "✅ <b>تور آشنایی پایان یافت!</b>\n\nهمه‌چیز آماده است. موفق باشید!",
                    vec![vec![InlineBtn::cb("🏠 شروع از منوی اصلی", "ui_main")]],
                )
            };
            let _ = tg.edit_html(chat_id, msg_id, txt, Some(kb)).await;
            true
        }
        _ if data.starts_with("ui_all_caps_p_") => {
            tg.answer_cb(cb_id, None, false).await;
            let key = &data["ui_all_caps_p_".len()..];
            let (state, prompt) = match key {
                "ai" => ("waiting_ai", "💬 پیام خود را برای هوش مصنوعی بفرستید:"),
                "image" => ("waiting_ai_image", "🎨 توضیح تصویر مورد نظرتان را بنویسید:"),
                "coder" => ("waiting_ai_coder", "👨‍💻 سوال یا تسک برنامه‌نویسی خود را بنویسید:"),
                "search" => ("waiting_ai_search", "🔎 موضوع تحقیق عمیق را بفرستید:"),
                "study" => ("waiting_ai_study", "📚 سوال درسی یا جزوه خود را بفرستید:"),
                "idea" => ("waiting_ai_idea", "💡 موضوعی که ایده می‌خواهید را بفرستید:"),
                "tts" => ("waiting_tts", "🎙 متنی که می‌خواهید به ویس تبدیل شود را بفرستید:"),
                "stt" => ("waiting_stt", "📝 ویس یا فایل صوتی را بفرستید تا به متن تبدیل شود:"),
                "yt" => ("waiting_yt_pro_url", "▶️ لینک یوتیوب را بفرستید:"),
                "ig" => ("waiting_ig", "📸 لینک پست یا ریلز اینستاگرام را بفرستید:"),
                "music" => ("waiting_music_search", "🎵 نام آهنگ یا خواننده را بنویسید:"),
                "igmusic" => ("waiting_ig_music", "🎶 لینک ریلز اینستاگرام را برای یافتن موزیک بفرستید:"),
                "hunt" => ("waiting_file_hunter", "🕵️ نام فایل یا نرم‌افزار مورد جستجو را بفرستید:"),
                "zip" => ("waiting_batch_zip", "🗜 لینک‌های فایل را در چند خط بفرستید تا ZIP شود:"),
                "vcomp" => ("waiting_video_compress", "📉 ویدیو را برای فشرده‌سازی ارسال کنید:"),
                "pdf" => ("waiting_pdf_maker", "📄 متن PDF فارسی را بفرستید:"),
                "calc" => ("waiting_calc", "🧮 عبارت ریاضی را بفرستید:"),
                "abjad" => ("waiting_abjad", "🔢 نام یا عبارت را برای محاسبه ابجد بفرستید:"),
                "tr" => ("waiting_tr", "🌐 متن را برای ترجمه بفرستید:"),
                "rewrite" => ("waiting_rewrite", "✍️ متن را برای بازنویسی حرفه‌ای بفرستید:"),
                "qr" => ("waiting_qr_create_text", "📱 متن یا لینک را برای ساخت QR بفرستید:"),
                "qrread" => ("waiting_qr_read_photo", "📷 عکس حاوی QR را بفرستید:"),
                "conv" => ("waiting_curr_conv", "💱 مثال: <code>100 USD to IRR</code> را بفرستید:"),
                _ => ("waiting_ai", "💬 پیام خود را بفرستید:"),
            };
            store.set_state(uid, Some(state), "");
            let _ = tg
                .send_html(
                    chat_id,
                    &format!("{}\n\n<i>برای لغو: /cancel</i>", prompt),
                    None,
                    None,
                )
                .await;
            true
        }
        _ => false,
    }
}

fn chrono_like_now_sec() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_all_9_ui_hubs_non_empty() {
        let store = Store::open_memory().unwrap();
        let cfg = Config::default();
        assert_eq!(UI_HUB_IDS.len(), 9);
        for id in UI_HUB_IDS {
            let (txt, kb) = build_hub_view(id, &store, &cfg, 123, true);
            assert!(!txt.is_empty(), "hub {} empty text", id);
            assert!(!kb.is_empty(), "hub {} empty keyboard", id);
        }
    }

    #[test]
    fn test_inline_results_calc_and_abjad() {
        let store = Store::open_memory().unwrap();
        let res = build_inline_results(&store, "TestBot", 42, "12*5");
        let arr = res.as_array().unwrap();
        assert!(arr.len() >= 4);
        assert_eq!(arr[0]["id"], "inline_calc");
    }
}
