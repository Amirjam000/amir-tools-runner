"""Opaque-box E2E & 1:1 parity test suite for amir-tools-runner.

100% Python 3.12 standard-library only and 100% offline (localhost 127.0.0.1
mock servers + dummy tokens). Never contacts live Telegram, Neon, Cloudflare,
GitHub, or AI APIs.
"""

__all__ = [
    "mock_telegram",
    "mock_cloud",
    "parity_checks",
    "harness",
    "run_e2e",
]
