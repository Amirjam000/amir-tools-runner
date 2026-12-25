#!/usr/bin/env python3
"""Isolated temp-workspace process harness & multi-node cluster coordinator.

100% Python 3.12 stdlib-only and 100% offline. Launches compiled Rust binaries
(or lightweight test dummy processes in self-tests) in isolated temp workspaces
pointing strictly at localhost `127.0.0.1` mock servers with dummy credentials,
clean POSIX process-group teardown (`SIGTERM`/`SIGINT`/`SIGKILL`), and automated
secret-leak assertions across stdout, stderr, and Mock Telegram traffic.
"""

from __future__ import annotations

import os
import shutil
import signal
import sqlite3
import subprocess
import tempfile
import threading
import time
from pathlib import Path
from typing import Any, Sequence

from e2e_tests.fixtures.make_python_db import (
    FAKE_OWNER_ID,
    create_legacy_python_db,
)
from e2e_tests.mock_cloud import (
    DEFAULT_D1_ACCOUNT,
    DEFAULT_D1_DB_ID,
    DEFAULT_D1_TOKEN,
    DEFAULT_LLM_KEY,
    MockD1Server,
    MockLlmServer,
    MockNeonServer,
)
from e2e_tests.mock_telegram import (
    DEFAULT_BOT1_TOKEN,
    DEFAULT_BOT1_USERNAME,
    DEFAULT_BOT2_TOKEN,
    DEFAULT_BOT2_USERNAME,
    MockTelegramServer,
)


# ---------------------------------------------------------------------------
# Isolated Workspace
# ---------------------------------------------------------------------------


class E2EWorkspace:
    """Isolated temporary directory outside the repository with optional DB seeding."""

    def __init__(
        self,
        *,
        prefix: str = "amir_e2e_",
        seed_db_from: str | Path | None = None,
        seed_legacy_mode: str | None = None,
        keep_on_error: bool = False,
    ) -> None:
        self._keep_on_error = keep_on_error
        self._tmpdir = tempfile.TemporaryDirectory(prefix=prefix)
        self.root_dir = Path(self._tmpdir.name)
        self.data_dir = self.root_dir / "data"
        self.data_dir.mkdir(parents=True, exist_ok=True)
        self.db_path = self.root_dir / "bot.db"
        self.b2_db_path = self.root_dir / "bot_b2.db"
        self._cleaned = False

        if seed_db_from is not None:
            shutil.copy2(str(seed_db_from), str(self.db_path))
        elif seed_legacy_mode is not None:
            create_legacy_python_db(self.db_path, mode=seed_legacy_mode)

    def pre_seed_cfg(self, kv: dict[str, str], *, db_path: Path | None = None) -> None:
        """Pre-seed SQLite `cfg` table keys before launching the bot binary."""
        target = db_path or self.db_path
        conn = sqlite3.connect(str(target))
        try:
            conn.execute("CREATE TABLE IF NOT EXISTS cfg (k TEXT PRIMARY KEY, v TEXT)")
            for k, v in kv.items():
                conn.execute(
                    "INSERT INTO cfg (k, v) VALUES (?, ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
                    (k, str(v)),
                )
            conn.commit()
        finally:
            conn.close()

    def cleanup(self) -> None:
        if not self._cleaned:
            self._cleaned = True
            self._tmpdir.cleanup()

    def __enter__(self) -> "E2EWorkspace":
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        if exc_type is not None and self._keep_on_error:
            return
        self.cleanup()


# ---------------------------------------------------------------------------
# Safe Offline Environment Builder
# ---------------------------------------------------------------------------


def build_safe_env(
    workspace: E2EWorkspace,
    *,
    mock_tg: MockTelegramServer,
    mock_neon: MockNeonServer | None = None,
    mock_neon_mirror: MockNeonServer | None = None,
    mock_d1: MockD1Server | None = None,
    mock_llm: MockLlmServer | None = None,
    bot_instance: str = "1",
    host_id: str = "e2e-node-1",
    owner_id: int = FAKE_OWNER_ID,
    bot1_token: str = DEFAULT_BOT1_TOKEN,
    bot2_token: str = DEFAULT_BOT2_TOKEN,
    bot1_username: str = DEFAULT_BOT1_USERNAME,
    bot2_username: str = DEFAULT_BOT2_USERNAME,
    use_cwd_default_db: bool = False,
    leader_lease_ttl: int = 5,
    force_leader: bool = False,
    extra_env: dict[str, str] | None = None,
) -> tuple[dict[str, str], list[str]]:
    """Build a 100% offline environment with non-empty dummy overrides for every config var.

    Returns `(env_dict, registered_dummy_secrets)` so `BotProcess.assert_no_secret_leaks()`
    can assert none of the dummy secrets leak unredacted into logs or Telegram messages.
    """
    is_b2 = str(bot_instance).lower() in ("2", "bot2", "b2")
    active_username = bot2_username if is_b2 else bot1_username
    active_db = workspace.b2_db_path if is_b2 else workspace.db_path

    # Explicit non-empty dummy secrets to defeat empty-string production default fallbacks
    dummy_cf_token = mock_d1.api_token if mock_d1 is not None else DEFAULT_D1_TOKEN
    dummy_ai_key = DEFAULT_LLM_KEY
    dummy_bk_ai_key = "TEST_DUMMY_BK_AI_KEY"
    dummy_gemini_key = "TEST_DUMMY_GEMINI_KEY"
    dummy_gh_pat = "TEST_DUMMY_GH_PAT_LOCALONLY"

    ai_base = mock_llm.base_url if mock_llm is not None else f"{mock_tg.base_url}/mock_ai/v1"
    d1_base = mock_d1.base_url if mock_d1 is not None else mock_tg.base_url

    env: dict[str, str] = {
        "PATH": os.environ.get("PATH", "/usr/local/bin:/usr/bin:/bin"),
        "HOME": str(workspace.root_dir),
        "LANG": "C.UTF-8",
        "LC_ALL": "C.UTF-8",
        "RUST_BACKTRACE": "1",
        # Telegram Bot API overrides (both Rust & Python aliases)
        "TG_API_BASE": mock_tg.base_url,
        "BOT_API_URL": mock_tg.base_url,
        # Bot identity
        "BOT_INSTANCE": "2" if is_b2 else "1",
        "BOT_TOKEN": bot1_token,
        "BOT2_TOKEN": bot2_token,
        "BOT_USERNAME": active_username,
        "OWNER_ID": str(owner_id),
        # Cluster identity & lease timing
        "HOST_INSTANCE_ID": host_id,
        "BOT_HOST_ID": host_id,
        "BOT_LEADER_LEASE_TTL": str(leader_lease_ttl),
        "BOT_FORCE_LEADER": "1" if force_leader else "0",
        # Disable live MTProto
        "MTPROTO_OFF": "1",
        # Cloud DB / Neon overrides
        "NEON_DATABASE_URL": mock_neon.dsn if mock_neon is not None else "disabled",
        "NEON_HTTP_URL": mock_neon.url if mock_neon is not None else "disabled",
        "BACKUP_DB_URLS": mock_neon_mirror.dsn if mock_neon_mirror is not None else "disabled",
        "DB_MIRRORS": mock_neon_mirror.dsn if mock_neon_mirror is not None else "disabled",
        "DB_MIRRORS_FILE": str(workspace.root_dir / "nonexistent_mirrors.txt"),
        # Cloudflare D1 / Worker overrides
        "CF_ACCOUNT_ID": mock_d1.account_id if mock_d1 is not None else DEFAULT_D1_ACCOUNT,
        "CF_API_TOKEN": dummy_cf_token,
        "D1_DB_ID": mock_d1.db_id if mock_d1 is not None else DEFAULT_D1_DB_ID,
        "CF_API_BASE": d1_base,
        "D1_API_BASE": d1_base,
        "CF_WORKER_URL": d1_base,
        # AI / OpenAI-compatible mock overrides (all aliases)
        "AI_BASE_URL": ai_base,
        "AI_API_BASE": ai_base,
        "OPENAI_API_BASE": ai_base,
        "BK_AI_BASE_URL": ai_base,
        "AI_API_KEY": dummy_ai_key,
        "BK_AI_API_KEY": dummy_bk_ai_key,
        "AI_MODEL": "mock-llm-1",
        "BK_AI_MODEL": "mock-llm-1",
        "GEMINI_API_KEY": dummy_gemini_key,
        # GitHub / Misc
        "GITHUB_PAT": dummy_gh_pat,
        "GITHUB_TOKEN": dummy_gh_pat,
        "WORKERS": "8",
        "BOT_WORKERS": "8",
    }

    if not use_cwd_default_db:
        env["DATA_DIR"] = str(workspace.data_dir)
        env["DB_PATH"] = str(active_db)

    if extra_env:
        env.update(extra_env)

    registered_secrets = [
        bot1_token.split(":", 1)[-1],
        bot2_token.split(":", 1)[-1],
        dummy_cf_token,
        dummy_ai_key,
        dummy_bk_ai_key,
        dummy_gemini_key,
        dummy_gh_pat,
    ]
    return env, [s for s in registered_secrets if s]


# ---------------------------------------------------------------------------
# BotProcess Lifecycle Manager
# ---------------------------------------------------------------------------


class BotProcess:
    """Manages an isolated bot subprocess with non-blocking log capture & clean teardown."""

    def __init__(
        self,
        command: str | Path | Sequence[str],
        *,
        workspace: E2EWorkspace,
        env: dict[str, str],
        mock_tg: MockTelegramServer,
        token: str | None = None,
        registered_secrets: Sequence[str] = (),
    ) -> None:
        if isinstance(command, (str, Path)):
            self.cmd = [str(command)]
        else:
            self.cmd = [str(x) for x in command]
        self.workspace = workspace
        self.env = dict(env)
        self.mock_tg = mock_tg
        self.token = token or env.get("BOT2_TOKEN" if env.get("BOT_INSTANCE") == "2" else "BOT_TOKEN") or DEFAULT_BOT1_TOKEN
        self.registered_secrets = list(registered_secrets)

        self.proc: subprocess.Popen[str] | None = None
        self._lock = threading.RLock()
        self._log_cond = threading.Condition(self._lock)
        self.stdout_lines: list[str] = []
        self.stderr_lines: list[str] = []
        self._threads: list[threading.Thread] = []

    def start(self) -> "BotProcess":
        if self.proc is not None:
            return self
        self.proc = subprocess.Popen(
            self.cmd,
            cwd=str(self.workspace.root_dir),
            env=self.env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            errors="replace",
            bufsize=1,
            start_new_session=True,
        )
        # start_new_session=True => child pid == its process-group id. Save it now:
        # after the leader is reaped os.getpgid(pid) fails but the group may still hold orphans.
        self._pgid: int | None = self.proc.pid
        t_out = threading.Thread(
            target=self._pump_stream,
            args=(self.proc.stdout, self.stdout_lines),
            name=f"bot-stdout-{self.proc.pid}",
            daemon=True,
        )
        t_err = threading.Thread(
            target=self._pump_stream,
            args=(self.proc.stderr, self.stderr_lines),
            name=f"bot-stderr-{self.proc.pid}",
            daemon=True,
        )
        self._threads = [t_out, t_err]
        t_out.start()
        t_err.start()
        return self

    def _pump_stream(self, stream: Any, dest: list[str]) -> None:
        if stream is None:
            return
        try:
            for line in iter(stream.readline, ""):
                with self._log_cond:
                    dest.append(line.rstrip("\r\n"))
                    self._log_cond.notify_all()
        except ValueError:
            pass
        finally:
            try:
                stream.close()
            except Exception:
                pass

    @property
    def stdout_text(self) -> str:
        with self._lock:
            return "\n".join(self.stdout_lines)

    @property
    def stderr_text(self) -> str:
        with self._lock:
            return "\n".join(self.stderr_lines)

    def wait_for_log(self, substring: str, *, timeout: float = 10.0) -> str:
        deadline = time.monotonic() + timeout
        with self._log_cond:
            while True:
                for ln in self.stdout_lines + self.stderr_lines:
                    if substring in ln:
                        return ln
                rem = deadline - time.monotonic()
                if rem <= 0:
                    raise TimeoutError(
                        f"Timed out after {timeout:.1f}s waiting for log {substring!r}.\n"
                        f"STDOUT:\n{self.stdout_text}\nSTDERR:\n{self.stderr_text}"
                    )
                self._log_cond.wait(timeout=min(rem, 0.2))

    def wait_ready(
        self, *, timeout: float = 15.0, require_get_updates: bool = True
    ) -> None:
        """Wait until the bot has called `getMe` (and optionally `getUpdates`) on MockTelegram."""
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if self.proc is not None and self.proc.poll() is not None:
                raise RuntimeError(
                    f"BotProcess exited prematurely with code {self.proc.returncode}.\n"
                    f"STDOUT:\n{self.stdout_text}\nSTDERR:\n{self.stderr_text}"
                )
            has_get_me = bool(self.mock_tg.get_calls("getMe", token=self.token))
            has_updates = (not require_get_updates) or bool(
                self.mock_tg.get_calls("getUpdates", token=self.token)
            )
            if has_get_me and has_updates:
                return
            time.sleep(0.05)

        seen = [c.method for c in self.mock_tg.get_calls(token=self.token)]
        raise TimeoutError(
            f"BotProcess did not become ready within {timeout:.1f}s (observed TG calls: {seen}).\n"
            f"STDOUT:\n{self.stdout_text}\nSTDERR:\n{self.stderr_text}"
        )

    def read_bot2_pid(self) -> int | None:
        pid_file = self.workspace.root_dir / "bot2.pid"
        if not pid_file.is_file():
            return None
        try:
            return int(pid_file.read_text(encoding="utf-8").strip())
        except ValueError:
            return None

    def wait_for_bot2_spawn(self, *, timeout: float = 35.0) -> int:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            pid = self.read_bot2_pid()
            if pid is not None:
                try:
                    os.kill(pid, 0)
                    if self.mock_tg.get_calls("getMe", token=self.env.get("BOT2_TOKEN", DEFAULT_BOT2_TOKEN)):
                        return pid
                except ProcessLookupError:
                    pass
            time.sleep(0.1)
        raise TimeoutError(f"Bot 2 child process did not spawn within {timeout:.1f}s")

    @staticmethod
    def assert_pid_exits(pid: int, *, timeout: float = 20.0) -> None:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            try:
                os.kill(pid, 0)
            except ProcessLookupError:
                return
            time.sleep(0.1)
        raise AssertionError(f"PID {pid} is still alive after {timeout:.1f}s (orphan process!)")

    def stop(self, *, sig: int = signal.SIGTERM, timeout: float = 10.0) -> int:
        if self.proc is None:
            return 0
        if self.proc.poll() is None:
            try:
                self.proc.send_signal(sig)
            except ProcessLookupError:
                pass
            try:
                self.proc.wait(timeout=timeout)
            except subprocess.TimeoutExpired:
                self._kill_group(signal.SIGKILL)
                self.proc.wait(timeout=5.0)
        rc = self.proc.returncode if self.proc.returncode is not None else -1
        for t in self._threads:
            t.join(timeout=2.0)
        return rc

    def _kill_group(self, sig: int) -> None:
        if self.proc is None:
            return
        pgid = getattr(self, "_pgid", None) or self.proc.pid
        try:
            os.killpg(pgid, sig)
        except ProcessLookupError:
            pass
        except PermissionError:
            try:
                self.proc.kill()
            except ProcessLookupError:
                pass

    def assert_no_secret_leaks(self, *, check_telegram: bool = True) -> None:
        """Fail loudly if any registered dummy secret appears unredacted in logs or outgoing TG calls."""
        if not self.registered_secrets:
            return
        leaks: list[str] = []
        stdout = self.stdout_text
        stderr = self.stderr_text

        for idx, secret in enumerate(self.registered_secrets):
            if secret in stdout:
                leaks.append(f"registered_secret[{idx}] leaked in process STDOUT (len={len(secret)})")
            if secret in stderr:
                leaks.append(f"registered_secret[{idx}] leaked in process STDERR (len={len(secret)})")

        if check_telegram:
            for call in self.mock_tg.get_calls(token=self.token):
                if call.method.lower() not in ("getupdates", "getme"):
                    blob = " ".join(str(v) for v in call.params.values() if v is not None)
                    for idx, secret in enumerate(self.registered_secrets):
                        if secret in blob:
                            leaks.append(
                                f"registered_secret[{idx}] leaked in outgoing Telegram {call.method} (len={len(secret)})"
                            )

        if leaks:
            raise AssertionError("Secret leak(s) detected:\n  - " + "\n  - ".join(leaks))

    def cleanup(self) -> None:
        if self.proc is not None:
            if self.proc.poll() is None:
                self.stop(sig=signal.SIGTERM, timeout=5.0)
            # Ensure no lingering children remain in the session process group
            self._kill_group(signal.SIGKILL)
            for t in self._threads:
                t.join(timeout=2.0)

    def __enter__(self) -> "BotProcess":
        return self.start()

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.cleanup()


# ---------------------------------------------------------------------------
# ClusterHarness (Single-Node & Multi-Node Failover / Split-Brain Coordinator)
# ---------------------------------------------------------------------------


class ClusterHarness:
    """Coordinates MockTelegram + MockNeon (+ mirror) + MockD1 + MockLlm + 1..N BotProcesses."""

    def __init__(
        self,
        *,
        with_neon_mirror: bool = False,
        with_d1: bool = True,
        with_llm: bool = True,
        strict_tg_utf16: bool = True,
        strict_tg_html: bool = False,
    ) -> None:
        self.mock_tg = MockTelegramServer(
            strict_utf16_limit=strict_tg_utf16,
            strict_html=strict_tg_html,
        )
        self.mock_neon = MockNeonServer()
        self.mock_neon_mirror = MockNeonServer() if with_neon_mirror else None
        self.mock_d1 = MockD1Server() if with_d1 else None
        self.mock_llm = MockLlmServer() if with_llm else None
        self._workspaces: list[E2EWorkspace] = []
        self._nodes: list[BotProcess] = []

    def start(self) -> "ClusterHarness":
        self.mock_tg.start()
        self.mock_neon.start()
        if self.mock_neon_mirror is not None:
            self.mock_neon_mirror.start()
        if self.mock_d1 is not None:
            self.mock_d1.start()
        if self.mock_llm is not None:
            self.mock_llm.start()
        return self

    def spawn_node(
        self,
        command: str | Path | Sequence[str],
        *,
        host_id: str,
        bot_instance: str = "1",
        seed_legacy_mode: str | None = None,
        seed_db_from: str | Path | None = None,
        pre_seed_cfg: dict[str, str] | None = None,
        leader_lease_ttl: int = 4,
        force_leader: bool = False,
        use_cwd_default_db: bool = False,
        extra_env: dict[str, str] | None = None,
    ) -> BotProcess:
        ws = E2EWorkspace(
            prefix=f"amir_e2e_{host_id}_",
            seed_db_from=seed_db_from,
            seed_legacy_mode=seed_legacy_mode,
        )
        if pre_seed_cfg:
            is_b2 = str(bot_instance).lower() in ("2", "bot2", "b2")
            ws.pre_seed_cfg(pre_seed_cfg, db_path=ws.b2_db_path if is_b2 else ws.db_path)

        env, secrets = build_safe_env(
            ws,
            mock_tg=self.mock_tg,
            mock_neon=self.mock_neon,
            mock_neon_mirror=self.mock_neon_mirror,
            mock_d1=self.mock_d1,
            mock_llm=self.mock_llm,
            bot_instance=bot_instance,
            host_id=host_id,
            leader_lease_ttl=leader_lease_ttl,
            force_leader=force_leader,
            use_cwd_default_db=use_cwd_default_db,
            extra_env=extra_env,
        )
        node = BotProcess(
            command,
            workspace=ws,
            env=env,
            mock_tg=self.mock_tg,
            registered_secrets=secrets,
        )
        self._workspaces.append(ws)
        self._nodes.append(node)
        node.start()
        return node

    def stop(self) -> None:
        for node in reversed(self._nodes):
            try:
                node.cleanup()
            except Exception:
                pass
        self._nodes.clear()

        for ws in reversed(self._workspaces):
            try:
                ws.cleanup()
            except Exception:
                pass
        self._workspaces.clear()

        if self.mock_llm is not None:
            self.mock_llm.stop()
        if self.mock_d1 is not None:
            self.mock_d1.stop()
        if self.mock_neon_mirror is not None:
            self.mock_neon_mirror.stop()
        self.mock_neon.stop()
        self.mock_tg.stop()

    def __enter__(self) -> "ClusterHarness":
        return self.start()

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.stop()
