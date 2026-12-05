#!/usr/bin/env python3
"""Unified CLI entrypoint for the opus-rs opaque-box E2E test suite (Tiers 1-4 + --self-test).

Exit codes:
  0 - All selected tests PASSED (or --list succeeded)
  1 - One or more tests FAILED or ERRORed
  2 - Invalid CLI arguments, discovery error, or empty test selection
"""

from __future__ import annotations

import argparse
import importlib
import inspect
import math
import re
import sys
import traceback
from pathlib import Path
from typing import Sequence

# Ensure repo root is importable regardless of current working directory
_THIS_FILE = Path(__file__).resolve()
_AUTO_REPO_ROOT = _THIS_FILE.parent.parent
if str(_AUTO_REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(_AUTO_REPO_ROOT))

from e2e import ALL_FEATURES, VALID_TIERS, __version__
from e2e.lib.harness import (
    REGISTRY,
    RepoPaths,
    TestCase,
    print_summary,
    run_selected_tests,
    write_json_report,
    write_junit_xml,
)

_FEATURE_SINGLE_RE = re.compile(r"^[Ff](\d{1,2})$")
_FEATURE_RANGE_RE = re.compile(r"^[Ff](\d{1,2})\s*-\s*[Ff](\d{1,2})$")
_VALID_FEATURE_SET = frozenset(ALL_FEATURES)


def parse_tier_specs(specs: Sequence[str] | None) -> set[int]:
    """Parse repeatable --tier values into a validated set of tier integers."""
    if not specs:
        return set(VALID_TIERS)
    tiers: set[int] = set()
    for raw in specs:
        for tok in raw.split(","):
            tok = tok.strip().lower()
            if not tok:
                continue
            if tok == "all":
                tiers.update(VALID_TIERS)
            elif tok in {"1", "2", "3", "4"}:
                tiers.add(int(tok))
            else:
                raise ValueError(
                    f"Invalid --tier value {tok!r}; expected 1, 2, 3, 4, or all"
                )
    if not tiers:
        raise ValueError("Empty --tier specification")
    return tiers


def parse_feature_specs(specs: Sequence[str] | None) -> set[str] | None:
    """Parse repeatable --feature specs (e.g. 'F23', 'F22-F26', 'F01,F05')."""
    if not specs:
        return None
    features: set[str] = set()
    for raw in specs:
        for tok in raw.split(","):
            tok = tok.strip()
            if not tok:
                continue
            m_range = _FEATURE_RANGE_RE.match(tok)
            if m_range:
                start = int(m_range.group(1))
                end = int(m_range.group(2))
                if start > end:
                    raise ValueError(
                        f"Invalid feature range {tok!r}: start F{start:02d} > end F{end:02d}"
                    )
                for idx in range(start, end + 1):
                    fid = f"F{idx:02d}"
                    if fid not in _VALID_FEATURE_SET:
                        raise ValueError(
                            f"Feature {fid!r} in range {tok!r} out of valid range F01..F28"
                        )
                    features.add(fid)
                continue
            m_single = _FEATURE_SINGLE_RE.match(tok)
            if m_single:
                fid = f"F{int(m_single.group(1)):02d}"
                if fid not in _VALID_FEATURE_SET:
                    raise ValueError(
                        f"Feature {fid!r} out of valid range F01..F28"
                    )
                features.add(fid)
                continue
            raise ValueError(
                f"Invalid --feature specification {tok!r}; expected F01..F28 or FXX-FYY"
            )
    if not features:
        raise ValueError("Empty --feature specification")
    return features


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="run_e2e.py",
        description=f"opus-rs opaque-box E2E test suite runner v{__version__}",
    )

    sel = parser.add_argument_group("Selection & Modes")
    sel.add_argument(
        "--self-test",
        action="store_true",
        help="Run e2e/self_test.py (verifies generators, oracles, harness without Rust binaries)",
    )
    sel.add_argument(
        "--list",
        action="store_true",
        help="List matching test IDs, tiers, and feature coverage counts and exit",
    )
    sel.add_argument(
        "--tier",
        action="append",
        metavar="{1,2,3,4,all}",
        help="Filter by tier (repeatable; default: all)",
    )
    sel.add_argument(
        "--feature",
        action="append",
        metavar="FXX",
        help="Filter by feature ID or range (e.g. F23 or F22-F26; repeatable)",
    )
    sel.add_argument(
        "--test",
        action="append",
        metavar="PATTERN",
        help="Include only test IDs matching regex/substring (repeatable)",
    )
    sel.add_argument(
        "--exclude",
        action="append",
        metavar="PATTERN",
        help="Exclude test IDs matching regex/substring (repeatable)",
    )

    paths = parser.add_argument_group("Paths & Environment Overrides")
    paths.add_argument(
        "--repo-root",
        type=Path,
        default=None,
        help="Repository root (default: auto-detected parent of e2e/)",
    )
    paths.add_argument(
        "--rust-bin-dir",
        type=Path,
        default=None,
        help="Directory of Rust binaries & libopus_rs.{so,a} (default: <repo>/target/release)",
    )
    paths.add_argument(
        "--c-ref-dir",
        type=Path,
        default=None,
        help="Directory of C reference binaries (default: <repo>/tools/reference/bin)",
    )
    paths.add_argument(
        "--vectors-dir",
        type=Path,
        default=None,
        help="Directory of RFC 8251 test vectors (default: <repo>/tools/reference/opus_newvectors)",
    )
    paths.add_argument(
        "--cargo-target-dir",
        type=Path,
        default=None,
        help="Isolated Cargo target dir for external Rust probes (default: /tmp/opus_rs_e2e_cargo_target)",
    )
    paths.add_argument(
        "--skip-tier2-lean",
        action="store_true",
        help="Exclude slow Lean 4 lake-build tests when running quick checks",
    )

    exec_grp = parser.add_argument_group("Execution & Reporting")
    exec_grp.add_argument(
        "--jobs",
        type=int,
        default=1,
        metavar="N",
        help="Parallel worker count for independent tests (default: 1)",
    )
    exec_grp.add_argument(
        "--timeout",
        type=float,
        default=60.0,
        metavar="SEC",
        help="Default per-command subprocess timeout in seconds (default: 60)",
    )
    exec_grp.add_argument(
        "--fail-fast",
        action="store_true",
        help="Stop immediately on first FAIL or ERROR",
    )
    exec_grp.add_argument(
        "--keep-tmp",
        action="store_true",
        help="Preserve per-test temporary directories on failure for debugging",
    )
    exec_grp.add_argument(
        "--json-report",
        type=Path,
        default=None,
        metavar="PATH",
        help="Write machine-readable JSON results report",
    )
    exec_grp.add_argument(
        "--junit-xml",
        type=Path,
        default=None,
        metavar="PATH",
        help="Write JUnit XML report",
    )
    exec_grp.add_argument(
        "-v",
        "--verbose",
        action="store_true",
        help="Verbose output (show subprocess logs and tracebacks)",
    )
    return parser


def discover_suites() -> bool:
    """Import e2e.suites to populate REGISTRY.

    Returns True if e2e.suites was imported, False if e2e.suites does not exist yet.
    Raises on syntax/import errors inside suite modules.
    """
    try:
        importlib.import_module("e2e.suites")
        return True
    except ModuleNotFoundError as exc:
        if exc.name == "e2e.suites":
            return False
        raise


def _print_list(cases: Sequence[TestCase]) -> None:
    print(f"{'TEST_ID':<46} {'TIER':<5} {'FEATURES':<18} DESCRIPTION")
    print("-" * 105)
    for c in cases:
        feats = ",".join(c.features)
        print(f"{c.test_id:<46} T{c.tier:<4} {feats:<18} {c.description}")
    print("-" * 105)

    tier_counts = {t: sum(1 for c in cases if c.tier == t) for t in VALID_TIERS}
    print(
        f"Total: {len(cases)} tests ("
        + ", ".join(f"T{t}={tier_counts[t]}" for t in VALID_TIERS)
        + ")"
    )

    feat_t1 = {f: 0 for f in ALL_FEATURES}
    feat_t2 = {f: 0 for f in ALL_FEATURES}
    feat_t3 = {f: 0 for f in ALL_FEATURES}
    feat_t4 = {f: 0 for f in ALL_FEATURES}
    for c in cases:
        for f in c.features:
            if c.tier == 1:
                feat_t1[f] += 1
            elif c.tier == 2:
                feat_t2[f] += 1
            elif c.tier == 3:
                feat_t3[f] += 1
            elif c.tier == 4:
                feat_t4[f] += 1
    print("\nFeature Coverage (F01..F28):")
    for f in ALL_FEATURES:
        print(
            f"  {f}: T1={feat_t1[f]:2d}  T2={feat_t2[f]:2d}  "
            f"T3={feat_t3[f]:2d}  T4={feat_t4[f]:2d}"
        )


def _run_self_test(verbose: bool) -> int:
    try:
        self_test_mod = importlib.import_module("e2e.self_test")
    except ModuleNotFoundError as exc:
        if exc.name == "e2e.self_test":
            print(
                "ERROR: e2e/self_test.py is not installed yet.",
                file=sys.stderr,
            )
            return 2
        raise
    runner = getattr(self_test_mod, "run_self_tests", None) or getattr(
        self_test_mod, "main", None
    )
    if runner is None:
        print(
            "ERROR: e2e/self_test.py must define run_self_tests(verbose=...) or main()",
            file=sys.stderr,
        )
        return 2
    sig = inspect.signature(runner)
    accepts_verbose = any(
        (
            p.name == "verbose"
            and p.kind
            in (
                inspect.Parameter.POSITIONAL_OR_KEYWORD,
                inspect.Parameter.KEYWORD_ONLY,
            )
        )
        or p.kind == inspect.Parameter.VAR_KEYWORD
        for p in sig.parameters.values()
    )
    ret = runner(verbose=verbose) if accepts_verbose else runner()
    if isinstance(ret, bool):
        return 0 if ret else 1
    if isinstance(ret, int):
        return ret
    return 0


def main(argv: Sequence[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)

    if args.jobs < 1:
        print(f"ERROR: --jobs must be >= 1, got {args.jobs}", file=sys.stderr)
        return 2
    if not math.isfinite(args.timeout) or args.timeout <= 0:
        print(
            f"ERROR: --timeout must be a finite number > 0, got {args.timeout}",
            file=sys.stderr,
        )
        return 2

    if args.self_test:
        return _run_self_test(verbose=args.verbose)

    try:
        tiers = parse_tier_specs(args.tier)
        features = parse_feature_specs(args.feature)
    except ValueError as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 2

    try:
        suites_present = discover_suites()
    except Exception:
        print("ERROR: Failed to import E2E test suites:", file=sys.stderr)
        traceback.print_exc(file=sys.stderr)
        return 2

    try:
        selected = REGISTRY.filter(
            tiers=tiers,
            features=features,
            test_patterns=args.test,
            exclude_patterns=args.exclude,
            skip_slow_lean=args.skip_tier2_lean,
        )
    except ValueError as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 2

    explicit_filter = bool(args.tier or args.feature or args.test or args.exclude)

    if args.list:
        if explicit_filter and not selected:
            print("ERROR: No tests matched the specified filter(s).", file=sys.stderr)
            return 2
        _print_list(selected)
        return 0

    if not suites_present or not selected:
        reason = (
            "No E2E suite modules discovered under e2e/suites/."
            if not suites_present
            else "No tests matched the specified selection criteria."
        )
        print(f"ERROR: {reason}", file=sys.stderr)
        return 2

    paths = RepoPaths.from_root(
        repo_root=args.repo_root,
        rust_bin_dir=args.rust_bin_dir,
        c_ref_dir=args.c_ref_dir,
        vectors_dir=args.vectors_dir,
        cargo_target_dir=args.cargo_target_dir,
        skip_tier2_lean=args.skip_tier2_lean,
    )

    if args.skip_tier2_lean:
        total_before = len(
            REGISTRY.filter(
                tiers=tiers,
                features=features,
                test_patterns=args.test,
                exclude_patterns=args.exclude,
                skip_slow_lean=False,
            )
        )
        excluded_lean = total_before - len(selected)
        print(
            f"NOTE: --skip-tier2-lean active; excluded {excluded_lean} slow Lean test(s)."
        )

    results = run_selected_tests(
        selected,
        paths,
        jobs=args.jobs,
        timeout=args.timeout,
        fail_fast=args.fail_fast,
        keep_tmp=args.keep_tmp,
        verbose=args.verbose,
    )

    print_summary(results, verbose=args.verbose)

    meta = {
        "version": __version__,
        "repo_root": str(paths.repo_root),
        "rust_bin_dir": str(paths.rust_bin_dir),
        "c_ref_dir": str(paths.c_ref_dir),
        "vectors_dir": str(paths.vectors_dir),
        "cargo_target_dir": str(paths.cargo_target_dir),
        "skip_tier2_lean": paths.skip_tier2_lean,
        "tiers": sorted(tiers),
        "features": sorted(features) if features else list(ALL_FEATURES),
        "jobs": args.jobs,
        "timeout": args.timeout,
    }
    if args.json_report is not None:
        write_json_report(args.json_report, results, meta=meta)
    if args.junit_xml is not None:
        write_junit_xml(args.junit_xml, results)

    all_passed = all(r.passed for r in results)
    return 0 if all_passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
