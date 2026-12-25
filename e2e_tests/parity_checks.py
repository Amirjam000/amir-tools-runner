#!/usr/bin/env python3
"""1:1 Parity, Hygiene, Req A, Req B, Static Musl, & app.py Gate Checkers.

100% Python 3.12 stdlib-only and 100% offline. Every checker returns a
structured `CheckResult(passed, name, details, errors, metrics)` and genuinely
fails on invalid, incomplete, or broken targets.
"""

from __future__ import annotations

import argparse
import json
import os
import py_compile
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import uuid
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

# Allow standalone `python3 e2e_tests/parity_checks.py ...` without PYTHONPATH.
_REPO_ROOT = Path(__file__).resolve().parent.parent
if str(_REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(_REPO_ROOT))

from e2e_tests.fixtures.make_python_db import (  # noqa: E402
    ALL_22_INDEXES,
    ALL_52_TABLES,
    ALL_SQLITE_TABLES,
    CLOUD_ONLY_TABLES,
    verify_migrated_schema,
)

# ---------------------------------------------------------------------------
# Canonical 1:1 Reference Inventories (from host_bot_engine.py + Req A & B)
# ---------------------------------------------------------------------------

CANONICAL_SQLITE_TABLES: tuple[str, ...] = ALL_SQLITE_TABLES
CANONICAL_CLOUD_TABLES: tuple[str, ...] = CLOUD_ONLY_TABLES
CANONICAL_ALL_TABLES: tuple[str, ...] = ALL_52_TABLES
CANONICAL_SQLITE_INDEXES: tuple[str, ...] = tuple(sorted(ALL_22_INDEXES.keys()))

# ~280+ canonical slash commands (including 15 Persian slash aliases)
CANONICAL_SLASH_COMMANDS_CORE: tuple[str, ...] = (
    # Core/General & Hubs
    "start", "help", "menu", "panel", "admin", "cancel", "settings", "stats", "analytics",
    "profile", "bookmarks", "saved", "limits", "mylimit", "mylimits", "limit", "quota",
    "daily", "bonus", "score", "top", "feedback", "comment", "contact", "nazar", "anon", "harf",
    # Agent Core v3/v4 & AI
    "ai", "ask", "resetai", "clearai", "newchat", "agent", "hermes", "persona", "tone", "memory", "mem",
    "deep", "research", "tldr", "summary", "routine", "macro", "tools", "forged", "mytools",
    "addtool", "addfeature", "addcap", "corestat", "corehealth", "coredecide", "coreopts", "corereport",
    # Bot 2 & Premium
    "bot2", "b2premium", "pemoji",
    # System / Maint / Cloud / Admin
    "sh", "term", "cmd", "exec", "dl", "getfile", "cat", "sysinfo", "files", "storage",
    "history", "worklog", "agent_logs", "bugs", "dbs", "neon", "setneon", "database", "db",
    "sync", "syncdb", "syncd1", "backupinterval", "setcf", "cluster", "hosts", "update", "upgrade",
    "restart", "changelog", "report", "updates", "changes", "whatsnew", "release", "benchmark",
    "testmodels", "aibot", "resetuser", "user", "purgeuser", "addscore", "remscore", "reply",
    "broadcast", "fwdall", "broadcast_groups", "broadcast_group", "bcast_groups", "fwdall_groups",
    "fwd_groups", "setai", "setbase", "setmodel", "setbkai", "setbkbase", "setbkmodel", "setprompt",
    "setvip", "delvip", "resetquota", "setdlquota", "setimgquota", "setimagemodel", "setimgmodel",
    "imagemodel", "imgmodel", "addglobal", "setglobal", "clearglobal", "resetglobal", "viewglobal",
    "spamlist", "spamcfg", "ban", "unban", "ghostban", "unghostban", "ghostbans",
    # Group Management v2
    "setup", "activate", "gmem", "groupdump", "grouphelp", "help_group", "mygroups", "grouppanel",
    "settitle", "deltitle", "mytitle", "rank", "warn", "unwarn", "mute", "unmute", "kick", "del",
    "purge", "pin", "unpin", "lock", "unlock", "filter", "unfilter", "airule", "delairule",
    "id", "info", "whois", "banlist", "mutelist", "warnlist", "modlog", "groups", "link",
    # Multimodal AI & Creative Studio
    "draw", "image", "photo", "pic", "paint", "stt", "text", "totext", "transcribe", "hd", "upscale",
    "imgedit", "editimg", "tts", "voice", "tr", "translate", "rewrite", "makemusic", "genmusic",
    "aimusic", "musicgen", "makesong", "songmaker", "pdf", "makepdf", "pdftools", "img2pdf",
    "mergepdf", "pdftext", "pdf2img", "pdfsum", "motion", "mograph", "gif", "makegif", "gifhelp",
    "podcast", "compress", "reduce", "split_video", "analyze", "widget",
    # Downloaders / Browser / Net / Info
    "yt", "youtube", "ytcookies", "setytcookies", "youtubecookies", "ig", "insta", "instagram",
    "igcookies", "igproxy", "igstatus", "igapikey", "music", "song", "ahang", "moozik",
    "igmusic", "findmusic", "shazam", "findfile", "hunt", "filehunter", "zip", "batchzip", "multidl",
    "browse", "site", "surf", "web", "screenshot", "screen", "ping", "dns", "port", "http", "webcheck",
    "tempmail", "fakemail", "mail", "search", "gh", "weather", "hava", "news", "wiki", "wikipedia",
    "ip", "qr", "pass", "password", "sha", "abjad", "calc", "unit", "split", "loan", "focus",
    "bubble", "digest", "alert", "date", "time", "remind",
    # Sticker/GIF Vault
    "stickers", "gifvault", "gifimport", "gifrebuild",
    # Challenges & Games & Fun
    "challenge", "giveaway", "chalesh", "games", "xo", "doz", "tictactoe", "connect4", "c4",
    "duel", "rps", "nim", "dice", "run", "flip", "coinflip", "quiz", "fal", "joke", "quote",
    # Persian Slash Aliases (15)
    "آهنگ", "آپدیت", "اهنگ", "اهنگ_اینستا", "بروزرسانی", "جستجو", "ریستارت",
    "سرور", "صدا", "عکس", "موزیک", "موزیک_اینستا", "هاست", "هاستها", "وویس",
)

# ~103+ logical callback prefix families across 10 callback routers (~390+ branches)
CANONICAL_CALLBACK_PREFIXES: tuple[str, ...] = (
    # Dedicated top-level routers
    "gmem:", "gvimpcancel", "smdel:", "hg_w:", "g2:", "pep:",
    "cpri_", "adm_tgb_", "c3p:", "c3m:", "c3r:", "c4c:", "c4f:", "c4x:",
    # Sub-routers inside h_cb
    "v4p:", "mai:", "mus:", "v4m:", "wgp:", "mg:", "abr:", "agm:", "vcb:",
    "sbr_", "sbr_open_", "tmail_", "tmail_new", "fhdl_", "ytq_", "ytdl_360_",
    "ytdl_720_", "ytdl_mp3_", "ytdl_web_", "igdl_", "imgpc_", "ftol_", "findig_",
    "smart_act_", "req_cancel_", "pod_cover_def_", "vcomp_", "set_vcomp_",
    "vsplit_", "vanalyze_", "rid_ans_", "rps_", "wt_", "fb_rep_", "onb_step_",
    "btn_appeal", "get_", "noop_page",
    # Challenges
    "ch_create", "ch_my", "ch_cancel", "ch_skip_channel", "ch_dtype_",
    "ch_time_", "ch_view_", "ch_del_", "ch_draw_", "ch_join_check_", "ch_plist_",
    # Anonymous messaging
    "anon_inbox", "anon_refresh", "anon_rep_",
    # Group panels
    "gp_panel_", "gp_pv_panel_", "gp_tog_", "gp_cls_", "gp_stats_", "gp_filters_",
    "gp_warn_", "gp_warn_act_", "gp_airule_", "gp_aireset_", "gp_roast_", "gp_setup_req_",
    # Toggles & User Prefs
    "tog_", "tog_u_notif", "tog_u_style", "tog_u_autovoice", "tog_vidpreset",
    # UI Hubs & Features
    "ui_main", "ui_ai_hub", "ui_dl_hub", "ui_tools_hub", "ui_market_hub",
    "ui_fun_hub", "ui_account_hub", "ui_help_hub", "ui_widget_hub",
    "ui_profile", "ui_bookmarks", "ui_bkm_", "ui_reminders", "ui_rem_",
    "ui_settings", "ui_my_analytics", "ui_my_groups", "ui_my_limits",
    "ui_daily_bonus", "ui_daily_spin", "ui_onboarding_tour", "ui_challenge",
    "ui_anon", "ui_feedback", "ui_games", "ui_prices", "ui_market_board",
    "ui_cancel_appeal", "ui_cancel_anon", "ui_cancel_fb", "ui_confirm_draw_",
    "ui_regen_img_", "ui_set_imgm_", "ui_set_uvoice_", "ui_all_caps_p_",
    # Super-Admin Panel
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
)

# Exact 85 interactive FSM states
CANONICAL_FSM_STATES: tuple[str, ...] = (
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
)

# Exact 36 GM2 locks, 5 punishments, 7 ranks
CANONICAL_GM2_LOCKS: tuple[tuple[str, str | None], ...] = (
    ("link", "lock_link"),
    ("forward", "lock_forward"),
    ("id", "lock_id"),
    ("mention", None),
    ("hashtag", None),
    ("text", None),
    ("english", None),
    ("persian", None),
    ("russian", None),
    ("chinese", None),
    ("phone", None),
    ("badwords", "lock_badwords"),
    ("emoji", "lock_emoji"),
    ("command", None),
    ("spoiler", None),
    ("reply", None),
    ("caption", None),
    ("edit", None),
    ("inline", None),
    ("game", None),
    ("photo", "lock_photo"),
    ("video", "lock_video"),
    ("gif", "lock_gif"),
    ("sticker", "lock_sticker"),
    ("voice", "lock_voice"),
    ("audio", "lock_audio"),
    ("file", "lock_file"),
    ("video_note", "lock_video_note"),
    ("location", None),
    ("contact", None),
    ("poll", None),
    ("dice", None),
    ("story", None),
    ("tgservice", "lock_tgservice"),
    ("bot", "lock_bot"),
    ("all", "lock_all"),
)

CANONICAL_GM2_PUNISHMENTS: tuple[str, ...] = ("delete", "warn", "mute", "kick", "ban")

CANONICAL_GM2_RANKS: tuple[tuple[int, str, str], ...] = (
    (0, "USER", "کاربر عادی"),
    (1, "VIP", "ویژه/معاف"),
    (2, "MOD", "مدیر ربات"),
    (3, "ADMIN", "ادمین گروه"),
    (4, "OWNER", "مالک گروه"),
    (5, "CREATOR", "سازنده گروه"),
    (6, "BOSS", "مدیر کل ربات"),
)

CANONICAL_GM2_DB_RANK_KEYS: tuple[str, ...] = ("owner", "mod", "vip", "exempt")

# Exact 112 Agent Core canonical tools + 2 Req B tools = 114
CANONICAL_AGENT_TOOLS_112: tuple[str, ...] = (
    "web_search",
    "get_video_links",
    "browser_agent",
    "open_site_browser",
    "interact_with_site_browser",
    "screenshot_website",
    "capture_website_multi_screenshots",
    "web_image_search",
    "batch_download_and_zip",
    "web_file_hunter",
    "download_file_to_server",
    "youtube_download",
    "split_video_parts",
    "analyze_video",
    "write_code_and_send_file",
    "instagram_download",
    "music_search_and_download",
    "generate_image",
    "create_styled_pdf",
    "create_motion_graphics",
    "create_gif",
    "voice_tts",
    "currency_and_gold_rates",
    "weather_report",
    "wikipedia_summary",
    "ip_lookup",
    "latest_news",
    "ping_network",
    "dns_lookup",
    "port_check",
    "http_check",
    "calculate_math",
    "calculate_abjad",
    "current_time_jalali",
    "generate_qr_code",
    "temp_email",
    "agent_history",
    "read_webpage",
    "unit_convert",
    "date_tools",
    "translate_text",
    "generate_password",
    "hash_text",
    "server_diagnostics",
    "list_server_files",
    "clean_server_storage",
    "start_game",
    "quiz_poll",
    "fun_content",
    "chance_game",
    "text_tools",
    "reminders",
    "my_account",
    "my_settings",
    "user_info",
    "anonymous_link",
    "channel_video",
    "media_to_gif",
    "instagram_music",
    "market_board",
    "compress_video",
    "make_visual_podcast",
    "file_to_link",
    "read_qr_code",
    "clear_my_ai_memory",
    "open_bot_section",
    "group_info",
    "group_history",
    "group_moderate",
    "group_settings",
    "bot_admin_user",
    "bot_feature_toggle",
    "pdf_tools",
    "gif_studio",
    "send_rich_message",
    "run_bot_command",
    "transcribe_voice",
    "upscale_image",
    "edit_image",
    "read_channel_posts",
    "github",
    "weather_forecast",
    "air_quality",
    "prayer_times",
    "world_time",
    "recent_earthquakes",
    "dictionary_lookup",
    "fx_convert",
    "generate_music",
    "check_user_limits",
    "create_widget",
    "make_html_game",
    "send_sticker",
    "search_gifs",
    "send_gif_by_id",
    "search_stickers",
    "send_sticker_by_id",
    "make_funny_gif",
    "gif_library",
    "core_knowledge",
    "core_create_option",
    "core_list_options",
    "user_persona",
    "user_memory",
    "deep_research",
    "tldr_summarize",
    "smart_routine",
    "clarify",
    "forge_tool",
    "manage_forged_tool",
    "send_chat_message",
    "send_checklist",
)

REQ_B_9ROUTER_TOOLS: tuple[str, ...] = (
    "list_9router_skills",
    "read_9router_skill",
)

CANONICAL_AGENT_TOOLS_114: tuple[str, ...] = CANONICAL_AGENT_TOOLS_112 + REQ_B_9ROUTER_TOOLS

# Exact 19 active background daemons
CANONICAL_DAEMONS_19: tuple[tuple[str, tuple[str, ...]], ...] = (
    ("heartbeat", ("heartbeat", "daemon_cluster_heartbeat", "cluster_heartbeat")),
    ("maintenance", ("maintenance", "daemon_periodic_maintenance", "periodic_maintenance")),
    ("neon_1min_sync", ("neon_1min", "neon_sync", "sync_local_to_neon")),
    ("d1_10h_sync", ("d1_10h", "neon_to_d1", "d1_sync")),
    ("multi_db", ("multi_db", "mdb_")),
    ("bot2_supervisor", ("bot2_supervisor", "bot2_supervise", "spawn_bot2")),
    ("bot2_parent_watch", ("bot2_parent_watch", "BOT2_PARENT_PID", "parent_watch")),
    ("auto_updater", ("auto_updater", "github_auto_updater", "check_release_update")),
    ("auto_cloud", ("auto_cloud", "cloud_provisioner", "auto_cloud_spawner")),
    ("log_worker", ("log_worker", "system_logs")),
    ("cfg_sync_worker", ("cfg_sync", "cfg_worker")),
    ("pe_load", ("pe_load", "pe_load_all")),
    ("b2ai_settings", ("b2ai_settings", "set_my_settings", "setMySettings")),
    ("image_health", ("image_health", "img_health")),
    ("sm_tag_worker", ("sm_tag", "stolen_media_tag")),
    ("gif_vault", ("gif_vault", "gv_worker")),
    ("sm_neon_boot", ("sm_neon_boot", "stolen_media_boot", "sync_stolen_media")),
    ("seen_flusher", ("seen_flush", "user_seen")),
    ("release_notes", ("release_notes", "RELEASE_NOTES")),
)

# ---------------------------------------------------------------------------
# Hygiene Regexes (Zero Secrets, Zero AI Provider Names, Git Hygiene)
# ---------------------------------------------------------------------------

SECRET_PATTERNS: dict[str, re.Pattern[str]] = {
    "telegram_bot_token": re.compile(r"\b\d{8,12}:AA[A-Za-z0-9_-]{28,44}\b"),
    "github_classic_pat": re.compile(r"\bgh[opsur]_[A-Za-z0-9]{20,}\b"),
    "github_fine_pat": re.compile(r"\bgithub_pat_[A-Za-z0-9_]{20,}\b"),
    "cloudflare_token": re.compile(r"\bcfat_[A-Za-z0-9_-]{20,}\b"),
    "neon_pg_secret": re.compile(r"\bnpg_[A-Za-z0-9]{8,}\b"),
    "sk_api_key": re.compile(r"\bsk-(?!test[_-]|dummy[_-]|mock[_-]|example)[A-Za-z0-9_-]{20,}\b"),
    "google_api_key": re.compile(r"\bAIza[0-9A-Za-z_-]{25,}\b"),
    "google_aq_key": re.compile(r"\bAQ\.[A-Za-z0-9_-]{25,}\b"),
    "hf_token": re.compile(r"\bhf_[A-Za-z0-9]{20,}\b"),
    "slack_token": re.compile(r"\bxox[abposr]-[A-Za-z0-9-]{10,}\b"),
    # Passwords >= 3 chars; placeholders/templating chars excluded; loopback and
    # RFC 2606 reserved hosts (localhost, example.*, *.example, *.invalid, *.test) exempt.
    "db_url_with_creds": re.compile(
        r"(?i)(?:postgres(?:ql)?|mysql|redis|mongodb(?:\+srv)?)://"
        r"[^\s:/@'\"`<>{}$]+:[^\s@/'\"`*<>{}$]{3,}@"
        r"(?!(?:localhost|127\.0\.0\.1|\[::1\]|(?:[a-z0-9-]+\.)*example(?:\.(?:com|org|net))?|"
        r"(?:[a-z0-9-]+\.)+(?:invalid|test))(?![A-Za-z0-9._-]))[A-Za-z0-9._-]+"
    ),
    "private_key_pem": re.compile(r"-----BEGIN (?:RSA |EC |OPENSSH |DSA )?PRIVATE KEY-----"),
}

FORBIDDEN_RELEASE_NOTE_AI_PATTERNS: re.Pattern[str] = re.compile(
    r"(?i)\b(?:"
    r"openai|chatgpt|gpt-?[345o][a-z0-9._-]*|o[134]-?(?:mini|preview|pro)|"
    r"anthropic|claude(?:-[a-z0-9._-]+)?|"
    r"google\s+(?:ai|gemini|decisions?)|gemini(?:-[a-z0-9._-]+)?|gemma(?:-[a-z0-9._-]+)?|palm\s*2|"
    r"deepseek(?:-[a-z0-9._-]+)?|qwen[0-9._-]*|llama-?[234][a-z0-9._-]*|mistral|mixtral|"
    r"grok(?:-[0-9]+)?|xai|cohere|perplexity|groq|"
    r"openrouter|ninerouter|9router|pollinations|workers\s*ai|cloudflare\s*(?:workers\s*)?ai|"
    r"hugging\s*face|hf\s*spaces?|ai\s*horde|agnes\s*ai|"
    r"flux(?:[\s._-]*(?:dev|schnell|pro|kontext))?|sdxl|stable\s*diffusion|dall-?e|midjourney|"
    r"whisper|real-?esrgan|comfyui|edge-?tts|ovhcloud|ovh\s*ai|kilo\s*code|hermes\s*agent"
    r")\b"
)

FORBIDDEN_TRACKED_EXACT: tuple[str, ...] = (
    "host_bot_engine.py",
    "host_bot_engine_334642b.py",
    "bot.db",
    "bot_b2.db",
    "bot_db.b64",
    "db_dump.sql",
    ".env",
)

FORBIDDEN_TRACKED_PREFIXES: tuple[str, ...] = (
    ".agents/",
    "target/",
    "rust_agent/target/",
    "venv/",
    "server_storage/",
)

FORBIDDEN_TRACKED_SUFFIXES: tuple[str, ...] = (
    ".db",
    ".db-wal",
    ".db-shm",
    ".pyc",
)

REQUIRED_GITIGNORE_ENTRIES: tuple[str, ...] = (
    "host_bot_engine.py",
    "host_bot_engine_334642b.py",
    ".agents/",
    "target/",
)

_BINARY_SKIP_SUFFIXES = frozenset(
    {
        ".png",
        ".jpg",
        ".jpeg",
        ".gif",
        ".webp",
        ".ico",
        ".ttf",
        ".otf",
        ".woff",
        ".woff2",
        ".pdf",
        ".zip",
        ".gz",
        ".tar",
        ".db",
        ".db-wal",
        ".db-shm",
        ".pyc",
        ".o",
        ".so",
        ".a",
    }
)


# ---------------------------------------------------------------------------
# Structured CheckResult
# ---------------------------------------------------------------------------


@dataclass
class CheckResult:
    passed: bool
    name: str
    details: str
    errors: list[str] = field(default_factory=list)
    metrics: dict[str, Any] = field(default_factory=dict)

    def to_dict(self) -> dict[str, Any]:
        return {
            "passed": self.passed,
            "name": self.name,
            "details": self.details,
            "errors": list(self.errors),
            "metrics": dict(self.metrics),
        }


# ---------------------------------------------------------------------------
# 1. SQLite Schema Parity Checker
# ---------------------------------------------------------------------------


def check_sqlite_schema_parity(db_path: str | Path) -> CheckResult:
    """Verify a SQLite bot.db has all 50 SQLite tables, 22 indexes, and post-ALTER columns."""
    res = verify_migrated_schema(db_path)
    errors: list[str] = []
    if res.get("error"):
        errors.append(res["error"])
    if res.get("missing_tables"):
        errors.append(
            f"Missing {len(res['missing_tables'])} SQLite tables: {', '.join(res['missing_tables'][:15])}"
        )
    if res.get("missing_indexes"):
        errors.append(
            f"Missing {len(res['missing_indexes'])} SQLite indexes: {', '.join(res['missing_indexes'][:15])}"
        )
    if res.get("missing_columns"):
        for tbl, cols in sorted(res["missing_columns"].items()):
            errors.append(f"Table '{tbl}' missing post-migration columns: {', '.join(cols)}")

    passed = bool(res.get("passed"))
    details = (
        f"SQLite schema parity {'PASS' if passed else 'FAIL'} on {db_path}: "
        f"tables={res.get('tables_found', 0)}/50, indexes={res.get('indexes_found', 0)}/22"
    )
    return CheckResult(
        passed=passed,
        name="sqlite_schema_parity",
        details=details,
        errors=errors,
        metrics={
            "tables_found": res.get("tables_found", 0),
            "indexes_found": res.get("indexes_found", 0),
            "missing_tables_count": len(res.get("missing_tables", [])),
            "missing_indexes_count": len(res.get("missing_indexes", [])),
            "missing_column_tables": sorted(res.get("missing_columns", {}).keys()),
        },
    )


# ---------------------------------------------------------------------------
# 2. Rust Source 1:1 Parity Checker
# ---------------------------------------------------------------------------


def _read_rust_sources(src_dir: Path) -> dict[str, str]:
    if (src_dir / "src").is_dir():
        src_dir = src_dir / "src"
    files: dict[str, str] = {}
    if not src_dir.is_dir():
        return files
    for p in sorted(src_dir.rglob("*.rs")):
        files[p.relative_to(src_dir).as_posix()] = p.read_text(encoding="utf-8", errors="replace")
    return files


def _skip_rust_literal(text: str, i: int) -> int:
    """If a string/raw-string/char literal starts at text[i], return index after it, else i."""
    n = len(text)
    c = text[i]
    if c == "r" and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")):
        j = i + 1
        while j < n and text[j] == "#":
            j += 1
        if j < n and text[j] == '"':
            closer = '"' + "#" * (j - i - 1)
            end = text.find(closer, j + 1)
            return n if end < 0 else end + len(closer)
        return i
    if c == '"':
        j = i + 1
        while j < n:
            if text[j] == "\\":
                j += 2
                continue
            if text[j] == '"':
                return j + 1
            j += 1
        return n
    if c == "'":
        # char literal ('x', '\n', '\u{..}') vs lifetime ('a)
        if i + 2 < n and text[i + 1] != "\\" and text[i + 2] == "'":
            return i + 3
        if i + 1 < n and text[i + 1] == "\\":
            end = text.find("'", i + 2)
            if end > 0 and end - i <= 12:
                return end + 1
    return i


def _strip_rust_comments(text: str) -> str:
    """Remove // and (nested) /* */ comments, preserving string literals and newlines."""
    out: list[str] = []
    i, n = 0, len(text)
    while i < n:
        c = text[i]
        if c == "/" and text.startswith("//", i):
            j = text.find("\n", i)
            i = n if j < 0 else j
            continue
        if c == "/" and text.startswith("/*", i):
            depth, i = 1, i + 2
            while i < n and depth:
                if text.startswith("/*", i):
                    depth, i = depth + 1, i + 2
                elif text.startswith("*/", i):
                    depth, i = depth - 1, i + 2
                else:
                    if text[i] == "\n":
                        out.append("\n")
                    i += 1
            continue
        j = _skip_rust_literal(text, i) if c in "r\"'" else i
        if j != i:
            out.append(text[i:j])
            i = j
            continue
        out.append(c)
        i += 1
    return "".join(out)


def _strip_cfg_test(text: str) -> str:
    """Remove `#[cfg(test)]`-gated items (e.g. `mod tests { ... }`). Expects comment-free text."""
    marker = re.compile(r"#\[cfg\(test\)\]")
    out: list[str] = []
    pos, n = 0, len(text)
    while True:
        m = marker.search(text, pos)
        if not m:
            out.append(text[pos:])
            break
        out.append(text[pos : m.start()])
        i = m.end()
        # find the item's opening brace or terminating semicolon (skipping literals)
        while i < n and text[i] not in "{;":
            j = _skip_rust_literal(text, i) if text[i] in "r\"'" else i
            i = j if j != i else i + 1
        if i >= n:
            break
        if text[i] == ";":
            pos = i + 1
            continue
        depth = 0
        while i < n:
            c = text[i]
            j = _skip_rust_literal(text, i) if c in "r\"'" else i
            if j != i:
                i = j
                continue
            if c == "{":
                depth += 1
            elif c == "}":
                depth -= 1
                if depth == 0:
                    i += 1
                    break
            i += 1
        pos = i
    return "".join(out)


def check_rust_source_parity(src_dir: str | Path) -> dict[str, CheckResult]:
    """Audit Rust `src/` against all canonical Python inventories + Req A + config defaults."""
    base = Path(src_dir)
    rs_files = _read_rust_sources(base)
    if not rs_files:
        empty = CheckResult(
            passed=False,
            name="rust_source_missing",
            details=f"No .rs files found under {base}",
            errors=[f"Directory {base} contains no Rust source files"],
        )
        return {"rust_sources": empty}

    all_src = "\n".join(rs_files.values())
    all_src_lower = all_src.lower()
    # Production-only view: comments and #[cfg(test)] items removed.
    prod_src = "\n".join(_strip_cfg_test(_strip_rust_comments(t)) for t in rs_files.values())
    results: dict[str, CheckResult] = {}

    # 2a. 52 tables & 22 indexes
    found_tables = set(
        re.findall(r"(?i)CREATE\s+TABLE\s+IF\s+NOT\s+EXISTS\s+([a-zA-Z_][a-zA-Z0-9_]*)", all_src)
    )
    found_indexes = set(
        re.findall(r"(?i)CREATE\s+(?:UNIQUE\s+)?INDEX\s+IF\s+NOT\s+EXISTS\s+([a-zA-Z_][a-zA-Z0-9_]*)", all_src)
    )
    missing_tables = [t for t in CANONICAL_ALL_TABLES if t not in found_tables]
    missing_indexes = [i for i in CANONICAL_SQLITE_INDEXES if i not in found_indexes]
    t_errs = []
    if missing_tables:
        t_errs.append(f"Missing {len(missing_tables)}/52 table DDLs: {', '.join(missing_tables[:20])}")
    if missing_indexes:
        t_errs.append(f"Missing {len(missing_indexes)}/22 index DDLs: {', '.join(missing_indexes[:20])}")
    results["tables_and_indexes"] = CheckResult(
        passed=not t_errs,
        name="tables_and_indexes",
        details=(
            f"Tables={len(CANONICAL_ALL_TABLES) - len(missing_tables)}/52, "
            f"Indexes={len(CANONICAL_SQLITE_INDEXES) - len(missing_indexes)}/22"
        ),
        errors=t_errs,
        metrics={
            "tables_matched": len(CANONICAL_ALL_TABLES) - len(missing_tables),
            "tables_total": len(CANONICAL_ALL_TABLES),
            "indexes_matched": len(CANONICAL_SQLITE_INDEXES) - len(missing_indexes),
            "indexes_total": len(CANONICAL_SQLITE_INDEXES),
        },
    )

    # 2b. ~280+ slash commands
    missing_cmds = [
        cmd
        for cmd in CANONICAL_SLASH_COMMANDS_CORE
        if (f'"/{cmd}"' not in all_src and f'"{cmd}"' not in all_src)
    ]
    matched_cmds = len(CANONICAL_SLASH_COMMANDS_CORE) - len(missing_cmds)
    cmd_errs = (
        [f"Missing {len(missing_cmds)}/{len(CANONICAL_SLASH_COMMANDS_CORE)} slash commands: {', '.join(missing_cmds[:25])}"]
        if missing_cmds
        else []
    )
    results["slash_commands"] = CheckResult(
        passed=not missing_cmds,
        name="slash_commands",
        details=f"Slash commands matched={matched_cmds}/{len(CANONICAL_SLASH_COMMANDS_CORE)}",
        errors=cmd_errs,
        metrics={"matched": matched_cmds, "total": len(CANONICAL_SLASH_COMMANDS_CORE)},
    )

    # 2c. ~103 callback prefixes across 10 routers
    missing_cbs = [pfx for pfx in CANONICAL_CALLBACK_PREFIXES if f'"{pfx}"' not in all_src]
    matched_cbs = len(CANONICAL_CALLBACK_PREFIXES) - len(missing_cbs)
    cb_errs = (
        [f"Missing {len(missing_cbs)}/{len(CANONICAL_CALLBACK_PREFIXES)} callback prefixes: {', '.join(missing_cbs[:25])}"]
        if missing_cbs
        else []
    )
    results["callbacks"] = CheckResult(
        passed=not missing_cbs,
        name="callbacks",
        details=f"Callback prefixes matched={matched_cbs}/{len(CANONICAL_CALLBACK_PREFIXES)}",
        errors=cb_errs,
        metrics={"matched": matched_cbs, "total": len(CANONICAL_CALLBACK_PREFIXES)},
    )

    # 2d. 85 FSM states
    missing_fsm = [st for st in CANONICAL_FSM_STATES if f'"{st}"' not in all_src]
    matched_fsm = len(CANONICAL_FSM_STATES) - len(missing_fsm)
    fsm_errs = (
        [f"Missing {len(missing_fsm)}/85 FSM states: {', '.join(missing_fsm[:25])}"]
        if missing_fsm
        else []
    )
    results["fsm_states"] = CheckResult(
        passed=not missing_fsm,
        name="fsm_states",
        details=f"FSM states matched={matched_fsm}/85",
        errors=fsm_errs,
        metrics={"matched": matched_fsm, "total": len(CANONICAL_FSM_STATES)},
    )

    # 2e. 36 GM2 locks, 5 punishments, 7 ranks
    missing_locks = [
        lk for lk, col in CANONICAL_GM2_LOCKS if f'"{lk}"' not in all_src and (not col or col not in all_src)
    ]
    missing_pun = [p for p in CANONICAL_GM2_PUNISHMENTS if f'"{p}"' not in all_src]
    missing_ranks = [
        en for _lvl, en, fa in CANONICAL_GM2_RANKS if en not in all_src and fa not in all_src
    ]
    gm2_errs = []
    if missing_locks:
        gm2_errs.append(f"Missing {len(missing_locks)}/36 GM2 locks: {', '.join(missing_locks)}")
    if missing_pun:
        gm2_errs.append(f"Missing GM2 punishments: {', '.join(missing_pun)}")
    if missing_ranks:
        gm2_errs.append(f"Missing GM2 rank tiers: {', '.join(missing_ranks)}")
    results["gm2_locks_and_ranks"] = CheckResult(
        passed=not gm2_errs,
        name="gm2_locks_and_ranks",
        details=(
            f"GM2 locks={36 - len(missing_locks)}/36, "
            f"punishments={5 - len(missing_pun)}/5, ranks={7 - len(missing_ranks)}/7"
        ),
        errors=gm2_errs,
        metrics={
            "locks_matched": 36 - len(missing_locks),
            "punishments_matched": 5 - len(missing_pun),
            "ranks_matched": 7 - len(missing_ranks),
        },
    )

    # 2f. 112 canonical Agent Core tools + 2 Req B tools = 114
    missing_tools = [t for t in CANONICAL_AGENT_TOOLS_114 if f'"{t}"' not in all_src]
    matched_tools = len(CANONICAL_AGENT_TOOLS_114) - len(missing_tools)
    tool_errs = (
        [f"Missing {len(missing_tools)}/114 Agent Core tools: {', '.join(missing_tools[:25])}"]
        if missing_tools
        else []
    )
    results["agent_tools"] = CheckResult(
        passed=not missing_tools,
        name="agent_tools",
        details=f"Agent tools matched={matched_tools}/114 (112 canonical + 2 Req B)",
        errors=tool_errs,
        metrics={"matched": matched_tools, "total": len(CANONICAL_AGENT_TOOLS_114)},
    )

    # 2g. 19 active daemons
    missing_daemons = [
        d_id
        for d_id, markers in CANONICAL_DAEMONS_19
        if not any(m.lower() in all_src_lower for m in markers)
    ]
    matched_daemons = len(CANONICAL_DAEMONS_19) - len(missing_daemons)
    d_errs = (
        [f"Missing {len(missing_daemons)}/19 background daemons: {', '.join(missing_daemons)}"]
        if missing_daemons
        else []
    )
    results["daemons"] = CheckResult(
        passed=not missing_daemons,
        name="daemons",
        details=f"Background daemons matched={matched_daemons}/19",
        errors=d_errs,
        metrics={"matched": matched_daemons, "total": len(CANONICAL_DAEMONS_19)},
    )

    # 2h. Req A static memory isolation check
    req_a_errs: list[str] = []
    if re.search(r"INSERT\s+INTO\s+ai_chat_memory[^;]*'group_chat'", prod_src, re.IGNORECASE | re.DOTALL):
        req_a_errs.append("Found forbidden passive 'group_chat' insert into ai_chat_memory")
    if "is_message_addressed_to_bot" not in all_src:
        req_a_errs.append("Missing `is_message_addressed_to_bot` guard for group AI memory")
    if "[پیام ریپلای‌شده از " not in all_src:
        req_a_errs.append("Missing explicit single-reply attribution marker `[پیام ریپلای‌شده از `")
    if not re.search(r"ai_chat_memory[^;]*chat_id\s*=\s*\?\d*[^;]*AND\s+user_id\s*=\s*\?\d*", all_src, re.IGNORECASE | re.DOTALL):
        req_a_errs.append("Missing strict `chat_id = ? AND user_id = ?` scoping on ai_chat_memory")
    results["req_a_memory_static"] = CheckResult(
        passed=not req_a_errs,
        name="req_a_memory_static",
        details=f"Req A memory isolation static guard: {'PASS' if not req_a_errs else 'FAIL'}",
        errors=req_a_errs,
    )

    # 2i. Config default check: core_decision_enabled default == "off"
    cfg_errs: list[str] = []
    for m_on in re.finditer(r'core_decision_enabled"\s*,\s*"on"', prod_src):
        # `set_cfg("core_decision_enabled", "on")` is the legit `/coredecide on` command.
        if not re.search(r'set_cfg\s*\(\s*"$', prod_src[max(0, m_on.start() - 40) : m_on.start()]):
            cfg_errs.append('`core_decision_enabled` still defaults to "on" (approved decision requires "off")')
            break
    if re.search(r'core_decision_enabled"[^;\n]{0,60}unwrap_or(?:_else)?\s*\(\s*(?:\|\|\s*)?"on"', prod_src):
        cfg_errs.append('`core_decision_enabled` read falls back to "on" (approved decision requires "off")')
    if not re.search(r'core_decision_enabled"[^;\n]{0,60}"off"', prod_src):
        cfg_errs.append('Missing explicit `core_decision_enabled` default = "off"')
    results["config_defaults"] = CheckResult(
        passed=not cfg_errs,
        name="config_defaults",
        details=f"Config defaults (`core_decision_enabled=\"off\"`): {'PASS' if not cfg_errs else 'FAIL'}",
        errors=cfg_errs,
    )

    return results


# ---------------------------------------------------------------------------
# 3. Static x86_64-unknown-linux-musl Binary Checker
# ---------------------------------------------------------------------------


def check_static_musl_binary(binary_path: str | Path) -> CheckResult:
    """Verify binary is an executable ELF 64-bit x86-64 statically linked (zero glibc/ld-linux)."""
    p = Path(binary_path)
    errors: list[str] = []
    metrics: dict[str, Any] = {"path": str(p)}

    if not p.is_file():
        return CheckResult(
            passed=False,
            name="static_musl_binary",
            details=f"Binary not found: {p}",
            errors=[f"File does not exist or is not a regular file: {p}"],
            metrics=metrics,
        )

    size = p.stat().st_size
    metrics["size_bytes"] = size
    if not os.access(p, os.X_OK):
        errors.append(f"Binary is not executable: {p}")

    magic = p.read_bytes()[:4]
    if magic != b"\x7fELF":
        errors.append(f"Not an ELF binary (magic={magic!r})")
        return CheckResult(
            passed=False,
            name="static_musl_binary",
            details=f"Not an ELF binary: {p}",
            errors=errors,
            metrics=metrics,
        )

    # Check `file -b`
    file_bin = shutil.which("file")
    if file_bin:
        f_res = subprocess.run([file_bin, "-b", str(p)], capture_output=True, text=True, check=False)
        f_out = f_res.stdout.strip()
        metrics["file_output"] = f_out
        if "ELF 64-bit LSB" not in f_out or "x86-64" not in f_out:
            errors.append(f"`file` did not report ELF 64-bit LSB x86-64: {f_out}")
        if "statically linked" not in f_out and "static-pie linked" not in f_out:
            errors.append(f"`file` did not report statically linked / static-pie linked: {f_out}")
        if "dynamically linked" in f_out or "ld-linux" in f_out or "glibc" in f_out.lower():
            errors.append(f"`file` indicates dynamic/glibc linkage: {f_out}")

    # Check `ldd`
    ldd_bin = shutil.which("ldd")
    if ldd_bin:
        l_res = subprocess.run([ldd_bin, str(p)], capture_output=True, text=True, check=False)
        combined = (l_res.stdout + "\n" + l_res.stderr).strip()
        comb_low = combined.lower()
        metrics["ldd_returncode"] = l_res.returncode
        metrics["ldd_output"] = combined
        for bad_dep in ("=> /", "libc.so", "libgcc_s.so", "ld-linux"):
            if bad_dep in comb_low:
                errors.append(f"`ldd` reported dynamic dependency ({bad_dep!r}): {combined}")
                break
        is_static_ldd = (
            (l_res.returncode != 0 and "not a dynamic executable" in comb_low)
            or (l_res.returncode == 0 and "statically linked" in comb_low)
        )
        if not is_static_ldd:
            errors.append(f"`ldd` did not confirm static linkage (rc={l_res.returncode}): {combined}")

    # Optional `readelf -l` cross-check for PT_INTERP
    readelf_bin = shutil.which("readelf")
    if readelf_bin:
        r_res = subprocess.run([readelf_bin, "-lW", str(p)], capture_output=True, text=True, check=False)
        if re.search(r"^\s*INTERP\b", r_res.stdout, re.MULTILINE):
            errors.append("`readelf -l` found a PT_INTERP segment (binary requires dynamic loader)")

    passed = not errors
    return CheckResult(
        passed=passed,
        name="static_musl_binary",
        details=f"Static musl check {'PASS' if passed else 'FAIL'} for {p} ({size:,} bytes)",
        errors=errors,
        metrics=metrics,
    )


# ---------------------------------------------------------------------------
# 4. Exact app.py Auto-Updater Gate (_validate_python_candidate_bytes)
# ---------------------------------------------------------------------------


def check_app_py_gate(app_py_path: str | Path, *, require_bootstrapper: bool = False) -> CheckResult:
    """Mirror exact live host `_validate_python_candidate_bytes` gate + optional M7 checks."""
    p = Path(app_py_path)
    errors: list[str] = []
    if not p.is_file():
        return CheckResult(
            passed=False,
            name="app_py_gate",
            details=f"app.py not found: {p}",
            errors=[f"File does not exist: {p}"],
        )

    raw_bytes = p.read_bytes()
    norm = raw_bytes.replace(b"\r\n", b"\n")
    metrics: dict[str, Any] = {"normalized_bytes": len(norm)}

    if len(norm) < 20_000:
        errors.append(f"Normalized size {len(norm):,} bytes < 20,000 byte minimum gate")
    if b"telebot" not in norm and b"_PAYLOAD" not in norm:
        errors.append("Missing required 'telebot' or '_PAYLOAD' marker")

    tmp_dir = Path(tempfile.gettempdir()) / f".amir_gate_{uuid.uuid4().hex[:10]}"
    tmp_dir.mkdir(parents=True, exist_ok=True)
    tmp_py = tmp_dir / "candidate_app.py"
    try:
        tmp_py.write_bytes(norm)
        py_compile.compile(str(tmp_py), doraise=True)
    except Exception as exc:
        errors.append(f"py_compile failed: {exc}")
    finally:
        shutil.rmtree(tmp_dir, ignore_errors=True)

    if require_bootstrapper:
        text = norm.decode("utf-8", errors="replace")
        if "os.execv" not in text:
            errors.append("Bootstrapper mode requires `os.execv` for same-PID handoff")
        if "sha256" not in text.lower():
            errors.append("Bootstrapper mode requires SHA-256 binary verification")
        if "_PAYLOAD" not in text:
            errors.append("Bootstrapper mode must preserve `_PAYLOAD` fallback")

    passed = not errors
    return CheckResult(
        passed=passed,
        name="app_py_gate",
        details=f"app.py gate {'PASS' if passed else 'FAIL'} ({len(norm):,} normalized bytes)",
        errors=errors,
        metrics=metrics,
    )


# ---------------------------------------------------------------------------
# 5. Zero-Secret & Git Hygiene Checkers (NEVER print raw secret values!)
# ---------------------------------------------------------------------------


def _scan_file_for_secrets(path: Path, rel_label: str) -> list[str]:
    """Scan a single text file; return redacted error strings (ZERO secret echo!)."""
    if path.suffix.lower() in _BINARY_SKIP_SUFFIXES:
        return []
    try:
        text = path.read_text(encoding="utf-8", errors="replace")
    except OSError as exc:
        return [f"Could not read {rel_label}: {exc}"]

    findings: list[str] = []
    for lineno, line in enumerate(text.splitlines(), start=1):
        if "# parity-test-synthetic-fixture" in line:
            continue
        for pat_name, regex in SECRET_PATTERNS.items():
            for match in regex.finditer(line):
                span_len = len(match.group(0))
                findings.append(
                    f"Secret pattern [{pat_name}] detected at {rel_label}:{lineno} (redacted, len={span_len})"
                )
    return findings


def check_git_hygiene(root_dir: str | Path) -> CheckResult:
    """Verify git-tracked files exclude forbidden files & `.gitignore` has required entries."""
    root = Path(root_dir)
    errors: list[str] = []
    metrics: dict[str, Any] = {}

    if (root / ".git").exists():
        res = subprocess.run(
            ["git", "ls-files"],
            cwd=str(root),
            capture_output=True,
            text=True,
            check=False,
        )
        tracked = [ln.strip() for ln in res.stdout.splitlines() if ln.strip()]
        metrics["tracked_count"] = len(tracked)
        for tf in tracked:
            if tf in FORBIDDEN_TRACKED_EXACT:
                errors.append(f"Forbidden tracked file: {tf}")
            elif any(tf.startswith(pfx) for pfx in FORBIDDEN_TRACKED_PREFIXES):
                errors.append(f"Forbidden tracked path prefix: {tf}")
            elif any(tf.endswith(sfx) for sfx in FORBIDDEN_TRACKED_SUFFIXES):
                errors.append(f"Forbidden tracked file suffix: {tf}")

        gi = root / ".gitignore"
        if not gi.is_file():
            errors.append("Missing .gitignore file")
        else:
            gi_lines = {ln.strip() for ln in gi.read_text(encoding="utf-8", errors="replace").splitlines()}
            for req in REQUIRED_GITIGNORE_ENTRIES:
                if req not in gi_lines and req.rstrip("/") not in gi_lines:
                    errors.append(f"Missing required .gitignore entry: {req}")
            if not any(x in gi_lines for x in ("*.db", "*.db*", "bot.db")):
                errors.append("Missing SQLite DB ignore rule (*.db / *.db*) in .gitignore")
    else:
        metrics["git_repo"] = False

    passed = not errors
    return CheckResult(
        passed=passed,
        name="git_hygiene",
        details=f"Git hygiene {'PASS' if passed else 'FAIL'} ({len(errors)} issues)",
        errors=errors,
        metrics=metrics,
    )


def check_zero_secrets(
    root_dir: str | Path,
    *,
    extra_paths: list[str | Path] | None = None,
    include_git_hygiene: bool = True,
) -> CheckResult:
    """Scan target/tracked files for secret patterns with redacted-only reporting.

    Also verifies `send_doc.py` cleanup and (when `include_git_hygiene=True` in a
    git repo) checks git-tracked forbidden files & `.gitignore`.
    """
    root = Path(root_dir)
    errors: list[str] = []
    scanned = 0

    candidates: list[Path] = []
    if (root / ".git").exists():
        res = subprocess.run(
            ["git", "ls-files"],
            cwd=str(root),
            capture_output=True,
            text=True,
            check=False,
        )
        for ln in res.stdout.splitlines():
            rel = ln.strip()
            if not rel:
                continue
            if rel in FORBIDDEN_TRACKED_EXACT or any(rel.startswith(p) for p in FORBIDDEN_TRACKED_PREFIXES):
                continue
            p = root / rel
            if p.is_file():
                candidates.append(p)
        # Also scan untracked deliverable folders if present
        for extra_dir in ("src", "e2e_tests", "assets/skills/9router"):
            d = root / extra_dir
            if d.is_dir():
                for p in d.rglob("*"):
                    if p.is_file() and "__pycache__" not in p.parts:
                        candidates.append(p)
    else:
        for p in root.rglob("*"):
            if not p.is_file():
                continue
            rel = p.relative_to(root).as_posix()
            if rel in FORBIDDEN_TRACKED_EXACT or any(rel.startswith(pfx) for pfx in FORBIDDEN_TRACKED_PREFIXES):
                continue
            if "__pycache__" in p.parts or ".git" in p.parts:
                continue
            candidates.append(p)

    if extra_paths:
        for ep in extra_paths:
            p = Path(ep)
            if p.is_file():
                candidates.append(p)

    seen: set[Path] = set()
    for p in sorted(candidates):
        rp = p.resolve()
        if rp in seen:
            continue
        seen.add(rp)
        try:
            rel_label = p.relative_to(root).as_posix()
        except ValueError:
            rel_label = str(p)
        scanned += 1
        errors.extend(_scan_file_for_secrets(p, rel_label))

    # Approved Q2: send_doc.py hygiene check
    send_doc = root / "send_doc.py"
    if send_doc.is_file():
        sd_text = send_doc.read_text(encoding="utf-8", errors="replace")
        if re.search(r"\b(?:BOT_TOKEN|API_TOKEN|GITHUB_PAT)\s*=\s*['\"][^'\"]{16,}['\"]", sd_text):
            errors.append("send_doc.py still contains hardcoded credential assignment (redacted)")
        if re.search(r"join\(\s*\[[^\]]*:AA", sd_text):
            errors.append("send_doc.py contains split-string Telegram token reconstruction (redacted)")

    if include_git_hygiene and (root / ".git").exists():
        gh = check_git_hygiene(root)
        errors.extend(gh.errors)

    passed = not errors
    return CheckResult(
        passed=passed,
        name="zero_secrets",
        details=f"Zero-secret scan {'PASS' if passed else 'FAIL'} across {scanned} files ({len(errors)} findings)",
        errors=errors,
        metrics={"files_scanned": scanned, "findings_count": len(errors)},
    )


# ---------------------------------------------------------------------------
# 6. Zero AI Provider / Model Names Checker (Release Notes & Changelogs)
# ---------------------------------------------------------------------------


def check_no_ai_provider_names(
    text_or_path: str | Path, *, source_label: str | None = None
) -> CheckResult:
    """Verify zero forbidden AI provider or model names appear in release notes/changelogs."""
    text: str
    label: str
    is_path = isinstance(text_or_path, Path)
    if not is_path and isinstance(text_or_path, str):
        # Only probe the filesystem for short, single-line strings (avoids ENAMETOOLONG).
        if "\n" not in text_or_path and len(text_or_path.encode("utf-8")) <= 255:
            try:
                is_path = Path(text_or_path).is_file()
            except (OSError, ValueError):
                is_path = False
    if is_path:
        p = Path(text_or_path)
        if not p.is_file():
            return CheckResult(
                passed=False,
                name="no_ai_provider_names",
                details=f"Release notes file not found: {p}",
                errors=[f"File does not exist: {p}"],
            )
        text = p.read_text(encoding="utf-8", errors="replace")
        label = source_label or str(p)
    else:
        text = str(text_or_path)
        label = source_label or "release_notes"

    errors: list[str] = []
    matches_found: list[str] = []
    for lineno, line in enumerate(text.splitlines(), start=1):
        for m in FORBIDDEN_RELEASE_NOTE_AI_PATTERNS.finditer(line):
            tok = m.group(0)
            matches_found.append(tok)
            errors.append(f"Forbidden AI provider/model name at {label}:{lineno}: {tok!r}")

    passed = not errors
    return CheckResult(
        passed=passed,
        name="no_ai_provider_names",
        details=f"AI provider/model hygiene {'PASS' if passed else 'FAIL'} on {label} ({len(errors)} violations)",
        errors=errors,
        metrics={"violations": len(errors), "matched_terms": sorted(set(t.lower() for t in matches_found))},
    )


# ---------------------------------------------------------------------------
# 7. Req B: 9Router Skills Asset & Embedding Parity Checker
# ---------------------------------------------------------------------------


def check_9router_skills_parity(repo_root: str | Path) -> CheckResult:
    """Verify assets/skills/9router/ exists, is non-empty, 100% embedded, and wired as Agent Core tools."""
    root = Path(repo_root)
    skills_dir = root / "assets" / "skills" / "9router"
    rs_mod = root / "src" / "skills_9router.rs"
    ai_rs = root / "src" / "ai.rs"
    errors: list[str] = []

    if not skills_dir.is_dir():
        return CheckResult(
            passed=False,
            name="9router_skills_parity",
            details=f"Missing 9Router skills directory: {skills_dir}",
            errors=[f"Directory does not exist: {skills_dir}"],
            metrics={"disk_skills": 0, "embedded_skills": 0},
        )

    md_files = sorted(p for p in skills_dir.rglob("*.md") if p.is_file())
    if not md_files:
        errors.append(f"No .md skill files found under {skills_dir}")

    disk_rels: set[str] = set()
    for p in md_files:
        rel_from_repo = p.relative_to(root).as_posix()
        disk_rels.add(rel_from_repo)
        size = p.stat().st_size
        if size <= 100:
            errors.append(f"Skill file too small/empty ({size} bytes): {rel_from_repo}")
        errors.extend(_scan_file_for_secrets(p, rel_from_repo))

    embedded_rels: set[str] = set()
    if not rs_mod.is_file():
        errors.append(f"Missing Rust 9Router skills registry module: {rs_mod}")
    else:
        mod_text = _strip_rust_comments(rs_mod.read_text(encoding="utf-8", errors="replace"))
        for sym in ("RouterSkill", "all_skills", "match_relevant_skills", "get_skill"):
            if sym not in mod_text:
                errors.append(f"`src/skills_9router.rs` missing required export `{sym}`")
        for m in re.finditer(r'include_str!\(\s*"([^"]+)"\s*\)', mod_text):
            raw_inc = m.group(1)
            # Normalize relative paths like "../assets/skills/9router/..."
            norm_inc = (rs_mod.parent / raw_inc).resolve()
            try:
                embedded_rels.add(norm_inc.relative_to(root.resolve()).as_posix())
            except ValueError:
                embedded_rels.add(raw_inc.lstrip("./"))

        unembedded = sorted(disk_rels - embedded_rels)
        if unembedded:
            errors.append(
                f"{len(unembedded)} skill files on disk are NOT embedded via include_str! in src/skills_9router.rs: "
                f"{', '.join(unembedded[:10])}"
            )
        missing_on_disk = sorted(embedded_rels - disk_rels)
        if missing_on_disk:
            errors.append(
                f"{len(missing_on_disk)} include_str! skill paths do not exist on disk: "
                f"{', '.join(missing_on_disk[:10])}"
            )

    if not ai_rs.is_file():
        errors.append(f"Missing `src/ai.rs` to verify 9Router tool wiring")
    else:
        ai_text = ai_rs.read_text(encoding="utf-8", errors="replace")
        for tool_name in REQ_B_9ROUTER_TOOLS:
            if f'"{tool_name}"' not in ai_text:
                errors.append(f"`src/ai.rs` missing Agent Core tool `{tool_name}`")

    passed = not errors
    return CheckResult(
        passed=passed,
        name="9router_skills_parity",
        details=(
            f"9Router skills parity {'PASS' if passed else 'FAIL'}: "
            f"disk={len(disk_rels)}, embedded={len(embedded_rels)}"
        ),
        errors=errors,
        metrics={"disk_skills": len(disk_rels), "embedded_skills": len(embedded_rels)},
    )


def _cli(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Run standalone parity & hygiene checks.")
    parser.add_argument("--repo", default=".", help="Repository root directory")
    parser.add_argument("--db", help="Path to SQLite bot.db to verify")
    parser.add_argument("--binary", help="Path to compiled static musl binary to verify")
    parser.add_argument("--app-py", help="Path to app.py to verify")
    parser.add_argument("--require-bootstrapper", action="store_true")
    parser.add_argument("--release-notes", help="Path to release notes file to check")
    args = parser.parse_args(argv)

    repo = Path(args.repo).resolve()
    report: dict[str, Any] = {}
    all_ok = True

    def _add(r: CheckResult) -> None:
        nonlocal all_ok
        report[r.name] = r.to_dict()
        if not r.passed:
            all_ok = False

    if args.db:
        _add(check_sqlite_schema_parity(args.db))
    if args.binary:
        _add(check_static_musl_binary(args.binary))
    if args.app_py:
        _add(check_app_py_gate(args.app_py, require_bootstrapper=args.require_bootstrapper))
    if args.release_notes:
        _add(check_no_ai_provider_names(Path(args.release_notes)))
    if not any((args.db, args.binary, args.app_py, args.release_notes)):
        for r in check_rust_source_parity(repo / "src").values():
            _add(r)
        _add(check_9router_skills_parity(repo))
        _add(check_zero_secrets(repo))

    print(json.dumps(report, ensure_ascii=False, indent=2))
    return 0 if all_ok else 1


if __name__ == "__main__":
    raise SystemExit(_cli())
