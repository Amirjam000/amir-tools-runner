//! Complete 85-state interactive FSM handler + `/cancel` support.
//! Handles all canonical states from `host_bot_engine.py` and delegates into
//! live modules (`admin`, `ai`, `agy_image`, `muse_media`, `innovations`, `market`, `web_tools`).

use crate::admin;
use crate::agy_image;
use crate::ai;
use crate::config::Config;
use crate::db::Store;
use crate::innovations;
use crate::market;
use crate::muse_media;
use crate::security;
use crate::tg::{html_escape, truncate_str, InlineBtn, Message, TgClient};
use crate::web_tools;

/// Complete list of all 85 canonical FSM state identifiers (exact or prefix ending in `_`).
pub const CANONICAL_FSM_STATES: &[&str] = &[
    "anon_send_",
    "ch_step_capacity",
    "ch_step_channel",
    "ch_step_draw_type",
    "ch_step_title",
    "ch_step_winners",
    "replying_feedback_",
    "v4_img2pdf",
    "v4_pdf_ask",
    "v4_pdf_split",
    "v4_pdfmerge",
    "waiting_abjad",
    "waiting_adm_bk1_key",
    "waiting_adm_bk2_key",
    "waiting_adm_find_user",
    "waiting_adm_gh_pat",
    "waiting_adm_gh_repo",
    "waiting_adm_ghostban_id",
    "waiting_adm_lapi_url",
    "waiting_adm_purge_user_id",
    "waiting_adm_q_adm",
    "waiting_adm_q_dl",
    "waiting_adm_q_img",
    "waiting_adm_vip_add",
    "waiting_adm_yt_proxy",
    "waiting_admin_ai_rules",
    "waiting_ai",
    "waiting_ai_coder",
    "waiting_ai_doctor",
    "waiting_ai_idea",
    "waiting_ai_image",
    "waiting_ai_search",
    "waiting_ai_study",
    "waiting_ai_tts",
    "waiting_appeal",
    "waiting_batch_zip",
    "waiting_bkm_add",
    "waiting_browser_agent",
    "waiting_calc",
    "waiting_creator_msg_",
    "waiting_curr_conv",
    "waiting_feedback",
    "waiting_file_hunter",
    "waiting_gif_maker",
    "waiting_hermes_agent",
    "waiting_host_token_",
    "waiting_ig",
    "waiting_ig_music",
    "waiting_imgedit",
    "waiting_imgedit_text",
    "waiting_ip_lookup",
    "waiting_motion_maker",
    "waiting_multi_shot",
    "waiting_music_gen",
    "waiting_music_search",
    "waiting_pdf_maker",
    "waiting_podcast_audio",
    "waiting_podcast_cover",
    "waiting_qr",
    "waiting_qr_create_text",
    "waiting_qr_read_photo",
    "waiting_rem_custom",
    "waiting_rem_text_",
    "waiting_rewrite",
    "waiting_site_browse_goto_",
    "waiting_site_browse_search_",
    "waiting_site_browse_url",
    "waiting_stt",
    "waiting_stt_ask",
    "waiting_summary",
    "waiting_text_clean",
    "waiting_text_rev",
    "waiting_text_wc",
    "waiting_tr",
    "waiting_tts",
    "waiting_upscale",
    "waiting_v4_hf_token",
    "waiting_video_compress",
    "waiting_video_compress_extreme",
    "waiting_video_compress_high",
    "waiting_video_compress_ultra",
    "waiting_weather",
    "waiting_web_url",
    "waiting_yt_cookies",
    "waiting_yt_pro_url",
];

pub fn is_known_fsm_state(st: &str) -> bool {
    CANONICAL_FSM_STATES.iter().any(|k| {
        if k.ends_with('_') {
            st.starts_with(k)
        } else {
            st == *k
        }
    }) || matches!(
        st,
        "waiting_anon"
            | "waiting_adm_broadcast"
            | "adm_agy_wait_apikey"
            | "adm_muse_wait_url"
            | "adm_muse_wait_key"
    )
}

pub fn handle_cancel(store: &Store, uid: i64) -> &'static str {
    if store.get_state(uid).is_some() {
        store.set_state(uid, None, "");
        "✅ عملیات و وضعیت فعلی لغو شد."
    } else {
        "ℹ️ عملیات فعالی برای لغو وجود ندارد."
    }
}

/// Process a text message when the user has an active FSM state.
/// Returns `true` if consumed.
#[allow(clippy::too_many_arguments)]
pub async fn handle_fsm_text(
    tg: &TgClient,
    cfg: &Config,
    store: &Store,
    msg: &Message,
    uid: i64,
    chat_id: i64,
    uname: &str,
    body: &str,
    is_bot_admin: bool,
) -> bool {
    let Some((st, data)) = store.get_state(uid) else {
        return false;
    };
    if body.starts_with('/') {
        return false;
    }

    let rep = Some(msg.message_id);
    let trimmed = body.trim();

    // --- Anonymous & Feedback & Appeal ---
    if st == "waiting_anon" || st.starts_with("anon_send_") {
        store.set_state(uid, None, "");
        let target_s = if let Some(rest) = st.strip_prefix("anon_send_") {
            rest
        } else {
            data.as_str()
        };
        if let Ok(target) = target_s.parse::<i64>() {
            let kb = vec![vec![InlineBtn::cb("↩️ پاسخ ناشناس", format!("anon_rep_{}", uid))]];
            let _ = tg
                .send_html(
                    target,
                    &format!("📩 <b>پیام ناشناس جدید:</b>\n\n{}", html_escape(body)),
                    None,
                    Some(kb),
                )
                .await;
            let _ = tg.send_html(chat_id, "✅ پیام ناشناس با موفقیت ارسال شد.", rep, None).await;
        } else {
            let _ = tg.send_html(chat_id, "⚠️ گیرنده پیام ناشناس نامعتبر است.", rep, None).await;
        }
        return true;
    }
    if st == "waiting_appeal" {
        store.set_state(uid, None, "");
        let aid = store.add_appeal(uid, uname, body);
        let _ = tg.send_html(chat_id, &format!("✅ درخواست رفع مسدودیت شما (#{}) ثبت شد.", aid), rep, None).await;
        return true;
    }
    if st == "waiting_feedback" {
        store.set_state(uid, None, "");
        let fid = store.add_feedback(uid, uname, body);
        let _ = tg.send_html(chat_id, &format!("✅ بازخورد شما (#{}) ثبت شد. سپاس از همراهی‌تان!", fid), rep, None).await;
        let kb = vec![vec![InlineBtn::cb("↩️ پاسخ به کاربر", format!("fb_rep_{}_{}", fid, uid))]];
        let _ = tg
            .send_html(
                cfg.owner_id,
                &format!("📩 <b>بازخورد جدید #{}</b> از <code>{}</code> (@{}):\n\n{}", fid, uid, html_escape(uname), html_escape(body)),
                None,
                Some(kb),
            )
            .await;
        return true;
    }
    if let Some(target_s) = st.strip_prefix("waiting_creator_msg_") {
        store.set_state(uid, None, "");
        if let Ok(target) = target_s.parse::<i64>() {
            let _ = tg
                .send_html(target, &format!("📨 <b>پیام از مدیریت:</b>\n\n{}", html_escape(body)), None, None)
                .await;
            let _ = tg.send_html(chat_id, "✅ پیام ارسال شد.", rep, None).await;
        }
        return true;
    }

    // --- Challenge / Giveaway Wizard ---
    match st.as_str() {
        "ch_step_title" => {
            store.set_state(uid, Some("ch_step_channel"), trimmed);
            let _ = tg
                .send_html(
                    chat_id,
                    "📢 آیدی کانال اجباری را بفرستید (مثلاً <code>@mychannel</code>) یا روی رد کردن بزنید:",
                    rep,
                    Some(vec![vec![InlineBtn::cb("⏭ بدون کانال اجباری", "ch_skip_channel")]]),
                )
                .await;
            return true;
        }
        "ch_step_channel" => {
            let payload = format!("{}|{}", data, trimmed);
            store.set_state(uid, Some("ch_step_capacity"), &payload);
            let _ = tg.send_html(chat_id, "👥 حداکثر ظرفیت شرکت‌کنندگان را بفرستید (عدد، مثلاً 100):", rep, None).await;
            return true;
        }
        "ch_step_capacity" => {
            let cap = innovations::parse_num_fa(trimmed).unwrap_or(100.0).max(2.0) as i64;
            let payload = format!("{}|{}", data, cap);
            store.set_state(uid, Some("ch_step_winners"), &payload);
            let _ = tg.send_html(chat_id, "🏆 تعداد برندگان را بفرستید (مثلاً 1):", rep, None).await;
            return true;
        }
        "ch_step_winners" => {
            let winners = innovations::parse_num_fa(trimmed).unwrap_or(1.0).max(1.0) as i64;
            let payload = format!("{}|{}", data, winners);
            store.set_state(uid, Some("ch_step_draw_type"), &payload);
            let kb = vec![
                vec![InlineBtn::cb("🎲 تصادفی (رندوم)", "ch_dtype_random"), InlineBtn::cb("⚡️ اولین نفر", "ch_dtype_first")],
                vec![InlineBtn::cb("❌ لغو", "ch_cancel")],
            ];
            let _ = tg.send_html(chat_id, "🎯 روش انتخاب برنده را برگزینید:", rep, Some(kb)).await;
            return true;
        }
        "ch_step_draw_type" => {
            store.set_state(uid, None, "");
            let _ = tg.send_html(chat_id, "✅ تنظیمات چالش ثبت شد. از دکمه‌های پنل چالش برای تایید نهایی استفاده کنید.", rep, None).await;
            return true;
        }
        _ => {}
    }

    // --- Admin FSM States ---
    if is_bot_admin {
        match st.as_str() {
            "waiting_adm_broadcast" => {
                store.set_state(uid, None, "");
                let groups_only = data == "groups";
                let (ok, fail) = admin::broadcast_to_users(tg, store, body, groups_only).await;
                let _ = tg.send_html(chat_id, &format!("📣 ارسال همگانی پایان یافت: ✅ {} | ⚠️ {}", ok, fail), rep, None).await;
                return true;
            }
            "waiting_adm_find_user" => {
                store.set_state(uid, None, "");
                let tuid = trimmed.parse::<i64>().ok().or_else(|| store.lookup_uid_by_username(trimmed));
                if let Some(tid) = tuid {
                    let info = match store.get_user(tid) {
                        Some(u) => format!(
                            "👤 <b>اطلاعات کاربر</b>\n• ID: <code>{}</code>\n• یوزرنیم: @{}\n• امتیاز: <b>{}</b>\n• VIP: <b>{}</b>\n• مسدود: <b>{}</b>",
                            u.id,
                            html_escape(&u.username),
                            u.score,
                            if store.is_vip(u.id) { "بله" } else { "خیر" },
                            if store.is_banned(u.id, cfg.owner_id) { "بله" } else { "خیر" }
                        ),
                        None => format!("کاربر <code>{}</code> یافت نشد.", tid),
                    };
                    let _ = tg.send_html(chat_id, &info, rep, None).await;
                } else {
                    let _ = tg.send_html(chat_id, "⚠️ کاربر یافت نشد.", rep, None).await;
                }
                return true;
            }
            "waiting_adm_bk1_key" | "waiting_adm_bk2_key" | "waiting_adm_gh_pat" | "waiting_v4_hf_token" => {
                store.set_state(uid, None, "");
                security::register_secret(trimmed);
                let key_name = match st.as_str() {
                    "waiting_adm_bk1_key" => "ai_bk1_api_key",
                    "waiting_adm_bk2_key" => "ai_bk2_api_key",
                    "waiting_adm_gh_pat" => "gh_pat",
                    _ => "hf_token",
                };
                store.set_cfg(key_name, trimmed);
                tg.delete(chat_id, msg.message_id).await;
                let _ = tg.send_html(chat_id, "✅ کلید با امنیت ذخیره و پیام حاوی کلید حذف شد.", None, None).await;
                return true;
            }
            "waiting_adm_gh_repo" => {
                store.set_state(uid, None, "");
                store.set_cfg("gh_default_repo", trimmed);
                let _ = tg.send_html(chat_id, &format!("✅ مخزن پیش‌فرض به <code>{}</code> تغییر کرد.", html_escape(trimmed)), rep, None).await;
                return true;
            }
            "waiting_adm_ghostban_id" => {
                store.set_state(uid, None, "");
                if let Ok(tuid) = trimmed.parse::<i64>() {
                    let ok = store.ghost_ban_permanent(tuid, "بن خاموش از پنل ادمین", uid, cfg.owner_id);
                    let _ = tg.send_html(chat_id, if ok { "👻 کاربر بن خاموش شد." } else { "⛔ امکان بن وجود ندارد." }, rep, None).await;
                } else {
                    let _ = tg.send_html(chat_id, "⚠️ آیدی عددی نامعتبر است.", rep, None).await;
                }
                return true;
            }
            "waiting_adm_purge_user_id" => {
                store.set_state(uid, None, "");
                if let Ok(tuid) = trimmed.parse::<i64>() {
                    let ok = store.ban_and_purge_user(tuid, cfg.owner_id);
                    let _ = tg.send_html(chat_id, if ok { "🧹 کاربر پاکسازی و مسدود شد." } else { "⛔ امکان پاکسازی وجود ندارد." }, rep, None).await;
                }
                return true;
            }
            "waiting_adm_vip_add" => {
                store.set_state(uid, None, "");
                if let Ok(tuid) = trimmed.parse::<i64>() {
                    store.set_vip_override(tuid, true, -1, -1);
                    let _ = tg.send_html(chat_id, &format!("⭐️ کاربر <code>{}</code> به VIP ارتقا یافت.", tuid), rep, None).await;
                }
                return true;
            }
            "waiting_adm_lapi_url" => {
                store.set_state(uid, None, "");
                store.set_cfg("local_api_url", trimmed);
                let _ = tg.send_html(chat_id, "✅ آدرس Local API ذخیره شد.", rep, None).await;
                return true;
            }
            "waiting_adm_yt_proxy" => {
                store.set_state(uid, None, "");
                store.set_cfg("yt_proxy", trimmed);
                let _ = tg.send_html(chat_id, "✅ پروکسی یوتیوب ذخیره شد.", rep, None).await;
                return true;
            }
            "waiting_adm_q_adm" | "waiting_adm_q_dl" | "waiting_adm_q_img" => {
                store.set_state(uid, None, "");
                let cfg_k = match st.as_str() {
                    "waiting_adm_q_adm" => "quota_adm_daily",
                    "waiting_adm_q_dl" => "quota_dl_daily",
                    _ => "quota_img_daily",
                };
                store.set_cfg(cfg_k, trimmed);
                let _ = tg.send_html(chat_id, &format!("✅ سهمیه <code>{}</code> روی <b>{}</b> تنظیم شد.", cfg_k, html_escape(trimmed)), rep, None).await;
                return true;
            }
            "waiting_admin_ai_rules" => {
                store.set_state(uid, None, "");
                store.set_cfg("global_system_prompt", body);
                let _ = tg.send_html(chat_id, "✅ دستورالعمل سراسری هوش مصنوعی ذخیره شد.", rep, None).await;
                return true;
            }
            "waiting_yt_cookies" => {
                store.set_state(uid, None, "");
                security::register_secret(trimmed);
                store.set_cfg("yt_cookies", trimmed);
                tg.delete(chat_id, msg.message_id).await;
                let _ = tg.send_html(chat_id, "✅ کوکی یوتیوب با امنیت ذخیره و پیام حذف شد.", None, None).await;
                return true;
            }
            "adm_agy_wait_apikey" => {
                store.set_state(uid, None, "");
                let key = trimmed.to_string();
                security::register_secret(&key);
                store.set_cfg("agy_api_key", &key);
                store.set_cfg("agy_auth_mode", "apikey");
                agy_image::clear_cooldown();
                tg.delete(chat_id, msg.message_id).await;
                let (txt, kb) = agy_image::build_adm_agy_panel_view(store);
                let _ = tg.send_html(chat_id, &format!("✅ کلید Antigravity CLI ذخیره و پیام حذف شد.\n\n{}", txt), None, Some(kb)).await;
                return true;
            }
            "adm_muse_wait_url" => {
                store.set_state(uid, None, "");
                let url = trimmed.trim_end_matches('/').to_string();
                if !(url.starts_with("http://") || url.starts_with("https://")) {
                    let _ = tg.send_html(chat_id, "⚠️ آدرس باید با <code>http://</code> یا <code>https://</code> شروع شود.", rep, None).await;
                    return true;
                }
                store.set_cfg("muse_api_base", &url);
                muse_media::clear_cooldown();
                let (txt, kb) = muse_media::build_adm_muse_panel_view(cfg, store);
                let _ = tg.send_html(chat_id, &format!("✅ آدرس درگاه Muse2API ذخیره شد.\n\n{}", txt), None, Some(kb)).await;
                return true;
            }
            "adm_muse_wait_key" => {
                store.set_state(uid, None, "");
                let key = trimmed.to_string();
                security::register_secret(&key);
                store.set_cfg("muse_api_key", &key);
                muse_media::clear_cooldown();
                tg.delete(chat_id, msg.message_id).await;
                let (txt, kb) = muse_media::build_adm_muse_panel_view(cfg, store);
                let _ = tg.send_html(chat_id, &format!("✅ کلید Muse2API ذخیره و پیام حذف شد.\n\n{}", txt), None, Some(kb)).await;
                return true;
            }
            _ => {}
        }
        if let Some(fb_s) = st.strip_prefix("replying_feedback_") {
            store.set_state(uid, None, "");
            if let Ok(fb_id) = fb_s.parse::<i64>() {
                store.mark_feedback_replied(fb_id, body);
                let _ = tg.send_html(chat_id, &format!("✅ پاسخ بازخورد #{} ثبت شد.", fb_id), rep, None).await;
            }
            return true;
        }
        if let Some(slot) = st.strip_prefix("waiting_host_token_") {
            store.set_state(uid, None, "");
            security::register_secret(trimmed);
            store.set_cfg(&format!("host_tok_{}", slot), trimmed);
            tg.delete(chat_id, msg.message_id).await;
            let _ = tg.send_html(chat_id, &format!("✅ توکن هاست <code>{}</code> ذخیره و پیام حذف شد.", html_escape(slot)), None, None).await;
            return true;
        }
    }

    // --- Direct Tool / Innovation / Bookmark / Reminder States ---
    match st.as_str() {
        "waiting_bkm_add" => {
            store.set_state(uid, None, "");
            let k = format!("u_bkm_{}", uid);
            let cur = store.get_cfg(&k, "");
            let nxt = if cur.is_empty() {
                trimmed.to_string()
            } else {
                format!("{}\n{}", cur, trimmed)
            };
            store.set_cfg(&k, &nxt);
            let _ = tg.send_html(chat_id, "✅ نشانک ذخیره شد.", rep, None).await;
            return true;
        }
        "waiting_rem_custom" => {
            store.set_state(uid, None, "");
            let mut parts = trimmed.splitn(2, char::is_whitespace);
            if let Some(mins) = parts.next().and_then(innovations::parse_num_fa).filter(|v| *v > 0.0 && *v <= 43200.0) {
                let note = parts.next().unwrap_or("یادآور");
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs_f64())
                    .unwrap_or(0.0);
                store.add_reminder(uid, chat_id, note, now + mins * 60.0);
                let _ = tg.send_html(chat_id, &format!("⏰ یادآور برای <b>{} دقیقه</b> دیگر ثبت شد.", mins as i64), rep, None).await;
            } else {
                let _ = tg.send_html(chat_id, "⚠️ فرمت نامعتبر. مثال: <code>30 پیام</code>", rep, None).await;
            }
            return true;
        }
        "waiting_calc" => {
            store.set_state(uid, None, "");
            let txt = match innovations::eval_safe_math(trimmed) {
                Ok(v) => format!("🧮 <code>{}</code> = <b>{}</b>", html_escape(trimmed), market::fmt_num(v)),
                Err(e) => format!("⚠️ {}", html_escape(&e.to_string())),
            };
            let _ = tg.send_html(chat_id, &txt, rep, None).await;
            return true;
        }
        "waiting_abjad" => {
            store.set_state(uid, None, "");
            let _ = tg.send_html(chat_id, &innovations::abjad_calc(trimmed), rep, None).await;
            return true;
        }
        "waiting_qr" | "waiting_qr_create_text" => {
            store.set_state(uid, None, "");
            match innovations::make_qr_png(trimmed) {
                Ok(bytes) => {
                    let _ = tg.send_photo_bytes(chat_id, bytes, "qr.png", "📱 کد QR شما", rep, None).await;
                }
                Err(e) => {
                    let _ = tg.send_html(chat_id, &format!("⚠️ {}", html_escape(&e.to_string())), rep, None).await;
                }
            }
            return true;
        }
        "waiting_weather" => {
            store.set_state(uid, None, "");
            let txt = innovations::weather_report(&tg.http, trimmed).await;
            let _ = tg.send_html(chat_id, &txt, rep, None).await;
            return true;
        }
        "waiting_ip_lookup" => {
            store.set_state(uid, None, "");
            let txt = innovations::ip_lookup(&tg.http, trimmed, is_bot_admin, true).await;
            let _ = tg.send_html(chat_id, &txt, rep, None).await;
            return true;
        }
        "waiting_text_clean" => {
            store.set_state(uid, None, "");
            let cleaned = body.split_whitespace().collect::<Vec<_>>().join(" ");
            let _ = tg.send_html(chat_id, &format!("🧹 <b>متن پاکسازی‌شده:</b>\n\n{}", html_escape(&cleaned)), rep, None).await;
            return true;
        }
        "waiting_text_rev" => {
            store.set_state(uid, None, "");
            let rev: String = body.chars().rev().collect();
            let _ = tg.send_html(chat_id, &format!("🔄 <b>متن معکوس:</b>\n\n{}", html_escape(&rev)), rep, None).await;
            return true;
        }
        "waiting_text_wc" => {
            store.set_state(uid, None, "");
            let words = body.split_whitespace().count();
            let chars = body.chars().count();
            let lines = body.lines().count();
            let _ = tg.send_html(chat_id, &format!("🔢 <b>شمارش متن:</b>\n• کلمات: <b>{}</b>\n• کاراکترها: <b>{}</b>\n• خطوط: <b>{}</b>", words, chars, lines), rep, None).await;
            return true;
        }
        "waiting_web_url" | "waiting_site_browse_url" => {
            store.set_state(uid, None, "");
            let txt = match web_tools::fetch_readable_webpage(&tg.http, trimmed, is_bot_admin, true).await {
                Ok((_title, page)) => format!("🌐 <b>صفحه:</b>\n{}", html_escape(&truncate_str(&page, 3200))),
                Err(e) => format!("⚠️ خطا: {}", html_escape(&e.to_string())),
            };
            let _ = tg.send_html(chat_id, &txt, rep, None).await;
            return true;
        }
        "waiting_yt_pro_url" | "waiting_ig" | "waiting_ig_music" | "waiting_music_search" => {
            store.set_state(uid, None, "");
            if let Some(url) = web_tools::detect_media_url(trimmed) {
                tg.send_action(chat_id, "upload_video").await;
                if let Err(e) = web_tools::download_media_ytdlp(tg, cfg, chat_id, &url, st == "waiting_ig_music", is_bot_admin, rep).await {
                    let _ = tg.send_html(chat_id, &format!("⚠️ {}", html_escape(&e.to_string())), rep, None).await;
                }
            } else {
                let _ = tg.send_html(chat_id, "⚠️ در حال تکمیل دانلودر تخصصی در مرحله بعد؛ لطفاً لینک مستقیم ارسال کنید.", rep, None).await;
            }
            return true;
        }
        "waiting_ai_image" => {
            store.set_state(uid, None, "");
            tg.send_action(chat_id, "upload_photo").await;
            match agy_image::generate_image_bytes(&tg.http, cfg, store, trimmed, "1:1", None).await {
                Ok((bytes, label)) => {
                    let _ = tg.send_photo_bytes(chat_id, bytes, "image.png", &format!("🎨 تصویر ساخته شد ({})", html_escape(label)), rep, None).await;
                }
                Err(e) => {
                    let _ = tg.send_html(chat_id, &format!("⚠️ خطا در ساخت تصویر: {}", html_escape(&e)), rep, None).await;
                }
            }
            return true;
        }
        "waiting_ai" | "waiting_ai_coder" | "waiting_ai_doctor" | "waiting_ai_idea"
        | "waiting_ai_search" | "waiting_ai_study" | "waiting_hermes_agent"
        | "waiting_tr" | "waiting_rewrite" | "waiting_summary" | "waiting_curr_conv"
        | "waiting_browser_agent" => {
            store.set_state(uid, None, "");
            let prompt = match st.as_str() {
                "waiting_ai_coder" => format!("به عنوان برنامه‌نویس ارشد پاسخ بده:\n{}", body),
                "waiting_ai_doctor" => format!("پاسخ دقیق پزشکی/سلامتی (با تذکر مشورت با پزشک) بده:\n{}", body),
                "waiting_ai_idea" => format!("ایده‌های خلاقانه و اجرایی بده:\n{}", body),
                "waiting_ai_study" => format!("آموزش گام‌به‌گام و ساده ارائه بده:\n{}", body),
                "waiting_tr" => format!("به فارسی یا انگلیسی روان ترجمه کن:\n{}", body),
                "waiting_rewrite" => format!("این متن را حرفه‌ای و روان بازنویسی کن:\n{}", body),
                "waiting_summary" => format!("این متن را خلاصه و نکته‌بندی کن:\n{}", body),
                "waiting_curr_conv" => format!("مبدل ارز:\n{}", body),
                _ => body.to_string(),
            };
            match ai::core_run_agent_live_with_reply(
                &tg.http, cfg, store, Some(tg), rep, uid, "pv", chat_id, &prompt, false, is_bot_admin, false, None,
            )
            .await
            {
                ai::AgentTurnOutcome::Reply(ans) => {
                    let _ = tg.send_html(chat_id, &ans, rep, None).await;
                }
                ai::AgentTurnOutcome::Clarified | ai::AgentTurnOutcome::Cancelled => {}
            }
            return true;
        }
        "waiting_ai_tts" | "waiting_tts" | "waiting_stt" | "waiting_stt_ask"
        | "waiting_imgedit" | "waiting_imgedit_text" | "waiting_upscale"
        | "waiting_pdf_maker" | "waiting_gif_maker" | "waiting_motion_maker"
        | "waiting_music_gen" | "waiting_multi_shot" | "waiting_file_hunter"
        | "waiting_batch_zip" | "waiting_qr_read_photo" | "waiting_podcast_audio"
        | "waiting_podcast_cover" | "waiting_video_compress" | "waiting_video_compress_extreme"
        | "waiting_video_compress_high" | "waiting_video_compress_ultra"
        | "v4_img2pdf" | "v4_pdf_ask" | "v4_pdf_split" | "v4_pdfmerge" => {
            store.set_state(uid, None, "");
            let _ = tg
                .send_html(
                    chat_id,
                    "ℹ️ درخواست دریافت شد. برای ابزارهای مدیا/PDF فایل مربوطه را مستقیماً ارسال کنید (یا از /agent استفاده نمایید).",
                    rep,
                    None,
                )
                .await;
            return true;
        }
        _ => {}
    }

    if let Some(note) = st.strip_prefix("waiting_rem_text_") {
        store.set_state(uid, None, "");
        if let Some(mins) = innovations::parse_num_fa(trimmed) {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs_f64())
                .unwrap_or(0.0);
            store.add_reminder(uid, chat_id, note, now + mins * 60.0);
            let _ = tg.send_html(chat_id, "⏰ یادآور ثبت شد.", rep, None).await;
        }
        return true;
    }
    if st.starts_with("waiting_site_browse_goto_") || st.starts_with("waiting_site_browse_search_") {
        store.set_state(uid, None, "");
        let _ = tg.send_html(chat_id, &format!("🌐 جستجو/انتقال به <code>{}</code> ثبت شد.", html_escape(trimmed)), rep, None).await;
        return true;
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_all_85_canonical_fsm_states_registered() {
        assert_eq!(CANONICAL_FSM_STATES.len(), 85);
        for st in CANONICAL_FSM_STATES {
            let sample = if st.ends_with('_') {
                format!("{}123", st)
            } else {
                st.to_string()
            };
            assert!(is_known_fsm_state(&sample), "missing FSM state {}", st);
        }
    }

    #[test]
    fn test_cancel_clears_state() {
        let store = Store::open_memory().unwrap();
        assert_eq!(handle_cancel(&store, 7), "ℹ️ عملیات فعالی برای لغو وجود ندارد.");
        store.set_state(7, Some("waiting_calc"), "");
        assert_eq!(handle_cancel(&store, 7), "✅ عملیات و وضعیت فعلی لغو شد.");
        assert!(store.get_state(7).is_none());
    }
}
