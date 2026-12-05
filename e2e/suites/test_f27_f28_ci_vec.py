"""Opaque-box E2E tests for F27–F28 (Option R1 2-Tier CI gates, anti-cheat mutations, RFC 8251 & C interop).

Covers:
- F27: Option R1 2-Tier CI & Anti-Cheat Gates (5 T1 + 5 T2; T1_03 slow_lean=True)
- F28: RFC 8251 Vectors, Paired Benchmarks & C Interop (5 T1 + 5 T2)
Total: 20 tests (10 Tier 1 + 10 Tier 2).

Anti-cheat note: upstream `tests/run_vectors.sh:57` silently exits 0 if VECTOR_PATH is absent.
All F28 vector tests explicitly require all 12 testvector{01..12}.{bit,dec,m.dec} files with
non-zero byte sizes and verify actual `opus_compare` "Opus quality metric:" lines across runs.
"""

from __future__ import annotations

import json
import os
import re
import struct
from pathlib import Path

from e2e.lib import ogg_opus, pcm
from e2e.lib.harness import TestContext, register_test
from e2e.lib.probes import (
    compile_and_run_c_driver,
    parse_opus_compare_or_fail,
    run_audit_on_mutated_copy,
    run_external_rust_probe,
    run_opus_compare,
    run_opus_compare_rfc8251,
)

# Standalone C .bit decoder driver linked strictly against Rust libopus_rs.so.
# Matches upstream src/opus_demo.c:1166-1296 framing and strict range-coder mismatch exit(1).
_RUST_BIT_DECODER_C = r"""
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "opus.h"

static int read_be32(FILE *f, uint32_t *out) {
    unsigned char b[4];
    size_t n = fread(b, 1, 4, f);
    if (n == 0) return 0;
    if (n != 4) return -1;
    *out = ((uint32_t)b[0] << 24) | ((uint32_t)b[1] << 16) | ((uint32_t)b[2] << 8) | (uint32_t)b[3];
    return 1;
}

int main(int argc, char **argv) {
    /* Usage: bit_dec <rate> <channels> <ignore_ext:0|1> <in.bit> <out.pcm> */
    if (argc != 6) {
        fprintf(stderr, "usage: %s <rate> <ch> <ign_ext> <in.bit> <out.pcm>\n", argv[0]);
        return 2;
    }
    int rate = atoi(argv[1]);
    int ch = atoi(argv[2]);
    int ign_ext = atoi(argv[3]);
    FILE *fin = fopen(argv[4], "rb");
    FILE *fout = fopen(argv[5], "wb");
    if (!fin || !fout) {
        fprintf(stderr, "failed to open input/output file\n");
        return 3;
    }

    int err = 0;
    OpusDecoder *dec = opus_decoder_create(rate, ch, &err);
    if (!dec || err != OPUS_OK) {
        fprintf(stderr, "opus_decoder_create(%d, %d) failed: %d\n", rate, ch, err);
        fclose(fin); fclose(fout);
        return 4;
    }
    if (ign_ext) {
        if (opus_decoder_ctl(dec, OPUS_SET_IGNORE_EXTENSIONS(1)) != OPUS_OK) {
            fprintf(stderr, "OPUS_SET_IGNORE_EXTENSIONS(1) failed\n");
            opus_decoder_destroy(dec); fclose(fin); fclose(fout);
            return 5;
        }
    }

    const int max_frame = rate * 120 / 1000;
    unsigned char *pkt = (unsigned char *)malloc(65536);
    opus_int16 *pcm = (opus_int16 *)malloc((size_t)(max_frame * ch) * sizeof(opus_int16));
    unsigned char *le_buf = (unsigned char *)malloc((size_t)(max_frame * ch) * 2);
    if (!pkt || !pcm || !le_buf) return 6;

    int lost_prev = 1;
    int frame_idx = 0;
    int last_ns = rate * 20 / 1000;
    while (1) {
        uint32_t pkt_len = 0, enc_rng = 0;
        int r1 = read_be32(fin, &pkt_len);
        if (r1 == 0) break;
        if (r1 < 0) {
            fprintf(stderr, "truncated packet length header at frame %d\n", frame_idx);
            free(pkt); free(pcm); free(le_buf); opus_decoder_destroy(dec); fclose(fin); fclose(fout);
            return 7;
        }
        int r2 = read_be32(fin, &enc_rng);
        if (r2 <= 0) {
            fprintf(stderr, "truncated final_range header at frame %d\n", frame_idx);
            free(pkt); free(pcm); free(le_buf); opus_decoder_destroy(dec); fclose(fin); fclose(fout);
            return 8;
        }
        if (pkt_len > 65536) {
            fprintf(stderr, "packet too large (%u) at frame %d\n", pkt_len, frame_idx);
            free(pkt); free(pcm); free(le_buf); opus_decoder_destroy(dec); fclose(fin); fclose(fout);
            return 9;
        }
        if (pkt_len > 0 && fread(pkt, 1, pkt_len, fin) != pkt_len) {
            fprintf(stderr, "truncated packet payload at frame %d (expected %u)\n", frame_idx, pkt_len);
            free(pkt); free(pcm); free(le_buf); opus_decoder_destroy(dec); fclose(fin); fclose(fout);
            return 10;
        }

        int lost = (pkt_len == 0);
        int ns;
        if (lost) {
            opus_decoder_ctl(dec, OPUS_GET_LAST_PACKET_DURATION(&last_ns));
            if (last_ns <= 0) last_ns = rate * 20 / 1000;
            ns = opus_decode(dec, NULL, 0, pcm, last_ns, 0);
        } else {
            ns = opus_decode(dec, pkt, (opus_int32)pkt_len, pcm, max_frame, 0);
        }
        if (ns <= 0) {
            fprintf(stderr, "opus_decode failed at frame %d: %d\n", frame_idx, ns);
            free(pkt); free(pcm); free(le_buf); opus_decoder_destroy(dec); fclose(fin); fclose(fout);
            return 11;
        }
        opus_uint32 dec_rng = 0;
        opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&dec_rng));
        if (enc_rng != 0 && !lost && !lost_prev && dec_rng != enc_rng) {
            fprintf(stderr, "Error: Range coder state mismatch between encoder and decoder in frame %d: enc=0x%08x dec=0x%08x\n",
                    frame_idx, enc_rng, dec_rng);
            free(pkt); free(pcm); free(le_buf); opus_decoder_destroy(dec); fclose(fin); fclose(fout);
            return 1;
        }
        lost_prev = lost;
        for (int i = 0; i < ns * ch; i++) {
            uint16_t u = (uint16_t)pcm[i];
            le_buf[2 * i] = (unsigned char)(u & 0xFF);
            le_buf[2 * i + 1] = (unsigned char)((u >> 8) & 0xFF);
        }
        fwrite(le_buf, 1, (size_t)(ns * ch) * 2, fout);
        frame_idx++;
    }

    free(pkt); free(pcm); free(le_buf);
    opus_decoder_destroy(dec);
    fclose(fin); fclose(fout);
    printf("DECODED_FRAMES=%d\n", frame_idx);
    return 0;
}
"""


def _verify_rfc8251_vector_dir(ctx: TestContext, vdir: Path) -> list[tuple[Path, Path, Path]]:
    """Strictly verify all 12 RFC 8251 testvector{01..12}.{bit,dec,m.dec} exist & non-empty."""
    ctx.assert_true(vdir.is_dir(), f"Missing RFC 8251 vector directory: {vdir}")
    triplets: list[tuple[Path, Path, Path]] = []
    for i in range(1, 13):
        stem = f"testvector{i:02d}"
        bit_p = ctx.require_file(vdir / f"{stem}.bit", f"{stem}.bit")
        dec_s = ctx.require_file(vdir / f"{stem}.dec", f"{stem}.dec")
        dec_m = ctx.require_file(vdir / f"{stem}m.dec", f"{stem}m.dec")
        triplets.append((bit_p, dec_s, dec_m))
    ctx.assert_eq(len(triplets), 12, "Must have all 12 RFC 8251 testvector triplets")
    return triplets


def _build_rust_bit_decoder(ctx: TestContext, name: str = "rust_bit_dec") -> Path:
    """Compile the C .bit decoder driver linked strictly against Rust libopus_rs.so."""
    # Compile via compile_and_run_c_driver with no args just to build, or compile directly using its output path.
    # Running with --help/0 args prints usage (rc=2) while compiling the executable cleanly in ctx.subtmp(name).
    res = compile_and_run_c_driver(ctx, _RUST_BIT_DECODER_C, driver_name=name)
    # No-arg run returns rc=2 (usage); verify binary exists and is executable
    bin_path = ctx.tmp_dir / name / name
    ctx.assert_true(bin_path.is_file() and os.access(bin_path, os.X_OK), f"Built bit decoder missing at {bin_path}")
    ctx.assert_eq(res.returncode, 2, "Expected usage exit code 2 on 0-arg invocation")
    return bin_path


def _run_bit_decoder(ctx: TestContext, bin_path: Path, rate: int, ch: int, ign_ext: int, bit_in: Path, pcm_out: Path):
    env = {"LD_LIBRARY_PATH": f"{ctx.paths.rust_bin_dir}:{os.environ.get('LD_LIBRARY_PATH', '')}"}
    return ctx.run(
        [str(bin_path), str(rate), str(ch), str(ign_ext), str(bit_in), str(pcm_out)],
        env=env,
    )


def _find_first_file(ctx: TestContext, dirs: tuple[Path, ...], suffix: str, label: str) -> Path:
    for d in dirs:
        if not d.is_dir():
            continue
        for p in sorted(d.rglob(f"*{suffix}")):
            if ".lake" in p.parts or p.name in ("mod.rs", "lakefile.lean"):
                continue
            return p
    ctx.fail(f"No *{suffix} file found for {label} under {[str(d) for d in dirs]}")


# ======================================================================
# F27 — Option R1 2-Tier CI & Anti-Cheat Gates
# ======================================================================


@register_test(
    "F27_T1_01_scripts_exist_and_executable",
    1,
    ("F27",),
    "ci_tier1.sh, ci_tier2.sh, and audit_option_r1.sh exist, are +x, use set -euo pipefail, and pass bash -n",
)
def test_f27_t1_01_scripts_exist_and_executable(ctx: TestContext) -> None:
    bash = ctx.require_tool("bash")
    for name in ("ci_tier1.sh", "ci_tier2.sh", "audit_option_r1.sh"):
        p = ctx.require_file(ctx.paths.scripts_dir / name, f"scripts/{name}")
        ctx.assert_true(os.access(p, os.X_OK), f"scripts/{name} must be executable (+x)")
        txt = p.read_text(encoding="utf-8")
        first_line = txt.splitlines()[0] if txt.splitlines() else ""
        ctx.assert_true(first_line.startswith("#!"), f"scripts/{name} missing shebang")
        ctx.assert_contains("set -euo pipefail", txt, f"scripts/{name} must use `set -euo pipefail`")
        res = ctx.run([str(bash), "-n", str(p)])
        ctx.assert_rc(res, 0, f"bash -n syntax check failed on scripts/{name}")


@register_test(
    "F27_T1_02_ci_tier1_passes",
    1,
    ("F27",),
    "scripts/ci_tier1.sh exits 0 and runs Verus, Gappa, objdump, MXCSR/numerical contracts, and tests",
)
def test_f27_t1_02_ci_tier1_passes(ctx: TestContext) -> None:
    script = ctx.require_file(ctx.paths.scripts_dir / "ci_tier1.sh", "scripts/ci_tier1.sh")
    ctx.assert_true(os.access(script, os.X_OK), "scripts/ci_tier1.sh is not executable")
    res = ctx.run([str(script)], cwd=ctx.paths.repo_root, timeout=max(ctx.timeout, 300.0))
    ctx.assert_rc(res, 0, "scripts/ci_tier1.sh failed")
    out_lower = res.combined_text.lower()
    for keyword in ("verus", "gappa", "objdump"):
        ctx.assert_in(
            keyword,
            out_lower,
            f"ci_tier1.sh output must confirm {keyword!r} gate actually executed",
        )


@register_test(
    "F27_T1_03_ci_tier2_passes",
    1,
    ("F27",),
    "scripts/ci_tier2.sh exits 0 and verifies lake build, #print axioms (3 axioms), and hex-table sync",
    slow_lean=True,
)
def test_f27_t1_03_ci_tier2_passes(ctx: TestContext) -> None:
    script = ctx.require_file(ctx.paths.scripts_dir / "ci_tier2.sh", "scripts/ci_tier2.sh")
    ctx.assert_true(os.access(script, os.X_OK), "scripts/ci_tier2.sh is not executable")
    res = ctx.run([str(script)], cwd=ctx.paths.repo_root, timeout=max(ctx.timeout, 600.0))
    ctx.assert_rc(res, 0, "scripts/ci_tier2.sh failed")
    out_lower = res.combined_text.lower()
    ctx.assert_true(
        "axiom" in out_lower or "propext" in out_lower,
        "ci_tier2.sh output must confirm Lean #print axioms verification ran",
    )
    ctx.assert_true(
        "hex" in out_lower or "from_bits" in out_lower or "table" in out_lower,
        "ci_tier2.sh output must confirm Rust<->Lean hex constant sync ran",
    )


@register_test(
    "F27_T1_04_audit_option_r1_passes",
    1,
    ("F27",),
    "scripts/audit_option_r1.sh exits 0 on clean repo confirming zero escapes and strict TCB isolation",
)
def test_f27_t1_04_audit_option_r1_passes(ctx: TestContext) -> None:
    script = ctx.require_file(ctx.paths.scripts_dir / "audit_option_r1.sh", "scripts/audit_option_r1.sh")
    ctx.assert_true(os.access(script, os.X_OK), "scripts/audit_option_r1.sh is not executable")
    res = ctx.run(
        [str(script), str(ctx.paths.repo_root)],
        cwd=ctx.paths.repo_root,
        env={"OPUS_RS_ROOT": str(ctx.paths.repo_root)},
    )
    ctx.assert_rc(res, 0, "scripts/audit_option_r1.sh failed on live repo")
    out_text = res.combined_text.strip()
    ctx.assert_true(
        bool(out_text),
        "scripts/audit_option_r1.sh produced empty output (possible bare exit-0 stub)",
    )
    out_lower = out_text.lower()
    audit_subject_markers = ("audit", "sorry", "admit", "assume", "unsafe", "external_body", "tcb")
    ctx.assert_true(
        any(tok in out_lower for tok in audit_subject_markers),
        f"audit_option_r1.sh output missing Option R1 audit summary markers ({audit_subject_markers}):\n{out_text}",
    )
    audit_status_markers = ("pass", "ok", "clean", "verified", "0 violation", "0 hit")
    ctx.assert_true(
        any(tok in out_lower for tok in audit_status_markers),
        f"audit_option_r1.sh output missing explicit pass/clean status marker:\n{out_text}",
    )


@register_test(
    "F27_T1_05_tier1_runtime_budget_reasonable",
    1,
    ("F27",),
    "Warm-cache scripts/ci_tier1.sh completes cleanly within budget without hanging",
)
def test_f27_t1_05_tier1_runtime_budget_reasonable(ctx: TestContext) -> None:
    script = ctx.require_file(ctx.paths.scripts_dir / "ci_tier1.sh", "scripts/ci_tier1.sh")
    res = ctx.run([str(script)], cwd=ctx.paths.repo_root, timeout=max(ctx.timeout, 180.0))
    ctx.assert_rc(res, 0, "Warm-cache scripts/ci_tier1.sh failed")
    out_lower = res.combined_text.lower()
    for keyword in ("verus", "gappa", "objdump"):
        ctx.assert_in(
            keyword,
            out_lower,
            f"ci_tier1.sh output must confirm {keyword!r} gate actually executed (rejects bare exit-0 stubs)",
        )
    ctx.log(f"ci_tier1.sh warm-cache wall time: {res.elapsed_s:.2f}s")
    ctx.assert_lt(res.elapsed_s, 180.0, f"ci_tier1.sh took {res.elapsed_s:.2f}s (exceeded 180s budget)")


@register_test(
    "F27_T2_01_audit_catches_injected_assume_in_rust",
    2,
    ("F27",),
    "Injecting `assume(false);` into a copied Rust file causes audit_option_r1.sh to fail non-zero",
)
def test_f27_t2_01_audit_catches_injected_assume_in_rust(ctx: TestContext) -> None:
    target = _find_first_file(
        ctx, (ctx.paths.rust_dir / "src" / "verified", ctx.paths.rust_dir / "src"), ".rs", "assume injection"
    )
    rel = target.relative_to(ctx.paths.repo_root).as_posix()
    res = run_audit_on_mutated_copy(
        ctx,
        rel,
        lambda s: s + "\nfn injected_cheat() { assume(false); }\n",
        copy_name="f27_mut_assume",
    )
    ctx.assert_rc_nonzero(res, f"audit_option_r1.sh MUST fail on injected `assume(false)` in {rel}")


@register_test(
    "F27_T2_02_audit_catches_injected_sorry_in_lean",
    2,
    ("F27",),
    "Injecting `sorry` into a copied Lean proof file causes audit_option_r1.sh to fail non-zero",
)
def test_f27_t2_02_audit_catches_injected_sorry_in_lean(ctx: TestContext) -> None:
    target = _find_first_file(ctx, (ctx.paths.proofs_dir / "lean",), ".lean", "sorry injection")
    rel = target.relative_to(ctx.paths.repo_root).as_posix()
    res = run_audit_on_mutated_copy(
        ctx,
        rel,
        lambda s: s + "\ntheorem injected_sorry_cheat : False := by sorry\n",
        copy_name="f27_mut_sorry",
    )
    ctx.assert_rc_nonzero(res, f"audit_option_r1.sh MUST fail on injected `sorry` in {rel}")


@register_test(
    "F27_T2_03_audit_catches_unsafe_outside_tcb",
    2,
    ("F27",),
    "Injecting `unsafe {}` into rust/src/packet.rs (outside TCB) causes audit_option_r1.sh to fail",
)
def test_f27_t2_03_audit_catches_unsafe_outside_tcb(ctx: TestContext) -> None:
    pkt = ctx.paths.rust_dir / "src" / "packet.rs"
    if not pkt.is_file():
        pkt = _find_first_file(ctx, (ctx.paths.crates_dir / "ogg-core" / "src", ctx.paths.rust_dir / "src"), ".rs", "unsafe outside TCB")
    rel = pkt.relative_to(ctx.paths.repo_root).as_posix()
    res = run_audit_on_mutated_copy(
        ctx,
        rel,
        lambda s: s + "\nfn injected_unsafe_violation() { unsafe {} }\n",
        copy_name="f27_mut_unsafe",
    )
    ctx.assert_rc_nonzero(res, f"audit_option_r1.sh MUST fail on injected `unsafe` in {rel}")


@register_test(
    "F27_T2_04_audit_catches_external_body_outside_tcb",
    2,
    ("F27",),
    "Injecting #[verifier::external_body] outside TCB causes audit_option_r1.sh to fail",
)
def test_f27_t2_04_audit_catches_external_body_outside_tcb(ctx: TestContext) -> None:
    target = _find_first_file(
        ctx, (ctx.paths.rust_dir / "src" / "verified", ctx.paths.proofs_dir / "verus"), ".rs", "external_body injection"
    )
    rel = target.relative_to(ctx.paths.repo_root).as_posix()
    res = run_audit_on_mutated_copy(
        ctx,
        rel,
        lambda s: s + "\n#[verifier::external_body]\nfn injected_ext_body() {}\n",
        copy_name="f27_mut_extbody",
    )
    ctx.assert_rc_nonzero(res, f"audit_option_r1.sh MUST fail on injected `external_body` in {rel}")


@register_test(
    "F27_T2_05_audit_catches_admit_in_verus",
    2,
    ("F27",),
    "Injecting `admit();` into a Verus proof file causes audit_option_r1.sh to fail",
)
def test_f27_t2_05_audit_catches_admit_in_verus(ctx: TestContext) -> None:
    target = _find_first_file(
        ctx, (ctx.paths.proofs_dir / "verus", ctx.paths.rust_dir / "src" / "verified"), ".rs", "admit injection"
    )
    rel = target.relative_to(ctx.paths.repo_root).as_posix()
    res = run_audit_on_mutated_copy(
        ctx,
        rel,
        lambda s: s + "\nfn injected_admit_cheat() { admit(); }\n",
        copy_name="f27_mut_admit",
    )
    ctx.assert_rc_nonzero(res, f"audit_option_r1.sh MUST fail on injected `admit()` in {rel}")


# ======================================================================
# F28 — RFC 8251 Vectors, Paired Benchmarks & C Interop
# ======================================================================


@register_test(
    "F28_T1_01_rfc8251_all_12_vectors_48khz_mono_stereo",
    1,
    ("F28",),
    "All 12 RFC 8251 vectors at 48kHz mono & stereo (24 runs) pass bit-exact final_range and opus_compare Q >= 0.0%",
)
def test_f28_t1_01_rfc8251_all_12_vectors_48khz_mono_stereo(ctx: TestContext) -> None:
    triplets = _verify_rfc8251_vector_dir(ctx, ctx.paths.vectors_dir)
    dec_bin = _build_rust_bit_decoder(ctx, "f28_dec_48k")

    runs = 0
    for idx, (bit_p, dec_primary, dec_alt) in enumerate(triplets, start=1):
        for ch, stereo in ((1, False), (2, True)):
            out_pcm = ctx.tmp_dir / f"v{idx:02d}_48k_ch{ch}.pcm"
            res = _run_bit_decoder(ctx, dec_bin, 48000, ch, 1, bit_p, out_pcm)
            ctx.assert_rc(res, 0, f"Rust decode failed on {bit_p.name} 48kHz ch={ch}")
            ctx.assert_contains("DECODED_FRAMES=", res.stdout_text)
            q_val, _err, matched_ref = run_opus_compare_rfc8251(
                ctx,
                dec_primary,
                dec_alt,
                out_pcm,
                stereo=stereo,
                rate=48000,
                min_q=0.0,
            )
            ctx.log(f"{bit_p.name} 48000Hz ch={ch}: Q={q_val:.1f}% ({matched_ref})")
            runs += 1
    ctx.assert_eq(runs, 24, "Expected exactly 24 decoded & compared 48kHz runs")


@register_test(
    "F28_T1_02_rfc8251_all_5_rates_matrix_120_runs",
    1,
    ("F28",),
    "Full 120-run RFC 8251 matrix (12 vectors x 5 rates x mono/stereo) passes bit-exact final_range and Q >= 0.0%",
)
def test_f28_t1_02_rfc8251_all_5_rates_matrix_120_runs(ctx: TestContext) -> None:
    triplets = _verify_rfc8251_vector_dir(ctx, ctx.paths.vectors_dir)
    dec_bin = _build_rust_bit_decoder(ctx, "f28_dec_120")

    rates = (8000, 12000, 16000, 24000, 48000)
    total_runs = 0
    for idx, (bit_p, dec_primary, dec_alt) in enumerate(triplets, start=1):
        for rate in rates:
            for ch, stereo in ((1, False), (2, True)):
                out_pcm = ctx.tmp_dir / f"v{idx:02d}_{rate}_ch{ch}.pcm"
                res = _run_bit_decoder(ctx, dec_bin, rate, ch, 1, bit_p, out_pcm)
                ctx.assert_rc(res, 0, f"Rust decode failed on {bit_p.name} {rate}Hz ch={ch}")
                run_opus_compare_rfc8251(
                    ctx,
                    dec_primary,
                    dec_alt,
                    out_pcm,
                    stereo=stereo,
                    rate=rate,
                    min_q=0.0,
                )
                total_runs += 1
                # Remove intermediate PCM promptly to keep sandbox disk footprint small
                out_pcm.unlink(missing_ok=True)
    ctx.assert_eq(total_runs, 120, f"Expected strictly 120 RFC 8251 passes, got {total_runs}")


@register_test(
    "F28_T1_03_bidirectional_c_vs_rust_codec_interop",
    1,
    ("F28",),
    "Bidirectional Rust->C opus_demo and C opus_demo->Rust interop matches final_range & opus_compare Q >= 80%",
)
def test_f28_t1_03_bidirectional_c_vs_rust_codec_interop(ctx: TestContext) -> None:
    c_opus_demo = ctx.require_bin("opus_demo", from_c_ref=True)
    rust_bit_dec = _build_rust_bit_decoder(ctx, "f28_interop_rdec")

    # Build a tiny Rust-linked .bit encoder driver matching opus_demo.c .bit format
    rust_enc_c = r"""
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include "opus.h"

static void write_be32(FILE *f, uint32_t v) {
    unsigned char b[4] = {
        (unsigned char)(v >> 24), (unsigned char)(v >> 16),
        (unsigned char)(v >> 8), (unsigned char)(v & 0xFF)
    };
    fwrite(b, 1, 4, f);
}

int main(int argc, char **argv) {
    /* rust_bit_enc <app:voip|audio|lowdelay> <ch> <bitrate> <fs> <in.pcm> <out.bit> */
    if (argc != 7) return 2;
    int app = OPUS_APPLICATION_AUDIO;
    if (argv[1][0] == 'v') app = OPUS_APPLICATION_VOIP;
    else if (argv[1][0] == 'l') app = OPUS_APPLICATION_RESTRICTED_LOWDELAY;
    int ch = atoi(argv[2]);
    int br = atoi(argv[3]);
    int fs = atoi(argv[4]);
    FILE *fin = fopen(argv[5], "rb");
    FILE *fout = fopen(argv[6], "wb");
    if (!fin || !fout) return 3;

    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, ch, app, &err);
    if (!enc || err != OPUS_OK) return 4;
    opus_encoder_ctl(enc, OPUS_SET_BITRATE(br));

    opus_int16 *in = (opus_int16 *)malloc((size_t)(fs * ch) * sizeof(opus_int16));
    unsigned char *raw = (unsigned char *)malloc((size_t)(fs * ch) * 2);
    unsigned char pkt[4000];
    while (fread(raw, 1, (size_t)(fs * ch) * 2, fin) == (size_t)(fs * ch) * 2) {
        for (int i = 0; i < fs * ch; i++) {
            in[i] = (opus_int16)((uint16_t)raw[2 * i] | ((uint16_t)raw[2 * i + 1] << 8));
        }
        int nb = opus_encode(enc, in, fs, pkt, sizeof(pkt));
        if (nb <= 0) return 5;
        opus_uint32 rng = 0;
        opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE(&rng));
        write_be32(fout, (uint32_t)nb);
        write_be32(fout, rng);
        fwrite(pkt, 1, (size_t)nb, fout);
    }
    free(in); free(raw);
    opus_encoder_destroy(enc);
    fclose(fin); fclose(fout);
    return 0;
}
"""
    res_build = compile_and_run_c_driver(ctx, rust_enc_c, driver_name="f28_interop_renc")
    ctx.assert_eq(res_build.returncode, 2)
    rust_bit_enc = ctx.tmp_dir / "f28_interop_renc" / "f28_interop_renc"

    # Generate 1 second (48000 frames) of 48kHz stereo & mono chord audio
    samples_st = pcm.gen_chord(48000, 48000, channels=2, amp=0.5)
    pcm_st = ctx.tmp_dir / "in_st.pcm"
    pcm_st.write_bytes(pcm.pack_pcm(samples_st, 16, False, "<"))

    samples_mo = pcm.gen_chord(48000, 48000, channels=1, amp=0.5)
    pcm_mo = ctx.tmp_dir / "in_mo.pcm"
    pcm_mo.write_bytes(pcm.pack_pcm(samples_mo, 16, False, "<"))

    env = {"LD_LIBRARY_PATH": f"{ctx.paths.rust_bin_dir}:{os.environ.get('LD_LIBRARY_PATH', '')}"}
    cases = [
        ("voip", "voip", 1, 24000, 960, "20", pcm_mo, False),
        ("audio", "audio", 2, 128000, 960, "20", pcm_st, True),
        ("lowdelay", "restricted-lowdelay", 2, 64000, 480, "10", pcm_st, True),
    ]
    for r_app, c_app, ch, br, fs, ms_str, in_pcm, is_stereo in cases:
        # Direction A: Rust encode -> C opus_demo decode (verifies bit-exact final_range!)
        r_bit = ctx.tmp_dir / f"r2c_{r_app}.bit"
        c_dec_pcm = ctx.tmp_dir / f"r2c_{r_app}_cdec.pcm"
        r_dec_pcm = ctx.tmp_dir / f"r2c_{r_app}_rdec.pcm"
        rc_re = ctx.run([str(rust_bit_enc), r_app, str(ch), str(br), str(fs), str(in_pcm), str(r_bit)], env=env)
        ctx.assert_rc(rc_re, 0, f"Rust encode failed for {r_app}")
        rc_cd = ctx.run([str(c_opus_demo), "-d", "48000", str(ch), str(r_bit), str(c_dec_pcm)])
        ctx.assert_rc(rc_cd, 0, f"C opus_demo decode of Rust bitstream failed (final_range mismatch?) for {r_app}")
        rc_rd = _run_bit_decoder(ctx, rust_bit_dec, 48000, ch, 1, r_bit, r_dec_pcm)
        ctx.assert_rc(rc_rd, 0, f"Rust decode of Rust bitstream failed for {r_app}")
        # Compare C-decoded vs Rust-decoded of the exact same Rust bitstream
        run_opus_compare(
            ctx,
            c_dec_pcm,
            r_dec_pcm,
            stereo=is_stereo,
            rate=48000,
            min_q=80.0,
            ref_is_mono=(ch == 1),
        )

        # Direction B: C opus_demo encode -> Rust decode (verifies bit-exact final_range!)
        c_bit = ctx.tmp_dir / f"c2r_{r_app}.bit"
        c2r_pcm = ctx.tmp_dir / f"c2r_{r_app}_rdec.pcm"
        c2c_pcm = ctx.tmp_dir / f"c2r_{r_app}_cdec.pcm"
        rc_ce = ctx.run([
            str(c_opus_demo), "-e", c_app, "48000", str(ch), str(br),
            "-framesize", ms_str, str(in_pcm), str(c_bit),
        ])
        ctx.assert_rc(rc_ce, 0, f"C opus_demo encode failed for {c_app}")
        rc_r2 = _run_bit_decoder(ctx, rust_bit_dec, 48000, ch, 1, c_bit, c2r_pcm)
        ctx.assert_rc(rc_r2, 0, f"Rust decode of C bitstream failed (final_range mismatch?) for {c_app}")
        rc_c2 = ctx.run([str(c_opus_demo), "-d", "48000", str(ch), str(c_bit), str(c2c_pcm)])
        ctx.assert_rc(rc_c2, 0, f"C decode of C bitstream failed for {c_app}")
        run_opus_compare(
            ctx,
            c2c_pcm,
            c2r_pcm,
            stereo=is_stereo,
            rate=48000,
            min_q=80.0,
            ref_is_mono=(ch == 1),
        )


@register_test(
    "F28_T1_04_paired_avx2_fma_benchmark_vs_c_ref",
    1,
    ("F28",),
    "Paired AVX2+FMA benchmark runs cleanly, reports positive numeric timing, and has no inner-loop black_box",
)
def test_f28_t1_04_paired_avx2_fma_benchmark_vs_c_ref(ctx: TestContext) -> None:
    bench_bin = ctx.require_bin("opus_rs_bench", from_c_ref=False)
    res = ctx.run([str(bench_bin)], cwd=ctx.paths.repo_root, timeout=max(ctx.timeout, 120.0))
    ctx.assert_rc(res, 0, "opus_rs_bench execution failed")
    # Verify positive numeric timing output (e.g. ns, us, ms, MB/s, x realtime)
    nums = [float(x) for x in re.findall(r"\b(\d+(?:\.\d+)?)\s*(?:ns|us|µs|ms|s|MB/s|x)\b", res.combined_text)]
    ctx.assert_true(
        any(n > 0.0 for n in nums),
        f"opus_rs_bench did not emit positive numeric benchmark timings:\n{res.combined_text}",
    )

    # Verify benchmark source contains no `black_box` inside an inner `for` / `while` loop
    bench_srcs = sorted((ctx.paths.rust_dir / "src" / "bin").glob("*bench*.rs"))
    ctx.assert_true(bool(bench_srcs), "Missing opus_rs_bench source under rust/src/bin/")
    for bs in bench_srcs:
        lines = bs.read_text(encoding="utf-8", errors="replace").splitlines()
        loop_depth = 0
        for ln_no, raw in enumerate(lines, start=1):
            code = raw.split("//", 1)[0]
            if re.search(r"\b(for|while|loop)\b", code):
                loop_depth += 1
            if loop_depth >= 2 and "black_box(" in code:
                ctx.fail(
                    f"Anti-pattern: black_box() inside nested inner benchmark loop at {bs}:{ln_no}: {raw.strip()}"
                )
            if "}" in code and loop_depth > 0:
                loop_depth = max(0, loop_depth - code.count("}"))


@register_test(
    "F28_T1_05_force_scalar_parity_against_scalar_c_ref",
    1,
    ("F28",),
    "Rust force-scalar decode of RFC 8251 vectors matches C opus_demo with bit-exact final_range and Q >= 99.0%",
)
def test_f28_t1_05_force_scalar_parity_against_scalar_c_ref(ctx: TestContext) -> None:
    triplets = _verify_rfc8251_vector_dir(ctx, ctx.paths.vectors_dir)
    c_opus_demo = ctx.require_bin("opus_demo", from_c_ref=True)

    probe_src = r"""
use core::ffi::{c_int, c_uchar};
use opus_rs as _;
use std::fs;

#[repr(C)]
pub struct OpusDecoder { _private: [u8; 0] }
const OPUS_OK: c_int = 0;
const OPUS_GET_FINAL_RANGE_REQUEST: c_int = 4031;
const OPUS_GET_LAST_PACKET_DURATION_REQUEST: c_int = 4039;
const OPUS_SET_IGNORE_EXTENSIONS_REQUEST: c_int = 4058;

extern "C" {
    fn opus_decoder_create(fs: i32, channels: c_int, error: *mut c_int) -> *mut OpusDecoder;
    fn opus_decoder_destroy(st: *mut OpusDecoder);
    fn opus_decode(st: *mut OpusDecoder, data: *const c_uchar, len: i32, pcm: *mut i16, frame_size: c_int, decode_fec: c_int) -> c_int;
    fn opus_decoder_ctl(st: *mut OpusDecoder, request: c_int, ...) -> c_int;
}

fn decode_bit(bit_path: &str, out_path: &str) {
    let data = fs::read(bit_path).expect("read bit");
    let mut err: c_int = 0;
    let dec = unsafe { opus_decoder_create(48000, 2, &mut err) };
    assert!(err == OPUS_OK && !dec.is_null());
    assert_eq!(unsafe { opus_decoder_ctl(dec, OPUS_SET_IGNORE_EXTENSIONS_REQUEST, 1i32) }, OPUS_OK);

    let mut pos = 0usize;
    let mut lost_prev = true;
    let mut pcm_out = vec![0i16; 5760 * 2];
    let mut out_bytes: Vec<u8> = Vec::new();
    while pos + 8 <= data.len() {
        let pkt_len = u32::from_be_bytes(data[pos..pos+4].try_into().unwrap()) as usize;
        let enc_rng = u32::from_be_bytes(data[pos+4..pos+8].try_into().unwrap());
        pos += 8;
        let pkt = &data[pos..pos+pkt_len];
        pos += pkt_len;
        let lost = pkt_len == 0;
        let ns = if lost {
            let mut last_ns: i32 = 960;
            unsafe { opus_decoder_ctl(dec, OPUS_GET_LAST_PACKET_DURATION_REQUEST, &mut last_ns) };
            if last_ns <= 0 { last_ns = 960; }
            unsafe { opus_decode(dec, core::ptr::null(), 0, pcm_out.as_mut_ptr(), last_ns, 0) }
        } else {
            unsafe { opus_decode(dec, pkt.as_ptr(), pkt_len as i32, pcm_out.as_mut_ptr(), 5760, 0) }
        };
        assert!(ns > 0);
        let mut dec_rng: u32 = 0;
        unsafe { opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE_REQUEST, &mut dec_rng) };
        if enc_rng != 0 && !lost && !lost_prev {
            assert_eq!(dec_rng, enc_rng, "force-scalar final_range mismatch");
        }
        lost_prev = lost;
        for &s in &pcm_out[..(ns as usize * 2)] {
            out_bytes.extend_from_slice(&s.to_le_bytes());
        }
    }
    fs::write(out_path, &out_bytes).expect("write pcm");
    unsafe { opus_decoder_destroy(dec); }
}

fn main() {
    let pairs: &[(&str, &str)] = &[PAIRS_PLACEHOLDER];
    for (b, o) in pairs {
        decode_bit(b, o);
    }
    println!("FORCE_SCALAR_PARITY_OK");
}
"""
    pair_entries: list[str] = []
    check_list: list[tuple[Path, Path]] = []
    for idx in range(4):
        bit_p = triplets[idx][0]
        r_out = ctx.tmp_dir / f"r_scalar_v{idx+1:02d}.pcm"
        pair_entries.append(f"({json.dumps(str(bit_p))}, {json.dumps(str(r_out))})")
        check_list.append((bit_p, r_out))

    src = probe_src.replace("PAIRS_PLACEHOLDER", ", ".join(pair_entries))
    res = run_external_rust_probe(
        ctx, src, features=("c-abi", "force-scalar"), probe_name="f28_force_scalar"
    )
    ctx.assert_rc(res, 0, "force-scalar RFC 8251 decode probe failed")

    for idx, (bit_p, r_out) in enumerate(check_list, start=1):
        c_out = ctx.tmp_dir / f"c_ref_v{idx:02d}.pcm"
        rc_c = ctx.run([str(c_opus_demo), "-d", "48000", "2", "-ignore_extensions", str(bit_p), str(c_out)])
        ctx.assert_rc(rc_c, 0, f"C opus_demo decode failed on {bit_p.name}")
        run_opus_compare(ctx, c_out, r_out, stereo=True, rate=48000, min_q=99.0)


@register_test(
    "F28_T2_01_missing_vector_dir_hard_fails",
    2,
    ("F28",),
    "E2E RFC 8251 vector verifier requires populated repo vectors and hard-fails on non-existent or empty vector dir",
)
def test_f28_t2_01_missing_vector_dir_hard_fails(ctx: TestContext) -> None:
    # First require the repo's configured vector directory itself to be genuinely populated
    # so this test cannot pass vacuously on an empty repository.
    _verify_rfc8251_vector_dir(ctx, ctx.paths.vectors_dir)

    empty_dir = ctx.subtmp("empty_vectors")
    missing_dir = ctx.tmp_dir / "does_not_exist_vectors"

    for label, candidate in (("empty dir", empty_dir), ("missing dir", missing_dir)):
        failed = False
        try:
            _verify_rfc8251_vector_dir(ctx, candidate)
        except AssertionError:
            failed = True
        ctx.assert_true(
            failed,
            f"_verify_rfc8251_vector_dir MUST hard-fail on {label} (never silent exit 0!)",
        )


@register_test(
    "F28_T2_02_bit_flipped_final_range_hard_fails",
    2,
    ("F28",),
    "XORing the first checked packet's enc_final_range by 1 in a temp copy of testvector01.bit causes hard range-coder mismatch exit",
)
def test_f28_t2_02_bit_flipped_final_range_hard_fails(ctx: TestContext) -> None:
    triplets = _verify_rfc8251_vector_dir(ctx, ctx.paths.vectors_dir)
    dec_bin = _build_rust_bit_decoder(ctx, "f28_bitflip_dec")

    raw = bytearray(triplets[0][0].read_bytes())
    # Record 0 has [4B len][4B enc_final_range][payload]. Find first non-zero-length record after initial frame.
    pos = 0
    mutated = False
    rec_idx = 0
    while pos + 8 <= len(raw):
        plen, rng = struct.unpack(">II", raw[pos : pos + 8])
        if rec_idx >= 1 and plen > 0 and rng != 0:
            struct.pack_into(">I", raw, pos + 4, rng ^ 1)
            mutated = True
            break
        pos += 8 + plen
        rec_idx += 1
    ctx.assert_true(mutated, "Could not locate non-zero enc_final_range record in testvector01.bit")

    bad_bit = ctx.tmp_dir / "flipped_rng.bit"
    bad_bit.write_bytes(bytes(raw))
    out_pcm = ctx.tmp_dir / "flipped_out.pcm"
    res = _run_bit_decoder(ctx, dec_bin, 48000, 2, 1, bad_bit, out_pcm)
    ctx.assert_rc_nonzero(res, "Bit-flipped enc_final_range MUST fail non-zero")
    ctx.assert_contains("Range coder state mismatch", res.combined_text)


@register_test(
    "F28_T2_03_truncated_bit_file_handled_safely",
    2,
    ("F28",),
    "Truncating testvector01.bit mid-packet produces clean error without crash/segfault/hang",
)
def test_f28_t2_03_truncated_bit_file_handled_safely(ctx: TestContext) -> None:
    triplets = _verify_rfc8251_vector_dir(ctx, ctx.paths.vectors_dir)
    dec_bin = _build_rust_bit_decoder(ctx, "f28_trunc_dec")

    raw = triplets[0][0].read_bytes()
    # Walk to record 3 and cut off 10 bytes from its payload
    pos = 0
    cut_at = None
    for rec in range(4):
        ctx.assert_le(pos + 8, len(raw), "testvector01.bit unexpectedly short")
        plen, _rng = struct.unpack(">II", raw[pos : pos + 8])
        if rec == 3 and plen > 10:
            cut_at = pos + 8 + (plen - 10)
            break
        pos += 8 + plen
    if cut_at is None:
        cut_at = min(len(raw) - 1, pos + 4)

    trunc_bit = ctx.tmp_dir / "truncated.bit"
    trunc_bit.write_bytes(raw[:cut_at])
    out_pcm = ctx.tmp_dir / "trunc_out.pcm"
    res = _run_bit_decoder(ctx, dec_bin, 48000, 2, 1, trunc_bit, out_pcm)
    # Must NOT terminate with signal (negative returncode in Python subprocess means signal/SIGSEGV/SIGABRT)
    ctx.assert_ge(res.returncode, 0, f"Truncated .bit file crashed with signal {-res.returncode}")
    ctx.assert_rc_nonzero(res, "Mid-packet truncated .bit file should report non-zero error cleanly")


@register_test(
    "F28_T2_04_rfc8251_without_ignore_extensions_vs_with",
    2,
    ("F28",),
    "Packet with arbitrary RFC 8251 §11 padding bytes decodes cleanly with -ignore_extensions enabled",
)
def test_f28_t2_04_rfc8251_without_ignore_extensions_vs_with(ctx: TestContext) -> None:
    dec_bin = _build_rust_bit_decoder(ctx, "f28_ign_ext_dec")
    # Build a valid Code-3 padded packet carrying arbitrary non-extension random padding bytes
    # TOC = 0xFB (cfg=31, mono, code=3), count_byte = 0x41 (p=1, v=0, M=1), pad_len = 8
    # Frame payload: 4 bytes + 8 arbitrary padding bytes (not valid extension syntax)
    pkt = bytes([0xFB, 0x41, 0x08, 0x11, 0x22, 0x33, 0x44, 0xFF, 0xFE, 0xFD, 0xFC, 0xFB, 0xFA, 0xF9, 0xF8])
    bit_bytes = ogg_opus.make_bit_file([(pkt, 0), (pkt, 0)])
    bit_path = ctx.tmp_dir / "random_pad.bit"
    bit_path.write_bytes(bit_bytes)
    out_pcm = ctx.tmp_dir / "random_pad.pcm"

    res = _run_bit_decoder(ctx, dec_bin, 48000, 1, 1, bit_path, out_pcm)
    ctx.assert_rc(res, 0, "Decode with OPUS_SET_IGNORE_EXTENSIONS(1) failed on RFC 8251 §11 random padding")
    ctx.require_file(out_pcm, "decoded PCM with ignore_extensions")


@register_test(
    "F28_T2_05_corrupted_output_pcm_fails_opus_compare",
    2,
    ("F28",),
    "Negating every other sample of decoded testvector01 PCM causes opus_compare to fail with Test vector FAILS",
)
def test_f28_t2_05_corrupted_output_pcm_fails_opus_compare(ctx: TestContext) -> None:
    triplets = _verify_rfc8251_vector_dir(ctx, ctx.paths.vectors_dir)
    opus_compare = ctx.require_bin("opus_compare", from_c_ref=True)
    dec_bin = _build_rust_bit_decoder(ctx, "f28_corrupt_pcm_dec")

    bit_p, ref_stereo, _ref_mono = triplets[0]
    clean_pcm = ctx.tmp_dir / "v01_clean.pcm"
    res_dec = _run_bit_decoder(ctx, dec_bin, 48000, 2, 1, bit_p, clean_pcm)
    ctx.assert_rc(res_dec, 0, "Rust decode of testvector01.bit failed")

    # Mutate decoded PCM: invert sign of every other 16-bit LE sample
    raw = clean_pcm.read_bytes()
    n_samples = len(raw) // 2
    samples = list(struct.unpack(f"<{n_samples}h", raw[: n_samples * 2]))
    for i in range(0, n_samples, 2):
        samples[i] = max(-32768, min(32767, -samples[i]))
    corrupt_pcm = ctx.tmp_dir / "v01_corrupt.pcm"
    corrupt_pcm.write_bytes(struct.pack(f"<{n_samples}h", *samples))

    res_cmp = ctx.run([str(opus_compare), "-s", "-r", "48000", str(ref_stereo), str(corrupt_pcm)])
    ctx.assert_rc_nonzero(res_cmp, "opus_compare MUST fail on corrupted decoded PCM")
    passed, _q, _err = parse_opus_compare_or_fail(
        ctx, res_cmp.combined_text, label="F28_T2_05 opus_compare"
    )
    ctx.assert_false(passed, "opus_compare must report FAIL on corrupted decoded PCM")
    ctx.assert_contains("Test vector FAILS", res_cmp.combined_text)
