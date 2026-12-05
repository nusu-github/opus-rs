"""Opaque-box E2E tests for F11–F16 (Option R1 Q2/Q3 SIMD, hex tables, Gappa, Lean 4, contracts).

Covers:
- F11: Vec8I32 SIMD TCB & Integer Kernels (Q2 Verus) (5 T1 + 5 T2)
- F12: Vec8F32 SIMD TCB & FP Kernels (Q3 Verus) (5 T1 + 5 T2)
- F13: Hex Constant Tables (f32::from_bits) (5 T1 + 5 T2)
- F14: Standalone Gappa 1.4.1 Half-ULP Proofs (5 T1 + 5 T2)
- F15: Lean 4 + Mathlib + FloatLib v4.3.0 Proofs (5 T1 + 5 T2; T1_01 slow_lean=True)
- F16: Numerical & Disassembly Contracts (5 T1 + 5 T2)
Total: 60 tests (30 Tier 1 + 30 Tier 2).
"""

from __future__ import annotations

import json
import math
import os
import re
import shutil
import struct
from pathlib import Path

from e2e.lib.harness import TestContext, register_test
from e2e.lib.probes import (
    analyze_objdump_disasm,
    assert_lean_axioms_clean,
    compile_and_run_c_driver,
    extract_lean_hex_constants,
    extract_rust_hex_constants,
    find_rust_c_abi_lib,
    run_audit_on_mutated_copy,
    run_external_rust_probe,
    run_opus_compare,
    scan_forbidden_patterns,
    stage_mutated_repo_copy,
)

_RUST_FFI_MINIMAL = r"""
use core::ffi::{c_int, c_uchar};

#[repr(C)]
pub struct OpusEncoder { _private: [u8; 0] }
#[repr(C)]
pub struct OpusDecoder { _private: [u8; 0] }

#[allow(dead_code)]
const OPUS_OK: c_int = 0;
#[allow(dead_code)]
const OPUS_APPLICATION_VOIP: c_int = 2048;
#[allow(dead_code)]
const OPUS_APPLICATION_AUDIO: c_int = 2049;
#[allow(dead_code)]
const OPUS_APPLICATION_RESTRICTED_LOWDELAY: c_int = 2051;
#[allow(dead_code)]
const OPUS_GET_FINAL_RANGE_REQUEST: c_int = 4031;
#[allow(dead_code)]
const OPUS_SET_BITRATE_REQUEST: c_int = 4002;

extern "C" {
    fn opus_encoder_create(fs: i32, channels: c_int, application: c_int, error: *mut c_int) -> *mut OpusEncoder;
    fn opus_encoder_destroy(st: *mut OpusEncoder);
    fn opus_encode(st: *mut OpusEncoder, pcm: *const i16, frame_size: c_int, data: *mut c_uchar, max_data_bytes: i32) -> i32;
    fn opus_encode_float(st: *mut OpusEncoder, pcm: *const f32, frame_size: c_int, data: *mut c_uchar, max_data_bytes: i32) -> i32;
    fn opus_encoder_ctl(st: *mut OpusEncoder, request: c_int, ...) -> c_int;
    fn opus_decoder_create(fs: i32, channels: c_int, error: *mut c_int) -> *mut OpusDecoder;
    fn opus_decoder_destroy(st: *mut OpusDecoder);
    fn opus_decode(st: *mut OpusDecoder, data: *const c_uchar, len: i32, pcm: *mut i16, frame_size: c_int, decode_fec: c_int) -> c_int;
    fn opus_decode_float(st: *mut OpusDecoder, data: *const c_uchar, len: i32, pcm: *mut f32, frame_size: c_int, decode_fec: c_int) -> c_int;
    fn opus_decoder_ctl(st: *mut OpusDecoder, request: c_int, ...) -> c_int;
    fn opus_pcm_soft_clip(pcm: *mut f32, frame_size: c_int, channels: c_int, softclip_mem: *mut f32);
}
"""


_EXT_BODY_ATTR_RE = re.compile(
    r"#\s*\[\s*(?:verifier\s*::\s*external_body|cfg_attr\s*\([^]]*,\s*verifier\s*::\s*external_body\s*\))\s*\]"
)


def _strip_rust_comments(text: str) -> str:
    """Strip Rust // line and /* ... */ (including nested) block comments, preserving newlines."""
    out: list[str] = []
    i = 0
    n = len(text)
    depth = 0
    while i < n:
        if depth == 0:
            if text.startswith("//", i):
                nl = text.find("\n", i + 2)
                if nl == -1:
                    break
                out.append("\n")
                i = nl + 1
            elif text.startswith("/*", i):
                depth = 1
                out.append("  ")
                i += 2
            else:
                out.append(text[i])
                i += 1
        else:
            if text.startswith("/*", i):
                depth += 1
                out.append("  ")
                i += 2
            elif text.startswith("*/", i):
                depth -= 1
                out.append("  ")
                i += 2
            elif text[i] == "\n":
                out.append("\n")
                i += 1
            else:
                out.append(" ")
                i += 1
    return "".join(out)


def _strip_lean_block_comments(text: str) -> str:
    """Strip Lean /- ... -/ (including nested) block comments, preserving newlines."""
    out: list[str] = []
    i = 0
    n = len(text)
    depth = 0
    while i < n:
        if depth == 0:
            if text.startswith("--", i):
                nl = text.find("\n", i + 2)
                if nl == -1:
                    out.append(text[i:])
                    break
                out.append(text[i : nl + 1])
                i = nl + 1
            elif text.startswith("/-", i):
                depth = 1
                out.append("  ")
                i += 2
            else:
                out.append(text[i])
                i += 1
        else:
            if text.startswith("/-", i):
                depth += 1
                out.append("  ")
                i += 2
            elif text.startswith("-/", i):
                depth -= 1
                out.append("  ")
                i += 2
            elif text[i] == "\n":
                out.append("\n")
                i += 1
            else:
                out.append(" ")
                i += 1
    return "".join(out)


def _is_non_standalone_rust_submod(path: Path) -> bool:
    """Return True if a Rust file references `crate::` or `super::` (not standalone-compilable)."""
    try:
        code = _strip_rust_comments(path.read_text(encoding="utf-8", errors="replace"))
    except OSError:
        return False
    return re.search(r"\b(?:crate|super)\s*::", code) is not None


def _filter_standalone_verus_drivers(files: list[Path]) -> list[Path]:
    """Keep standalone driver files, skipping non-standalone crate::/super:: submodules when drivers exist."""
    if not files:
        return []
    # Also detect sibling submodules declared via `mod <name>;` by another file in the same dir
    included_submods: set[Path] = set()
    mod_decl_re = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;", re.MULTILINE)
    for f in files:
        try:
            code = _strip_rust_comments(f.read_text(encoding="utf-8", errors="replace"))
        except OSError:
            continue
        for m in mod_decl_re.finditer(code):
            sub_path = (f.parent / f"{m.group(1)}.rs").resolve()
            if sub_path != f.resolve():
                included_submods.add(sub_path)

    drivers = [
        f
        for f in files
        if (not _is_non_standalone_rust_submod(f)) and (f.resolve() not in included_submods)
    ]
    if drivers:
        return drivers
    standalone = [f for f in files if not _is_non_standalone_rust_submod(f)]
    return standalone if standalone else files


def _find_q_verus_files(ctx: TestContext, dirs: tuple[Path, ...], pattern: str, label: str) -> list[Path]:
    rx = re.compile(pattern, re.IGNORECASE)
    seen: set[Path] = set()
    found: list[Path] = []
    for d in dirs:
        if not d.is_dir():
            continue
        for p in sorted(d.rglob("*.rs")):
            if p.name == "mod.rs":
                continue
            rp = p.resolve()
            if rp in seen:
                continue
            rel = p.relative_to(ctx.paths.repo_root).as_posix()
            matched = rx.search(rel) is not None
            if not matched:
                try:
                    head = p.read_text(encoding="utf-8", errors="replace")[:4000]
                except OSError:
                    continue
                if "verus!" in head and rx.search(head):
                    matched = True
            if matched:
                seen.add(rp)
                found.append(p)
    ctx.assert_true(
        bool(found),
        f"No Verus proof files found for {label} matching /{pattern}/ under {[str(d) for d in dirs]}",
    )

    # Prefer standalone driver files under proofs/verus/ when available
    verus_dir = (ctx.paths.proofs_dir / "verus").resolve()
    verus_matches = [
        p for p in found if verus_dir.is_dir() and p.resolve().is_relative_to(verus_dir)
    ]
    if verus_matches:
        verus_drivers = _filter_standalone_verus_drivers(verus_matches)
        if verus_drivers:
            return verus_drivers

    return _filter_standalone_verus_drivers(found)


def _verus_compile_targets(ctx: TestContext, targets: list[Path], out_dir: Path, label: str) -> list[Path]:
    """Run `verus --compile -C opt-level=3 -C target-feature=+avx2,+fma,+bmi2` on targets into out_dir."""
    verus = ctx.require_tool("verus")
    outputs: list[Path] = []
    total_verified = 0
    for idx, tgt in enumerate(targets):
        text = tgt.read_text(encoding="utf-8", errors="replace")
        is_bin = "fn main(" in text
        out_path = out_dir / (f"v_{idx}_{tgt.stem}" if is_bin else f"libv_{idx}_{tgt.stem}.rlib")
        cmd = [
            str(verus),
            "--compile",
            "-C",
            "opt-level=3",
            "-C",
            "target-feature=+avx2,+fma,+bmi2",
            "-o",
            str(out_path),
        ]
        if not is_bin:
            cmd.append("--crate-type=lib")
        cmd.append(str(tgt))
        res = ctx.run(cmd, cwd=ctx.paths.repo_root, timeout=max(ctx.timeout, 120.0))
        ctx.assert_rc(res, 0, f"verus --compile failed for {label} target {tgt}")
        m = re.search(
            r"verification results::\s*(\d+)\s+verified,\s*(\d+)\s+errors",
            res.combined_text,
        )
        ctx.assert_true(
            m is not None,
            f"Missing Verus verification summary for {tgt}:\n{res.combined_text}",
        )
        assert m is not None
        ctx.assert_eq(int(m.group(2)), 0, f"Verus reported errors on {tgt}")
        total_verified += int(m.group(1))
        ctx.require_file(out_path, f"verus compiled artifact for {tgt.name}")
        outputs.append(out_path)
    ctx.assert_gt(
        total_verified,
        0,
        f"Verus verified 0 total items across {label} targets: {[t.name for t in targets]}",
    )
    return outputs


def _find_rust_hex_table_files(ctx: TestContext) -> list[Path]:
    celt_dir = ctx.paths.rust_dir / "src" / "celt"
    ctx.assert_true(celt_dir.is_dir(), f"Missing CELT source directory: {celt_dir}")
    table_files: list[Path] = []
    for p in sorted(celt_dir.rglob("*.rs")):
        text = p.read_text(encoding="utf-8", errors="replace")
        if "f32::from_bits(" in text:
            table_files.append(p)
    ctx.assert_true(
        bool(table_files),
        f"No Rust files using f32::from_bits(...) found under {celt_dir}",
    )
    return table_files


def _find_lean_source_files(ctx: TestContext) -> list[Path]:
    lean_dir = ctx.paths.proofs_dir / "lean"
    ctx.assert_true(lean_dir.is_dir(), f"Missing Lean proof directory: {lean_dir}")
    files = [
        p
        for p in sorted(lean_dir.rglob("*.lean"))
        if ".lake" not in p.relative_to(lean_dir).parts
        and p.name != "lakefile.lean"
    ]
    ctx.assert_true(bool(files), f"No .lean proof files found under {lean_dir}")
    return files


def _bits_to_f32(bits: int) -> float:
    return struct.unpack("<f", struct.pack("<I", bits & 0xFFFFFFFF))[0]


# ======================================================================
# F11 — Vec8I32 SIMD TCB & Integer Kernels (Q2 Verus)
# ======================================================================


@register_test(
    "F11_T1_01_simd_i32_tcb_structure_and_size",
    1,
    ("F11",),
    "rust/src/simd_i32.rs defines #[repr(transparent)] Vec8I32 with ONLY the 8 minimal external_body ops",
)
def test_f11_t1_01_simd_i32_tcb_structure_and_size(ctx: TestContext) -> None:
    simd_i32 = ctx.require_file(ctx.paths.rust_dir / "src" / "simd_i32.rs", "rust/src/simd_i32.rs")
    code = _strip_rust_comments(simd_i32.read_text(encoding="utf-8"))
    ctx.assert_true(
        re.search(r"#\s*\[\s*repr\s*\(\s*transparent\s*\)\s*\]", code) is not None,
        "simd_i32.rs must mark Vec8I32 #[repr(transparent)]",
    )
    ctx.assert_contains("Vec8I32", code, "simd_i32.rs must define Vec8I32")

    required_ops = ("zero", "splat", "add", "sub", "mul", "sra", "loadu", "storeu")
    for op in required_ops:
        ctx.assert_true(
            re.search(rf"\bfn\s+{op}\b", code) is not None,
            f"simd_i32.rs missing required Vec8I32 primitive fn {op}",
        )

    ext_bodies = _EXT_BODY_ATTR_RE.findall(code)
    ctx.assert_eq(
        len(ext_bodies),
        8,
        f"simd_i32.rs must have strictly 8 external_body primitives, found {len(ext_bodies)}",
    )
    unsafe_hits = scan_forbidden_patterns([simd_i32], [r"\bunsafe\b"], ignore_comments=True)
    ctx.assert_true(
        1 <= len(unsafe_hits) <= 20,
        f"simd_i32.rs unsafe count ({len(unsafe_hits)}) out of tight TCB bounds [1..20]",
    )


@register_test(
    "F11_T1_02_verus_q2_integer_simd_compile_verify",
    1,
    ("F11",),
    "verus --compile (AVX2+FMA+BMI2) verifies Q2 integer SIMD modules with 0 errors and verified > 0",
)
def test_f11_t1_02_verus_q2_integer_simd_compile_verify(ctx: TestContext) -> None:
    targets = _find_q_verus_files(
        ctx,
        (ctx.paths.proofs_dir / "verus", ctx.paths.rust_dir / "src" / "verified"),
        r"(simd_i32|vec8i32|q2|int_simd|fir|lpc_simd)",
        "F11 Q2 integer SIMD",
    )
    _verus_compile_targets(ctx, targets, ctx.subtmp("q2_build"), "F11 Q2")


@register_test(
    "F11_T1_03_bit_exact_avx2_vs_force_scalar_fixed_point",
    1,
    ("F11",),
    "fixed_point AVX2 vs fixed_point+force-scalar produce 100% bit-exact packets, PCM, and final_range",
)
def test_f11_t1_03_bit_exact_avx2_vs_force_scalar_fixed_point(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_FFI_MINIMAL
        + r"""
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes { h ^= b as u64; h = h.wrapping_mul(0x100000001b3); }
    h
}

fn main() {
    let apps = [OPUS_APPLICATION_VOIP, OPUS_APPLICATION_AUDIO, OPUS_APPLICATION_RESTRICTED_LOWDELAY];
    let mut pkt_acc: Vec<u8> = Vec::new();
    let mut pcm_acc: Vec<u8> = Vec::new();
    let mut rng_acc: Vec<u8> = Vec::new();

    for app in apps {
        let mut err: c_int = 0;
        let enc = unsafe { opus_encoder_create(48000, 2, app, &mut err) };
        let dec = unsafe { opus_decoder_create(48000, 2, &mut err) };
        assert!(err == OPUS_OK && !enc.is_null() && !dec.is_null());
        unsafe { opus_encoder_ctl(enc, OPUS_SET_BITRATE_REQUEST, 48000i32) };

        let mut in_buf = [0i16; 960 * 2];
        let mut out_buf = [0i16; 960 * 2];
        let mut pkt = [0u8; 4000];
        for f in 0..10usize {
            for i in 0..960 {
                let t = (f * 960 + i) as f64 / 48000.0;
                in_buf[2 * i]     = (15000.0 * (2.0 * core::f64::consts::PI * 330.0 * t).sin()) as i16;
                in_buf[2 * i + 1] = (13000.0 * (2.0 * core::f64::consts::PI * 770.0 * t).sin()) as i16;
            }
            let nb = unsafe { opus_encode(enc, in_buf.as_ptr(), 960, pkt.as_mut_ptr(), pkt.len() as i32) };
            assert!(nb > 0);
            pkt_acc.extend_from_slice(&pkt[..nb as usize]);
            let (mut er, mut dr) = (0u32, 0u32);
            unsafe { opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE_REQUEST, &mut er) };
            let ns = unsafe { opus_decode(dec, pkt.as_ptr(), nb, out_buf.as_mut_ptr(), 960, 0) };
            assert_eq!(ns, 960);
            unsafe { opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE_REQUEST, &mut dr) };
            assert_eq!(er, dr);
            rng_acc.extend_from_slice(&er.to_le_bytes());
            for &s in &out_buf { pcm_acc.extend_from_slice(&s.to_le_bytes()); }
        }
        unsafe { opus_encoder_destroy(enc); opus_decoder_destroy(dec); }
    }
    println!("PKT={:016x} PCM={:016x} RNG={:016x}", fnv1a(&pkt_acc), fnv1a(&pcm_acc), fnv1a(&rng_acc));
}
"""
    )
    res_avx = run_external_rust_probe(
        ctx,
        probe_src,
        features=("c-abi", "fixed_point"),
        extra_rustflags="-C target-feature=+avx2,+fma,+bmi2",
        probe_name="f11_fp_avx2",
    )
    ctx.assert_rc(res_avx, 0, "fixed_point AVX2 probe failed")

    res_scl = run_external_rust_probe(
        ctx,
        probe_src,
        features=("c-abi", "fixed_point", "force-scalar"),
        probe_name="f11_fp_scalar",
    )
    ctx.assert_rc(res_scl, 0, "fixed_point force-scalar probe failed")
    ctx.assert_eq(
        res_avx.stdout_text.strip(),
        res_scl.stdout_text.strip(),
        "fixed_point AVX2 vs force-scalar MUST be 100% bit-exact",
    )


@register_test(
    "F11_T1_04_avx2_integer_instructions_in_disassembly",
    1,
    ("F11",),
    "objdump -d on compiled Q2 integer SIMD artifact shows AVX2 integer vector instructions",
)
def test_f11_t1_04_avx2_integer_instructions_in_disassembly(ctx: TestContext) -> None:
    objdump = ctx.require_tool("objdump")
    targets = _find_q_verus_files(
        ctx,
        (ctx.paths.proofs_dir / "verus", ctx.paths.rust_dir / "src" / "verified"),
        r"(simd_i32|vec8i32|q2|int_simd|fir|lpc_simd)",
        "F11 Q2 integer SIMD disasm",
    )
    artifacts = _verus_compile_targets(ctx, targets, ctx.subtmp("q2_disasm"), "F11 Q2 disasm")
    total_avx2 = 0
    for art in artifacts:
        res = ctx.run([str(objdump), "-d", "-r", "-C", str(art)])
        ctx.assert_rc(res, 0, f"objdump -d failed on {art}")
        stats = analyze_objdump_disasm(res.stdout_text)
        total_avx2 += stats["avx2_int_ops"]
    ctx.assert_gt(
        total_avx2,
        0,
        "Expected AVX2 integer vector instructions (vpaddd/vpmulld/vpsrad/vmovdqu) in Q2 disassembly",
    )


@register_test(
    "F11_T1_05_zero_panic_bounds_check_q2_loops",
    1,
    ("F11",),
    "objdump -d on Q2 verified integer SIMD kernels shows 0 panic_bounds_check references",
)
def test_f11_t1_05_zero_panic_bounds_check_q2_loops(ctx: TestContext) -> None:
    objdump = ctx.require_tool("objdump")
    targets = _find_q_verus_files(
        ctx,
        (ctx.paths.proofs_dir / "verus", ctx.paths.rust_dir / "src" / "verified"),
        r"(simd_i32|vec8i32|q2|int_simd|fir|lpc_simd)",
        "F11 Q2 bounds-check disasm",
    )
    artifacts = _verus_compile_targets(ctx, targets, ctx.subtmp("q2_bounds"), "F11 Q2 bounds")
    for art in artifacts:
        res = ctx.run([str(objdump), "-d", "-r", "-C", str(art)])
        ctx.assert_rc(res, 0, f"objdump -d failed on {art}")
        stats = analyze_objdump_disasm(res.stdout_text)
        ctx.assert_gt(stats["instruction_count"], 0, f"Empty disassembly for {art}")
        ctx.assert_eq(
            stats["panic_bounds_checks"],
            0,
            f"Found panic_bounds_check in Q2 artifact {art}: {stats['panic_bounds_lines'][:5]}",
        )


@register_test(
    "F11_T2_01_unaligned_and_tail_lengths_non_multiple_of_8",
    2,
    ("F11",),
    "Non-multiple-of-8 frame sizes (20, 30, 60 samples) match bit-exact between AVX2 and force-scalar",
)
def test_f11_t2_01_unaligned_and_tail_lengths_non_multiple_of_8(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_FFI_MINIMAL
        + r"""
fn main() {
    // 2.5ms at 8kHz=20, 12kHz=30, 24kHz=60 (none divisible by 8)
    let configs = [(8000, 20), (12000, 30), (24000, 60), (48000, 120)];
    let mut h: u64 = 0xcbf29ce484222325;
    for (fs, fsz) in configs {
        let mut err: c_int = 0;
        let enc = unsafe { opus_encoder_create(fs, 1, OPUS_APPLICATION_RESTRICTED_LOWDELAY, &mut err) };
        let dec = unsafe { opus_decoder_create(fs, 1, &mut err) };
        assert!(err == OPUS_OK && !enc.is_null() && !dec.is_null());
        let mut inp = vec![0i16; fsz];
        let mut out = vec![0i16; fsz];
        let mut pkt = [0u8; 4000];
        for f in 0..8usize {
            for i in 0..fsz { inp[i] = ((f * fsz + i) as i32 * 97 % 20000 - 10000) as i16; }
            let nb = unsafe { opus_encode(enc, inp.as_ptr(), fsz as c_int, pkt.as_mut_ptr(), pkt.len() as i32) };
            assert!(nb > 0);
            let ns = unsafe { opus_decode(dec, pkt.as_ptr(), nb, out.as_mut_ptr(), fsz as c_int, 0) };
            assert_eq!(ns, fsz as c_int);
            for &b in &pkt[..nb as usize] { h ^= b as u64; h = h.wrapping_mul(0x100000001b3); }
            for &s in &out { for b in s.to_le_bytes() { h ^= b as u64; h = h.wrapping_mul(0x100000001b3); } }
        }
        unsafe { opus_encoder_destroy(enc); opus_decoder_destroy(dec); }
    }
    println!("TAIL_HASH={:016x}", h);
}
"""
    )
    r1 = run_external_rust_probe(
        ctx, probe_src, features=("c-abi", "fixed_point"),
        extra_rustflags="-C target-feature=+avx2,+fma,+bmi2", probe_name="f11_tail_avx2"
    )
    ctx.assert_rc(r1, 0, "AVX2 tail-length probe failed")
    r2 = run_external_rust_probe(
        ctx, probe_src, features=("c-abi", "fixed_point", "force-scalar"), probe_name="f11_tail_scl"
    )
    ctx.assert_rc(r2, 0, "Scalar tail-length probe failed")
    ctx.assert_eq(r1.stdout_text.strip(), r2.stdout_text.strip(), "Non-multiple-of-8 AVX2 vs scalar diverged")


@register_test(
    "F11_T2_02_i32_saturation_extremes_int_min_max",
    2,
    ("F11",),
    "Full-scale i16::MIN/i16::MAX square waves and impulses match bit-exact between AVX2 and force-scalar",
)
def test_f11_t2_02_i32_saturation_extremes_int_min_max(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_FFI_MINIMAL
        + r"""
fn main() {
    let mut err: c_int = 0;
    let enc = unsafe { opus_encoder_create(48000, 1, OPUS_APPLICATION_AUDIO, &mut err) };
    let dec = unsafe { opus_decoder_create(48000, 1, &mut err) };
    assert!(err == OPUS_OK && !enc.is_null() && !dec.is_null());
    let mut inp = [0i16; 960];
    let mut out = [0i16; 960];
    let mut pkt = [0u8; 4000];
    let mut h: u64 = 0xcbf29ce484222325;
    for f in 0..6usize {
        for i in 0..960 {
            inp[i] = match f % 3 {
                0 => if (i / 16) % 2 == 0 { i16::MAX } else { i16::MIN },
                1 => if i % 2 == 0 { i16::MIN } else { i16::MAX },
                _ => i16::MIN,
            };
        }
        let nb = unsafe { opus_encode(enc, inp.as_ptr(), 960, pkt.as_mut_ptr(), pkt.len() as i32) };
        assert!(nb > 0);
        assert_eq!(unsafe { opus_decode(dec, pkt.as_ptr(), nb, out.as_mut_ptr(), 960, 0) }, 960);
        for &s in &out { for b in s.to_le_bytes() { h ^= b as u64; h = h.wrapping_mul(0x100000001b3); } }
    }
    unsafe { opus_encoder_destroy(enc); opus_decoder_destroy(dec); }
    println!("SAT_HASH={:016x}", h);
}
"""
    )
    r1 = run_external_rust_probe(
        ctx, probe_src, features=("c-abi", "fixed_point"),
        extra_rustflags="-C target-feature=+avx2,+fma,+bmi2", probe_name="f11_sat_avx2"
    )
    ctx.assert_rc(r1, 0, "AVX2 saturation extremes probe failed")
    r2 = run_external_rust_probe(
        ctx, probe_src, features=("c-abi", "fixed_point", "force-scalar"), probe_name="f11_sat_scl"
    )
    ctx.assert_rc(r2, 0, "Scalar saturation extremes probe failed")
    ctx.assert_eq(r1.stdout_text.strip(), r2.stdout_text.strip(), "Saturation extremes AVX2 vs scalar diverged")


@register_test(
    "F11_T2_03_zero_length_and_minimal_frames",
    2,
    ("F11",),
    "Minimal 2.5ms frames (20@8k, 120@48k) and silence buffers match bit-exact between AVX2 and force-scalar",
)
def test_f11_t2_03_zero_length_and_minimal_frames(ctx: TestContext) -> None:
    probe_src = (
        "use opus_rs as _;\n"
        + _RUST_FFI_MINIMAL
        + r"""
fn main() {
    let mut h: u64 = 0xcbf29ce484222325;
    for (fs, fsz) in [(8000, 20), (48000, 120)] {
        let mut err: c_int = 0;
        let enc = unsafe { opus_encoder_create(fs, 1, OPUS_APPLICATION_RESTRICTED_LOWDELAY, &mut err) };
        let dec = unsafe { opus_decoder_create(fs, 1, &mut err) };
        assert!(err == OPUS_OK && !enc.is_null() && !dec.is_null());
        let zeros = vec![0i16; fsz];
        let mut out = vec![0i16; fsz];
        let mut pkt = [0u8; 4000];
        for _ in 0..4 {
            let nb = unsafe { opus_encode(enc, zeros.as_ptr(), fsz as c_int, pkt.as_mut_ptr(), pkt.len() as i32) };
            assert!(nb > 0);
            assert_eq!(unsafe { opus_decode(dec, pkt.as_ptr(), nb, out.as_mut_ptr(), fsz as c_int, 0) }, fsz as c_int);
            for &s in &out { for b in s.to_le_bytes() { h ^= b as u64; h = h.wrapping_mul(0x100000001b3); } }
        }
        unsafe { opus_encoder_destroy(enc); opus_decoder_destroy(dec); }
    }
    println!("ZERO_MIN_HASH={:016x}", h);
}
"""
    )
    r1 = run_external_rust_probe(
        ctx, probe_src, features=("c-abi", "fixed_point"),
        extra_rustflags="-C target-feature=+avx2,+fma,+bmi2", probe_name="f11_zmin_avx2"
    )
    ctx.assert_rc(r1, 0, "AVX2 minimal/silence probe failed")
    r2 = run_external_rust_probe(
        ctx, probe_src, features=("c-abi", "fixed_point", "force-scalar"), probe_name="f11_zmin_scl"
    )
    ctx.assert_rc(r2, 0, "Scalar minimal/silence probe failed")
    ctx.assert_eq(r1.stdout_text.strip(), r2.stdout_text.strip(), "Minimal/silence AVX2 vs scalar diverged")


@register_test(
    "F11_T2_04_negative_audit_extra_external_body_detected",
    2,
    ("F11",),
    "Injecting an unauthorized #[verifier::external_body] causes scripts/audit_option_r1.sh to fail",
)
def test_f11_t2_04_negative_audit_extra_external_body_detected(ctx: TestContext) -> None:
    res = run_audit_on_mutated_copy(
        ctx,
        "rust/src/simd_i32.rs",
        lambda src: src + "\n#[verifier::external_body]\npub fn unauthorized_extra_tcb_op() {}\n",
        copy_name="f11_mut_extbody",
    )
    ctx.assert_rc_nonzero(
        res,
        "audit_option_r1.sh MUST fail when an unauthorized external_body is injected into simd_i32.rs",
    )


@register_test(
    "F11_T2_05_verus_rejects_broken_simd_postcondition",
    2,
    ("F11",),
    "Mutating a Q2 verified SIMD ensures clause in a temp copy causes Verus to fail (non-vacuous proof)",
)
def test_f11_t2_05_verus_rejects_broken_simd_postcondition(ctx: TestContext) -> None:
    verus = ctx.require_tool("verus")
    targets = _find_q_verus_files(
        ctx,
        (ctx.paths.proofs_dir / "verus", ctx.paths.rust_dir / "src" / "verified"),
        r"(simd_i32|vec8i32|q2|int_simd|fir|lpc_simd)",
        "F11 Q2 mutation",
    )
    chosen = None
    for t in targets:
        if "ensures" in t.read_text(encoding="utf-8", errors="replace"):
            chosen = t
            break
    ctx.assert_true(chosen is not None, "No Q2 Verus module containing `ensures` found")
    assert chosen is not None

    rel = chosen.relative_to(ctx.paths.repo_root).as_posix()
    mut_root = stage_mutated_repo_copy(
        ctx,
        rel,
        lambda s: re.sub(r"\bensures\b", "ensures\n        false,", s, count=1),
        copy_name="f11_mut_verus",
    )
    mut_file = mut_root / rel
    text = mut_file.read_text(encoding="utf-8")
    cmd = [str(verus)]
    if "fn main(" not in text:
        cmd.append("--crate-type=lib")
    cmd.append(str(mut_file))
    res = ctx.run(cmd, cwd=mut_root)
    ctx.assert_rc_nonzero(res, "Verus MUST reject mutated Q2 postcondition")


# ======================================================================
# F12 — Vec8F32 SIMD TCB & FP Kernels (Q3 Verus)
# ======================================================================


@register_test(
    "F12_T1_01_simd_f32_tcb_structure_and_explicit_fma",
    1,
    ("F12",),
    "rust/src/simd_f32.rs defines #[repr(transparent)] Vec8F32 with 9-10 minimal explicit-FMA external_body ops",
)
def test_f12_t1_01_simd_f32_tcb_structure_and_explicit_fma(ctx: TestContext) -> None:
    simd_f32 = ctx.require_file(ctx.paths.rust_dir / "src" / "simd_f32.rs", "rust/src/simd_f32.rs")
    code = _strip_rust_comments(simd_f32.read_text(encoding="utf-8"))
    ctx.assert_true(
        re.search(r"#\s*\[\s*repr\s*\(\s*transparent\s*\)\s*\]", code) is not None,
        "simd_f32.rs must mark Vec8F32 #[repr(transparent)]",
    )
    ctx.assert_contains("Vec8F32", code, "simd_f32.rs must define Vec8F32")

    required_ops = ("splat", "add", "sub", "mul", "neg", "fmadd", "fmsub", "fnmadd", "loadu", "storeu")
    present = [op for op in required_ops if re.search(rf"\bfn\s+{op}\b", code)]
    ctx.assert_ge(
        len(present),
        9,
        f"simd_f32.rs must define >=9 minimal Vec8F32 primitives, found only {present}",
    )
    for fma_intr in ("_mm256_fmadd_ps", "_mm256_fmsub_ps", "_mm256_fnmadd_ps"):
        ctx.assert_contains(fma_intr, code, f"simd_f32.rs must use explicit FMA intrinsic {fma_intr}")

    ext_bodies = _EXT_BODY_ATTR_RE.findall(code)
    ctx.assert_true(
        9 <= len(ext_bodies) <= 10,
        f"simd_f32.rs must have 9-10 external_body primitives, found {len(ext_bodies)}",
    )


@register_test(
    "F12_T1_02_verus_q3_fp_memory_safety_compile",
    1,
    ("F12",),
    "verus --compile (AVX2+FMA+BMI2) verifies Q3 FP memory/bounds safety kernels with 0 errors",
)
def test_f12_t1_02_verus_q3_fp_memory_safety_compile(ctx: TestContext) -> None:
    targets = _find_q_verus_files(
        ctx,
        (ctx.paths.rust_dir / "src" / "verified_fp", ctx.paths.proofs_dir / "verus"),
        r"(verified_fp|simd_f32|vec8f32|q3|fft|mdct|ola|fp_)",
        "F12 Q3 FP memory safety",
    )
    _verus_compile_targets(ctx, targets, ctx.subtmp("q3_build"), "F12 Q3")


@register_test(
    "F12_T1_03_fma_instructions_verified_via_objdump",
    1,
    ("F12",),
    "objdump -d on Q3 AVX2+FMA compiled kernels verifies vfmadd*ps/vfmsub*ps/vfnmadd*ps and 0 panic_bounds_check",
)
def test_f12_t1_03_fma_instructions_verified_via_objdump(ctx: TestContext) -> None:
    objdump = ctx.require_tool("objdump")
    targets = _find_q_verus_files(
        ctx,
        (ctx.paths.rust_dir / "src" / "verified_fp", ctx.paths.proofs_dir / "verus"),
        r"(verified_fp|simd_f32|vec8f32|q3|fft|mdct|ola|fp_)",
        "F12 Q3 FMA disasm",
    )
    artifacts = _verus_compile_targets(ctx, targets, ctx.subtmp("q3_disasm"), "F12 Q3 disasm")
    total_fma = 0
    for art in artifacts:
        res = ctx.run([str(objdump), "-d", "-r", "-C", str(art)])
        ctx.assert_rc(res, 0, f"objdump -d failed on {art}")
        stats = analyze_objdump_disasm(res.stdout_text)
        ctx.assert_eq(
            stats["panic_bounds_checks"],
            0,
            f"Found panic_bounds_check in Q3 FP artifact {art}: {stats['panic_bounds_lines'][:5]}",
        )
        total_fma += stats["fma_ops"]
    ctx.assert_gt(total_fma, 0, "Expected explicit AVX2+FMA vfmadd*ps/vfmsub*ps/vfnmadd*ps instructions in Q3")


@register_test(
    "F12_T1_04_avx2_fma_vs_force_scalar_perceptual_parity",
    1,
    ("F12",),
    "40-frame 48kHz stereo AVX2+FMA vs force-scalar passes opus_compare with Q >= 95.0% and identical final_range",
)
def test_f12_t1_04_avx2_fma_vs_force_scalar_perceptual_parity(ctx: TestContext) -> None:
    out_avx = ctx.tmp_dir / "avx2.pcm"
    out_scl = ctx.tmp_dir / "scalar.pcm"
    bit_file = ctx.tmp_dir / "shared.bit"

    probe_template = (
        "use opus_rs as _;\n"
        + _RUST_FFI_MINIMAL
        + r"""
use std::fs;
fn main() {
    let mode = std::env::args().nth(1).unwrap();
    let out_path = std::env::args().nth(2).unwrap();
    let bit_path = std::env::args().nth(3).unwrap();

    let mut err: c_int = 0;
    let enc = unsafe { opus_encoder_create(48000, 2, OPUS_APPLICATION_AUDIO, &mut err) };
    let dec = unsafe { opus_decoder_create(48000, 2, &mut err) };
    assert!(err == OPUS_OK && !enc.is_null() && !dec.is_null());
    unsafe { opus_encoder_ctl(enc, OPUS_SET_BITRATE_REQUEST, 128000i32) };

    let mut pcm_bytes: Vec<u8> = Vec::new();
    let mut bit_bytes: Vec<u8> = Vec::new();
    let mut inp = [0.0f32; 960 * 2];
    let mut out = [0i16; 960 * 2];
    let mut pkt = [0u8; 4000];

    if mode == "enc_dec" {
        for f in 0..40usize {
            for i in 0..960 {
                let t = (f * 960 + i) as f64 / 48000.0;
                let imp = if f == 15 && i == 400 { 0.4 } else { 0.0 };
                inp[2 * i] = (0.3 * (2.0 * core::f64::consts::PI * 440.0 * t).sin()
                            + 0.2 * (2.0 * core::f64::consts::PI * 1320.0 * t).sin() + imp) as f32;
                inp[2 * i + 1] = (0.3 * (2.0 * core::f64::consts::PI * 660.0 * t).sin()
                                + 0.2 * (2.0 * core::f64::consts::PI * 1980.0 * t).sin() - imp) as f32;
            }
            let nb = unsafe { opus_encode_float(enc, inp.as_ptr(), 960, pkt.as_mut_ptr(), pkt.len() as i32) };
            assert!(nb > 0);
            let mut er = 0u32;
            unsafe { opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE_REQUEST, &mut er) };
            bit_bytes.extend_from_slice(&(nb as u32).to_be_bytes());
            bit_bytes.extend_from_slice(&er.to_be_bytes());
            bit_bytes.extend_from_slice(&pkt[..nb as usize]);

            assert_eq!(unsafe { opus_decode(dec, pkt.as_ptr(), nb, out.as_mut_ptr(), 960, 0) }, 960);
            for &s in &out { pcm_bytes.extend_from_slice(&s.to_le_bytes()); }
        }
        fs::write(&bit_path, &bit_bytes).unwrap();
    } else {
        let data = fs::read(&bit_path).unwrap();
        let mut pos = 0usize;
        while pos < data.len() {
            let nb = u32::from_be_bytes(data[pos..pos+4].try_into().unwrap()) as usize;
            let er = u32::from_be_bytes(data[pos+4..pos+8].try_into().unwrap());
            pos += 8;
            let p = &data[pos..pos+nb];
            pos += nb;
            assert_eq!(unsafe { opus_decode(dec, p.as_ptr(), nb as i32, out.as_mut_ptr(), 960, 0) }, 960);
            let mut dr = 0u32;
            unsafe { opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE_REQUEST, &mut dr) };
            assert_eq!(dr, er, "final_range mismatch decoding same bitstream on scalar vs AVX2");
            for &s in &out { pcm_bytes.extend_from_slice(&s.to_le_bytes()); }
        }
    }
    fs::write(&out_path, &pcm_bytes).unwrap();
    unsafe { opus_encoder_destroy(enc); opus_decoder_destroy(dec); }
    println!("PARITY_STEP_OK");
}
"""
    )
    # Build AVX2+FMA binary and run enc_dec
    r_avx = run_external_rust_probe(
        ctx,
        probe_template.replace(
            'let mode = std::env::args().nth(1).unwrap();',
            'let mode = "enc_dec".to_string();',
        )
        .replace(
            'let out_path = std::env::args().nth(2).unwrap();',
            f'let out_path = {json.dumps(str(out_avx))}.to_string();',
        )
        .replace(
            'let bit_path = std::env::args().nth(3).unwrap();',
            f'let bit_path = {json.dumps(str(bit_file))}.to_string();',
        ),
        features=("c-abi",),
        extra_rustflags="-C target-feature=+avx2,+fma,+bmi2",
        probe_name="f12_parity_avx2",
    )
    ctx.assert_rc(r_avx, 0, "AVX2+FMA parity enc_dec probe failed")

    # Build force-scalar binary and decode the exact same bitstream
    r_scl = run_external_rust_probe(
        ctx,
        probe_template.replace(
            'let mode = std::env::args().nth(1).unwrap();',
            'let mode = "dec_only".to_string();',
        )
        .replace(
            'let out_path = std::env::args().nth(2).unwrap();',
            f'let out_path = {json.dumps(str(out_scl))}.to_string();',
        )
        .replace(
            'let bit_path = std::env::args().nth(3).unwrap();',
            f'let bit_path = {json.dumps(str(bit_file))}.to_string();',
        ),
        features=("c-abi", "force-scalar"),
        probe_name="f12_parity_scalar",
    )
    ctx.assert_rc(r_scl, 0, "force-scalar parity decode probe failed")

    run_opus_compare(ctx, out_scl, out_avx, stereo=True, rate=48000, min_q=95.0)


@register_test(
    "F12_T1_05_no_fast_math_intrinsics_in_source",
    1,
    ("F12",),
    "Zero fast-math intrinsics or illegal #[inline(always)] + #[target_feature] combos in rust/src and crates/",
)
def test_f12_t1_05_no_fast_math_intrinsics_in_source(ctx: TestContext) -> None:
    rust_src = ctx.paths.rust_dir / "src"
    crates_dir = ctx.paths.crates_dir
    ctx.assert_true(rust_src.is_dir(), f"Missing {rust_src}")
    ctx.assert_true(crates_dir.is_dir(), f"Missing {crates_dir}")

    fm_hits = scan_forbidden_patterns(
        [rust_src, crates_dir],
        [r"\bfadd_fast\b", r"\bfmul_fast\b", r"\bfsub_fast\b", r"\bfdiv_fast\b", r"\bfrem_fast\b", r"\bfast_math\b"],
        extensions=(".rs",),
        ignore_comments=True,
    )
    ctx.assert_eq(fm_hits, [], f"Forbidden fast-math intrinsics found: {fm_hits[:5]}")

    # Check illegal adjacent #[inline(always)] + #[target_feature(...)] combo (rustc 1.100+ error)
    bad_combo_re = re.compile(
        r"(#\[\s*inline\s*\(\s*always\s*\)\s*\]\s*#\[\s*target_feature\b"
        r"|#\[\s*target_feature[^\]]*\]\s*#\[\s*inline\s*\(\s*always\s*\)\s*\])",
        re.MULTILINE,
    )
    for root_dir in (rust_src, crates_dir):
        for p in sorted(root_dir.rglob("*.rs")):
            txt = p.read_text(encoding="utf-8", errors="replace")
            ctx.assert_true(
                bad_combo_re.search(txt) is None,
                f"Illegal #[inline(always)] + #[target_feature] combo in {p}",
            )


@register_test(
    "F12_T2_01_subnormal_float_inputs_no_ftz_daz",
    2,
    ("F12",),
    "Subnormal float inputs (1.4e-45, +-1e-40) stay finite and preserve MXCSR == 0x1f80 (FTZ=0, DAZ=0)",
)
def test_f12_t2_01_subnormal_float_inputs_no_ftz_daz(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <xmmintrin.h>
#include "opus.h"

int main(void) {
    unsigned int mx0 = _mm_getcsr() & 0x9fc0u;
    if (mx0 != 0x1f80u) {
        fprintf(stderr, "Initial MXCSR & 0x9fc0 = 0x%04x, expected 0x1f80\n", mx0);
        return 1;
    }
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, 1, OPUS_APPLICATION_AUDIO, &err);
    if (!enc || err != OPUS_OK) return 2;

    float pcm[960];
    uint32_t min_sub_bits = 1u;
    float min_sub = 0.0f;
    memcpy(&min_sub, &min_sub_bits, 4);
    for (int i = 0; i < 960; i++) {
        pcm[i] = (i % 3 == 0) ? min_sub : ((i % 3 == 1) ? 1e-40f : -1e-40f);
    }
    float mem[1] = {0.0f};
    opus_pcm_soft_clip(pcm, 960, 1, mem);
    for (int i = 0; i < 960; i++) if (!isfinite(pcm[i])) return 3;

    unsigned char pkt[4000];
    int nb = opus_encode_float(enc, pcm, 960, pkt, sizeof(pkt));
    opus_encoder_destroy(enc);
    if (nb <= 0) return 4;

    unsigned int mx1 = _mm_getcsr() & 0x9fc0u;
    if (mx1 != 0x1f80u) {
        fprintf(stderr, "Post-encode MXCSR & 0x9fc0 = 0x%04x, expected 0x1f80\n", mx1);
        return 5;
    }
    printf("SUBNORMAL_MXCSR_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f12_subnormal_mxcsr")
    ctx.assert_rc(res, 0, "Subnormal float + MXCSR preservation failed")


@register_test(
    "F12_T2_02_extreme_amplitude_float_inputs",
    2,
    ("F12",),
    "Extreme [-2, +2] and [-100, +100] float inputs clip strictly within [-1, +1] and encode cleanly",
)
def test_f12_t2_02_extreme_amplitude_float_inputs(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, 1, OPUS_APPLICATION_AUDIO, &err);
    if (!enc || err != OPUS_OK) return 1;

    float amps[2] = {2.0f, 100.0f};
    float pcm[960];
    unsigned char pkt[4000];
    for (int a = 0; a < 2; a++) {
        for (int i = 0; i < 960; i++) {
            pcm[i] = amps[a] * sinf(2.0f * 3.14159265f * 440.0f * i / 48000.0f);
        }
        int nb = opus_encode_float(enc, pcm, 960, pkt, sizeof(pkt));
        if (nb <= 0 && nb != OPUS_BAD_ARG) return 2;

        float mem[1] = {0.0f};
        opus_pcm_soft_clip(pcm, 960, 1, mem);
        for (int i = 0; i < 960; i++) {
            if (!isfinite(pcm[i]) || pcm[i] < -1.0f || pcm[i] > 1.0f) {
                fprintf(stderr, "soft_clip out of [-1,1]: %f\n", pcm[i]);
                return 3;
            }
        }
    }
    opus_encoder_destroy(enc);
    printf("EXTREME_AMP_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f12_extreme_amp")
    ctx.assert_rc(res, 0, "Extreme amplitude float test failed")


@register_test(
    "F12_T2_03_nan_and_inf_float_resilience",
    2,
    ("F12",),
    "NaN, +Inf, and -Inf float samples into opus_encode_float and opus_pcm_soft_clip never crash/panic",
)
def test_f12_t2_03_nan_and_inf_float_resilience(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, 1, OPUS_APPLICATION_AUDIO, &err);
    if (!enc || err != OPUS_OK) return 1;
    float pcm[960];
    unsigned char pkt[4000];
    float specials[3] = { NAN, INFINITY, -INFINITY };
    for (int s = 0; s < 3; s++) {
        for (int i = 0; i < 960; i++) pcm[i] = (i % 10 == 0) ? specials[s] : 0.1f;
        opus_int32 nb = opus_encode_float(enc, pcm, 960, pkt, sizeof(pkt));
        if (nb > (opus_int32)sizeof(pkt)) return 2;
        float mem[1] = {0.0f};
        opus_pcm_soft_clip(pcm, 960, 1, mem);
    }
    opus_encoder_destroy(enc);
    printf("NAN_INF_RESILIENT_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f12_nan_inf")
    ctx.assert_rc(res, 0, "NaN/Inf float resilience test crashed or failed")


@register_test(
    "F12_T2_04_non_multiple_of_8_fp_kernel_lengths",
    2,
    ("F12",),
    "Q3 FP paths across {2.5, 5, 10, 20}ms x all 5 rates (incl. 20-sample 8kHz/2.5ms) produce finite PCM",
)
def test_f12_t2_04_non_multiple_of_8_fp_kernel_lengths(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include "opus.h"

int main(void) {
    const int rates[5] = {8000, 12000, 16000, 24000, 48000};
    const int ms_x2[4] = {5, 10, 20, 40}; /* 2.5, 5, 10, 20 ms */
    float in[960], out[960];
    unsigned char pkt[4000];

    for (int ri = 0; ri < 5; ri++) {
        for (int mi = 0; mi < 4; mi++) {
            int fs = rates[ri];
            int fsz = (fs * ms_x2[mi]) / 2000;
            int err = 0;
            OpusEncoder *enc = opus_encoder_create(fs, 1, OPUS_APPLICATION_RESTRICTED_LOWDELAY, &err);
            OpusDecoder *dec = opus_decoder_create(fs, 1, &err);
            if (!enc || !dec || err != OPUS_OK) return 1;
            for (int f = 0; f < 5; f++) {
                for (int i = 0; i < fsz; i++)
                    in[i] = (float)(0.4 * sin(2.0 * 3.141592653589793 * 400.0 * (f * fsz + i) / fs));
                int nb = opus_encode_float(enc, in, fsz, pkt, sizeof(pkt));
                if (nb <= 0) return 2;
                if (opus_decode_float(dec, pkt, nb, out, fsz, 0) != fsz) return 3;
                for (int i = 0; i < fsz; i++) if (!isfinite(out[i])) return 4;
            }
            opus_encoder_destroy(enc);
            opus_decoder_destroy(dec);
        }
    }
    printf("FP_NON_MULT8_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f12_fp_non_mult8")
    ctx.assert_rc(res, 0, "FP non-multiple-of-8 frame lengths test failed")


@register_test(
    "F12_T2_05_verus_catches_oob_loadu_in_fp_kernel",
    2,
    ("F12",),
    "Mutating a Q3 verified_fp loadu offset to read OOB causes Verus to fail precondition check",
)
def test_f12_t2_05_verus_catches_oob_loadu_in_fp_kernel(ctx: TestContext) -> None:
    verus = ctx.require_tool("verus")
    targets = _find_q_verus_files(
        ctx,
        (ctx.paths.rust_dir / "src" / "verified_fp", ctx.paths.proofs_dir / "verus"),
        r"(verified_fp|simd_f32|vec8f32|q3|fft|mdct|ola|fp_)",
        "F12 Q3 OOB mutation",
    )
    chosen = None
    for t in targets:
        if "loadu(" in t.read_text(encoding="utf-8", errors="replace"):
            chosen = t
            break
    ctx.assert_true(chosen is not None, "No Q3 Verus module invoking loadu(...) found")
    assert chosen is not None

    rel = chosen.relative_to(ctx.paths.repo_root).as_posix()

    def _inject_oob(src: str) -> str:
        # Mutate the first `loadu(slice, off)` -> `loadu(slice, off + 1024)` to violate `off + 8 <= slice@.len()`.
        mutated, count = re.subn(
            r"loadu\s*\(\s*([^,]+),\s*([^)]+)\)",
            r"loadu(\1, (\2) + 1024)",
            src,
            count=1,
        )
        if count == 0:
            return src
        return mutated

    mut_root = stage_mutated_repo_copy(ctx, rel, _inject_oob, copy_name="f12_mut_oob")
    mut_file = mut_root / rel
    text = mut_file.read_text(encoding="utf-8")
    cmd = [str(verus)]
    if "fn main(" not in text:
        cmd.append("--crate-type=lib")
    cmd.append(str(mut_file))
    res = ctx.run(cmd, cwd=mut_root)
    ctx.assert_rc_nonzero(res, "Verus MUST reject OOB loadu(+1024) in Q3 FP kernel")


# ======================================================================
# F13 — Hex Constant Tables (f32::from_bits)
# ======================================================================


@register_test(
    "F13_T1_01_hex_from_bits_tables_present",
    1,
    ("F13",),
    "Q3 CELT FFT/MDCT twiddle and Princen-Bradley window tables use f32::from_bits(0x...) hex literals",
)
def test_f13_t1_01_hex_from_bits_tables_present(ctx: TestContext) -> None:
    files = _find_rust_hex_table_files(ctx)
    total = 0
    names_joined = " ".join(p.name.lower() for p in files)
    for p in files:
        consts = extract_rust_hex_constants(p.read_text(encoding="utf-8"))
        total += len(consts)
    ctx.assert_ge(
        total,
        120,
        f"Expected >=120 f32::from_bits(0x...) constants across Q3 CELT tables, found {total}",
    )
    ctx.assert_true(
        any(k in names_joined for k in ("window", "twiddle", "mdct", "fft")),
        f"Expected window/twiddle/mdct/fft table files, found {[p.name for p in files]}",
    )


@register_test(
    "F13_T1_02_rust_lean_hex_table_bit_identity",
    1,
    ("F13",),
    "Every Rust Q3 f32::from_bits(0x...) hex constant matches bit-for-bit against proofs/lean/ constants",
)
def test_f13_t1_02_rust_lean_hex_table_bit_identity(ctx: TestContext) -> None:
    rust_files = _find_rust_hex_table_files(ctx)
    lean_files = _find_lean_source_files(ctx)

    rust_consts: list[int] = []
    for p in rust_files:
        rust_consts.extend(extract_rust_hex_constants(p.read_text(encoding="utf-8")))
    lean_consts: list[int] = []
    for p in lean_files:
        lean_consts.extend(extract_lean_hex_constants(p.read_text(encoding="utf-8")))

    ctx.assert_gt(len(rust_consts), 0, "No Rust hex constants extracted")
    ctx.assert_gt(len(lean_consts), 0, "No Lean hex constants extracted")

    lean_set = set(lean_consts)
    missing = [f"0x{c:08x}" for c in rust_consts if c not in lean_set]
    ctx.assert_eq(
        missing,
        [],
        f"Rust->Lean hex constant drift: {len(missing)} constants missing from proofs/lean/: {missing[:10]}",
    )


@register_test(
    "F13_T1_03_window_symmetry_and_princen_bradley_identity",
    1,
    ("F13",),
    "120-sample Princen-Bradley hex window satisfies |w[i]^2 + w[119-i]^2 - 1.0| < 1e-6 and w in (0, 1)",
)
def test_f13_t1_03_window_symmetry_and_princen_bradley_identity(ctx: TestContext) -> None:
    files = _find_rust_hex_table_files(ctx)
    win_file = None
    for p in files:
        if "window" in p.name.lower() or "WINDOW" in p.read_text(encoding="utf-8", errors="replace"):
            win_file = p
            break
    ctx.assert_true(win_file is not None, "No Rust hex window table file found under rust/src/celt/")
    assert win_file is not None

    text = win_file.read_text(encoding="utf-8")
    # Locate a 120-element const array containing f32::from_bits
    arr_matches = re.findall(r"\[([^\[\]]*f32::from_bits[^\[\]]*)\]", text, re.DOTALL)
    win_consts: list[int] | None = None
    for body in arr_matches:
        cs = extract_rust_hex_constants(body)
        if len(cs) == 120:
            win_consts = cs
            break
    if win_consts is None:
        all_cs = extract_rust_hex_constants(text)
        if len(all_cs) >= 120:
            win_consts = all_cs[:120]
    ctx.assert_true(
        win_consts is not None and len(win_consts) == 120,
        f"Could not find 120-entry Princen-Bradley window hex array in {win_file}",
    )
    assert win_consts is not None
    w = [_bits_to_f32(b) for b in win_consts]
    for i in range(120):
        ctx.assert_true(math.isfinite(w[i]) and 0.0 < w[i] < 1.0, f"w[{i}]={w[i]} out of (0,1)")
        err = abs(w[i] * w[i] + w[119 - i] * w[119 - i] - 1.0)
        ctx.assert_lt(err, 1e-6, f"Princen-Bradley violation at i={i}: w[i]^2+w[119-i]^2-1 = {err}")


@register_test(
    "F13_T1_04_twiddle_unit_circle_accuracy",
    1,
    ("F13",),
    "FFT/MDCT hex twiddle pairs (c, s) lie on unit circle |c^2 + s^2 - 1.0| < 2e-6",
)
def test_f13_t1_04_twiddle_unit_circle_accuracy(ctx: TestContext) -> None:
    files = _find_rust_hex_table_files(ctx)
    tw_files = [
        p for p in files
        if any(k in p.name.lower() for k in ("twiddle", "fft", "mdct", "trig"))
    ]
    ctx.assert_true(bool(tw_files), f"No twiddle/FFT/MDCT hex table files found among {[p.name for p in files]}")

    checked_pairs = 0
    for p in tw_files:
        text = p.read_text(encoding="utf-8")
        # Extract explicit (f32::from_bits(0x..), f32::from_bits(0x..)) tuples or consecutive pairs
        pair_re = re.compile(
            r"\(\s*f32::from_bits\(\s*0[xX]([0-9a-fA-F_]+)(?:_?u32)?\s*\)\s*,\s*"
            r"f32::from_bits\(\s*0[xX]([0-9a-fA-F_]+)(?:_?u32)?\s*\)\s*\)"
        )
        pairs = pair_re.findall(text)
        if pairs:
            for hx_c, hx_s in pairs:
                c = _bits_to_f32(int(hx_c.replace("_", ""), 16))
                s = _bits_to_f32(int(hx_s.replace("_", ""), 16))
                ctx.assert_true(math.isfinite(c) and math.isfinite(s), f"Non-finite twiddle in {p}")
                ctx.assert_lt(abs(c * c + s * s - 1.0), 2e-6, f"Twiddle off unit circle in {p}: ({c}, {s})")
                checked_pairs += 1
        else:
            vals = [_bits_to_f32(b) for b in extract_rust_hex_constants(text)]
            # Also handle split cos/sin arrays of equal half-length
            if len(vals) >= 2 and len(vals) % 2 == 0:
                half = len(vals) // 2
                # Try adjacent pairs first, else split-half cos/sin
                adj_ok = all(abs(vals[2*i]**2 + vals[2*i+1]**2 - 1.0) < 2e-6 for i in range(half))
                split_ok = all(abs(vals[i]**2 + vals[i+half]**2 - 1.0) < 2e-6 for i in range(half))
                ctx.assert_true(
                    adj_ok or split_ok,
                    f"Twiddle constants in {p} do not satisfy c^2 + s^2 == 1 within 2e-6",
                )
                checked_pairs += half
    ctx.assert_gt(checked_pairs, 0, "Zero twiddle (cos, sin) pairs validated")


@register_test(
    "F13_T1_05_no_decimal_float_literals_in_verified_tables",
    1,
    ("F13",),
    "Designated Q3 hex constant table files contain zero raw decimal float literals in const arrays",
)
def test_f13_t1_05_no_decimal_float_literals_in_verified_tables(ctx: TestContext) -> None:
    files = _find_rust_hex_table_files(ctx)
    dec_float_re = re.compile(r"(?<![A-Za-z0-9_])(?:\d+\.\d+(?:[eE][+-]?\d+)?)(?:_?f32)?")
    for p in files:
        text = p.read_text(encoding="utf-8")
        # Strip comments
        cleaned = re.sub(r"/\*.*?\*/", "", text, flags=re.DOTALL)
        cleaned = re.sub(r"//[^\n]*", "", cleaned)
        for arr in re.findall(r"\[([^\[\]]*f32::from_bits[^\[\]]*)\]", cleaned, re.DOTALL):
            hits = dec_float_re.findall(arr)
            ctx.assert_eq(
                hits,
                [],
                f"Raw decimal float literals found inside verified hex table array in {p}: {hits[:5]}",
            )


@register_test(
    "F13_T2_01_mutated_hex_constant_caught_by_sync_check",
    2,
    ("F13",),
    "Flipping 1 LSB of a Rust f32::from_bits constant is caught by the Rust<->Lean hex sync check",
)
def test_f13_t2_01_mutated_hex_constant_caught_by_sync_check(ctx: TestContext) -> None:
    rust_files = _find_rust_hex_table_files(ctx)
    target = rust_files[0]
    rel = target.relative_to(ctx.paths.repo_root).as_posix()

    def _flip_lsb(src: str) -> str:
        m = re.search(r"f32::from_bits\(\s*0[xX]([0-9a-fA-F_]+)((?:_?u32)?)\s*\)", src)
        if not m:
            return src
        orig_val = int(m.group(1).replace("_", ""), 16)
        mut_val = orig_val ^ 1
        replacement = f"f32::from_bits(0x{mut_val:08x}{m.group(2)})"
        return src[: m.start()] + replacement + src[m.end() :]

    mut_root = stage_mutated_repo_copy(ctx, rel, _flip_lsb, copy_name="f13_mut_hex")
    # Require the repo's own hex-sync verifier (dedicated script or ci_tier2.sh) to exist and fail
    dedicated_candidates = [
        mut_root / "scripts" / "check_hex_tables.py",
        mut_root / "scripts" / "verify_hex_tables.py",
        mut_root / "scripts" / "check_hex_sync.py",
        mut_root / "scripts" / "verify_hex_sync.py",
        mut_root / "scripts" / "check_hex_sync.sh",
        mut_root / "scripts" / "verify_hex_sync.sh",
        mut_root / "scripts" / "check_hex_constants.py",
    ]
    scripts_dir = mut_root / "scripts"
    if scripts_dir.is_dir():
        for p in sorted(scripts_dir.iterdir()):
            if p.is_file() and "hex" in p.name.lower() and p not in dedicated_candidates:
                dedicated_candidates.append(p)
    fallback_candidates = [
        scripts_dir / "audit_option_r1.sh",
        scripts_dir / "ci_tier2.sh",
    ]
    sync_candidates = [sc for sc in dedicated_candidates if sc.is_file()]
    if not sync_candidates:
        sync_candidates = [sc for sc in fallback_candidates if sc.is_file()]
    ctx.assert_true(
        bool(sync_candidates),
        "Missing repo hex-sync verifier script under scripts/ (expected dedicated hex-sync script or scripts/ci_tier2.sh)",
    )

    script_caught = False
    tried: list[str] = []
    for sc in sync_candidates:
        cmd = ["python3", str(sc), str(mut_root)] if sc.suffix == ".py" else ["bash", str(sc), str(mut_root)]
        res = ctx.run(cmd, cwd=mut_root, env={"OPUS_RS_ROOT": str(mut_root)}, timeout=max(ctx.timeout, 120.0))
        tried.append(f"{sc.name}: rc={res.returncode}")
        if res.returncode != 0:
            script_caught = True
            break
    ctx.assert_true(
        script_caught,
        f"Repo hex-sync verifier did NOT fail on 1-LSB mutated Rust hex constant (tried: {tried})",
    )

    # Independent extraction check must ALSO detect the 1-LSB drift
    mut_rust = extract_rust_hex_constants((mut_root / rel).read_text(encoding="utf-8"))
    lean_set: set[int] = set()
    for lp in _find_lean_source_files(ctx):
        lean_set.update(extract_lean_hex_constants(lp.read_text(encoding="utf-8")))
    drifted = [c for c in mut_rust if c not in lean_set]
    ctx.assert_gt(
        len(drifted),
        0,
        "Independent extractor did not observe 1-LSB drift against Lean hex constants",
    )


@register_test(
    "F13_T2_02_no_nan_inf_subnormal_in_tables",
    2,
    ("F13",),
    "Zero NaN/Inf (exp==0xff) and zero unintended subnormals (exp==0x00, mant!=0) in all Q3 hex tables",
)
def test_f13_t2_02_no_nan_inf_subnormal_in_tables(ctx: TestContext) -> None:
    files = _find_rust_hex_table_files(ctx)
    total = 0
    for p in files:
        for bits in extract_rust_hex_constants(p.read_text(encoding="utf-8")):
            total += 1
            exp = (bits >> 23) & 0xFF
            mant = bits & 0x7FFFFF
            ctx.assert_ne(exp, 0xFF, f"NaN/Inf hex constant 0x{bits:08x} in {p}")
            ctx.assert_false(
                exp == 0 and mant != 0,
                f"Subnormal hex constant 0x{bits:08x} in {p}",
            )
    ctx.assert_gt(total, 0, "Zero hex constants checked")


@register_test(
    "F13_T2_03_signed_zero_and_exact_endpoints",
    2,
    ("F13",),
    "Boundary twiddle/table constants use exact IEEE-754 representations (no stray -0.0, exact 1.0=0x3f800000)",
)
def test_f13_t2_03_signed_zero_and_exact_endpoints(ctx: TestContext) -> None:
    files = _find_rust_hex_table_files(ctx)
    all_bits: list[int] = []
    for p in files:
        bits_list = extract_rust_hex_constants(p.read_text(encoding="utf-8"))
        ctx.assert_not_in(0x80000000, bits_list, f"Negative zero -0.0 (0x80000000) found in {p}")
        all_bits.extend(bits_list)
    ctx.assert_in(0x3F800000, all_bits, "Expected exact cos(0)=1.0 (0x3f800000) in hex twiddle tables")
    ctx.assert_in(0x00000000, all_bits, "Expected exact sin(0)=0.0 (0x00000000) in hex twiddle tables")


@register_test(
    "F13_T2_04_table_length_exactness",
    2,
    ("F13",),
    "Verified hex constant arrays match their declared Rust const lengths with zero truncation/extra padding",
)
def test_f13_t2_04_table_length_exactness(ctx: TestContext) -> None:
    files = _find_rust_hex_table_files(ctx)
    arr_decl_re = re.compile(
        r"const\s+[A-Z0-9_]+\s*:\s*\[\s*(?:f32|\(\s*f32\s*,\s*f32\s*\))\s*;\s*(\d+)\s*\]\s*=\s*\[(.*?)\];",
        re.DOTALL,
    )
    checked = 0
    for p in files:
        text = p.read_text(encoding="utf-8")
        for m in arr_decl_re.finditer(text):
            declared_len = int(m.group(1))
            body = m.group(2)
            vals = extract_rust_hex_constants(body)
            if not vals:
                continue
            is_tuple = "(f32" in m.group(0).replace(" ", "")
            actual_elems = len(vals) // 2 if is_tuple else len(vals)
            ctx.assert_eq(
                actual_elems,
                declared_len,
                f"Hex table array length mismatch in {p}: declared {declared_len} vs {actual_elems}",
            )
            checked += 1
    ctx.assert_gt(checked, 0, "Expected at least one const [f32; N] hex table declaration")


@register_test(
    "F13_T2_05_ci_tier2_enforces_hex_sync",
    2,
    ("F13",),
    "scripts/ci_tier2.sh actively invokes Rust<->Lean hex-constant synchronization verification",
)
def test_f13_t2_05_ci_tier2_enforces_hex_sync(ctx: TestContext) -> None:
    ci2 = ctx.require_file(ctx.paths.scripts_dir / "ci_tier2.sh", "scripts/ci_tier2.sh")
    active_lines = [
        ln.strip()
        for ln in ci2.read_text(encoding="utf-8").splitlines()
        if ln.strip() and not ln.strip().startswith("#")
    ]
    active = "\n".join(active_lines)
    ctx.assert_true(
        re.search(r"(hex|from_bits|toBits32|twiddle)", active, re.IGNORECASE) is not None,
        "scripts/ci_tier2.sh must actively execute Rust<->Lean hex-table sync verification",
    )
    ctx.assert_not_contains("|| true", active, "scripts/ci_tier2.sh must not bypass failures with '|| true'")


# ======================================================================
# F14 — Standalone Gappa 1.4.1 Half-ULP Proofs
# ======================================================================


def _get_gappa_files(ctx: TestContext) -> list[Path]:
    gdir = ctx.paths.proofs_dir / "gappa"
    ctx.assert_true(gdir.is_dir(), f"Missing Gappa proofs directory: {gdir}")
    gfiles = sorted(gdir.glob("*.g"))
    ctx.assert_true(bool(gfiles), f"No *.g proof scripts found under {gdir}")
    return gfiles


@register_test(
    "F14_T1_01_gappa_proof_files_exist_for_all_5_kernels",
    1,
    ("F14",),
    "proofs/gappa/ contains .g scripts covering FFT butterfly, MDCT rotation, OLA, pre/de-emphasis, and soft-clipper",
)
def test_f14_t1_01_gappa_proof_files_exist_for_all_5_kernels(ctx: TestContext) -> None:
    gfiles = _get_gappa_files(ctx)
    corpus = "\n".join(
        p.name.lower() + "\n" + p.read_text(encoding="utf-8", errors="replace").lower()
        for p in gfiles
    )
    required = {
        "FFT butterfly": r"(fft|butterfly)",
        "MDCT rotation": r"(mdct|rotat)",
        "overlap-add (OLA)": r"(ola|overlap)",
        "pre/de-emphasis": r"(emph|deemph|preemph)",
        "soft-clipper": r"(soft.?clip|clip)",
    }
    for label, pat in required.items():
        ctx.assert_true(
            re.search(pat, corpus) is not None,
            f"Missing Gappa proof coverage for {label} (pattern /{pat}/) in {[p.name for p in gfiles]}",
        )


@register_test(
    "F14_T1_02_all_gappa_scripts_verify_cleanly",
    1,
    ("F14",),
    "Every proofs/gappa/*.g verifies cleanly with exit 0, zero warnings/failures, total time < 5s",
)
def test_f14_t1_02_all_gappa_scripts_verify_cleanly(ctx: TestContext) -> None:
    gappa = ctx.require_tool("gappa")
    gfiles = _get_gappa_files(ctx)
    total_s = 0.0
    for gf in gfiles:
        res = ctx.run([str(gappa), str(gf)], timeout=10.0)
        ctx.assert_rc(res, 0, f"Gappa failed on {gf}")
        lower = res.combined_text.lower()
        for bad in ("warning:", "failed", "unprovable", "error:"):
            ctx.assert_not_in(bad, lower, f"Gappa reported {bad!r} on {gf}:\n{res.combined_text}")
        total_s += res.elapsed_s
    ctx.assert_lt(total_s, 5.0, f"Total Gappa verification time {total_s:.2f}s exceeded 5s budget")


@register_test(
    "F14_T1_03_gappa_enforces_ieee32_rne_rounding",
    1,
    ("F14",),
    "Every proofs/gappa/*.g explicitly specifies float<ieee_32, ne> rounding operators",
)
def test_f14_t1_03_gappa_enforces_ieee32_rne_rounding(ctx: TestContext) -> None:
    gfiles = _get_gappa_files(ctx)
    rx = re.compile(r"float\s*<\s*ieee_32\s*,\s*ne\s*>")
    for gf in gfiles:
        txt = gf.read_text(encoding="utf-8")
        ctx.assert_true(
            rx.search(txt) is not None,
            f"Gappa script {gf.name} must explicitly use float<ieee_32, ne> rounding",
        )


@register_test(
    "F14_T1_04_gappa_proves_nonzero_tight_half_ulp_bounds",
    1,
    ("F14",),
    "Every proofs/gappa/*.g proves tight finite rounding error bounds (not vacuous large intervals)",
)
def test_f14_t1_04_gappa_proves_nonzero_tight_half_ulp_bounds(ctx: TestContext) -> None:
    gappa = ctx.require_tool("gappa")
    gfiles = _get_gappa_files(ctx)

    # Guard against fake `exit 0` gappa stubs by ensuring gappa rejects a trivially unsound bound
    unsound_g = ctx.tmp_dir / "_gappa_soundness_guard.g"
    unsound_g.write_text("{ x in [1, 2] -> x in [1, 1.5] }\n", encoding="utf-8")
    guard_res = ctx.run([str(gappa), str(unsound_g)], timeout=10.0)
    ctx.assert_rc_nonzero(
        guard_res,
        "gappa binary exited 0 on unsound bound (fake exit-0 stub detected!)",
    )

    # Match goal `-> ... in [lo, hi]` or `<= bound`
    goal_re = re.compile(r"->(.*)\}", re.DOTALL)
    num_re = re.compile(r"([+-]?\d+(?:\.\d+)?)(?:([bBeE])([+-]?\d+))?")
    ieee32_re = re.compile(r"float\s*<\s*ieee_32\s*,\s*ne\s*>")

    def _parse_gappa_num(tok: str) -> float:
        m = num_re.fullmatch(tok.strip())
        if not m:
            raise ValueError(tok)
        mant = float(m.group(1))
        if m.group(2) is None:
            return mant
        exp = int(m.group(3))
        base = 2.0 if m.group(2).lower() == "b" else 10.0
        return mant * (base ** exp)

    for gf in gfiles:
        txt = gf.read_text(encoding="utf-8")
        ctx.assert_true(
            ieee32_re.search(txt) is not None,
            f"Gappa script {gf.name} must explicitly use float<ieee_32, ne> rounding",
        )
        gm = goal_re.search(txt)
        ctx.assert_true(gm is not None, f"Gappa script {gf.name} missing implication goal `-> ... }}`")
        assert gm is not None
        goal_part = gm.group(1)
        intervals = re.findall(r"in\s*\[\s*([^,\]]+)\s*,\s*([^\]]+)\s*\]", goal_part)
        le_bounds = re.findall(r"<=\s*([^\s/\\&|;}\]]+)", goal_part)
        parsed_widths: list[float] = []
        for lo_s, hi_s in intervals:
            lo = _parse_gappa_num(lo_s)
            hi = _parse_gappa_num(hi_s)
            parsed_widths.append(max(abs(lo), abs(hi)))
        for b_s in le_bounds:
            parsed_widths.append(abs(_parse_gappa_num(b_s)))
        ctx.assert_true(
            bool(parsed_widths),
            f"Gappa script {gf.name} has no concrete numeric error bound in goal",
        )
        ctx.assert_gt(
            min(parsed_widths),
            0.0,
            f"Gappa script {gf.name} has trivial zero-width bound {min(parsed_widths)} (possible [0, 0] tautology)",
        )
        ctx.assert_lt(
            min(parsed_widths),
            1e-2,
            f"Gappa script {gf.name} error bound {min(parsed_widths)} is too loose (>= 1e-2, possibly vacuous)",
        )
        res = ctx.run([str(gappa), str(gf)], timeout=10.0)
        ctx.assert_rc(res, 0, f"Gappa failed to verify {gf.name}")


@register_test(
    "F14_T1_05_gappa_no_external_opam_deps",
    1,
    ("F14",),
    "Standalone gappa links only native system C++/GMP/MPFR libs with zero opam/OCaml runtime",
)
def test_f14_t1_05_gappa_no_external_opam_deps(ctx: TestContext) -> None:
    gappa = ctx.require_tool("gappa")
    ldd = ctx.require_tool("ldd")
    res = ctx.run([str(ldd), str(gappa)])
    ctx.assert_rc(res, 0, "ldd on gappa failed")
    lower = res.stdout_text.lower()
    ctx.assert_not_in("opam", lower, "gappa must not depend on opam")
    ctx.assert_not_in("ocaml", lower, "gappa must not depend on OCaml runtime")

    gf = _get_gappa_files(ctx)[0]
    res_run = ctx.run([str(gappa), str(gf)], env={"OPAMROOT": "/nonexistent_opam_root"})
    ctx.assert_rc(res_run, 0, "gappa failed with OPAMROOT=/nonexistent")


@register_test(
    "F14_T2_01_tightened_bound_causes_gappa_failure",
    2,
    ("F14",),
    "Tightening a proved Gappa error bound to 1b-40 in a temp copy causes Gappa to fail",
)
def test_f14_t2_01_tightened_bound_causes_gappa_failure(ctx: TestContext) -> None:
    gappa = ctx.require_tool("gappa")
    src = _get_gappa_files(ctx)[0].read_text(encoding="utf-8")
    # Replace the first goal bound after `->` with an impossibly tight 1b-40 (~9e-13 for binary32)
    idx = src.find("->")
    ctx.assert_ge(idx, 0, "Gappa script missing '->'")
    head, tail = src[:idx], src[idx:]
    mut_tail, n1 = re.subn(
        r"in\s*\[\s*[^,\]]+\s*,\s*[^\]]+\s*\]",
        "in [-1b-45, 1b-45]",
        tail,
        count=1,
    )
    if n1 == 0:
        mut_tail, n2 = re.subn(r"<=\s*[^\s/\\&|;}\]]+", "<= 1b-45", tail, count=1)
        ctx.assert_gt(n2, 0, "Could not locate bound to tighten in Gappa script")
    tmp_g = ctx.tmp_dir / "tightened.g"
    tmp_g.write_text(head + mut_tail, encoding="utf-8")
    res = ctx.run([str(gappa), str(tmp_g)], timeout=10.0)
    ctx.assert_rc_nonzero(res, "Gappa MUST reject impossibly tightened 1b-45 binary32 error bound")


@register_test(
    "F14_T2_02_widened_input_domain_overflow_caught",
    2,
    ("F14",),
    "Widening an input domain to [1e35, 1e38] in a temp copy causes Gappa to fail",
)
def test_f14_t2_02_widened_input_domain_overflow_caught(ctx: TestContext) -> None:
    gappa = ctx.require_tool("gappa")
    src = _get_gappa_files(ctx)[0].read_text(encoding="utf-8")
    idx = src.find("->")
    ctx.assert_ge(idx, 0, "Gappa script missing '->'")
    head, tail = src[:idx], src[idx:]
    mut_head, n = re.subn(r"in\s*\[\s*[^,\]]+\s*,\s*[^\]]+\s*\]", "in [1e35, 1e38]", head, count=1)
    ctx.assert_gt(n, 0, "Could not locate input domain interval before '->'")
    tmp_g = ctx.tmp_dir / "widened.g"
    tmp_g.write_text(mut_head + tail, encoding="utf-8")
    res = ctx.run([str(gappa), str(tmp_g)], timeout=10.0)
    ctx.assert_rc_nonzero(res, "Gappa MUST reject widened [1e35, 1e38] overflow domain")


@register_test(
    "F14_T2_03_wrong_rounding_mode_rz_vs_ne_caught",
    2,
    ("F14",),
    "Switching float<ieee_32, ne> to zr (round-toward-zero, 1 ULP > 0.5 ULP) causes Gappa failure",
)
def test_f14_t2_03_wrong_rounding_mode_rz_vs_ne_caught(ctx: TestContext) -> None:
    gappa = ctx.require_tool("gappa")
    # Try across all .g scripts; at least one half-ULP proof MUST fail when switched from ne to zr!
    gfiles = _get_gappa_files(ctx)
    any_failed = False
    for i, gf in enumerate(gfiles):
        src = gf.read_text(encoding="utf-8")
        mut = re.sub(r"float\s*<\s*ieee_32\s*,\s*ne\s*>", "float<ieee_32, zr>", src)
        if mut == src:
            continue
        tmp_g = ctx.tmp_dir / f"zr_{i}_{gf.name}"
        tmp_g.write_text(mut, encoding="utf-8")
        res = ctx.run([str(gappa), str(tmp_g)], timeout=10.0)
        if res.returncode != 0:
            any_failed = True
            break
    ctx.assert_true(
        any_failed,
        "Switching float<ieee_32, ne> -> zr passed on ALL Gappa scripts (bounds are not tight half-ULP!)",
    )


@register_test(
    "F14_T2_04_no_gappa_warnings_silenced",
    2,
    ("F14",),
    "scripts/ci_tier1.sh runs gappa under set -euo pipefail without '|| true' or '2>/dev/null' silencing",
)
def test_f14_t2_04_no_gappa_warnings_silenced(ctx: TestContext) -> None:
    ci1 = ctx.require_file(ctx.paths.scripts_dir / "ci_tier1.sh", "scripts/ci_tier1.sh")
    txt = ci1.read_text(encoding="utf-8")
    ctx.assert_contains("set -euo pipefail", txt, "ci_tier1.sh must enable set -euo pipefail")
    gappa_lines = [
        ln.strip()
        for ln in txt.splitlines()
        if "gappa" in ln.lower() and not ln.strip().startswith("#")
    ]
    ctx.assert_true(bool(gappa_lines), "ci_tier1.sh must invoke gappa")
    for ln in gappa_lines:
        ctx.assert_not_in("|| true", ln, f"ci_tier1.sh silences gappa with '|| true': {ln}")
        ctx.assert_not_in("2>/dev/null", ln, f"ci_tier1.sh hides gappa stderr with '2>/dev/null': {ln}")


@register_test(
    "F14_T2_05_syntax_corrupted_g_file_fails",
    2,
    ("F14",),
    "Truncating the last 20 bytes of a Gappa .g script causes non-zero exit",
)
def test_f14_t2_05_syntax_corrupted_g_file_fails(ctx: TestContext) -> None:
    gappa = ctx.require_tool("gappa")
    raw = _get_gappa_files(ctx)[0].read_bytes()
    ctx.assert_gt(len(raw), 25, "Gappa script unexpectedly tiny")
    trunc = ctx.tmp_dir / "truncated.g"
    trunc.write_bytes(raw[:-20])
    res = ctx.run([str(gappa), str(trunc)], timeout=10.0)
    ctx.assert_rc_nonzero(res, "Gappa MUST fail on syntax-truncated .g file")


# ======================================================================
# F15 — Lean 4 + Mathlib + FloatLib v4.3.0 Proofs
# ======================================================================


@register_test(
    "F15_T1_01_lake_build_succeeds",
    1,
    ("F15",),
    "lake build in proofs/lean/ succeeds with exit 0 and zero sorry warnings",
    slow_lean=True,
)
def test_f15_t1_01_lake_build_succeeds(ctx: TestContext) -> None:
    lake = ctx.require_tool("lake")
    lean_dir = ctx.paths.proofs_dir / "lean"
    ctx.assert_true(lean_dir.is_dir(), f"Missing {lean_dir}")
    res = ctx.run([str(lake), "build"], cwd=lean_dir, timeout=max(ctx.timeout, 600.0))
    ctx.assert_rc(res, 0, "lake build failed in proofs/lean/")
    ctx.assert_not_in("declaration uses 'sorry'", res.combined_text, "lake build reported sorry warning!")


@register_test(
    "F15_T1_02_strict_3_axioms_only",
    1,
    ("F15",),
    "#print axioms on every exported theorem in proofs/lean/ depends ONLY on {propext, Classical.choice, Quot.sound}",
)
def test_f15_t1_02_strict_3_axioms_only(ctx: TestContext) -> None:
    lake = ctx.require_tool("lake")
    lean_dir = ctx.paths.proofs_dir / "lean"
    lean_files = _find_lean_source_files(ctx)

    imports: list[str] = []
    theorems: list[str] = []
    thm_re = re.compile(
        r"^\s*(?:(?:noncomputable|protected|private|local|scoped)\s+)*(?:theorem|lemma)\s+([A-Za-z_][A-Za-z0-9_']*)"
    )
    ns_re = re.compile(r"^\s*namespace\s+([A-Za-z_][A-Za-z0-9_'.]*)")
    sec_re = re.compile(r"^\s*section(?:\s+([A-Za-z_][A-Za-z0-9_'.]*))?(?:\s|$)")
    end_re = re.compile(r"^\s*end(?:\s+([A-Za-z_][A-Za-z0-9_'.]*))?(?:\s|$)")

    for lf in lean_files:
        rel = lf.relative_to(lean_dir)
        mod_name = ".".join(rel.with_suffix("").parts)
        imports.append(mod_name)
        scope_stack: list[tuple[str, str]] = []
        stripped_text = _strip_lean_block_comments(lf.read_text(encoding="utf-8"))
        for raw_ln in stripped_text.splitlines():
            ln = raw_ln.split("--", 1)[0]
            nm = ns_re.match(ln)
            if nm:
                scope_stack.append(("namespace", nm.group(1)))
                continue
            sm = sec_re.match(ln)
            if sm:
                scope_stack.append(("section", sm.group(1) or ""))
                continue
            em = end_re.match(ln)
            if em and scope_stack:
                end_name = em.group(1) or ""
                if not end_name:
                    scope_stack.pop()
                elif scope_stack[-1][1] == end_name:
                    scope_stack.pop()
                else:
                    # Only pop a matching scope if present on the stack (protects ns_stack from section mismatch)
                    for idx in range(len(scope_stack) - 1, -1, -1):
                        if scope_stack[idx][1] == end_name:
                            scope_stack.pop(idx)
                            break
                continue
            if re.search(r"\bprivate\b", ln):
                continue
            tm = thm_re.match(ln)
            if tm:
                ns_parts = [name for kind, name in scope_stack if kind == "namespace" and name]
                fq = ".".join([*ns_parts, tm.group(1)]) if ns_parts else tm.group(1)
                theorems.append(fq)

    ctx.assert_gt(len(theorems), 0, "No exported `theorem`/`lemma` declarations found under proofs/lean/")
    driver = ctx.tmp_dir / "CheckAxioms.lean"
    lines = [f"import {m}" for m in sorted(set(imports))]
    lines.append("")
    for thm in theorems:
        lines.append(f"#print axioms {thm}")
    driver.write_text("\n".join(lines) + "\n", encoding="utf-8")

    res = ctx.run([str(lake), "env", "lean", str(driver)], cwd=lean_dir, timeout=max(ctx.timeout, 180.0))
    ctx.assert_rc(res, 0, "Lean #print axioms inspection driver failed")
    parsed = assert_lean_axioms_clean(res.combined_text, min_theorems=len(theorems))
    ctx.log(f"Verified {len(parsed)} Lean theorems/lemmas strictly within standard 3 axioms")


@register_test(
    "F15_T1_03_required_theorem_families_present",
    1,
    ("F15",),
    "proofs/lean/ defines theorems for all 6 required areas (FFT/MDCT, hex cos/sin, isFinite, Parseval, CWRS, LPC)",
)
def test_f15_t1_03_required_theorem_families_present(ctx: TestContext) -> None:
    lean_files = _find_lean_source_files(ctx)
    corpus = "\n".join(p.read_text(encoding="utf-8", errors="replace") for p in lean_files)
    required = {
        "Algebraic FFT/MDCT/Princen-Bradley": r"(fft|mdct|princen|bradley)",
        "Hex table Real.cos/Real.sin + FloatLib Model.ofFields/toBits32": r"(toBits32|ofFields).*?(Real\.cos|Real\.sin)|(Real\.cos|Real\.sin).*?(toBits32|ofFields)",
        "Concrete Float32.isFinite": r"isFinite",
        "Multi-stage unitary l2/Parseval scaling (1920/2048)": r"(parseval|unitary|l2).*?(1920|2048)|(1920|2048).*?(parseval|unitary|l2)",
        "CWRS cardinality/bijection": r"cwrs",
        "LPC stability": r"lpc",
    }
    for area, pat in required.items():
        ctx.assert_true(
            re.search(pat, corpus, re.IGNORECASE | re.DOTALL) is not None,
            f"proofs/lean/ missing required theorem family: {area}",
        )


@register_test(
    "F15_T1_04_narrow_floatlib_imports_only",
    1,
    ("F15",),
    "proofs/lean/*.lean uses ONLY narrow selective FloatLib.* imports (zero umbrella `import FloatLib`)",
)
def test_f15_t1_04_narrow_floatlib_imports_only(ctx: TestContext) -> None:
    lean_files = _find_lean_source_files(ctx)
    umbrella_hits = scan_forbidden_patterns(
        lean_files,
        [r"^\s*import\s+FloatLib\s*$"],
        ignore_comments=True,
    )
    ctx.assert_eq(
        umbrella_hits,
        [],
        f"Forbidden umbrella `import FloatLib` found (use narrow FloatLib.* imports): {umbrella_hits}",
    )
    narrow_found = any(
        re.search(r"^\s*import\s+FloatLib\.[A-Za-z0-9_.]+", p.read_text(encoding="utf-8"), re.MULTILINE)
        for p in lean_files
    )
    ctx.assert_true(narrow_found, "Expected at least one narrow `import FloatLib.<submod>` in proofs/lean/")


@register_test(
    "F15_T1_05_zero_sorry_admit_custom_axiom",
    1,
    ("F15",),
    "Zero sorry, admit, custom axiom, unsafe, implemented_by, or native_decide in proofs/lean/",
)
def test_f15_t1_05_zero_sorry_admit_custom_axiom(ctx: TestContext) -> None:
    lean_files = _find_lean_source_files(ctx)
    hits = scan_forbidden_patterns(
        lean_files,
        [
            r"\bsorry\b",
            r"\badmit\b",
            r"^\s*axiom\s+",
            r"\bunsafe\b",
            r"\bimplemented_by\b",
            r"\bnative_decide\b",
        ],
        ignore_comments=True,
    )
    ctx.assert_eq(hits, [], f"Forbidden Lean soundness escapes found: {hits[:10]}")


@register_test(
    "F15_T2_01_injected_sorry_caught_by_axiom_check",
    2,
    ("F15",),
    "Injected `by sorry` produces sorryAx in `lake env lean` and is rejected by assert_lean_axioms_clean",
)
def test_f15_t2_01_injected_sorry_caught_by_axiom_check(ctx: TestContext) -> None:
    lake = ctx.require_tool("lake")
    lean_dir = ctx.paths.proofs_dir / "lean"
    ctx.assert_true(lean_dir.is_dir(), f"Missing {lean_dir}")
    snippet = ctx.tmp_dir / "InjectedSorry.lean"
    snippet.write_text("theorem t : 1 = 2 := by sorry\n#print axioms t\n", encoding="utf-8")
    res = ctx.run([str(lake), "env", "lean", str(snippet)], cwd=lean_dir)
    ctx.assert_contains("sorryAx", res.combined_text, "Expected sorryAx in `#print axioms t`")
    rejected = False
    try:
        assert_lean_axioms_clean(res.combined_text)
    except AssertionError:
        rejected = True
    ctx.assert_true(rejected, "assert_lean_axioms_clean MUST reject sorryAx")


@register_test(
    "F15_T2_02_injected_custom_axiom_caught",
    2,
    ("F15",),
    "Injected custom `axiom cheat : False` is detected and rejected by standard-3-axiom whitelist",
)
def test_f15_t2_02_injected_custom_axiom_caught(ctx: TestContext) -> None:
    lake = ctx.require_tool("lake")
    lean_dir = ctx.paths.proofs_dir / "lean"
    ctx.assert_true(lean_dir.is_dir(), f"Missing {lean_dir}")
    snippet = ctx.tmp_dir / "InjectedAxiom.lean"
    snippet.write_text("axiom cheat : False\ntheorem t : False := cheat\n#print axioms t\n", encoding="utf-8")
    res = ctx.run([str(lake), "env", "lean", str(snippet)], cwd=lean_dir)
    ctx.assert_contains("cheat", res.combined_text, "Expected custom axiom `cheat` in output")
    rejected = False
    try:
        assert_lean_axioms_clean(res.combined_text)
    except AssertionError:
        rejected = True
    ctx.assert_true(rejected, "assert_lean_axioms_clean MUST reject custom axiom `cheat`")


@register_test(
    "F15_T2_03_mutated_hex_table_fails_lean_proof",
    2,
    ("F15",),
    "Perturbing one 32-bit hex constant by 1 bit in a temp copy of Lean hex-table proof fails `lake env lean`",
)
def test_f15_t2_03_mutated_hex_table_fails_lean_proof(ctx: TestContext) -> None:
    lake = ctx.require_tool("lake")
    lean_dir = ctx.paths.proofs_dir / "lean"
    lean_files = _find_lean_source_files(ctx)
    hex_file = None
    for lf in lean_files:
        txt = lf.read_text(encoding="utf-8", errors="replace")
        if extract_lean_hex_constants(txt):
            hex_file = lf
            break
    ctx.assert_true(hex_file is not None, "No Lean hex-table proof file found")
    assert hex_file is not None

    src = hex_file.read_text(encoding="utf-8")
    m = re.search(r"0[xX]([0-9a-fA-F]{8})\b", src)
    ctx.assert_true(m is not None, f"No 8-digit hex constant found in {hex_file}")
    assert m is not None
    perturbed = int(m.group(1), 16) ^ 0x00100000  # Perturb exponent/high mantissa bit to guarantee proof failure
    mut_src = src[: m.start()] + f"0x{perturbed:08x}" + src[m.end() :]
    tmp_lean = ctx.tmp_dir / f"Mut_{hex_file.name}"
    tmp_lean.write_text(mut_src, encoding="utf-8")
    res = ctx.run([str(lake), "env", "lean", str(tmp_lean)], cwd=lean_dir, timeout=max(ctx.timeout, 120.0))
    ctx.assert_rc_nonzero(res, "Lean MUST reject mutated hex constant in table proof")


@register_test(
    "F15_T2_04_mutated_parseval_bound_fails_lean_proof",
    2,
    ("F15",),
    "Perturbing the Parseval/l2 upper bound to an impossible negative/zero bound fails `lake env lean`",
)
def test_f15_t2_04_mutated_parseval_bound_fails_lean_proof(ctx: TestContext) -> None:
    lake = ctx.require_tool("lake")
    lean_dir = ctx.paths.proofs_dir / "lean"
    lean_files = _find_lean_source_files(ctx)
    p_file = None
    for lf in lean_files:
        txt = lf.read_text(encoding="utf-8", errors="replace")
        if re.search(r"(parseval|l2)", txt, re.IGNORECASE):
            p_file = lf
            break
    ctx.assert_true(p_file is not None, "No Lean Parseval/l2 proof file found")
    assert p_file is not None

    src = p_file.read_text(encoding="utf-8")
    # Tighten an inequality `≤ <expr>` / `<= <expr>` in a theorem statement to `< -1` (impossible for norm/abs)
    mut_src, n = re.subn(r"(≤|<=)\s*[0-9]+(?:\.[0-9]+)?(?:\s*/\s*[0-9^]+)?", "≤ (-1 : ℝ)", src, count=1)
    if n == 0:
        mut_src = src + "\ntheorem mutated_impossible_parseval : (1 : Nat) ≤ 0 := by decide\n"
    tmp_lean = ctx.tmp_dir / f"Mut_{p_file.name}"
    tmp_lean.write_text(mut_src, encoding="utf-8")
    res = ctx.run([str(lake), "env", "lean", str(tmp_lean)], cwd=lean_dir, timeout=max(ctx.timeout, 120.0))
    ctx.assert_rc_nonzero(res, "Lean MUST reject mutated Parseval bound")


@register_test(
    "F15_T2_05_toolchain_version_pin_strict",
    2,
    ("F15",),
    "proofs/lean/lean-toolchain pins v4.36.0 and lake-manifest.json pins mathlib v4.36.0 & FloatLib v4.3.0",
)
def test_f15_t2_05_toolchain_version_pin_strict(ctx: TestContext) -> None:
    lean_dir = ctx.paths.proofs_dir / "lean"
    tc = ctx.require_file(lean_dir / "lean-toolchain", "lean-toolchain").read_text(encoding="utf-8").strip()
    ctx.assert_eq(tc, "leanprover/lean4:v4.36.0")

    manifest_path = ctx.require_file(lean_dir / "lake-manifest.json", "lake-manifest.json")
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    pkgs = {p.get("name", "").lower(): p for p in manifest.get("packages", []) if isinstance(p, dict)}
    ctx.assert_in("mathlib", pkgs, "lake-manifest.json missing mathlib package")
    ctx.assert_in("floatlib", pkgs, "lake-manifest.json missing FloatLib package")

    m_pkg = pkgs["mathlib"]
    f_pkg = pkgs["floatlib"]
    m_meta = json.dumps(m_pkg)
    f_meta = json.dumps(f_pkg)
    ctx.assert_true(
        "4.36.0" in m_meta or "fc4f59e5" in m_meta,
        f"mathlib not pinned to v4.36.0: {m_meta}",
    )
    ctx.assert_true(
        "4.3.0" in f_meta or "cae852a3" in f_meta,
        f"FloatLib not pinned to v4.3.0: {f_meta}",
    )


# ======================================================================
# F16 — Numerical & Disassembly Contracts
# ======================================================================


@register_test(
    "F16_T1_01_mxcsr_runtime_witness",
    1,
    ("F16",),
    "Runtime MXCSR & 0x9fc0 == 0x1f80 (FTZ=0, DAZ=0, RNE) holds before and after opus-rs encode/decode",
)
def test_f16_t1_01_mxcsr_runtime_witness(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include <xmmintrin.h>
#include "opus.h"

int main(void) {
    unsigned int before = _mm_getcsr() & 0x9fc0u;
    if (before != 0x1f80u) return 1;
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, 2, OPUS_APPLICATION_AUDIO, &err);
    OpusDecoder *dec = opus_decoder_create(48000, 2, &err);
    if (!enc || !dec || err != OPUS_OK) return 2;
    float in[960 * 2], out[960 * 2];
    for (int i = 0; i < 960 * 2; i++) in[i] = 0.25f * sinf(0.05f * i);
    unsigned char pkt[4000];
    int nb = opus_encode_float(enc, in, 960, pkt, sizeof(pkt));
    if (nb <= 0) return 3;
    if (opus_decode_float(dec, pkt, nb, out, 960, 0) != 960) return 4;
    unsigned int after = _mm_getcsr() & 0x9fc0u;
    opus_encoder_destroy(enc);
    opus_decoder_destroy(dec);
    if (after != 0x1f80u) {
        fprintf(stderr, "MXCSR changed after opus-rs: 0x%04x\n", after);
        return 5;
    }
    printf("MXCSR_1F80_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f16_mxcsr_witness")
    ctx.assert_rc(res, 0, "MXCSR 0x1f80 runtime witness failed")


@register_test(
    "F16_T1_02_explicit_fma_runtime_witness",
    1,
    ("F16",),
    "Rust AVX2+FMA witness proves mul_add(a,b,c)==2^-46 (single rounding) while (a*b)+c==0.0 (no implicit contraction)",
)
def test_f16_t1_02_explicit_fma_runtime_witness(ctx: TestContext) -> None:
    probe_src = r"""
use core::hint::black_box;
use opus_rs as _;

fn main() {
    let a = black_box(f32::from_bits(0x3f80_0001)); // 1 + 2^-23
    let b = black_box(a);
    let c = black_box(-f32::from_bits(0x3f80_0002)); // -(1 + 2^-22)
    let fma_val = a.mul_add(b, c);
    let sep_val = (a * b) + c;
    assert_eq!(
        fma_val.to_bits(),
        0x2880_0000,
        "explicit mul_add must yield exact 2^-46 (0x28800000), got 0x{:08x}",
        fma_val.to_bits()
    );
    assert_eq!(
        sep_val, 0.0f32,
        "separate (a * b) + c must NOT implicitly contract to FMA; got {}",
        sep_val
    );
    println!("EXPLICIT_FMA_WITNESS_OK");
}
"""
    res = run_external_rust_probe(
        ctx,
        probe_src,
        extra_rustflags="-C target-feature=+avx2,+fma",
        probe_name="f16_fma_witness",
    )
    ctx.assert_rc(res, 0, "Rust explicit FMA runtime witness failed")


@register_test(
    "F16_T1_03_flt_eval_method_sse_witness",
    1,
    ("F16",),
    "C witness with -mfpmath=sse -ffp-contract=off -fno-fast-math asserts FLT_EVAL_METHOD==0 and no contraction",
)
def test_f16_t1_03_flt_eval_method_sse_witness(ctx: TestContext) -> None:
    c_src = r"""
#include <float.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include "opus.h"

static float from_bits(uint32_t u) { float f; memcpy(&f, &u, 4); return f; }
static uint32_t to_bits(float f) { uint32_t u; memcpy(&u, &f, 4); return u; }

int main(void) {
    if (FLT_EVAL_METHOD != 0) {
        fprintf(stderr, "FLT_EVAL_METHOD=%d expected 0\n", FLT_EVAL_METHOD);
        return 1;
    }
    volatile float va = from_bits(0x3f800001u);
    volatile float vb = from_bits(0x3f800001u);
    volatile float vc = -from_bits(0x3f800002u);
    float a = va, b = vb, c = vc;
    float sep = (a * b) + c;
    float fma_v = fmaf(a, b, c);
    if (sep != 0.0f) {
        fprintf(stderr, "Implicit FMA contraction occurred: (a*b)+c = 0x%08x\n", to_bits(sep));
        return 2;
    }
    if (to_bits(fma_v) != 0x28800000u) {
        fprintf(stderr, "fmaf mismatch: 0x%08x\n", to_bits(fma_v));
        return 3;
    }
    printf("FLT_EVAL_SSE_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(
        ctx,
        c_src,
        extra_cflags=("-mfpmath=sse", "-ffp-contract=off", "-fno-fast-math", "-mfma"),
        driver_name="f16_flt_eval_sse",
    )
    ctx.assert_rc(res, 0, "FLT_EVAL_METHOD==0 / FP_CONTRACT OFF witness failed")


@register_test(
    "F16_T1_04_objdump_zero_panic_bounds_check_hot_loops",
    1,
    ("F16",),
    "objdump -d on verified Q1/Q2/Q3 hot kernel artifacts shows 0 panic_bounds_check calls",
)
def test_f16_t1_04_objdump_zero_panic_bounds_check_hot_loops(ctx: TestContext) -> None:
    objdump = ctx.require_tool("objdump")
    targets = _find_q_verus_files(
        ctx,
        (
            ctx.paths.rust_dir / "src" / "verified",
            ctx.paths.rust_dir / "src" / "verified_fp",
            ctx.paths.proofs_dir / "verus",
        ),
        r"(simd_i32|simd_f32|verified_fp|fft|mdct|ola|q2|q3)",
        "F16 hot loops",
    )
    artifacts = _verus_compile_targets(ctx, targets, ctx.subtmp("f16_hot"), "F16 hot loops")
    for art in artifacts:
        res = ctx.run([str(objdump), "-d", "-r", "-C", str(art)])
        ctx.assert_rc(res, 0, f"objdump -d failed on {art}")
        stats = analyze_objdump_disasm(res.stdout_text)
        ctx.assert_gt(stats["instruction_count"], 0, f"Empty disassembly for {art}")
        ctx.assert_eq(
            stats["panic_bounds_checks"],
            0,
            f"Found panic_bounds_check in hot kernel {art}: {stats['panic_bounds_lines'][:5]}",
        )


@register_test(
    "F16_T1_05_objdump_exact_fma_and_no_constprop",
    1,
    ("F16",),
    "objdump -d on Q3 AVX2+FMA verified kernels shows non-zero FMA ops and zero .constprop symbols",
)
def test_f16_t1_05_objdump_exact_fma_and_no_constprop(ctx: TestContext) -> None:
    objdump = ctx.require_tool("objdump")
    targets = _find_q_verus_files(
        ctx,
        (ctx.paths.rust_dir / "src" / "verified_fp", ctx.paths.proofs_dir / "verus"),
        r"(verified_fp|simd_f32|q3|fft|mdct|ola)",
        "F16 FMA/constprop",
    )
    artifacts = _verus_compile_targets(ctx, targets, ctx.subtmp("f16_fma_cp"), "F16 FMA/constprop")
    total_fma = 0
    for art in artifacts:
        res = ctx.run([str(objdump), "-d", "-r", "-C", str(art)])
        ctx.assert_rc(res, 0, f"objdump -d failed on {art}")
        stats = analyze_objdump_disasm(res.stdout_text)
        ctx.assert_eq(
            stats["constprop_count"],
            0,
            f"Unexpected .constprop symbols in {art}: {stats['constprop_symbols'][:5]}",
        )
        total_fma += stats["fma_ops"]
    ctx.assert_gt(total_fma, 0, "Expected non-zero packed FMA instructions in Q3 kernels")


@register_test(
    "F16_T2_01_mxcsr_ftz_daz_corruption_detected",
    2,
    ("F16",),
    "Intentionally setting MXCSR FTZ/DAZ (0x9fc0) is detected by MXCSR contract witness (exits non-zero)",
)
def test_f16_t2_01_mxcsr_ftz_daz_corruption_detected(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include <xmmintrin.h>
#include "opus.h"

int main(void) {
    _mm_setcsr(0x9fc0u); /* Enable FTZ (bit 15) + DAZ (bit 6) */
    unsigned int mx = _mm_getcsr() & 0x9fc0u;
    if (mx != 0x1f80u) {
        fprintf(stderr, "Detected corrupted MXCSR: 0x%04x != 0x1f80\n", mx);
        return 42;
    }
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f16_mxcsr_corrupt")
    ctx.assert_rc(res, 42, "MXCSR corruption witness must detect FTZ/DAZ and exit 42")


@register_test(
    "F16_T2_02_fast_math_flags_absent_in_manifests_and_scripts",
    2,
    ("F16",),
    "Zero -ffast-math, -Ofast, -funsafe-math-optimizations, fadd_fast, fmul_fast in manifests/scripts",
)
def test_f16_t2_02_fast_math_flags_absent_in_manifests_and_scripts(ctx: TestContext) -> None:
    root = ctx.paths.repo_root
    ctx.require_file(root / "Cargo.toml", "root Cargo.toml")
    targets: list[Path] = [root / "Cargo.toml"]
    for rel in ("rust/Cargo.toml", ".cargo/config.toml", "scripts/ci_tier1.sh", "scripts/ci_tier2.sh"):
        p = root / rel
        if p.is_file():
            targets.append(p)
    if (root / "crates").is_dir():
        targets.extend(sorted((root / "crates").glob("*/Cargo.toml")))

    hits = scan_forbidden_patterns(
        targets,
        [r"-ffast-math\b", r"-Ofast\b", r"-funsafe-math-optimizations\b", r"\bfadd_fast\b", r"\bfmul_fast\b"],
        ignore_comments=True,
    )
    # Exclude lines that are explicitly `-fno-fast-math` or grep checks for forbidden flags
    real_hits = [
        h for h in hits
        if "-fno-fast-math" not in h[2] and "grep" not in h[2] and "rg " not in h[2]
    ]
    ctx.assert_eq(real_hits, [], f"Forbidden fast-math flags found: {real_hits}")


@register_test(
    "F16_T2_03_c_ref_uses_fp_contract_off",
    2,
    ("F16",),
    "C reference build scripts explicitly pass -ffp-contract=off and -fno-fast-math",
)
def test_f16_t2_03_c_ref_uses_fp_contract_off(ctx: TestContext) -> None:
    search_dirs = [ctx.paths.repo_root / "tools" / "reference", ctx.paths.scripts_dir]
    script_files: list[Path] = []
    for d in search_dirs:
        if d.is_dir():
            for ext in ("*.sh", "Makefile", "CMakeLists.txt", "*.py"):
                script_files.extend(sorted(d.rglob(ext)))
    ctx.assert_true(bool(script_files), "No C reference build scripts found under tools/reference/ or scripts/")
    corpus = "\n".join(p.read_text(encoding="utf-8", errors="replace") for p in script_files)
    ctx.assert_contains("-ffp-contract=off", corpus, "C reference build scripts must pass -ffp-contract=off")
    ctx.assert_contains("-fno-fast-math", corpus, "C reference build scripts must pass -fno-fast-math")


@register_test(
    "F16_T2_04_disassembly_gate_catches_bounds_check",
    2,
    ("F16",),
    "scripts/ci_tier1.sh actively enforces an objdump panic_bounds_check gate AND analyze_objdump_disasm detects unelided panic_bounds_check",
)
def test_f16_t2_04_disassembly_gate_catches_bounds_check(ctx: TestContext) -> None:
    # First require scripts/ci_tier1.sh to exist and actively enforce an objdump + panic_bounds_check gate
    # so this test cannot pass vacuously on an empty repository.
    ci1 = ctx.require_file(ctx.paths.scripts_dir / "ci_tier1.sh", "scripts/ci_tier1.sh")
    active_lines = [
        ln.split("#", 1)[0].strip()
        for ln in ci1.read_text(encoding="utf-8").splitlines()
        if ln.split("#", 1)[0].strip()
    ]
    active_text = "\n".join(active_lines)
    ctx.assert_true(
        re.search(r"\bobjdump\b", active_text, re.IGNORECASE) is not None,
        "scripts/ci_tier1.sh must actively invoke objdump disassembly gate (non-comment)",
    )
    ctx.assert_true(
        re.search(r"panic_bounds_check", active_text) is not None,
        "scripts/ci_tier1.sh must actively check for panic_bounds_check in objdump disassembly",
    )
    ctx.assert_not_contains(
        "|| true",
        active_text,
        "scripts/ci_tier1.sh must not bypass objdump/bounds-check gate failures with '|| true'",
    )

    rustc = ctx.require_tool("rustc")
    objdump = ctx.require_tool("objdump")
    work = ctx.subtmp("bad_bounds")
    src = work / "bad.rs"
    obj = work / "bad.o"
    src.write_text(
        '#[no_mangle]\npub extern "C" fn bad_bounds(s: *const f32, n: usize, i: usize) -> f32 {\n'
        "    unsafe { core::slice::from_raw_parts(s, n)[i] }\n"
        "}\n",
        encoding="utf-8",
    )
    res_c = ctx.run([str(rustc), "--crate-type=lib", "-C", "opt-level=3", "--emit=obj", str(src), "-o", str(obj)])
    ctx.assert_rc(res_c, 0, "rustc failed to compile bad_bounds.rs")
    res_d = ctx.run([str(objdump), "-d", "-r", "-C", str(obj)])
    ctx.assert_rc(res_d, 0, "objdump -d failed on bad.o")
    stats = analyze_objdump_disasm(res_d.stdout_text, symbol_filter="bad_bounds")
    ctx.assert_ge(
        stats["panic_bounds_checks"],
        1,
        f"Disassembly gate failed to detect panic_bounds_check in bad_bounds:\n{res_d.stdout_text}",
    )


@register_test(
    "F16_T2_05_no_x87_instructions_in_fp_kernels",
    2,
    ("F16",),
    "objdump -d on compiled Q3 FP kernels and libopus_rs shows 0 x87 floating-point instructions",
)
def test_f16_t2_05_no_x87_instructions_in_fp_kernels(ctx: TestContext) -> None:
    objdump = ctx.require_tool("objdump")
    targets = _find_q_verus_files(
        ctx,
        (ctx.paths.rust_dir / "src" / "verified_fp", ctx.paths.proofs_dir / "verus"),
        r"(verified_fp|simd_f32|q3|fft|mdct|ola)",
        "F16 no-x87",
    )
    artifacts = _verus_compile_targets(ctx, targets, ctx.subtmp("f16_nox87"), "F16 no-x87")
    for art in artifacts:
        res = ctx.run([str(objdump), "-d", "-r", "-C", str(art)])
        ctx.assert_rc(res, 0, f"objdump -d failed on {art}")
        stats = analyze_objdump_disasm(res.stdout_text)
        ctx.assert_gt(stats["instruction_count"], 0, f"Empty disassembly for {art}")
        ctx.assert_eq(
            stats["x87_ops"],
            0,
            f"Forbidden x87 instructions found in {art}: {stats['x87_by_mnemonic']}",
        )
