"""Core E2E test harness: registry, sandboxed execution context, assertions, and reporters.

Strictly Python 3.12+ standard library only.
Enforces hard-fail semantics: missing binaries, files, or external tools immediately
raise AssertionError (zero silent skips).
"""

from __future__ import annotations

import concurrent.futures
import json
import math
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import traceback
import xml.etree.ElementTree as ET
from dataclasses import dataclass, field
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Callable, Iterable, Iterator, NoReturn, Sequence, TextIO

from e2e import (
    ALL_FEATURES,
    DEFAULT_C_REF_DIR,
    DEFAULT_CARGO_TARGET_DIR,
    DEFAULT_RUST_BIN_DIR,
    DEFAULT_VECTORS_DIR,
    REPO_ROOT,
    VALID_TIERS,
)

_FEATURE_SET: frozenset[str] = frozenset(ALL_FEATURES)
_SAFE_NAME_RE = re.compile(r"[^A-Za-z0-9._-]+")


@dataclass(frozen=True)
class RepoPaths:
    """Resolved filesystem paths used by opaque-box E2E tests."""

    repo_root: Path
    rust_bin_dir: Path
    c_ref_dir: Path
    vectors_dir: Path
    cargo_target_dir: Path
    skip_tier2_lean: bool = False

    @classmethod
    def from_root(
        cls,
        repo_root: Path | str | None = None,
        *,
        rust_bin_dir: Path | str | None = None,
        c_ref_dir: Path | str | None = None,
        vectors_dir: Path | str | None = None,
        cargo_target_dir: Path | str | None = None,
        skip_tier2_lean: bool = False,
    ) -> RepoPaths:
        root = Path(repo_root).resolve() if repo_root is not None else REPO_ROOT
        return cls(
            repo_root=root,
            rust_bin_dir=(
                Path(rust_bin_dir).resolve()
                if rust_bin_dir is not None
                else (root / "target" / "release" if repo_root is not None else DEFAULT_RUST_BIN_DIR)
            ),
            c_ref_dir=(
                Path(c_ref_dir).resolve()
                if c_ref_dir is not None
                else (root / "tools" / "reference" / "bin" if repo_root is not None else DEFAULT_C_REF_DIR)
            ),
            vectors_dir=(
                Path(vectors_dir).resolve()
                if vectors_dir is not None
                else (root / "tools" / "reference" / "opus_newvectors" if repo_root is not None else DEFAULT_VECTORS_DIR)
            ),
            cargo_target_dir=(
                Path(cargo_target_dir).resolve()
                if cargo_target_dir is not None
                else DEFAULT_CARGO_TARGET_DIR
            ),
            skip_tier2_lean=bool(skip_tier2_lean),
        )

    @property
    def include_dir(self) -> Path:
        return self.repo_root / "include"

    @property
    def scripts_dir(self) -> Path:
        return self.repo_root / "scripts"

    @property
    def proofs_dir(self) -> Path:
        return self.repo_root / "proofs"

    @property
    def rust_dir(self) -> Path:
        return self.repo_root / "rust"

    @property
    def crates_dir(self) -> Path:
        return self.repo_root / "crates"


@dataclass(frozen=True)
class CmdResult:
    """Captured result of executing an external subprocess."""

    cmd: tuple[str, ...]
    returncode: int
    stdout: bytes
    stderr: bytes
    elapsed_s: float

    @property
    def stdout_text(self) -> str:
        return self.stdout.decode("utf-8", errors="replace")

    @property
    def stderr_text(self) -> str:
        return self.stderr.decode("utf-8", errors="replace")

    @property
    def combined_text(self) -> str:
        out = self.stdout_text
        err = self.stderr_text
        if out and err:
            sep = "" if out.endswith("\n") else "\n"
            return f"{out}{sep}{err}"
        return out or err

    @property
    def ok(self) -> bool:
        return self.returncode == 0


@dataclass(frozen=True)
class TestCase:
    """Registered opaque-box E2E test case."""

    test_id: str
    tier: int
    features: tuple[str, ...]
    description: str
    fn: Callable[[TestContext], None]
    slow_lean: bool = False


@dataclass
class TestResult:
    """Outcome of running a single TestCase."""

    test_id: str
    tier: int
    features: tuple[str, ...]
    description: str
    status: str  # "PASS", "FAIL", or "ERROR"
    elapsed_s: float
    message: str = ""
    traceback_text: str = ""
    tmp_dir: str | None = None
    logs: list[str] = field(default_factory=list)

    @property
    def passed(self) -> bool:
        return self.status == "PASS"

    def to_dict(self) -> dict[str, Any]:
        return {
            "test_id": self.test_id,
            "tier": self.tier,
            "features": list(self.features),
            "description": self.description,
            "status": self.status,
            "elapsed_s": round(self.elapsed_s, 6),
            "message": self.message,
            "traceback": self.traceback_text,
            "tmp_dir": self.tmp_dir,
            "logs": list(self.logs),
        }


class TestRegistry:
    """Deterministic ordered registry preventing duplicate IDs and invalid tags."""

    def __init__(self) -> None:
        self._cases: dict[str, TestCase] = {}

    def register(self, case: TestCase) -> TestCase:
        if not isinstance(case.test_id, str) or not case.test_id.strip():
            raise ValueError("test_id must be a non-empty string")
        if case.test_id in self._cases:
            raise ValueError(f"Duplicate test_id registered: {case.test_id!r}")
        if case.tier not in VALID_TIERS:
            raise ValueError(
                f"Invalid tier {case.tier!r} for {case.test_id!r}; expected one of {VALID_TIERS}"
            )
        if not case.features:
            raise ValueError(f"Test {case.test_id!r} must specify at least one feature")
        for feat in case.features:
            if feat not in _FEATURE_SET:
                raise ValueError(
                    f"Invalid feature {feat!r} for {case.test_id!r}; expected F01..F28"
                )
        if not callable(case.fn):
            raise ValueError(f"Test {case.test_id!r} fn must be callable")
        self._cases[case.test_id] = case
        return case

    def decorator(
        self,
        test_id: str,
        tier: int,
        features: Sequence[str] | str,
        description: str,
        *,
        slow_lean: bool = False,
    ) -> Callable[[Callable[[TestContext], None]], Callable[[TestContext], None]]:
        if isinstance(features, str):
            norm_features = (features,)
        else:
            norm_features = tuple(features)

        def _wrap(fn: Callable[[TestContext], None]) -> Callable[[TestContext], None]:
            self.register(
                TestCase(
                    test_id=test_id,
                    tier=tier,
                    features=norm_features,
                    description=description,
                    fn=fn,
                    slow_lean=slow_lean,
                )
            )
            return fn

        return _wrap

    def all(self) -> list[TestCase]:
        return list(self._cases.values())

    def get(self, test_id: str) -> TestCase:
        return self._cases[test_id]

    def clear(self) -> None:
        self._cases.clear()

    def filter(
        self,
        *,
        tiers: Iterable[int] | None = None,
        features: Iterable[str] | None = None,
        test_patterns: Sequence[str] | None = None,
        exclude_patterns: Sequence[str] | None = None,
        skip_slow_lean: bool = False,
    ) -> list[TestCase]:
        tier_set = set(tiers) if tiers is not None else None
        if tier_set is not None:
            bad_tiers = tier_set - set(VALID_TIERS)
            if bad_tiers:
                raise ValueError(f"Invalid tier filter(s): {sorted(bad_tiers)}")

        feat_set = set(features) if features is not None else None
        if feat_set is not None:
            bad_feats = feat_set - _FEATURE_SET
            if bad_feats:
                raise ValueError(f"Invalid feature filter(s): {sorted(bad_feats)}")

        inc_regexes = _compile_patterns(test_patterns)
        exc_regexes = _compile_patterns(exclude_patterns)

        selected: list[TestCase] = []
        for case in self._cases.values():
            if skip_slow_lean and case.slow_lean:
                continue
            if tier_set is not None and case.tier not in tier_set:
                continue
            if feat_set is not None and not (feat_set & set(case.features)):
                continue
            if inc_regexes and not any(rx.search(case.test_id) for rx in inc_regexes):
                continue
            if exc_regexes and any(rx.search(case.test_id) for rx in exc_regexes):
                continue
            selected.append(case)
        return selected

    def __len__(self) -> int:
        return len(self._cases)

    def __iter__(self) -> Iterator[TestCase]:
        return iter(self._cases.values())

    def __contains__(self, test_id: object) -> bool:
        return test_id in self._cases


def _compile_patterns(patterns: Sequence[str] | None) -> list[re.Pattern[str]]:
    if not patterns:
        return []
    compiled: list[re.Pattern[str]] = []
    for pat in patterns:
        try:
            compiled.append(re.compile(pat, re.IGNORECASE))
        except re.error as exc:
            raise ValueError(f"Invalid regex pattern {pat!r}: {exc}") from exc
    return compiled


REGISTRY = TestRegistry()


def register_test(
    test_id: str,
    tier: int,
    features: Sequence[str] | str,
    description: str,
    *,
    slow_lean: bool = False,
) -> Callable[[Callable[[TestContext], None]], Callable[[TestContext], None]]:
    """Register a test case in the global ordered REGISTRY."""
    return REGISTRY.decorator(
        test_id=test_id,
        tier=tier,
        features=features,
        description=description,
        slow_lean=slow_lean,
    )


def _clip_text(text: str, limit: int = 2000) -> str:
    if len(text) <= limit:
        return text
    return f"{text[:limit]}\n... [truncated {len(text) - limit} chars]"


def _format_cmd_diag(res: CmdResult) -> str:
    parts = [
        f"cmd={list(res.cmd)!r}",
        f"rc={res.returncode}",
        f"elapsed={res.elapsed_s:.3f}s",
    ]
    if res.stdout:
        parts.append(f"stdout:\n{_clip_text(res.stdout_text)}")
    if res.stderr:
        parts.append(f"stderr:\n{_clip_text(res.stderr_text)}")
    return "\n".join(parts)


class TestContext:
    """Isolated execution context passed to every E2E test function."""

    def __init__(
        self,
        tmp_dir: Path,
        paths: RepoPaths,
        *,
        timeout: float = 60.0,
        verbose: bool = False,
    ) -> None:
        self.tmp_dir: Path = Path(tmp_dir).resolve()
        self.paths: RepoPaths = paths
        parsed_timeout = float(timeout)
        if not math.isfinite(parsed_timeout) or parsed_timeout <= 0:
            raise ValueError(
                f"TestContext timeout must be a finite number > 0, got {timeout}"
            )
        self.timeout: float = parsed_timeout
        self.verbose: bool = bool(verbose)
        self._logs: list[str] = []
        self._lock = threading.Lock()

    @property
    def logs(self) -> list[str]:
        with self._lock:
            return list(self._logs)

    def log(self, message: str) -> None:
        with self._lock:
            self._logs.append(message)

    def subtmp(self, name: str) -> Path:
        """Create and return an isolated subdirectory strictly inside tmp_dir."""
        if not name or not name.strip():
            raise ValueError("subtmp name must be non-empty")
        candidate = (self.tmp_dir / name).resolve()
        try:
            candidate.relative_to(self.tmp_dir)
        except ValueError as exc:
            raise ValueError(
                f"subtmp({name!r}) escapes sandbox {self.tmp_dir}"
            ) from exc
        candidate.mkdir(parents=True, exist_ok=True)
        return candidate

    def run(
        self,
        cmd: Sequence[str | os.PathLike[str]],
        *,
        cwd: Path | str | None = None,
        stdin_bytes: bytes | None = None,
        env: dict[str, str | None] | None = None,
        timeout: float | None = None,
    ) -> CmdResult:
        """Execute an external command with timeout enforcement and full capture."""
        argv = tuple(os.fspath(part) for part in cmd)
        if not argv:
            self.fail("Cannot execute an empty command")

        effective_timeout = self.timeout if timeout is None else float(timeout)
        if not math.isfinite(effective_timeout) or effective_timeout <= 0:
            raise ValueError(
                f"Command timeout must be a finite number > 0, got {effective_timeout}"
            )

        merged_env: dict[str, str] | None = None
        if env is not None:
            merged_env = os.environ.copy()
            for key, val in env.items():
                if val is None:
                    merged_env.pop(key, None)
                else:
                    merged_env[key] = val

        run_cwd = os.fspath(cwd) if cwd is not None else os.fspath(self.tmp_dir)
        t0 = time.monotonic()
        try:
            proc = subprocess.run(
                argv,
                cwd=run_cwd,
                input=stdin_bytes,
                capture_output=True,
                env=merged_env,
                timeout=effective_timeout,
                check=False,
            )
        except subprocess.TimeoutExpired as exc:
            elapsed = time.monotonic() - t0
            out_b = exc.stdout if isinstance(exc.stdout, bytes) else (exc.stdout or "").encode("utf-8", errors="replace")
            err_b = exc.stderr if isinstance(exc.stderr, bytes) else (exc.stderr or "").encode("utf-8", errors="replace")
            out_s = _clip_text(out_b.decode("utf-8", errors="replace"), 1000)
            err_s = _clip_text(err_b.decode("utf-8", errors="replace"), 1000)
            self.fail(
                f"Command timed out after {effective_timeout:.2f}s (elapsed {elapsed:.2f}s): {list(argv)!r}\n"
                f"stdout: {out_s}\nstderr: {err_s}"
            )
        except FileNotFoundError as exc:
            self.fail(f"Executable not found for command {list(argv)!r}: {exc}")
        except PermissionError as exc:
            self.fail(f"Permission denied executing command {list(argv)!r}: {exc}")

        elapsed = time.monotonic() - t0
        result = CmdResult(
            cmd=argv,
            returncode=proc.returncode,
            stdout=proc.stdout,
            stderr=proc.stderr,
            elapsed_s=elapsed,
        )
        self.log(
            f"$ {' '.join(argv)} -> rc={result.returncode} ({result.elapsed_s:.3f}s)"
        )
        if self.verbose:
            if result.stdout:
                self.log(f"  [stdout] {_clip_text(result.stdout_text, 1000)}")
            if result.stderr:
                self.log(f"  [stderr] {_clip_text(result.stderr_text, 1000)}")
        return result

    def require_bin(self, name: str, *, from_c_ref: bool = False) -> Path:
        """Locate a required Rust or C-reference binary; hard-fail if absent or non-executable."""
        base = self.paths.c_ref_dir if from_c_ref else self.paths.rust_bin_dir
        kind = "C reference binary" if from_c_ref else "Rust binary"
        candidate = base / name
        if not candidate.is_file():
            self.fail(
                f"Missing required {kind} {name!r}: expected executable file at {candidate}"
            )
        if not os.access(candidate, os.X_OK):
            self.fail(
                f"Required {kind} {name!r} at {candidate} is not executable"
            )
        return candidate

    def require_file(self, path: Path | str, label: str = "") -> Path:
        """Assert that a file exists and has size > 0 bytes."""
        p = Path(path)
        prefix = f"{label} ({p})" if label else str(p)
        if not p.is_file():
            self.fail(f"Missing required file: {prefix}")
        size = p.stat().st_size
        if size <= 0:
            self.fail(f"Required file is empty (0 bytes): {prefix}")
        return p

    def require_tool(
        self,
        name: str,
        extra_paths: tuple[Path, ...] = (),
    ) -> Path:
        """Locate an external tool in extra_paths, PATH, or standard Option R1 directories."""
        checked: list[str] = []

        def _check_candidate(p: Path) -> Path | None:
            checked.append(str(p))
            if p.is_file() and os.access(p, os.X_OK):
                return p
            return None

        for entry in extra_paths:
            ep = Path(entry)
            cand = ep / name if ep.is_dir() else ep
            found = _check_candidate(cand)
            if found is not None:
                return found

        which_hit = shutil.which(name)
        if which_hit:
            found = _check_candidate(Path(which_hit))
            if found is not None:
                return found

        home = Path.home()
        tools_dir = self.paths.repo_root / "tools"
        candidates: list[Path] = [
            tools_dir / "bin" / name,
            tools_dir / "verus" / name,
            tools_dir / "verus" / "verus-x86-linux" / name,
            tools_dir / name,
            self.paths.c_ref_dir / name,
            home / ".elan" / "bin" / name,
            home / ".cargo" / "bin" / name,
            home / ".local" / "bin" / name,
            Path("/usr/local/bin") / name,
            Path("/usr/bin") / name,
        ]
        if tools_dir.is_dir():
            for child in sorted(tools_dir.iterdir()):
                if child.is_dir():
                    candidates.append(child / name)
                    candidates.append(child / "bin" / name)

        seen: set[Path] = set()
        for cand in candidates:
            if cand in seen:
                continue
            seen.add(cand)
            found = _check_candidate(cand)
            if found is not None:
                return found

        self.fail(
            f"Required external tool {name!r} not found in PATH or Option R1 locations "
            f"(checked {len(checked)} locations, e.g. {checked[:6]})"
        )

    # ------------------------------------------------------------------
    # Clean hard-fail assertion helpers
    # ------------------------------------------------------------------

    def fail(self, msg: str) -> NoReturn:
        raise AssertionError(msg)

    def assert_true(self, cond: Any, msg: str = "") -> None:
        if not cond:
            self.fail(msg or f"Expected truthy value, got {cond!r}")

    def assert_false(self, cond: Any, msg: str = "") -> None:
        if cond:
            self.fail(msg or f"Expected falsy value, got {cond!r}")

    def assert_eq(self, actual: Any, expected: Any, msg: str = "") -> None:
        if actual != expected:
            prefix = f"{msg}: " if msg else ""
            self.fail(f"{prefix}expected {expected!r}, got {actual!r}")

    def assert_ne(self, actual: Any, unexpected: Any, msg: str = "") -> None:
        if actual == unexpected:
            prefix = f"{msg}: " if msg else ""
            self.fail(f"{prefix}expected value != {unexpected!r}, got {actual!r}")

    def assert_rc(self, res: CmdResult, expected: int = 0, msg: str = "") -> None:
        if res.returncode != expected:
            prefix = f"{msg}\n" if msg else ""
            self.fail(
                f"{prefix}Expected returncode {expected}, got {res.returncode}\n"
                f"{_format_cmd_diag(res)}"
            )

    def assert_rc_nonzero(self, res: CmdResult, msg: str = "") -> None:
        if res.returncode == 0:
            prefix = f"{msg}\n" if msg else ""
            self.fail(
                f"{prefix}Expected non-zero returncode, got 0\n{_format_cmd_diag(res)}"
            )

    def assert_in(self, needle: Any, haystack: Any, msg: str = "") -> None:
        if needle not in haystack:
            prefix = f"{msg}: " if msg else ""
            hay_repr = (
                _clip_text(haystack, 600)
                if isinstance(haystack, str)
                else repr(haystack)
            )
            self.fail(f"{prefix}expected {needle!r} in {hay_repr}")

    def assert_not_in(self, needle: Any, haystack: Any, msg: str = "") -> None:
        if needle in haystack:
            prefix = f"{msg}: " if msg else ""
            hay_repr = (
                _clip_text(haystack, 600)
                if isinstance(haystack, str)
                else repr(haystack)
            )
            self.fail(f"{prefix}did not expect {needle!r} in {hay_repr}")

    # Aliases matching TEST_INFRA.md §5
    assert_contains = assert_in
    assert_not_contains = assert_not_in

    def assert_close(
        self,
        actual: float,
        expected: float,
        *,
        rel_tol: float = 1e-6,
        abs_tol: float = 1e-6,
        msg: str = "",
    ) -> None:
        if not math.isfinite(actual) or not math.isfinite(expected):
            prefix = f"{msg}: " if msg else ""
            self.fail(
                f"{prefix}non-finite comparison: actual={actual!r}, expected={expected!r}"
            )
        if not math.isclose(actual, expected, rel_tol=rel_tol, abs_tol=abs_tol):
            prefix = f"{msg}: " if msg else ""
            self.fail(
                f"{prefix}expected {actual!r} ≈ {expected!r} "
                f"(diff={abs(actual - expected):.6g}, rel_tol={rel_tol}, abs_tol={abs_tol})"
            )

    def assert_gt(self, a: Any, b: Any, msg: str = "") -> None:
        if not (a > b):
            prefix = f"{msg}: " if msg else ""
            self.fail(f"{prefix}expected {a!r} > {b!r}")

    def assert_ge(self, a: Any, b: Any, msg: str = "") -> None:
        if not (a >= b):
            prefix = f"{msg}: " if msg else ""
            self.fail(f"{prefix}expected {a!r} >= {b!r}")

    def assert_le(self, a: Any, b: Any, msg: str = "") -> None:
        if not (a <= b):
            prefix = f"{msg}: " if msg else ""
            self.fail(f"{prefix}expected {a!r} <= {b!r}")

    def assert_lt(self, a: Any, b: Any, msg: str = "") -> None:
        if not (a < b):
            prefix = f"{msg}: " if msg else ""
            self.fail(f"{prefix}expected {a!r} < {b!r}")


def _run_one_case(
    case: TestCase,
    paths: RepoPaths,
    *,
    timeout: float,
    keep_tmp: bool,
    verbose: bool,
) -> TestResult:
    safe_id = _SAFE_NAME_RE.sub("_", case.test_id)[:48]
    tmp_path = Path(tempfile.mkdtemp(prefix=f"opus_e2e_{safe_id}_"))
    os.chmod(tmp_path, 0o700)
    ctx = TestContext(tmp_dir=tmp_path, paths=paths, timeout=timeout, verbose=verbose)
    t0 = time.monotonic()
    status = "PASS"
    message = ""
    tb_text = ""
    preserved_tmp: str | None = None
    try:
        case.fn(ctx)
    except AssertionError as exc:
        status = "FAIL"
        message = str(exc) or "Assertion failed"
        tb_text = traceback.format_exc()
    except Exception as exc:
        status = "ERROR"
        message = f"{type(exc).__name__}: {exc}"
        tb_text = traceback.format_exc()
    finally:
        elapsed = time.monotonic() - t0
        if keep_tmp and status != "PASS":
            preserved_tmp = str(tmp_path)
        else:
            shutil.rmtree(tmp_path, ignore_errors=True)

    return TestResult(
        test_id=case.test_id,
        tier=case.tier,
        features=case.features,
        description=case.description,
        status=status,
        elapsed_s=elapsed,
        message=message,
        traceback_text=tb_text,
        tmp_dir=preserved_tmp,
        logs=ctx.logs,
    )


def run_selected_tests(
    cases: Sequence[TestCase],
    paths: RepoPaths,
    *,
    jobs: int = 1,
    timeout: float = 60.0,
    fail_fast: bool = False,
    keep_tmp: bool = False,
    verbose: bool = False,
    on_result: Callable[[TestResult], None] | None = None,
) -> list[TestResult]:
    """Execute selected TestCases in isolated per-test temp sandboxes."""
    if jobs < 1:
        raise ValueError(f"jobs must be >= 1, got {jobs}")
    if not math.isfinite(timeout) or timeout <= 0:
        raise ValueError(f"timeout must be a finite number > 0, got {timeout}")
    if not cases:
        return []

    if jobs == 1:
        results: list[TestResult] = []
        for case in cases:
            res = _run_one_case(
                case,
                paths,
                timeout=timeout,
                keep_tmp=keep_tmp,
                verbose=verbose,
            )
            results.append(res)
            if on_result is not None:
                on_result(res)
            if fail_fast and not res.passed:
                break
        return results

    stop_event = threading.Event()
    indexed_results: dict[int, TestResult] = {}

    def _worker(idx: int, case: TestCase) -> tuple[int, TestResult | None]:
        if fail_fast and stop_event.is_set():
            return idx, None
        res = _run_one_case(
            case,
            paths,
            timeout=timeout,
            keep_tmp=keep_tmp,
            verbose=verbose,
        )
        if fail_fast and not res.passed:
            stop_event.set()
        return idx, res

    with concurrent.futures.ThreadPoolExecutor(max_workers=jobs) as pool:
        futures = [
            pool.submit(_worker, idx, case) for idx, case in enumerate(cases)
        ]
        for fut in concurrent.futures.as_completed(futures):
            idx, res = fut.result()
            if res is not None:
                indexed_results[idx] = res
                if on_result is not None:
                    on_result(res)

    return [indexed_results[i] for i in sorted(indexed_results)]


def summarize_results(results: Sequence[TestResult]) -> dict[str, Any]:
    """Compute aggregate counts and per-tier/per-feature breakdowns."""
    passed = sum(1 for r in results if r.status == "PASS")
    failed = sum(1 for r in results if r.status == "FAIL")
    errors = sum(1 for r in results if r.status == "ERROR")
    elapsed_s = sum(r.elapsed_s for r in results)

    by_tier: dict[str, dict[str, int]] = {}
    by_feature: dict[str, dict[str, int]] = {}
    for r in results:
        tk = f"T{r.tier}"
        tier_bucket = by_tier.setdefault(tk, {"total": 0, "passed": 0, "failed": 0, "errors": 0})
        tier_bucket["total"] += 1
        if r.status == "PASS":
            tier_bucket["passed"] += 1
        elif r.status == "FAIL":
            tier_bucket["failed"] += 1
        else:
            tier_bucket["errors"] += 1

        for feat in r.features:
            fb = by_feature.setdefault(feat, {"total": 0, "passed": 0, "failed": 0, "errors": 0})
            fb["total"] += 1
            if r.status == "PASS":
                fb["passed"] += 1
            elif r.status == "FAIL":
                fb["failed"] += 1
            else:
                fb["errors"] += 1

    return {
        "total": len(results),
        "passed": passed,
        "failed": failed,
        "errors": errors,
        "elapsed_s": round(elapsed_s, 6),
        "by_tier": dict(sorted(by_tier.items())),
        "by_feature": dict(sorted(by_feature.items())),
    }


def print_summary(
    results: Sequence[TestResult],
    *,
    verbose: bool = False,
    stream: TextIO | None = None,
) -> None:
    """Print human-readable test outcomes and summary table."""
    out = stream if stream is not None else sys.stdout
    for r in results:
        feats = ",".join(r.features)
        out.write(
            f"[{r.status:<5}] T{r.tier} {r.test_id} ({feats}) [{r.elapsed_s:.2f}s]\n"
        )
        if not r.passed:
            out.write(f"        {r.message}\n")
            if r.tmp_dir:
                out.write(f"        kept tmp_dir: {r.tmp_dir}\n")
            if verbose and r.traceback_text:
                for line in r.traceback_text.rstrip().splitlines():
                    out.write(f"        | {line}\n")
        if verbose and r.logs:
            for line in r.logs:
                out.write(f"        > {line}\n")

    summary = summarize_results(results)
    out.write("\n" + "=" * 72 + "\n")
    out.write(
        f"Summary: total={summary['total']} passed={summary['passed']} "
        f"failed={summary['failed']} errors={summary['errors']} "
        f"elapsed={summary['elapsed_s']:.2f}s\n"
    )
    if summary["by_tier"]:
        tier_parts = [
            f"{k}: {v['passed']}/{v['total']}" for k, v in summary["by_tier"].items()
        ]
        out.write("By Tier: " + " | ".join(tier_parts) + "\n")
    out.write("=" * 72 + "\n")
    out.flush()


def write_json_report(
    path: Path | str,
    results: Sequence[TestResult],
    meta: dict[str, Any] | None = None,
) -> Path:
    """Write machine-readable JSON test report."""
    out_path = Path(path)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    payload = {
        "schema_version": "1.0",
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "meta": meta or {},
        "summary": summarize_results(results),
        "tests": [r.to_dict() for r in results],
    }
    out_path.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    return out_path


def write_junit_xml(
    path: Path | str,
    results: Sequence[TestResult],
    *,
    suite_name: str = "opus-rs-e2e",
) -> Path:
    """Write standard JUnit XML report for CI consumers."""
    out_path = Path(path)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    summary = summarize_results(results)

    root = ET.Element("testsuites")
    suite = ET.SubElement(
        root,
        "testsuite",
        attrib={
            "name": suite_name,
            "tests": str(summary["total"]),
            "failures": str(summary["failed"]),
            "errors": str(summary["errors"]),
            "skipped": "0",
            "time": f"{summary['elapsed_s']:.6f}",
        },
    )
    for r in results:
        classname = f"tier{r.tier}.{'.'.join(r.features)}"
        tc = ET.SubElement(
            suite,
            "testcase",
            attrib={
                "classname": classname,
                "name": r.test_id,
                "time": f"{r.elapsed_s:.6f}",
            },
        )
        if r.status == "FAIL":
            fail_el = ET.SubElement(
                tc, "failure", attrib={"message": r.message, "type": "AssertionError"}
            )
            fail_el.text = r.traceback_text or r.message
        elif r.status == "ERROR":
            err_el = ET.SubElement(
                tc, "error", attrib={"message": r.message, "type": "Exception"}
            )
            err_el.text = r.traceback_text or r.message
        if r.logs:
            sysout = ET.SubElement(tc, "system-out")
            sysout.text = "\n".join(r.logs)

    tree = ET.ElementTree(root)
    ET.indent(tree, space="  ")
    tree.write(out_path, encoding="utf-8", xml_declaration=True)
    return out_path


__all__ = [
    "RepoPaths",
    "CmdResult",
    "TestCase",
    "TestResult",
    "TestRegistry",
    "REGISTRY",
    "register_test",
    "TestContext",
    "run_selected_tests",
    "summarize_results",
    "print_summary",
    "write_json_report",
    "write_junit_xml",
]
