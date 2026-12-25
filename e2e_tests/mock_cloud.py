#!/usr/bin/env python3
"""100% stdlib, 100% offline localhost Mock Cloud & LLM servers.

Includes:
- `SqlEngine`: Thread-safe SQLite 3.45.1 backend with PostgreSQL -> SQLite
  translation (`$1..$N` repeated-safe expansion, `%s` -> `?`, casts stripped,
  `information_schema.tables` emulation, `IS NOT DISTINCT FROM` -> `IS`,
  multi-column `ALTER TABLE ... ADD COLUMN IF NOT EXISTS`) supporting genuine
  atomic CAS `INSERT ... ON CONFLICT (id) DO UPDATE ... WHERE ... RETURNING`.
- `MockNeonServer`: Localhost `POST /sql` Neon Serverless HTTPS mock with
  12 `MDB_TABLES` + `cluster_leader` (`id=1` & `id=2`) + `cluster_nodes`,
  redacted `Neon-Connection-String` host recording, query audit log, and fault
  injection.
- `MockD1Server`: Localhost `POST /client/v4/accounts/<acct>/d1/database/<db>/query`
  Cloudflare D1 HTTP API mock with Bearer auth check, `cluster_leader`
  (including `version_hash`), 6 `D1BK_TABLES`, query audit log, and fault
  injection.
- `MockLlmServer`: Localhost OpenAI-compatible `POST /v1/chat/completions` &
  `POST /chat/completions` server that captures EVERY prompt/message payload
  (critical for Req A zero-leakage assertions and Req B 9Router skill
  prompt-injection / `tool_calls` assertions) with scripted & matcher-based
  responses and fault injection.
- `bot2_write_audit`: Verifies Bot 2 ONLY performs reads, `cluster_leader`
  `id = 2` operations, or `cfg` writes for `bot2_*` keys.
"""

from __future__ import annotations

import http.server
import json
import re
import sqlite3
import threading
import time
import urllib.parse
from dataclasses import dataclass, field
from typing import Any, Callable

DEFAULT_D1_ACCOUNT = "test-cf-acct"
DEFAULT_D1_DB_ID = "test-d1-db"
DEFAULT_D1_TOKEN = "TEST_DUMMY_CF_TOKEN"
DEFAULT_LLM_KEY = "TEST_DUMMY_AI_KEY"

MDB_TABLES: tuple[str, ...] = (
    "users",
    "cfg",
    "ai_models",
    "ai_permanent_memory",
    "group_settings",
    "challenges",
    "challenge_participants",
    "hosting_tokens",
    "feedbacks",
    "appeals",
    "ghost_banned_users",
    "stolen_media",
)

D1BK_TABLES: tuple[str, ...] = (
    "users",
    "cfg",
    "ai_models",
    "ai_permanent_memory",
    "challenges",
    "feedbacks",
)

_PG_PARAM_RE = re.compile(r"\$(\d+)")
_PG_CAST_RE = re.compile(
    r"::\s*(?:double\s+precision|character\s+varying|text|bigint|integer|int|real|boolean|bool|numeric|jsonb?)\b",
    re.IGNORECASE,
)
_READ_SQL_RE = re.compile(r"^\s*(?:SELECT|WITH|SHOW|PRAGMA|EXPLAIN)\b", re.IGNORECASE)
_ALTER_ADD_COL_RE = re.compile(
    r"^\s*ALTER\s+TABLE\s+(?:IF\s+EXISTS\s+)?([A-Za-z_][A-Za-z0-9_]*)\s+(ADD\s+COLUMN\s+.+)$",
    re.IGNORECASE | re.DOTALL,
)
_SINGLE_ADD_COL_RE = re.compile(
    r"ADD\s+COLUMN\s+(?:IF\s+NOT\s+EXISTS\s+)?([A-Za-z_][A-Za-z0-9_]*)\s+([^,]+)",
    re.IGNORECASE,
)


class _QuietThreadingHTTPServer(http.server.ThreadingHTTPServer):
    daemon_threads = True
    allow_reuse_address = True


# ---------------------------------------------------------------------------
# Audit & Fault Dataclasses
# ---------------------------------------------------------------------------


@dataclass
class RecordedSqlCall:
    timestamp: float
    service: str  # "neon" | "d1"
    method: str
    path: str
    sql: str
    params: list[Any]
    header_info: dict[str, Any]
    status_code: int
    rows_returned: int
    error: str = ""


@dataclass
class RecordedLlmRequest:
    timestamp: float
    path: str
    model: str
    messages: list[dict[str, Any]]
    tools: list[dict[str, Any]]
    raw_body: dict[str, Any]
    full_text: str


@dataclass
class _CloudFault:
    status_code: int | None = None
    error_msg: str = "mock_cloud_fault"
    error_code: int = 7500
    success_false: bool = False
    drop_connection: bool = False
    delay_sec: float = 0.0
    remaining: int = -1  # -1 means persistent until cleared


# ---------------------------------------------------------------------------
# Bot 2 Write Audit Helper
# ---------------------------------------------------------------------------


def _is_bot2_write_allowed(sql: str, params: list[Any]) -> bool:
    """Mirror exact `CloudDb::bot2_write_blocked` contract (returns True if ALLOWED)."""
    if _READ_SQL_RE.match(sql):
        return True

    upper = sql.upper()

    # Allowed: cluster_leader writes ONLY targeting id = 2 (literal OR params[0] == 2)
    if "CLUSTER_LEADER" in upper:
        has_lit_2 = bool(
            re.search(r"VALUES\s*\(\s*2\s*,", upper)
            or re.search(r"\bID\s*=\s*2\b", upper)
        )
        has_lit_1 = bool(
            re.search(r"VALUES\s*\(\s*1\s*,", upper)
            or re.search(r"\bID\s*=\s*1\b", upper)
        )
        if has_lit_1:
            return False
        if has_lit_2:
            return True
        if params:
            first = params[0]
            if isinstance(first, int) and not isinstance(first, bool) and first == 2:
                return True
            if isinstance(first, str) and first.strip() == "2":
                return True
        return False

    # Allowed: cfg writes ONLY for bot2_* keys
    if re.search(r"\bINTO\s+CFG\b|\bUPDATE\s+CFG\b|\bFROM\s+CFG\b", upper):
        for p in params:
            if isinstance(p, str) and p.startswith("bot2_"):
                return True
        if re.search(r"'bot2_[^']*'", sql):
            return True
        return False

    return False


def bot2_write_audit(query_log: list[RecordedSqlCall]) -> list[RecordedSqlCall]:
    """Return any SQL calls in `query_log` that violate Bot 2 write restrictions."""
    return [call for call in query_log if not _is_bot2_write_allowed(call.sql, call.params)]


# ---------------------------------------------------------------------------
# Thread-Safe SQLite 3.45.1 Engine with PG -> SQLite Translation
# ---------------------------------------------------------------------------


class SqlEngine:
    """Thread-safe in-memory SQLite engine emulating Neon PG & D1 SQL."""

    def __init__(self, *, d1_mode: bool = False) -> None:
        self.d1_mode = d1_mode
        self._lock = threading.RLock()
        self._conn = sqlite3.connect(":memory:", check_same_thread=False)
        self._conn.row_factory = sqlite3.Row
        self._init_default_schema()

    def close(self) -> None:
        with self._lock:
            self._conn.close()

    def _init_default_schema(self) -> None:
        leader_ddl = (
            """
            CREATE TABLE IF NOT EXISTS cluster_leader (
                id INTEGER PRIMARY KEY,
                leader_id TEXT,
                last_heartbeat REAL,
                version_hash TEXT DEFAULT ''
            )
            """
            if self.d1_mode
            else """
            CREATE TABLE IF NOT EXISTS cluster_leader (
                id INTEGER PRIMARY KEY,
                leader_id TEXT,
                last_heartbeat REAL
            )
            """
        )
        ddls = [
            leader_ddl,
            """
            CREATE TABLE IF NOT EXISTS cluster_nodes (
                node_id TEXT PRIMARY KEY,
                node_name TEXT,
                last_heartbeat INTEGER,
                is_leader INTEGER DEFAULT 0,
                host_id TEXT,
                hostname TEXT,
                last_seen REAL,
                ip TEXT DEFAULT '',
                latency REAL DEFAULT 0,
                started_at REAL DEFAULT 0
            )
            """,
            """
            CREATE TABLE IF NOT EXISTS users (
                id INTEGER PRIMARY KEY,
                u TEXT,
                s INTEGER DEFAULT 0,
                b INTEGER DEFAULT 0,
                last_spin INTEGER DEFAULT 0,
                selected_ai_model TEXT DEFAULT ''
            )
            """,
            "CREATE TABLE IF NOT EXISTS cfg (k TEXT PRIMARY KEY, v TEXT)",
            """
            CREATE TABLE IF NOT EXISTS ai_models (
                id TEXT PRIMARY KEY,
                display_name TEXT,
                latency REAL,
                is_active INTEGER DEFAULT 1,
                last_tested REAL
            )
            """,
            """
            CREATE TABLE IF NOT EXISTS ai_permanent_memory (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                scope TEXT,
                chat_id INTEGER,
                user_id INTEGER,
                key_fact TEXT,
                created_at REAL,
                uses INTEGER DEFAULT 0,
                last_used REAL DEFAULT 0
            )
            """,
            """
            CREATE TABLE IF NOT EXISTS group_settings (
                chat_id INTEGER PRIMARY KEY,
                title TEXT,
                username TEXT DEFAULT '',
                owner_id INTEGER DEFAULT 0,
                is_active INTEGER DEFAULT 0,
                is_banned INTEGER DEFAULT 0,
                ai_group_enabled INTEGER DEFAULT 1,
                last_active REAL DEFAULT 0
            )
            """,
            """
            CREATE TABLE IF NOT EXISTS challenges (
                id TEXT PRIMARY KEY,
                creator_id INTEGER,
                creator_name TEXT,
                title TEXT,
                winners_count INTEGER DEFAULT 1,
                status TEXT DEFAULT 'active',
                created_at TEXT,
                result TEXT,
                channel TEXT DEFAULT '',
                target_participants INTEGER DEFAULT 0,
                auto_draw_time REAL DEFAULT 0
            )
            """,
            """
            CREATE TABLE IF NOT EXISTS challenge_participants (
                challenge_id TEXT,
                user_id INTEGER,
                username TEXT,
                joined_at TEXT,
                PRIMARY KEY (challenge_id, user_id)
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
            CREATE TABLE IF NOT EXISTS feedbacks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                user_id INTEGER,
                username TEXT,
                msg_id INTEGER,
                text TEXT,
                reply TEXT,
                created_at TEXT,
                status TEXT DEFAULT 'pending'
            )
            """,
            """
            CREATE TABLE IF NOT EXISTS appeals (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                user_id INTEGER,
                username TEXT,
                text TEXT,
                created_at TEXT,
                status TEXT DEFAULT 'pending'
            )
            """,
            """
            CREATE TABLE IF NOT EXISTS ghost_banned_users (
                user_id INTEGER PRIMARY KEY,
                reason TEXT DEFAULT '',
                banned_at INTEGER DEFAULT 0,
                banned_by INTEGER DEFAULT 0
            )
            """,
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
                uses INTEGER DEFAULT 0,
                ocr TEXT DEFAULT '',
                descr TEXT DEFAULT '',
                tags TEXT DEFAULT '',
                tagged INTEGER DEFAULT 0,
                keys TEXT DEFAULT '',
                vmsg INTEGER DEFAULT 0,
                vfid TEXT DEFAULT '',
                PRIMARY KEY (uid, bot)
            )
            """,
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
            CREATE TABLE IF NOT EXISTS group_user_messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                chat_id INTEGER,
                user_id INTEGER,
                msg_id INTEGER,
                created_at INTEGER
            )
            """,
        ]
        with self._lock:
            for ddl in ddls:
                self._conn.execute(ddl)
            self._conn.commit()

    def _translate_sql(self, sql: str, params: list[Any]) -> tuple[str, list[Any]]:
        q = sql.strip().rstrip(";").strip()
        q = _PG_CAST_RE.sub("", q)
        q = re.sub(r"\bIS\s+NOT\s+DISTINCT\s+FROM\b", "IS", q, flags=re.IGNORECASE)
        q = re.sub(r"\bSERIAL\s+PRIMARY\s+KEY\b", "INTEGER PRIMARY KEY AUTOINCREMENT", q, flags=re.IGNORECASE)
        q = re.sub(r"\bDOUBLE\s+PRECISION\b", "REAL", q, flags=re.IGNORECASE)
        q = re.sub(r"\bBIGINT\b", "INTEGER", q, flags=re.IGNORECASE)

        if _PG_PARAM_RE.search(q):
            mapped: list[Any] = []

            def _repl(match: re.Match[str]) -> str:
                idx = int(match.group(1)) - 1
                if idx < 0 or idx >= len(params):
                    raise ValueError(f"SQL parameter ${idx + 1} out of range for {len(params)} params")
                mapped.append(params[idx])
                return "?"

            q = _PG_PARAM_RE.sub(_repl, q)
            return q, mapped

        if "%s" in q:
            q = q.replace("%s", "?")
        return q, list(params)

    def execute(self, sql: str, params: list[Any] | None = None) -> tuple[str, list[dict[str, Any]], int, list[dict[str, Any]]]:
        raw_params = list(params) if params else []
        cleaned = sql.strip().rstrip(";").strip()
        cmd = (cleaned.split(None, 1)[0].upper() if cleaned else "SELECT")

        with self._lock:
            # Emulate PostgreSQL information_schema.tables
            if "information_schema.tables" in cleaned.lower():
                cur = self._conn.execute(
                    "SELECT name AS table_name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name"
                )
                rows = [dict(r) for r in cur.fetchall()]
                fields = [{"name": "table_name", "dataTypeID": 25}]
                return "SELECT", rows, len(rows), fields

            # Handle PostgreSQL multi-column ALTER TABLE ... ADD COLUMN IF NOT EXISTS
            m_alt = _ALTER_ADD_COL_RE.match(cleaned)
            if m_alt and "IF NOT EXISTS" in cleaned.upper():
                tbl = m_alt.group(1)
                add_clause = m_alt.group(2)
                existing_cols = {
                    r[1].lower() for r in self._conn.execute(f"PRAGMA table_info({tbl})").fetchall()
                }
                for m_col in _SINGLE_ADD_COL_RE.finditer(add_clause):
                    col_name = m_col.group(1)
                    col_def = _PG_CAST_RE.sub("", m_col.group(2).strip())
                    col_def = re.sub(r"\bDOUBLE\s+PRECISION\b", "REAL", col_def, flags=re.IGNORECASE)
                    col_def = re.sub(r"\bBIGINT\b", "INTEGER", col_def, flags=re.IGNORECASE)
                    if col_name.lower() not in existing_cols:
                        self._conn.execute(f"ALTER TABLE {tbl} ADD COLUMN {col_name} {col_def}")
                        existing_cols.add(col_name.lower())
                self._conn.commit()
                return "ALTER", [], 0, []

            translated_sql, bound = self._translate_sql(cleaned, raw_params)
            cur = self._conn.execute(translated_sql, bound)
            if cur.description is not None:
                col_names = [d[0] for d in cur.description]
                rows = [dict(r) for r in cur.fetchall()]
                fields = [{"name": name, "dataTypeID": 25} for name in col_names]
                self._conn.commit()
                return cmd, rows, len(rows), fields

            rowcount = cur.rowcount if cur.rowcount is not None and cur.rowcount >= 0 else 0
            self._conn.commit()
            return cmd, [], rowcount, []


# ---------------------------------------------------------------------------
# MockNeonServer
# ---------------------------------------------------------------------------


def _redact_dsn_host(dsn: str) -> str:
    if not dsn:
        return ""
    parsed = urllib.parse.urlsplit(dsn)
    host = parsed.hostname or ""
    port = f":{parsed.port}" if parsed.port else ""
    return f"{host}{port}"


class MockNeonServer:
    """Localhost mock of Neon Serverless HTTPS `/sql` backed by SQLite 3.45.1."""

    def __init__(self, *, strict_conn_header: bool = False) -> None:
        self.strict_conn_header = strict_conn_header
        self.engine = SqlEngine(d1_mode=False)
        self._lock = threading.RLock()
        self.query_log: list[RecordedSqlCall] = []
        self._fault: _CloudFault | None = None
        self._httpd: _QuietThreadingHTTPServer | None = None
        self._thread: threading.Thread | None = None
        self.port: int = 0

    @property
    def url(self) -> str:
        return f"http://127.0.0.1:{self.port}/sql"

    @property
    def base_url(self) -> str:
        return f"http://127.0.0.1:{self.port}"

    @property
    def dsn(self) -> str:
        return f"postgres://testuser:testpass@127.0.0.1:{self.port}/mock_neon"

    def set_fault(
        self,
        *,
        status_code: int | None = None,
        error_msg: str = "mock_neon_unavailable",
        drop_connection: bool = False,
        delay_sec: float = 0.0,
        fail_count: int | None = None,
    ) -> None:
        with self._lock:
            if status_code is None and not drop_connection and delay_sec <= 0:
                self._fault = None
            else:
                self._fault = _CloudFault(
                    status_code=status_code,
                    error_msg=error_msg,
                    drop_connection=drop_connection,
                    delay_sec=delay_sec,
                    remaining=fail_count if fail_count is not None else -1,
                )

    def clear_fault(self) -> None:
        with self._lock:
            self._fault = None

    def clear_log(self) -> None:
        with self._lock:
            self.query_log.clear()

    def exec_direct(self, sql: str, params: list[Any] | None = None) -> list[dict[str, Any]]:
        _cmd, rows, _rc, _fields = self.engine.execute(sql, params)
        return rows

    def get_leader(self, row_id: int = 1) -> dict[str, Any] | None:
        rows = self.exec_direct("SELECT id, leader_id, last_heartbeat FROM cluster_leader WHERE id = $1", [row_id])
        return rows[0] if rows else None

    def seed_leader(self, row_id: int, leader_id: str, last_heartbeat: float) -> None:
        self.exec_direct(
            "INSERT INTO cluster_leader (id, leader_id, last_heartbeat) VALUES ($1, $2, $3) "
            "ON CONFLICT (id) DO UPDATE SET leader_id = excluded.leader_id, last_heartbeat = excluded.last_heartbeat",
            [row_id, leader_id, float(last_heartbeat)],
        )

    def audit_bot2_writes(self) -> list[RecordedSqlCall]:
        with self._lock:
            return bot2_write_audit(list(self.query_log))

    def _consume_fault(self) -> _CloudFault | None:
        with self._lock:
            f = self._fault
            if f is None:
                return None
            snap = _CloudFault(
                status_code=f.status_code,
                error_msg=f.error_msg,
                drop_connection=f.drop_connection,
                delay_sec=f.delay_sec,
                remaining=f.remaining,
            )
            if f.remaining > 0:
                f.remaining -= 1
                if f.remaining == 0:
                    self._fault = None
            return snap

    def start(self) -> "MockNeonServer":
        if self._httpd is not None:
            return self
        srv = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, fmt: str, *args: Any) -> None:
                return

            def _send_json(self, status: int, body: dict[str, Any]) -> None:
                raw = json.dumps(body, ensure_ascii=False).encode("utf-8")
                self.send_response(status)
                self.send_header("Content-Type", "application/json; charset=utf-8")
                self.send_header("Content-Length", str(len(raw)))
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(raw)

            def do_POST(self) -> None:  # noqa: N802
                path = urllib.parse.urlsplit(self.path).path
                if path not in ("/sql", "/neon/sql"):
                    self._send_json(404, {"message": f"Unknown Neon path: {path}", "code": "404"})
                    return

                length = int(self.headers.get("Content-Length", "0") or "0")
                raw = self.rfile.read(length) if length > 0 else b""
                conn_hdr = self.headers.get("Neon-Connection-String", "")
                hdr_info = {
                    "has_neon_connection_string": bool(conn_hdr),
                    "dsn_host": _redact_dsn_host(conn_hdr),
                }

                fault = srv._consume_fault()
                if fault is not None:
                    if fault.delay_sec > 0:
                        time.sleep(fault.delay_sec)
                    if fault.drop_connection:
                        self.close_connection = True
                        return
                    if fault.status_code is not None:
                        self._record(path, "", [], hdr_info, fault.status_code, 0, fault.error_msg)
                        self._send_json(fault.status_code, {"message": fault.error_msg, "code": str(fault.status_code)})
                        return

                if srv.strict_conn_header and not conn_hdr:
                    self._send_json(400, {"message": "Missing Neon-Connection-String header", "code": "400"})
                    return

                try:
                    payload = json.loads(raw.decode("utf-8")) if raw else {}
                    sql = str(payload.get("query", ""))
                    params = payload.get("params") or []
                    if not isinstance(params, list):
                        raise ValueError("params must be a JSON array")
                except Exception as exc:
                    self._record(path, "", [], hdr_info, 400, 0, str(exc))
                    self._send_json(400, {"message": f"Invalid JSON body: {exc}", "code": "42601"})
                    return

                try:
                    cmd, rows, rowcount, fields = srv.engine.execute(sql, params)
                    self._record(path, sql, params, hdr_info, 200, len(rows))
                    self._send_json(
                        200,
                        {
                            "command": cmd,
                            "rowCount": rowcount,
                            "rows": rows,
                            "fields": fields,
                        },
                    )
                except Exception as exc:
                    self._record(path, sql, params, hdr_info, 400, 0, str(exc))
                    self._send_json(400, {"message": str(exc), "code": "42601"})

            def _record(
                self,
                path: str,
                sql: str,
                params: list[Any],
                hdr_info: dict[str, Any],
                status: int,
                rows_n: int,
                error: str = "",
            ) -> None:
                with srv._lock:
                    srv.query_log.append(
                        RecordedSqlCall(
                            timestamp=time.time(),
                            service="neon",
                            method="POST",
                            path=path,
                            sql=sql,
                            params=list(params),
                            header_info=hdr_info,
                            status_code=status,
                            rows_returned=rows_n,
                            error=error,
                        )
                    )

        self._httpd = _QuietThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = int(self._httpd.server_address[1])
        self._thread = threading.Thread(
            target=self._httpd.serve_forever,
            kwargs={"poll_interval": 0.05},
            name=f"mock-neon-{self.port}",
            daemon=True,
        )
        self._thread.start()
        return self

    def stop(self) -> None:
        if self._httpd is not None:
            self._httpd.shutdown()
            self._httpd.server_close()
            self._httpd = None
        if self._thread is not None:
            self._thread.join(timeout=3.0)
            self._thread = None
        self.engine.close()

    def __enter__(self) -> "MockNeonServer":
        return self.start()

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.stop()


# ---------------------------------------------------------------------------
# MockD1Server
# ---------------------------------------------------------------------------

_D1_PATH_RE = re.compile(r"^/client/v4/accounts/([^/]+)/d1/database/([^/]+)/query$")


class MockD1Server:
    """Localhost mock of Cloudflare D1 HTTP API backed by SQLite 3.45.1."""

    def __init__(
        self,
        *,
        account_id: str = DEFAULT_D1_ACCOUNT,
        db_id: str = DEFAULT_D1_DB_ID,
        api_token: str = DEFAULT_D1_TOKEN,
        enforce_auth: bool = True,
    ) -> None:
        self.account_id = account_id
        self.db_id = db_id
        self.api_token = api_token
        self.enforce_auth = enforce_auth
        self.engine = SqlEngine(d1_mode=True)
        self._lock = threading.RLock()
        self.query_log: list[RecordedSqlCall] = []
        self._fault: _CloudFault | None = None
        self._httpd: _QuietThreadingHTTPServer | None = None
        self._thread: threading.Thread | None = None
        self.port: int = 0

    @property
    def base_url(self) -> str:
        return f"http://127.0.0.1:{self.port}"

    @property
    def query_url(self) -> str:
        return f"{self.base_url}/client/v4/accounts/{self.account_id}/d1/database/{self.db_id}/query"

    def set_fault(
        self,
        *,
        status_code: int | None = None,
        success_false: bool = False,
        error_code: int = 7500,
        error_msg: str = "mock_d1_error",
        drop_connection: bool = False,
        delay_sec: float = 0.0,
        fail_count: int | None = None,
    ) -> None:
        with self._lock:
            if status_code is None and not success_false and not drop_connection and delay_sec <= 0:
                self._fault = None
            else:
                self._fault = _CloudFault(
                    status_code=status_code,
                    error_code=error_code,
                    error_msg=error_msg,
                    success_false=success_false,
                    drop_connection=drop_connection,
                    delay_sec=delay_sec,
                    remaining=fail_count if fail_count is not None else -1,
                )

    def clear_fault(self) -> None:
        with self._lock:
            self._fault = None

    def clear_log(self) -> None:
        with self._lock:
            self.query_log.clear()

    def exec_direct(self, sql: str, params: list[Any] | None = None) -> list[dict[str, Any]]:
        _cmd, rows, _rc, _fields = self.engine.execute(sql, params)
        return rows

    def get_leader(self, row_id: int = 1) -> dict[str, Any] | None:
        rows = self.exec_direct(
            "SELECT id, leader_id, last_heartbeat, version_hash FROM cluster_leader WHERE id = ?",
            [row_id],
        )
        return rows[0] if rows else None

    def seed_leader(
        self, row_id: int, leader_id: str, last_heartbeat: float, version_hash: str = ""
    ) -> None:
        self.exec_direct(
            "INSERT INTO cluster_leader (id, leader_id, last_heartbeat, version_hash) VALUES (?, ?, ?, ?) "
            "ON CONFLICT (id) DO UPDATE SET leader_id = excluded.leader_id, "
            "last_heartbeat = excluded.last_heartbeat, version_hash = excluded.version_hash",
            [row_id, leader_id, float(last_heartbeat), version_hash],
        )

    def audit_bot2_writes(self) -> list[RecordedSqlCall]:
        with self._lock:
            return bot2_write_audit(list(self.query_log))

    def _consume_fault(self) -> _CloudFault | None:
        with self._lock:
            f = self._fault
            if f is None:
                return None
            snap = _CloudFault(
                status_code=f.status_code,
                error_code=f.error_code,
                error_msg=f.error_msg,
                success_false=f.success_false,
                drop_connection=f.drop_connection,
                delay_sec=f.delay_sec,
                remaining=f.remaining,
            )
            if f.remaining > 0:
                f.remaining -= 1
                if f.remaining == 0:
                    self._fault = None
            return snap

    def start(self) -> "MockD1Server":
        if self._httpd is not None:
            return self
        srv = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, fmt: str, *args: Any) -> None:
                return

            def _send_json(self, status: int, body: dict[str, Any]) -> None:
                raw = json.dumps(body, ensure_ascii=False).encode("utf-8")
                self.send_response(status)
                self.send_header("Content-Type", "application/json; charset=utf-8")
                self.send_header("Content-Length", str(len(raw)))
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(raw)

            def do_POST(self) -> None:  # noqa: N802
                path = urllib.parse.urlsplit(self.path).path
                m = _D1_PATH_RE.fullmatch(path)
                if not m:
                    self._send_json(
                        404,
                        {
                            "success": False,
                            "errors": [{"code": 404, "message": f"Unknown D1 path: {path}"}],
                            "messages": [],
                            "result": [],
                        },
                    )
                    return

                auth = self.headers.get("Authorization", "")
                hdr_info = {
                    "account_id": m.group(1),
                    "db_id": m.group(2),
                    "has_bearer": auth.startswith("Bearer "),
                }

                if srv.enforce_auth and auth != f"Bearer {srv.api_token}":
                    self._record(path, "", [], hdr_info, 401, 0, "Authentication error")
                    self._send_json(
                        401,
                        {
                            "success": False,
                            "errors": [{"code": 10000, "message": "Authentication error"}],
                            "messages": [],
                            "result": [],
                        },
                    )
                    return

                length = int(self.headers.get("Content-Length", "0") or "0")
                raw = self.rfile.read(length) if length > 0 else b""

                fault = srv._consume_fault()
                if fault is not None:
                    if fault.delay_sec > 0:
                        time.sleep(fault.delay_sec)
                    if fault.drop_connection:
                        self.close_connection = True
                        return
                    if fault.status_code is not None or fault.success_false:
                        st = fault.status_code if fault.status_code is not None else 200
                        self._record(path, "", [], hdr_info, st, 0, fault.error_msg)
                        self._send_json(
                            st,
                            {
                                "success": False,
                                "errors": [{"code": fault.error_code, "message": fault.error_msg}],
                                "messages": [],
                                "result": [],
                            },
                        )
                        return

                try:
                    payload = json.loads(raw.decode("utf-8")) if raw else {}
                    sql = str(payload.get("sql", ""))
                    params = payload.get("params") or []
                    if not isinstance(params, list):
                        raise ValueError("params must be a JSON array")
                except Exception as exc:
                    self._record(path, "", [], hdr_info, 400, 0, str(exc))
                    self._send_json(
                        400,
                        {
                            "success": False,
                            "errors": [{"code": 7400, "message": str(exc)}],
                            "messages": [],
                            "result": [],
                        },
                    )
                    return

                try:
                    cmd, rows, rowcount, _fields = srv.engine.execute(sql, params)
                    self._record(path, sql, params, hdr_info, 200, len(rows))
                    self._send_json(
                        200,
                        {
                            "success": True,
                            "errors": [],
                            "messages": [],
                            "result": [
                                {
                                    "results": rows,
                                    "success": True,
                                    "meta": {
                                        "changed_db": cmd not in ("SELECT", "PRAGMA"),
                                        "changes": rowcount,
                                        "duration": 0.1,
                                        "rows_read": len(rows),
                                        "rows_written": rowcount,
                                    },
                                }
                            ],
                        },
                    )
                except Exception as exc:
                    self._record(path, sql, params, hdr_info, 400, 0, str(exc))
                    self._send_json(
                        400,
                        {
                            "success": False,
                            "errors": [{"code": 7500, "message": str(exc)}],
                            "messages": [],
                            "result": [],
                        },
                    )

            def _record(
                self,
                path: str,
                sql: str,
                params: list[Any],
                hdr_info: dict[str, Any],
                status: int,
                rows_n: int,
                error: str = "",
            ) -> None:
                with srv._lock:
                    srv.query_log.append(
                        RecordedSqlCall(
                            timestamp=time.time(),
                            service="d1",
                            method="POST",
                            path=path,
                            sql=sql,
                            params=list(params),
                            header_info=hdr_info,
                            status_code=status,
                            rows_returned=rows_n,
                            error=error,
                        )
                    )

        self._httpd = _QuietThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = int(self._httpd.server_address[1])
        self._thread = threading.Thread(
            target=self._httpd.serve_forever,
            kwargs={"poll_interval": 0.05},
            name=f"mock-d1-{self.port}",
            daemon=True,
        )
        self._thread.start()
        return self

    def stop(self) -> None:
        if self._httpd is not None:
            self._httpd.shutdown()
            self._httpd.server_close()
            self._httpd = None
        if self._thread is not None:
            self._thread.join(timeout=3.0)
            self._thread = None
        self.engine.close()

    def __enter__(self) -> "MockD1Server":
        return self.start()

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.stop()


# ---------------------------------------------------------------------------
# MockLlmServer (OpenAI-Compatible Chat Completions Mock)
# ---------------------------------------------------------------------------


def make_text_completion(content: str, *, model: str = "mock-llm-1") -> dict[str, Any]:
    return {
        "id": "chatcmpl-mock-1",
        "object": "chat.completion",
        "created": int(time.time()),
        "model": model,
        "choices": [
            {
                "index": 0,
                "message": {"role": "assistant", "content": content},
                "finish_reason": "stop",
            }
        ],
        "usage": {"prompt_tokens": 20, "completion_tokens": 10, "total_tokens": 30},
    }


def make_tool_call_completion(
    tool_calls: list[dict[str, Any]], *, model: str = "mock-llm-1"
) -> dict[str, Any]:
    """Build an OpenAI-compatible `tool_calls` response.

    Each item in `tool_calls` can be either a full OpenAI tool_call dict or a
    shorthand `{"name": "list_9router_skills", "arguments": {...}}`.
    """
    formatted: list[dict[str, Any]] = []
    for idx, tc in enumerate(tool_calls, start=1):
        if "function" in tc:
            formatted.append(tc)
        else:
            args = tc.get("arguments", {})
            args_str = args if isinstance(args, str) else json.dumps(args, ensure_ascii=False)
            formatted.append(
                {
                    "id": tc.get("id", f"call_mock_{idx}"),
                    "type": "function",
                    "function": {"name": tc["name"], "arguments": args_str},
                }
            )
    return {
        "id": "chatcmpl-mock-tool-1",
        "object": "chat.completion",
        "created": int(time.time()),
        "model": model,
        "choices": [
            {
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": None,
                    "tool_calls": formatted,
                },
                "finish_reason": "tool_calls",
            }
        ],
        "usage": {"prompt_tokens": 25, "completion_tokens": 15, "total_tokens": 40},
    }


class MockLlmServer:
    """Localhost OpenAI-compatible LLM mock for Req A & Req B assertions."""

    def __init__(self, *, default_reply: str = "پاسخ تستی مدل محلی.") -> None:
        self.default_reply = default_reply
        self._lock = threading.RLock()
        self._cond = threading.Condition(self._lock)
        self.requests: list[RecordedLlmRequest] = []
        self._scripted_queue: list[dict[str, Any]] = []
        self._matchers: list[tuple[Callable[[RecordedLlmRequest], bool], Callable[[RecordedLlmRequest], dict[str, Any]]]] = []
        self._fault: _CloudFault | None = None
        self._httpd: _QuietThreadingHTTPServer | None = None
        self._thread: threading.Thread | None = None
        self.port: int = 0

    @property
    def base_url(self) -> str:
        return f"http://127.0.0.1:{self.port}/v1"

    @property
    def root_url(self) -> str:
        return f"http://127.0.0.1:{self.port}"

    def enqueue_text_reply(self, text: str) -> None:
        with self._lock:
            self._scripted_queue.append(make_text_completion(text))

    def enqueue_tool_calls(self, tool_calls: list[dict[str, Any]]) -> None:
        with self._lock:
            self._scripted_queue.append(make_tool_call_completion(tool_calls))

    def enqueue_raw_response(self, response: dict[str, Any]) -> None:
        with self._lock:
            self._scripted_queue.append(dict(response))

    def add_matcher(
        self,
        predicate: Callable[[RecordedLlmRequest], bool],
        responder: Callable[[RecordedLlmRequest], dict[str, Any]],
    ) -> None:
        with self._lock:
            self._matchers.append((predicate, responder))

    def set_fault(
        self,
        *,
        status_code: int | None = None,
        error_msg: str = "mock_llm_error",
        drop_connection: bool = False,
        delay_sec: float = 0.0,
        fail_count: int | None = None,
    ) -> None:
        with self._lock:
            if status_code is None and not drop_connection and delay_sec <= 0:
                self._fault = None
            else:
                self._fault = _CloudFault(
                    status_code=status_code,
                    error_msg=error_msg,
                    drop_connection=drop_connection,
                    delay_sec=delay_sec,
                    remaining=fail_count if fail_count is not None else -1,
                )

    def clear_fault(self) -> None:
        with self._lock:
            self._fault = None

    def clear_requests(self) -> None:
        with self._lock:
            self.requests.clear()

    def wait_for_request(
        self,
        *,
        timeout: float = 10.0,
        since_index: int = 0,
        predicate: Callable[[RecordedLlmRequest], bool] | None = None,
    ) -> RecordedLlmRequest:
        deadline = time.monotonic() + timeout
        with self._cond:
            while True:
                for req in self.requests[since_index:]:
                    if predicate is None or predicate(req):
                        return req
                rem = deadline - time.monotonic()
                if rem <= 0:
                    raise TimeoutError(
                        f"Timed out after {timeout:.1f}s waiting for MockLlmServer request (count={len(self.requests)})"
                    )
                self._cond.wait(timeout=min(rem, 0.2))

    def assert_no_prompt_leakage(
        self, forbidden_substrings: list[str] | tuple[str, ...], *, request_index: int = -1
    ) -> None:
        """Req A assertion: fail if any forbidden string appears in the recorded LLM prompt."""
        with self._lock:
            if not self.requests:
                raise AssertionError("MockLlmServer recorded zero requests")
            req = self.requests[request_index]
        leaked = [s for s in forbidden_substrings if s and s in req.full_text]
        if leaked:
            raise AssertionError(
                f"Prompt leakage detected in MockLlmServer request[{request_index}]: "
                f"forbidden tokens found: {leaked!r}"
            )

    def assert_prompt_contains(
        self, expected_substrings: list[str] | tuple[str, ...], *, request_index: int = -1
    ) -> None:
        """Req A / Req B assertion: verify expected context/skill markers appear in prompt."""
        with self._lock:
            if not self.requests:
                raise AssertionError("MockLlmServer recorded zero requests")
            req = self.requests[request_index]
        missing = [s for s in expected_substrings if s and s not in req.full_text]
        if missing:
            raise AssertionError(
                f"Expected substrings missing in MockLlmServer request[{request_index}]: {missing!r}"
            )

    def _consume_fault(self) -> _CloudFault | None:
        with self._lock:
            f = self._fault
            if f is None:
                return None
            snap = _CloudFault(
                status_code=f.status_code,
                error_msg=f.error_msg,
                drop_connection=f.drop_connection,
                delay_sec=f.delay_sec,
                remaining=f.remaining,
            )
            if f.remaining > 0:
                f.remaining -= 1
                if f.remaining == 0:
                    self._fault = None
            return snap

    def _select_response(self, rec: RecordedLlmRequest) -> dict[str, Any]:
        with self._lock:
            if self._scripted_queue:
                return self._scripted_queue.pop(0)
            for pred, responder in self._matchers:
                if pred(rec):
                    return responder(rec)
        return make_text_completion(self.default_reply, model=rec.model or "mock-llm-1")

    def start(self) -> "MockLlmServer":
        if self._httpd is not None:
            return self
        srv = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, fmt: str, *args: Any) -> None:
                return

            def _send_json(self, status: int, body: dict[str, Any]) -> None:
                raw = json.dumps(body, ensure_ascii=False).encode("utf-8")
                self.send_response(status)
                self.send_header("Content-Type", "application/json; charset=utf-8")
                self.send_header("Content-Length", str(len(raw)))
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(raw)

            def do_GET(self) -> None:  # noqa: N802
                path = urllib.parse.urlsplit(self.path).path
                if path in ("/v1/models", "/models"):
                    self._send_json(
                        200,
                        {"object": "list", "data": [{"id": "mock-llm-1", "object": "model"}]},
                    )
                    return
                self._send_json(404, {"error": {"message": f"Unknown GET path: {path}"}})

            def do_POST(self) -> None:  # noqa: N802
                path = urllib.parse.urlsplit(self.path).path
                if path not in ("/v1/chat/completions", "/chat/completions", "/v1beta/chat/completions"):
                    self._send_json(404, {"error": {"message": f"Unknown POST path: {path}"}})
                    return

                length = int(self.headers.get("Content-Length", "0") or "0")
                raw = self.rfile.read(length) if length > 0 else b""

                fault = srv._consume_fault()
                if fault is not None:
                    if fault.delay_sec > 0:
                        time.sleep(fault.delay_sec)
                    if fault.drop_connection:
                        self.close_connection = True
                        return
                    if fault.status_code is not None:
                        self._send_json(
                            fault.status_code,
                            {"error": {"message": fault.error_msg, "type": "mock_error"}},
                        )
                        return

                try:
                    body = json.loads(raw.decode("utf-8")) if raw else {}
                except Exception as exc:
                    self._send_json(400, {"error": {"message": f"Invalid JSON: {exc}"}})
                    return

                messages = body.get("messages") or []
                tools = body.get("tools") or []
                parts: list[str] = []
                for m in messages:
                    if isinstance(m, dict):
                        c = m.get("content")
                        if isinstance(c, str):
                            parts.append(c)
                        elif isinstance(c, list):
                            for item in c:
                                if isinstance(item, dict) and isinstance(item.get("text"), str):
                                    parts.append(item["text"])
                rec = RecordedLlmRequest(
                    timestamp=time.time(),
                    path=path,
                    model=str(body.get("model", "")),
                    messages=list(messages) if isinstance(messages, list) else [],
                    tools=list(tools) if isinstance(tools, list) else [],
                    raw_body=body if isinstance(body, dict) else {},
                    full_text="\n".join(parts),
                )
                with srv._cond:
                    srv.requests.append(rec)
                    srv._cond.notify_all()

                resp = srv._select_response(rec)
                self._send_json(200, resp)

        self._httpd = _QuietThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = int(self._httpd.server_address[1])
        self._thread = threading.Thread(
            target=self._httpd.serve_forever,
            kwargs={"poll_interval": 0.05},
            name=f"mock-llm-{self.port}",
            daemon=True,
        )
        self._thread.start()
        return self

    def stop(self) -> None:
        if self._httpd is not None:
            self._httpd.shutdown()
            self._httpd.server_close()
            self._httpd = None
        if self._thread is not None:
            self._thread.join(timeout=3.0)
            self._thread = None

    def __enter__(self) -> "MockLlmServer":
        return self.start()

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.stop()


# ---------------------------------------------------------------------------
# MockCloudCluster Convenience Coordinator
# ---------------------------------------------------------------------------


class MockCloudCluster:
    """Starts MockNeonServer (primary + optional mirror), MockD1Server, and MockLlmServer."""

    def __init__(self, *, with_mirror: bool = True, with_llm: bool = True) -> None:
        self.neon_primary = MockNeonServer()
        self.neon_mirror = MockNeonServer() if with_mirror else None
        self.d1 = MockD1Server()
        self.llm = MockLlmServer() if with_llm else None

    def start(self) -> "MockCloudCluster":
        self.neon_primary.start()
        if self.neon_mirror is not None:
            self.neon_mirror.start()
        self.d1.start()
        if self.llm is not None:
            self.llm.start()
        return self

    def stop(self) -> None:
        if self.llm is not None:
            self.llm.stop()
        self.d1.stop()
        if self.neon_mirror is not None:
            self.neon_mirror.stop()
        self.neon_primary.stop()

    def env_vars(self) -> dict[str, str]:
        env = {
            "NEON_DATABASE_URL": self.neon_primary.dsn,
            "NEON_HTTP_URL": self.neon_primary.url,
            "BACKUP_DB_URLS": self.neon_mirror.dsn if self.neon_mirror else "disabled",
            "DB_MIRRORS": self.neon_mirror.dsn if self.neon_mirror else "disabled",
            "CF_ACCOUNT_ID": self.d1.account_id,
            "CF_API_TOKEN": self.d1.api_token,
            "D1_DB_ID": self.d1.db_id,
            "CF_API_BASE": self.d1.base_url,
            "D1_API_BASE": self.d1.base_url,
        }
        if self.llm is not None:
            env.update(
                {
                    "AI_BASE_URL": self.llm.base_url,
                    "AI_API_BASE": self.llm.base_url,
                    "OPENAI_API_BASE": self.llm.base_url,
                    "BK_AI_BASE_URL": self.llm.base_url,
                    "AI_API_KEY": DEFAULT_LLM_KEY,
                    "BK_AI_API_KEY": DEFAULT_LLM_KEY,
                }
            )
        return env

    def __enter__(self) -> "MockCloudCluster":
        return self.start()

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.stop()
