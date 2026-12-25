#!/usr/bin/env python3
"""Genuine self-verification test suite for E2E-1 harness, mocks, fixtures, & parity checkers.

100% Python 3.12 stdlib-only and 100% offline (localhost 127.0.0.1 only).
Exercises every mock server, atomic CAS lease SQL, Neon->D1 failover, Bot 2
write audit, Mock LLM Req A/Req B hooks, legacy Python bot.db fixture traps,
all parity/hygiene checkers (both positive AND negative cases), and a real
subprocess bot lifecycle with SIGTERM lease release & secret-leak detection.
"""

from __future__ import annotations

import json
import os
import signal
import sqlite3
import subprocess
import sys
import tempfile
import textwrap
import threading
import time
import unittest
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parent.parent
if str(REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(REPO_ROOT))

from e2e_tests.fixtures.make_python_db import (  # noqa: E402
    ALL_22_INDEXES,
    ALL_SQLITE_TABLES,
    FAKE_GROUP_ID,
    FAKE_OWNER_ID,
    FAKE_USER_A_ID,
    FAKE_USER_B_ID,
    create_legacy_python_db,
)
from e2e_tests.harness import BotProcess, ClusterHarness, E2EWorkspace, build_safe_env  # noqa: E402
from e2e_tests.mock_cloud import (  # noqa: E402
    DEFAULT_D1_TOKEN,
    MockD1Server,
    MockLlmServer,
    MockNeonServer,
    bot2_write_audit,
    make_text_completion,
)
from e2e_tests.mock_telegram import (  # noqa: E402
    DEFAULT_BOT1_TOKEN,
    DEFAULT_BOT2_TOKEN,
    MockTelegramServer,
    make_callback_query_update,
    make_channel_post_update,
    make_edited_message_update,
    make_inline_query_update,
    make_message_update,
    make_my_chat_member_update,
    make_poll_update,
    make_widget_query_update,
    tg_visible_utf16_len,
    utf16_len,
    validate_telegram_html_balanced,
)
from e2e_tests.parity_checks import (  # noqa: E402
    check_9router_skills_parity,
    check_app_py_gate,
    check_no_ai_provider_names,
    check_rust_source_parity,
    check_sqlite_schema_parity,
    check_static_musl_binary,
    check_zero_secrets,
)


# ---------------------------------------------------------------------------
# Stdlib HTTP Helpers
# ---------------------------------------------------------------------------


def _http_json(
    url: str,
    payload: dict[str, Any] | None = None,
    *,
    headers: dict[str, str] | None = None,
    method: str = "POST",
) -> tuple[int, dict[str, Any]]:
    data = json.dumps(payload).encode("utf-8") if payload is not None else None
    hdrs = {"Content-Type": "application/json"}
    if headers:
        hdrs.update(headers)
    req = urllib.request.Request(url, data=data, headers=hdrs, method=method)
    try:
        with urllib.request.urlopen(req, timeout=5.0) as resp:
            return resp.status, json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as err:
        return err.code, json.loads(err.read().decode("utf-8"))


def _http_multipart(
    url: str,
    fields: dict[str, str],
    files: dict[str, tuple[str, bytes, str]],
) -> tuple[int, dict[str, Any]]:
    boundary = "----AmirE2EMultipartBoundary98765"
    chunks: list[bytes] = []
    for k, v in fields.items():
        chunks.append(
            f"--{boundary}\r\n"
            f'Content-Disposition: form-data; name="{k}"\r\n\r\n'
            f"{v}\r\n".encode("utf-8")
        )
    for field_name, (filename, content, ctype) in files.items():
        chunks.append(
            f"--{boundary}\r\n"
            f'Content-Disposition: form-data; name="{field_name}"; filename="{filename}"\r\n'
            f"Content-Type: {ctype}\r\n\r\n".encode("utf-8")
            + content
            + b"\r\n"
        )
    chunks.append(f"--{boundary}--\r\n".encode("utf-8"))
    body = b"".join(chunks)
    req = urllib.request.Request(
        url,
        data=body,
        headers={"Content-Type": f"multipart/form-data; boundary={boundary}"},
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=5.0) as resp:
            return resp.status, json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as err:
        return err.code, json.loads(err.read().decode("utf-8"))


# ---------------------------------------------------------------------------
# 1. MockTelegramServer Tests
# ---------------------------------------------------------------------------


class TestMockTelegramServer(unittest.TestCase):
    def test_get_me_and_multi_token_bot1_bot2_isolation(self) -> None:
        with MockTelegramServer() as tg:
            st1, r1 = _http_json(f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/getMe", {})
            st2, r2 = _http_json(f"{tg.base_url}/bot{DEFAULT_BOT2_TOKEN}/getMe", {})
            self.assertEqual(st1, 200)
            self.assertEqual(st2, 200)
            self.assertEqual(r1["result"]["id"], 123456)
            self.assertEqual(r2["result"]["id"], 654321)
            self.assertNotEqual(r1["result"]["username"], r2["result"]["username"])

            tg.enqueue_update(make_message_update(1001, 1001, "/start"), token=DEFAULT_BOT1_TOKEN)
            _, u2 = _http_json(f"{tg.base_url}/bot{DEFAULT_BOT2_TOKEN}/getUpdates", {"timeout": 0})
            _, u1 = _http_json(f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/getUpdates", {"timeout": 0})
            self.assertEqual(len(u2["result"]), 0)
            self.assertEqual(len(u1["result"]), 1)
            self.assertEqual(u1["result"][0]["message"]["text"], "/start")

    def test_get_updates_condition_fast_wakeup_offset_and_allowed_updates(self) -> None:
        with MockTelegramServer(poll_cap_sec=2.0) as tg:
            holder: dict[str, Any] = {}

            def _poll() -> None:
                t0 = time.monotonic()
                st, body = _http_json(
                    f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/getUpdates",
                    {"timeout": 5, "allowed_updates": ["callback_query"]},
                )
                holder["elapsed"] = time.monotonic() - t0
                holder["status"] = st
                holder["body"] = body

            th = threading.Thread(target=_poll)
            th.start()
            time.sleep(0.05)
            # Enqueue a message first (filtered out by allowed_updates), then callback_query
            msg_uid = tg.enqueue_update(make_message_update(10, 10, "ignored"))
            cb_uid = tg.enqueue_update(make_callback_query_update(10, 10, "ui_main"))
            th.join(timeout=3.0)

            self.assertEqual(holder["status"], 200)
            self.assertLess(holder["elapsed"], 0.8)
            self.assertEqual(len(holder["body"]["result"]), 1)
            self.assertEqual(holder["body"]["result"][0]["update_id"], cb_uid)
            self.assertLess(msg_uid, cb_uid)

            # Offset acknowledgment removes updates < offset
            _, ack = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/getUpdates",
                {"offset": cb_uid + 1, "timeout": 0},
            )
            self.assertEqual(ack["result"], [])

    def test_send_edit_delete_and_answer_callback_query(self) -> None:
        with MockTelegramServer(strict_not_modified=True) as tg:
            st, sent = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/sendMessage",
                {"chat_id": 500, "text": "سلام اولیه", "parse_mode": "HTML"},
            )
            self.assertEqual(st, 200)
            mid = sent["result"]["message_id"]

            # Identical edit triggers strict_not_modified 400
            st_same, err_same = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/editMessageText",
                {"chat_id": 500, "message_id": mid, "text": "سلام اولیه"},
            )
            self.assertEqual(st_same, 400)
            self.assertIn("not modified", err_same["description"])

            # Real edit succeeds
            st_ed, edited = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/editMessageText",
                {"chat_id": 500, "message_id": mid, "text": "<b>متن ویرایش‌شده</b>", "parse_mode": "HTML"},
            )
            self.assertEqual(st_ed, 200)
            self.assertEqual(edited["result"]["text"], "<b>متن ویرایش‌شده</b>")

            st_cb, cb_res = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/answerCallbackQuery",
                {"callback_query_id": "cb_99", "text": "انجام شد", "show_alert": True},
            )
            self.assertEqual(st_cb, 200)
            self.assertTrue(cb_res["result"])

            st_del, del_res = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/deleteMessage",
                {"chat_id": 500, "message_id": mid},
            )
            self.assertEqual(st_del, 200)
            self.assertTrue(del_res["result"])
            self.assertIn((500, mid), tg.get_bot_state().deleted_messages)

    def test_multipart_send_photo_and_document_and_file_download(self) -> None:
        with MockTelegramServer() as tg:
            fake_png = b"\x89PNG\r\n\x1a\nMOCK_IMAGE_BYTES_12345"
            st_p, r_p = _http_multipart(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/sendPhoto",
                {"chat_id": "777", "caption": "کپشن عکس", "reply_markup": json.dumps({"inline_keyboard": []})},
                {"photo": ("card.png", fake_png, "image/png")},
            )
            self.assertEqual(st_p, 200)
            fid = r_p["result"]["photo"][0]["file_id"]
            calls = tg.get_calls("sendPhoto")
            self.assertEqual(calls[0].files["photo"]["bytes"], fake_png)
            self.assertEqual(calls[0].params["reply_markup"], {"inline_keyboard": []})

            # getFile + GET /file/bot<token>/<file_path> returns exact uploaded bytes
            st_gf, r_gf = _http_json(f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/getFile", {"file_id": fid})
            self.assertEqual(st_gf, 200)
            fpath = r_gf["result"]["file_path"]
            with urllib.request.urlopen(f"{tg.base_url}/file/bot{DEFAULT_BOT1_TOKEN}/{fpath}", timeout=5.0) as dl:
                self.assertEqual(dl.read(), fake_png)

            fake_pdf = b"%PDF-1.4\nMOCK_DOC_PAYLOAD"
            st_d, r_d = _http_multipart(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/sendDocument",
                {"chat_id": "777", "caption": "سند تست"},
                {"document": ("test.pdf", fake_pdf, "application/pdf")},
            )
            self.assertEqual(st_d, 200)
            self.assertEqual(r_d["result"]["document"]["file_name"], "test.pdf")
            self.assertEqual(r_d["result"]["document"]["file_size"], len(fake_pdf))

    def test_send_poll_dice_widget_rich_checklist_and_draft(self) -> None:
        with MockTelegramServer() as tg:
            st_poll, r_poll = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/sendPoll",
                {"chat_id": 10, "question": "۲+۲؟", "options": ["۳", "۴"], "type": "quiz", "correct_option_id": 1},
            )
            self.assertEqual(st_poll, 200)
            self.assertEqual(r_poll["result"]["poll"]["type"], "quiz")

            st_dice, r_dice = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/sendDice",
                {"chat_id": 10, "emoji": "🎯"},
            )
            self.assertEqual(st_dice, 200)
            self.assertEqual(r_dice["result"]["dice"]["emoji"], "🎯")

            st_w, r_w = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/sendWidget",
                {"chat_id": 10, "html": "<div>Hello Widget</div>", "caption": "ویجت تست", "height": 300},
            )
            self.assertEqual(st_w, 200)
            self.assertEqual(r_w["result"]["widget"]["height"], 300)

            # Invalid widget (contains NUL byte) MUST be rejected with HTTP 400
            st_bad_w, err_w = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/sendWidget",
                {"chat_id": 10, "html": "<div>bad\x00widget</div>"},
            )
            self.assertEqual(st_bad_w, 400)
            self.assertIn("WIDGET_HTML_INVALID", err_w["description"])

            st_rm, _ = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/sendRichMessage",
                {"chat_id": 10, "rich_message": {"html": "<b>غنی</b>", "is_rtl": True}},
            )
            st_cl, _ = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/sendChecklist",
                {"chat_id": 10, "checklist": {"title": "کارها", "tasks": [{"id": 1, "text": "تست"}]}},
            )
            st_dr, _ = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/sendMessageDraft",
                {"chat_id": 10, "draft_id": 42, "text": "در حال نوشتن..."},
            )
            self.assertEqual((st_rm, st_cl, st_dr), (200, 200, 200))

    def test_chat_members_admin_ban_restrict_promote_stickers_and_builders(self) -> None:
        with MockTelegramServer() as tg:
            tg.set_chat(FAKE_GROUP_ID, title="گروه تست")
            tg.set_chat_member(FAKE_GROUP_ID, FAKE_OWNER_ID, status="creator", first_name="Owner")
            tg.set_chat_member(FAKE_GROUP_ID, FAKE_USER_A_ID, status="member", first_name="Ali")

            _, admins = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/getChatAdministrators",
                {"chat_id": FAKE_GROUP_ID},
            )
            self.assertEqual(len(admins["result"]), 1)
            self.assertEqual(admins["result"][0]["user"]["id"], FAKE_OWNER_ID)

            _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/banChatMember",
                {"chat_id": FAKE_GROUP_ID, "user_id": FAKE_USER_A_ID},
            )
            _, kicked = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/getChatMember",
                {"chat_id": FAKE_GROUP_ID, "user_id": FAKE_USER_A_ID},
            )
            self.assertEqual(kicked["result"]["status"], "kicked")

            _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/restrictChatMember",
                {"chat_id": FAKE_GROUP_ID, "user_id": FAKE_USER_A_ID, "permissions": {"can_send_messages": False}},
            )
            _, muted = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/getChatMember",
                {"chat_id": FAKE_GROUP_ID, "user_id": FAKE_USER_A_ID},
            )
            self.assertEqual(muted["result"]["status"], "restricted")

            _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/promoteChatMember",
                {"chat_id": FAKE_GROUP_ID, "user_id": FAKE_USER_A_ID, "can_delete_messages": True},
            )
            _, promoted = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/getChatMember",
                {"chat_id": FAKE_GROUP_ID, "user_id": FAKE_USER_A_ID},
            )
            self.assertEqual(promoted["result"]["status"], "administrator")

            # Sticker sets, custom emoji, settings, commands
            _, ss = _http_json(f"{tg.base_url}/bot{DEFAULT_BOT2_TOKEN}/getStickerSet", {"name": "RestrictedEmoji"})
            self.assertGreaterEqual(len(ss["result"]["stickers"]), 1)
            _, ce = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT2_TOKEN}/getCustomEmojiStickers",
                {"custom_emoji_ids": ["5310000000001"]},
            )
            self.assertEqual(ce["result"][0]["emoji"], "🔥")

            # Sanity-check update builders produce exact expected top-level keys
            self.assertIn("edited_message", make_edited_message_update(1, 1, "ed"))
            self.assertIn("channel_post", make_channel_post_update(-1001, "post"))
            self.assertIn("my_chat_member", make_my_chat_member_update(-1001, 1, "left", "administrator"))
            self.assertIn("inline_query", make_inline_query_update(1, "btc"))
            self.assertIn("poll", make_poll_update("p1", "q", [{"text": "a", "voter_count": 1}]))
            self.assertIn("widget_query", make_widget_query_update(1, "play"))

    def test_fault_injection_429_409_and_utf16_html_validators(self) -> None:
        # Pure validator tests
        self.assertEqual(utf16_len("😀"), 2)  # surrogate pair = 2 UTF-16 code units!
        self.assertEqual(tg_visible_utf16_len("<b>سلام &amp; 😀</b>"), utf16_len("سلام & 😀"))
        ok_b, _ = validate_telegram_html_balanced("<b>سلام <i>دنیا</i> <tg-emoji emoji-id=\"1\">🔥</tg-emoji></b>")
        self.assertTrue(ok_b)
        bad_b, reason = validate_telegram_html_balanced("<b>سلام <i>دنیا</b></i>")
        self.assertFalse(bad_b)
        self.assertIn("Mismatched", reason)
        bad_open, _ = validate_telegram_html_balanced("<b>unclosed")
        self.assertFalse(bad_open)

        with MockTelegramServer(strict_utf16_limit=True, strict_html=True) as tg:
            tg.inject_fault("sendMessage", status_code=429, parameters={"retry_after": 2}, times=1)
            st_429, body_429 = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/sendMessage",
                {"chat_id": 1, "text": "hello"},
            )
            self.assertEqual(st_429, 429)
            self.assertEqual(body_429["parameters"]["retry_after"], 2)

            # Second attempt succeeds after one-shot fault expires
            st_ok, _ = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/sendMessage",
                {"chat_id": 1, "text": "hello"},
            )
            self.assertEqual(st_ok, 200)

            # 409 conflict on getUpdates
            tg.inject_fault("getUpdates", status_code=409, description="Conflict: terminated by other getUpdates")
            st_409, _ = _http_json(f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/getUpdates", {})
            self.assertEqual(st_409, 409)

            # Over-limit UTF-16 message (2049 emojis = 4098 UTF-16 units > 4096) rejected
            st_long, err_long = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/sendMessage",
                {"chat_id": 1, "text": "😀" * 2049},
            )
            self.assertEqual(st_long, 400)
            self.assertIn("too long", err_long["description"])

            # Unbalanced HTML rejected when strict_html=True
            st_html, err_html = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/sendMessage",
                {"chat_id": 1, "text": "<b>broken", "parse_mode": "HTML"},
            )
            self.assertEqual(st_html, 400)
            self.assertIn("parse entities", err_html["description"])

    def test_form_urlencoded_copy_forward_inline_and_guest_query(self) -> None:
        with MockTelegramServer() as tg:
            form_data = urllib.parse.urlencode(
                {
                    "chat_id": "321",
                    "text": "فرم تست",
                    "reply_markup": json.dumps({"inline_keyboard": [[{"text": "OK", "callback_data": "ui_main"}]]}),
                }
            ).encode("utf-8")
            req = urllib.request.Request(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/sendMessage",
                data=form_data,
                headers={"Content-Type": "application/x-www-form-urlencoded"},
                method="POST",
            )
            with urllib.request.urlopen(req, timeout=5.0) as resp:
                sent = json.loads(resp.read().decode("utf-8"))
            self.assertTrue(sent["ok"])
            mid = sent["result"]["message_id"]

            st_cp, cp = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/copyMessage",
                {"chat_id": 654, "from_chat_id": 321, "message_id": mid},
            )
            self.assertEqual(st_cp, 200)
            self.assertIn("message_id", cp["result"])

            st_fw, fw = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/forwardMessage",
                {"chat_id": 654, "from_chat_id": 321, "message_id": mid},
            )
            self.assertEqual(st_fw, 200)
            self.assertEqual(fw["result"]["text"], "فرم تست")
            self.assertIn("forward_origin", fw["result"])

            st_iq, _ = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/answerInlineQuery",
                {"inline_query_id": "iq_1", "results": [{"type": "article", "id": "1", "title": "BTC"}]},
            )
            st_gq, _ = _http_json(
                f"{tg.base_url}/bot{DEFAULT_BOT1_TOKEN}/answerGuestQuery",
                {"guest_query_id": "gq_1", "result": {"text": "سلام مهمان"}},
            )
            self.assertEqual((st_iq, st_gq), (200, 200))
            self.assertEqual(len(tg.get_bot_state().inline_answers), 1)
            self.assertEqual(len(tg.get_bot_state().guest_answers), 1)



# ---------------------------------------------------------------------------
# 2. MockNeonServer, MockD1Server, MockLlmServer & Bot 2 Audit Tests
# ---------------------------------------------------------------------------

CAS_LEASE_SQL = (
    "INSERT INTO cluster_leader (id, leader_id, last_heartbeat) VALUES ($1, $2, $3) "
    "ON CONFLICT (id) DO UPDATE SET leader_id = excluded.leader_id, last_heartbeat = excluded.last_heartbeat "
    "WHERE cluster_leader.leader_id = excluded.leader_id "
    "   OR cluster_leader.leader_id IS NULL "
    "   OR cluster_leader.leader_id = '' "
    "   OR cluster_leader.last_heartbeat IS NULL "
    "   OR cluster_leader.last_heartbeat < $4 "
    "RETURNING leader_id"
)

RELEASE_LEASE_SQL = "UPDATE cluster_leader SET last_heartbeat = 0 WHERE id = $1 AND leader_id = $2"


class TestMockCloudAndLlm(unittest.TestCase):
    def test_neon_cas_cluster_leader_bot1_and_bot2_isolation(self) -> None:
        with MockNeonServer() as neon:
            now = 1_735_000_100.0
            ttl = 60.0
            hdr = {"Neon-Connection-String": neon.dsn}

            # Node A acquires Bot 1 lease (id=1)
            st, r = _http_json(neon.url, {"query": CAS_LEASE_SQL, "params": [1, "node-a", now, now - ttl]}, headers=hdr)
            self.assertEqual(st, 200)
            self.assertEqual(r["rows"], [{"leader_id": "node-a"}])

            # Rival Node B attempts id=1 while lease is fresh -> CAS returns []
            st2, r2 = _http_json(
                neon.url,
                {"query": CAS_LEASE_SQL, "params": [1, "node-b", now + 10.0, now + 10.0 - ttl]},
                headers=hdr,
            )
            self.assertEqual(st2, 200)
            self.assertEqual(r2["rows"], [])
            self.assertEqual(neon.get_leader(1)["leader_id"], "node-a")

            # Bot 2 (id=2) on Node B acquires independently without interfering with id=1
            st3, r3 = _http_json(
                neon.url,
                {"query": CAS_LEASE_SQL, "params": [2, "bot2-node-b", now + 10.0, now + 10.0 - ttl]},
                headers=hdr,
            )
            self.assertEqual(st3, 200)
            self.assertEqual(r3["rows"], [{"leader_id": "bot2-node-b"}])
            self.assertEqual(neon.get_leader(1)["leader_id"], "node-a")
            self.assertEqual(neon.get_leader(2)["leader_id"], "bot2-node-b")

            # Verify Neon-Connection-String host was recorded WITHOUT credentials
            self.assertTrue(neon.query_log[0].header_info["has_neon_connection_string"])
            self.assertNotIn("testpass", json.dumps(neon.query_log[0].header_info))

    def test_neon_cas_expiry_and_sigterm_lease_release_takeover(self) -> None:
        with MockNeonServer() as neon:
            now = 1_735_000_100.0
            ttl = 30.0
            _http_json(neon.url, {"query": CAS_LEASE_SQL, "params": [1, "node-a", now, now - ttl]})

            # Takeover after TTL expiry succeeds
            later = now + 45.0
            _, r_exp = _http_json(neon.url, {"query": CAS_LEASE_SQL, "params": [1, "node-b", later, later - ttl]})
            self.assertEqual(r_exp["rows"], [{"leader_id": "node-b"}])

            # SIGTERM lease release sets last_heartbeat = 0, allowing immediate takeover by node-c
            _, r_rel = _http_json(neon.url, {"query": RELEASE_LEASE_SQL, "params": [1, "node-b"]})
            self.assertEqual(r_rel["rowCount"], 1)
            self.assertEqual(neon.get_leader(1)["last_heartbeat"], 0.0)

            _, r_take = _http_json(
                neon.url,
                {"query": CAS_LEASE_SQL, "params": [1, "node-c", later + 1.0, later + 1.0 - ttl]},
            )
            self.assertEqual(r_take["rows"], [{"leader_id": "node-c"}])

    def test_neon_500_fault_and_d1_fallback_with_bearer_auth(self) -> None:
        with MockNeonServer() as neon, MockD1Server() as d1:
            neon.set_fault(status_code=503, error_msg="neon_outage")
            st_n, _ = _http_json(neon.url, {"query": "SELECT 1", "params": []})
            self.assertEqual(st_n, 503)

            # D1 rejects missing/wrong Bearer token with 401
            st_unauth, body_unauth = _http_json(
                d1.query_url,
                {"sql": "SELECT 1", "params": []},
                headers={"Authorization": "Bearer WRONG_TOKEN"},
            )
            self.assertEqual(st_unauth, 401)
            self.assertFalse(body_unauth["success"])

            # D1 fallback CAS lease succeeds with valid Bearer token
            now = 1_735_000_500.0
            st_d1, body_d1 = _http_json(
                d1.query_url,
                {"sql": CAS_LEASE_SQL, "params": [2, "bot2-fallback", now, now - 60.0]},
                headers={"Authorization": f"Bearer {DEFAULT_D1_TOKEN}"},
            )
            self.assertEqual(st_d1, 200)
            self.assertTrue(body_d1["success"])
            self.assertEqual(body_d1["result"][0]["results"], [{"leader_id": "bot2-fallback"}])
            self.assertEqual(d1.get_leader(2)["leader_id"], "bot2-fallback")

    def test_neon_information_schema_mdb_tables_and_repeated_pg_params(self) -> None:
        with MockNeonServer() as neon:
            st_info, r_info = _http_json(
                neon.url,
                {"query": "SELECT table_name FROM information_schema.tables WHERE table_schema = current_schema()"},
            )
            self.assertEqual(st_info, 200)
            tbls = {row["table_name"] for row in r_info["rows"]}
            self.assertIn("stolen_media", tbls)
            self.assertIn("cluster_leader", tbls)

            # Repeated $1 + PG casts + IS NOT DISTINCT FROM
            st_ins, _ = _http_json(
                neon.url,
                {
                    "query": (
                        "INSERT INTO ai_permanent_memory (scope, chat_id, user_id, key_fact, created_at) "
                        "SELECT $1::text, $2::bigint, $3::bigint, $4::text, $5::double precision "
                        "WHERE NOT EXISTS (SELECT 1 FROM ai_permanent_memory "
                        "WHERE scope IS NOT DISTINCT FROM $1 AND key_fact IS NOT DISTINCT FROM $4)"
                    ),
                    "params": ["user", 0, 1001, "fact-unique", 1735000000.0],
                },
            )
            self.assertEqual(st_ins, 200)
            rows = neon.exec_direct("SELECT key_fact FROM ai_permanent_memory WHERE user_id = $1", [1001])
            self.assertEqual(len(rows), 1)
            self.assertEqual(rows[0]["key_fact"], "fact-unique")

    def test_bot2_write_audit_allows_id2_and_blocks_id1_and_users(self) -> None:
        with MockNeonServer() as neon:
            # Allowed Bot 2 operations: SELECT, cluster_leader id=2 (literal & parameterized), cfg bot2_*
            _http_json(neon.url, {"query": "SELECT * FROM users LIMIT 1"})
            _http_json(neon.url, {"query": CAS_LEASE_SQL, "params": [2, "b2-node", 100.0, 40.0]})
            _http_json(neon.url, {"query": "INSERT INTO cfg (k, v) VALUES ($1, $2)", "params": ["bot2_pemoji", "on"]})
            self.assertEqual(neon.audit_bot2_writes(), [])

            # Unauthorized Bot 2 writes: cluster_leader id=1, users write, non-bot2 cfg write
            _http_json(neon.url, {"query": CAS_LEASE_SQL, "params": [1, "b2-rogue", 100.0, 40.0]})
            _http_json(neon.url, {"query": "INSERT INTO users (id, u) VALUES ($1, $2)", "params": [99, "bad"]})
            _http_json(neon.url, {"query": "INSERT INTO cfg (k, v) VALUES ($1, $2)", "params": ["status_ai", "off"]})
            violations = bot2_write_audit(neon.query_log)
            self.assertEqual(len(violations), 3)

    def test_mock_llm_text_tool_calls_and_req_a_prompt_leakage_assertion(self) -> None:
        with MockLlmServer() as llm:
            # Script a tool_call response (Req B) followed by a final text response
            llm.enqueue_tool_calls([{"name": "list_9router_skills", "arguments": {}}])
            llm.enqueue_text_reply("لیست اسکیل‌های ۹روتر آماده است.")

            st1, r1 = _http_json(
                f"{llm.base_url}/chat/completions",
                {
                    "model": "mock-llm-1",
                    "messages": [
                        {"role": "system", "content": "You are an assistant for User B."},
                        {"role": "user", "content": "اسکیل‌های 9router رو لیست کن"},
                    ],
                },
            )
            self.assertEqual(st1, 200)
            self.assertEqual(
                r1["choices"][0]["message"]["tool_calls"][0]["function"]["name"],
                "list_9router_skills",
            )

            # Req A assertion: zero leakage passes when User A's secret is absent
            llm.assert_no_prompt_leakage(["ALPHA-777", "BETA-999"])
            llm.assert_prompt_contains(["User B", "9router"])

            # Req A negative assertion: raises AssertionError when forbidden string IS present
            st2, r2 = _http_json(
                f"{llm.base_url}/chat/completions",
                {
                    "model": "mock-llm-1",
                    "messages": [{"role": "user", "content": "leaked context ALPHA-777"}],
                },
            )
            self.assertEqual(st2, 200)
            self.assertIn("۹روتر", r2["choices"][0]["message"]["content"])
            with self.assertRaises(AssertionError):
                llm.assert_no_prompt_leakage(["ALPHA-777"])

    def test_mock_llm_matcher_and_fault_injection(self) -> None:
        with MockLlmServer(default_reply="default") as llm:
            llm.add_matcher(
                lambda req: "9router" in req.full_text.lower(),
                lambda req: make_text_completion("matched-9router-skill"),
            )
            llm.set_fault(status_code=503, error_msg="upstream_overload", fail_count=1)

            st_err, err_body = _http_json(
                f"{llm.base_url}/chat/completions",
                {"model": "mock-llm-1", "messages": [{"role": "user", "content": "9router combo"}]},
            )
            self.assertEqual(st_err, 503)
            self.assertIn("upstream_overload", err_body["error"]["message"])

            st_ok, ok_body = _http_json(
                f"{llm.base_url}/chat/completions",
                {"model": "mock-llm-1", "messages": [{"role": "user", "content": "9router combo"}]},
            )
            self.assertEqual(st_ok, 200)
            self.assertEqual(ok_body["choices"][0]["message"]["content"], "matched-9router-skill")



# ---------------------------------------------------------------------------
# 3. Legacy Python bot.db Fixture Tests
# ---------------------------------------------------------------------------


class TestLegacyPythonDbFixture(unittest.TestCase):
    def test_legacy_pre_alter_traps_and_req_a_seed_rows(self) -> None:
        with tempfile.TemporaryDirectory(prefix="amir_fixture_test_") as td:
            db_path = Path(td) / "legacy_bot.db"
            summary = create_legacy_python_db(db_path, mode="legacy_pre_alter")
            self.assertEqual(summary["tables_created"], 50)
            self.assertEqual(summary["indexes_created"], 21)  # idx_challenges_st awaits ALTER

            conn = sqlite3.connect(str(db_path))
            try:
                user_cols = {r[1] for r in conn.execute("PRAGMA table_info(users)").fetchall()}
                self.assertEqual(user_cols, {"id", "u", "s", "b"})

                sm_cols = {r[1] for r in conn.execute("PRAGMA table_info(stolen_media)").fetchall()}
                self.assertNotIn("ocr", sm_cols)
                self.assertNotIn("vfid", sm_cols)

                gw_cols = {r[1] for r in conn.execute("PRAGMA table_info(group_warns)").fetchall()}
                self.assertIn("warns_count", gw_cols)

                # Req A legacy mixed-user & passive group_chat chatter seeded
                passive = conn.execute(
                    "SELECT COUNT(*) FROM ai_chat_memory WHERE chat_id = ? AND role = 'group_chat'",
                    (FAKE_GROUP_ID,),
                ).fetchone()[0]
                self.assertEqual(passive, 1)

                # core_decision_enabled intentionally omitted so Rust defaults it to "off"
                cde = conn.execute("SELECT v FROM cfg WHERE k = 'core_decision_enabled'").fetchone()
                self.assertIsNone(cde)
            finally:
                conn.close()

            # Unmigrated legacy_pre_alter MUST fail post-migration schema parity check!
            chk = check_sqlite_schema_parity(db_path)
            self.assertFalse(chk.passed)
            self.assertIn("users", chk.metrics["missing_column_tables"])
            self.assertIn("stolen_media", chk.metrics["missing_column_tables"])
            self.assertEqual(chk.metrics["missing_indexes_count"], 1)

    def test_python_full_passes_50_table_22_index_schema_parity(self) -> None:
        with tempfile.TemporaryDirectory(prefix="amir_full_test_") as td:
            db_path = Path(td) / "full_bot.db"
            summary = create_legacy_python_db(db_path, mode="python_full")
            self.assertEqual(summary["tables_created"], len(ALL_SQLITE_TABLES))
            self.assertEqual(summary["indexes_created"], len(ALL_22_INDEXES))

            chk = check_sqlite_schema_parity(db_path)
            self.assertTrue(chk.passed, msg=f"Expected pass, errors={chk.errors}")

    def test_make_python_db_cli_runs_cleanly(self) -> None:
        with tempfile.TemporaryDirectory(prefix="amir_cli_fixture_") as td:
            out_db = Path(td) / "cli_bot.db"
            proc = subprocess.run(
                [sys.executable, str(REPO_ROOT / "e2e_tests" / "fixtures" / "make_python_db.py"), str(out_db), "--mode", "python_full", "--verify"],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, msg=proc.stderr)
            payload = json.loads(proc.stdout)
            self.assertTrue(payload["verification"]["passed"])


# ---------------------------------------------------------------------------
# 4. Parity & Hygiene Checker Positive + Negative Tests
# ---------------------------------------------------------------------------


class TestParityChecks(unittest.TestCase):
    def test_app_py_gate_positive_and_negative_cases(self) -> None:
        with tempfile.TemporaryDirectory(prefix="amir_app_gate_") as td:
            root = Path(td)

            # Negative 1: < 20,000 bytes
            small = root / "small_app.py"
            small.write_text("_PAYLOAD = b'abc'\n", encoding="utf-8")
            r_small = check_app_py_gate(small)
            self.assertFalse(r_small.passed)

            # Negative 2: >= 20,000 bytes but missing telebot / _PAYLOAD
            no_marker = root / "nomarker_app.py"
            no_marker.write_text("# " + ("x" * 21_000) + "\n", encoding="utf-8")
            self.assertFalse(check_app_py_gate(no_marker).passed)

            # Negative 3: >= 20,000 bytes with _PAYLOAD but SyntaxError
            bad_syn = root / "badsyn_app.py"
            bad_syn.write_text("def broken(:\n_PAYLOAD = '" + ("a" * 21_000) + "'\n", encoding="utf-8")
            self.assertFalse(check_app_py_gate(bad_syn).passed)

            # Positive: valid >= 20,000 byte dual-mode bootstrapper with _PAYLOAD + os.execv + sha256
            good = root / "good_app.py"
            good.write_text(
                "import hashlib, os\n"
                "def _run(path):\n"
                "    _ = hashlib.sha256(b'ok').hexdigest()\n"
                "    if False: os.execv(path, [path])\n"
                "_PAYLOAD = '" + ("A" * 21_000) + "'\n",
                encoding="utf-8",
            )
            self.assertTrue(check_app_py_gate(good, require_bootstrapper=False).passed)
            self.assertTrue(check_app_py_gate(good, require_bootstrapper=True).passed)

    def test_zero_secrets_positive_and_negative_redacted_reporting(self) -> None:
        with tempfile.TemporaryDirectory(prefix="amir_sec_test_") as td:
            root = Path(td)
            clean = root / "clean.py"
            clean.write_text(
                'TOKEN = "123456:TEST_TOKEN_ONLY"\n'
                'DSN = "postgres://testuser:testpass@127.0.0.1:5432/mock"\n',
                encoding="utf-8",
            )
            res_ok = check_zero_secrets(root, include_git_hygiene=False)
            self.assertTrue(res_ok.passed, msg=res_ok.errors)

            # Programmatically construct synthetic fake secrets so no raw literal lives in test source
            fake_gh = "ghp_" + ("Ab12Cd34Ef" * 3)  # parity-test-synthetic-fixture
            fake_tg = "998877665:AA" + ("ZyXwVuTs1234567890" * 2)  # parity-test-synthetic-fixture
            dirty = root / "dirty.txt"
            dirty.write_text(f"pat = {fake_gh}\ntg = {fake_tg}\n", encoding="utf-8")

            res_bad = check_zero_secrets(root, include_git_hygiene=False)
            self.assertFalse(res_bad.passed)
            self.assertGreaterEqual(len(res_bad.errors), 2)
            # CRITICAL: checker MUST NEVER echo raw matched secret values in details or errors!
            combined_report = res_bad.details + "\n" + "\n".join(res_bad.errors)
            self.assertNotIn(fake_gh, combined_report)
            self.assertNotIn(fake_tg, combined_report)

    def test_no_ai_provider_names_positive_and_negative(self) -> None:
        clean_notes = "نسخه ۱۰.۰.۰: بازنویسی کامل با هسته بومی سریع، رفع باگ تفکیک حافظه گروه‌ها و بهبود پایداری کلاستر."
        self.assertTrue(check_no_ai_provider_names(clean_notes).passed)

        leaky_notes = "نسخه ۱۰: اضافه شدن پشتیبانی از Gemini-2.5 و OpenAI GPT-4o با OpenRouter."
        bad = check_no_ai_provider_names(leaky_notes)
        self.assertFalse(bad.passed)
        self.assertGreaterEqual(len(bad.errors), 3)

    def test_static_musl_binary_rejects_non_elf_and_dynamic_elf(self) -> None:
        with tempfile.TemporaryDirectory(prefix="amir_bin_test_") as td:
            fake_txt = Path(td) / "not_a_binary"
            fake_txt.write_text("#!/bin/sh\necho hi\n", encoding="utf-8")
            fake_txt.chmod(0o755)
            r_txt = check_static_musl_binary(fake_txt)
            self.assertFalse(r_txt.passed)

        # System python3 interpreter is a real dynamically-linked ELF -> MUST FAIL static musl gate!
        r_dyn = check_static_musl_binary(Path(sys.executable).resolve())
        self.assertFalse(r_dyn.passed, msg="Dynamically linked ELF must fail static musl check")

    def test_9router_skills_parity_negative_and_positive_synthetic_repo(self) -> None:
        with tempfile.TemporaryDirectory(prefix="amir_9r_test_") as td:
            root = Path(td)
            # Negative: empty dir fails
            self.assertFalse(check_9router_skills_parity(root).passed)

            # Create synthetic valid 9Router skill asset + Rust module + ai.rs wiring
            skill_md = root / "assets" / "skills" / "9router" / "9router" / "SKILL.md"
            skill_md.parent.mkdir(parents=True, exist_ok=True)
            skill_md.write_text("# 9Router Skill\n" + ("Routing guide content. " * 20), encoding="utf-8")

            src_dir = root / "src"
            src_dir.mkdir(parents=True, exist_ok=True)
            (src_dir / "skills_9router.rs").write_text(
                'pub struct RouterSkill { pub slug: &\'static str, pub content: &\'static str }\n'
                'const SKILL_0: &str = include_str!("../assets/skills/9router/9router/SKILL.md");\n'
                'pub fn all_skills() -> &\'static [RouterSkill] { &[] }\n'
                'pub fn match_relevant_skills(_q: &str, _n: usize) -> Vec<&\'static RouterSkill> { vec![] }\n'
                'pub fn get_skill(_s: &str) -> Option<&\'static RouterSkill> { None }\n',
                encoding="utf-8",
            )
            (src_dir / "ai.rs").write_text(
                'const TOOLS: &[&str] = &["list_9router_skills", "read_9router_skill"];\n',
                encoding="utf-8",
            )
            res_ok = check_9router_skills_parity(root)
            self.assertTrue(res_ok.passed, msg=res_ok.errors)

            # Adding an unembedded second skill file MUST cause parity check to fail
            orphan = root / "assets" / "skills" / "9router" / "extra" / "SKILL.md"
            orphan.parent.mkdir(parents=True, exist_ok=True)
            orphan.write_text("# Unembedded Extra Skill\n" + ("Extra content. " * 20), encoding="utf-8")
            res_orphan = check_9router_skills_parity(root)
            self.assertFalse(res_orphan.passed)

    def test_rust_source_parity_detects_missing_items_in_empty_src(self) -> None:
        with tempfile.TemporaryDirectory(prefix="amir_src_test_") as td:
            src_dir = Path(td) / "src"
            src_dir.mkdir()
            (src_dir / "main.rs").write_text('fn main() { println!("stub"); }\n', encoding="utf-8")
            checks = check_rust_source_parity(src_dir)
            self.assertFalse(checks["tables_and_indexes"].passed)
            self.assertFalse(checks["slash_commands"].passed)
            self.assertFalse(checks["agent_tools"].passed)
            self.assertFalse(checks["req_a_memory_static"].passed)


# ---------------------------------------------------------------------------
# 5. Harness End-to-End Subprocess Lifecycle Tests
# ---------------------------------------------------------------------------

_DUMMY_BOT_SCRIPT = textwrap.dedent(
    """\
    import json, os, signal, sys, time, urllib.request

    TG = os.environ["TG_API_BASE"].rstrip("/")
    TOK = os.environ["BOT_TOKEN"]
    NEON = os.environ["NEON_HTTP_URL"]
    HOST = os.environ["HOST_INSTANCE_ID"]
    LEAK_MODE = os.environ.get("E2E_FORCE_LEAK", "0") == "1"

    running = True
    def _on_term(signum, frame):
        global running
        running = False

    signal.signal(signal.SIGTERM, _on_term)
    signal.signal(signal.SIGINT, _on_term)

    def post(url, body):
        req = urllib.request.Request(
            url,
            data=json.dumps(body).encode("utf-8"),
            headers={"Content-Type": "application/json"},
            method="POST",
        )
        with urllib.request.urlopen(req, timeout=5.0) as r:
            return json.loads(r.read().decode("utf-8"))

    # Acquire cluster leader lease id=1
    now = time.time()
    post(NEON, {
        "query": (
            "INSERT INTO cluster_leader (id, leader_id, last_heartbeat) VALUES ($1, $2, $3) "
            "ON CONFLICT (id) DO UPDATE SET leader_id = excluded.leader_id, last_heartbeat = excluded.last_heartbeat "
            "WHERE cluster_leader.leader_id = excluded.leader_id OR cluster_leader.last_heartbeat < $4 "
            "RETURNING leader_id"
        ),
        "params": [1, HOST, now, now - 30.0],
    })

    me = post(f"{TG}/bot{TOK}/getMe", {})
    print(f"READY bot={me['result']['username']}", flush=True)
    if LEAK_MODE:
        print(f"LEAKED={os.environ['AI_API_KEY']}", flush=True)

    offset = 0
    while running:
        resp = post(f"{TG}/bot{TOK}/getUpdates", {"offset": offset, "timeout": 1})
        for upd in resp.get("result", []):
            offset = max(offset, int(upd["update_id"]) + 1)
            msg = upd.get("message") or {}
            if msg.get("text") == "/start":
                post(f"{TG}/bot{TOK}/sendMessage", {
                    "chat_id": msg["chat"]["id"],
                    "text": "خوش آمدید به ربات تست محلی!",
                })
        time.sleep(0.02)

    # Graceful SIGTERM lease release
    post(NEON, {
        "query": "UPDATE cluster_leader SET last_heartbeat = 0 WHERE id = $1 AND leader_id = $2",
        "params": [1, HOST],
    })
    print("SHUTDOWN_CLEAN", flush=True)
    """
)


class TestHarnessEndToEnd(unittest.TestCase):
    def test_workspace_and_safe_env_overrides_all_sensitive_vars(self) -> None:
        with MockTelegramServer() as tg, E2EWorkspace(seed_legacy_mode="legacy_pre_alter") as ws:
            ws_root = ws.root_dir
            self.assertTrue(ws.db_path.is_file())
            ws.pre_seed_cfg({"bot2_enabled": "off"})
            env, secrets = build_safe_env(ws, mock_tg=tg)
            self.assertEqual(env["MTPROTO_OFF"], "1")
            self.assertEqual(env["TG_API_BASE"], tg.base_url)
            self.assertEqual(env["BOT_API_URL"], tg.base_url)
            self.assertEqual(env["BOT_TOKEN"], DEFAULT_BOT1_TOKEN)
            self.assertEqual(env["BOT2_TOKEN"], DEFAULT_BOT2_TOKEN)
            self.assertEqual(env["OWNER_ID"], str(FAKE_OWNER_ID))
            self.assertTrue(all(env[k] for k in ("NEON_DATABASE_URL", "CF_API_TOKEN", "AI_API_KEY", "GITHUB_PAT")))
            self.assertGreaterEqual(len(secrets), 5)
        # Workspace auto-cleaned after context exit
        self.assertFalse(ws_root.exists())

    def test_bot_process_e2e_dummy_bot_lifecycle_and_sigterm_lease_release(self) -> None:
        with ClusterHarness(with_d1=True, with_llm=True) as cluster:
            # Write lightweight stdlib dummy bot script inside a temp dir outside repo
            with tempfile.TemporaryDirectory(prefix="amir_dummy_script_") as sdir:
                script_path = Path(sdir) / "dummy_bot.py"
                script_path.write_text(_DUMMY_BOT_SCRIPT, encoding="utf-8")

                node = cluster.spawn_node(
                    [sys.executable, str(script_path)],
                    host_id="e2e-dummy-1",
                    seed_legacy_mode="legacy_pre_alter",
                )
                ws_root = node.workspace.root_dir
                node.wait_ready(timeout=10.0)
                node.wait_for_log("READY bot=", timeout=5.0)

                # Lease acquired on MockNeonServer
                leader = cluster.mock_neon.get_leader(1)
                self.assertIsNotNone(leader)
                self.assertEqual(leader["leader_id"], "e2e-dummy-1")

                # Inject /start message and wait for bot reply
                cluster.mock_tg.enqueue_update(make_message_update(FAKE_USER_A_ID, FAKE_USER_A_ID, "/start"))
                reply = cluster.mock_tg.wait_for_call("sendMessage", timeout=5.0)
                self.assertEqual(reply.params["chat_id"], FAKE_USER_A_ID)
                self.assertIn("خوش آمدید", reply.params["text"])

                # Send SIGTERM -> graceful clean exit 0 + lease released (last_heartbeat == 0)
                rc = node.stop(sig=signal.SIGTERM, timeout=5.0)
                self.assertEqual(rc, 0, msg=f"stderr={node.stderr_text}")
                self.assertIn("SHUTDOWN_CLEAN", node.stdout_text)
                self.assertEqual(cluster.mock_neon.get_leader(1)["last_heartbeat"], 0.0)
                node.assert_no_secret_leaks()

        self.assertFalse(ws_root.exists())

    def test_bot_process_detects_dummy_secret_leak(self) -> None:
        with ClusterHarness(with_d1=False, with_llm=False) as cluster:
            with tempfile.TemporaryDirectory(prefix="amir_leak_script_") as sdir:
                script_path = Path(sdir) / "dummy_bot.py"
                script_path.write_text(_DUMMY_BOT_SCRIPT, encoding="utf-8")
                node = cluster.spawn_node(
                    [sys.executable, str(script_path)],
                    host_id="e2e-leak-node",
                    extra_env={"E2E_FORCE_LEAK": "1"},
                )
                node.wait_ready(timeout=10.0)
                node.wait_for_log("LEAKED=", timeout=5.0)
                with self.assertRaises(AssertionError):
                    node.assert_no_secret_leaks()
                node.stop(sig=signal.SIGTERM, timeout=5.0)

    def test_run_e2e_cli_fails_loudly_when_binary_missing_for_tier1(self) -> None:
        proc = subprocess.run(
            [sys.executable, str(REPO_ROOT / "e2e_tests" / "run_e2e.py"), "--tier", "1"],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertNotEqual(proc.returncode, 0)
        self.assertIn("--binary", proc.stderr)


if __name__ == "__main__":
    unittest.main()
