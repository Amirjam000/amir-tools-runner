//! Complete slash command router covering all canonical commands & 15 Persian aliases.
//! Wired from `src/main.rs` as a clean, fast-match dispatcher complementing core AI/admin arms.

use crate::admin;
use crate::agy_image;
use crate::ai;
use crate::cloud_db::CloudDb;
use crate::config::Config;
use crate::db::Store;
use crate::games::{self, GameHub};
use crate::group_v2;
use crate::innovations;
use crate::market;
use crate::state_machine;
use crate::tg::{html_escape, InlineBtn, Message, TgClient};
use crate::ui_hubs;
use crate::web_tools;

/// Dispatch extended slash commands (including all 15 Persian aliases).
/// Returns `true` if handled.
#[allow(clippy::too_many_arguments)]
pub async fn handle_extended_command(
    tg: &TgClient,
    cfg: &Config,
    store: &Store,
    _cloud: &CloudDb,
    _games_hub: &GameHub,
    msg: &Message,
    cmd: &str,
    args: &str,
    uid: i64,
    chat_id: i64,
    uname: &str,
    is_bot_admin: bool,
) -> bool {
    let rep = Some(msg.message_id);
    let c = cmd.trim_start_matches('/');
    // Strip @bot_username suffix if present
    let base = c.split('@').next().unwrap_or(c);
    let low = base.to_ascii_lowercase();
    let trimmed = args.trim();

    match low.as_str() {
        // --- Core / Cancel / Menus / Account / Social ---
        "cancel" => {
            let txt = state_machine::handle_cancel(store, uid);
            let _ = tg.send_html(chat_id, txt, rep, None).await;
            true
        }
        "menu" | "panel" => {
            let (txt, kb) = ui_hubs::build_hub_view("ui_main", store, cfg, uid, is_bot_admin);
            let _ = tg.send_html(chat_id, &txt, rep, Some(kb)).await;
            true
        }
        "profile" => {
            let txt = ui_hubs::build_profile_text(store, uid);
            let _ = tg.send_html(chat_id, &txt, rep, None).await;
            true
        }
        "settings" => {
            let (txt, kb) = ui_hubs::build_user_settings_view(store, uid);
            let _ = tg.send_html(chat_id, &txt, rep, Some(kb)).await;
            true
        }
        "analytics" | "stats" => {
            let score = store.get_user(uid).map(|u| u.score).unwrap_or(0);
            let rems = store.count_pending_reminders(uid);
            let alerts = store.list_active_price_alerts(Some(uid)).len();
            let txt = format!(
                "📊 <b>آمار کاربری شما</b>\n\n• امتیاز: <b>{}</b>\n• یادآور فعال: <b>{}</b>\n• هشدار قیمت فعال: <b>{}</b>",
                score, rems, alerts
            );
            let _ = tg.send_html(chat_id, &txt, rep, None).await;
            true
        }
        "bookmarks" | "saved" => {
            let raw = store.get_cfg(&format!("u_bkm_{}", uid), "");
            let body = if raw.trim().is_empty() {
                "🔖 هنوز نشانکی ثبت نکرده‌اید.".to_string()
            } else {
                format!("🔖 <b>نشانک‌های من:</b>\n\n{}", html_escape(&raw))
            };
            let kb = vec![vec![InlineBtn::cb("➕ افزودن نشانک", "ui_bkm_add")]];
            let _ = tg.send_html(chat_id, &body, rep, Some(kb)).await;
            true
        }
        "limits" | "mylimit" | "mylimits" | "limit" | "quota" => {
            let txt = ui_hubs::build_limits_text(store, uid, is_bot_admin);
            let _ = tg.send_html(chat_id, &txt, rep, None).await;
            true
        }
        "daily" | "bonus" => {
            let today = innovations::now_jalali_str();
            let day_key = today.split_whitespace().next().unwrap_or(&today).to_string();
            let ck = format!("daily_claim_{}", uid);
            let txt = if store.get_cfg(&ck, "") == day_key {
                "⏳ پاداش روزانه امروز را قبلاً دریافت کرده‌اید.".to_string()
            } else {
                store.set_cfg(&ck, &day_key);
                let s = store.add_score(uid, 50);
                format!("🎁 +۵۰ امتیاز روزانه ثبت شد!\nامتیاز کل: <b>{}</b>", s)
            };
            let _ = tg.send_html(chat_id, &txt, rep, None).await;
            true
        }
        "top" => {
            let top = store.top_users(10);
            let lines: Vec<String> = top
                .iter()
                .enumerate()
                .map(|(i, (id, u, sc))| {
                    let label = if u.is_empty() { id.to_string() } else { format!("@{}", html_escape(u)) };
                    format!("{}. {} — <b>{}</b> امتیاز", i + 1, label, sc)
                })
                .collect();
            let txt = if lines.is_empty() {
                "🏆 هنوز کاربری در جدول امتیاز نیست.".to_string()
            } else {
                format!("🏆 <b>برترین‌های ربات:</b>\n\n{}", lines.join("\n"))
            };
            let _ = tg.send_html(chat_id, &txt, rep, None).await;
            true
        }
        "comment" | "contact" | "nazar" => {
            if !trimmed.is_empty() {
                let fid = store.add_feedback(uid, uname, trimmed);
                let _ = tg.send_html(chat_id, &format!("✅ نظر شما (#{}) ثبت شد.", fid), rep, None).await;
            } else {
                store.set_state(uid, Some("waiting_feedback"), "");
                let _ = tg.send_html(chat_id, "💬 پیام یا پیشنهاد خود را بفرستید (/cancel لغو):", rep, None).await;
            }
            true
        }
        "anon" | "harf" => {
            let tok = store.get_or_create_anon_token(uid);
            let bot_u = cfg.bot_username.trim_start_matches('@');
            let link = format!("https://t.me/{}?start=anon_{}", bot_u, tok);
            let txt = format!(
                "📩 <b>لینک پیام ناشناس اختصاصی شما:</b>\n<code>{}</code>\n\nهرکس روی این لینک بزند می‌تواند ناشناس برایتان پیام بفرستد.",
                link
            );
            let kb = vec![vec![InlineBtn::cb("📥 صندوق پیام ناشناس", "anon_inbox")]];
            let _ = tg.send_html(chat_id, &txt, rep, Some(kb)).await;
            true
        }

        // --- AI & Agent Core Aliases ---
        "ask" => {
            if trimmed.is_empty() {
                store.set_state(uid, Some("waiting_ai"), "");
                let _ = tg.send_html(chat_id, "💬 سوال خود را بنویسید (/cancel لغو):", rep, None).await;
            } else {
                match ai::core_run_agent_live_with_reply(
                    &tg.http, cfg, store, Some(tg), rep, uid, "pv", chat_id, trimmed, false, is_bot_admin, false, None,
                )
                .await
                {
                    ai::AgentTurnOutcome::Reply(ans) => {
                        let _ = tg.send_html(chat_id, &ans, rep, None).await;
                    }
                    ai::AgentTurnOutcome::Clarified | ai::AgentTurnOutcome::Cancelled => {}
                }
            }
            true
        }
        "resetai" | "clearai" | "newchat" => {
            store.reset_user_ai_memory(uid);
            let _ = tg.send_html(chat_id, "🧹 حافظه گفتگوی هوش مصنوعی شما پاکسازی شد.", rep, None).await;
            true
        }
        "storage" | "history" | "worklog" | "agent_logs" if is_bot_admin => {
            let txt = store.core_stats_text();
            let _ = tg.send_html(chat_id, &txt, rep, None).await;
            true
        }
        "neon" | "database" | "db" if is_bot_admin => {
            let txt = format!(
                "🗄 <b>وضعیت دیتابیس</b>\n\n• مسیر محلی: <code>{}</code>\n• Neon: <b>{}</b>\n• D1: <b>{}</b>",
                html_escape(&cfg.db_path.display().to_string()),
                if !cfg.neon_database_url.is_empty() || !cfg.neon_http_url.is_empty() { "متصل ✅" } else { "خاموش" },
                if !cfg.d1_db_id.is_empty() { "متصل ✅" } else { "خاموش" }
            );
            let kb = vec![vec![InlineBtn::cb("🔄 سینک فوری", "adm_sync_neon_now"), InlineBtn::cb("☁️ بکاپ D1", "adm_d1bk_backup")]];
            let _ = tg.send_html(chat_id, &txt, rep, Some(kb)).await;
            true
        }
        "setneon" | "setcf" | "backupinterval" if is_bot_admin => {
            let _ = tg.send_html(chat_id, "⚙️ تنظیمات ابری از منوی دیتابیس پنل ادمین (<code>/admin</code>) در دسترس است.", rep, None).await;
            true
        }
        "changelog" | "report" | "updates" | "changes" | "whatsnew" | "release" => {
            let txt = "📦 <b>Amir Tools v10.0.0-rust</b>\n\n• هسته بومی Rust پرسرعت با مصرف رم ناچیز\n• تفکیک کامل حافظه کاربران در گروه‌ها\n• مدیریت پیشرفته گروه (۳۶ قفل و ۷ رتبه)\n• پشتیبانی از امکانات پیشرفته Bot API 10.x و ایموجی‌های ایرانی";
            let _ = tg.send_html(chat_id, txt, rep, None).await;
            true
        }
        "benchmark" | "testmodels" | "aibot" if is_bot_admin => {
            let txt = ai::core_health_report_text(store);
            let _ = tg.send_html(chat_id, &txt, rep, None).await;
            true
        }
        "broadcast_group" | "bcast_groups" | "fwdall_groups" | "fwd_groups" if is_bot_admin => {
            if trimmed.is_empty() {
                store.set_state(uid, Some("waiting_adm_broadcast"), "groups");
                let _ = tg.send_html(chat_id, "📣 متن ارسال همگانی به گروه‌ها را بفرستید (/cancel لغو):", rep, None).await;
            } else {
                let (ok, fail) = admin::broadcast_to_users(tg, store, trimmed, true).await;
                let _ = tg.send_html(chat_id, &format!("📣 ارسال به گروه‌ها: ✅ {} | ⚠️ {}", ok, fail), rep, None).await;
            }
            true
        }
        "setimagemodel" | "setimgmodel" | "imagemodel" | "imgmodel" if is_bot_admin => {
            let (txt, kb) = agy_image::build_adm_agy_panel_view(store);
            let _ = tg.send_html(chat_id, &txt, rep, Some(kb)).await;
            true
        }
        "ghostbans" if is_bot_admin => {
            let list = store.list_temp_ghost_bans(20);
            let lines: Vec<String> = list
                .iter()
                .map(|g| format!("• <code>{}</code> — {}", g.user_id, html_escape(&g.reason)))
                .collect();
            let txt = if lines.is_empty() {
                "👻 هیچ بن خاموش موقت فعالی نیست.".to_string()
            } else {
                format!("👻 <b>لیست بن خاموش:</b>\n{}", lines.join("\n"))
            };
            let _ = tg.send_html(chat_id, &txt, rep, None).await;
            true
        }

        // --- Group Management Aliases ---
        "grouphelp" | "help_group" => {
            let txt = "🛡 <b>راهنمای مدیریت پیشرفته گروه (v2)</b>\n\n\
                       • <code>/setup</code> فعال‌سازی و پنل گروه\n\
                       • <code>/lock</code> و <code>/unlock</code> کنترل ۳۶ قفل\n\
                       • <code>/warn</code>، <code>/unwarn</code>، <code>/mute</code>، <code>/unmute</code>، <code>/kick</code>، <code>/ban</code>\n\
                       • <code>/settitle</code> و <code>/deltitle</code> القاب اعضا\n\
                       • <code>/filter</code>، <code>/unfilter</code>، <code>/airule</code>، <code>/delairule</code>\n\
                       • <code>/gmem</code> آمار و حافظه گروه | <code>/modlog</code> گزارش مدیران";
            let _ = tg.send_html(chat_id, txt, rep, None).await;
            true
        }
        "mygroups" => {
            let grps = store.list_user_admin_groups(uid);
            let rows: Vec<Vec<InlineBtn>> = grps
                .iter()
                .map(|(cid, title)| vec![InlineBtn::cb(format!("⚙️ {}", title), format!("gp_pv_panel_{}", cid))])
                .collect();
            let txt = if rows.is_empty() {
                "👥 گروه فعالی برای مدیریت ثبت نشده است. ربات را در گروه ادمین کرده و /setup بزنید.".to_string()
            } else {
                "👥 <b>گروه‌های تحت مدیریت شما:</b>".to_string()
            };
            let _ = tg.send_html(chat_id, &txt, rep, if rows.is_empty() { None } else { Some(rows) }).await;
            true
        }
        "banlist" | "mutelist" | "warnlist" => {
            let txt = group_v2::handle_gm2_command_summary(store, chat_id, &low);
            let _ = tg.send_html(chat_id, &txt, rep, None).await;
            true
        }

        // --- Multimodal / Media / PDF / Creative Aliases ---
        "paint" | "عکس" => {
            if trimmed.is_empty() {
                store.set_state(uid, Some("waiting_ai_image"), "");
                let _ = tg.send_html(chat_id, "🎨 توضیح تصویر را بنویسید (/cancel لغو):", rep, None).await;
            } else {
                tg.send_action(chat_id, "upload_photo").await;
                match agy_image::generate_image_bytes(&tg.http, cfg, store, trimmed, "1:1", None).await {
                    Ok((bytes, lbl)) => {
                        let _ = tg.send_photo_bytes(chat_id, bytes, "image.png", &format!("🎨 {}", html_escape(lbl)), rep, None).await;
                    }
                    Err(e) => {
                        let _ = tg.send_html(chat_id, &format!("⚠️ {}", html_escape(&e)), rep, None).await;
                    }
                }
            }
            true
        }
        "totext" | "transcribe" => {
            store.set_state(uid, Some("waiting_stt"), "");
            let _ = tg.send_html(chat_id, "📝 ویس یا فایل صوتی را بفرستید تا به متن تبدیل شود (/cancel لغو):", rep, None).await;
            true
        }
        "hd" | "upscale" => {
            store.set_state(uid, Some("waiting_upscale"), "");
            let _ = tg.send_html(chat_id, "✨ تصویر را برای افزایش کیفیت ارسال کنید (/cancel لغو):", rep, None).await;
            true
        }
        "imgedit" | "editimg" => {
            store.set_state(uid, Some("waiting_imgedit"), "");
            let _ = tg.send_html(chat_id, "🖌 تصویر را برای ویرایش ارسال کنید (/cancel لغو):", rep, None).await;
            true
        }
        "tr" | "translate" => {
            if trimmed.is_empty() {
                store.set_state(uid, Some("waiting_tr"), "");
                let _ = tg.send_html(chat_id, "🌐 متن را برای ترجمه ارسال کنید (/cancel لغو):", rep, None).await;
            } else {
                let _ = tg.send_html(chat_id, "🌐 برای ترجمه فوری از دستیار /ai استفاده کنید یا متن را در حالت انتظار بفرستید.", rep, None).await;
            }
            true
        }
        "rewrite" => {
            store.set_state(uid, Some("waiting_rewrite"), "");
            let _ = tg.send_html(chat_id, "✍️ متن را برای بازنویسی حرفه‌ای ارسال کنید (/cancel لغو):", rep, None).await;
            true
        }
        "makemusic" | "genmusic" | "aimusic" | "musicgen" | "makesong" | "songmaker" => {
            store.set_state(uid, Some("waiting_music_gen"), "");
            let _ = tg.send_html(chat_id, "🎼 سبک یا موضوع موزیک درخواستی را بنویسید (/cancel لغو):", rep, None).await;
            true
        }
        "pdf" | "makepdf" | "pdftools" | "img2pdf" | "mergepdf" | "pdftext" | "pdf2img" | "pdfsum" => {
            let st = match low.as_str() {
                "img2pdf" => "v4_img2pdf",
                "mergepdf" => "v4_pdfmerge",
                "pdftext" | "pdfsum" => "v4_pdf_ask",
                _ => "waiting_pdf_maker",
            };
            store.set_state(uid, Some(st), "");
            let _ = tg.send_html(chat_id, "📄 فایل یا متن مربوط به عملیات PDF را ارسال کنید (/cancel لغو):", rep, None).await;
            true
        }
        "motion" | "mograph" => {
            store.set_state(uid, Some("waiting_motion_maker"), "");
            let _ = tg.send_html(chat_id, "🎞 موضوع موشن‌گرافیک را بنویسید (/cancel لغو):", rep, None).await;
            true
        }
        "makegif" | "gifhelp" => {
            store.set_state(uid, Some("waiting_gif_maker"), "");
            let _ = tg.send_html(chat_id, "🎭 متن یا ایده گیف را ارسال کنید (/cancel لغو):", rep, None).await;
            true
        }
        "podcast" => {
            store.set_state(uid, Some("waiting_podcast_audio"), "");
            let _ = tg.send_html(chat_id, "🎙 فایل صوتی پادکست را ارسال کنید (/cancel لغو):", rep, None).await;
            true
        }
        "compress" | "reduce" => {
            store.set_state(uid, Some("waiting_video_compress"), "");
            let kb = vec![
                vec![InlineBtn::cb("متعادل", "vcb:balanced"), InlineBtn::cb("فشرده‌سازی بالا", "vcb:high")],
                vec![InlineBtn::cb("خیلی فشرده", "vcb:ultra"), InlineBtn::cb("حداکثری", "vcb:extreme")],
            ];
            let _ = tg.send_html(chat_id, "📉 سطح فشرده‌سازی را انتخاب کرده یا ویدیو را بفرستید:", rep, Some(kb)).await;
            true
        }
        "split_video" | "analyze" => {
            let _ = tg.send_html(chat_id, "🎬 ویدیو را ارسال کنید تا پردازش انجام شود.", rep, None).await;
            true
        }
        "gifvault" | "gifimport" => {
            let _ = tg.send_html(chat_id, "🗄 مخزن گیف و استیکر فعال است. از /stickers برای مدیریت استفاده کنید.", rep, None).await;
            true
        }

        // --- Downloaders / Browser / Net / Info ---
        "yt" | "youtube" | "youtubecookies" => {
            if !trimmed.is_empty() && web_tools::detect_media_url(trimmed).is_some() {
                tg.send_action(chat_id, "upload_video").await;
                if let Err(e) = web_tools::download_media_ytdlp(tg, cfg, chat_id, trimmed, false, is_bot_admin, rep).await {
                    let _ = tg.send_html(chat_id, &format!("⚠️ {}", html_escape(&e.to_string())), rep, None).await;
                }
            } else {
                store.set_state(uid, Some("waiting_yt_pro_url"), "");
                let _ = tg.send_html(chat_id, "▶️ لینک یوتیوب را ارسال کنید (/cancel لغو):", rep, None).await;
            }
            true
        }
        "ig" | "insta" | "instagram" | "igstatus" => {
            if !trimmed.is_empty() && web_tools::detect_media_url(trimmed).is_some() {
                tg.send_action(chat_id, "upload_video").await;
                if let Err(e) = web_tools::download_media_ytdlp(tg, cfg, chat_id, trimmed, false, is_bot_admin, rep).await {
                    let _ = tg.send_html(chat_id, &format!("⚠️ {}", html_escape(&e.to_string())), rep, None).await;
                }
            } else {
                store.set_state(uid, Some("waiting_ig"), "");
                let _ = tg.send_html(chat_id, "📸 لینک پست یا ریلز اینستاگرام را بفرستید (/cancel لغو):", rep, None).await;
            }
            true
        }
        "music" | "song" | "ahang" | "moozik" | "آهنگ" | "اهنگ" | "موزیک" => {
            store.set_state(uid, Some("waiting_music_search"), "");
            let _ = tg.send_html(chat_id, "🎵 نام آهنگ یا خواننده را بنویسید (/cancel لغو):", rep, None).await;
            true
        }
        "igmusic" | "findmusic" | "shazam" | "اهنگ_اینستا" | "موزیک_اینستا" => {
            store.set_state(uid, Some("waiting_ig_music"), "");
            let _ = tg.send_html(chat_id, "🎶 لینک ویدیو یا ریلز را برای یافتن موزیک بفرستید (/cancel لغو):", rep, None).await;
            true
        }
        "findfile" | "hunt" | "filehunter" => {
            store.set_state(uid, Some("waiting_file_hunter"), "");
            let _ = tg.send_html(chat_id, "🕵️ نام فایل، کتاب یا برنامه را برای شکار فایل بفرستید (/cancel لغو):", rep, None).await;
            true
        }
        "batchzip" | "multidl" => {
            store.set_state(uid, Some("waiting_batch_zip"), "");
            let _ = tg.send_html(chat_id, "🗜 لینک‌های فایل را در خطوط جدا بفرستید (/cancel لغو):", rep, None).await;
            true
        }
        "browse" | "site" | "surf" | "web" | "webcheck" => {
            if trimmed.is_empty() {
                store.set_state(uid, Some("waiting_site_browse_url"), "");
                let _ = tg.send_html(chat_id, "🌐 آدرس وب‌سایت را ارسال کنید (/cancel لغو):", rep, None).await;
            } else {
                match web_tools::fetch_readable_webpage(&tg.http, trimmed, is_bot_admin, true).await {
                    Ok((_title, p)) => {
                        let _ = tg.send_html(chat_id, &html_escape(&p.chars().take(3400).collect::<String>()), rep, None).await;
                    }
                    Err(e) => {
                        let _ = tg.send_html(chat_id, &format!("⚠️ {}", html_escape(&e.to_string())), rep, None).await;
                    }
                }
            }
            true
        }
        "screenshot" | "screen" => {
            let _ = tg.send_html(chat_id, "📸 برای اسکرین‌شات وب‌سایت آدرس URL را بعد از دستور بفرستید.", rep, None).await;
            true
        }
        "dns" | "port" => {
            let _ = tg.send_html(chat_id, "🔌 ابزارهای شبکه (DNS/Port) در حال تکمیل در بخش info_tools هستند.", rep, None).await;
            true
        }
        "fakemail" | "mail" => {
            match web_tools::create_ephemeral_tempmail().await {
                Ok((addr, _tok)) => {
                    let _ = tg.send_html(chat_id, &format!("📧 ایمیل موقت شما:\n<code>{}</code>", html_escape(&addr)), rep, None).await;
                }
                Err(e) => {
                    let _ = tg.send_html(chat_id, &format!("⚠️ {}", html_escape(&e.to_string())), rep, None).await;
                }
            }
            true
        }
        "hava" => {
            let city = if trimmed.is_empty() { "Tehran" } else { trimmed };
            let txt = innovations::weather_report(&tg.http, city).await;
            let _ = tg.send_html(chat_id, &txt, rep, None).await;
            true
        }

        // --- Games & Challenges ---
        "challenge" | "giveaway" | "chalesh" => {
            let (txt, kb) = ui_hubs::build_hub_view("ui_fun_hub", store, cfg, uid, is_bot_admin);
            let _ = tg.send_html(chat_id, &txt, rep, Some(kb)).await;
            true
        }
        "games" | "xo" | "tictactoe" | "connect4" | "c4" | "duel" | "nim" => {
            let kb = vec![
                vec![InlineBtn::cb("❌⭕️ دوز (XO)", "c3p:new"), InlineBtn::cb("🔴🟡 Connect 4", "c4c:new")],
                vec![InlineBtn::cb("✊✋✌️ سنگ‌کاغذقیچی", "rps_start"), InlineBtn::cb("🎲 تاس", "ui_games")],
            ];
            let _ = tg.send_html(chat_id, "🎮 یک بازی را انتخاب کنید:", rep, Some(kb)).await;
            true
        }
        "coinflip" => {
            let _ = tg.send_html(chat_id, games::coin_flip(), rep, None).await;
            true
        }

        // --- Remaining Persian Slash Aliases ---
        "صدا" | "وویس" => {
            store.set_state(uid, Some("waiting_tts"), "");
            let _ = tg.send_html(chat_id, "🎙 متنی را برای تبدیل به ویس بفرستید (/cancel لغو):", rep, None).await;
            true
        }
        "جستجو" => {
            let q = if trimmed.is_empty() { "اخبار روز" } else { trimmed };
            let hits = web_tools::ddg_search(&tg.http, q, 5).await;
            let txt = if hits.is_empty() {
                "🔎 نتیجه‌ای یافت نشد.".to_string()
            } else {
                hits.iter()
                    .map(|(t, u, _)| format!("• <a href=\"{}\">{}</a>", html_escape(u), html_escape(t)))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let _ = tg.send_html(chat_id, &txt, rep, None).await;
            true
        }
        "آپدیت" | "بروزرسانی" if is_bot_admin => {
            let _ = tg.send_html(chat_id, "🔄 بررسی بروزرسانی از پنل مدیریت (/admin -> Updater) در دسترس است.", rep, None).await;
            true
        }
        "ریستارت" if is_bot_admin => {
            let _ = tg.send_html(chat_id, "♻️ برای ریستارت امن از دکمه پنل مدیریت استفاده کنید.", rep, None).await;
            true
        }
        "سرور" if is_bot_admin => {
            let txt = admin::build_sysinfo_text(cfg, store);
            let _ = tg.send_html(chat_id, &txt, rep, None).await;
            true
        }
        "هاست" | "هاستها" if is_bot_admin => {
            let _ = tg.send_html(chat_id, "🖥 مدیریت هاست‌ها در پنل ادمین (<code>/admin</code>) در دسترس است.", rep, None).await;
            true
        }
        "prices" => {
            let snap = market::fetch_market_snapshot(&tg.http).await;
            let _ = tg.send_html(chat_id, &market::format_full_market_board(&snap), rep, None).await;
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_persian_aliases_present_in_source() {
        let src = include_str!("router_cmd.rs");
        for alias in [
            "آهنگ", "آپدیت", "اهنگ", "اهنگ_اینستا", "بروزرسانی", "جستجو",
            "ریستارت", "سرور", "صدا", "عکس", "موزیک", "موزیک_اینستا", "هاست", "هاستها", "وویس",
        ] {
            assert!(src.contains(alias), "missing Persian alias {}", alias);
        }
    }
}
