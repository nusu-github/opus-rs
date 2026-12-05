"""Opaque-box E2E tests for F01–F05 (Option R1 toolchain, workspace, upstream de57d49 deltas).

Covers:
- F01: Option R1 Toolchain & Oracles (5 T1 + 5 T2)
- F02: PR #1 Base & Workspace Setup (5 T1 + 5 T2)
- F03: Upstream 503d81b1..de57d49 Core Delta (5 T1 + 5 T2)
- F04: Upstream 503d81b1..de57d49 QEXT/PFA Delta (5 T1 + 5 T2)
- F05: Upstream 503d81b1..de57d49 DNN/WASM Delta (5 T1 + 5 T2)
Total: 50 tests (25 Tier 1 + 25 Tier 2).
"""

from __future__ import annotations

import os
import re
import struct
from pathlib import Path

from e2e.lib import ogg_opus, pcm
from e2e.lib.harness import TestContext, register_test
from e2e.lib.probes import (
    compile_and_run_c_driver,
    parse_opus_compare_or_fail,
    run_external_rust_probe,
    run_opus_compare,
    scan_forbidden_patterns,
)

# Shared Rust extern "C" block for feature-gated opaque-box probes via `c-abi`.
_RUST_OPUS_FFI_DECLS = r"""
use core::ffi::{c_char, c_int, c_uchar, c_void};

#[repr(C)]
pub struct OpusEncoder { _private: [u8; 0] }
#[repr(C)]
pub struct OpusDecoder { _private: [u8; 0] }
#[repr(C)]
pub struct OpusDREDDecoder { _private: [u8; 0] }
#[repr(C)]
pub struct OpusDRED { _private: [u8; 0] }
#[repr(C)]
pub struct OpusCustomMode { _private: [u8; 0] }
#[repr(C)]
pub struct OpusCustomEncoder { _private: [u8; 0] }
#[repr(C)]
pub struct OpusCustomDecoder { _private: [u8; 0] }

#[allow(dead_code)]
const OPUS_OK: c_int = 0;
#[allow(dead_code)]
const OPUS_BAD_ARG: c_int = -1;
#[allow(dead_code)]
const OPUS_BUFFER_TOO_SMALL: c_int = -2;
#[allow(dead_code)]
const OPUS_INVALID_PACKET: c_int = -4;
#[allow(dead_code)]
const OPUS_UNIMPLEMENTED: c_int = -5;

#[allow(dead_code)]
const OPUS_APPLICATION_VOIP: c_int = 2048;
#[allow(dead_code)]
const OPUS_APPLICATION_AUDIO: c_int = 2049;
#[allow(dead_code)]
const OPUS_APPLICATION_RESTRICTED_LOWDELAY: c_int = 2051;
#[allow(dead_code)]
const OPUS_APPLICATION_RESTRICTED_SILK: c_int = 2052;
#[allow(dead_code)]
const OPUS_APPLICATION_RESTRICTED_CELT: c_int = 2053;

#[allow(dead_code)]
const OPUS_BANDWIDTH_WIDEBAND: c_int = 1103;
#[allow(dead_code)]
const OPUS_BANDWIDTH_FULLBAND: c_int = 1105;

#[allow(dead_code)]
const OPUS_SET_BITRATE_REQUEST: c_int = 4002;
#[allow(dead_code)]
const OPUS_SET_MAX_BANDWIDTH_REQUEST: c_int = 4004;
#[allow(dead_code)]
const OPUS_SET_BANDWIDTH_REQUEST: c_int = 4008;
#[allow(dead_code)]
const OPUS_SET_COMPLEXITY_REQUEST: c_int = 4010;
#[allow(dead_code)]
const OPUS_SET_DTX_REQUEST: c_int = 4016;
#[allow(dead_code)]
const OPUS_RESET_STATE: c_int = 4028;
#[allow(dead_code)]
const OPUS_GET_FINAL_RANGE_REQUEST: c_int = 4031;
#[allow(dead_code)]
const OPUS_SET_GAIN_REQUEST: c_int = 4034;
#[allow(dead_code)]
const OPUS_GET_GAIN_REQUEST: c_int = 4045;
#[allow(dead_code)]
const OPUS_SET_DRED_DURATION_REQUEST: c_int = 4050;
#[allow(dead_code)]
const OPUS_GET_DRED_DURATION_REQUEST: c_int = 4051;
#[allow(dead_code)]
const OPUS_SET_DNN_BLOB_REQUEST: c_int = 4052;
#[allow(dead_code)]
const OPUS_SET_OSCE_BWE_REQUEST: c_int = 4054;
#[allow(dead_code)]
const OPUS_GET_OSCE_BWE_REQUEST: c_int = 4055;
#[allow(dead_code)]
const OPUS_SET_QEXT_REQUEST: c_int = 4056;
#[allow(dead_code)]
const OPUS_GET_QEXT_REQUEST: c_int = 4057;
#[allow(dead_code)]
const OPUS_SET_IGNORE_EXTENSIONS_REQUEST: c_int = 4058;
#[allow(dead_code)]
const OPUS_GET_IGNORE_EXTENSIONS_REQUEST: c_int = 4059;

extern "C" {
    fn opus_encoder_create(fs: i32, channels: c_int, application: c_int, error: *mut c_int) -> *mut OpusEncoder;
    fn opus_encoder_destroy(st: *mut OpusEncoder);
    fn opus_encode(st: *mut OpusEncoder, pcm: *const i16, frame_size: c_int, data: *mut c_uchar, max_data_bytes: i32) -> i32;
    fn opus_encode24(st: *mut OpusEncoder, pcm: *const i32, frame_size: c_int, data: *mut c_uchar, max_data_bytes: i32) -> i32;
    fn opus_encode_float(st: *mut OpusEncoder, pcm: *const f32, frame_size: c_int, data: *mut c_uchar, max_data_bytes: i32) -> i32;
    fn opus_encoder_ctl(st: *mut OpusEncoder, request: c_int, ...) -> c_int;

    fn opus_decoder_create(fs: i32, channels: c_int, error: *mut c_int) -> *mut OpusDecoder;
    fn opus_decoder_destroy(st: *mut OpusDecoder);
    fn opus_decode(st: *mut OpusDecoder, data: *const c_uchar, len: i32, pcm: *mut i16, frame_size: c_int, decode_fec: c_int) -> c_int;
    fn opus_decode24(st: *mut OpusDecoder, data: *const c_uchar, len: i32, pcm: *mut i32, frame_size: c_int, decode_fec: c_int) -> c_int;
    fn opus_decode_float(st: *mut OpusDecoder, data: *const c_uchar, len: i32, pcm: *mut f32, frame_size: c_int, decode_fec: c_int) -> c_int;
    fn opus_decoder_ctl(st: *mut OpusDecoder, request: c_int, ...) -> c_int;

    fn opus_get_version_string() -> *const c_char;
}
"""


def _find_bundled_z3(ctx: TestContext, verus_path: Path) -> Path:
    """Locate z3 alongside verus (including resolved symlink target dir) or standard tool paths."""
    return ctx.require_tool(
        "z3",
        extra_paths=(verus_path.parent, verus_path.resolve().parent),
    )


# ======================================================================
# F01 — Option R1 Toolchain & Oracles
# ======================================================================


@register_test(
    "F01_T1_01_verus_and_z3_version",
    1,
    ("F01",),
    "Verus >= 0.2026.11 and bundled Z3 4.16.0 execute cleanly",
)
def test_f01_t1_01_verus_and_z3_version(ctx: TestContext) -> None:
    verus = ctx.require_tool("verus")
    res_v = ctx.run([str(verus), "--version"])
    ctx.assert_rc(res_v, 0, "verus --version failed")
    m = re.search(r"0\.(\d{4})\.(\d{2})(?:\.(\d{2}))?", res_v.combined_text)
    ctx.assert_true(
        m is not None,
        f"Could not parse Verus version from output: {res_v.combined_text!r}",
    )
    assert m is not None
    ver_tuple = (int(m.group(1)), int(m.group(2)), int(m.group(3) or "0"))
    ctx.assert_ge(
        ver_tuple,
        (2026, 11, 0),
        f"Verus version {ver_tuple} is older than required 0.2026.11",
    )

    z3 = _find_bundled_z3(ctx, verus)
    res_z = ctx.run([str(z3), "--version"])
    ctx.assert_rc(res_z, 0, "z3 --version failed")
    ctx.assert_contains(
        "4.16.0",
        res_z.combined_text,
        "Bundled Z3 version must report 4.16.0",
    )


@register_test(
    "F01_T1_02_gappa_standalone_runs",
    1,
    ("F01",),
    "Standalone Gappa 1.4.1 verifies a minimal proof script in < 2s",
)
def test_f01_t1_02_gappa_standalone_runs(ctx: TestContext) -> None:
    gappa = ctx.require_tool("gappa")
    res_v = ctx.run([str(gappa), "--version"])
    ctx.assert_rc(res_v, 0, "gappa --version failed")
    ctx.assert_contains("1.4.1", res_v.combined_text, "Expected Gappa 1.4.1")

    gfile = ctx.tmp_dir / "trivial.g"
    gfile.write_text("{ x in [1, 2] -> x - x in [0, 0] }\n", encoding="utf-8")
    res = ctx.run([str(gappa), str(gfile)], timeout=10.0)
    ctx.assert_rc(res, 0, "Gappa failed on trivial sound proof")
    ctx.assert_lt(res.elapsed_s, 2.0, "Gappa minimal proof exceeded 2s budget")


@register_test(
    "F01_T1_03_lean4_mathlib_floatlib_toolchain",
    1,
    ("F01",),
    "Lean 4 v4.36.0 + Mathlib v4.36.0 + FloatLib v4.3.0 pinned and executable",
)
def test_f01_t1_03_lean4_mathlib_floatlib_toolchain(ctx: TestContext) -> None:
    lean_dir = ctx.paths.proofs_dir / "lean"
    tc_file = ctx.require_file(lean_dir / "lean-toolchain", "proofs/lean/lean-toolchain")
    tc_text = tc_file.read_text(encoding="utf-8").strip()
    ctx.assert_eq(
        tc_text,
        "leanprover/lean4:v4.36.0",
        "proofs/lean/lean-toolchain must pin leanprover/lean4:v4.36.0",
    )

    lakefile = lean_dir / "lakefile.lean"
    if not lakefile.is_file():
        lakefile = lean_dir / "lakefile.toml"
    ctx.require_file(lakefile, "proofs/lean/lakefile.{lean,toml}")
    manifest = ctx.require_file(
        lean_dir / "lake-manifest.json", "proofs/lean/lake-manifest.json"
    )
    combined_cfg = (
        lakefile.read_text(encoding="utf-8") + "\n" + manifest.read_text(encoding="utf-8")
    )
    ctx.assert_true(
        "mathlib" in combined_cfg.lower() and "4.36.0" in combined_cfg,
        "Expected mathlib v4.36.0 dependency in Lean lakefile/manifest",
    )
    ctx.assert_true(
        "floatlib" in combined_cfg.lower() and "4.3.0" in combined_cfg,
        "Expected FloatLib v4.3.0 dependency in Lean lakefile/manifest",
    )

    lean_bin = ctx.require_tool("lean")
    res = ctx.run([str(lean_bin), "--version"], cwd=lean_dir)
    ctx.assert_rc(res, 0, "lean --version failed")
    ctx.assert_contains("4.36.0", res.combined_text, "Expected Lean 4.36.0")


@register_test(
    "F01_T1_04_c_reference_oracles_present",
    1,
    ("F01",),
    "C reference opus_demo & opus_compare exist and opus_compare scores identical PCM at 100.0%",
)
def test_f01_t1_04_c_reference_oracles_present(ctx: TestContext) -> None:
    ctx.require_bin("opus_demo", from_c_ref=True)
    ctx.require_bin("opus_compare", from_c_ref=True)

    # Generate 200 ms of 48 kHz stereo 16-bit LE sine wave (>= 960 samples).
    samples = pcm.gen_sine(48000, 9600, channels=2, base_freq=440.0, ch_step_hz=220.0, amp=0.5)
    raw = pcm.pack_pcm(samples, bits=16, is_float=False, endian="<")
    p_ref = ctx.tmp_dir / "ref.pcm"
    p_tst = ctx.tmp_dir / "tst.pcm"
    p_ref.write_bytes(raw)
    p_tst.write_bytes(raw)

    q_val, err_val = run_opus_compare(ctx, p_ref, p_tst, stereo=True, rate=48000, min_q=99.9)
    ctx.assert_close(q_val, 100.0, abs_tol=0.1, msg="Identical PCM must score 100.0%")
    ctx.assert_le(err_val, 1e-6, "Identical PCM weighted error should be ~0")


@register_test(
    "F01_T1_05_rfc8251_vectors_present",
    1,
    ("F01",),
    "All 12 RFC 8251 testvector{01..12}.{bit,dec,m.dec} exist with valid .bit record 0 framing",
)
def test_f01_t1_05_rfc8251_vectors_present(ctx: TestContext) -> None:
    vdir = ctx.paths.vectors_dir
    ctx.assert_true(vdir.is_dir(), f"Missing RFC 8251 vectors directory: {vdir}")
    for i in range(1, 13):
        stem = f"testvector{i:02d}"
        bit_p = ctx.require_file(vdir / f"{stem}.bit", f"{stem}.bit")
        ctx.require_file(vdir / f"{stem}.dec", f"{stem}.dec")
        ctx.require_file(vdir / f"{stem}m.dec", f"{stem}m.dec")

        raw = bit_p.read_bytes()
        ctx.assert_ge(len(raw), 8, f"{stem}.bit too short for record 0 header")
        pkt_len, _rng = struct.unpack(">II", raw[:8])
        ctx.assert_le(
            pkt_len,
            1275 * 48,
            f"{stem}.bit record 0 packet_len={pkt_len} exceeds 1275*48",
        )
        ctx.assert_ge(
            len(raw),
            8 + pkt_len,
            f"{stem}.bit truncated within record 0 payload",
        )


@register_test(
    "F01_T2_01_verus_rejects_false_proof",
    2,
    ("F01",),
    "Verus rejects an unsound `ensures false` proof (proves prover is genuine)",
)
def test_f01_t2_01_verus_rejects_false_proof(ctx: TestContext) -> None:
    verus = ctx.require_tool("verus")
    bad_rs = ctx.tmp_dir / "bad_proof.rs"
    bad_rs.write_text(
        "use vstd::prelude::*;\nverus! {\n    proof fn bad()\n        ensures false\n    {}\n}\nfn main() {}\n",
        encoding="utf-8",
    )
    res = ctx.run([str(verus), str(bad_rs)])
    ctx.assert_rc_nonzero(res, "Verus MUST reject `ensures false`")
    ctx.assert_true(
        "error" in res.combined_text.lower() or "postcondition" in res.combined_text.lower(),
        f"Expected verification error diagnostic from Verus, got:\n{res.combined_text}",
    )


@register_test(
    "F01_T2_02_gappa_rejects_unsound_bound",
    2,
    ("F01",),
    "Gappa rejects an unsound interval bound",
)
def test_f01_t2_02_gappa_rejects_unsound_bound(ctx: TestContext) -> None:
    gappa = ctx.require_tool("gappa")
    bad_g = ctx.tmp_dir / "bad.g"
    bad_g.write_text("{ x in [1, 2] -> x in [1, 1.5] }\n", encoding="utf-8")
    res = ctx.run([str(gappa), str(bad_g)], timeout=10.0)
    ctx.assert_rc_nonzero(res, "Gappa MUST reject unsound bound x in [1,2] -> x in [1,1.5]")


@register_test(
    "F01_T2_03_lean_rejects_type_error",
    2,
    ("F01",),
    "Lean 4 rejects `theorem bad : 1 = 2 := rfl`",
)
def test_f01_t2_03_lean_rejects_type_error(ctx: TestContext) -> None:
    lean = ctx.require_tool("lean")
    bad_lean = ctx.tmp_dir / "Bad.lean"
    bad_lean.write_text("theorem bad : 1 = 2 := rfl\n", encoding="utf-8")
    res = ctx.run([str(lean), str(bad_lean)])
    ctx.assert_rc_nonzero(res, "Lean MUST reject `1 = 2 := rfl`")


@register_test(
    "F01_T2_04_opus_compare_rejects_corrupted_pcm",
    2,
    ("F01",),
    "opus_compare fails with 'Test vector FAILS' on sine wave vs white noise",
)
def test_f01_t2_04_opus_compare_rejects_corrupted_pcm(ctx: TestContext) -> None:
    opus_compare = ctx.require_bin("opus_compare", from_c_ref=True)
    n_frames = 9600
    sine = pcm.gen_sine(48000, n_frames, channels=2, base_freq=440.0, amp=0.5)
    # Deterministic PRNG white noise via LCG.
    state = 0x12345678
    noise: list[float] = []
    for _ in range(n_frames * 2):
        state = (1664525 * state + 1013904223) & 0xFFFFFFFF
        noise.append(((state / 0x80000000) - 1.0) * 0.6)

    p_ref = ctx.tmp_dir / "sine.pcm"
    p_noise = ctx.tmp_dir / "noise.pcm"
    p_ref.write_bytes(pcm.pack_pcm(sine, 16, False, "<"))
    p_noise.write_bytes(pcm.pack_pcm(noise, 16, False, "<"))

    res = ctx.run([str(opus_compare), "-s", "-r", "48000", str(p_ref), str(p_noise)])
    ctx.assert_rc_nonzero(res, "opus_compare MUST fail on sine vs white noise")
    passed, _q, _err = parse_opus_compare_or_fail(
        ctx, res.combined_text, label="F01_T2_04 opus_compare"
    )
    ctx.assert_false(passed, "opus_compare must report Test vector FAILS")
    ctx.assert_contains("Test vector FAILS", res.combined_text)


@register_test(
    "F01_T2_05_opus_compare_rejects_bad_rate_and_short_input",
    2,
    ("F01",),
    "opus_compare rejects unsupported rate 44100 and <480-sample short input",
)
def test_f01_t2_05_opus_compare_rejects_bad_rate_and_short_input(ctx: TestContext) -> None:
    opus_compare = ctx.require_bin("opus_compare", from_c_ref=True)
    sine = pcm.gen_sine(48000, 4800, channels=2, base_freq=440.0, amp=0.4)
    p_ok = ctx.tmp_dir / "ok.pcm"
    p_ok.write_bytes(pcm.pack_pcm(sine, 16, False, "<"))

    res_rate = ctx.run([str(opus_compare), "-s", "-r", "44100", str(p_ok), str(p_ok)])
    ctx.assert_rc_nonzero(res_rate, "opus_compare MUST reject unsupported rate 44100")
    ctx.assert_true(bool(res_rate.stderr_text.strip()), "Expected diagnostic on stderr for bad rate")

    short_samples = pcm.gen_sine(48000, 200, channels=2, base_freq=440.0, amp=0.4)
    p_short = ctx.tmp_dir / "short.pcm"
    p_short.write_bytes(pcm.pack_pcm(short_samples, 16, False, "<"))
    res_short = ctx.run([str(opus_compare), "-s", "-r", "48000", str(p_short), str(p_short)])
    ctx.assert_rc_nonzero(res_short, "opus_compare MUST reject <480-sample input")
    ctx.assert_true(bool(res_short.stderr_text.strip()), "Expected diagnostic on stderr for short input")


# ======================================================================
# F02 — PR #1 Base & Workspace Setup
# ======================================================================


@register_test(
    "F02_T1_01_workspace_layout_and_crates_exist",
    1,
    ("F02",),
    "Root Cargo.toml workspace lists all 7 crates and SPECS.md exists",
)
def test_f02_t1_01_workspace_layout_and_crates_exist(ctx: TestContext) -> None:
    root_toml = ctx.require_file(ctx.paths.repo_root / "Cargo.toml", "root Cargo.toml")
    text = root_toml.read_text(encoding="utf-8")
    ctx.assert_contains("[workspace]", text, "Root Cargo.toml must declare [workspace]")
    expected_members = (
        "rust",
        "rust/math",
        "crates/ogg-core",
        "crates/ogg-opus",
        "crates/opus-rtp",
        "crates/opus-dsp-util",
        "crates/opus-tools",
    )
    for rel in expected_members:
        ctx.assert_contains(
            f'"{rel}"',
            text,
            f"Root Cargo.toml workspace must include member {rel!r}",
        )
        ctx.require_file(ctx.paths.repo_root / rel / "Cargo.toml", f"{rel}/Cargo.toml")

    ctx.require_file(ctx.paths.repo_root / "SPECS.md", "SPECS.md")


@register_test(
    "F02_T1_02_nostd_core_check",
    1,
    ("F02",),
    "opus-rs compiles cleanly as #![no_std]+alloc both directly and from external probe",
)
def test_f02_t1_02_nostd_core_check(ctx: TestContext) -> None:
    cargo = ctx.require_tool("cargo")
    ctx.require_file(ctx.paths.rust_dir / "Cargo.toml", "rust/Cargo.toml")
    res_ws = ctx.run(
        [
            str(cargo),
            "check",
            "--offline",
            "-p",
            "opus-rs",
            "--no-default-features",
            "--target-dir",
            str(ctx.paths.cargo_target_dir),
        ],
        cwd=ctx.paths.repo_root,
    )
    ctx.assert_rc(res_ws, 0, "cargo check -p opus-rs --no-default-features failed")

    probe_src = """#![no_std]
extern crate alloc;

pub fn probe_types() -> usize {
    core::mem::size_of::<opus_rs::OpusError>()
        + core::mem::size_of::<opus_rs::OpusEncoder>()
        + core::mem::size_of::<opus_rs::OpusDecoder>()
}
"""
    res_ext = run_external_rust_probe(
        ctx,
        probe_src,
        no_default_features=True,
        no_std=True,
        probe_name="f02_nostd_probe",
    )
    ctx.assert_rc(res_ext, 0, "External #![no_std] probe depending on opus-rs failed")


@register_test(
    "F02_T1_03_deny_unsafe_and_forbid_unsafe_attrs",
    1,
    ("F02",),
    "rust/src/lib.rs declares #![deny(unsafe_code)] and math + crates/* declare #![forbid(unsafe_code)]",
)
def test_f02_t1_03_deny_unsafe_and_forbid_unsafe_attrs(ctx: TestContext) -> None:
    core_lib = ctx.require_file(ctx.paths.rust_dir / "src" / "lib.rs", "rust/src/lib.rs")
    core_text = core_lib.read_text(encoding="utf-8")
    ctx.assert_true(
        re.search(r"#!\s*\[\s*deny\s*\(\s*unsafe_code\s*\)\s*\]", core_text) is not None,
        "rust/src/lib.rs must declare #![deny(unsafe_code)]",
    )

    forbid_targets = [
        ctx.paths.rust_dir / "math" / "src" / "lib.rs",
        ctx.paths.crates_dir / "ogg-core" / "src" / "lib.rs",
        ctx.paths.crates_dir / "ogg-opus" / "src" / "lib.rs",
        ctx.paths.crates_dir / "opus-rtp" / "src" / "lib.rs",
        ctx.paths.crates_dir / "opus-dsp-util" / "src" / "lib.rs",
    ]
    for path in forbid_targets:
        f = ctx.require_file(path, str(path))
        txt = f.read_text(encoding="utf-8")
        ctx.assert_true(
            re.search(r"#!\s*\[\s*forbid\s*\(\s*unsafe_code\s*\)\s*\]", txt) is not None,
            f"{path} must declare #![forbid(unsafe_code)]",
        )

    # opus-tools may have lib.rs and/or bin/*.rs; verify every crate root declares forbid(unsafe_code).
    tools_src = ctx.paths.crates_dir / "opus-tools" / "src"
    ctx.assert_true(tools_src.is_dir(), f"Missing {tools_src}")
    tool_roots = [p for p in (tools_src / "lib.rs", *sorted((tools_src / "bin").glob("*.rs"))) if p.is_file()]
    ctx.assert_true(bool(tool_roots), f"No Rust entry points found under {tools_src}")
    for path in tool_roots:
        txt = path.read_text(encoding="utf-8")
        ctx.assert_true(
            re.search(r"#!\s*\[\s*forbid\s*\(\s*unsafe_code\s*\)\s*\]", txt) is not None,
            f"{path} must declare #![forbid(unsafe_code)]",
        )


@register_test(
    "F02_T1_04_license_preservation",
    1,
    ("F02",),
    "COPYING, LICENSES/mousiki-MIT.txt, LICENSES/pion-MIT.txt, and rust/math/LICENSE.txt exist",
)
def test_f02_t1_04_license_preservation(ctx: TestContext) -> None:
    root = ctx.paths.repo_root
    copying = ctx.require_file(root / "COPYING", "COPYING")
    ctx.assert_contains("Xiph", copying.read_text(encoding="utf-8", errors="replace"))
    ctx.require_file(root / "LICENSES" / "mousiki-MIT.txt", "LICENSES/mousiki-MIT.txt")
    ctx.require_file(root / "LICENSES" / "pion-MIT.txt", "LICENSES/pion-MIT.txt")
    ctx.require_file(root / "rust" / "math" / "LICENSE.txt", "rust/math/LICENSE.txt")


@register_test(
    "F02_T1_05_external_rust_smoke_roundtrip",
    1,
    ("F02",),
    "External Cargo probe round-trips 5 frames of 48kHz 440Hz sine via opus-rs with matching final_range and reproducible FNV-1a",
)
def test_f02_t1_05_external_rust_smoke_roundtrip(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_OPUS_FFI_DECLS
        + r"""
fn fnv1a_64(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn run_once() -> (u64, f64) {
    // Verify safe public types exist in opus_rs crate
    let _ = core::mem::size_of::<opus_rs::OpusEncoder>();
    let _ = core::mem::size_of::<opus_rs::OpusDecoder>();

    let mut err: c_int = 0;
    let enc = unsafe { opus_encoder_create(48000, 1, OPUS_APPLICATION_AUDIO, &mut err) };
    assert!(err == OPUS_OK && !enc.is_null(), "encoder_create failed: {}", err);
    let dec = unsafe { opus_decoder_create(48000, 1, &mut err) };
    assert!(err == OPUS_OK && !dec.is_null(), "decoder_create failed: {}", err);

    let mut all_bytes: Vec<u8> = Vec::new();
    let mut energy: f64 = 0.0;
    let frame_size = 960usize;
    let mut pcm_in = vec![0i16; frame_size];
    let mut pcm_out = vec![0i16; frame_size];
    let mut packet = vec![0u8; 4000];

    for f in 0..5usize {
        for i in 0..frame_size {
            let t = ((f * frame_size + i) as f64) / 48000.0;
            pcm_in[i] = ((2.0 * core::f64::consts::PI * 440.0 * t).sin() * 16000.0) as i16;
        }
        let nbytes = unsafe {
            opus_encode(enc, pcm_in.as_ptr(), frame_size as c_int, packet.as_mut_ptr(), packet.len() as i32)
        };
        assert!(nbytes > 0, "opus_encode failed: {}", nbytes);
        all_bytes.extend_from_slice(&packet[..nbytes as usize]);

        let mut enc_rng: u32 = 0;
        let rc_e = unsafe { opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE_REQUEST, &mut enc_rng) };
        assert_eq!(rc_e, OPUS_OK);

        let nsamples = unsafe {
            opus_decode(dec, packet.as_ptr(), nbytes, pcm_out.as_mut_ptr(), frame_size as c_int, 0)
        };
        assert_eq!(nsamples, frame_size as c_int);

        let mut dec_rng: u32 = 0;
        let rc_d = unsafe { opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE_REQUEST, &mut dec_rng) };
        assert_eq!(rc_d, OPUS_OK);
        assert_eq!(enc_rng, dec_rng, "final_range mismatch on frame {}", f);

        for &s in &pcm_out {
            energy += (s as f64) * (s as f64);
        }
    }

    unsafe {
        opus_encoder_destroy(enc);
        opus_decoder_destroy(dec);
    }
    (fnv1a_64(&all_bytes), energy)
}

fn main() {
    let (h1, e1) = run_once();
    let (h2, e2) = run_once();
    assert!(e1 > 1.0e8, "decoded energy too low: {}", e1);
    assert_eq!(h1, h2, "non-deterministic FNV-1a across runs");
    assert_eq!(e1.to_bits(), e2.to_bits(), "non-deterministic PCM energy across runs");
    println!("FNV1A=0x{:016x} ENERGY={:.2}", h1, e1);
}
"""
    )
    res = run_external_rust_probe(
        ctx, probe_src, features=("c-abi",), probe_name="f02_smoke_roundtrip"
    )
    ctx.assert_rc(res, 0, "F02 external Rust smoke roundtrip failed")
    ctx.assert_contains("FNV1A=0x", res.stdout_text)


@register_test(
    "F02_T2_01_fixed_point_plus_dnn_compile_error",
    2,
    ("F02",),
    "Enabling incompatible features fixed_point + dred fails compilation cleanly",
)
def test_f02_t2_01_fixed_point_plus_dnn_compile_error(ctx: TestContext) -> None:
    res = run_external_rust_probe(
        ctx,
        "use opus_rs as _;\nfn main() {}\n",
        features=("fixed_point", "dred"),
        check_only=True,
        probe_name="f02_fixed_plus_dred",
    )
    ctx.assert_rc_nonzero(
        res, "fixed_point + dred MUST be rejected at compile time"
    )
    ctx.assert_true(
        "error" in res.combined_text.lower(),
        f"Expected compile error message, got:\n{res.combined_text}",
    )


@register_test(
    "F02_T2_02_no_stray_unsafe_outside_tcb",
    2,
    ("F02",),
    "Zero unsafe keywords or allow(unsafe_code) outside simd_i32.rs, simd_f32.rs, ffi.rs",
)
def test_f02_t2_02_no_stray_unsafe_outside_tcb(ctx: TestContext) -> None:
    rust_src = ctx.paths.rust_dir / "src"
    crates_dir = ctx.paths.crates_dir
    ctx.assert_true(rust_src.is_dir(), f"Missing {rust_src}")
    ctx.assert_true(crates_dir.is_dir(), f"Missing {crates_dir}")

    matches = scan_forbidden_patterns(
        [rust_src, crates_dir],
        [r"\bunsafe\b", r"allow\s*\(\s*unsafe_code\s*\)"],
        allow_files=frozenset(
            {"rust/src/simd_i32.rs", "rust/src/simd_f32.rs", "rust/src/ffi.rs"}
        ),
        extensions=(".rs",),
        ignore_comments=True,
    )
    ctx.assert_eq(
        len(matches),
        0,
        f"Stray unsafe/allow(unsafe_code) outside minimal TCB: {matches[:10]}",
    )


@register_test(
    "F02_T2_03_invalid_encoder_constructor_args",
    2,
    ("F02",),
    "Invalid sample rates, channels, and application return BadArg on encoder creation",
)
def test_f02_t2_03_invalid_encoder_constructor_args(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_OPUS_FFI_DECLS
        + r"""
fn main() {
    let cases = [
        (0, 1, OPUS_APPLICATION_AUDIO),
        (44100, 1, OPUS_APPLICATION_AUDIO),
        (-48000, 1, OPUS_APPLICATION_AUDIO),
        (48000, 0, OPUS_APPLICATION_AUDIO),
        (48000, 3, OPUS_APPLICATION_AUDIO),
        (48000, 255, OPUS_APPLICATION_AUDIO),
        (48000, 1, 0),
        (48000, 1, 99999),
    ];
    for (fs, ch, app) in cases {
        let mut err: c_int = 0;
        let enc = unsafe { opus_encoder_create(fs, ch, app, &mut err) };
        assert!(enc.is_null(), "expected NULL encoder for ({}, {}, {})", fs, ch, app);
        assert_eq!(err, OPUS_BAD_ARG, "expected OPUS_BAD_ARG for ({}, {}, {}), got {}", fs, ch, app, err);
    }
    println!("INVALID_ENC_OK");
}
"""
    )
    res = run_external_rust_probe(
        ctx, probe_src, features=("c-abi",), probe_name="f02_bad_enc_args"
    )
    ctx.assert_rc(res, 0, "Invalid encoder constructor args test failed")


@register_test(
    "F02_T2_04_invalid_decoder_constructor_args",
    2,
    ("F02",),
    "Invalid sample rates and channels return BadArg on decoder creation",
)
def test_f02_t2_04_invalid_decoder_constructor_args(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_OPUS_FFI_DECLS
        + r"""
fn main() {
    let cases = [
        (0, 1),
        (22050, 1),
        (44100, 2),
        (-48000, 1),
        (48000, 0),
        (48000, 3),
        (48000, 255),
    ];
    for (fs, ch) in cases {
        let mut err: c_int = 0;
        let dec = unsafe { opus_decoder_create(fs, ch, &mut err) };
        assert!(dec.is_null(), "expected NULL decoder for ({}, {})", fs, ch);
        assert_eq!(err, OPUS_BAD_ARG, "expected OPUS_BAD_ARG for ({}, {}), got {}", fs, ch, err);
    }
    println!("INVALID_DEC_OK");
}
"""
    )
    res = run_external_rust_probe(
        ctx, probe_src, features=("c-abi",), probe_name="f02_bad_dec_args"
    )
    ctx.assert_rc(res, 0, "Invalid decoder constructor args test failed")


@register_test(
    "F02_T2_05_opus_math_no_external_deps",
    2,
    ("F02",),
    "rust/math/Cargo.toml has zero runtime dependencies and lib.rs is #![no_std] + #![forbid(unsafe_code)]",
)
def test_f02_t2_05_opus_math_no_external_deps(ctx: TestContext) -> None:
    toml_path = ctx.require_file(ctx.paths.rust_dir / "math" / "Cargo.toml", "rust/math/Cargo.toml")
    lib_path = ctx.require_file(ctx.paths.rust_dir / "math" / "src" / "lib.rs", "rust/math/src/lib.rs")

    toml_text = toml_path.read_text(encoding="utf-8")
    in_deps = False
    runtime_deps: list[str] = []
    for raw_line in toml_text.splitlines():
        line = raw_line.split("#", 1)[0].strip()
        if not line:
            continue
        if line.startswith("["):
            in_deps = line == "[dependencies]"
            continue
        if in_deps:
            runtime_deps.append(line)
    ctx.assert_eq(
        runtime_deps,
        [],
        f"opus-math must have zero runtime [dependencies], found: {runtime_deps}",
    )

    lib_text = lib_path.read_text(encoding="utf-8")
    ctx.assert_true(
        re.search(r"#!\s*\[\s*no_std\s*\]", lib_text) is not None,
        "rust/math/src/lib.rs must declare #![no_std]",
    )
    ctx.assert_true(
        re.search(r"#!\s*\[\s*forbid\s*\(\s*unsafe_code\s*\)\s*\]", lib_text) is not None,
        "rust/math/src/lib.rs must declare #![forbid(unsafe_code)]",
    )


# ======================================================================
# F03 — Upstream 503d81b1..de57d49 Core Delta
# ======================================================================


@register_test(
    "F03_T1_01_hoa_projection_orders_1_to_5_roundtrip",
    1,
    ("F03",),
    "OpusProjectionEncoder/Decoder orders 1..5 (4..36 ch + non-diegetic 6..38 ch) round-trip with matching final_range",
)
def test_f03_t1_01_hoa_projection_orders_1_to_5_roundtrip(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "opus.h"
#include "opus_projection.h"

static int test_order(int ch) {
    int err = 0, streams = 0, coupled = 0;
    OpusProjectionEncoder *enc = opus_projection_ambisonics_encoder_create(
        48000, ch, 3, &streams, &coupled, OPUS_APPLICATION_AUDIO, &err);
    if (err != OPUS_OK || !enc) {
        fprintf(stderr, "projection enc create failed ch=%d err=%d\n", ch, err);
        return 1;
    }
    opus_int32 matrix_size = 0, gain = 0;
    if (opus_projection_encoder_ctl(enc, OPUS_PROJECTION_GET_DEMIXING_MATRIX_SIZE(&matrix_size)) != OPUS_OK || matrix_size <= 0) {
        fprintf(stderr, "matrix size failed ch=%d size=%d\n", ch, matrix_size);
        return 2;
    }
    if (opus_projection_encoder_ctl(enc, OPUS_PROJECTION_GET_DEMIXING_MATRIX_GAIN(&gain)) != OPUS_OK) {
        fprintf(stderr, "matrix gain failed ch=%d\n", ch);
        return 3;
    }
    unsigned char *matrix = (unsigned char *)malloc((size_t)matrix_size);
    if (!matrix) return 4;
    if (opus_projection_encoder_ctl(enc, OPUS_PROJECTION_GET_DEMIXING_MATRIX(matrix, matrix_size)) != OPUS_OK) {
        fprintf(stderr, "get matrix failed ch=%d\n", ch);
        return 5;
    }
    OpusProjectionDecoder *dec = opus_projection_decoder_create(
        48000, ch, streams, coupled, matrix, matrix_size, &err);
    if (err != OPUS_OK || !dec) {
        fprintf(stderr, "projection dec create failed ch=%d err=%d\n", ch, err);
        return 6;
    }

    int fs = 960;
    opus_int16 *pcm_in = (opus_int16 *)calloc((size_t)(fs * ch), sizeof(opus_int16));
    opus_int16 *pcm_out = (opus_int16 *)calloc((size_t)(fs * ch), sizeof(opus_int16));
    unsigned char *pkt = (unsigned char *)malloc(65536);
    double energy = 0.0;

    for (int f = 0; f < 10; f++) {
        for (int i = 0; i < fs; i++) {
            double t = (double)(f * fs + i) / 48000.0;
            for (int c = 0; c < ch; c++) {
                double freq = 220.0 + 35.0 * (double)(c % 8);
                pcm_in[i * ch + c] = (opus_int16)(8000.0 * sin(2.0 * 3.141592653589793 * freq * t));
            }
        }
        int nb = opus_projection_encode(enc, pcm_in, fs, pkt, 65536);
        if (nb <= 0) {
            fprintf(stderr, "projection encode failed ch=%d f=%d nb=%d\n", ch, f, nb);
            return 7;
        }
        opus_uint32 er = 0, dr = 0;
        opus_projection_encoder_ctl(enc, OPUS_GET_FINAL_RANGE(&er));
        int ns = opus_projection_decode(dec, pkt, nb, pcm_out, fs, 0);
        if (ns != fs) {
            fprintf(stderr, "projection decode failed ch=%d f=%d ns=%d\n", ch, f, ns);
            return 8;
        }
        opus_projection_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&dr));
        if (er != dr) {
            fprintf(stderr, "final_range mismatch ch=%d f=%d enc=%u dec=%u\n", ch, f, er, dr);
            return 9;
        }
        for (int i = 0; i < fs * ch; i++) energy += (double)pcm_out[i] * (double)pcm_out[i];
    }
    if (!(energy > 1e6)) {
        fprintf(stderr, "decoded energy too low ch=%d energy=%f\n", ch, energy);
        return 10;
    }
    free(pcm_in); free(pcm_out); free(pkt); free(matrix);
    opus_projection_decoder_destroy(dec);
    opus_projection_encoder_destroy(enc);
    return 0;
}

int main(void) {
    int chs[] = {4, 6, 9, 11, 16, 18, 25, 27, 36, 38};
    for (size_t i = 0; i < sizeof(chs)/sizeof(chs[0]); i++) {
        int rc = test_order(chs[i]);
        if (rc != 0) return rc;
    }
    printf("HOA_1_TO_5_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f03_hoa_1_5")
    ctx.assert_rc(res, 0, "HOA orders 1..5 projection roundtrip failed")
    ctx.assert_contains("HOA_1_TO_5_OK", res.stdout_text)


@register_test(
    "F03_T1_02_hoa_projection_orders_6_to_12",
    1,
    ("F03",),
    "OpusProjectionEncoder/Decoder supports orders 6 (49ch) and 12 (169ch)",
)
def test_f03_t1_02_hoa_projection_orders_6_to_12(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include "opus.h"
#include "opus_projection.h"

static int check_high_order(int ch) {
    int err = 0, streams = 0, coupled = 0;
    OpusProjectionEncoder *enc = opus_projection_ambisonics_encoder_create(
        48000, ch, 3, &streams, &coupled, OPUS_APPLICATION_AUDIO, &err);
    if (err != OPUS_OK || !enc) {
        fprintf(stderr, "high-order enc failed ch=%d err=%d\n", ch, err);
        return 1;
    }
    opus_int32 msz = 0;
    if (opus_projection_encoder_ctl(enc, OPUS_PROJECTION_GET_DEMIXING_MATRIX_SIZE(&msz)) != OPUS_OK || msz <= 0) {
        fprintf(stderr, "high-order matrix size failed ch=%d msz=%d\n", ch, msz);
        return 2;
    }
    unsigned char *mat = (unsigned char *)malloc((size_t)msz);
    if (opus_projection_encoder_ctl(enc, OPUS_PROJECTION_GET_DEMIXING_MATRIX(mat, msz)) != OPUS_OK) {
        return 3;
    }
    OpusProjectionDecoder *dec = opus_projection_decoder_create(
        48000, ch, streams, coupled, mat, msz, &err);
    if (err != OPUS_OK || !dec) {
        fprintf(stderr, "high-order dec failed ch=%d err=%d\n", ch, err);
        return 4;
    }
    int fs = 960;
    opus_int16 *in = (opus_int16 *)calloc((size_t)(fs * ch), sizeof(opus_int16));
    opus_int16 *out = (opus_int16 *)calloc((size_t)(fs * ch), sizeof(opus_int16));
    unsigned char *pkt = (unsigned char *)malloc(262144);
    for (int i = 0; i < fs; i++) {
        opus_int16 v = (opus_int16)(6000.0 * sin(2.0 * 3.141592653589793 * 440.0 * i / 48000.0));
        in[i * ch] = v;
    }
    int nb = opus_projection_encode(enc, in, fs, pkt, 262144);
    if (nb <= 0) {
        fprintf(stderr, "high-order encode failed ch=%d nb=%d\n", ch, nb);
        return 5;
    }
    int ns = opus_projection_decode(dec, pkt, nb, out, fs, 0);
    if (ns != fs) {
        fprintf(stderr, "high-order decode failed ch=%d ns=%d\n", ch, ns);
        return 6;
    }
    opus_uint32 er = 0, dr = 0;
    opus_projection_encoder_ctl(enc, OPUS_GET_FINAL_RANGE(&er));
    opus_projection_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&dr));
    if (er != dr) {
        fprintf(stderr, "high-order final_range mismatch ch=%d\n", ch);
        return 7;
    }
    free(in); free(out); free(pkt); free(mat);
    opus_projection_decoder_destroy(dec);
    opus_projection_encoder_destroy(enc);
    return 0;
}

int main(void) {
    if (check_high_order(49) != 0) return 1;
    if (check_high_order(169) != 0) return 2;
    printf("HOA_6_12_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f03_hoa_6_12")
    ctx.assert_rc(res, 0, "HOA orders 6 and 12 projection test failed")
    ctx.assert_contains("HOA_6_12_OK", res.stdout_text)


@register_test(
    "F03_T1_03_celt_plc_consecutive_loss_decay",
    1,
    ("F03",),
    "CELT PLC across 8 consecutive lost frames decays cleanly without NaN/Inf/explosion and recovers",
)
def test_f03_t1_03_celt_plc_consecutive_loss_decay(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, 1, OPUS_APPLICATION_RESTRICTED_LOWDELAY, &err);
    OpusDecoder *dec = opus_decoder_create(48000, 1, &err);
    if (!enc || !dec || err != OPUS_OK) return 1;
    opus_encoder_ctl(enc, OPUS_SET_BITRATE(96000));

    float in[960], out[960];
    unsigned char pkt[4000];
    unsigned int lcg = 0xCAFEBABEu;
    double active_rms = 0.0, plc_rms[8];

    for (int f = 0; f < 24; f++) {
        for (int i = 0; i < 960; i++) {
            lcg = lcg * 1664525u + 1013904223u;
            double noise = ((double)(lcg >> 8) / (double)(1 << 24) - 0.5) * 0.08;
            double t = (double)(f * 960 + i) / 48000.0;
            in[i] = (float)(0.45 * sin(2.0 * 3.141592653589793 * 440.0 * t) + noise);
        }
        int nb = opus_encode_float(enc, in, 960, pkt, sizeof(pkt));
        if (nb <= 0) return 2;

        int ns;
        if (f >= 15 && f < 23) {
            ns = opus_decode_float(dec, NULL, 0, out, 960, 0);
        } else {
            ns = opus_decode_float(dec, pkt, nb, out, 960, 0);
        }
        if (ns != 960) return 3;
        double e = 0.0;
        for (int i = 0; i < 960; i++) {
            if (!isfinite(out[i]) || fabsf(out[i]) > 4.0f) {
                fprintf(stderr, "non-finite or exploded sample at f=%d i=%d val=%f\n", f, i, out[i]);
                return 4;
            }
            e += (double)out[i] * (double)out[i];
        }
        double r = sqrt(e / 960.0);
        if (f == 14) active_rms = r;
        if (f >= 15 && f < 23) plc_rms[f - 15] = r;
        if (f == 23 && r < active_rms * 0.3) {
            fprintf(stderr, "PLC recovery too weak: %f vs %f\n", r, active_rms);
            return 5;
        }
    }
    if (plc_rms[7] > active_rms * 1.1) {
        fprintf(stderr, "PLC did not stay bounded/decay: tail=%f active=%f\n", plc_rms[7], active_rms);
        return 6;
    }
    opus_encoder_destroy(enc);
    opus_decoder_destroy(dec);
    printf("CELT_PLC_DECAY_OK active=%.4f plc0=%.4f plc7=%.4f\n", active_rms, plc_rms[0], plc_rms[7]);
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f03_celt_plc")
    ctx.assert_rc(res, 0, "CELT consecutive PLC decay test failed")
    ctx.assert_contains("CELT_PLC_DECAY_OK", res.stdout_text)


@register_test(
    "F03_T1_04_dtx_silence_transition_and_recovery",
    1,
    ("F03",),
    "DTX enters IN_DTX=1 during digital silence emitting <=2B packets and recovers cleanly",
)
def test_f03_t1_04_dtx_silence_transition_and_recovery(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include <string.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, 1, OPUS_APPLICATION_VOIP, &err);
    OpusDecoder *dec = opus_decoder_create(48000, 1, &err);
    if (!enc || !dec || err != OPUS_OK) return 1;
    if (opus_encoder_ctl(enc, OPUS_SET_DTX(1)) != OPUS_OK) return 2;

    opus_int16 in[960], out[960];
    unsigned char pkt[4000];
    int saw_in_dtx = 0, saw_small_pkt = 0;
    double recovery_energy = 0.0;

    for (int f = 0; f < 55; f++) {
        if (f < 15 || f >= 45) {
            for (int i = 0; i < 960; i++) {
                double t = (double)(f * 960 + i) / 48000.0;
                double sig = 0.4 * sin(2.0 * 3.141592653589793 * 300.0 * t)
                           + 0.25 * sin(2.0 * 3.141592653589793 * 900.0 * t);
                in[i] = (opus_int16)(sig * 24000.0);
            }
        } else {
            memset(in, 0, sizeof(in));
        }
        int nb = opus_encode(enc, in, 960, pkt, sizeof(pkt));
        if (nb <= 0) return 3;

        opus_int32 in_dtx = 0;
        if (opus_encoder_ctl(enc, OPUS_GET_IN_DTX(&in_dtx)) != OPUS_OK) return 4;
        if (f >= 20 && f < 45) {
            if (in_dtx == 1) saw_in_dtx = 1;
            if (nb <= 2) saw_small_pkt = 1;
        }
        int ns = opus_decode(dec, pkt, nb, out, 960, 0);
        if (ns != 960) return 5;
        if (f >= 48) {
            for (int i = 0; i < 960; i++) recovery_energy += (double)out[i] * (double)out[i];
        }
    }
    if (!saw_in_dtx) { fprintf(stderr, "Never entered IN_DTX==1\n"); return 6; }
    if (!saw_small_pkt) { fprintf(stderr, "Never emitted <=2B DTX packet\n"); return 7; }
    if (!(recovery_energy > 1e8)) { fprintf(stderr, "DTX recovery energy too low: %f\n", recovery_energy); return 8; }

    opus_encoder_destroy(enc);
    opus_decoder_destroy(dec);
    printf("DTX_OK recovery=%.1f\n", recovery_energy);
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f03_dtx")
    ctx.assert_rc(res, 0, "DTX transition & recovery test failed")
    ctx.assert_contains("DTX_OK", res.stdout_text)


@register_test(
    "F03_T1_05_silk_hybrid_starvation_fallback",
    1,
    ("F03",),
    "48kHz stereo VOIP at 12000 bps falls back cleanly with matching final_range and non-zero output",
)
def test_f03_t1_05_silk_hybrid_starvation_fallback(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, 2, OPUS_APPLICATION_VOIP, &err);
    OpusDecoder *dec = opus_decoder_create(48000, 2, &err);
    if (!enc || !dec || err != OPUS_OK) return 1;
    if (opus_encoder_ctl(enc, OPUS_SET_BITRATE(12000)) != OPUS_OK) return 2;

    opus_int16 in[960 * 2], out[960 * 2];
    unsigned char pkt[4000];
    double energy = 0.0;
    for (int f = 0; f < 10; f++) {
        for (int i = 0; i < 960; i++) {
            double t = (double)(f * 960 + i) / 48000.0;
            in[2 * i]     = (opus_int16)(14000.0 * sin(2.0 * 3.141592653589793 * 350.0 * t));
            in[2 * i + 1] = (opus_int16)(14000.0 * sin(2.0 * 3.141592653589793 * 550.0 * t));
        }
        int nb = opus_encode(enc, in, 960, pkt, sizeof(pkt));
        if (nb <= 0) return 3;
        opus_uint32 er = 0, dr = 0;
        opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE(&er));
        int ns = opus_decode(dec, pkt, nb, out, 960, 0);
        if (ns != 960) return 4;
        opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&dr));
        if (er != dr) return 5;
        for (int i = 0; i < 960 * 2; i++) energy += (double)out[i] * (double)out[i];
    }
    if (!(energy > 1e7)) return 6;
    opus_encoder_destroy(enc);
    opus_decoder_destroy(dec);
    printf("STARVATION_FALLBACK_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f03_starvation")
    ctx.assert_rc(res, 0, "SILK/Hybrid starvation fallback failed")
    ctx.assert_contains("STARVATION_FALLBACK_OK", res.stdout_text)


@register_test(
    "F03_T2_01_gh491_framesize_overflow_rejected",
    2,
    ("F03",),
    "GH-491: 8kHz mono encoder rejects frame_size=1073741864 (200*N == 8000 mod 2^32) with OPUS_BAD_ARG",
)
def test_f03_t2_01_gh491_framesize_overflow_rejected(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(8000, 1, OPUS_APPLICATION_AUDIO, &err);
    if (!enc || err != OPUS_OK) return 1;
    opus_int16 pcm[160] = {0};
    unsigned char out[2000];
    opus_int32 rc = opus_encode(enc, pcm, 1073741864, out, sizeof(out));
    opus_encoder_destroy(enc);
    if (rc != OPUS_BAD_ARG) {
        fprintf(stderr, "Expected OPUS_BAD_ARG (-1), got %d\n", rc);
        return 2;
    }
    printf("GH491_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f03_gh491")
    ctx.assert_rc(res, 0, "GH-491 frame_size overflow test failed")
    ctx.assert_contains("GH491_OK", res.stdout_text)


@register_test(
    "F03_T2_02_repacketizer_subpacket_extension_slicing",
    2,
    ("F03",),
    "Commit a136e7f0b0: out_range(1, 2) preserves frame 1 extension (id=34) renumbered to frame 0 and drops frames 0 & 2",
)
def test_f03_t2_02_repacketizer_subpacket_extension_slicing(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include <string.h>
#include "opus.h"

int main(void) {
    /* Build a valid 3-frame CBR Code-3 padded packet (config=31, stereo=0, code=3 -> 0xfb):
     * frame_count_byte = 0x43 (p=1, v=0, M=3)
     * 3 frames of 4 bytes each + padding carrying extensions for frames 0, 1, 2:
     * Extension grammar in padding (RFC/draft-ietf-mlcodec-opus-extension):
     *   id=33, L=1 (len=2): byte = (33<<1)|1 = 0x43, len=0x02, data=0xAA, 0xA1  (frame 0)
     *   id=1,  L=0 (sep +1): byte = (1<<1)|0 = 0x02                            (advance to frame 1)
     *   id=34, L=1 (len=2): byte = (34<<1)|1 = 0x45, len=0x02, data=0xBB, 0xB2  (frame 1)
     *   id=1,  L=0 (sep +1): byte = (1<<1)|0 = 0x02                            (advance to frame 2)
     *   id=35, L=1 (len=2): byte = (35<<1)|1 = 0x47, len=0x02, data=0xCC, 0xC3  (frame 2)
     * Total padding bytes = 4 + 1 + 4 + 1 + 4 = 14 bytes -> pad len indicator = 14 (0x0e).
     */
    unsigned char pkt[] = {
        0xfb, 0x43, 0x0e,
        0x10, 0x11, 0x12, 0x13,  /* frame 0 */
        0x20, 0x21, 0x22, 0x23,  /* frame 1 */
        0x30, 0x31, 0x32, 0x33,  /* frame 2 */
        0x43, 0x02, 0xAA, 0xA1,  /* ext id=33 on frame 0 */
        0x02,                    /* sep -> frame 1 */
        0x45, 0x02, 0xBB, 0xB2,  /* ext id=34 on frame 1 */
        0x02,                    /* sep -> frame 2 */
        0x47, 0x02, 0xCC, 0xC3   /* ext id=35 on frame 2 */
    };
    OpusRepacketizer *rp = opus_repacketizer_create();
    if (!rp) return 1;
    int rc = opus_repacketizer_cat(rp, pkt, (opus_int32)sizeof(pkt));
    if (rc != OPUS_OK) {
        fprintf(stderr, "repacketizer_cat failed: %d\n", rc);
        return 2;
    }
    if (opus_repacketizer_get_nb_frames(rp) != 3) return 3;

    unsigned char out[256];
    opus_int32 out_len = opus_repacketizer_out_range(rp, 1, 2, out, sizeof(out));
    opus_repacketizer_destroy(rp);
    if (out_len <= 0) {
        fprintf(stderr, "out_range(1,2) failed: %d\n", out_len);
        return 4;
    }

    unsigned char toc = 0;
    const unsigned char *frames[48];
    opus_int16 sizes[48];
    int payload_offset = 0;
    int count = opus_packet_parse(out, out_len, &toc, frames, sizes, &payload_offset);
    if (count != 1 || sizes[0] != 4) {
        fprintf(stderr, "unexpected parsed count=%d size0=%d\n", count, sizes[0]);
        return 5;
    }
    if (memcmp(frames[0], "\x20\x21\x22\x23", 4) != 0) {
        fprintf(stderr, "frame 1 payload mismatch\n");
        return 6;
    }
    /* Inspect padding bytes after frame 0 */
    const unsigned char *pad_start = frames[0] + sizes[0];
    int pad_len = (int)((out + out_len) - pad_start);
    if (pad_len < 3) {
        fprintf(stderr, "expected frame 1 extension to survive in padding, pad_len=%d\n", pad_len);
        return 7;
    }
    /* Must contain BB B2 (id=34) and must NOT contain AA A1 (id=33) or CC C3 (id=35) */
    int found_34 = 0, found_33 = 0, found_35 = 0;
    for (int i = 0; i + 1 < pad_len; i++) {
        if (pad_start[i] == 0xBB && pad_start[i + 1] == 0xB2) found_34 = 1;
        if (pad_start[i] == 0xAA && pad_start[i + 1] == 0xA1) found_33 = 1;
        if (pad_start[i] == 0xCC && pad_start[i + 1] == 0xC3) found_35 = 1;
    }
    if (!found_34 || found_33 || found_35) {
        fprintf(stderr, "extension slice mismatch: found34=%d found33=%d found35=%d\n",
                found_34, found_33, found_35);
        return 8;
    }
    printf("EXT_SLICE_OK pad_len=%d\n", pad_len);
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f03_ext_slice")
    ctx.assert_rc(res, 0, "Repacketizer sub-packet extension slicing failed")
    ctx.assert_contains("EXT_SLICE_OK", res.stdout_text)


@register_test(
    "F03_T2_03_projection_order_0_and_over_max_unimplemented",
    2,
    ("F03",),
    "Projection order 0 (1ch) and order 13 (196ch) return UNIMPLEMENTED; invalid ch/family return BAD_ARG",
)
def test_f03_t2_03_projection_order_0_and_over_max_unimplemented(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include "opus.h"
#include "opus_projection.h"

int main(void) {
    int err = 0, streams = 0, coupled = 0;
    /* Order 0 (1 ch) and Order 13 (196 ch > max supported order 12): UNIMPLEMENTED */
    int unimpl_chs[] = {1, 196};
    for (int i = 0; i < 2; i++) {
        int ch = unimpl_chs[i];
        opus_int32 sz = opus_projection_ambisonics_encoder_get_size(ch, 3);
        if (sz != 0) {
            fprintf(stderr, "expected get_size(%d, 3)==0, got %d\n", ch, sz);
            return 1;
        }
        err = 0;
        OpusProjectionEncoder *enc = opus_projection_ambisonics_encoder_create(
            48000, ch, 3, &streams, &coupled, OPUS_APPLICATION_AUDIO, &err);
        if (enc != NULL || err != OPUS_UNIMPLEMENTED) {
            fprintf(stderr, "expected UNIMPLEMENTED (-5) for ch=%d, got ptr=%p err=%d\n", ch, (void*)enc, err);
            return 2;
        }
    }

    /* Invalid channel count (5 ch is not (N+1)^2 or (N+1)^2+2) and invalid family (2): BAD_ARG */
    err = 0;
    OpusProjectionEncoder *e1 = opus_projection_ambisonics_encoder_create(
        48000, 5, 3, &streams, &coupled, OPUS_APPLICATION_AUDIO, &err);
    if (e1 != NULL || err != OPUS_BAD_ARG) {
        fprintf(stderr, "expected BAD_ARG for ch=5, got err=%d\n", err);
        return 3;
    }
    err = 0;
    OpusProjectionEncoder *e2 = opus_projection_ambisonics_encoder_create(
        48000, 4, 2, &streams, &coupled, OPUS_APPLICATION_AUDIO, &err);
    if (e2 != NULL || err != OPUS_BAD_ARG) {
        fprintf(stderr, "expected BAD_ARG for family=2, got err=%d\n", err);
        return 4;
    }
    printf("PROJ_BOUNDS_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f03_proj_bounds")
    ctx.assert_rc(res, 0, "Projection order bounds test failed")
    ctx.assert_contains("PROJ_BOUNDS_OK", res.stdout_text)


@register_test(
    "F03_T2_04_res24_and_float_gain_saturation",
    2,
    ("F03",),
    "Extreme decoder gain (+32767/-32768) saturates cleanly in float decode24 and fixed_point+enable_res24",
)
def test_f03_t2_04_res24_and_float_gain_saturation(ctx: TestContext) -> None:
    # 1) Float build via C ABI
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, 1, OPUS_APPLICATION_AUDIO, &err);
    OpusDecoder *dec = opus_decoder_create(48000, 1, &err);
    if (!enc || !dec || err != OPUS_OK) return 1;

    opus_int16 in[960];
    for (int i = 0; i < 960; i++) {
        in[i] = (opus_int16)(28000.0 * sin(2.0 * 3.141592653589793 * 440.0 * i / 48000.0));
    }
    unsigned char pkt[4000];
    int nb = opus_encode(enc, in, 960, pkt, sizeof(pkt));
    if (nb <= 0) return 2;

    opus_int32 out24[960];
    float outf[960];
    int gains[2] = {32767, -32768};
    for (int g = 0; g < 2; g++) {
        if (opus_decoder_ctl(dec, OPUS_SET_GAIN(gains[g])) != OPUS_OK) return 3;
        if (opus_decode24(dec, pkt, nb, out24, 960, 0) != 960) return 4;
        for (int i = 0; i < 960; i++) {
            if (out24[i] < -8388608 || out24[i] > 8388607) {
                fprintf(stderr, "decode24 out of 24-bit bounds: %d at gain=%d\n", out24[i], gains[g]);
                return 5;
            }
        }
        if (opus_decode_float(dec, pkt, nb, outf, 960, 0) != 960) return 6;
        for (int i = 0; i < 960; i++) {
            if (!isfinite(outf[i])) return 7;
        }
    }
    opus_encoder_destroy(enc);
    opus_decoder_destroy(dec);
    printf("FLOAT_GAIN_SAT_OK\n");
    return 0;
}
"""
    res_c = compile_and_run_c_driver(ctx, c_src, driver_name="f03_float_gain_sat")
    ctx.assert_rc(res_c, 0, "Float decode24/decode_float gain saturation failed")

    # 2) Fixed-point + enable_res24 build via isolated external Rust probe
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_OPUS_FFI_DECLS
        + r"""
fn main() {
    let mut err: c_int = 0;
    let enc = unsafe { opus_encoder_create(48000, 1, OPUS_APPLICATION_AUDIO, &mut err) };
    let dec = unsafe { opus_decoder_create(48000, 1, &mut err) };
    assert!(err == OPUS_OK && !enc.is_null() && !dec.is_null());

    let mut pcm_in = [0i16; 960];
    for i in 0..960 {
        pcm_in[i] = ((2.0 * core::f64::consts::PI * 440.0 * (i as f64) / 48000.0).sin() * 28000.0) as i16;
    }
    let mut pkt = [0u8; 4000];
    let nb = unsafe { opus_encode(enc, pcm_in.as_ptr(), 960, pkt.as_mut_ptr(), pkt.len() as i32) };
    assert!(nb > 0);

    let mut out24 = [0i32; 960];
    for gain in [32767i32, -32768i32] {
        assert_eq!(unsafe { opus_decoder_ctl(dec, OPUS_SET_GAIN_REQUEST, gain) }, OPUS_OK);
        let ns = unsafe { opus_decode24(dec, pkt.as_ptr(), nb, out24.as_mut_ptr(), 960, 0) };
        assert_eq!(ns, 960);
        for &s in &out24 {
            assert!((-8388608..=8388607).contains(&s), "res24 out of bounds: {}", s);
        }
    }
    unsafe {
        opus_encoder_destroy(enc);
        opus_decoder_destroy(dec);
    }
    println!("RES24_GAIN_SAT_OK");
}
"""
    )
    res_r = run_external_rust_probe(
        ctx,
        probe_src,
        features=("c-abi", "fixed_point", "enable_res24"),
        probe_name="f03_res24_gain_sat",
    )
    ctx.assert_rc(res_r, 0, "fixed_point + enable_res24 gain saturation failed")


@register_test(
    "F03_T2_05_multi_frame_small_max_data_bytes",
    2,
    ("F03",),
    "60ms/120ms multi-frame encode with tiny max_data_bytes (2, 4, 10) never overruns buffer",
)
def test_f03_t2_05_multi_frame_small_max_data_bytes(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include <string.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, 1, OPUS_APPLICATION_AUDIO, &err);
    if (!enc || err != OPUS_OK) return 1;

    opus_int16 pcm[5760];
    for (int i = 0; i < 5760; i++) pcm[i] = (opus_int16)((i * 37) % 16000);

    int frame_sizes[2] = {2880, 5760};
    int caps[3] = {2, 4, 10};
    unsigned char buf[64];
    for (int fi = 0; fi < 2; fi++) {
        for (int ci = 0; ci < 3; ci++) {
            int cap = caps[ci];
            memset(buf, 0xA5, sizeof(buf));
            opus_int32 rc = opus_encode(enc, pcm, frame_sizes[fi], buf, cap);
            if (!(rc == OPUS_BUFFER_TOO_SMALL || (rc > 0 && rc <= cap))) {
                fprintf(stderr, "unexpected rc=%d for fs=%d cap=%d\n", rc, frame_sizes[fi], cap);
                return 2;
            }
            for (int k = cap; k < (int)sizeof(buf); k++) {
                if (buf[k] != 0xA5) {
                    fprintf(stderr, "BUFFER OVERRUN at byte %d (cap=%d)\n", k, cap);
                    return 3;
                }
            }
        }
    }
    opus_encoder_destroy(enc);
    printf("SMALL_MAX_DATA_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f03_small_max_data")
    ctx.assert_rc(res, 0, "Multi-frame small max_data_bytes test failed")
    ctx.assert_contains("SMALL_MAX_DATA_OK", res.stdout_text)


# ======================================================================
# F04 — Upstream 503d81b1..de57d49 QEXT/PFA Delta
# ======================================================================


@register_test(
    "F04_T1_01_qext_96khz_encode_decode_roundtrip",
    1,
    ("F04",),
    "QEXT 96kHz stereo round-trip preserves 28kHz ultrasonic + 1kHz tones with matching final_range",
)
def test_f04_t1_01_qext_96khz_encode_decode_roundtrip(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_OPUS_FFI_DECLS
        + r"""
fn goertzel(samples: &[f32], rate: f64, freq: f64) -> f64 {
    let w = 2.0 * core::f64::consts::PI * freq / rate;
    let coeff = 2.0 * w.cos();
    let (mut s1, mut s2) = (0.0f64, 0.0f64);
    for &x in samples {
        let s0 = (x as f64) + coeff * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    let power = s1 * s1 + s2 * s2 - coeff * s1 * s2;
    power.max(0.0).sqrt() / (samples.len() as f64)
}

fn main() {
    let mut err: c_int = 0;
    let enc = unsafe { opus_encoder_create(96000, 2, OPUS_APPLICATION_AUDIO, &mut err) };
    assert!(err == OPUS_OK && !enc.is_null(), "96k enc failed: {}", err);
    let dec = unsafe { opus_decoder_create(96000, 2, &mut err) };
    assert!(err == OPUS_OK && !dec.is_null(), "96k dec failed: {}", err);

    assert_eq!(unsafe { opus_encoder_ctl(enc, OPUS_SET_BITRATE_REQUEST, 256000i32) }, OPUS_OK);
    assert_eq!(unsafe { opus_encoder_ctl(enc, OPUS_SET_QEXT_REQUEST, 1i32) }, OPUS_OK);
    let mut qext_val: i32 = 0;
    assert_eq!(unsafe { opus_encoder_ctl(enc, OPUS_GET_QEXT_REQUEST, &mut qext_val) }, OPUS_OK);
    assert_eq!(qext_val, 1, "GET_QEXT must report 1");

    let fs = 1920usize;
    let mut pcm_in = vec![0.0f32; fs * 2];
    let mut pcm_out = vec![0.0f32; fs * 2];
    let mut pkt = vec![0u8; 8000];
    let mut ch0_all: Vec<f32> = Vec::new();

    for f in 0..10usize {
        for i in 0..fs {
            let t = ((f * fs + i) as f64) / 96000.0;
            let v = (0.35 * (2.0 * core::f64::consts::PI * 1000.0 * t).sin()
                   + 0.30 * (2.0 * core::f64::consts::PI * 28000.0 * t).sin()) as f32;
            pcm_in[2 * i] = v;
            pcm_in[2 * i + 1] = v;
        }
        let nb = unsafe { opus_encode_float(enc, pcm_in.as_ptr(), fs as c_int, pkt.as_mut_ptr(), pkt.len() as i32) };
        assert!(nb > 0, "96k encode failed: {}", nb);
        let mut er: u32 = 0;
        let mut dr: u32 = 0;
        unsafe { opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE_REQUEST, &mut er) };
        let ns = unsafe { opus_decode_float(dec, pkt.as_ptr(), nb, pcm_out.as_mut_ptr(), fs as c_int, 0) };
        assert_eq!(ns, fs as c_int);
        unsafe { opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE_REQUEST, &mut dr) };
        assert_eq!(er, dr, "96k final_range mismatch on frame {}", f);
        if f >= 3 {
            for i in 0..fs { ch0_all.push(pcm_out[2 * i]); }
        }
    }

    let mag_1k = goertzel(&ch0_all, 96000.0, 1000.0);
    let mag_28k = goertzel(&ch0_all, 96000.0, 28000.0);
    assert!(mag_1k > 0.05, "1kHz tone lost: {}", mag_1k);
    assert!(mag_28k > 0.03, "28kHz QEXT ultrasonic tone not preserved: {}", mag_28k);

    unsafe { opus_encoder_destroy(enc); opus_decoder_destroy(dec); }
    println!("QEXT_96K_OK mag1k={:.4} mag28k={:.4}", mag_1k, mag_28k);
}
"""
    )
    res = run_external_rust_probe(
        ctx, probe_src, features=("c-abi", "enable_qext"), probe_name="f04_qext_96k"
    )
    ctx.assert_rc(res, 0, "QEXT 96kHz roundtrip failed")
    ctx.assert_contains("QEXT_96K_OK", res.stdout_text)


@register_test(
    "F04_T1_02_qext_backward_compat_48khz_decoder",
    1,
    ("F04",),
    "QEXT-encoded packet decodes cleanly on standard 48kHz decoder with IGNORE_EXTENSIONS",
)
def test_f04_t1_02_qext_backward_compat_48khz_decoder(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_OPUS_FFI_DECLS
        + r"""
fn main() {
    let mut err: c_int = 0;
    let enc = unsafe { opus_encoder_create(96000, 2, OPUS_APPLICATION_AUDIO, &mut err) };
    assert!(err == OPUS_OK && !enc.is_null());
    assert_eq!(unsafe { opus_encoder_ctl(enc, OPUS_SET_BITRATE_REQUEST, 256000i32) }, OPUS_OK);
    assert_eq!(unsafe { opus_encoder_ctl(enc, OPUS_SET_QEXT_REQUEST, 1i32) }, OPUS_OK);

    let dec48_ign = unsafe { opus_decoder_create(48000, 2, &mut err) };
    let dec48_def = unsafe { opus_decoder_create(48000, 2, &mut err) };
    assert!(err == OPUS_OK && !dec48_ign.is_null() && !dec48_def.is_null());
    assert_eq!(unsafe { opus_decoder_ctl(dec48_ign, OPUS_SET_IGNORE_EXTENSIONS_REQUEST, 1i32) }, OPUS_OK);

    let mut pcm_in = vec![0.0f32; 1920 * 2];
    let mut out1 = vec![0.0f32; 960 * 2];
    let mut out2 = vec![0.0f32; 960 * 2];
    let mut pkt = vec![0u8; 8000];
    let mut energy = 0.0f64;

    for f in 0..6usize {
        for i in 0..1920 {
            let t = ((f * 1920 + i) as f64) / 96000.0;
            let v = (0.4 * (2.0 * core::f64::consts::PI * 1000.0 * t).sin()) as f32;
            pcm_in[2 * i] = v;
            pcm_in[2 * i + 1] = v;
        }
        let nb = unsafe { opus_encode_float(enc, pcm_in.as_ptr(), 1920, pkt.as_mut_ptr(), pkt.len() as i32) };
        assert!(nb > 0);
        let ns1 = unsafe { opus_decode_float(dec48_ign, pkt.as_ptr(), nb, out1.as_mut_ptr(), 960, 0) };
        let ns2 = unsafe { opus_decode_float(dec48_def, pkt.as_ptr(), nb, out2.as_mut_ptr(), 960, 0) };
        assert_eq!(ns1, 960);
        assert_eq!(ns2, 960);
        let (mut r1, mut r2) = (0u32, 0u32);
        unsafe {
            opus_decoder_ctl(dec48_ign, OPUS_GET_FINAL_RANGE_REQUEST, &mut r1);
            opus_decoder_ctl(dec48_def, OPUS_GET_FINAL_RANGE_REQUEST, &mut r2);
        }
        assert_eq!(r1, r2, "base-layer final_range mismatch at frame {}", f);
        for &s in &out1 { energy += (s as f64) * (s as f64); }
    }
    assert!(energy > 10.0, "48kHz base-layer energy too low: {}", energy);
    unsafe {
        opus_encoder_destroy(enc);
        opus_decoder_destroy(dec48_ign);
        opus_decoder_destroy(dec48_def);
    }
    println!("QEXT_48K_COMPAT_OK");
}
"""
    )
    res = run_external_rust_probe(
        ctx, probe_src, features=("c-abi", "enable_qext"), probe_name="f04_qext_48k_compat"
    )
    ctx.assert_rc(res, 0, "QEXT 48kHz backward compatibility failed")
    ctx.assert_contains("QEXT_48K_COMPAT_OK", res.stdout_text)


@register_test(
    "F04_T1_03_qext_96khz_24bit_decode24",
    1,
    ("F04",),
    "QEXT 96kHz 24-bit encode24/decode24 reconstructs quiet tone with high dynamic range",
)
def test_f04_t1_03_qext_96khz_24bit_decode24(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_OPUS_FFI_DECLS
        + r"""
fn main() {
    let mut err: c_int = 0;
    let enc = unsafe { opus_encoder_create(96000, 1, OPUS_APPLICATION_AUDIO, &mut err) };
    let dec = unsafe { opus_decoder_create(96000, 1, &mut err) };
    assert!(err == OPUS_OK && !enc.is_null() && !dec.is_null());
    assert_eq!(unsafe { opus_encoder_ctl(enc, OPUS_SET_BITRATE_REQUEST, 256000i32) }, OPUS_OK);
    assert_eq!(unsafe { opus_encoder_ctl(enc, OPUS_SET_QEXT_REQUEST, 1i32) }, OPUS_OK);

    let mut pcm_in = vec![0i32; 1920];
    let mut pcm_out = vec![0i32; 1920];
    let mut pkt = vec![0u8; 8000];
    let mut quiet_energy = 0.0f64;

    // Quiet tone at -54 dBFS (~16000 in 24-bit scale of 8388607) -> requires >16-bit dynamic range.
    for f in 0..8usize {
        for i in 0..1920 {
            let t = ((f * 1920 + i) as f64) / 96000.0;
            pcm_in[i] = (16000.0 * (2.0 * core::f64::consts::PI * 1000.0 * t).sin()) as i32;
        }
        let nb = unsafe { opus_encode24(enc, pcm_in.as_ptr(), 1920, pkt.as_mut_ptr(), pkt.len() as i32) };
        assert!(nb > 0);
        let ns = unsafe { opus_decode24(dec, pkt.as_ptr(), nb, pcm_out.as_mut_ptr(), 1920, 0) };
        assert_eq!(ns, 1920);
        for &s in &pcm_out {
            assert!((-8388608..=8388607).contains(&s));
        }
        if f >= 3 {
            for &s in &pcm_out { quiet_energy += (s as f64) * (s as f64); }
        }
    }
    let rms = (quiet_energy / (5.0 * 1920.0)).sqrt();
    assert!(rms > 5000.0 && rms < 30000.0, "unexpected 24-bit quiet tone RMS: {}", rms);
    unsafe { opus_encoder_destroy(enc); opus_decoder_destroy(dec); }
    println!("QEXT_24BIT_OK rms={:.1}", rms);
}
"""
    )
    res = run_external_rust_probe(
        ctx, probe_src, features=("c-abi", "enable_qext"), probe_name="f04_qext_24bit"
    )
    ctx.assert_rc(res, 0, "QEXT 96kHz 24-bit decode24 test failed")
    ctx.assert_contains("QEXT_24BIT_OK", res.stdout_text)


@register_test(
    "F04_T1_04_qext_96khz_smooth_fade_mode_switch",
    1,
    ("F04",),
    "96kHz CELT<->SILK/PLC smooth_fade mode switch (de57d49/94c78ac/387b169) is finite and panic-free",
)
def test_f04_t1_04_qext_96khz_smooth_fade_mode_switch(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_OPUS_FFI_DECLS
        + r"""
fn main() {
    let mut err: c_int = 0;
    let enc_celt = unsafe { opus_encoder_create(96000, 1, OPUS_APPLICATION_RESTRICTED_CELT, &mut err) };
    let enc_silk = unsafe { opus_encoder_create(48000, 1, OPUS_APPLICATION_RESTRICTED_SILK, &mut err) };
    let dec = unsafe { opus_decoder_create(96000, 1, &mut err) };
    assert!(err == OPUS_OK && !enc_celt.is_null() && !enc_silk.is_null() && !dec.is_null());
    unsafe { opus_encoder_ctl(enc_celt, OPUS_SET_QEXT_REQUEST, 1i32) };

    let mut in96 = vec![0.0f32; 1920];
    let mut in48 = vec![0.0f32; 960];
    let mut out96 = vec![0.0f32; 1920];
    let mut pkt = vec![0u8; 8000];

    for f in 0..12usize {
        for i in 0..1920 {
            in96[i] = (0.3 * (2.0 * core::f64::consts::PI * 440.0 * (f * 1920 + i) as f64 / 96000.0).sin()) as f32;
        }
        for i in 0..960 {
            in48[i] = (0.3 * (2.0 * core::f64::consts::PI * 440.0 * (f * 960 + i) as f64 / 48000.0).sin()) as f32;
        }
        let ns = if f == 4 || f == 9 {
            // PLC transition at 96 kHz
            unsafe { opus_decode_float(dec, core::ptr::null(), 0, out96.as_mut_ptr(), 1920, 0) }
        } else if f % 3 == 0 {
            let nb = unsafe { opus_encode_float(enc_silk, in48.as_ptr(), 960, pkt.as_mut_ptr(), pkt.len() as i32) };
            assert!(nb > 0);
            unsafe { opus_decode_float(dec, pkt.as_ptr(), nb, out96.as_mut_ptr(), 1920, 0) }
        } else {
            let nb = unsafe { opus_encode_float(enc_celt, in96.as_ptr(), 1920, pkt.as_mut_ptr(), pkt.len() as i32) };
            assert!(nb > 0);
            unsafe { opus_decode_float(dec, pkt.as_ptr(), nb, out96.as_mut_ptr(), 1920, 0) }
        };
        assert_eq!(ns, 1920);
        for &s in &out96 {
            assert!(s.is_finite() && s.abs() < 4.0, "non-finite/exploded 96k transition sample: {}", s);
        }
    }
    unsafe {
        opus_encoder_destroy(enc_celt);
        opus_encoder_destroy(enc_silk);
        opus_decoder_destroy(dec);
    }
    println!("QEXT_SMOOTH_FADE_OK");
}
"""
    )
    res = run_external_rust_probe(
        ctx, probe_src, features=("c-abi", "enable_qext"), probe_name="f04_qext_fade"
    )
    ctx.assert_rc(res, 0, "96kHz smooth_fade mode switch failed")
    ctx.assert_contains("QEXT_SMOOTH_FADE_OK", res.stdout_text)


@register_test(
    "F04_T1_05_custom_modes_and_pfa_roundtrip",
    1,
    ("F04",),
    "Custom modes + PFA + QEXT round-trip (48k/240, 96k/1920, 96k/1440) succeeds with positive correlation",
)
def test_f04_t1_05_custom_modes_and_pfa_roundtrip(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_OPUS_FFI_DECLS
        + r"""
extern "C" {
    fn opus_custom_mode_create(fs: i32, frame_size: c_int, error: *mut c_int) -> *mut OpusCustomMode;
    fn opus_custom_mode_destroy(mode: *mut OpusCustomMode);
    fn opus_custom_encoder_create(mode: *const OpusCustomMode, channels: c_int, error: *mut c_int) -> *mut OpusCustomEncoder;
    fn opus_custom_encoder_destroy(st: *mut OpusCustomEncoder);
    fn opus_custom_encode(st: *mut OpusCustomEncoder, pcm: *const i16, frame_size: c_int, compressed: *mut c_uchar, max_bytes: c_int) -> c_int;
    fn opus_custom_decoder_create(mode: *const OpusCustomMode, channels: c_int, error: *mut c_int) -> *mut OpusCustomDecoder;
    fn opus_custom_decoder_destroy(st: *mut OpusCustomDecoder);
    fn opus_custom_decode(st: *mut OpusCustomDecoder, data: *const c_uchar, len: c_int, pcm: *mut i16, frame_size: c_int) -> c_int;
}

fn check_mode(fs: i32, frame_size: usize) {
    let mut err: c_int = 0;
    let mode = unsafe { opus_custom_mode_create(fs, frame_size as c_int, &mut err) };
    assert!(err == OPUS_OK && !mode.is_null(), "custom_mode_create({}, {}) failed: {}", fs, frame_size, err);
    let enc = unsafe { opus_custom_encoder_create(mode, 1, &mut err) };
    let dec = unsafe { opus_custom_decoder_create(mode, 1, &mut err) };
    assert!(err == OPUS_OK && !enc.is_null() && !dec.is_null());

    let mut pcm_in = vec![0i16; frame_size];
    let mut pcm_out = vec![0i16; frame_size];
    let mut pkt = vec![0u8; 200];
    let mut energy = 0.0f64;
    for f in 0..5usize {
        for i in 0..frame_size {
            let t = ((f * frame_size + i) as f64) / (fs as f64);
            pcm_in[i] = (14000.0 * (2.0 * core::f64::consts::PI * 500.0 * t).sin()) as i16;
        }
        let nb = unsafe { opus_custom_encode(enc, pcm_in.as_ptr(), frame_size as c_int, pkt.as_mut_ptr(), 120) };
        assert!(nb > 0, "custom encode failed ({}, {}): {}", fs, frame_size, nb);
        let ns = unsafe { opus_custom_decode(dec, pkt.as_ptr(), nb, pcm_out.as_mut_ptr(), frame_size as c_int) };
        assert_eq!(ns, frame_size as c_int);
        for &s in &pcm_out { energy += (s as f64) * (s as f64); }
    }
    assert!(energy > 1e7, "custom mode ({}, {}) decoded energy too low: {}", fs, frame_size, energy);
    unsafe {
        opus_custom_encoder_destroy(enc);
        opus_custom_decoder_destroy(dec);
        opus_custom_mode_destroy(mode);
    }
}

fn main() {
    check_mode(48000, 240);
    check_mode(96000, 1920);
    check_mode(96000, 1440);
    println!("CUSTOM_PFA_OK");
}
"""
    )
    res = run_external_rust_probe(
        ctx,
        probe_src,
        features=("c-abi", "custom_modes", "pfa", "enable_qext"),
        probe_name="f04_custom_pfa",
    )
    ctx.assert_rc(res, 0, "Custom modes + PFA roundtrip failed")
    ctx.assert_contains("CUSTOM_PFA_OK", res.stdout_text)


@register_test(
    "F04_T2_01_96khz_rejected_without_enable_qext",
    2,
    ("F04",),
    "96kHz encoder/decoder creation returns OPUS_BAD_ARG when enable_qext feature is off",
)
def test_f04_t2_01_96khz_rejected_without_enable_qext(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_OPUS_FFI_DECLS
        + r"""
fn main() {
    let mut err: c_int = 0;
    let enc = unsafe { opus_encoder_create(96000, 2, OPUS_APPLICATION_AUDIO, &mut err) };
    assert!(enc.is_null() && err == OPUS_BAD_ARG, "96k enc without QEXT must return BAD_ARG, got {}", err);
    err = 0;
    let dec = unsafe { opus_decoder_create(96000, 2, &mut err) };
    assert!(dec.is_null() && err == OPUS_BAD_ARG, "96k dec without QEXT must return BAD_ARG, got {}", err);
    println!("NO_QEXT_96K_REJECTED_OK");
}
"""
    )
    res = run_external_rust_probe(
        ctx,
        probe_src,
        features=("c-abi",),
        no_default_features=True,
        probe_name="f04_no_qext_96k",
    )
    ctx.assert_rc(res, 0, "96kHz rejection without enable_qext failed")


@register_test(
    "F04_T2_02_oversized_qext_extension_ignored",
    2,
    ("F04",),
    "Commit 93ac0e0651: QEXT Extension ID 124 payload >12000 bytes is safely ignored without OOB/panic",
)
def test_f04_t2_02_oversized_qext_extension_ignored(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_OPUS_FFI_DECLS
        + r"""
fn main() {
    let mut err: c_int = 0;
    let enc = unsafe { opus_encoder_create(96000, 1, OPUS_APPLICATION_AUDIO, &mut err) };
    let dec = unsafe { opus_decoder_create(96000, 1, &mut err) };
    assert!(err == OPUS_OK && !enc.is_null() && !dec.is_null());

    // Encode a valid base-layer 20ms frame.
    let pcm_in = vec![0i16; 1920];
    let mut base_pkt = vec![0u8; 4000];
    let nb = unsafe { opus_encode(enc, pcm_in.as_ptr(), 1920, base_pkt.as_mut_ptr(), base_pkt.len() as i32) };
    assert!(nb >= 2);
    let toc = base_pkt[0];
    let frame_payload = &base_pkt[1..nb as usize];

    // Build Code-3 padded packet (p=1, v=0, M=1) with Extension ID 124 (L=0 -> takes rest of padding)
    // carrying 12500 bytes (> 12000 cap).
    let ext_payload_len = 12500usize;
    let total_pad_content = 1 + ext_payload_len; // 1 byte ext header (124<<1 | 0 = 0xF8) + 12500 bytes
    let mut crafted: Vec<u8> = Vec::new();
    crafted.push((toc & 0xFC) | 0x03);
    crafted.push(0x41); // p=1, v=0, M=1
    let mut rem = total_pad_content;
    while rem > 254 {
        crafted.push(255);
        rem -= 254;
    }
    crafted.push(rem as u8);
    crafted.extend_from_slice(frame_payload);
    crafted.push(124u8 << 1); // ID=124, L=0 (remaining padding)
    crafted.resize(crafted.len() + ext_payload_len, 0x55);

    let mut out = vec![0i16; 1920];
    let ns = unsafe { opus_decode(dec, crafted.as_ptr(), crafted.len() as i32, out.as_mut_ptr(), 1920, 0) };
    assert_eq!(ns, 1920, "oversized QEXT extension must still decode base layer cleanly, got {}", ns);

    unsafe { opus_encoder_destroy(enc); opus_decoder_destroy(dec); }
    println!("OVERSIZED_QEXT_IGNORED_OK");
}
"""
    )
    res = run_external_rust_probe(
        ctx, probe_src, features=("c-abi", "enable_qext"), probe_name="f04_oversized_qext"
    )
    ctx.assert_rc(res, 0, "Oversized QEXT extension test failed")


@register_test(
    "F04_T2_03_custom_mode_invalid_framesizes_rejected",
    2,
    ("F04",),
    "Commit 5f74436ddd: invalid custom mode frame sizes (1200, 42, 0) and Fs=7000 return OPUS_BAD_ARG",
)
def test_f04_t2_03_custom_mode_invalid_framesizes_rejected(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_OPUS_FFI_DECLS
        + r"""
extern "C" {
    fn opus_custom_mode_create(fs: i32, frame_size: c_int, error: *mut c_int) -> *mut OpusCustomMode;
}

fn main() {
    let invalid = [(96000, 1200), (48000, 42), (48000, 0), (7000, 240)];
    for (fs, fsz) in invalid {
        let mut err: c_int = 0;
        let mode = unsafe { opus_custom_mode_create(fs, fsz, &mut err) };
        assert!(mode.is_null(), "expected NULL custom mode for ({}, {})", fs, fsz);
        assert_eq!(err, OPUS_BAD_ARG, "expected BAD_ARG for ({}, {}), got {}", fs, fsz, err);
    }
    println!("CUSTOM_INVALID_OK");
}
"""
    )
    res = run_external_rust_probe(
        ctx,
        probe_src,
        features=("c-abi", "custom_modes", "enable_qext"),
        probe_name="f04_custom_invalid",
    )
    ctx.assert_rc(res, 0, "Invalid custom mode frame_size rejection failed")


@register_test(
    "F04_T2_04_ignore_extensions_disables_qext_payload",
    2,
    ("F04",),
    "OPUS_SET_IGNORE_EXTENSIONS(1) strips >20kHz QEXT refinement while decoding cleanly",
)
def test_f04_t2_04_ignore_extensions_disables_qext_payload(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_OPUS_FFI_DECLS
        + r"""
fn goertzel(samples: &[f32], rate: f64, freq: f64) -> f64 {
    let w = 2.0 * core::f64::consts::PI * freq / rate;
    let coeff = 2.0 * w.cos();
    let (mut s1, mut s2) = (0.0f64, 0.0f64);
    for &x in samples {
        let s0 = (x as f64) + coeff * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    (s1 * s1 + s2 * s2 - coeff * s1 * s2).max(0.0).sqrt() / (samples.len() as f64)
}

fn main() {
    let mut err: c_int = 0;
    let enc = unsafe { opus_encoder_create(96000, 1, OPUS_APPLICATION_AUDIO, &mut err) };
    let dec_full = unsafe { opus_decoder_create(96000, 1, &mut err) };
    let dec_ign  = unsafe { opus_decoder_create(96000, 1, &mut err) };
    assert!(err == OPUS_OK && !enc.is_null() && !dec_full.is_null() && !dec_ign.is_null());
    assert_eq!(unsafe { opus_encoder_ctl(enc, OPUS_SET_BITRATE_REQUEST, 256000i32) }, OPUS_OK);
    assert_eq!(unsafe { opus_encoder_ctl(enc, OPUS_SET_QEXT_REQUEST, 1i32) }, OPUS_OK);
    assert_eq!(unsafe { opus_decoder_ctl(dec_ign, OPUS_SET_IGNORE_EXTENSIONS_REQUEST, 1i32) }, OPUS_OK);

    let mut pcm_in = vec![0.0f32; 1920];
    let mut out_full = vec![0.0f32; 1920];
    let mut out_ign = vec![0.0f32; 1920];
    let mut pkt = vec![0u8; 8000];
    let mut full_acc: Vec<f32> = Vec::new();
    let mut ign_acc: Vec<f32> = Vec::new();

    for f in 0..8usize {
        for i in 0..1920 {
            let t = ((f * 1920 + i) as f64) / 96000.0;
            pcm_in[i] = (0.25 * (2.0 * core::f64::consts::PI * 1000.0 * t).sin()
                       + 0.35 * (2.0 * core::f64::consts::PI * 28000.0 * t).sin()) as f32;
        }
        let nb = unsafe { opus_encode_float(enc, pcm_in.as_ptr(), 1920, pkt.as_mut_ptr(), pkt.len() as i32) };
        assert!(nb > 0);
        assert_eq!(unsafe { opus_decode_float(dec_full, pkt.as_ptr(), nb, out_full.as_mut_ptr(), 1920, 0) }, 1920);
        assert_eq!(unsafe { opus_decode_float(dec_ign, pkt.as_ptr(), nb, out_ign.as_mut_ptr(), 1920, 0) }, 1920);
        if f >= 3 {
            full_acc.extend_from_slice(&out_full);
            ign_acc.extend_from_slice(&out_ign);
        }
    }
    let e_full = goertzel(&full_acc, 96000.0, 28000.0);
    let e_ign = goertzel(&ign_acc, 96000.0, 28000.0);
    assert!(e_full > 0.03, "expected ultrasonic energy with QEXT enabled: {}", e_full);
    assert!(e_ign < e_full * 0.25, "IGNORE_EXTENSIONS(1) did not strip 28kHz QEXT: ign={} full={}", e_ign, e_full);

    unsafe { opus_encoder_destroy(enc); opus_decoder_destroy(dec_full); opus_decoder_destroy(dec_ign); }
    println!("IGNORE_EXT_QEXT_OK full={:.4} ign={:.4}", e_full, e_ign);
}
"""
    )
    res = run_external_rust_probe(
        ctx, probe_src, features=("c-abi", "enable_qext"), probe_name="f04_ignore_ext"
    )
    ctx.assert_rc(res, 0, "IGNORE_EXTENSIONS QEXT stripping failed")


@register_test(
    "F04_T2_05_pfa_plus_osce_compiles_cleanly",
    2,
    ("F04",),
    "Commit 28ff2502ff: features = ['pfa', 'osce'] compiles cleanly and decodes",
)
def test_f04_t2_05_pfa_plus_osce_compiles_cleanly(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_OPUS_FFI_DECLS
        + r"""
fn main() {
    let mut err: c_int = 0;
    let enc = unsafe { opus_encoder_create(48000, 1, OPUS_APPLICATION_VOIP, &mut err) };
    let dec = unsafe { opus_decoder_create(48000, 1, &mut err) };
    assert!(err == OPUS_OK && !enc.is_null() && !dec.is_null());
    let pcm_in = [1000i16; 960];
    let mut pkt = [0u8; 4000];
    let mut pcm_out = [0i16; 960];
    let nb = unsafe { opus_encode(enc, pcm_in.as_ptr(), 960, pkt.as_mut_ptr(), pkt.len() as i32) };
    assert!(nb > 0);
    assert_eq!(unsafe { opus_decode(dec, pkt.as_ptr(), nb, pcm_out.as_mut_ptr(), 960, 0) }, 960);
    unsafe { opus_encoder_destroy(enc); opus_decoder_destroy(dec); }
    println!("PFA_OSCE_OK");
}
"""
    )
    res = run_external_rust_probe(
        ctx, probe_src, features=("c-abi", "pfa", "osce"), probe_name="f04_pfa_osce"
    )
    ctx.assert_rc(res, 0, "pfa + osce feature combination failed")


# ======================================================================
# F05 — Upstream 503d81b1..de57d49 DNN/WASM Delta
# ======================================================================


@register_test(
    "F05_T1_01_osce_decoupled_from_deep_plc",
    1,
    ("F05",),
    "Commit 316c675fa1: osce builds WITHOUT deep_plc/dred and decodes SILK at complexities 4, 6, 7",
)
def test_f05_t1_01_osce_decoupled_from_deep_plc(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_OPUS_FFI_DECLS
        + r"""
fn main() {
    let mut err: c_int = 0;
    let enc = unsafe { opus_encoder_create(48000, 1, OPUS_APPLICATION_RESTRICTED_SILK, &mut err) };
    let dec = unsafe { opus_decoder_create(48000, 1, &mut err) };
    assert!(err == OPUS_OK && !enc.is_null() && !dec.is_null());
    let mut pcm_in = [0i16; 960];
    for i in 0..960 {
        pcm_in[i] = (12000.0 * (2.0 * core::f64::consts::PI * 300.0 * i as f64 / 48000.0).sin()) as i16;
    }
    let mut pkt = [0u8; 4000];
    let mut out = [0.0f32; 960];
    for cplx in [4i32, 6i32, 7i32] {
        assert_eq!(unsafe { opus_decoder_ctl(dec, OPUS_SET_COMPLEXITY_REQUEST, cplx) }, OPUS_OK);
        let nb = unsafe { opus_encode(enc, pcm_in.as_ptr(), 960, pkt.as_mut_ptr(), pkt.len() as i32) };
        assert!(nb > 0);
        let ns = unsafe { opus_decode_float(dec, pkt.as_ptr(), nb, out.as_mut_ptr(), 960, 0) };
        assert_eq!(ns, 960);
        assert!(out.iter().all(|x| x.is_finite()));
    }
    unsafe { opus_encoder_destroy(enc); opus_decoder_destroy(dec); }
    println!("OSCE_DECOUPLED_OK");
}
"""
    )
    res = run_external_rust_probe(
        ctx,
        probe_src,
        features=("c-abi", "osce"),
        no_default_features=True,
        probe_name="f05_osce_only",
    )
    ctx.assert_rc(res, 0, "OSCE decoupled from deep_plc test failed")


@register_test(
    "F05_T1_02_dred_api_lifecycle_and_ctl",
    1,
    ("F05",),
    "DRED duration CTL, OpusDredDecoder/OpusDred lifecycle, and opus_dred_parse returning 0 on non-DRED packet",
)
def test_f05_t1_02_dred_api_lifecycle_and_ctl(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_OPUS_FFI_DECLS
        + r"""
extern "C" {
    fn opus_dred_decoder_create(error: *mut c_int) -> *mut OpusDREDDecoder;
    fn opus_dred_decoder_destroy(dec: *mut OpusDREDDecoder);
    fn opus_dred_alloc(error: *mut c_int) -> *mut OpusDRED;
    fn opus_dred_free(dred: *mut OpusDRED);
    fn opus_dred_parse(
        dred_dec: *mut OpusDREDDecoder,
        dred: *mut OpusDRED,
        data: *const c_uchar,
        len: i32,
        max_dred_samples: i32,
        sampling_rate: i32,
        dred_end: *mut c_int,
        defer_processing: c_int,
    ) -> c_int;
}

fn main() {
    let mut err: c_int = 0;
    let enc = unsafe { opus_encoder_create(48000, 1, OPUS_APPLICATION_VOIP, &mut err) };
    assert!(err == OPUS_OK && !enc.is_null());
    assert_eq!(unsafe { opus_encoder_ctl(enc, OPUS_SET_DRED_DURATION_REQUEST, 10i32) }, OPUS_OK);
    let mut dur: i32 = -1;
    assert_eq!(unsafe { opus_encoder_ctl(enc, OPUS_GET_DRED_DURATION_REQUEST, &mut dur) }, OPUS_OK);
    assert_eq!(dur, 10);

    let dred_dec = unsafe { opus_dred_decoder_create(&mut err) };
    assert!(err == OPUS_OK && !dred_dec.is_null());
    let dred = unsafe { opus_dred_alloc(&mut err) };
    assert!(err == OPUS_OK && !dred.is_null());

    // Standard non-DRED Code-0 packet
    let std_pkt: [u8; 3] = [0xF8, 0xFF, 0xFE];
    let mut dred_end: c_int = -1;
    let parsed = unsafe {
        opus_dred_parse(dred_dec, dred, std_pkt.as_ptr(), std_pkt.len() as i32, 4800, 48000, &mut dred_end, 0)
    };
    assert_eq!(parsed, 0, "standard non-DRED packet must yield 0 DRED samples, got {}", parsed);

    unsafe {
        opus_dred_free(dred);
        opus_dred_decoder_destroy(dred_dec);
        opus_encoder_destroy(enc);
    }
    println!("DRED_LIFECYCLE_OK");
}
"""
    )
    res = run_external_rust_probe(
        ctx, probe_src, features=("c-abi", "dred"), probe_name="f05_dred_lifecycle"
    )
    ctx.assert_rc(res, 0, "DRED API lifecycle and CTL test failed")


@register_test(
    "F05_T1_03_deep_plc_complexity_toggle",
    1,
    ("F05",),
    "Deep PLC feature executes PLC at complexity 0 (classical) and 6 (Deep PLC hook) with finite PCM",
)
def test_f05_t1_03_deep_plc_complexity_toggle(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_OPUS_FFI_DECLS
        + r"""
fn main() {
    let mut err: c_int = 0;
    let enc = unsafe { opus_encoder_create(48000, 1, OPUS_APPLICATION_VOIP, &mut err) };
    let dec = unsafe { opus_decoder_create(48000, 1, &mut err) };
    assert!(err == OPUS_OK && !enc.is_null() && !dec.is_null());

    let mut pcm_in = [0i16; 960];
    for i in 0..960 {
        pcm_in[i] = (14000.0 * (2.0 * core::f64::consts::PI * 260.0 * i as f64 / 48000.0).sin()) as i16;
    }
    let mut pkt = [0u8; 4000];
    let mut out = [0.0f32; 960];

    for cplx in [0i32, 6i32] {
        assert_eq!(unsafe { opus_decoder_ctl(dec, OPUS_SET_COMPLEXITY_REQUEST, cplx) }, OPUS_OK);
        for _ in 0..3 {
            let nb = unsafe { opus_encode(enc, pcm_in.as_ptr(), 960, pkt.as_mut_ptr(), pkt.len() as i32) };
            assert!(nb > 0);
            assert_eq!(unsafe { opus_decode_float(dec, pkt.as_ptr(), nb, out.as_mut_ptr(), 960, 0) }, 960);
        }
        // Trigger PLC
        let ns = unsafe { opus_decode_float(dec, core::ptr::null(), 0, out.as_mut_ptr(), 960, 0) };
        assert_eq!(ns, 960);
        assert!(out.iter().all(|x| x.is_finite()));
    }
    unsafe { opus_encoder_destroy(enc); opus_decoder_destroy(dec); }
    println!("DEEP_PLC_TOGGLE_OK");
}
"""
    )
    res = run_external_rust_probe(
        ctx, probe_src, features=("c-abi", "deep_plc"), probe_name="f05_deep_plc"
    )
    ctx.assert_rc(res, 0, "Deep PLC complexity toggle failed")


@register_test(
    "F05_T1_04_osce_bwe_ctl_and_reset",
    1,
    ("F05",),
    "OSCE_BWE CTL toggle, WB SILK -> CELT transition guard, and OPUS_RESET_STATE clean recovery",
)
def test_f05_t1_04_osce_bwe_ctl_and_reset(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_OPUS_FFI_DECLS
        + r"""
fn main() {
    let mut err: c_int = 0;
    let enc_silk = unsafe { opus_encoder_create(48000, 1, OPUS_APPLICATION_RESTRICTED_SILK, &mut err) };
    let enc_celt = unsafe { opus_encoder_create(48000, 1, OPUS_APPLICATION_RESTRICTED_CELT, &mut err) };
    let dec = unsafe { opus_decoder_create(48000, 1, &mut err) };
    assert!(err == OPUS_OK && !enc_silk.is_null() && !enc_celt.is_null() && !dec.is_null());

    assert_eq!(unsafe { opus_encoder_ctl(enc_silk, OPUS_SET_MAX_BANDWIDTH_REQUEST, OPUS_BANDWIDTH_WIDEBAND) }, OPUS_OK);
    assert_eq!(unsafe { opus_decoder_ctl(dec, OPUS_SET_OSCE_BWE_REQUEST, 1i32) }, OPUS_OK);
    let mut bwe: i32 = 0;
    assert_eq!(unsafe { opus_decoder_ctl(dec, OPUS_GET_OSCE_BWE_REQUEST, &mut bwe) }, OPUS_OK);
    assert_eq!(bwe, 1);

    let mut pcm_in = [0i16; 960];
    for i in 0..960 { pcm_in[i] = (10000.0 * (2.0 * core::f64::consts::PI * 400.0 * i as f64 / 48000.0).sin()) as i16; }
    let mut pkt = [0u8; 4000];
    let mut out = [0.0f32; 960];

    let nb_s = unsafe { opus_encode(enc_silk, pcm_in.as_ptr(), 960, pkt.as_mut_ptr(), pkt.len() as i32) };
    assert!(nb_s > 0);
    assert_eq!(unsafe { opus_decode_float(dec, pkt.as_ptr(), nb_s, out.as_mut_ptr(), 960, 0) }, 960);

    let nb_c = unsafe { opus_encode(enc_celt, pcm_in.as_ptr(), 960, pkt.as_mut_ptr(), pkt.len() as i32) };
    assert!(nb_c > 0);
    assert_eq!(unsafe { opus_decode_float(dec, pkt.as_ptr(), nb_c, out.as_mut_ptr(), 960, 0) }, 960);
    assert!(out.iter().all(|x| x.is_finite()));

    assert_eq!(unsafe { opus_decoder_ctl(dec, OPUS_RESET_STATE) }, OPUS_OK);
    assert_eq!(unsafe { opus_decode_float(dec, pkt.as_ptr(), nb_c, out.as_mut_ptr(), 960, 0) }, 960);
    assert!(out.iter().all(|x| x.is_finite()));

    unsafe { opus_encoder_destroy(enc_silk); opus_encoder_destroy(enc_celt); opus_decoder_destroy(dec); }
    println!("OSCE_BWE_RESET_OK");
}
"""
    )
    res = run_external_rust_probe(
        ctx, probe_src, features=("c-abi", "osce"), probe_name="f05_osce_bwe_reset"
    )
    ctx.assert_rc(res, 0, "OSCE BWE CTL and reset test failed")


@register_test(
    "F05_T1_05_wasm_no_std_compat_check",
    1,
    ("F05",),
    "Core opus-rs stays WASM-clean #![no_std]+alloc with zero OS-only std::fs/net/process calls",
)
def test_f05_t1_05_wasm_no_std_compat_check(ctx: TestContext) -> None:
    cargo = ctx.require_tool("cargo")
    ctx.require_file(ctx.paths.rust_dir / "Cargo.toml", "rust/Cargo.toml")
    res_check = ctx.run(
        [
            str(cargo),
            "check",
            "--offline",
            "-p",
            "opus-rs",
            "--no-default-features",
            "--target-dir",
            str(ctx.paths.cargo_target_dir),
        ],
        cwd=ctx.paths.repo_root,
    )
    ctx.assert_rc(res_check, 0, "no_std check for WASM compatibility failed")

    # Ensure core library sources (excluding bin/) have zero OS-only std::fs / std::net / std::process.
    core_files = [
        p
        for p in (ctx.paths.rust_dir / "src").rglob("*.rs")
        if "bin" not in p.relative_to(ctx.paths.rust_dir / "src").parts
    ]
    ctx.assert_true(bool(core_files), "No Rust core source files found under rust/src/")
    bad_os = scan_forbidden_patterns(
        core_files,
        [r"\bstd::fs\b", r"\bstd::net\b", r"\bstd::process\b", r"\bstd::os::"],
        ignore_comments=True,
    )
    ctx.assert_eq(bad_os, [], f"OS-only std calls found in core opus-rs: {bad_os[:5]}")

    # If wasm32-unknown-unknown target is installed, also run cargo check for wasm32!
    rustup = None
    try:
        rustup = ctx.require_tool("rustup")
    except AssertionError:
        rustup = None
    if rustup is not None:
        tlist = ctx.run([str(rustup), "target", "list", "--installed"])
        if tlist.ok and "wasm32-unknown-unknown" in tlist.stdout_text:
            res_wasm = ctx.run(
                [
                    str(cargo),
                    "check",
                    "--offline",
                    "-p",
                    "opus-rs",
                    "--no-default-features",
                    "--target",
                    "wasm32-unknown-unknown",
                    "--target-dir",
                    str(ctx.paths.cargo_target_dir),
                ],
                cwd=ctx.paths.repo_root,
            )
            ctx.assert_rc(res_wasm, 0, "wasm32-unknown-unknown check failed")


@register_test(
    "F05_T2_01_corrupt_dnn_blob_returns_bad_arg",
    2,
    ("F05",),
    "Truncated, zero-length, bad-magic, and malformed DNN weight blobs return OPUS_BAD_ARG",
)
def test_f05_t2_01_corrupt_dnn_blob_returns_bad_arg(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_OPUS_FFI_DECLS
        + r"""
extern "C" {
    fn opus_dred_decoder_create(error: *mut c_int) -> *mut OpusDREDDecoder;
    fn opus_dred_decoder_destroy(dec: *mut OpusDREDDecoder);
    fn opus_dred_decoder_ctl(dred_dec: *mut OpusDREDDecoder, request: c_int, ...) -> c_int;
}

fn main() {
    let mut err: c_int = 0;
    let dec = unsafe { opus_decoder_create(48000, 1, &mut err) };
    let dred_dec = unsafe { opus_dred_decoder_create(&mut err) };
    assert!(err == OPUS_OK && !dec.is_null() && !dred_dec.is_null());

    let bad_magic = b"NOT_DNN_WEIGHTS_1234567890abcdef";
    let truncated = b"DNNw\x00\x00\x00\x01";
    let sparse_corrupt = [b'D', b'N', b'N', b'w', 0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0x7F, 0, 0, 0, 0];

    let blobs: [&[u8]; 4] = [&[], bad_magic, truncated, &sparse_corrupt];
    for blob in blobs {
        let rc1 = unsafe {
            opus_decoder_ctl(dec, OPUS_SET_DNN_BLOB_REQUEST, blob.as_ptr() as *const c_void, blob.len() as i32)
        };
        assert_eq!(rc1, OPUS_BAD_ARG, "decoder SET_DNN_BLOB must reject corrupt blob (len={}), got {}", blob.len(), rc1);
        let rc2 = unsafe {
            opus_dred_decoder_ctl(dred_dec, OPUS_SET_DNN_BLOB_REQUEST, blob.as_ptr() as *const c_void, blob.len() as i32)
        };
        assert_eq!(rc2, OPUS_BAD_ARG, "dred_decoder SET_DNN_BLOB must reject corrupt blob (len={}), got {}", blob.len(), rc2);
    }
    unsafe { opus_decoder_destroy(dec); opus_dred_decoder_destroy(dred_dec); }
    println!("CORRUPT_DNN_BLOB_OK");
}
"""
    )
    res = run_external_rust_probe(
        ctx, probe_src, features=("c-abi", "dred", "osce"), probe_name="f05_corrupt_blob"
    )
    ctx.assert_rc(res, 0, "Corrupt DNN blob rejection failed")


@register_test(
    "F05_T2_02_osce_bwe_without_loaded_models_safe",
    2,
    ("F05",),
    "Commit 0b3a9fd06c: OSCE_BWE(1) at complexity >= 4 without loaded weights falls back safely",
)
def test_f05_t2_02_osce_bwe_without_loaded_models_safe(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_OPUS_FFI_DECLS
        + r"""
fn main() {
    let mut err: c_int = 0;
    let enc = unsafe { opus_encoder_create(48000, 1, OPUS_APPLICATION_RESTRICTED_SILK, &mut err) };
    let dec = unsafe { opus_decoder_create(48000, 1, &mut err) };
    assert!(err == OPUS_OK && !enc.is_null() && !dec.is_null());
    assert_eq!(unsafe { opus_encoder_ctl(enc, OPUS_SET_MAX_BANDWIDTH_REQUEST, OPUS_BANDWIDTH_WIDEBAND) }, OPUS_OK);
    assert_eq!(unsafe { opus_decoder_ctl(dec, OPUS_SET_COMPLEXITY_REQUEST, 6i32) }, OPUS_OK);
    assert_eq!(unsafe { opus_decoder_ctl(dec, OPUS_SET_OSCE_BWE_REQUEST, 1i32) }, OPUS_OK);

    let mut pcm_in = [0i16; 960];
    for i in 0..960 { pcm_in[i] = (8000.0 * (2.0 * core::f64::consts::PI * 500.0 * i as f64 / 48000.0).sin()) as i16; }
    let mut pkt = [0u8; 4000];
    let mut out = [0.0f32; 960];
    for _ in 0..4 {
        let nb = unsafe { opus_encode(enc, pcm_in.as_ptr(), 960, pkt.as_mut_ptr(), pkt.len() as i32) };
        assert!(nb > 0);
        let ns = unsafe { opus_decode_float(dec, pkt.as_ptr(), nb, out.as_mut_ptr(), 960, 0) };
        assert_eq!(ns, 960);
        assert!(out.iter().all(|x| x.is_finite()));
    }
    unsafe { opus_encoder_destroy(enc); opus_decoder_destroy(dec); }
    println!("OSCE_NO_MODEL_SAFE_OK");
}
"""
    )
    res = run_external_rust_probe(
        ctx, probe_src, features=("c-abi", "osce"), probe_name="f05_osce_no_model"
    )
    ctx.assert_rc(res, 0, "OSCE BWE without loaded weights failed")


@register_test(
    "F05_T2_03_adversarial_dred_extension_126_bounds",
    2,
    ("F05",),
    "Adversarial Extension ID 126 (DRED) with extreme latent/pitch bytes stays bounded and panic-free",
)
def test_f05_t2_03_adversarial_dred_extension_126_bounds(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_OPUS_FFI_DECLS
        + r"""
extern "C" {
    fn opus_dred_decoder_create(error: *mut c_int) -> *mut OpusDREDDecoder;
    fn opus_dred_decoder_destroy(dec: *mut OpusDREDDecoder);
    fn opus_dred_alloc(error: *mut c_int) -> *mut OpusDRED;
    fn opus_dred_free(dred: *mut OpusDRED);
    fn opus_dred_parse(
        dred_dec: *mut OpusDREDDecoder,
        dred: *mut OpusDRED,
        data: *const c_uchar,
        len: i32,
        max_dred_samples: i32,
        sampling_rate: i32,
        dred_end: *mut c_int,
        defer_processing: c_int,
    ) -> c_int;
    fn opus_dred_process(dred_dec: *mut OpusDREDDecoder, src: *const OpusDRED, dst: *mut OpusDRED) -> c_int;
    fn opus_decoder_dred_decode_float(
        st: *mut OpusDecoder,
        dred: *const OpusDRED,
        dred_offset: i32,
        pcm: *mut f32,
        frame_size: i32,
    ) -> c_int;
}

fn main() {
    let mut err: c_int = 0;
    let dec = unsafe { opus_decoder_create(48000, 1, &mut err) };
    let dred_dec = unsafe { opus_dred_decoder_create(&mut err) };
    let dred = unsafe { opus_dred_alloc(&mut err) };
    assert!(err == OPUS_OK && !dec.is_null() && !dred_dec.is_null() && !dred.is_null());

    // Code-3 padded packet with Extension ID 126 (126<<1 = 0xFC) carrying extreme all-0xFF and all-0x00 payloads.
    for fill in [0xFFu8, 0x00u8, 0x80u8, 0x7Fu8] {
        let mut pkt = vec![0xFB, 0x41, 41, 0x11, 0x22, 0xFC];
        pkt.resize(pkt.len() + 40, fill);
        let mut dred_end: c_int = 0;
        let rc = unsafe {
            opus_dred_parse(dred_dec, dred, pkt.as_ptr(), pkt.len() as i32, 4800, 48000, &mut dred_end, 1)
        };
        if rc > 0 {
            let prc = unsafe { opus_dred_process(dred_dec, dred, dred) };
            if prc == OPUS_OK {
                let mut out = [0.0f32; 960];
                let drc = unsafe { opus_decoder_dred_decode_float(dec, dred, 960, out.as_mut_ptr(), 960) };
                if drc > 0 {
                    assert!(out[..drc as usize].iter().all(|x| x.is_finite()));
                }
            }
        }
    }
    unsafe {
        opus_dred_free(dred);
        opus_dred_decoder_destroy(dred_dec);
        opus_decoder_destroy(dec);
    }
    println!("DRED_EXT126_BOUNDS_OK");
}
"""
    )
    res = run_external_rust_probe(
        ctx, probe_src, features=("c-abi", "dred"), probe_name="f05_dred_ext126"
    )
    ctx.assert_rc(res, 0, "Adversarial DRED Extension 126 bounds test failed")


@register_test(
    "F05_T2_04_dred_decode_before_process_rejected",
    2,
    ("F05",),
    "Calling opus_decoder_dred_decode on uninitialized/unprocessed OpusDred returns OPUS_BAD_ARG",
)
def test_f05_t2_04_dred_decode_before_process_rejected(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_OPUS_FFI_DECLS
        + r"""
extern "C" {
    fn opus_dred_alloc(error: *mut c_int) -> *mut OpusDRED;
    fn opus_dred_free(dred: *mut OpusDRED);
    fn opus_decoder_dred_decode(
        st: *mut OpusDecoder,
        dred: *const OpusDRED,
        dred_offset: i32,
        pcm: *mut i16,
        frame_size: i32,
    ) -> c_int;
}

fn main() {
    let mut err: c_int = 0;
    let dec = unsafe { opus_decoder_create(48000, 1, &mut err) };
    let dred = unsafe { opus_dred_alloc(&mut err) };
    assert!(err == OPUS_OK && !dec.is_null() && !dred.is_null());

    let mut out = [0i16; 960];
    let rc = unsafe { opus_decoder_dred_decode(dec, dred, 960, out.as_mut_ptr(), 960) };
    assert_eq!(rc, OPUS_BAD_ARG, "unprocessed OpusDred decode must return BAD_ARG (-1), got {}", rc);

    unsafe { opus_dred_free(dred); opus_decoder_destroy(dec); }
    println!("DRED_UNPROCESSED_REJECT_OK");
}
"""
    )
    res = run_external_rust_probe(
        ctx, probe_src, features=("c-abi", "dred"), probe_name="f05_dred_unproc"
    )
    ctx.assert_rc(res, 0, "Unprocessed DRED decode rejection failed")


@register_test(
    "F05_T2_05_dred_unimplemented_when_feature_off",
    2,
    ("F05",),
    "OPUS_SET_DRED_DURATION and OPUS_SET_OSCE_BWE return OPUS_UNIMPLEMENTED when features are disabled",
)
def test_f05_t2_05_dred_unimplemented_when_feature_off(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_OPUS_FFI_DECLS
        + r"""
fn main() {
    let mut err: c_int = 0;
    let enc = unsafe { opus_encoder_create(48000, 1, OPUS_APPLICATION_VOIP, &mut err) };
    let dec = unsafe { opus_decoder_create(48000, 1, &mut err) };
    assert!(err == OPUS_OK && !enc.is_null() && !dec.is_null());

    let rc1 = unsafe { opus_encoder_ctl(enc, OPUS_SET_DRED_DURATION_REQUEST, 5i32) };
    assert_eq!(rc1, OPUS_UNIMPLEMENTED, "expected UNIMPLEMENTED for SET_DRED_DURATION without dred, got {}", rc1);
    let rc2 = unsafe { opus_decoder_ctl(dec, OPUS_SET_OSCE_BWE_REQUEST, 1i32) };
    assert_eq!(rc2, OPUS_UNIMPLEMENTED, "expected UNIMPLEMENTED for SET_OSCE_BWE without osce, got {}", rc2);

    unsafe { opus_encoder_destroy(enc); opus_decoder_destroy(dec); }
    println!("DRED_OSCE_UNIMPL_OK");
}
"""
    )
    res = run_external_rust_probe(
        ctx,
        probe_src,
        features=("c-abi",),
        no_default_features=True,
        probe_name="f05_unimpl_off",
    )
    ctx.assert_rc(res, 0, "DRED/OSCE unimplemented check failed")
