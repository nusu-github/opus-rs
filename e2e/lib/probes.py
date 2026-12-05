"""Opaque-box probe harnesses and Option R1 / audio verification oracles.

Implements:
- Strategy A: C ABI harness (gcc/clang compile + link against libopus_rs.{so,a})
- Strategy B: Offline isolated Cargo external probe harness
- Strategy C: Option R1 & audio oracles (--save-range, opus_compare, Lean #print axioms,
  Rust<->Lean hex constant extraction, objdump -d disassembly analysis, forbidden-pattern
  scanning, and isolated mutated repo copy staging for anti-cheat checks)

Strictly Python 3.12+ standard library only.
"""

from __future__ import annotations

import os
import re
import shutil
import struct
import tempfile
from pathlib import Path
from typing import Any, Callable, Sequence

from e2e import STANDARD_LEAN_AXIOMS
from e2e.lib import ogg_opus, wav
from e2e.lib.harness import CmdResult, TestContext

# Canonical workspace member paths relative to repo root
WORKSPACE_CRATE_PATHS: dict[str, str] = {
    "opus-rs": "rust",
    "opus_rs": "rust",
    "opus-math": "rust/math",
    "opus_math": "rust/math",
    "ogg-core": "crates/ogg-core",
    "ogg_core": "crates/ogg-core",
    "ogg-opus": "crates/ogg-opus",
    "ogg_opus": "crates/ogg-opus",
    "opus-rtp": "crates/opus-rtp",
    "opus_rtp": "crates/opus-rtp",
    "opus-dsp-util": "crates/opus-dsp-util",
    "opus_dsp_util": "crates/opus-dsp-util",
    "opus-tools": "crates/opus-tools",
    "opus_tools": "crates/opus-tools",
}

_VALID_OPUS_COMPARE_RATES = (8000, 12000, 16000, 24000, 48000)

_SAVE_RANGE_HEAD_RE = re.compile(r"^\s*(\d+)\s*,\s*(\d+)\s*,\s*(.+?)\s*$")
_SAVE_RANGE_STREAM_RE = re.compile(
    r"\[\s*\[\s*([0-9,\s]+?)\s*\]\s*,\s*(LP|HYB|MDCT)\s*,\s*(NB|MB|WB|SWB|FB)\s*,\s*(M|S)\s*,\s*(\d+)\s*,\s*(0[xX][0-9a-fA-F]+|\d+)\s*\]"
)

_OPUS_COMPARE_PASS_RE = re.compile(r"Test vector PASSES")
_OPUS_COMPARE_FAIL_RE = re.compile(r"Test vector FAILS")
_OPUS_COMPARE_Q_RE = re.compile(
    r"Opus quality metric:\s*([-+]?\d+(?:\.\d+)?)\s*%"
)
_OPUS_COMPARE_ERR_RE = re.compile(
    r"[Ii]nternal weighted error is\s*([-+]?\d+(?:\.\d+)?(?:[eE][-+]?\d+)?)"
)

_LEAN_AXIOMS_LIST_RE = re.compile(
    r"^'([^']+)'\s+depends on axioms:\s*\[([^\]]*)\]\s*$"
)
_LEAN_AXIOMS_NONE_RE = re.compile(
    r"^'([^']+)'\s+does not depend on any axioms\.?\s*$"
)

_RUST_BLOCK_COMMENT_RE = re.compile(r"/\*.*?\*/", re.DOTALL)
_RUST_LINE_COMMENT_RE = re.compile(r"//[^\n]*")
_HASH_LINE_COMMENT_RE = re.compile(r"#[^\n]*")
_HASH_COMMENT_SUFFIXES = frozenset({".sh", ".bash", ".toml", ".py", ".yml", ".yaml", ".mk"})
_C_STYLE_BLOCK_SUFFIXES = frozenset({".rs", ".c", ".h", ".cc", ".cpp", ".hpp"})
_RUST_HEX_FROM_BITS_RE = re.compile(
    r"f32\s*::\s*from_bits\s*\(\s*0[xX]([0-9a-fA-F_]+)(?:_?u32)?\s*\)"
)

_LEAN_BLOCK_COMMENT_RE = re.compile(r"/-.*?-/", re.DOTALL)
_LEAN_LINE_COMMENT_RE = re.compile(r"--[^\n]*")
_LEAN_HEX_CONST_RE = re.compile(
    r"(?:(?:toBits32|ofBits)\s*(?:==|=|:=)?\s*\(?\s*0[xX]([0-9a-fA-F_]+)\b"
    r"|\b0[xX]([0-9a-fA-F]{4}_[0-9a-fA-F]{4}|[0-9a-fA-F]{8})\b)"
)

_OBJDUMP_SYM_RE = re.compile(r"^[0-9a-fA-F]+\s+<([^>]+)>:\s*$")
_OBJDUMP_INSN_ADDR_RE = re.compile(r"^\s*[0-9a-fA-F]+:\s*(.*)$")
_OBJDUMP_HEX_PREFIX_RE = re.compile(
    r"^(?:[0-9a-fA-F]{2}\s+)+\s*(.*)$"
)

_FMA_MNEMONIC_RE = re.compile(
    r"^(vfmadd(?:132|213|231)?ps|vfmsub(?:132|213|231)?ps"
    r"|vfnmadd(?:132|213|231)?ps|vfnmsub(?:132|213|231)?ps"
    r"|vfmaddsub(?:132|213|231)?ps|vfmsubadd(?:132|213|231)?ps)$",
    re.IGNORECASE,
)
_FMA_SCALAR_MNEMONIC_RE = re.compile(
    r"^(vfmadd(?:132|213|231)?ss|vfmsub(?:132|213|231)?ss"
    r"|vfnmadd(?:132|213|231)?ss|vfnmsub(?:132|213|231)?ss)$",
    re.IGNORECASE,
)
_AVX2_INT_MNEMONIC_RE = re.compile(
    r"^(vpaddd|vpsubd|vpmulld|vpmuldq|vpsrad|vpsrld|vpslld|vmovdqu|vmovdqa|vpbroadcastd)$",
    re.IGNORECASE,
)
_X87_MNEMONIC_RE = re.compile(
    r"^(fld[a-z0-9]*|fstp?|faddp?|fmulp?|fsubr?p?|fdivr?p?|fild|fistp?)$",
    re.IGNORECASE,
)
_PANIC_BOUNDS_RE = re.compile(
    r"(panic_bounds_check|slice_index_order_fail|slice_end_index_len_fail"
    r"|slice_start_index_len_fail|panic_const_add_overflow"
    r"|panic_const_sub_overflow|panic_const_mul_overflow)"
)

_IGNORED_SCAN_DIRS = frozenset({".git", "target", ".lake", "__pycache__", ".venv"})
_MUTATION_IGNORE_PATTERNS = shutil.ignore_patterns(
    ".git",
    "target",
    ".lake",
    "__pycache__",
    "*.rlib",
    "*.so",
    "*.so.*",
    "*.a",
    "*.o",
    "*.olean",
    "*.ilean",
)


# ======================================================================
# Strategy A — C ABI Harness
# ======================================================================


def find_rust_c_abi_lib(ctx: TestContext, link_mode: str = "dynamic") -> Path:
    """Locate Rust C ABI library (libopus_rs.so or libopus_rs.a); hard-fail if missing.

    Never falls back to upstream C libopus.
    """
    if link_mode == "dynamic":
        filename = "libopus_rs.so"
    elif link_mode == "static":
        filename = "libopus_rs.a"
    else:
        ctx.fail(f"Invalid link_mode {link_mode!r}; expected 'dynamic' or 'static'")

    candidate = ctx.paths.rust_bin_dir / filename
    if not candidate.is_file():
        ctx.fail(
            f"Missing Rust C ABI library ({link_mode}): expected {candidate}. "
            "Refusing to fall back to upstream C libopus."
        )
    if candidate.stat().st_size <= 0:
        ctx.fail(f"Rust C ABI library is empty (0 bytes): {candidate}")
    return candidate


def find_c_ref_lib(ctx: TestContext, link_mode: str = "dynamic") -> Path:
    """Locate upstream C reference libopus.{so,a} when explicitly requested."""
    if link_mode == "dynamic":
        filename = "libopus.so"
    elif link_mode == "static":
        filename = "libopus.a"
    else:
        ctx.fail(f"Invalid link_mode {link_mode!r}; expected 'dynamic' or 'static'")

    search_dirs = (
        ctx.paths.c_ref_dir.parent / "lib",
        ctx.paths.c_ref_dir,
        ctx.paths.repo_root / "tools" / "reference" / "lib",
        ctx.paths.repo_root / ".libs",
    )
    for directory in search_dirs:
        cand = directory / filename
        if cand.is_file() and cand.stat().st_size > 0:
            return cand
    ctx.fail(
        f"Missing C reference library {filename!r}; searched {[str(d) for d in search_dirs]}"
    )


def compile_and_run_c_driver(
    ctx: TestContext,
    c_source: str,
    *,
    link_mode: str = "dynamic",
    compiler: str = "gcc",
    extra_cflags: Sequence[str] = (),
    extra_ldflags: Sequence[str] = (),
    driver_name: str = "c_abi_driver",
    use_c_ref_lib: bool = False,
    run_args: Sequence[str] = (),
    timeout: float | None = None,
) -> CmdResult:
    """Compile a C99 driver in ctx.subtmp(driver_name) and execute it."""
    cc_path = ctx.require_tool(compiler)
    include_dir = ctx.paths.include_dir
    ctx.require_file(include_dir / "opus.h", label="C header include/opus.h")

    lib_path = (
        find_c_ref_lib(ctx, link_mode=link_mode)
        if use_c_ref_lib
        else find_rust_c_abi_lib(ctx, link_mode=link_mode)
    )

    work_dir = ctx.subtmp(driver_name)
    src_path = work_dir / f"{driver_name}.c"
    bin_path = work_dir / driver_name
    src_path.write_text(c_source, encoding="utf-8")

    compile_cmd: list[str] = [
        str(cc_path),
        "-std=c99",
        "-O2",
        "-Wall",
        "-Wextra",
        "-Wno-nonnull",
        "-DDISABLE_PTR_CHECK",
        f"-I{include_dir}",
        *extra_cflags,
        str(src_path),
    ]
    if link_mode == "dynamic":
        lib_stem = lib_path.stem
        if lib_stem.startswith("lib"):
            lib_stem = lib_stem[3:]
        compile_cmd.extend(
            [
                f"-L{lib_path.parent}",
                f"-Wl,-rpath,{lib_path.parent}",
                f"-l{lib_stem}",
            ]
        )
    else:
        compile_cmd.append(str(lib_path))

    compile_cmd.extend(["-lm", "-lpthread", "-ldl", *extra_ldflags, "-o", str(bin_path)])

    comp_res = ctx.run(compile_cmd, cwd=work_dir, timeout=timeout)
    ctx.assert_rc(
        comp_res,
        0,
        msg=f"C ABI driver compilation failed ({compiler}, link_mode={link_mode}, lib={lib_path})",
    )

    run_env: dict[str, str | None] | None = None
    if link_mode == "dynamic":
        existing_ld = os.environ.get("LD_LIBRARY_PATH", "")
        new_ld = f"{lib_path.parent}:{existing_ld}" if existing_ld else str(lib_path.parent)
        run_env = {"LD_LIBRARY_PATH": new_ld}

    return ctx.run([str(bin_path), *run_args], cwd=work_dir, env=run_env, timeout=timeout)


# ======================================================================
# Strategy B — Offline Isolated Cargo External Probe
# ======================================================================


def _format_toml_value(val: Any) -> str:
    if isinstance(val, bool):
        return "true" if val else "false"
    if isinstance(val, str):
        escaped = val.replace("\\", "\\\\").replace('"', '\\"')
        return f'"{escaped}"'
    if isinstance(val, Path):
        return _format_toml_value(str(val))
    if isinstance(val, (list, tuple)):
        inner = ", ".join(_format_toml_value(v) for v in val)
        return f"[{inner}]"
    if isinstance(val, dict):
        pairs = ", ".join(f"{k} = {_format_toml_value(v)}" for k, v in val.items())
        return "{ " + pairs + " }"
    return str(val)


def run_external_rust_probe(
    ctx: TestContext,
    rust_main_rs: str,
    *,
    deps: dict[str, dict[str, Any]] | None = None,
    features: tuple[str, ...] | Sequence[str] = (),
    no_default_features: bool = False,
    no_std: bool = False,
    profile: str = "release",
    extra_rustflags: str | None = None,
    check_only: bool = False,
    probe_name: str = "rust_probe",
    timeout: float | None = None,
) -> CmdResult:
    """Build and run (or check) an isolated offline Cargo probe against workspace crates.

    Never modifies workspace Cargo.toml, Cargo.lock, or target/.
    Hard-fails immediately if cargo or any referenced crate Cargo.toml is missing.
    """
    cargo_bin = ctx.require_tool("cargo")

    resolved_deps: dict[str, dict[str, Any]] = {}
    if deps is None:
        opus_path = ctx.paths.repo_root / "rust"
        ctx.require_file(opus_path / "Cargo.toml", label="opus-rs Cargo.toml")
        dep_spec: dict[str, Any] = {
            "package": "opus-rs",
            "path": str(opus_path),
        }
        if no_default_features:
            dep_spec["default-features"] = False
        if features:
            dep_spec["features"] = list(features)
        resolved_deps["opus_rs"] = dep_spec
    else:
        for dep_key, raw_spec in deps.items():
            spec = dict(raw_spec)
            pkg_name = str(spec.get("package", dep_key))
            if "path" in spec:
                p = Path(spec["path"])
                if not p.is_absolute():
                    p = (ctx.paths.repo_root / p).resolve()
            elif pkg_name in WORKSPACE_CRATE_PATHS:
                p = (ctx.paths.repo_root / WORKSPACE_CRATE_PATHS[pkg_name]).resolve()
            elif dep_key in WORKSPACE_CRATE_PATHS:
                p = (ctx.paths.repo_root / WORKSPACE_CRATE_PATHS[dep_key]).resolve()
            else:
                ctx.fail(
                    f"Unknown workspace crate dependency {dep_key!r} (no 'path' specified)"
                )
            ctx.require_file(p / "Cargo.toml", label=f"dependency {dep_key} Cargo.toml")
            spec["path"] = str(p)
            resolved_deps[dep_key] = spec

    pkg_dir = ctx.subtmp(probe_name)
    src_dir = pkg_dir / "src"
    src_dir.mkdir(parents=True, exist_ok=True)

    sanitized_pkg = re.sub(r"[^a-zA-Z0-9_-]", "_", probe_name)
    if not sanitized_pkg or not sanitized_pkg[0].isalpha():
        sanitized_pkg = f"probe_{sanitized_pkg}"

    manifest_lines = [
        "[workspace]",
        "",
        "[package]",
        f'name = "{sanitized_pkg}"',
        'version = "0.1.0"',
        'edition = "2021"',
        "",
        "[dependencies]",
    ]
    for dep_key, spec in resolved_deps.items():
        manifest_lines.append(f"{dep_key} = {_format_toml_value(spec)}")

    manifest_path = pkg_dir / "Cargo.toml"
    manifest_path.write_text("\n".join(manifest_lines) + "\n", encoding="utf-8")

    root_lock = ctx.paths.repo_root / "Cargo.lock"
    if root_lock.is_file():
        shutil.copy2(root_lock, pkg_dir / "Cargo.lock")

    # For #![no_std] verification without a custom panic_handler, stage as a lib crate
    # and run `cargo check --offline --lib`.
    use_lib_target = bool(no_std and "#[panic_handler]" not in rust_main_rs)
    if use_lib_target:
        source_text = rust_main_rs
        if "#![no_std]" not in source_text:
            source_text = "#![no_std]\nextern crate alloc;\n\n" + source_text
        (src_dir / "lib.rs").write_text(source_text, encoding="utf-8")
        effective_check_only = True
    else:
        (src_dir / "main.rs").write_text(rust_main_rs, encoding="utf-8")
        effective_check_only = check_only

    target_dir = ctx.paths.cargo_target_dir
    target_dir.mkdir(parents=True, exist_ok=True)

    subcmd = "check" if effective_check_only else "run"
    cmd: list[str] = [
        str(cargo_bin),
        subcmd,
        "--offline",
        "--manifest-path",
        str(manifest_path),
        "--target-dir",
        str(target_dir),
    ]
    if use_lib_target:
        cmd.append("--lib")
    if profile == "release":
        cmd.append("--release")
    elif profile not in ("dev", "debug"):
        cmd.extend(["--profile", profile])

    env: dict[str, str | None] | None = None
    if extra_rustflags is not None:
        env = {"RUSTFLAGS": extra_rustflags}

    return ctx.run(cmd, cwd=pkg_dir, env=env, timeout=timeout)


# ======================================================================
# Strategy C — Option R1 & Audio Oracles
# ======================================================================


def parse_save_range(text: str) -> list[dict[str, Any]]:
    """Parse xiph/opus-tools diag_range.c --save-range diagnostic output.

    Line format:
      <frame_size>, <nbBytes>, [[<off>, ...], <LP|HYB|MDCT>, <NB|MB|WB|SWB|FB>, <M|S>, <spf>, <rng>](, [...])*
    """
    records: list[dict[str, Any]] = []
    for line_no, raw_line in enumerate(text.splitlines(), start=1):
        line = raw_line.strip()
        if not line:
            continue
        head = _SAVE_RANGE_HEAD_RE.match(line)
        if not head:
            raise ValueError(
                f"Malformed --save-range header at line {line_no}: {raw_line!r}"
            )
        frame_size = int(head.group(1))
        nb_bytes = int(head.group(2))
        rest = head.group(3)

        streams: list[dict[str, Any]] = []
        pos = 0
        while pos < len(rest):
            m = _SAVE_RANGE_STREAM_RE.match(rest, pos)
            if not m:
                raise ValueError(
                    f"Malformed --save-range stream entry at line {line_no} col {pos}: {raw_line!r}"
                )
            offsets_parts = [tok.strip() for tok in m.group(1).split(",")]
            if not offsets_parts or any(not tok.isdigit() for tok in offsets_parts):
                raise ValueError(
                    f"Malformed offset/size list in --save-range line {line_no}: {raw_line!r}"
                )
            offsets = [int(tok) for tok in offsets_parts]
            rng_val = int(m.group(6), 0)
            if not (0 <= rng_val <= 0xFFFFFFFF):
                raise ValueError(
                    f"Out-of-range uint32 final_range {rng_val} at line {line_no}"
                )
            streams.append(
                {
                    "offsets": offsets,
                    "mode": m.group(2),
                    "bandwidth": m.group(3),
                    "channels": m.group(4),
                    "spf": int(m.group(5)),
                    "final_range": rng_val,
                }
            )
            pos = m.end()
            while pos < len(rest) and rest[pos].isspace():
                pos += 1
            if pos < len(rest):
                if rest[pos] != ",":
                    raise ValueError(
                        f"Expected ',' between multistream entries at line {line_no}: {raw_line!r}"
                    )
                pos += 1
                while pos < len(rest) and rest[pos].isspace():
                    pos += 1

        if not streams:
            raise ValueError(f"No stream entries parsed at line {line_no}: {raw_line!r}")

        records.append(
            {
                "line_no": line_no,
                "frame_size": frame_size,
                "nb_bytes": nb_bytes,
                "streams": streams,
                "mode": streams[0]["mode"],
                "bandwidth": streams[0]["bandwidth"],
                "channels": streams[0]["channels"],
                "spf": streams[0]["spf"],
                "final_range": streams[0]["final_range"],
                "final_ranges": [s["final_range"] for s in streams],
            }
        )
    return records


def compare_save_range(enc_text: str, dec_text: str) -> None:
    """Assert non-empty, equal packet count, and bit-exact final_range equality per packet/stream."""
    enc_recs = parse_save_range(enc_text)
    dec_recs = parse_save_range(dec_text)
    if not enc_recs:
        raise AssertionError("Encoder --save-range output is empty")
    if not dec_recs:
        raise AssertionError("Decoder --save-range output is empty")
    if len(enc_recs) != len(dec_recs):
        raise AssertionError(
            f"--save-range packet count mismatch: encoder={len(enc_recs)} vs decoder={len(dec_recs)}"
        )
    for idx, (e, d) in enumerate(zip(enc_recs, dec_recs)):
        e_ranges = e["final_ranges"]
        d_ranges = d["final_ranges"]
        if len(e_ranges) != len(d_ranges):
            raise AssertionError(
                f"--save-range stream count mismatch at packet {idx}: "
                f"encoder={len(e_ranges)} vs decoder={len(d_ranges)}"
            )
        for s_idx, (er, dr) in enumerate(zip(e_ranges, d_ranges)):
            if er != dr:
                raise AssertionError(
                    f"--save-range final_range mismatch at packet {idx} stream {s_idx}: "
                    f"encoder={er} (0x{er:08x}) vs decoder={dr} (0x{dr:08x})"
                )


def parse_opus_compare_output(
    text: str,
) -> tuple[bool, float | None, float | None]:
    """Parse upstream C opus_compare output into (passed, quality_q_pct, weighted_error)."""
    has_pass = _OPUS_COMPARE_PASS_RE.search(text) is not None
    has_fail = _OPUS_COMPARE_FAIL_RE.search(text) is not None
    if not has_pass and not has_fail:
        raise ValueError(f"Unrecognized opus_compare output (no PASS/FAIL line): {text!r}")
    if has_pass and has_fail:
        raise ValueError(f"Ambiguous opus_compare output (both PASS and FAIL): {text!r}")

    q_match = _OPUS_COMPARE_Q_RE.search(text)
    err_match = _OPUS_COMPARE_ERR_RE.search(text)
    q_val = float(q_match.group(1)) if q_match else None
    err_val = float(err_match.group(1)) if err_match else None
    return has_pass, q_val, err_val


def parse_wav_or_fail(
    ctx: TestContext,
    data: bytes,
    *,
    allow_implausible_size: bool = False,
    label: str = "WAV",
) -> wav.WavData:
    """Parse WAV bytes or convert malformed binary errors into a clean FAIL (AssertionError)."""
    try:
        return wav.parse_wav(data, allow_implausible_size=allow_implausible_size)
    except (ValueError, IndexError, KeyError, struct.error) as exc:
        ctx.fail(f"Failed to parse {label} ({len(data)} bytes): {exc}")


def parse_ogg_opus_or_fail(
    ctx: TestContext,
    data: bytes,
    *,
    min_streams: int = 1,
    strict_crc: bool = True,
    strict_utf8: bool = True,
    label: str = "Ogg Opus",
) -> list[ogg_opus.OggOpusStream]:
    """Parse Ogg Opus bytes or convert malformed binary / empty stream errors into clean FAIL."""
    try:
        streams = ogg_opus.parse_ogg_opus_stream(
            data,
            strict_crc=strict_crc,
            strict_utf8=strict_utf8,
        )
    except (ValueError, IndexError, KeyError, struct.error) as exc:
        ctx.fail(f"Failed to parse {label} ({len(data)} bytes): {exc}")
    if len(streams) < min_streams:
        ctx.fail(
            f"Expected at least {min_streams} {label} stream(s), found {len(streams)} ({len(data)} bytes)"
        )
    return streams


def parse_save_range_or_fail(
    ctx: TestContext,
    text: str,
    *,
    label: str = "--save-range",
) -> list[dict[str, Any]]:
    """Parse --save-range text or convert malformed output errors into a clean FAIL."""
    try:
        return parse_save_range(text)
    except (ValueError, IndexError, KeyError, struct.error) as exc:
        ctx.fail(f"Failed to parse {label} output: {exc}")


def compare_save_range_or_fail(
    ctx: TestContext,
    enc_text: str,
    dec_text: str,
) -> None:
    """Compare encoder/decoder --save-range text, converting parse errors into clean FAIL."""
    try:
        compare_save_range(enc_text, dec_text)
    except (ValueError, IndexError, KeyError, struct.error) as exc:
        ctx.fail(f"Failed to compare --save-range outputs: {exc}")


def parse_opus_compare_or_fail(
    ctx: TestContext,
    text: str,
    *,
    label: str = "opus_compare",
) -> tuple[bool, float | None, float | None]:
    """Parse opus_compare output or convert unrecognized output into a clean FAIL."""
    try:
        return parse_opus_compare_output(text)
    except (ValueError, IndexError, KeyError, struct.error) as exc:
        ctx.fail(f"Failed to parse {label} output: {exc}")


def _upmix_mono_pcm16_to_stereo(ctx: TestContext, mono_path: Path) -> Path:
    """Duplicate each 16-bit LE mono sample (s -> s, s) into a temp stereo file inside ctx.tmp_dir.

    Upstream src/opus_compare.c ALWAYS reads <file1.sw> (ref_pcm) as 48 kHz 2-channel stereo.
    """
    raw = mono_path.read_bytes()
    if len(raw) == 0 or (len(raw) & 1) != 0:
        ctx.fail(
            f"Cannot upmix mono 16-bit LE PCM {mono_path}: invalid byte length {len(raw)}"
        )
    stereo_buf = bytearray(len(raw) * 2)
    stereo_buf[0::4] = raw[0::2]
    stereo_buf[1::4] = raw[1::2]
    stereo_buf[2::4] = raw[0::2]
    stereo_buf[3::4] = raw[1::2]

    upmix_dir = ctx.subtmp("_opus_compare_upmix")
    fd, tmp_name = tempfile.mkstemp(
        prefix=f"{mono_path.stem}_st_",
        suffix=".pcm",
        dir=upmix_dir,
    )
    os.close(fd)
    out_path = Path(tmp_name)
    out_path.write_bytes(bytes(stereo_buf))
    return out_path


def run_opus_compare(
    ctx: TestContext,
    ref_pcm: Path,
    test_pcm: Path,
    *,
    stereo: bool = True,
    rate: int = 48000,
    min_q: float = 0.0,
    ref_is_mono: bool = False,
) -> tuple[float, float]:
    """Run C reference opus_compare (enforcing strict `-s` before `-r <rate>` ordering).

    When ``ref_is_mono=True``, duplicates each 16-bit LE sample of ``ref_pcm`` into a temporary
    2-channel stereo file in ``ctx.tmp_dir`` because upstream ``src/opus_compare.c`` always reads
    its first file argument as 48 kHz 2-channel stereo.
    """
    if rate not in _VALID_OPUS_COMPARE_RATES:
        ctx.fail(
            f"Invalid opus_compare rate {rate}; expected one of {_VALID_OPUS_COMPARE_RATES}"
        )
    opus_compare_bin = ctx.require_bin("opus_compare", from_c_ref=True)
    ctx.require_file(ref_pcm, label="opus_compare reference PCM")
    ctx.require_file(test_pcm, label="opus_compare test PCM")

    temp_ref: Path | None = None
    actual_ref = ref_pcm
    if ref_is_mono:
        temp_ref = _upmix_mono_pcm16_to_stereo(ctx, ref_pcm)
        actual_ref = temp_ref

    try:
        cmd: list[str] = [str(opus_compare_bin)]
        if stereo:
            cmd.append("-s")
        cmd.extend(["-r", str(rate), str(actual_ref), str(test_pcm)])

        res = ctx.run(cmd)
    finally:
        if temp_ref is not None:
            temp_ref.unlink(missing_ok=True)

    ctx.assert_rc(res, 0, msg="opus_compare failed")
    passed, q_val, err_val = parse_opus_compare_or_fail(
        ctx, res.combined_text, label="opus_compare"
    )

    ctx.assert_true(passed, f"opus_compare reported FAIL:\n{res.combined_text}")
    if q_val is None or err_val is None:
        ctx.fail(
            f"opus_compare output missing quality metric or weighted error:\n{res.combined_text}"
        )
    ctx.assert_ge(
        q_val,
        min_q,
        msg=f"opus_compare quality Q={q_val:.2f}% below threshold {min_q:.2f}%",
    )
    return q_val, err_val


def run_opus_compare_rfc8251(
    ctx: TestContext,
    ref_primary: Path,
    ref_alt: Path,
    test_pcm: Path,
    *,
    stereo: bool,
    rate: int = 48000,
    min_q: float = 0.0,
) -> tuple[float, float, str]:
    """Run RFC 8251 opus_compare against ref_primary (.dec) or fallback ref_alt (m.dec).

    Per RFC 8251 and upstream tests/run_vectors.sh, both .dec and m.dec are 48 kHz stereo
    reference files; a conformant decoder passes when EITHER reference achieves PASS with Q >= min_q.
    Returns (q_val, err_val, matched_ref_filename).
    """
    if rate not in _VALID_OPUS_COMPARE_RATES:
        ctx.fail(
            f"Invalid opus_compare rate {rate}; expected one of {_VALID_OPUS_COMPARE_RATES}"
        )
    opus_compare_bin = ctx.require_bin("opus_compare", from_c_ref=True)
    ctx.require_file(ref_primary, label="RFC 8251 primary reference (.dec)")
    ctx.require_file(ref_alt, label="RFC 8251 alternate reference (m.dec)")
    ctx.require_file(test_pcm, label="opus_compare test PCM")

    diagnostics: list[str] = []
    for ref_path in (ref_primary, ref_alt):
        cmd: list[str] = [str(opus_compare_bin)]
        if stereo:
            cmd.append("-s")
        cmd.extend(["-r", str(rate), str(ref_path), str(test_pcm)])
        res = ctx.run(cmd)
        if res.returncode == 0:
            try:
                passed, q_val, err_val = parse_opus_compare_output(res.combined_text)
            except ValueError as exc:
                diagnostics.append(
                    f"[{ref_path.name}] rc=0 parse error: {exc}"
                )
                continue
            if passed and q_val is not None and err_val is not None and q_val >= min_q:
                return q_val, err_val, ref_path.name
            diagnostics.append(
                f"[{ref_path.name}] rc=0 passed={passed} Q={q_val} err={err_val} (min_q={min_q})"
            )
        else:
            diagnostics.append(
                f"[{ref_path.name}] rc={res.returncode}: {res.combined_text.strip()}"
            )

    ctx.fail(
        f"RFC 8251 opus_compare failed against BOTH {ref_primary.name} and {ref_alt.name} "
        f"(stereo={stereo}, rate={rate}, min_q={min_q}):\n  "
        + "\n  ".join(diagnostics)
    )


def parse_lean_axioms(output: str) -> dict[str, set[str]]:
    """Parse Lean 4 `#print axioms <thm>` output into {theorem_name: set(axioms)}."""
    parsed: dict[str, set[str]] = {}
    for raw_line in output.splitlines():
        line = raw_line.strip()
        if not line:
            continue
        m_list = _LEAN_AXIOMS_LIST_RE.match(line)
        if m_list:
            thm = m_list.group(1)
            raw_axs = m_list.group(2).strip()
            axioms = {ax.strip() for ax in raw_axs.split(",") if ax.strip()} if raw_axs else set()
            parsed[thm] = axioms
            continue
        m_none = _LEAN_AXIOMS_NONE_RE.match(line)
        if m_none:
            parsed[m_none.group(1)] = set()
    return parsed


def assert_lean_axioms_clean(
    output: str,
    *,
    allowed_axioms: frozenset[str] = STANDARD_LEAN_AXIOMS,
    min_theorems: int = 1,
) -> dict[str, set[str]]:
    """Assert every theorem uses ONLY subsets of standard Lean 4 axioms (no sorryAx/custom)."""
    parsed = parse_lean_axioms(output)
    if len(parsed) < min_theorems:
        raise AssertionError(
            f"Expected at least {min_theorems} theorem(s) in `#print axioms` output, "
            f"found {len(parsed)}"
        )
    violations: list[str] = []
    for thm, axioms in parsed.items():
        bad = sorted(axioms - allowed_axioms)
        if bad:
            violations.append(f"{thm}: disallowed axioms {bad}")
    if violations:
        raise AssertionError(
            "Lean axiom gate violation (allowed: "
            f"{sorted(allowed_axioms)}):\n  " + "\n  ".join(violations)
        )
    return parsed


def extract_rust_hex_constants(text: str) -> list[int]:
    """Extract all f32::from_bits(0xXXXXXXXX) constants from Rust source (ignoring comments)."""
    cleaned = _RUST_BLOCK_COMMENT_RE.sub("", text)
    cleaned = _RUST_LINE_COMMENT_RE.sub("", cleaned)
    values: list[int] = []
    for m in _RUST_HEX_FROM_BITS_RE.finditer(cleaned):
        raw_hex = m.group(1).replace("_", "")
        val = int(raw_hex, 16)
        if not (0 <= val <= 0xFFFFFFFF):
            raise ValueError(f"Rust f32::from_bits literal out of u32 range: 0x{raw_hex}")
        values.append(val)
    return values


def extract_lean_hex_constants(text: str) -> list[int]:
    """Extract IEEE-754 32-bit hex constants (toBits32/ofBits/8-digit 0x...) from Lean source."""
    cleaned = _LEAN_BLOCK_COMMENT_RE.sub("", text)
    cleaned = _LEAN_LINE_COMMENT_RE.sub("", cleaned)
    values: list[int] = []
    for m in _LEAN_HEX_CONST_RE.finditer(cleaned):
        raw_hex = (m.group(1) or m.group(2)).replace("_", "")
        val = int(raw_hex, 16)
        if not (0 <= val <= 0xFFFFFFFF):
            raise ValueError(f"Lean hex constant out of u32 range: 0x{raw_hex}")
        values.append(val)
    return values


def _extract_mnemonic(insn_tail: str) -> str:
    """Extract the first assembly instruction mnemonic from an objdump instruction line."""
    # objdump -d format is typically: "<hex bytes>\t<mnemonic> <operands>"
    if "\t" in insn_tail:
        after_tab = insn_tail.split("\t", 1)[1].strip()
    else:
        hex_stripped = _OBJDUMP_HEX_PREFIX_RE.match(insn_tail)
        after_tab = hex_stripped.group(1).strip() if hex_stripped else insn_tail.strip()
    if not after_tab:
        return ""
    # Skip common prefixes like lock/rep/repz/data16 if present
    tokens = after_tab.split()
    for tok in tokens:
        if tok.lower() in {"lock", "rep", "repz", "repe", "repne", "repnz", "data16", "rex", "rex.w"}:
            continue
        return tok.lower()
    return ""


def analyze_objdump_disasm(
    disasm_text: str,
    *,
    symbol_filter: str | None = None,
) -> dict[str, Any]:
    """Analyze GNU objdump -d disassembly for Option R1 numerical & safety contracts."""
    sym_rx = re.compile(symbol_filter) if symbol_filter is not None else None

    fma_ops = 0
    fma_by_mnemonic: dict[str, int] = {}
    fma_ss_ops = 0
    avx2_int_ops = 0
    avx2_int_by_mnemonic: dict[str, int] = {}
    panic_bounds_checks = 0
    panic_bounds_lines: list[str] = []
    x87_ops = 0
    x87_by_mnemonic: dict[str, int] = {}
    constprop_symbols: list[str] = []
    matched_symbols: list[str] = []
    instruction_count = 0

    current_sym: str | None = None
    in_selected = sym_rx is None

    for raw_line in disasm_text.splitlines():
        sym_m = _OBJDUMP_SYM_RE.match(raw_line)
        if sym_m:
            current_sym = sym_m.group(1)
            in_selected = True if sym_rx is None else (sym_rx.search(current_sym) is not None)
            if in_selected:
                matched_symbols.append(current_sym)
                if ".constprop" in current_sym:
                    constprop_symbols.append(current_sym)
            continue

        if not in_selected:
            continue

        # Check panic/bounds-check references anywhere in selected instruction lines
        if _PANIC_BOUNDS_RE.search(raw_line):
            panic_bounds_checks += 1
            panic_bounds_lines.append(raw_line.strip())

        addr_m = _OBJDUMP_INSN_ADDR_RE.match(raw_line)
        if not addr_m:
            continue

        mnemonic = _extract_mnemonic(addr_m.group(1))
        if not mnemonic:
            continue
        instruction_count += 1

        if _FMA_MNEMONIC_RE.match(mnemonic):
            fma_ops += 1
            fma_by_mnemonic[mnemonic] = fma_by_mnemonic.get(mnemonic, 0) + 1
        elif _FMA_SCALAR_MNEMONIC_RE.match(mnemonic):
            fma_ss_ops += 1
        elif _AVX2_INT_MNEMONIC_RE.match(mnemonic):
            avx2_int_ops += 1
            avx2_int_by_mnemonic[mnemonic] = avx2_int_by_mnemonic.get(mnemonic, 0) + 1
        elif _X87_MNEMONIC_RE.match(mnemonic):
            x87_ops += 1
            x87_by_mnemonic[mnemonic] = x87_by_mnemonic.get(mnemonic, 0) + 1

    return {
        "matched_symbols": matched_symbols,
        "instruction_count": instruction_count,
        "fma_ops": fma_ops,
        "fma_by_mnemonic": fma_by_mnemonic,
        "fma_ss_ops": fma_ss_ops,
        "avx2_int_ops": avx2_int_ops,
        "avx2_int_by_mnemonic": avx2_int_by_mnemonic,
        "panic_bounds_checks": panic_bounds_checks,
        "panic_bounds_lines": panic_bounds_lines,
        "x87_ops": x87_ops,
        "x87_by_mnemonic": x87_by_mnemonic,
        "constprop_symbols": constprop_symbols,
        "constprop_count": len(constprop_symbols),
    }


def _strip_comments_preserve_lines(
    content: str,
    *,
    line_tok: str | None,
    block_open: str | None = None,
    block_close: str | None = None,
    allow_nested: bool = False,
) -> str:
    """Strip line and block comments while strictly preserving line numbers."""
    if block_open is None or block_close is None:
        if line_tok is None:
            return content
        rx = re.compile(re.escape(line_tok) + r"[^\n]*")
        return rx.sub("", content)

    out: list[str] = []
    i = 0
    n = len(content)
    depth = 0
    olen = len(block_open)
    clen = len(block_close)
    ltlen = len(line_tok) if line_tok else 0

    while i < n:
        if depth == 0:
            if line_tok and content.startswith(line_tok, i):
                nl = content.find("\n", i + ltlen)
                if nl == -1:
                    break
                out.append("\n")
                i = nl + 1
            elif content.startswith(block_open, i):
                depth = 1
                out.append(" " * olen)
                i += olen
            else:
                out.append(content[i])
                i += 1
        else:
            if allow_nested and content.startswith(block_open, i):
                depth += 1
                out.append(" " * olen)
                i += olen
            elif content.startswith(block_close, i):
                depth -= 1
                out.append(" " * clen)
                i += clen
            elif content[i] == "\n":
                out.append("\n")
                i += 1
            else:
                out.append(" ")
                i += 1
    return "".join(out)


def _strip_file_comments_preserve_lines(file_path: Path, content: str) -> str:
    suffix = file_path.suffix.lower()
    if suffix == ".lean":
        return _strip_comments_preserve_lines(
            content, line_tok="--", block_open="/-", block_close="-/", allow_nested=True
        )
    if suffix in _C_STYLE_BLOCK_SUFFIXES:
        return _strip_comments_preserve_lines(
            content,
            line_tok="//",
            block_open="/*",
            block_close="*/",
            allow_nested=(suffix == ".rs"),
        )
    if suffix in _HASH_COMMENT_SUFFIXES or file_path.name == "Makefile":
        return _HASH_LINE_COMMENT_RE.sub("", content)
    return _RUST_LINE_COMMENT_RE.sub("", content)


def scan_forbidden_patterns(
    paths: Sequence[Path],
    patterns: Sequence[str],
    *,
    allow_files: set[str] | frozenset[str] = frozenset(),
    extensions: tuple[str, ...] | None = None,
    ignore_comments: bool = False,
) -> list[tuple[Path, int, str]]:
    """Scan files/directories for forbidden regex patterns, skipping build/VCS dirs."""
    compiled = [re.compile(pat) for pat in patterns]
    files_to_scan: list[Path] = []

    for entry in paths:
        p = Path(entry)
        if p.is_file():
            files_to_scan.append(p)
        elif p.is_dir():
            for root_str, dirnames, filenames in os.walk(p):
                dirnames[:] = sorted(
                    d for d in dirnames if d not in _IGNORED_SCAN_DIRS
                )
                root_path = Path(root_str)
                for fname in sorted(filenames):
                    files_to_scan.append(root_path / fname)

    matches: list[tuple[Path, int, str]] = []
    for file_path in sorted(set(files_to_scan)):
        if extensions is not None and file_path.suffix not in extensions:
            continue
        posix = file_path.as_posix()
        if file_path.name in allow_files or any(
            posix.endswith("/" + af.lstrip("/")) or posix == af
            for af in allow_files
        ):
            continue
        try:
            content = file_path.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        raw_lines = content.splitlines()
        if ignore_comments:
            cleaned = _strip_file_comments_preserve_lines(file_path, content)
            check_lines = cleaned.splitlines()
        else:
            check_lines = raw_lines

        for line_no, raw_line in enumerate(raw_lines, start=1):
            check_line = check_lines[line_no - 1] if (line_no - 1) < len(check_lines) else ""
            if any(rx.search(check_line) for rx in compiled):
                matches.append((file_path, line_no, raw_line))
    return matches


def stage_mutated_repo_copy(
    ctx: TestContext,
    target_relpath: str,
    mutator: Callable[[str], str],
    copy_name: str = "mut_repo",
) -> Path:
    """Create a lightweight isolated copy of source/proof/script trees and mutate one file.

    Never touches the live repository and never copies target/, .lake/, or .git/.
    """
    src_root = ctx.paths.repo_root
    src_target = (src_root / target_relpath).resolve()
    try:
        src_target.relative_to(src_root.resolve())
    except ValueError as exc:
        ctx.fail(f"target_relpath {target_relpath!r} escapes repo_root: {exc}")
    ctx.require_file(src_target, label=f"mutation target {target_relpath}")

    dst_root = ctx.subtmp(copy_name)

    def _copy_if_exists(rel: str) -> None:
        src = src_root / rel
        dst = dst_root / rel
        if not src.exists():
            return
        if src.is_dir():
            if dst.exists():
                shutil.rmtree(dst)
            shutil.copytree(src, dst, ignore=_MUTATION_IGNORE_PATTERNS)
        elif src.is_file():
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, dst)

    for rel_item in (
        "Cargo.toml",
        "SPECS.md",
        "COPYING",
        "rust/Cargo.toml",
        "rust/src",
        "rust/math/Cargo.toml",
        "rust/math/src",
        "crates",
        "proofs",
        "scripts",
    ):
        _copy_if_exists(rel_item)

    dst_target = dst_root / target_relpath
    if not dst_target.is_file():
        dst_target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src_target, dst_target)

    original_text = dst_target.read_text(encoding="utf-8")
    mutated_text = mutator(original_text)
    if mutated_text == original_text:
        ctx.fail(
            f"Mutator produced no change on {target_relpath!r}; refusing vacuous mutation test"
        )
    dst_target.write_text(mutated_text, encoding="utf-8")
    return dst_root


def run_audit_on_mutated_copy(
    ctx: TestContext,
    target_relpath: str,
    mutator: Callable[[str], str],
    *,
    copy_name: str = "mut_audit",
    timeout: float | None = None,
) -> CmdResult:
    """Stage a mutated temp repo copy and execute scripts/audit_option_r1.sh against it."""
    dst_root = stage_mutated_repo_copy(
        ctx, target_relpath, mutator, copy_name=copy_name
    )
    audit_script = dst_root / "scripts" / "audit_option_r1.sh"
    ctx.require_file(audit_script, label="scripts/audit_option_r1.sh")
    os.chmod(audit_script, os.stat(audit_script).st_mode | 0o111)
    return ctx.run(
        [str(audit_script), str(dst_root)],
        cwd=dst_root,
        env={"OPUS_RS_ROOT": str(dst_root)},
        timeout=timeout,
    )


__all__ = [
    "WORKSPACE_CRATE_PATHS",
    "find_rust_c_abi_lib",
    "find_c_ref_lib",
    "compile_and_run_c_driver",
    "run_external_rust_probe",
    "parse_save_range",
    "compare_save_range",
    "parse_opus_compare_output",
    "parse_wav_or_fail",
    "parse_ogg_opus_or_fail",
    "parse_save_range_or_fail",
    "compare_save_range_or_fail",
    "parse_opus_compare_or_fail",
    "run_opus_compare",
    "run_opus_compare_rfc8251",
    "parse_lean_axioms",
    "assert_lean_axioms_clean",
    "extract_rust_hex_constants",
    "extract_lean_hex_constants",
    "analyze_objdump_disasm",
    "scan_forbidden_patterns",
    "stage_mutated_repo_copy",
    "run_audit_on_mutated_copy",
]
