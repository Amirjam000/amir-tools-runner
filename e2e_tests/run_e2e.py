#!/usr/bin/env python3
"""Stdlib CLI runner for amir-tools-runner opaque-box E2E & parity tests.

Usage examples:
    python3 e2e_tests/run_e2e.py --tier self -v
    python3 e2e_tests/run_e2e.py --list --tier all
    python3 e2e_tests/run_e2e.py --tier 1 --binary ./target/release/amir_tools_bot -v
    python3 e2e_tests/run_e2e.py --tier all --binary ./amir_tools_bot --require-static-musl --json-report report.json

Integrity rule:
    Tiers 1-4 NEVER fake-pass when `--binary` is missing, non-executable, or
    when a requested tier module is absent on disk; the runner exits non-zero.
"""

from __future__ import annotations

import argparse
import importlib
import json
import os
import re
import sys
import time
import unittest
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parent.parent
if str(REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(REPO_ROOT))

from e2e_tests.parity_checks import check_static_musl_binary  # noqa: E402

TIER_MODULES: dict[str, tuple[str, str]] = {
    "self": ("e2e_tests.test_self_harness", "test_self_harness.py"),
    "1": ("e2e_tests.tier1_features", "tier1_features.py"),
    "2": ("e2e_tests.tier2_boundaries", "tier2_boundaries.py"),
    "3": ("e2e_tests.tier3_pairwise", "tier3_pairwise.py"),
    "4": ("e2e_tests.tier4_workflows", "tier4_workflows.py"),
}


def _resolve_tiers(tier_arg: str) -> list[str]:
    if tier_arg == "all":
        return ["self", "1", "2", "3", "4"]
    return [tier_arg]


def _iter_test_cases(suite: unittest.TestSuite) -> list[unittest.TestCase]:
    cases: list[unittest.TestCase] = []
    for item in suite:
        if isinstance(item, unittest.TestSuite):
            cases.extend(_iter_test_cases(item))
        else:
            cases.append(item)
    return cases


def _matches_filter(test_id: str, pattern: str | None) -> bool:
    if not pattern:
        return True
    try:
        return bool(re.search(pattern, test_id, re.IGNORECASE))
    except re.error:
        return pattern.lower() in test_id.lower()


def _discover_tier_tests(
    tier: str, filter_pattern: str | None
) -> tuple[bool, list[unittest.TestCase], str]:
    """Return `(module_exists, matching_cases, file_path_str)`."""
    mod_name, file_name = TIER_MODULES[tier]
    file_path = REPO_ROOT / "e2e_tests" / file_name
    if not file_path.is_file():
        return False, [], str(file_path)

    mod = importlib.import_module(mod_name)
    loader = unittest.TestLoader()
    suite = loader.loadTestsFromModule(mod)
    cases = [c for c in _iter_test_cases(suite) if _matches_filter(c.id(), filter_pattern)]
    return True, cases, str(file_path)


def _validate_binary(binary_arg: str | None, require_static_musl: bool) -> tuple[bool, Path | None, str]:
    if not binary_arg:
        return False, None, "ERROR: --binary <path> is required to execute Tiers 1-4 (refusing to fake-pass)."
    p = Path(binary_arg).expanduser().resolve()
    if not p.is_file():
        return False, None, f"ERROR: --binary does not exist or is not a regular file: {p}"
    if not os.access(p, os.X_OK):
        return False, None, f"ERROR: --binary is not executable: {p}"
    if require_static_musl:
        chk = check_static_musl_binary(p)
        if not chk.passed:
            return (
                False,
                None,
                f"ERROR: --require-static-musl failed for {p}: {'; '.join(chk.errors)}",
            )
    return True, p, ""


def _build_json_report(
    *,
    tiers: list[str],
    binary: str | None,
    result: unittest.TestResult,
    elapsed_sec: float,
    total_tests: int,
) -> dict[str, Any]:
    return {
        "tiers": tiers,
        "binary": binary,
        "elapsed_sec": round(elapsed_sec, 4),
        "tests_run": result.testsRun,
        "tests_discovered": total_tests,
        "passed": result.wasSuccessful() and result.testsRun > 0,
        "failures": [{"test": t.id(), "traceback": tb} for t, tb in result.failures],
        "errors": [{"test": t.id(), "traceback": tb} for t, tb in result.errors],
        "skipped": [{"test": t.id(), "reason": reason} for t, reason in result.skipped],
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Run amir-tools-runner offline E2E & parity test tiers."
    )
    parser.add_argument(
        "--tier",
        choices=("self", "1", "2", "3", "4", "all"),
        default="all",
        help="Test tier to list or run (default: all)",
    )
    parser.add_argument(
        "--binary",
        default=None,
        help="Path to compiled amir_tools_bot binary (mandatory when running Tiers 1-4)",
    )
    parser.add_argument(
        "--list",
        action="store_true",
        dest="list_only",
        help="List discovered tests without executing them",
    )
    parser.add_argument(
        "-k",
        dest="filter_pattern",
        default=None,
        help="Case-insensitive substring or regex filter on test IDs",
    )
    parser.add_argument(
        "-v",
        "--verbose",
        action="store_true",
        help="Verbose unittest output",
    )
    parser.add_argument(
        "--json-report",
        default=None,
        help="Write structured JSON test report to this path",
    )
    parser.add_argument(
        "--require-static-musl",
        action="store_true",
        help="Fail early unless --binary passes static x86_64-unknown-linux-musl checks",
    )
    args = parser.parse_args(argv)
    tiers = _resolve_tiers(args.tier)

    # ---- Discovery / Listing Mode ----
    if args.list_only:
        total = 0
        for tier in tiers:
            exists, cases, fpath = _discover_tier_tests(tier, args.filter_pattern)
            if not exists:
                print(f"[Tier {tier}] {Path(fpath).name}: 0 tests (not yet implemented)")
                continue
            print(f"[Tier {tier}] {Path(fpath).name}: {len(cases)} tests")
            for c in cases:
                print(f"  - {c.id()}")
            total += len(cases)
        print(f"Total discovered tests across tier(s) {','.join(tiers)}: {total}")
        return 0

    # ---- Execution Mode Validation ----
    needs_binary = any(t in ("1", "2", "3", "4") for t in tiers)
    resolved_binary: Path | None = None
    if needs_binary:
        ok, resolved_binary, err_msg = _validate_binary(args.binary, args.require_static_musl)
        if not ok:
            print(err_msg, file=sys.stderr)
            return 2
        os.environ["AMIR_E2E_BINARY"] = str(resolved_binary)
        os.environ["AMIR_E2E_REQUIRE_STATIC_MUSL"] = "1" if args.require_static_musl else "0"
    elif args.binary:
        # Optional binary supplied even on --tier self; validate if explicitly given
        ok, resolved_binary, err_msg = _validate_binary(args.binary, args.require_static_musl)
        if not ok:
            print(err_msg, file=sys.stderr)
            return 2
        os.environ["AMIR_E2E_BINARY"] = str(resolved_binary)

    all_cases: list[unittest.TestCase] = []
    missing_tiers: list[str] = []
    for tier in tiers:
        exists, cases, fpath = _discover_tier_tests(tier, args.filter_pattern)
        if not exists:
            missing_tiers.append(f"Tier {tier} ({fpath})")
            continue
        all_cases.extend(cases)

    if missing_tiers:
        print(
            "ERROR: Requested tier module(s) do not exist on disk (refusing to fake-pass):\n  - "
            + "\n  - ".join(missing_tiers),
            file=sys.stderr,
        )
        return 2

    if not all_cases:
        print(
            f"ERROR: Zero tests matched tier={args.tier!r} filter={args.filter_pattern!r}.",
            file=sys.stderr,
        )
        return 2

    suite = unittest.TestSuite(all_cases)
    runner = unittest.TextTestRunner(verbosity=2 if args.verbose else 1)
    t0 = time.monotonic()
    result = runner.run(suite)
    elapsed = time.monotonic() - t0

    if args.json_report:
        report = _build_json_report(
            tiers=tiers,
            binary=str(resolved_binary) if resolved_binary else None,
            result=result,
            elapsed_sec=elapsed,
            total_tests=len(all_cases),
        )
        out_path = Path(args.json_report)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")

    return 0 if result.wasSuccessful() else 1


if __name__ == "__main__":
    raise SystemExit(main())
