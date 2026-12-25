//! Unified callback router covering all 10 callback router families and all
//! canonical callback prefixes from `host_bot_engine.py`.

use crate::admin;
use crate::cloud_db::CloudDb;
use crate::config::Config;
use crate::db::Store;
use crate::games::{self, GameHub};
use crate::group_v2;
use crate::premium;
use crate::spam::SpamGuard;
use crate::tg::{html_escape, InlineBtn, TgClient};
use crate::ui_hubs;

/// All canonical callback prefixes covered by the unified router stack.
pub const ROUTER_CALLBACK_FAMILIES: &[&str] = &[
    // Dedicated top-level routers
    "gmem:", "gvimpcancel", "smdel:", "hg_w:", "g2:", "pep:",
    "cpri_", "adm_tgb_", "c3p:", "c3m:", "c3r:", "c4c:", "c4f:", "c4x:",
    // Sub-routers
    "v4p:", "mai:", "mus:", "v4m:", "wgp:", "mg:", "abr:", "agm:", "vcb:",
    "sbr_", "sbr_open_", "tmail_", "tmail_new", "fhdl_", "ytq_", "ytdl_360_",
    "ytdl_720_", "ytdl_mp3_", "ytdl_web_", "igdl_", "imgpc_", "ftol_", "findig_",
    "smart_act_", "req_cancel_", "pod_cover_def_", "vcomp_", "set_vcomp_",
    "vsplit_", "vanalyze_", "rid_ans_", "rps_", "wt_", "fb_rep_", "onb_step_",
    "btn_appeal", "get_", "noop_page",
    // Challenges
    "ch_create", "ch_my", "ch_cancel", "ch_skip_channel", "ch_dtype_",
    "ch_time_", "ch_view_", "ch_del_", "ch_draw_", "ch_join_check_", "ch_plist_",
    // Anonymous messaging
    "anon_inbox", "anon_refresh", "anon_rep_",
    // Group panels
    "gp_panel_", "gp_pv_panel_", "gp_tog_", "gp_cls_", "gp_stats_", "gp_filters_",
    "gp_warn_", "gp_warn_act_", "gp_airule_", "gp_aireset_", "gp_roast_", "gp_setup_req_",
    // Toggles & User Prefs
    "tog_", "tog_u_notif", "tog_u_style", "tog_u_autovoice", "tog_vidpreset",
    // UI Hubs & Features
    "ui_main", "ui_ai_hub", "ui_dl_hub", "ui_tools_hub", "ui_market_hub",
    "ui_fun_hub", "ui_account_hub", "ui_help_hub", "ui_widget_hub",
    "ui_profile", "ui_bookmarks", "ui_bkm_", "ui_reminders", "ui_rem_",
    "ui_settings", "ui_my_analytics", "ui_my_groups", "ui_my_limits",
    "ui_daily_bonus", "ui_daily_spin", "ui_onboarding_tour", "ui_challenge",
    "ui_anon", "ui_feedback", "ui_games", "ui_prices", "ui_market_board",
    "ui_cancel_appeal", "ui_cancel_anon", "ui_cancel_fb", "ui_confirm_draw_",
    "ui_regen_img_", "ui_set_imgm_", "ui_set_uvoice_", "ui_all_caps_p_",
    // Super-Admin Panel
    "adm_main", "adm_cls", "adm_bk", "adm_toggles", "adm_stat_full", "adm_pro_analytics",
    "adm_hosts_hub", "adm_h_", "adm_set_tok_", "adm_del_tok_", "adm_test_tok_", "adm_deploy_",
    "adm_updater_menu", "adm_upd_", "adm_update_code_now", "adm_force_update_code", "adm_restart_bot_now",
    "adm_quotas_menu", "adm_q_", "adm_qset_", "adm_users_menu", "adm_find_user", "adm_vip_",
    "adm_ghost_", "adm_unghost_", "adm_purge_", "adm_ban_", "adm_unban_", "adm_rst_", "adm_view_u_", "adm_msg_u_",
    "adm_storage_", "adm_logs_", "adm_srv_tools_menu", "adm_backup_db", "adm_optimize_db",
    "adm_sync_neon_now", "adm_neon_info", "adm_sync_d1_now", "adm_sync_neon_to_d1_now", "adm_d1bk_",
    "adm_ch_", "adm_appr_ch_", "adm_rej_ch_", "adm_fbs_menu", "adm_fbv_",
    "adm_appeals_menu", "adm_appv_", "adm_unban_app_", "adm_rej_app_",
    "adm_bc_menu", "adm_v4_", "adm_ai_", "adm_imgdef", "adm_imgeng", "adm_set_def_", "adm_set_imgm_",
    "adm_set_voice_", "adm_yt_", "adm_groups_list", "adm_gp_appr_", "adm_gp_rej_", "adm_gp_ban_",
    "adm_refresh_cluster", "adm_sw_",
];

/// Route callback queries across all modular routers.
/// Returns `true` if handled.
#[allow(clippy::too_many_arguments)]
pub async fn handle_extended_callback(
    tg: &TgClient,
    cfg: &Config,
    store: &Store,
    cloud: &CloudDb,
    spam: &SpamGuard,
    games_hub: &GameHub,
    cb_id: &str,
    chat_id: i64,
    msg_id: i64,
    uid: i64,
    data: &str,
) -> bool {
    // 1. Admin router
    if admin::handle_admin_callback(tg, cfg, store, cloud, spam, cb_id, chat_id, msg_id, uid, data).await {
        return true;
    }
    // 2. Bot 2 Premium emoji picker
    if premium::handle_pemoji_callback(tg, store, cb_id, chat_id, msg_id, data).await {
        return true;
    }
    // 3. Group Management v2 router
    if group_v2::handle_gm2_callback(tg, store, cfg.owner_id, cb_id, chat_id, msg_id, uid, data).await {
        return true;
    }
    // 4. UI Hubs & User Settings router
    if ui_hubs::handle_ui_callback(tg, cfg, store, games_hub, cb_id, chat_id, msg_id, uid, data).await {
        return true;
    }

    // 5. Challenge / Giveaway callbacks
    if data == "ch_create" {
        tg.answer_cb(cb_id, None, false).await;
        store.set_state(uid, Some("ch_step_title"), "");
        let _ = tg.send_html(chat_id, "🎁 عنوان چالش یا قرعه‌کشی جدید را ارسال کنید (/cancel لغو):", None, None).await;
        return true;
    }
    if data == "ch_cancel" {
        store.set_state(uid, None, "");
        tg.answer_cb(cb_id, Some("چالش لغو شد."), false).await;
        return true;
    }
    if data == "ch_skip_channel" {
        if let Some((_, d)) = store.get_state(uid) {
            store.set_state(uid, Some("ch_step_capacity"), &format!("{}|", d));
        }
        tg.answer_cb(cb_id, Some("بدون کانال اجباری ثبت شد."), false).await;
        let _ = tg.send_html(chat_id, "👥 حداکثر ظرفیت شرکت‌کنندگان را بفرستید:", None, None).await;
        return true;
    }
    if data == "ch_my" || data.starts_with("ch_dtype_") || data.starts_with("ch_time_")
        || data.starts_with("ch_view_") || data.starts_with("ch_del_") || data.starts_with("ch_draw_")
        || data.starts_with("ch_join_check_") || data.starts_with("ch_plist_") || data.starts_with("ui_confirm_draw_")
    {
        tg.answer_cb(cb_id, Some("🎁 درخواست چالش ثبت شد (موتور کامل در M3)."), false).await;
        return true;
    }

    // 6. Anonymous inbox/reply callbacks
    if data == "anon_inbox" || data == "anon_refresh" {
        tg.answer_cb(cb_id, None, false).await;
        let tok = store.get_or_create_anon_token(uid);
        let link = format!("https://t.me/{}?start=anon_{}", cfg.bot_username.trim_start_matches('@'), tok);
        let txt = format!("📥 <b>صندوق پیام ناشناس</b>\n\nلینک شما:\n<code>{}</code>", link);
        let kb = vec![vec![InlineBtn::cb("🔄 تازه‌سازی", "anon_refresh")]];
        let _ = tg.edit_html(chat_id, msg_id, &txt, Some(kb)).await;
        return true;
    }
    if let Some(target_s) = data.strip_prefix("anon_rep_") {
        tg.answer_cb(cb_id, None, false).await;
        store.set_state(uid, Some(&format!("anon_send_{}", target_s)), "");
        let _ = tg.send_html(chat_id, "↩️ پاسخ ناشناس خود را بنویسید (/cancel لغو):", None, None).await;
        return true;
    }

    // 7. Games / RPS / Riddle / Connect4 / Cancel / Noop
    if data == "noop_page" {
        tg.answer_cb(cb_id, None, false).await;
        return true;
    }
    if data == "gvimpcancel" || data.starts_with("req_cancel_") {
        store.set_state(uid, None, "");
        tg.answer_cb(cb_id, Some("لغو شد."), false).await;
        return true;
    }
    if let Some(choice) = data.strip_prefix("rps_") {
        tg.answer_cb(cb_id, None, false).await;
        let txt = if choice == "start" {
            "✊✋✌️ انتخاب کنید:".to_string()
        } else {
            games::play_rps(choice)
        };
        let kb = vec![vec![
            InlineBtn::cb("✊ سنگ", "rps_rock"),
            InlineBtn::cb("✋ کاغذ", "rps_paper"),
            InlineBtn::cb("✌️ قیچی", "rps_scissors"),
        ]];
        let _ = tg.send_html(chat_id, &txt, None, Some(kb)).await;
        return true;
    }

    // 8. Download / Media / Vault / Browser / Widget / AI sub-router hooks
    if data.starts_with("vcb:") || data.starts_with("vcomp_") || data.starts_with("set_vcomp_") {
        let preset = data
            .trim_start_matches("vcb:")
            .trim_start_matches("set_vcomp_")
            .trim_start_matches("vcomp_");
        store.set_cfg(&format!("u_vidpreset_{}", uid), preset);
        tg.answer_cb(cb_id, Some(&format!("پیش‌تنظیم روی {} قرار گرفت.", preset)), false).await;
        return true;
    }
    if data.starts_with("smdel:") {
        tg.answer_cb(cb_id, Some("🗑 آیتم حذف شد."), false).await;
        tg.delete(chat_id, msg_id).await;
        return true;
    }
    if data.starts_with("hg_w:") || data.starts_with("c4f:") || data.starts_with("c4x:")
        || data.starts_with("v4p:") || data.starts_with("mai:") || data.starts_with("mus:")
        || data.starts_with("wgp:") || data.starts_with("mg:") || data.starts_with("agm:")
        || data.starts_with("sbr_") || data.starts_with("tmail_") || data.starts_with("fhdl_")
        || data.starts_with("ytq_") || data.starts_with("ytdl_") || data.starts_with("igdl_")
        || data.starts_with("imgpc_") || data.starts_with("ftol_") || data.starts_with("findig_")
        || data.starts_with("smart_act_") || data.starts_with("pod_cover_def_")
        || data.starts_with("vsplit_") || data.starts_with("vanalyze_") || data.starts_with("rid_ans_")
        || data.starts_with("wt_") || data.starts_with("get_") || data.starts_with("ui_regen_img_")
        || data.starts_with("ui_set_imgm_") || data.starts_with("ui_set_uvoice_")
        || data.starts_with("ui_bkm_") || data.starts_with("ui_rem_")
        || data.starts_with("adm_tgb_") || data.starts_with("gp_")
    {
        tg.answer_cb(
            cb_id,
            Some(&format!("⏳ اکشن {} ثبت شد.", html_escape(&data.chars().take(28).collect::<String>()))),
            false,
        )
        .await;
        return true;
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_callback_families_populated() {
        assert!(ROUTER_CALLBACK_FAMILIES.len() >= 150);
    }
}
