#!/usr/bin/env python3
"""100% stdlib, 100% offline localhost Mock Telegram Bot API (9.x / 10.x) server.

Binds strictly to 127.0.0.1 on an ephemeral OS-assigned port (port 0).
Supports multi-token routing (Bot 1 & Bot 2), JSON / form-urlencoded /
multipart-form-data decoding, Condition-driven `getUpdates` long-poll wakeup,
stateful chat/member/message/sticker/file registries, fault injection, update
builders, and Telegram UTF-16 + HTML tag balance validators.
"""

from __future__ import annotations

import email.parser
import email.policy
import html as html_mod
import http.server
import json
import re
import threading
import time
import urllib.parse
import zlib
from dataclasses import dataclass, field
from typing import Any, Callable

DEFAULT_BOT1_TOKEN = "123456:TEST_TOKEN_ONLY"
DEFAULT_BOT2_TOKEN = "654321:TEST_BOT2_TOKEN_ONLY"
DEFAULT_BOT1_USERNAME = "test_amir_bot1"
DEFAULT_BOT2_USERNAME = "test_amir_bot2"

_JSON_FORM_FIELDS = frozenset(
    {
        "reply_markup",
        "reply_parameters",
        "permissions",
        "reaction",
        "allowed_updates",
        "commands",
        "options",
        "results",
        "result",
        "checklist",
        "rich_message",
        "custom_emoji_ids",
        "media",
        "link_preview_options",
        "entities",
    }
)

_MEDIA_METHODS: dict[str, str] = {
    "sendphoto": "photo",
    "senddocument": "document",
    "sendvideo": "video",
    "sendaudio": "audio",
    "sendvoice": "voice",
    "sendanimation": "animation",
    "sendsticker": "sticker",
    "sendvideonote": "video_note",
}

_TG_ALLOWED_HTML_TAGS = frozenset(
    {
        "b",
        "strong",
        "i",
        "em",
        "u",
        "ins",
        "s",
        "strike",
        "del",
        "a",
        "code",
        "pre",
        "blockquote",
        "span",
        "tg-spoiler",
        "tg-emoji",
        "tg-time",
    }
)

_TAG_TOKEN_RE = re.compile(r"<(/?)([a-zA-Z][a-zA-Z0-9-]*)(\s[^>]*?)?(/?)>")


# ---------------------------------------------------------------------------
# UTF-16 & Balanced Telegram HTML Validators
# ---------------------------------------------------------------------------


def utf16_len(text: str) -> int:
    """Return length in UTF-16 code units (surrogate-pair accurate for emojis)."""
    return len(text.encode("utf-16-le")) // 2


def tg_visible_utf16_len(html_text: str) -> int:
    """Strip Telegram HTML tags, unescape HTML entities, and measure UTF-16 length."""
    stripped = _TAG_TOKEN_RE.sub("", html_text)
    unescaped = html_mod.unescape(stripped)
    return utf16_len(unescaped)


def validate_telegram_html_balanced(html_text: str) -> tuple[bool, str]:
    """Validate Telegram HTML subset tags are balanced with no dangling/cut tags."""
    # Check for raw unclosed '<' outside valid tag tokens
    pos = 0
    stack: list[str] = []
    for m in _TAG_TOKEN_RE.finditer(html_text):
        between = html_text[pos : m.start()]
        if "<" in between or ">" in between:
            return False, f"Unescaped angle bracket outside tag near offset {pos}"
        pos = m.end()

        is_close = bool(m.group(1))
        tag = m.group(2).lower()
        is_self_close = bool(m.group(4))
        if tag not in _TG_ALLOWED_HTML_TAGS:
            return False, f"Unsupported Telegram HTML tag: <{tag}>"
        if is_self_close:
            continue
        if is_close:
            if not stack:
                return False, f"Unexpected closing tag </{tag}> with empty stack"
            top = stack.pop()
            if top != tag:
                return False, f"Mismatched closing tag </{tag}>; expected </{top}>"
        else:
            stack.append(tag)

    tail = html_text[pos:]
    if "<" in tail or ">" in tail:
        return False, f"Unclosed/dangling angle bracket near offset {pos}"
    if stack:
        return False, f"Unclosed Telegram HTML tags: {stack}"
    return True, ""


# ---------------------------------------------------------------------------
# Data Models
# ---------------------------------------------------------------------------


@dataclass
class RecordedCall:
    timestamp: float
    token: str
    method: str
    params: dict[str, Any]
    files: dict[str, dict[str, Any]]
    status_code: int
    response: dict[str, Any]


@dataclass
class FaultRule:
    status_code: int = 429
    error_code: int = 429
    description: str = "Too Many Requests: retry after 1"
    parameters: dict[str, Any] | None = None
    remaining: int = 1  # -1 means persistent until cleared


@dataclass
class BotState:
    token: str
    bot_id: int
    username: str
    first_name: str
    lock: threading.RLock = field(default_factory=threading.RLock)
    update_cond: threading.Condition = field(init=False)
    call_cond: threading.Condition = field(init=False)
    updates_queue: list[dict[str, Any]] = field(default_factory=list)
    next_update_id: int = 1000
    confirmed_offset: int = 0
    next_message_id: int = 100
    calls: list[RecordedCall] = field(default_factory=list)
    messages: dict[tuple[int, int], dict[str, Any]] = field(default_factory=dict)
    deleted_messages: set[tuple[int, int]] = field(default_factory=set)
    drafts: dict[tuple[int, int], dict[str, Any]] = field(default_factory=dict)
    reactions: list[dict[str, Any]] = field(default_factory=list)
    chat_actions: list[dict[str, Any]] = field(default_factory=list)
    callback_answers: list[dict[str, Any]] = field(default_factory=list)
    inline_answers: list[dict[str, Any]] = field(default_factory=list)
    guest_answers: list[dict[str, Any]] = field(default_factory=list)
    chats: dict[int, dict[str, Any]] = field(default_factory=dict)
    chat_members: dict[tuple[int, int], dict[str, Any]] = field(default_factory=dict)
    pinned_messages: dict[int, int | None] = field(default_factory=dict)
    left_chats: list[int] = field(default_factory=list)
    sticker_sets: dict[str, dict[str, Any]] = field(default_factory=dict)
    custom_emojis: dict[str, dict[str, Any]] = field(default_factory=dict)
    forum_topic_icons: list[dict[str, Any]] = field(default_factory=list)
    my_settings: dict[str, Any] = field(
        default_factory=lambda: {
            "can_read_all_group_messages": True,
            "has_topics_enabled": True,
            "supports_guest_queries": True,
        }
    )
    my_commands: list[dict[str, Any]] = field(default_factory=list)
    files: dict[str, tuple[str, bytes]] = field(default_factory=dict)
    faults: dict[str, list[FaultRule]] = field(default_factory=dict)

    def __post_init__(self) -> None:
        self.update_cond = threading.Condition(self.lock)
        self.call_cond = threading.Condition(self.lock)
        self._seed_default_stickers()

    def _seed_default_stickers(self) -> None:
        sample_stickers = [
            {
                "file_id": f"mock_ce_fire_{self.bot_id}",
                "file_unique_id": f"u_ce_fire_{self.bot_id}",
                "type": "custom_emoji",
                "width": 512,
                "height": 512,
                "is_animated": False,
                "is_video": False,
                "emoji": "🔥",
                "custom_emoji_id": "5310000000001",
            },
            {
                "file_id": f"mock_ce_star_{self.bot_id}",
                "file_unique_id": f"u_ce_star_{self.bot_id}",
                "type": "custom_emoji",
                "width": 512,
                "height": 512,
                "is_animated": False,
                "is_video": False,
                "emoji": "⭐",
                "custom_emoji_id": "5310000000002",
            },
            {
                "file_id": f"mock_ce_spark_{self.bot_id}",
                "file_unique_id": f"u_ce_spark_{self.bot_id}",
                "type": "custom_emoji",
                "width": 512,
                "height": 512,
                "is_animated": False,
                "is_video": False,
                "emoji": "✨",
                "custom_emoji_id": "5310000000003",
            },
        ]
        self.forum_topic_icons = list(sample_stickers)
        for st in sample_stickers:
            self.custom_emojis[st["custom_emoji_id"]] = st
        for pack_name in ("RestrictedEmoji", "TopicIcons", "PersianPack"):
            self.sticker_sets[pack_name] = {
                "name": pack_name,
                "title": pack_name,
                "sticker_type": "custom_emoji",
                "stickers": list(sample_stickers),
            }


def _parse_bot_id(token: str) -> int:
    prefix = token.split(":", 1)[0]
    try:
        return int(prefix)
    except ValueError:
        return abs(hash(token)) % 900_000_000 + 100_000


def _decode_maybe_json(key: str, val: str) -> Any:
    if key in _JSON_FORM_FIELDS:
        try:
            return json.loads(val)
        except (ValueError, TypeError):
            return val
    if val in ("true", "True"):
        return True
    if val in ("false", "False"):
        return False
    if re.fullmatch(r"-?\d+", val):
        try:
            return int(val)
        except ValueError:
            pass
    return val


def _parse_request_payload(
    content_type: str, raw_body: bytes, query_string: str
) -> tuple[dict[str, Any], dict[str, dict[str, Any]]]:
    params: dict[str, Any] = {}
    files: dict[str, dict[str, Any]] = {}

    if query_string:
        for k, vals in urllib.parse.parse_qs(query_string, keep_blank_values=True).items():
            params[k] = _decode_maybe_json(k, vals[-1])

    ct_lower = (content_type or "").lower()
    if "application/json" in ct_lower:
        if raw_body:
            parsed = json.loads(raw_body.decode("utf-8"))
            if isinstance(parsed, dict):
                params.update(parsed)
    elif "multipart/form-data" in ct_lower:
        header_blob = f"Content-Type: {content_type}\r\nMIME-Version: 1.0\r\n\r\n".encode("utf-8")
        msg = email.parser.BytesParser(policy=email.policy.default).parsebytes(header_blob + raw_body)
        if msg.is_multipart():
            for part in msg.iter_parts():
                name = part.get_param("name", header="content-disposition")
                if not name:
                    continue
                filename = part.get_filename()
                payload_bytes = part.get_payload(decode=True) or b""
                if filename is not None:
                    files[name] = {
                        "filename": filename,
                        "content_type": part.get_content_type(),
                        "bytes": payload_bytes,
                        "size": len(payload_bytes),
                    }
                else:
                    text_val = payload_bytes.decode("utf-8", errors="replace")
                    params[name] = _decode_maybe_json(name, text_val)
    elif "application/x-www-form-urlencoded" in ct_lower or raw_body:
        if raw_body:
            decoded = raw_body.decode("utf-8", errors="replace")
            try:
                maybe_json = json.loads(decoded)
                if isinstance(maybe_json, dict):
                    params.update(maybe_json)
                    return params, files
            except ValueError:
                pass
            for k, vals in urllib.parse.parse_qs(decoded, keep_blank_values=True).items():
                params[k] = _decode_maybe_json(k, vals[-1])

    return params, files


# ---------------------------------------------------------------------------
# Update Builder Helpers
# ---------------------------------------------------------------------------


def make_user(
    user_id: int,
    first_name: str = "TestUser",
    username: str | None = None,
    last_name: str | None = None,
    is_bot: bool = False,
) -> dict[str, Any]:
    u: dict[str, Any] = {
        "id": int(user_id),
        "is_bot": bool(is_bot),
        "first_name": first_name,
    }
    if last_name:
        u["last_name"] = last_name
    if username:
        u["username"] = username
    return u


def make_chat(
    chat_id: int,
    chat_type: str | None = None,
    title: str | None = None,
    username: str | None = None,
) -> dict[str, Any]:
    ctype = chat_type or ("private" if chat_id > 0 else "supergroup")
    c: dict[str, Any] = {"id": int(chat_id), "type": ctype}
    if title:
        c["title"] = title
    if username:
        c["username"] = username
    return c


def make_message_update(
    chat_id: int,
    user_id: int,
    text: str | None = None,
    *,
    message_id: int = 1,
    first_name: str = "TestUser",
    username: str | None = "test_user",
    chat_type: str | None = None,
    chat_title: str | None = None,
    reply_to_message: dict[str, Any] | None = None,
    new_chat_members: list[dict[str, Any]] | None = None,
    left_chat_member: dict[str, Any] | None = None,
    caption: str | None = None,
    media: dict[str, Any] | None = None,
    entities: list[dict[str, Any]] | None = None,
    message_thread_id: int | None = None,
    date: int | None = None,
) -> dict[str, Any]:
    msg: dict[str, Any] = {
        "message_id": int(message_id),
        "date": int(date if date is not None else time.time()),
        "chat": make_chat(chat_id, chat_type=chat_type, title=chat_title),
        "from": make_user(user_id, first_name=first_name, username=username),
    }
    if text is not None:
        msg["text"] = text
    if caption is not None:
        msg["caption"] = caption
    if reply_to_message is not None:
        msg["reply_to_message"] = reply_to_message
    if new_chat_members is not None:
        msg["new_chat_members"] = new_chat_members
    if left_chat_member is not None:
        msg["left_chat_member"] = left_chat_member
    if entities is not None:
        msg["entities"] = entities
    if message_thread_id is not None:
        msg["message_thread_id"] = int(message_thread_id)
        msg["is_topic_message"] = True
    if media:
        msg.update(media)
    return {"message": msg}


def make_callback_query_update(
    chat_id: int,
    user_id: int,
    data: str,
    *,
    callback_query_id: str = "cb_mock_1",
    message_id: int = 100,
    message_text: str = "Menu",
    first_name: str = "TestUser",
    username: str | None = "test_user",
    chat_type: str | None = None,
) -> dict[str, Any]:
    user = make_user(user_id, first_name=first_name, username=username)
    msg = {
        "message_id": int(message_id),
        "date": int(time.time()),
        "chat": make_chat(chat_id, chat_type=chat_type),
        "from": user,
        "text": message_text,
    }
    return {
        "callback_query": {
            "id": callback_query_id,
            "from": user,
            "message": msg,
            "chat_instance": f"ci_{chat_id}",
            "data": data,
        }
    }


def make_edited_message_update(
    chat_id: int,
    user_id: int,
    text: str,
    *,
    message_id: int = 1,
    first_name: str = "TestUser",
    username: str | None = "test_user",
) -> dict[str, Any]:
    u = make_message_update(
        chat_id, user_id, text, message_id=message_id, first_name=first_name, username=username
    )
    msg = u["message"]
    msg["edit_date"] = int(time.time())
    return {"edited_message": msg}


def make_channel_post_update(
    chat_id: int,
    text: str,
    *,
    message_id: int = 1,
    title: str = "Test Channel",
    username: str = "test_channel",
) -> dict[str, Any]:
    return {
        "channel_post": {
            "message_id": int(message_id),
            "date": int(time.time()),
            "chat": make_chat(chat_id, chat_type="channel", title=title, username=username),
            "text": text,
        }
    }


def make_my_chat_member_update(
    chat_id: int,
    actor_user_id: int,
    old_status: str,
    new_status: str,
    *,
    bot_id: int = 123456,
    bot_username: str = DEFAULT_BOT1_USERNAME,
) -> dict[str, Any]:
    bot_user = make_user(bot_id, first_name="MockBot", username=bot_username, is_bot=True)
    return {
        "my_chat_member": {
            "chat": make_chat(chat_id),
            "from": make_user(actor_user_id, first_name="Admin"),
            "date": int(time.time()),
            "old_chat_member": {"user": bot_user, "status": old_status},
            "new_chat_member": {"user": bot_user, "status": new_status},
        }
    }


def make_inline_query_update(
    user_id: int,
    query: str,
    *,
    inline_query_id: str = "iq_mock_1",
    offset: str = "",
    first_name: str = "TestUser",
    username: str | None = "test_user",
) -> dict[str, Any]:
    return {
        "inline_query": {
            "id": inline_query_id,
            "from": make_user(user_id, first_name=first_name, username=username),
            "query": query,
            "offset": offset,
        }
    }


def make_poll_update(
    poll_id: str,
    question: str,
    options: list[dict[str, Any]],
    *,
    total_voter_count: int = 1,
    is_closed: bool = False,
    poll_type: str = "quiz",
) -> dict[str, Any]:
    return {
        "poll": {
            "id": poll_id,
            "question": question,
            "options": options,
            "total_voter_count": total_voter_count,
            "is_closed": is_closed,
            "is_anonymous": True,
            "type": poll_type,
            "allows_multiple_answers": False,
        }
    }


def make_widget_query_update(
    user_id: int,
    data: str,
    *,
    widget_query_id: str = "wq_mock_1",
    chat_id: int | None = None,
) -> dict[str, Any]:
    wq: dict[str, Any] = {
        "id": widget_query_id,
        "from": make_user(user_id),
        "data": data,
    }
    if chat_id is not None:
        wq["chat"] = make_chat(chat_id)
    return {"widget_query": wq}


def make_guest_message_update(
    user_id: int,
    text: str,
    *,
    guest_query_id: str = "gq_mock_1",
) -> dict[str, Any]:
    return {
        "guest_message": {
            "guest_query_id": guest_query_id,
            "from": make_user(user_id),
            "text": text,
        }
    }


def make_stopped_generation_update(draft_id: int) -> dict[str, Any]:
    return {"stopped_message_generation": {"draft_id": int(draft_id)}}


# ---------------------------------------------------------------------------
# MockTelegramServer
# ---------------------------------------------------------------------------


class _QuietThreadingHTTPServer(http.server.ThreadingHTTPServer):
    daemon_threads = True
    allow_reuse_address = True


class MockTelegramServer:
    """Thread-safe localhost mock of the Telegram Bot API (9.x / 10.x)."""

    def __init__(
        self,
        *,
        bot1_token: str = DEFAULT_BOT1_TOKEN,
        bot2_token: str = DEFAULT_BOT2_TOKEN,
        bot1_username: str = DEFAULT_BOT1_USERNAME,
        bot2_username: str = DEFAULT_BOT2_USERNAME,
        poll_cap_sec: float = 0.25,
        strict_utf16_limit: bool = True,
        strict_html: bool = False,
        strict_not_modified: bool = False,
    ) -> None:
        self.bot1_token = bot1_token
        self.bot2_token = bot2_token
        self.poll_cap_sec = poll_cap_sec
        self.strict_utf16_limit = strict_utf16_limit
        self.strict_html = strict_html
        self.strict_not_modified = strict_not_modified

        self._bots_lock = threading.RLock()
        self._bots: dict[str, BotState] = {}
        self.register_bot(bot1_token, username=bot1_username, first_name="MockAmirBot1")
        self.register_bot(bot2_token, username=bot2_username, first_name="MockAmirBot2")

        self._httpd: _QuietThreadingHTTPServer | None = None
        self._thread: threading.Thread | None = None
        self.port: int = 0

    @property
    def base_url(self) -> str:
        return f"http://127.0.0.1:{self.port}"

    def register_bot(
        self,
        token: str,
        *,
        username: str | None = None,
        first_name: str = "MockBot",
        bot_id: int | None = None,
    ) -> BotState:
        with self._bots_lock:
            bid = bot_id if bot_id is not None else _parse_bot_id(token)
            uname = username or f"mock_bot_{bid}"
            state = BotState(token=token, bot_id=bid, username=uname, first_name=first_name)
            self._bots[token] = state
            return state

    def get_bot_state(self, token: str | None = None) -> BotState:
        tok = token or self.bot1_token
        with self._bots_lock:
            state = self._bots.get(tok)
            if state is None:
                state = self.register_bot(tok)
            return state

    def start(self) -> "MockTelegramServer":
        if self._httpd is not None:
            return self
        server_ref = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, fmt: str, *args: Any) -> None:  # noqa: D401
                return

            def do_GET(self) -> None:  # noqa: N802
                self._handle("GET")

            def do_POST(self) -> None:  # noqa: N802
                self._handle("POST")

            def _send_bytes(self, status: int, body: bytes, content_type: str) -> None:
                self.send_response(status)
                self.send_header("Content-Type", content_type)
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(body)

            def _send_json(self, status: int, payload: dict[str, Any]) -> None:
                body = json.dumps(payload, ensure_ascii=False).encode("utf-8")
                self._send_bytes(status, body, "application/json; charset=utf-8")

            def _handle(self, http_method: str) -> None:
                parsed = urllib.parse.urlsplit(self.path)
                path = parsed.path

                # File download endpoint: GET /file/bot<token>/<file_path>
                m_file = re.fullmatch(r"/file/bot([^/]+)/(.+)", path)
                if m_file:
                    token, fpath = m_file.group(1), m_file.group(2)
                    data = server_ref._get_file_bytes(token, fpath)
                    if data is None:
                        self._send_json(
                            404,
                            {"ok": False, "error_code": 404, "description": "Not Found: file not found"},
                        )
                    else:
                        self._send_bytes(200, data, "application/octet-stream")
                    return

                # Bot API endpoint: /bot<token>/<method>
                m_api = re.fullmatch(r"/bot([^/]+)/([^/]+)", path)
                if not m_api:
                    self._send_json(
                        404,
                        {"ok": False, "error_code": 404, "description": f"Unknown path: {path}"},
                    )
                    return

                token, method_name = m_api.group(1), m_api.group(2)
                content_len = int(self.headers.get("Content-Length", "0") or "0")
                raw_body = self.rfile.read(content_len) if content_len > 0 else b""
                content_type = self.headers.get("Content-Type", "")
                try:
                    params, files = _parse_request_payload(content_type, raw_body, parsed.query)
                except Exception as exc:
                    self._send_json(
                        400,
                        {"ok": False, "error_code": 400, "description": f"Bad Request: {exc}"},
                    )
                    return

                status, resp = server_ref._dispatch(token, method_name, params, files)
                self._send_json(status, resp)

        self._httpd = _QuietThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = int(self._httpd.server_address[1])
        self._thread = threading.Thread(
            target=self._httpd.serve_forever,
            kwargs={"poll_interval": 0.05},
            name=f"mock-telegram-{self.port}",
            daemon=True,
        )
        self._thread.start()
        return self

    def stop(self) -> None:
        if self._httpd is not None:
            # Wake any sleeping getUpdates long-polls
            with self._bots_lock:
                for st in self._bots.values():
                    with st.update_cond:
                        st.update_cond.notify_all()
            self._httpd.shutdown()
            self._httpd.server_close()
            self._httpd = None
        if self._thread is not None:
            self._thread.join(timeout=3.0)
            self._thread = None

    def __enter__(self) -> "MockTelegramServer":
        return self.start()

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.stop()

    # -----------------------------------------------------------------------
    # Public Test Control & Inspection API
    # -----------------------------------------------------------------------

    def set_chat(
        self,
        chat_id: int,
        *,
        chat_type: str | None = None,
        title: str | None = None,
        username: str | None = None,
        token: str | None = None,
    ) -> dict[str, Any]:
        bot = self.get_bot_state(token)
        chat = make_chat(chat_id, chat_type=chat_type, title=title, username=username)
        with bot.lock:
            bot.chats[int(chat_id)] = chat
        return chat

    def set_chat_member(
        self,
        chat_id: int,
        user_id: int,
        *,
        status: str = "member",
        first_name: str | None = None,
        username: str | None = None,
        is_bot: bool = False,
        token: str | None = None,
        **extra_fields: Any,
    ) -> dict[str, Any]:
        bot = self.get_bot_state(token)
        member: dict[str, Any] = {
            "status": status,
            "user": make_user(
                user_id,
                first_name=first_name or f"User{user_id}",
                username=username,
                is_bot=is_bot,
            ),
        }
        member.update(extra_fields)
        with bot.lock:
            bot.chat_members[(int(chat_id), int(user_id))] = member
        return member

    def register_file(
        self,
        file_id: str,
        data: bytes,
        *,
        file_path: str | None = None,
        token: str | None = None,
    ) -> str:
        bot = self.get_bot_state(token)
        fpath = file_path or f"files/{file_id}"
        with bot.lock:
            bot.files[file_id] = (fpath, bytes(data))
        return fpath

    def inject_fault(
        self,
        method: str,
        *,
        status_code: int = 429,
        error_code: int | None = None,
        description: str = "Too Many Requests: retry after 1",
        parameters: dict[str, Any] | None = None,
        times: int = 1,
        token: str | None = None,
    ) -> None:
        bot = self.get_bot_state(token)
        ec = error_code if error_code is not None else status_code
        params = dict(parameters) if parameters is not None else ({"retry_after": 1} if ec == 429 else None)
        with bot.lock:
            bot.faults.setdefault(method.lower(), []).append(
                FaultRule(
                    status_code=status_code,
                    error_code=ec,
                    description=description,
                    parameters=params,
                    remaining=times,
                )
            )

    def clear_faults(self, method: str | None = None, *, token: str | None = None) -> None:
        bot = self.get_bot_state(token)
        with bot.lock:
            if method is None:
                bot.faults.clear()
            else:
                bot.faults.pop(method.lower(), None)

    def enqueue_update(self, update: dict[str, Any], *, token: str | None = None) -> int:
        bot = self.get_bot_state(token)
        with bot.update_cond:
            upd = dict(update)
            if "update_id" not in upd:
                upd["update_id"] = bot.next_update_id
                bot.next_update_id += 1
            else:
                bot.next_update_id = max(bot.next_update_id, int(upd["update_id"]) + 1)
            bot.updates_queue.append(upd)
            bot.update_cond.notify_all()
            return int(upd["update_id"])

    def get_calls(self, method: str | None = None, *, token: str | None = None) -> list[RecordedCall]:
        bot = self.get_bot_state(token)
        m_low = method.lower() if method else None
        with bot.lock:
            if m_low is None:
                return list(bot.calls)
            return [c for c in bot.calls if c.method.lower() == m_low]

    def clear_calls(self, *, token: str | None = None) -> None:
        bot = self.get_bot_state(token)
        with bot.lock:
            bot.calls.clear()

    def wait_for_call(
        self,
        method: str,
        *,
        token: str | None = None,
        predicate: Callable[[RecordedCall], bool] | None = None,
        timeout: float = 10.0,
        since_index: int = 0,
    ) -> RecordedCall:
        bot = self.get_bot_state(token)
        m_low = method.lower()
        deadline = time.monotonic() + timeout
        with bot.call_cond:
            while True:
                for c in bot.calls[since_index:]:
                    if c.method.lower() == m_low and (predicate is None or predicate(c)):
                        return c
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    seen = [c.method for c in bot.calls[since_index:]]
                    raise TimeoutError(
                        f"Timed out after {timeout:.1f}s waiting for {method} on token {bot.token[:10]}... "
                        f"(observed methods since {since_index}: {seen})"
                    )
                bot.call_cond.wait(timeout=min(remaining, 0.2))

    # -----------------------------------------------------------------------
    # Internal Method Dispatch
    # -----------------------------------------------------------------------

    def _get_file_bytes(self, token: str, fpath: str) -> bytes | None:
        bot = self.get_bot_state(token)
        with bot.lock:
            for _fid, (stored_path, data) in bot.files.items():
                if stored_path == fpath:
                    return data
        if fpath.startswith("files/"):
            return f"mock_synthetic_file:{fpath}".encode("utf-8")
        return None

    def _pop_fault(self, bot: BotState, m_low: str) -> tuple[int, dict[str, Any]] | None:
        with bot.lock:
            rules = bot.faults.get(m_low)
            if not rules:
                return None
            rule = rules[0]
            if rule.remaining > 0:
                rule.remaining -= 1
                if rule.remaining == 0:
                    rules.pop(0)
            payload: dict[str, Any] = {
                "ok": False,
                "error_code": rule.error_code,
                "description": rule.description,
            }
            if rule.parameters:
                payload["parameters"] = dict(rule.parameters)
            return rule.status_code, payload

    def _dispatch(
        self,
        token: str,
        method_name: str,
        params: dict[str, Any],
        files: dict[str, dict[str, Any]],
    ) -> tuple[int, dict[str, Any]]:
        bot = self.get_bot_state(token)
        m_low = method_name.lower()

        fault = self._pop_fault(bot, m_low)
        if fault is not None:
            status, resp = fault
        else:
            status, resp = self._execute_method(bot, m_low, params, files)

        rec = RecordedCall(
            timestamp=time.time(),
            token=token,
            method=method_name,
            params=params,
            files=files,
            status_code=status,
            response=resp,
        )
        with bot.call_cond:
            bot.calls.append(rec)
            bot.call_cond.notify_all()
        return status, resp

    def _ok(self, result: Any) -> tuple[int, dict[str, Any]]:
        return 200, {"ok": True, "result": result}

    def _err(
        self,
        code: int,
        description: str,
        parameters: dict[str, Any] | None = None,
    ) -> tuple[int, dict[str, Any]]:
        body: dict[str, Any] = {"ok": False, "error_code": code, "description": description}
        if parameters:
            body["parameters"] = parameters
        return code, body

    def _bot_user(self, bot: BotState) -> dict[str, Any]:
        return {
            "id": bot.bot_id,
            "is_bot": True,
            "first_name": bot.first_name,
            "username": bot.username,
        }

    def _get_or_default_chat(self, bot: BotState, chat_id: int) -> dict[str, Any]:
        chat = bot.chats.get(chat_id)
        if chat is not None:
            return dict(chat)
        return make_chat(
            chat_id,
            title=None if chat_id > 0 else f"MockGroup_{abs(chat_id)}",
        )

    def _alloc_msg_id(self, bot: BotState) -> int:
        mid = bot.next_message_id
        bot.next_message_id += 1
        return mid

    def _validate_text_payload(self, text: str, parse_mode: str | None) -> tuple[int, dict[str, Any]] | None:
        if self.strict_utf16_limit:
            length = tg_visible_utf16_len(text) if (parse_mode or "").upper() == "HTML" else utf16_len(text)
            if length > 4096:
                return self._err(400, f"Bad Request: message is too long ({length} > 4096 UTF-16)")
        if self.strict_html and (parse_mode or "").upper() == "HTML":
            ok, reason = validate_telegram_html_balanced(text)
            if not ok:
                return self._err(400, f"Bad Request: can't parse entities: {reason}")
        return None

    def _execute_method(
        self,
        bot: BotState,
        m_low: str,
        params: dict[str, Any],
        files: dict[str, dict[str, Any]],
    ) -> tuple[int, dict[str, Any]]:
        # ---- Identity & Webhook ----
        if m_low == "getme":
            with bot.lock:
                res = self._bot_user(bot)
                res.update(
                    {
                        "can_join_groups": True,
                        "can_read_all_group_messages": bool(
                            bot.my_settings.get("can_read_all_group_messages", True)
                        ),
                        "supports_inline_queries": True,
                    }
                )
            return self._ok(res)

        if m_low == "deletewebhook":
            if params.get("drop_pending_updates"):
                with bot.update_cond:
                    bot.updates_queue.clear()
            return self._ok(True)

        # ---- Long-Poll getUpdates ----
        if m_low == "getupdates":
            offset = params.get("offset")
            limit = int(params.get("limit") or 100)
            req_timeout = float(params.get("timeout") or 0)
            allowed = params.get("allowed_updates")
            allowed_set = set(allowed) if isinstance(allowed, list) and allowed else None
            wait_sec = min(max(req_timeout, 0.0), self.poll_cap_sec)
            deadline = time.monotonic() + wait_sec

            with bot.update_cond:
                if offset is not None:
                    off_int = int(offset)
                    bot.confirmed_offset = max(bot.confirmed_offset, off_int)
                    bot.updates_queue = [u for u in bot.updates_queue if int(u["update_id"]) >= off_int]

                def _matching() -> list[dict[str, Any]]:
                    out = []
                    for u in bot.updates_queue:
                        if allowed_set is None:
                            out.append(u)
                        else:
                            if any(k in allowed_set for k in u.keys() if k != "update_id"):
                                out.append(u)
                    return out[:limit]

                matched = _matching()
                while not matched and wait_sec > 0:
                    rem = deadline - time.monotonic()
                    if rem <= 0:
                        break
                    bot.update_cond.wait(timeout=rem)
                    if self._httpd is None:
                        break
                    matched = _matching()

                return self._ok(list(matched))

        # ---- Text Messages & Edits ----
        if m_low == "sendmessage":
            chat_id = int(params.get("chat_id", 0))
            text = str(params.get("text", ""))
            parse_mode = params.get("parse_mode")
            err = self._validate_text_payload(text, parse_mode)
            if err is not None:
                return err
            with bot.lock:
                mid = self._alloc_msg_id(bot)
                msg: dict[str, Any] = {
                    "message_id": mid,
                    "date": int(time.time()),
                    "chat": self._get_or_default_chat(bot, chat_id),
                    "from": self._bot_user(bot),
                    "text": text,
                }
                if params.get("message_thread_id") is not None:
                    msg["message_thread_id"] = int(params["message_thread_id"])
                if params.get("reply_markup") is not None:
                    msg["reply_markup"] = params["reply_markup"]
                bot.messages[(chat_id, mid)] = msg
            return self._ok(msg)

        if m_low == "editmessagetext":
            chat_id = int(params.get("chat_id", 0))
            mid = int(params.get("message_id", 0))
            text = str(params.get("text", ""))
            parse_mode = params.get("parse_mode")
            err = self._validate_text_payload(text, parse_mode)
            if err is not None:
                return err
            with bot.lock:
                existing = bot.messages.get((chat_id, mid))
                if (
                    self.strict_not_modified
                    and existing is not None
                    and existing.get("text") == text
                    and existing.get("reply_markup") == params.get("reply_markup")
                ):
                    return self._err(400, "Bad Request: message is not modified")
                msg = dict(existing) if existing else {
                    "message_id": mid,
                    "date": int(time.time()),
                    "chat": self._get_or_default_chat(bot, chat_id),
                    "from": self._bot_user(bot),
                }
                msg["text"] = text
                msg["edit_date"] = int(time.time())
                if "reply_markup" in params:
                    msg["reply_markup"] = params["reply_markup"]
                bot.messages[(chat_id, mid)] = msg
            return self._ok(msg)

        if m_low == "editmessagecaption":
            chat_id = int(params.get("chat_id", 0))
            mid = int(params.get("message_id", 0))
            with bot.lock:
                existing = bot.messages.get((chat_id, mid))
                msg = dict(existing) if existing else {
                    "message_id": mid,
                    "date": int(time.time()),
                    "chat": self._get_or_default_chat(bot, chat_id),
                    "from": self._bot_user(bot),
                }
                if "caption" in params:
                    msg["caption"] = str(params["caption"])
                if "reply_markup" in params:
                    msg["reply_markup"] = params["reply_markup"]
                bot.messages[(chat_id, mid)] = msg
            return self._ok(msg)

        if m_low == "editmessagereplymarkup":
            chat_id = int(params.get("chat_id", 0))
            mid = int(params.get("message_id", 0))
            with bot.lock:
                existing = bot.messages.get((chat_id, mid))
                msg = dict(existing) if existing else {
                    "message_id": mid,
                    "date": int(time.time()),
                    "chat": self._get_or_default_chat(bot, chat_id),
                    "from": self._bot_user(bot),
                }
                msg["reply_markup"] = params.get("reply_markup")
                bot.messages[(chat_id, mid)] = msg
            return self._ok(msg)

        if m_low == "deletemessage":
            chat_id = int(params.get("chat_id", 0))
            mid = int(params.get("message_id", 0))
            with bot.lock:
                bot.deleted_messages.add((chat_id, mid))
                bot.messages.pop((chat_id, mid), None)
            return self._ok(True)

        if m_low == "answercallbackquery":
            with bot.lock:
                bot.callback_answers.append(dict(params))
            return self._ok(True)

        # ---- Media Sends ----
        if m_low in _MEDIA_METHODS:
            field_name = _MEDIA_METHODS[m_low]
            chat_id = int(params.get("chat_id", 0))
            with bot.lock:
                mid = self._alloc_msg_id(bot)
                uploaded = files.get(field_name)
                if uploaded is not None:
                    fid = f"mock_{field_name}_{mid}"
                    raw = uploaded["bytes"]
                    fname = uploaded.get("filename") or f"{field_name}_{mid}.bin"
                    mime = uploaded.get("content_type") or "application/octet-stream"
                    bot.files[fid] = (f"files/{fid}", raw)
                    size = len(raw)
                else:
                    fid = str(params.get(field_name) or f"mock_{field_name}_{mid}")
                    fname = f"{field_name}_{mid}.bin"
                    mime = "application/octet-stream"
                    size = len(bot.files.get(fid, ("", b""))[1]) or 128

                msg = {
                    "message_id": mid,
                    "date": int(time.time()),
                    "chat": self._get_or_default_chat(bot, chat_id),
                    "from": self._bot_user(bot),
                }
                if field_name == "photo":
                    msg["photo"] = [
                        {
                            "file_id": fid,
                            "file_unique_id": f"u_{fid}",
                            "width": 512,
                            "height": 512,
                            "file_size": size,
                        }
                    ]
                else:
                    msg[field_name] = {
                        "file_id": fid,
                        "file_unique_id": f"u_{fid}",
                        "file_name": fname,
                        "mime_type": mime,
                        "file_size": size,
                    }
                if params.get("caption") is not None:
                    msg["caption"] = str(params["caption"])
                if params.get("reply_markup") is not None:
                    msg["reply_markup"] = params["reply_markup"]
                if params.get("message_thread_id") is not None:
                    msg["message_thread_id"] = int(params["message_thread_id"])
                bot.messages[(chat_id, mid)] = msg
            return self._ok(msg)

        if m_low == "sendmediagroup":
            chat_id = int(params.get("chat_id", 0))
            media_items = params.get("media")
            if not isinstance(media_items, list):
                media_items = []
            msgs = []
            with bot.lock:
                for item in media_items:
                    mid = self._alloc_msg_id(bot)
                    m = {
                        "message_id": mid,
                        "date": int(time.time()),
                        "chat": self._get_or_default_chat(bot, chat_id),
                        "from": self._bot_user(bot),
                        "caption": item.get("caption", "") if isinstance(item, dict) else "",
                    }
                    bot.messages[(chat_id, mid)] = m
                    msgs.append(m)
            return self._ok(msgs)

        # ---- Poll, Dice, Bot API 10.x (Widget, RichMessage, Checklist, Draft) ----
        if m_low == "sendpoll":
            chat_id = int(params.get("chat_id", 0))
            question = str(params.get("question", ""))
            raw_opts = params.get("options") or []
            opts = [
                {"text": o["text"] if isinstance(o, dict) else str(o), "voter_count": 0}
                for o in raw_opts
            ]
            with bot.lock:
                mid = self._alloc_msg_id(bot)
                msg = {
                    "message_id": mid,
                    "date": int(time.time()),
                    "chat": self._get_or_default_chat(bot, chat_id),
                    "from": self._bot_user(bot),
                    "poll": {
                        "id": f"poll_{mid}",
                        "question": question,
                        "options": opts,
                        "total_voter_count": 0,
                        "is_closed": False,
                        "is_anonymous": bool(params.get("is_anonymous", True)),
                        "type": str(params.get("type", "regular")),
                        "allows_multiple_answers": bool(params.get("allows_multiple_answers", False)),
                    },
                }
                bot.messages[(chat_id, mid)] = msg
            return self._ok(msg)

        if m_low == "senddice":
            chat_id = int(params.get("chat_id", 0))
            emoji = str(params.get("emoji") or "🎲")
            with bot.lock:
                mid = self._alloc_msg_id(bot)
                msg = {
                    "message_id": mid,
                    "date": int(time.time()),
                    "chat": self._get_or_default_chat(bot, chat_id),
                    "from": self._bot_user(bot),
                    "dice": {"emoji": emoji, "value": 4},
                }
                bot.messages[(chat_id, mid)] = msg
            return self._ok(msg)

        if m_low == "sendwidget":
            chat_id = int(params.get("chat_id", 0))
            html_str = str(params.get("html", ""))
            html_bytes = html_str.encode("utf-8")
            if not html_bytes or b"\x00" in html_bytes or len(html_bytes) > 32768:
                return self._err(400, "Bad Request: WIDGET_HTML_INVALID")
            if len(zlib.compress(html_bytes, 9)) > 4096:
                return self._err(400, "Bad Request: WIDGET_HTML_INVALID (compressed > 4096)")
            with bot.lock:
                mid = self._alloc_msg_id(bot)
                msg = {
                    "message_id": mid,
                    "date": int(time.time()),
                    "chat": self._get_or_default_chat(bot, chat_id),
                    "from": self._bot_user(bot),
                    "caption": str(params.get("caption", "")),
                    "widget": {"html_len": len(html_bytes), "height": params.get("height")},
                }
                bot.messages[(chat_id, mid)] = msg
            return self._ok(msg)

        if m_low == "sendrichmessage":
            chat_id = int(params.get("chat_id", 0))
            rm = params.get("rich_message") or {}
            html_text = rm.get("html", "") if isinstance(rm, dict) else str(rm)
            with bot.lock:
                mid = self._alloc_msg_id(bot)
                msg = {
                    "message_id": mid,
                    "date": int(time.time()),
                    "chat": self._get_or_default_chat(bot, chat_id),
                    "from": self._bot_user(bot),
                    "text": html_text,
                    "rich_message": rm,
                }
                bot.messages[(chat_id, mid)] = msg
            return self._ok(msg)

        if m_low == "sendchecklist":
            chat_id = int(params.get("chat_id", 0))
            checklist = params.get("checklist") or {}
            with bot.lock:
                mid = self._alloc_msg_id(bot)
                msg = {
                    "message_id": mid,
                    "date": int(time.time()),
                    "chat": self._get_or_default_chat(bot, chat_id),
                    "from": self._bot_user(bot),
                    "checklist": checklist,
                }
                bot.messages[(chat_id, mid)] = msg
            return self._ok(msg)

        if m_low == "sendmessagedraft":
            chat_id = int(params.get("chat_id", 0))
            draft_id = int(params.get("draft_id", 0))
            with bot.lock:
                bot.drafts[(chat_id, draft_id)] = dict(params)
            return self._ok(True)

        if m_low == "sendchataction":
            with bot.lock:
                bot.chat_actions.append(dict(params))
            return self._ok(True)

        if m_low == "setmessagereaction":
            with bot.lock:
                bot.reactions.append(dict(params))
            return self._ok(True)

        # ---- Chat & Moderation APIs ----
        if m_low == "getchat":
            chat_id = int(params.get("chat_id", 0))
            with bot.lock:
                return self._ok(self._get_or_default_chat(bot, chat_id))

        if m_low == "getchatmember":
            chat_id = int(params.get("chat_id", 0))
            user_id = int(params.get("user_id", 0))
            with bot.lock:
                member = bot.chat_members.get((chat_id, user_id))
                if member is None:
                    member = {
                        "status": "member",
                        "user": make_user(user_id, first_name=f"User{user_id}"),
                    }
                return self._ok(dict(member))

        if m_low == "getchatadministrators":
            chat_id = int(params.get("chat_id", 0))
            with bot.lock:
                admins = [
                    dict(m)
                    for (cid, _uid), m in bot.chat_members.items()
                    if cid == chat_id and m.get("status") in ("creator", "administrator")
                ]
            return self._ok(admins)

        if m_low == "getchatmembercount":
            chat_id = int(params.get("chat_id", 0))
            with bot.lock:
                cnt = sum(1 for (cid, _uid) in bot.chat_members if cid == chat_id)
            return self._ok(cnt if cnt > 0 else 5)

        if m_low == "banchatmember":
            chat_id = int(params.get("chat_id", 0))
            user_id = int(params.get("user_id", 0))
            with bot.lock:
                existing = bot.chat_members.get((chat_id, user_id), {})
                user_obj = existing.get("user") or make_user(user_id, first_name=f"User{user_id}")
                bot.chat_members[(chat_id, user_id)] = {
                    "status": "kicked",
                    "user": user_obj,
                    "until_date": params.get("until_date", 0),
                }
            return self._ok(True)

        if m_low == "unbanchatmember":
            chat_id = int(params.get("chat_id", 0))
            user_id = int(params.get("user_id", 0))
            with bot.lock:
                existing = bot.chat_members.get((chat_id, user_id), {})
                user_obj = existing.get("user") or make_user(user_id, first_name=f"User{user_id}")
                bot.chat_members[(chat_id, user_id)] = {"status": "left", "user": user_obj}
            return self._ok(True)

        if m_low == "restrictchatmember":
            chat_id = int(params.get("chat_id", 0))
            user_id = int(params.get("user_id", 0))
            with bot.lock:
                existing = bot.chat_members.get((chat_id, user_id), {})
                user_obj = existing.get("user") or make_user(user_id, first_name=f"User{user_id}")
                bot.chat_members[(chat_id, user_id)] = {
                    "status": "restricted",
                    "user": user_obj,
                    "permissions": params.get("permissions", {}),
                    "until_date": params.get("until_date", 0),
                }
            return self._ok(True)

        if m_low == "promotechatmember":
            chat_id = int(params.get("chat_id", 0))
            user_id = int(params.get("user_id", 0))
            promoted = any(bool(v) for k, v in params.items() if k.startswith("can_"))
            with bot.lock:
                existing = bot.chat_members.get((chat_id, user_id), {})
                user_obj = existing.get("user") or make_user(user_id, first_name=f"User{user_id}")
                member = {
                    "status": "administrator" if promoted else "member",
                    "user": user_obj,
                }
                for k, v in params.items():
                    if k.startswith("can_"):
                        member[k] = bool(v)
                bot.chat_members[(chat_id, user_id)] = member
            return self._ok(True)

        if m_low == "setchatpermissions":
            chat_id = int(params.get("chat_id", 0))
            with bot.lock:
                chat = self._get_or_default_chat(bot, chat_id)
                chat["permissions"] = params.get("permissions", {})
                bot.chats[chat_id] = chat
            return self._ok(True)

        if m_low == "pinchatmessage":
            chat_id = int(params.get("chat_id", 0))
            mid = int(params.get("message_id", 0))
            with bot.lock:
                bot.pinned_messages[chat_id] = mid
            return self._ok(True)

        if m_low == "unpinchatmessage":
            chat_id = int(params.get("chat_id", 0))
            with bot.lock:
                bot.pinned_messages[chat_id] = None
            return self._ok(True)

        if m_low == "leavechat":
            chat_id = int(params.get("chat_id", 0))
            with bot.lock:
                bot.left_chats.append(chat_id)
            return self._ok(True)

        # ---- Stickers / Premium Custom Emojis / Settings / Commands ----
        if m_low == "getstickerset":
            name = str(params.get("name", ""))
            with bot.lock:
                st = bot.sticker_sets.get(name)
                if st is None:
                    st = {
                        "name": name,
                        "title": name,
                        "sticker_type": "custom_emoji",
                        "stickers": list(bot.forum_topic_icons),
                    }
            return self._ok(st)

        if m_low == "getforumtopiciconstickers":
            with bot.lock:
                return self._ok(list(bot.forum_topic_icons))

        if m_low == "getcustomemojistickers":
            ids = params.get("custom_emoji_ids") or []
            out = []
            with bot.lock:
                for ceid in ids:
                    sid = str(ceid)
                    if sid in bot.custom_emojis:
                        out.append(dict(bot.custom_emojis[sid]))
                    else:
                        out.append(
                            {
                                "file_id": f"mock_ce_{sid}",
                                "file_unique_id": f"u_ce_{sid}",
                                "type": "custom_emoji",
                                "width": 512,
                                "height": 512,
                                "is_animated": False,
                                "is_video": False,
                                "emoji": "✨",
                                "custom_emoji_id": sid,
                            }
                        )
            return self._ok(out)

        if m_low == "setmysettings":
            with bot.lock:
                bot.my_settings.update(params)
            return self._ok(True)

        if m_low == "setmycommands":
            cmds = params.get("commands")
            with bot.lock:
                bot.my_commands = list(cmds) if isinstance(cmds, list) else []
            return self._ok(True)

        # ---- Copy / Forward / Files / Inline / Guest ----
        if m_low == "copymessage":
            with bot.lock:
                mid = self._alloc_msg_id(bot)
            return self._ok({"message_id": mid})

        if m_low == "forwardmessage":
            chat_id = int(params.get("chat_id", 0))
            from_chat_id = int(params.get("from_chat_id", 0))
            src_mid = int(params.get("message_id", 0))
            with bot.lock:
                mid = self._alloc_msg_id(bot)
                orig = bot.messages.get((from_chat_id, src_mid), {})
                msg = {
                    "message_id": mid,
                    "date": int(time.time()),
                    "chat": self._get_or_default_chat(bot, chat_id),
                    "from": self._bot_user(bot),
                    "text": orig.get("text", ""),
                    "forward_origin": {
                        "type": "chat",
                        "date": int(time.time()),
                        "sender_chat": self._get_or_default_chat(bot, from_chat_id),
                    },
                }
                bot.messages[(chat_id, mid)] = msg
            return self._ok(msg)

        if m_low == "getfile":
            fid = str(params.get("file_id", ""))
            with bot.lock:
                stored = bot.files.get(fid)
                if stored is None:
                    fpath = f"files/{fid}"
                    data = f"mock_file_content:{fid}".encode("utf-8")
                    bot.files[fid] = (fpath, data)
                else:
                    fpath, data = stored
            return self._ok(
                {
                    "file_id": fid,
                    "file_unique_id": f"u_{fid}",
                    "file_size": len(data),
                    "file_path": fpath,
                }
            )

        if m_low == "answerinlinequery":
            with bot.lock:
                bot.inline_answers.append(dict(params))
            return self._ok(True)

        if m_low == "answerguestquery":
            with bot.lock:
                bot.guest_answers.append(dict(params))
            return self._ok(True)

        return self._err(404, f"Not Found: method {m_low!r} not implemented in mock_telegram")
