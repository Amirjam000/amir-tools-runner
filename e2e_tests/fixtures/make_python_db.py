#!/usr/bin/env python3
"""Authentic legacy Python bot.db fixture generator & schema verifier.

Generates deterministic, 100% synthetic (zero real secrets/PII) SQLite
databases matching `host_bot_engine.py`'s exact 50 local SQLite tables (52 total
including the 2 cloud-only tables `cluster_leader` and `cluster_nodes`) and 22
indexes.

Modes:
- `legacy_pre_alter` (default): reproduces an authentic older production
  `bot.db` BEFORE latest ALTER migrations (`users` 4-col, `group_settings`
  pre-`lock_flood`/`flood_limit`/`members_count`/`last_active`, `group_warns`
  using `warns_count`, `stolen_media` missing 7 OCR/vault columns,
  `ai_permanent_memory` missing `uses`/`last_used`, `ai_chat_memory` with
  `user_name`, `challenges` missing `auto_draw_time`/`target_participants`,
  `user_daily_quota` missing `motion_used`, `agent_forged_tools` missing
  `triggers`, `pending_clarifications` with `context_summary`). Also seeds
  Req A legacy mixed-user & passive `role='group_chat'` rows so upgraded DB
  isolation tests prove zero leakage.
- `python_full`: creates all 50 SQLite tables with all post-ALTER columns and
  all 22 indexes plus the synthetic seed rows.

CLI usage:
    python3 e2e_tests/fixtures/make_python_db.py /tmp/legacy_bot.db
    python3 e2e_tests/fixtures/make_python_db.py /tmp/full_bot.db --mode python_full
"""

from __future__ import annotations

import argparse
import json
import sqlite3
import sys
from pathlib import Path
from typing import Any

# ---------------------------------------------------------------------------
# Canonical 52 Tables (50 Local SQLite + 2 Cloud-Only) & 22 SQLite Indexes
# ---------------------------------------------------------------------------

ALL_SQLITE_TABLES: tuple[str, ...] = (
    "agent_action_logs",
    "agent_forged_tools",
    "ai_chat_memory",
    "ai_group_rules",
    "ai_memory",
    "ai_models",
    "ai_permanent_memory",
    "anon_messages",
    "anon_tokens",
    "appeals",
    "cfg",
    "challenge_participants",
    "challenges",
    "core_log",
    "core_options",
    "feedbacks",
    "fid_tokens",
    "ghost_banned_users",
    "gm2_adds",
    "gm2_cfg",
    "gm2_members",
    "gm2_ranks",
    "gm2_replies",
    "gm2_stats",
    "gm2_users",
    "group_filters",
    "group_mod_log",
    "group_msg_archive",
    "group_restrictions",
    "group_settings",
    "group_user_messages",
    "group_warns",
    "hosting_tokens",
    "mp_game_stats",
    "pending_clarifications",
    "price_alerts",
    "stolen_media",
    "system_logs",
    "temp_ghost_bans",
    "user_bookmarks",
    "user_daily_quota",
    "user_group_titles",
    "user_persona",
    "user_prefs",
    "user_quota_override",
    "user_reminders",
    "user_routines",
    "user_seen",
    "user_state",
    "users",
)

CLOUD_ONLY_TABLES: tuple[str, ...] = (
    "cluster_leader",
    "cluster_nodes",
)

ALL_52_TABLES: tuple[str, ...] = tuple(sorted(ALL_SQLITE_TABLES + CLOUD_ONLY_TABLES))

ALL_22_INDEXES: dict[str, str] = {
    "idx_agent_logs_lookup": (
        "CREATE INDEX IF NOT EXISTS idx_agent_logs_lookup "
        "ON agent_action_logs(scope, chat_id, user_id, created_at)"
    ),
    "idx_ai_chat": (
        "CREATE INDEX IF NOT EXISTS idx_ai_chat ON ai_chat_memory(scope, chat_id)"
    ),
    "idx_ai_memory_uid": (
        "CREATE INDEX IF NOT EXISTS idx_ai_memory_uid ON ai_memory(user_id)"
    ),
    "idx_ai_perm": (
        "CREATE INDEX IF NOT EXISTS idx_ai_perm "
        "ON ai_permanent_memory(scope, chat_id, user_id)"
    ),
    "idx_ai_user": (
        "CREATE INDEX IF NOT EXISTS idx_ai_user ON ai_chat_memory(user_id)"
    ),
    "idx_an_tok": (
        "CREATE INDEX IF NOT EXISTS idx_an_tok ON anon_tokens(token)"
    ),
    "idx_anon_receiver": (
        "CREATE INDEX IF NOT EXISTS idx_anon_receiver ON anon_messages(receiver_id)"
    ),
    "idx_anon_tokens_uid": (
        "CREATE INDEX IF NOT EXISTS idx_anon_tokens_uid ON anon_tokens(user_id)"
    ),
    "idx_appeals_uid": (
        "CREATE INDEX IF NOT EXISTS idx_appeals_uid ON appeals(user_id)"
    ),
    "idx_ch_part": (
        "CREATE INDEX IF NOT EXISTS idx_ch_part "
        "ON challenge_participants(challenge_id, user_id)"
    ),
    "idx_ch_participants_ch": (
        "CREATE INDEX IF NOT EXISTS idx_ch_participants_ch "
        "ON challenge_participants(challenge_id)"
    ),
    "idx_challenges_creator": (
        "CREATE INDEX IF NOT EXISTS idx_challenges_creator ON challenges(creator_id)"
    ),
    "idx_challenges_st": (
        "CREATE INDEX IF NOT EXISTS idx_challenges_st "
        "ON challenges(status, auto_draw_time)"
    ),
    "idx_challenges_status": (
        "CREATE INDEX IF NOT EXISTS idx_challenges_status ON challenges(status)"
    ),
    "idx_fb_u": (
        "CREATE INDEX IF NOT EXISTS idx_fb_u ON feedbacks(user_id, status)"
    ),
    "idx_feedbacks_user": (
        "CREATE INDEX IF NOT EXISTS idx_feedbacks_user ON feedbacks(user_id)"
    ),
    "idx_gm2u_un": (
        "CREATE INDEX IF NOT EXISTS idx_gm2u_un ON gm2_users(username)"
    ),
    "idx_gml_chat": (
        "CREATE INDEX IF NOT EXISTS idx_gml_chat ON group_mod_log(chat_id, created_at)"
    ),
    "idx_gp_set": (
        "CREATE INDEX IF NOT EXISTS idx_gp_set ON group_settings(chat_id)"
    ),
    "idx_gum_chat_user": (
        "CREATE INDEX IF NOT EXISTS idx_gum_chat_user "
        "ON group_user_messages(chat_id, user_id, msg_id)"
    ),
    "idx_price_alerts_active": (
        "CREATE INDEX IF NOT EXISTS idx_price_alerts_active "
        "ON price_alerts(active, sym)"
    ),
    "idx_users_b": (
        "CREATE INDEX IF NOT EXISTS idx_users_b ON users(b)"
    ),
}

# Post-migration required columns (critical legacy upgrade traps + Req A)
REQUIRED_MIGRATED_COLUMNS: dict[str, tuple[str, ...]] = {
    "users": ("id", "u", "s", "b", "selected_ai_model", "last_spin"),
    "group_settings": (
        "chat_id",
        "title",
        "username",
        "members_count",
        "last_active",
        "lock_video_note",
        "lock_tgservice",
        "lock_flood",
        "flood_limit",
        "night_lock_start",
        "night_lock_end",
        "required_channel",
        "rules",
        "warn_action",
        "owner_id",
        "is_active",
        "is_banned",
        "ai_group_enabled",
    ),
    "group_warns": ("chat_id", "user_id", "warns_count", "last_warn_at"),
    "ai_chat_memory": (
        "id",
        "scope",
        "chat_id",
        "user_id",
        "user_name",
        "role",
        "content",
        "created_at",
    ),
    "ai_permanent_memory": (
        "id",
        "scope",
        "chat_id",
        "user_id",
        "key_fact",
        "created_at",
        "uses",
        "last_used",
    ),
    "stolen_media": (
        "uid",
        "bot",
        "fid",
        "kind",
        "emoji",
        "pack",
        "ctx",
        "seen",
        "uses",
        "ocr",
        "descr",
        "tags",
        "tagged",
        "keys",
        "vmsg",
        "vfid",
    ),
    "challenges": (
        "id",
        "creator_id",
        "creator_name",
        "title",
        "winners_count",
        "status",
        "created_at",
        "result",
        "channel",
        "target_participants",
        "auto_draw_time",
    ),
    "pending_clarifications": ("token", "chat_id", "user_id", "context_summary"),
    "user_daily_quota": ("user_id", "day_key", "dl_bytes", "img_used", "motion_used"),
    "agent_forged_tools": ("name", "triggers", "code"),
    "ai_group_rules": ("chat_id", "rules", "set_by", "updated_at"),
}

# ---------------------------------------------------------------------------
# Deterministic Synthetic Dummy Seed Constants (Zero Real PII / Secrets)
# ---------------------------------------------------------------------------

FAKE_OWNER_ID: int = 900001
FAKE_USER_A_ID: int = 100000001
FAKE_USER_B_ID: int = 100000002
FAKE_USER_BANNED_ID: int = 100000003
FAKE_USER_GHOST_ID: int = 100000004
FAKE_GROUP_ID: int = -1009990001
FAKE_CHANNEL: str = "@test_dummy_channel"
FIXED_TS: float = 1735000000.0


def _table_ddl_statements(mode: str) -> list[str]:
    """Return CREATE TABLE IF NOT EXISTS DDL for all 50 SQLite tables."""
    if mode not in ("legacy_pre_alter", "python_full"):
        raise ValueError(f"Unsupported mode: {mode!r} (expected 'legacy_pre_alter' or 'python_full')")

    full = mode == "python_full"

    users_ddl = (
        """
        CREATE TABLE IF NOT EXISTS users (
            id INT PRIMARY KEY,
            u TEXT,
            s INT DEFAULT 0,
            b INT DEFAULT 0,
            selected_ai_model TEXT DEFAULT '',
            last_spin INT DEFAULT 0
        )
        """
        if full
        else """
        CREATE TABLE IF NOT EXISTS users (
            id INT PRIMARY KEY,
            u TEXT,
            s INT DEFAULT 0,
            b INT DEFAULT 0
        )
        """
    )

    group_settings_ddl = (
        """
        CREATE TABLE IF NOT EXISTS group_settings (
            chat_id INT PRIMARY KEY,
            title TEXT,
            username TEXT DEFAULT '',
            members_count INT DEFAULT 0,
            last_active REAL DEFAULT 0,
            lock_link INT DEFAULT 0,
            lock_forward INT DEFAULT 0,
            lock_id INT DEFAULT 0,
            lock_sticker INT DEFAULT 0,
            lock_gif INT DEFAULT 0,
            lock_photo INT DEFAULT 0,
            lock_video INT DEFAULT 0,
            lock_voice INT DEFAULT 0,
            lock_audio INT DEFAULT 0,
            lock_file INT DEFAULT 0,
            lock_video_note INT DEFAULT 0,
            lock_tgservice INT DEFAULT 0,
            lock_badwords INT DEFAULT 0,
            lock_emoji INT DEFAULT 0,
            lock_bot INT DEFAULT 0,
            lock_all INT DEFAULT 0,
            lock_flood INT DEFAULT 0,
            flood_limit INT DEFAULT 6,
            night_lock_start TEXT DEFAULT '',
            night_lock_end TEXT DEFAULT '',
            welcome_enabled INT DEFAULT 1,
            welcome_text TEXT DEFAULT '',
            required_channel TEXT DEFAULT '',
            rules TEXT DEFAULT '',
            max_warns INT DEFAULT 3,
            warn_action TEXT DEFAULT 'mute',
            owner_id INT DEFAULT 0,
            is_active INT DEFAULT 0,
            is_banned INT DEFAULT 0,
            ai_group_enabled INT DEFAULT 1
        )
        """
        if full
        else """
        CREATE TABLE IF NOT EXISTS group_settings (
            chat_id INT PRIMARY KEY,
            title TEXT,
            username TEXT DEFAULT '',
            lock_link INT DEFAULT 0,
            lock_forward INT DEFAULT 0,
            lock_id INT DEFAULT 0,
            lock_sticker INT DEFAULT 0,
            lock_gif INT DEFAULT 0,
            lock_photo INT DEFAULT 0,
            lock_video INT DEFAULT 0,
            lock_voice INT DEFAULT 0,
            lock_audio INT DEFAULT 0,
            lock_file INT DEFAULT 0,
            lock_video_note INT DEFAULT 0,
            lock_tgservice INT DEFAULT 0,
            lock_badwords INT DEFAULT 0,
            lock_emoji INT DEFAULT 0,
            lock_bot INT DEFAULT 0,
            lock_all INT DEFAULT 0,
            night_lock_start TEXT DEFAULT '',
            night_lock_end TEXT DEFAULT '',
            welcome_enabled INT DEFAULT 1,
            welcome_text TEXT DEFAULT '',
            required_channel TEXT DEFAULT '',
            rules TEXT DEFAULT '',
            max_warns INT DEFAULT 3,
            warn_action TEXT DEFAULT 'mute',
            owner_id INT DEFAULT 0,
            is_active INT DEFAULT 0,
            is_banned INT DEFAULT 0,
            ai_group_enabled INT DEFAULT 1
        )
        """
    )

    stolen_media_ddl = (
        """
        CREATE TABLE IF NOT EXISTS stolen_media (
            uid TEXT,
            bot TEXT,
            fid TEXT,
            kind TEXT,
            emoji TEXT,
            pack TEXT,
            ctx TEXT,
            seen REAL,
            uses INT DEFAULT 0,
            ocr TEXT DEFAULT '',
            descr TEXT DEFAULT '',
            tags TEXT DEFAULT '',
            tagged INT DEFAULT 0,
            keys TEXT DEFAULT '',
            vmsg INT DEFAULT 0,
            vfid TEXT DEFAULT '',
            PRIMARY KEY (uid, bot)
        )
        """
        if full
        else """
        CREATE TABLE IF NOT EXISTS stolen_media (
            uid TEXT,
            bot TEXT,
            fid TEXT,
            kind TEXT,
            emoji TEXT,
            pack TEXT,
            ctx TEXT,
            seen REAL,
            uses INT DEFAULT 0,
            PRIMARY KEY (uid, bot)
        )
        """
    )

    ai_permanent_memory_ddl = (
        """
        CREATE TABLE IF NOT EXISTS ai_permanent_memory (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            scope TEXT,
            chat_id INT,
            user_id INT,
            key_fact TEXT,
            created_at REAL,
            uses INT DEFAULT 0,
            last_used REAL DEFAULT 0
        )
        """
        if full
        else """
        CREATE TABLE IF NOT EXISTS ai_permanent_memory (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            scope TEXT,
            chat_id INT,
            user_id INT,
            key_fact TEXT,
            created_at REAL
        )
        """
    )

    challenges_ddl = (
        """
        CREATE TABLE IF NOT EXISTS challenges (
            id TEXT PRIMARY KEY,
            creator_id INT,
            creator_name TEXT,
            title TEXT,
            winners_count INT DEFAULT 1,
            status TEXT DEFAULT 'active',
            created_at TEXT,
            result TEXT,
            channel TEXT DEFAULT '',
            target_participants INT DEFAULT 0,
            auto_draw_time REAL DEFAULT 0
        )
        """
        if full
        else """
        CREATE TABLE IF NOT EXISTS challenges (
            id TEXT PRIMARY KEY,
            creator_id INT,
            creator_name TEXT,
            title TEXT,
            winners_count INT DEFAULT 1,
            status TEXT DEFAULT 'active',
            created_at TEXT,
            result TEXT,
            channel TEXT DEFAULT ''
        )
        """
    )

    user_daily_quota_ddl = (
        """
        CREATE TABLE IF NOT EXISTS user_daily_quota (
            user_id INT,
            day_key TEXT,
            dl_bytes INT DEFAULT 0,
            img_used INT DEFAULT 0,
            motion_used INT DEFAULT 0,
            updated_at REAL DEFAULT 0,
            PRIMARY KEY (user_id, day_key)
        )
        """
        if full
        else """
        CREATE TABLE IF NOT EXISTS user_daily_quota (
            user_id INT,
            day_key TEXT,
            dl_bytes INT DEFAULT 0,
            img_used INT DEFAULT 0,
            updated_at REAL DEFAULT 0,
            PRIMARY KEY (user_id, day_key)
        )
        """
    )

    agent_forged_tools_ddl = (
        """
        CREATE TABLE IF NOT EXISTS agent_forged_tools (
            name TEXT PRIMARY KEY,
            title_fa TEXT DEFAULT '',
            description TEXT DEFAULT '',
            params_hint TEXT DEFAULT '',
            triggers TEXT DEFAULT '',
            code TEXT,
            created_by INTEGER DEFAULT 0,
            uses INTEGER DEFAULT 0,
            created_at REAL DEFAULT 0,
            updated_at REAL DEFAULT 0
        )
        """
        if full
        else """
        CREATE TABLE IF NOT EXISTS agent_forged_tools (
            name TEXT PRIMARY KEY,
            title_fa TEXT DEFAULT '',
            description TEXT DEFAULT '',
            params_hint TEXT DEFAULT '',
            code TEXT,
            created_by INTEGER DEFAULT 0,
            uses INTEGER DEFAULT 0,
            created_at REAL DEFAULT 0,
            updated_at REAL DEFAULT 0
        )
        """
    )

    return [
        users_ddl,
        """
        CREATE TABLE IF NOT EXISTS cfg (
            k TEXT PRIMARY KEY,
            v TEXT
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS agent_action_logs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            scope TEXT,
            chat_id INT,
            user_id INT,
            user_name TEXT,
            query TEXT,
            tool_name TEXT,
            tool_args TEXT,
            steps_log TEXT,
            result_summary TEXT,
            status TEXT DEFAULT 'ok',
            elapsed_sec REAL DEFAULT 0,
            is_admin_only INT DEFAULT 0,
            created_at REAL
        )
        """,
        agent_forged_tools_ddl,
        """
        CREATE TABLE IF NOT EXISTS ai_chat_memory (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            scope TEXT,
            chat_id INT,
            user_id INT,
            user_name TEXT,
            role TEXT,
            content TEXT,
            created_at REAL
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS ai_group_rules (
            chat_id INT PRIMARY KEY,
            rules TEXT,
            set_by INT,
            updated_at TEXT
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS ai_memory (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INT,
            role TEXT,
            content TEXT,
            created_at REAL
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS ai_models (
            id TEXT PRIMARY KEY,
            display_name TEXT,
            latency REAL,
            is_active INT DEFAULT 1,
            last_tested REAL
        )
        """,
        ai_permanent_memory_ddl,
        """
        CREATE TABLE IF NOT EXISTS anon_messages (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            sender_id INT,
            receiver_id INT,
            msg_type TEXT,
            content TEXT,
            created_at TEXT
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS anon_tokens (
            token TEXT PRIMARY KEY,
            user_id INT UNIQUE
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS appeals (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INT,
            username TEXT,
            text TEXT,
            created_at TEXT,
            status TEXT DEFAULT 'pending'
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS challenge_participants (
            challenge_id TEXT,
            user_id INT,
            username TEXT,
            joined_at TEXT,
            PRIMARY KEY (challenge_id, user_id)
        )
        """,
        challenges_ddl,
        """
        CREATE TABLE IF NOT EXISTS core_log (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            ts REAL,
            uid INTEGER,
            question TEXT,
            steps INTEGER,
            tools TEXT,
            outcome TEXT,
            elapsed REAL
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS core_options (
            name TEXT PRIMARY KEY,
            kind TEXT,
            spec TEXT,
            creator INTEGER,
            status TEXT,
            uses INTEGER DEFAULT 0,
            ts REAL
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS feedbacks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INT,
            username TEXT,
            msg_id INT,
            text TEXT,
            reply TEXT,
            created_at TEXT,
            status TEXT DEFAULT 'pending'
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS fid_tokens (
            tok TEXT PRIMARY KEY,
            fid TEXT,
            created_at INTEGER
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS ghost_banned_users (
            user_id INT PRIMARY KEY,
            reason TEXT DEFAULT '',
            banned_at INT DEFAULT 0,
            banned_by INT DEFAULT 0
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS gm2_adds (
            chat_id INT,
            user_id INT,
            n INT DEFAULT 0,
            PRIMARY KEY (chat_id, user_id)
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS gm2_cfg (
            chat_id INT PRIMARY KEY,
            data TEXT
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS gm2_members (
            chat_id INT,
            user_id INT,
            joined_at REAL,
            added_by INT DEFAULT 0,
            PRIMARY KEY (chat_id, user_id)
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS gm2_ranks (
            chat_id INT,
            user_id INT,
            rank TEXT,
            until_ts REAL DEFAULT 0,
            by_uid INT DEFAULT 0,
            created_at REAL,
            PRIMARY KEY (chat_id, user_id, rank)
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS gm2_replies (
            chat_id INT,
            trig TEXT,
            resp TEXT,
            PRIMARY KEY (chat_id, trig)
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS gm2_stats (
            chat_id INT,
            user_id INT,
            day TEXT,
            n INT DEFAULT 0,
            PRIMARY KEY (chat_id, user_id, day)
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS gm2_users (
            user_id INT PRIMARY KEY,
            username TEXT,
            first_name TEXT,
            last_name TEXT,
            is_premium INT DEFAULT 0,
            first_seen REAL,
            last_seen REAL
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS group_filters (
            chat_id INT,
            word TEXT,
            PRIMARY KEY (chat_id, word)
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS group_mod_log (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            chat_id INT,
            user_id INT,
            action TEXT,
            until_ts REAL DEFAULT 0,
            by_uid INT DEFAULT 0,
            reason TEXT DEFAULT '',
            created_at REAL
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS group_msg_archive (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            chat_id INT,
            user_id INT,
            user_name TEXT,
            content TEXT,
            created_at REAL
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS group_restrictions (
            chat_id INT,
            user_id INT,
            kind TEXT,
            until_ts REAL DEFAULT 0,
            by_uid INT DEFAULT 0,
            created_at REAL,
            PRIMARY KEY (chat_id, user_id, kind)
        )
        """,
        group_settings_ddl,
        """
        CREATE TABLE IF NOT EXISTS group_user_messages (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            chat_id INT,
            user_id INT,
            msg_id INT,
            created_at INT
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS group_warns (
            chat_id INT,
            user_id INT,
            warns_count INT DEFAULT 1,
            last_warn_at TEXT,
            PRIMARY KEY (chat_id, user_id)
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS hosting_tokens (
            provider TEXT PRIMARY KEY,
            token TEXT,
            extra_config TEXT DEFAULT '',
            status TEXT DEFAULT 'active',
            last_tested REAL DEFAULT 0,
            details TEXT DEFAULT '',
            updated_at REAL DEFAULT 0
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS mp_game_stats (
            user_id INTEGER,
            game_type TEXT,
            wins INTEGER DEFAULT 0,
            losses INTEGER DEFAULT 0,
            draws INTEGER DEFAULT 0,
            PRIMARY KEY (user_id, game_type)
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS pending_clarifications (
            token TEXT PRIMARY KEY,
            chat_id INTEGER,
            user_id INTEGER,
            orig_msg_id INTEGER,
            clar_msg_id INTEGER DEFAULT 0,
            original_prompt TEXT,
            question TEXT,
            options_json TEXT,
            context_summary TEXT DEFAULT '',
            is_group INTEGER DEFAULT 0,
            created_at REAL
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS price_alerts (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INT,
            chat_id INT,
            sym TEXT,
            direction TEXT,
            target_val REAL,
            unit TEXT DEFAULT 'IRT',
            created_at INT DEFAULT 0,
            active INT DEFAULT 1
        )
        """,
        stolen_media_ddl,
        """
        CREATE TABLE IF NOT EXISTS system_logs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            host_id TEXT,
            level TEXT,
            source TEXT,
            message TEXT,
            details TEXT,
            created_at REAL
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS temp_ghost_bans (
            user_id INT PRIMARY KEY,
            until_ts INT DEFAULT 0,
            reason TEXT DEFAULT '',
            hits INT DEFAULT 1,
            banned_at INT DEFAULT 0
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS user_bookmarks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INT,
            title TEXT,
            content TEXT,
            created_at TEXT
        )
        """,
        user_daily_quota_ddl,
        """
        CREATE TABLE IF NOT EXISTS user_group_titles (
            chat_id BIGINT,
            user_id BIGINT,
            title TEXT,
            updated_at BIGINT,
            PRIMARY KEY (chat_id, user_id)
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS user_persona (
            user_id INTEGER PRIMARY KEY,
            mode TEXT DEFAULT 'default',
            updated_at REAL DEFAULT 0
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS user_prefs (
            user_id INT PRIMARY KEY,
            notif_on INT DEFAULT 1,
            ai_style TEXT DEFAULT 'mashti',
            auto_voice INT DEFAULT 0,
            onboarded INT DEFAULT 0,
            streak_days INT DEFAULT 0,
            last_daily_claim TEXT DEFAULT ''
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS user_quota_override (
            user_id INT PRIMARY KEY,
            is_vip INT DEFAULT 0,
            custom_dl_mb INT DEFAULT -1,
            custom_img_limit INT DEFAULT -1,
            note TEXT DEFAULT '',
            updated_at REAL DEFAULT 0
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS user_reminders (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INT,
            chat_id INT,
            note TEXT,
            due_ts REAL,
            sent INT DEFAULT 0,
            created_at TEXT
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS user_routines (
            user_id INTEGER,
            name TEXT,
            prompt TEXT,
            created_at REAL,
            PRIMARY KEY (user_id, name)
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS user_seen (
            user_id INT PRIMARY KEY,
            first_seen REAL,
            last_seen REAL
        )
        """,
        """
        CREATE TABLE IF NOT EXISTS user_state (
            user_id INT PRIMARY KEY,
            state TEXT,
            data TEXT
        )
        """,
    ]


def _seed_dummy_rows(conn: sqlite3.Connection, mode: str) -> None:
    """Populate realistic 100% synthetic seed data covering all major subsystems."""
    cur = conn.cursor()

    # 1. Users (4 dummy users)
    cur.executemany(
        "INSERT INTO users (id, u, s, b) VALUES (?, ?, ?, ?)",
        [
            (FAKE_OWNER_ID, "owner_dummy", 500, 0),
            (FAKE_USER_A_ID, "ali_test_a", 120, 0),
            (FAKE_USER_B_ID, "sara_test_b", 85, 0),
            (FAKE_USER_BANNED_ID, "banned_spammer", 0, 1),
        ],
    )

    # 2. cfg (non-secret runtime flags; intentionally omits core_decision_enabled!)
    cur.executemany(
        "INSERT INTO cfg (k, v) VALUES (?, ?)",
        [
            ("status_bot", "on"),
            ("status_ai", "on"),
            ("status_challenges", "on"),
            ("status_anon", "on"),
            ("ai_global_rules", "__CLEARED__"),
            ("bot2_pemoji", "on"),
            ("d1_backup_interval_hours", "10"),
        ],
    )

    # 3. group_settings (1 active Persian group)
    cur.execute(
        """
        INSERT INTO group_settings (
            chat_id, title, username, owner_id, is_active, is_banned, ai_group_enabled,
            lock_link, lock_forward, lock_badwords, max_warns, warn_action,
            night_lock_start, night_lock_end, welcome_enabled, welcome_text,
            required_channel, rules
        ) VALUES (?, ?, ?, ?, 1, 0, 1, 1, 1, 1, 4, 'kick', '23:00', '07:00', 1, ?, ?, ?)
        """,
        (
            FAKE_GROUP_ID,
            "گروه تست فارسی",
            "test_group_fa",
            FAKE_OWNER_ID,
            "خوش آمدید {name}",
            FAKE_CHANNEL,
            "احترام به اعضا الزامی است",
        ),
    )

    # 4. group_warns (verifies warns_count survives migration)
    cur.execute(
        "INSERT INTO group_warns (chat_id, user_id, warns_count, last_warn_at) VALUES (?, ?, ?, ?)",
        (FAKE_GROUP_ID, FAKE_USER_B_ID, 2, "2026-12-20 12:00:00"),
    )

    # 5. group_filters
    cur.executemany(
        "INSERT INTO group_filters (chat_id, word) VALUES (?, ?)",
        [
            (FAKE_GROUP_ID, "کلمه_ممنوعه_تست"),
            (FAKE_GROUP_ID, "spamlink"),
        ],
    )

    # 6. ghost_banned_users & expired temp_ghost_bans
    cur.execute(
        "INSERT INTO ghost_banned_users (user_id, reason, banned_at, banned_by) VALUES (?, ?, ?, ?)",
        (FAKE_USER_GHOST_ID, "test_ghost", int(FIXED_TS), FAKE_OWNER_ID),
    )
    cur.execute(
        "INSERT INTO temp_ghost_bans (user_id, until_ts, reason, hits, banned_at) VALUES (?, ?, ?, ?, ?)",
        (FAKE_USER_BANNED_ID, 1700000000, "expired_spam_hit", 3, 1699990000),
    )

    # 7. stolen_media (2 legacy rows pre-OCR/vault columns)
    cur.executemany(
        "INSERT INTO stolen_media (uid, bot, fid, kind, emoji, pack, ctx, seen, uses) "
        "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        [
            ("uid_gif_001", "b1", "MOCK_FILE_ID_GIF_001", "gif", "😂", "funny_pack", "خنده تست", FIXED_TS, 3),
            ("uid_stk_002", "b1", "MOCK_FILE_ID_STK_002", "sticker", "🔥", "fire_pack", "آتیش تست", FIXED_TS, 1),
        ],
    )

    # 8. Req A Legacy Memory Isolation Seed Rows
    cur.executemany(
        "INSERT INTO ai_chat_memory (scope, chat_id, user_id, user_name, role, content, created_at) "
        "VALUES (?, ?, ?, ?, ?, ?, ?)",
        [
            (
                "pv",
                FAKE_USER_A_ID,
                FAKE_USER_A_ID,
                "ali_test_a",
                "user",
                "سلام اسم من علی است و در شیراز زندگی می‌کنم",
                FIXED_TS,
            ),
            (
                "group",
                FAKE_GROUP_ID,
                FAKE_USER_A_ID,
                "ali_test_a",
                "user",
                "ربات کد مخفی علی ALPHA-777 را یادت باشد",
                FIXED_TS + 10,
            ),
            (
                "group",
                FAKE_GROUP_ID,
                FAKE_USER_A_ID,
                "assistant",
                "assistant",
                "چشم علی جان، ثبت شد.",
                FIXED_TS + 11,
            ),
            (
                "group",
                FAKE_GROUP_ID,
                FAKE_USER_B_ID,
                "sara_test_b",
                "group_chat",
                "بچه‌ها پسورد وایفای خونه ما BETA-999 هست ولی با ربات نیستم",
                FIXED_TS + 20,
            ),
            (
                "group",
                FAKE_GROUP_ID,
                FAKE_USER_B_ID,
                "sara_test_b",
                "user",
                "ربات من سارا هستم و برنامه‌نویس پایتون",
                FIXED_TS + 30,
            ),
        ],
    )

    cur.executemany(
        "INSERT INTO ai_permanent_memory (scope, chat_id, user_id, key_fact, created_at) "
        "VALUES (?, ?, ?, ?, ?)",
        [
            ("pv", FAKE_USER_A_ID, FAKE_USER_A_ID, "نام کاربر: علی از شیراز (کد A1)", FIXED_TS),
            ("group_user", FAKE_GROUP_ID, FAKE_USER_B_ID, "نام کاربر: سارا توسعه‌دهنده پایتون (کد B2)", FIXED_TS + 1),
            ("group", FAKE_GROUP_ID, 0, "موضوع گروه: برنامه‌نویسی و ابزارهای تست", FIXED_TS + 2),
            ("global", 0, 0, "زبان پیش‌فرض پاسخ‌ها فارسی است", FIXED_TS + 3),
        ],
    )

    cur.execute(
        "INSERT INTO ai_group_rules (chat_id, rules, set_by, updated_at) VALUES (?, ?, ?, ?)",
        (FAKE_GROUP_ID, "پاسخ‌های گروه کوتاه و محترمانه باشند", FAKE_OWNER_ID, "2026-12-20 10:00:00"),
    )

    cur.execute(
        "INSERT INTO ai_memory (user_id, role, content, created_at) VALUES (?, ?, ?, ?)",
        (FAKE_USER_A_ID, "user", "پیام قدیمی حافظه نسخه ۱", FIXED_TS),
    )

    cur.execute(
        "INSERT INTO group_msg_archive (chat_id, user_id, user_name, content, created_at) "
        "VALUES (?, ?, ?, ?, ?)",
        (
            FAKE_GROUP_ID,
            FAKE_USER_B_ID,
            "sara_test_b",
            "گفتگوی عادی بین اعضا که ربطی به ربات ندارد GAMMA-555",
            FIXED_TS + 40,
        ),
    )

    # 9. Challenges, Anon, Feedback, Appeals, Reminders, Alerts, Prefs, Games, GM2
    cur.execute(
        "INSERT INTO challenges (id, creator_id, creator_name, title, winners_count, status, created_at, result, channel) "
        "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        (
            "ch_legacy_01",
            FAKE_OWNER_ID,
            "owner_dummy",
            "قرعه‌کشی تست",
            1,
            "active",
            "2026-12-20 09:00:00",
            "",
            FAKE_CHANNEL,
        ),
    )
    cur.executemany(
        "INSERT INTO challenge_participants (challenge_id, user_id, username, joined_at) VALUES (?, ?, ?, ?)",
        [
            ("ch_legacy_01", FAKE_USER_A_ID, "ali_test_a", "2026-12-20 09:05:00"),
            ("ch_legacy_01", FAKE_USER_B_ID, "sara_test_b", "2026-12-20 09:06:00"),
        ],
    )

    cur.executemany(
        "INSERT INTO anon_tokens (token, user_id) VALUES (?, ?)",
        [
            ("tok_user_a_01", FAKE_USER_A_ID),
            ("tok_user_b_02", FAKE_USER_B_ID),
        ],
    )
    cur.execute(
        "INSERT INTO anon_messages (sender_id, receiver_id, msg_type, content, created_at) "
        "VALUES (?, ?, ?, ?, ?)",
        (FAKE_USER_B_ID, FAKE_USER_A_ID, "text", "پیام ناشناس تستی", "2026-12-20 11:00:00"),
    )

    cur.execute(
        "INSERT INTO feedbacks (user_id, username, msg_id, text, reply, created_at, status) "
        "VALUES (?, ?, ?, ?, ?, ?, ?)",
        (FAKE_USER_A_ID, "ali_test_a", 501, "پیشنهاد تستی کاربر الف", "", "2026-12-20 11:10:00", "pending"),
    )
    cur.execute(
        "INSERT INTO appeals (user_id, username, text, created_at, status) VALUES (?, ?, ?, ?, ?)",
        (FAKE_USER_BANNED_ID, "banned_spammer", "درخواست رفع مسدودیت تستی", "2026-12-20 11:15:00", "pending"),
    )

    cur.execute(
        "INSERT INTO user_reminders (user_id, chat_id, note, due_ts, sent, created_at) VALUES (?, ?, ?, ?, ?, ?)",
        (FAKE_USER_A_ID, FAKE_USER_A_ID, "یادآور تستی", FIXED_TS + 86400, 0, "2026-12-20 10:00:00"),
    )
    cur.execute(
        "INSERT INTO price_alerts (user_id, chat_id, sym, direction, target_val, unit, created_at, active) "
        "VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        (FAKE_USER_A_ID, FAKE_USER_A_ID, "BTC", "above", 100000.0, "USDT", int(FIXED_TS), 1),
    )

    cur.execute(
        "INSERT INTO user_prefs (user_id, notif_on, ai_style, auto_voice, onboarded, streak_days, last_daily_claim) "
        "VALUES (?, 1, 'mashti', 0, 1, 3, '2026-12-19')",
        (FAKE_USER_A_ID,),
    )
    cur.execute(
        "INSERT INTO user_bookmarks (user_id, title, content, created_at) VALUES (?, ?, ?, ?)",
        (FAKE_USER_A_ID, "نکته تستی", "محتوای بوکمارک تستی", "2026-12-20 10:30:00"),
    )
    cur.execute(
        "INSERT INTO user_daily_quota (user_id, day_key, dl_bytes, img_used, updated_at) VALUES (?, ?, ?, ?, ?)",
        (FAKE_USER_A_ID, "2026-12-20", 1048576, 2, FIXED_TS),
    )
    cur.execute(
        "INSERT INTO user_quota_override (user_id, is_vip, custom_dl_mb, custom_img_limit, note, updated_at) "
        "VALUES (?, 1, 2000, 50, 'dummy_vip', ?)",
        (FAKE_USER_A_ID, FIXED_TS),
    )
    cur.execute(
        "INSERT INTO user_persona (user_id, mode, updated_at) VALUES (?, 'pro', ?)",
        (FAKE_USER_A_ID, FIXED_TS),
    )
    cur.execute(
        "INSERT INTO user_routines (user_id, name, prompt, created_at) VALUES (?, ?, ?, ?)",
        (FAKE_USER_A_ID, "صبح", "خلاصه اخبار بده", FIXED_TS),
    )
    cur.execute(
        "INSERT INTO mp_game_stats (user_id, game_type, wins, losses, draws) VALUES (?, 'ttt', 4, 1, 2)",
        (FAKE_USER_A_ID,),
    )
    cur.execute(
        "INSERT INTO gm2_cfg (chat_id, data) VALUES (?, ?)",
        (FAKE_GROUP_ID, json.dumps({"locks": {"link": 1, "forward": 1}, "warn_limit": 4})),
    )
    cur.execute(
        "INSERT INTO gm2_ranks (chat_id, user_id, rank, until_ts, by_uid, created_at) VALUES (?, ?, 'owner', 0, ?, ?)",
        (FAKE_GROUP_ID, FAKE_OWNER_ID, FAKE_OWNER_ID, FIXED_TS),
    )
    cur.execute(
        "INSERT INTO gm2_replies (chat_id, trig, resp) VALUES (?, ?, ?)",
        (FAKE_GROUP_ID, "سلام ربات", "سلام دوست من!"),
    )
    cur.executemany(
        "INSERT INTO gm2_users (user_id, username, first_name, last_name, is_premium, first_seen, last_seen) "
        "VALUES (?, ?, ?, ?, ?, ?, ?)",
        [
            (FAKE_USER_A_ID, "ali_test_a", "علی", "تستی", 0, FIXED_TS, FIXED_TS + 100),
            (FAKE_USER_B_ID, "sara_test_b", "سارا", "تستی", 1, FIXED_TS, FIXED_TS + 100),
        ],
    )
    cur.execute(
        "INSERT INTO agent_forged_tools (name, title_fa, description, params_hint, code, created_by, uses, created_at, updated_at) "
        "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        (
            "dummy_echo",
            "اکو تستی",
            "ابزار تستی برای بررسی مهاجرت",
            "text",
            "return str(args.get('text', ''))",
            FAKE_OWNER_ID,
            1,
            FIXED_TS,
            FIXED_TS,
        ),
    )
    cur.execute(
        "INSERT INTO pending_clarifications "
        "(token, chat_id, user_id, orig_msg_id, clar_msg_id, original_prompt, question, options_json, context_summary, is_group, created_at) "
        "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        (
            "clar_legacy_01",
            FAKE_USER_A_ID,
            FAKE_USER_A_ID,
            101,
            102,
            "یه کار انجام بده",
            "کدام گزینه؟",
            json.dumps(["گزینه ۱", "گزینه ۲"], ensure_ascii=False),
            "تست شفاف‌سازی",
            0,
            FIXED_TS,
        ),
    )
    cur.execute(
        "INSERT INTO ai_models (id, display_name, latency, is_active, last_tested) VALUES (?, ?, ?, ?, ?)",
        ("dummy-model-1", "Dummy Model", 0.42, 1, FIXED_TS),
    )
    _ = mode  # kept for future mode-specific seeds


def create_legacy_python_db(db_path: str | Path, mode: str = "legacy_pre_alter") -> dict[str, Any]:
    """Create a fresh SQLite fixture DB matching `host_bot_engine.py`.

    Removes any pre-existing file (and `-wal`/`-shm` sidecars) at `db_path`,
    creates all 50 local SQLite tables, creates indexes (21 in `legacy_pre_alter`
    because `challenges.auto_draw_time` does not exist yet; all 22 in `python_full`),
    inserts deterministic synthetic seed rows, checkpoints WAL, and closes cleanly.
    """
    target = Path(db_path)
    target.parent.mkdir(parents=True, exist_ok=True)
    for suffix in ("", "-wal", "-shm"):
        p = Path(f"{target}{suffix}")
        if p.exists():
            p.unlink()

    conn = sqlite3.connect(str(target))
    try:
        conn.execute("PRAGMA journal_mode=WAL")
        for ddl in _table_ddl_statements(mode):
            conn.execute(ddl)

        indexes_created: list[str] = []
        for idx_name, idx_sql in ALL_22_INDEXES.items():
            # In legacy_pre_alter, challenges.auto_draw_time doesn't exist yet
            if mode == "legacy_pre_alter" and idx_name == "idx_challenges_st":
                continue
            conn.execute(idx_sql)
            indexes_created.append(idx_name)

        _seed_dummy_rows(conn, mode)
        conn.commit()
        conn.execute("PRAGMA wal_checkpoint(TRUNCATE)")

        tables_present = sorted(
            r[0]
            for r in conn.execute(
                "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'"
            ).fetchall()
        )
    finally:
        conn.close()

    return {
        "path": str(target),
        "mode": mode,
        "tables_created": len(tables_present),
        "indexes_created": len(indexes_created),
        "seed_ids": {
            "owner_id": FAKE_OWNER_ID,
            "user_a_id": FAKE_USER_A_ID,
            "user_b_id": FAKE_USER_B_ID,
            "user_banned_id": FAKE_USER_BANNED_ID,
            "user_ghost_id": FAKE_USER_GHOST_ID,
            "group_id": FAKE_GROUP_ID,
            "channel": FAKE_CHANNEL,
        },
    }


# Convenience alias matching Explorer 2 spec
make_python_db = create_legacy_python_db


def verify_migrated_schema(db_path: str | Path) -> dict[str, Any]:
    """Verify a SQLite DB has all 50 SQLite tables, all 22 indexes, and all post-ALTER columns."""
    target = Path(db_path)
    if not target.is_file():
        return {
            "passed": False,
            "error": f"Database file not found: {target}",
            "missing_tables": list(ALL_SQLITE_TABLES),
            "missing_indexes": sorted(ALL_22_INDEXES.keys()),
            "missing_columns": {k: list(v) for k, v in REQUIRED_MIGRATED_COLUMNS.items()},
        }

    try:
        conn = sqlite3.connect(str(target))
        conn.execute("SELECT count(*) FROM sqlite_master").fetchone()
    except sqlite3.Error as exc:
        return {
            "passed": False,
            "error": f"Invalid/corrupt SQLite database {target}: {exc}",
            "missing_tables": list(ALL_SQLITE_TABLES),
            "missing_indexes": sorted(ALL_22_INDEXES.keys()),
            "missing_columns": {k: list(v) for k, v in REQUIRED_MIGRATED_COLUMNS.items()},
        }
    try:
        tables = {
            r[0]
            for r in conn.execute(
                "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'"
            ).fetchall()
        }
        indexes = {
            r[0]
            for r in conn.execute(
                "SELECT name FROM sqlite_master WHERE type='index' AND name NOT LIKE 'sqlite_%'"
            ).fetchall()
        }

        missing_tables = [t for t in ALL_SQLITE_TABLES if t not in tables]
        missing_indexes = [i for i in sorted(ALL_22_INDEXES.keys()) if i not in indexes]

        missing_columns: dict[str, list[str]] = {}
        for tbl, req_cols in REQUIRED_MIGRATED_COLUMNS.items():
            if tbl not in tables:
                missing_columns[tbl] = list(req_cols)
                continue
            actual_cols = {
                r[1] for r in conn.execute(f"PRAGMA table_info({tbl})").fetchall()
            }
            absent = [c for c in req_cols if c not in actual_cols]
            if absent:
                missing_columns[tbl] = absent
    finally:
        conn.close()

    passed = not missing_tables and not missing_indexes and not missing_columns
    return {
        "passed": passed,
        "tables_found": len(tables),
        "indexes_found": len(indexes),
        "missing_tables": missing_tables,
        "missing_indexes": missing_indexes,
        "missing_columns": missing_columns,
    }


def _main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Generate a synthetic legacy Python bot.db fixture for offline E2E tests."
    )
    parser.add_argument("output", help="Output SQLite DB file path")
    parser.add_argument(
        "--mode",
        choices=("legacy_pre_alter", "python_full"),
        default="legacy_pre_alter",
        help="Schema mode: 'legacy_pre_alter' (default) or 'python_full'",
    )
    parser.add_argument(
        "--verify",
        action="store_true",
        help="Also run verify_migrated_schema on the generated DB and print results",
    )
    args = parser.parse_args(argv)
    summary = create_legacy_python_db(args.output, mode=args.mode)
    if args.verify:
        summary["verification"] = verify_migrated_schema(args.output)
    print(json.dumps(summary, ensure_ascii=False, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(_main())
