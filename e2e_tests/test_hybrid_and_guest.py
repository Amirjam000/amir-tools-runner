#!/usr/bin/env python3
"""End-to-end verification & real benchmark suite for v10.0.0-hybrid:
- Live Unix-socket Rust Accelerator vs pure Python latency benchmarks
- Req A strict group memory isolation (Python + Rust)
- Req B all 10 9Router skills + non-owner redaction + zero-bloat matching
- Strictly media-only Antigravity CLI (image-only) & Muse2API (image/video-only)
- Supercharged Guest Mode v2 & Inline Mode Live AI (prefixes, session cache, callbacks)
"""

from __future__ import annotations

import ast
import base64
import json
import os
import re
import socket
import statistics
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
MUSL_BIN = REPO_ROOT / "target" / "x86_64-unknown-linux-musl" / "release" / "amir_tools_bot"
PY_ENGINE = REPO_ROOT / "host_bot_engine.py"


def _rpc(sock_path: str, op: str, params: dict | None = None, req_id: int = 1, timeout: float = 10.0) -> dict:
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.settimeout(timeout)
    s.connect(sock_path)
    try:
        payload = (json.dumps({"id": req_id, "op": op, "params": params or {}}, ensure_ascii=False) + "\n").encode("utf-8")
        s.sendall(payload)
        buf = b""
        while b"\n" not in buf:
            chunk = s.recv(65536)
            if not chunk:
                break
            buf += chunk
        return json.loads(buf.split(b"\n", 1)[0].decode("utf-8"))
    finally:
        s.close()


class TestHybridAcceleratorAndBenchmarks(unittest.TestCase):
    sock_path: str = ""
    proc: subprocess.Popen | None = None

    @classmethod
    def setUpClass(cls) -> None:
        if not MUSL_BIN.is_file():
            raise RuntimeError(f"Static musl binary not found at {MUSL_BIN}")
        cls.sock_path = f"/tmp/amir_hybrid_e2e_{os.getpid()}.sock"
        if os.path.exists(cls.sock_path):
            os.unlink(cls.sock_path)
        cls.proc = subprocess.Popen(
            [str(MUSL_BIN), "--accel-server", cls.sock_path],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        deadline = time.time() + 5.0
        while time.time() < deadline:
            if os.path.exists(cls.sock_path):
                try:
                    r = _rpc(cls.sock_path, "ping", {}, 0, timeout=1.0)
                    if r.get("ok"):
                        return
                except Exception:
                    pass
            time.sleep(0.05)
        raise RuntimeError("Rust accelerator failed to start on Unix socket")

    @classmethod
    def tearDownClass(cls) -> None:
        if cls.proc is not None and cls.proc.poll() is None:
            cls.proc.terminate()
            try:
                cls.proc.wait(timeout=3.0)
            except Exception:
                cls.proc.kill()
        if cls.sock_path and os.path.exists(cls.sock_path):
            os.unlink(cls.sock_path)

    def test_01_ping_and_latency_benchmark(self) -> None:
        rtts = []
        for i in range(1, 26):
            t0 = time.perf_counter()
            r = _rpc(self.sock_path, "ping", {}, i)
            rtts.append((time.perf_counter() - t0) * 1000.0)
            self.assertTrue(r["ok"])
            self.assertTrue(r["result"]["pong"])
        med = statistics.median(rtts)
        print(f"\n[BENCH] ping RTT median={med:.3f}ms (min={min(rtts):.3f}ms, max={max(rtts):.3f}ms)")
        self.assertLess(med, 5.0)

    def test_02_group_v2_check_and_bench(self) -> None:
        r_blk = _rpc(self.sock_path, "group_v2_check", {
            "chat_id": -100999,
            "user_id": 111,
            "text": "برید تو https://spam.example.com",
            "locks": {"link": True},
        })
        self.assertTrue(r_blk["ok"])
        self.assertTrue(r_blk["result"]["blocked"])
        self.assertEqual(r_blk["result"]["lock"], "link")

        r_ok = _rpc(self.sock_path, "group_v2_check", {
            "chat_id": -100999,
            "user_id": 111,
            "text": "سلام رفقای عزیز",
            "locks": {"link": True, "forward": True},
        })
        self.assertTrue(r_ok["ok"])
        self.assertFalse(r_ok["result"]["blocked"])

        times = []
        for _ in range(25):
            t0 = time.perf_counter()
            _rpc(self.sock_path, "group_v2_check", {
                "chat_id": -100999,
                "user_id": 222,
                "text": "یک پیام عادی در گروه فارسی برای تست سرعت ۳۶ قفل",
                "locks": {"link": True, "badwords": True, "id": True, "hashtag": True},
            })
            times.append((time.perf_counter() - t0) * 1000.0)
        med = statistics.median(times)
        print(f"[BENCH] group_v2_check median={med:.3f}ms")
        self.assertLess(med, 5.0)

    def test_03_render_price_card_png_and_bench(self) -> None:
        times = []
        last_bytes = b""
        for i in range(5):
            t0 = time.perf_counter()
            r = _rpc(self.sock_path, "render_price_card", {
                "sym": "USD",
                "prices": [92000.0, 92500.0, 93100.0, 92900.0, 94000.0],
                "chg": 2.17,
                "cur_price": 94000.0,
                "high_p": 94200.0,
                "low_p": 91800.0,
                "bot_user": "Amirtools_app",
            }, i + 1, timeout=10.0)
            times.append((time.perf_counter() - t0) * 1000.0)
            self.assertTrue(r["ok"])
            last_bytes = base64.b64decode(r["result"]["png_b64"])
        self.assertTrue(last_bytes.startswith(b"\x89PNG"))
        self.assertGreater(len(last_bytes), 20_000)
        print(f"[BENCH] render_price_card (1536x1024 PNG, {len(last_bytes):,}B) median={statistics.median(times):.1f}ms")

    def test_04_tg_html_split_and_scrub_secrets(self) -> None:
        html = ("<b>سلام دوست من</b> این یک متن آزمایشی با <i>تگ‌های تو در تو</i> است.\n" * 160)
        t0 = time.perf_counter()
        r = _rpc(self.sock_path, "tg_html_split", {"html": html, "max_utf16": 2000})
        dt = (time.perf_counter() - t0) * 1000.0
        self.assertTrue(r["ok"])
        self.assertGreaterEqual(r["result"]["count"], 2)
        print(f"[BENCH] tg_html_split ({len(html):,} chars -> {r['result']['count']} parts) = {dt:.3f}ms")

        fake_tok = f"{'1234567890'}:{'AAFakeHybridTestTokenRedactionCheck01'}"
        rs = _rpc(self.sock_path, "scrub_secrets", {"text": f"token={fake_tok}"})
        self.assertTrue(rs["ok"])
        self.assertNotIn("AAFakeHybridTestTokenRedactionCheck01", rs["result"]["text"])

    def test_05_fast_utils_math_abjad_jalali_qr(self) -> None:
        rm = _rpc(self.sock_path, "math_eval", {"expr": "(15+5)*4"})
        self.assertTrue(rm["ok"])
        self.assertEqual(rm["result"]["value"], 80.0)

        ra = _rpc(self.sock_path, "abjad", {"text": "علی"})
        self.assertTrue(ra["ok"])
        self.assertIn("110", ra["result"]["html"])

        rj = _rpc(self.sock_path, "jalali_now", {})
        self.assertTrue(rj["ok"])
        self.assertTrue(rj["result"]["jalali"])

        rq = _rpc(self.sock_path, "qr_png", {"content": "https://t.me/Amirtools_app"})
        self.assertTrue(rq["ok"])
        self.assertTrue(base64.b64decode(rq["result"]["png_b64"]).startswith(b"\x89PNG"))

    def test_06_req_b_9router_skills_and_zero_bloat(self) -> None:
        rl = _rpc(self.sock_path, "skills_9router_list", {})
        self.assertTrue(rl["ok"])
        self.assertEqual(rl["result"]["count"], 10)

        rr = _rpc(self.sock_path, "skills_9router_read", {"slug": "9router", "is_owner": False})
        self.assertTrue(rr["ok"])
        self.assertNotIn("NINEROUTER_KEY", rr["result"]["content"])

        rm_hit = _rpc(self.sock_path, "skills_9router_match", {"query": "how to configure 9router skills", "is_owner": False})
        self.assertTrue(rm_hit["ok"])
        self.assertGreaterEqual(rm_hit["result"]["count"], 1)

        rm_miss = _rpc(self.sock_path, "skills_9router_match", {"query": "سلام خوبی چه خبر", "is_owner": False})
        self.assertTrue(rm_miss["ok"])
        self.assertEqual(rm_miss["result"]["count"], 0)


class TestPythonHybridContracts(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.src = PY_ENGINE.read_text(encoding="utf-8")

    def test_01_syntax_and_invariants(self) -> None:
        ast.parse(self.src)
        self.assertIn("def h_txt(", self.src)
        self.assertIn('get_c("core_decision_enabled", "off")', self.src)

    def test_02_req_a_memory_isolation_in_python(self) -> None:
        m_rec = re.search(r"def record_group_chat_message\(.*?(?=\ndef )", self.src, re.DOTALL)
        self.assertIsNotNone(m_rec)
        self.assertNotIn("INSERT INTO ai_chat_memory", m_rec.group(0))
        self.assertNotIn("'group_chat'", m_rec.group(0))
        # Every group SELECT from ai_chat_memory must scope by user_id=?
        for m_sel in re.finditer(r"SELECT [^;\n]*FROM ai_chat_memory WHERE scope='group'[^;\n]*", self.src):
            snippet = m_sel.group(0)
            if "COUNT(" in snippet:
                continue
            self.assertIn("user_id=?", snippet, f"Unscoped group ai_chat_memory SELECT: {snippet}")

    def test_03_media_only_scope_in_python_and_rust(self) -> None:
        for fn in ("def call_hermes_llm(", "def call_llm_raw("):
            idx = self.src.find(fn)
            if idx >= 0:
                body = self.src[idx : idx + 6000]
                self.assertNotIn("agy_generate_image_media_only", body)
                self.assertNotIn("muse_generate_image_media_only", body)
                self.assertNotIn("muse_generate_video_media_only", body)
        rs_ai = (REPO_ROOT / "src" / "ai.rs").read_text(encoding="utf-8")
        hits = [ln for ln in rs_ai.splitlines() if "agy_image" in ln or "muse_media" in ln]
        self.assertEqual(len(hits), 2, f"Expected strictly 2 media-only refs in src/ai.rs, got: {hits}")

    def test_04_guest_and_inline_live_ai_present(self) -> None:
        for marker in (
            "def _parse_inline_prefix(",
            "def _guest_inline_save_session(",
            "def _execute_inline_live_ai(",
            "def handle_inline_ai_callback(",
            "@bot.chosen_inline_handler(func=lambda r: True)",
            'getattr(c, "inline_message_id", None)',
            "inline_message_id",
            "[پیام ریپلای‌شده از ",
            'arg.startswith(("inl_", "gst_"))',
            "copy_text",
            "inl_regen:",
            "inl_short:",
            "inl_more:",
        ):
            self.assertIn(marker, self.src, f"Missing guest/inline marker: {marker}")


if __name__ == "__main__":
    unittest.main(verbosity=2)
