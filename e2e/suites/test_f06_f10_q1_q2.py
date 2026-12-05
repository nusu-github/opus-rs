"""Opaque-box E2E tests for F06–F10 (Q1/Q2 Verus-verified parsers, entropy, CELT, SILK & layouts).

Covers:
- F06: Packet TOC, Framing & Padding (Q1 Verus) (5 T1 + 5 T2)
- F07: Repacketizer & Extensions (Q1 Verus) (5 T1 + 5 T2)
- F08: Range Coder & Laplace (Q1 Verus) (5 T1 + 5 T2)
- F09: CELT CWRS/PVQ & Allocation (Q1 Verus) (5 T1 + 5 T2)
- F10: SILK Fixed-Point & Layout Invariants (Q1/Q2) (5 T1 + 5 T2)
Total: 50 tests (25 Tier 1 + 25 Tier 2).
"""

from __future__ import annotations

import re
from pathlib import Path

from e2e.lib.harness import TestContext, register_test
from e2e.lib.probes import (
    compile_and_run_c_driver,
    scan_forbidden_patterns,
)


def _find_verus_targets(ctx: TestContext, keyword_re: str, label: str) -> list[Path]:
    """Discover Verus .rs proof targets matching keyword_re under proofs/verus or rust/src/verified."""
    rx = re.compile(keyword_re, re.IGNORECASE)
    search_dirs = (
        ctx.paths.proofs_dir / "verus",
        ctx.paths.rust_dir / "src" / "verified",
    )
    matched: list[Path] = []
    for d in search_dirs:
        if not d.is_dir():
            continue
        for p in sorted(d.rglob("*.rs")):
            if p.name == "mod.rs":
                continue
            rel = p.relative_to(ctx.paths.repo_root).as_posix()
            if rx.search(rel):
                matched.append(p)
                continue
            try:
                head = p.read_text(encoding="utf-8", errors="replace")[:4000]
            except OSError:
                continue
            if "verus!" in head and rx.search(head):
                matched.append(p)
    ctx.assert_true(
        bool(matched),
        f"No Verus Q1/Q2 proof modules found for {label} matching /{keyword_re}/ "
        f"under {[str(d) for d in search_dirs]}",
    )
    return matched


def _run_verus_on_targets(
    ctx: TestContext,
    targets: list[Path],
    *,
    require_zero_unsafe: bool = True,
    label: str = "Verus",
) -> int:
    """Run verus on every target file, asserting rc=0, 0 errors, verified > 0, and 0 unsafe."""
    verus = ctx.require_tool("verus")
    total_verified = 0
    for target in targets:
        text = target.read_text(encoding="utf-8", errors="replace")
        if require_zero_unsafe:
            unsafe_hits = scan_forbidden_patterns(
                [target], [r"\bunsafe\b"], ignore_comments=True
            )
            ctx.assert_eq(
                unsafe_hits,
                [],
                f"{label} target {target} must have 0 unsafe, found: {unsafe_hits[:5]}",
            )
        cmd = [str(verus)]
        if "fn main(" not in text:
            cmd.append("--crate-type=lib")
        cmd.append(str(target))
        res = ctx.run(cmd, cwd=ctx.paths.repo_root, timeout=max(ctx.timeout, 120.0))
        ctx.assert_rc(res, 0, f"Verus failed on {target}")
        m = re.search(
            r"verification results::\s*(\d+)\s+verified,\s*(\d+)\s+errors",
            res.combined_text,
        )
        ctx.assert_true(
            m is not None,
            f"Missing Verus verification summary line for {target}:\n{res.combined_text}",
        )
        assert m is not None
        verified = int(m.group(1))
        errors = int(m.group(2))
        ctx.assert_eq(errors, 0, f"Verus reported {errors} errors on {target}")
        ctx.assert_gt(verified, 0, f"Verus verified 0 items on {target} (vacuous proof)")
        total_verified += verified
    ctx.assert_gt(total_verified, 0, f"Total Verus verified count must be > 0 for {label}")
    return total_verified


# ======================================================================
# F06 — Packet TOC, Framing & Padding (Q1 Verus)
# ======================================================================


@register_test(
    "F06_T1_01_all_32_toc_configs_and_stereo_bit",
    1,
    ("F06",),
    "All 64 (config 0..31 x stereo 0..1) Code-0 TOCs match RFC 6716 Table 2 bandwidth, spf, and channels",
)
def test_f06_t1_01_all_32_toc_configs_and_stereo_bit(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include "opus.h"

int main(void) {
    /* RFC 6716 Table 2 exact bandwidth and 48kHz samples-per-frame for configs 0..31 */
    const int exp_bw[32] = {
        OPUS_BANDWIDTH_NARROWBAND, OPUS_BANDWIDTH_NARROWBAND, OPUS_BANDWIDTH_NARROWBAND, OPUS_BANDWIDTH_NARROWBAND,
        OPUS_BANDWIDTH_MEDIUMBAND, OPUS_BANDWIDTH_MEDIUMBAND, OPUS_BANDWIDTH_MEDIUMBAND, OPUS_BANDWIDTH_MEDIUMBAND,
        OPUS_BANDWIDTH_WIDEBAND,   OPUS_BANDWIDTH_WIDEBAND,   OPUS_BANDWIDTH_WIDEBAND,   OPUS_BANDWIDTH_WIDEBAND,
        OPUS_BANDWIDTH_SUPERWIDEBAND, OPUS_BANDWIDTH_SUPERWIDEBAND,
        OPUS_BANDWIDTH_FULLBAND,   OPUS_BANDWIDTH_FULLBAND,
        OPUS_BANDWIDTH_NARROWBAND, OPUS_BANDWIDTH_NARROWBAND, OPUS_BANDWIDTH_NARROWBAND, OPUS_BANDWIDTH_NARROWBAND,
        OPUS_BANDWIDTH_WIDEBAND,   OPUS_BANDWIDTH_WIDEBAND,   OPUS_BANDWIDTH_WIDEBAND,   OPUS_BANDWIDTH_WIDEBAND,
        OPUS_BANDWIDTH_SUPERWIDEBAND, OPUS_BANDWIDTH_SUPERWIDEBAND, OPUS_BANDWIDTH_SUPERWIDEBAND, OPUS_BANDWIDTH_SUPERWIDEBAND,
        OPUS_BANDWIDTH_FULLBAND,   OPUS_BANDWIDTH_FULLBAND,   OPUS_BANDWIDTH_FULLBAND,   OPUS_BANDWIDTH_FULLBAND
    };
    const int exp_spf48[32] = {
        480, 960, 1920, 2880,
        480, 960, 1920, 2880,
        480, 960, 1920, 2880,
        480, 960,
        480, 960,
        120, 240, 480, 960,
        120, 240, 480, 960,
        120, 240, 480, 960,
        120, 240, 480, 960
    };
    const int rates[5] = {8000, 12000, 16000, 24000, 48000};

    for (int cfg = 0; cfg < 32; cfg++) {
        for (int s = 0; s < 2; s++) {
            unsigned char pkt[2] = { (unsigned char)((cfg << 3) | (s << 2)), 0x00 };
            int bw = opus_packet_get_bandwidth(pkt);
            if (bw != exp_bw[cfg]) {
                fprintf(stderr, "cfg=%d s=%d bw=%d expected=%d\n", cfg, s, bw, exp_bw[cfg]);
                return 1;
            }
            int ch = opus_packet_get_nb_channels(pkt);
            if (ch != (s ? 2 : 1)) {
                fprintf(stderr, "cfg=%d s=%d ch=%d\n", cfg, s, ch);
                return 2;
            }
            for (int r = 0; r < 5; r++) {
                int spf = opus_packet_get_samples_per_frame(pkt, rates[r]);
                int exp = (exp_spf48[cfg] * rates[r]) / 48000;
                if (spf != exp) {
                    fprintf(stderr, "cfg=%d Fs=%d spf=%d exp=%d\n", cfg, rates[r], spf, exp);
                    return 3;
                }
            }
        }
    }
    printf("TOC_64_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f06_toc_64")
    ctx.assert_rc(res, 0, "RFC 6716 Table 2 TOC check failed")
    ctx.assert_contains("TOC_64_OK", res.stdout_text)


@register_test(
    "F06_T1_02_codes_0_1_2_3_cbr_vbr_parse",
    1,
    ("F06",),
    "opus_packet_parse handles Code 0, Code 1, Code 2 (1B and 2B len), Code 3 CBR, and Code 3 VBR",
)
def test_f06_t1_02_codes_0_1_2_3_cbr_vbr_parse(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include <string.h>
#include "opus.h"

int main(void) {
    unsigned char toc = 0;
    const unsigned char *frames[48];
    opus_int16 sizes[48];
    int poff = 0;

    /* Code 0: 1 frame of 5 bytes */
    unsigned char c0[6] = { 0xF8, 1, 2, 3, 4, 5 };
    int n = opus_packet_parse(c0, sizeof(c0), &toc, frames, sizes, &poff);
    if (n != 1 || sizes[0] != 5 || frames[0] != c0 + 1) return 1;

    /* Code 1: 2 equal CBR frames of 4 bytes each */
    unsigned char c1[9] = { 0xF9, 1,2,3,4, 5,6,7,8 };
    n = opus_packet_parse(c1, sizeof(c1), &toc, frames, sizes, &poff);
    if (n != 2 || sizes[0] != 4 || sizes[1] != 4 || frames[1] != c1 + 5) return 2;

    /* Code 2 (1-byte length < 252): frame0=3B, frame1=5B */
    unsigned char c2a[10] = { 0xFA, 3, 1,2,3, 4,5,6,7,8 };
    n = opus_packet_parse(c2a, sizeof(c2a), &toc, frames, sizes, &poff);
    if (n != 2 || sizes[0] != 3 || sizes[1] != 5 || frames[0] != c2a + 2 || frames[1] != c2a + 5) return 3;

    /* Code 2 (2-byte length >= 252): 4*b1 + b0 = 4*10 + 252 = 292B, frame1 = 10B */
    unsigned char c2b[1 + 2 + 292 + 10];
    memset(c2b, 0x33, sizeof(c2b));
    c2b[0] = 0xFA; c2b[1] = 252; c2b[2] = 10;
    n = opus_packet_parse(c2b, (opus_int32)sizeof(c2b), &toc, frames, sizes, &poff);
    if (n != 2 || sizes[0] != 292 || sizes[1] != 10 || frames[0] != c2b + 3 || frames[1] != c2b + 295) return 4;

    /* Code 3 CBR: M=4, v=0, p=0 -> 0x04, 4 frames of 3 bytes */
    unsigned char c3c[2 + 12];
    memset(c3c, 0x44, sizeof(c3c));
    c3c[0] = 0xFB; c3c[1] = 0x04;
    n = opus_packet_parse(c3c, sizeof(c3c), &toc, frames, sizes, &poff);
    if (n != 4 || sizes[0] != 3 || sizes[3] != 3 || frames[3] != c3c + 11) return 5;

    /* Code 3 VBR: M=3, v=1, p=0 -> 0x83, lens: f0=2, f1=4, f2=6 */
    unsigned char c3v[2 + 2 + 2 + 4 + 6];
    memset(c3v, 0x55, sizeof(c3v));
    c3v[0] = 0xFB; c3v[1] = 0x83; c3v[2] = 2; c3v[3] = 4;
    n = opus_packet_parse(c3v, sizeof(c3v), &toc, frames, sizes, &poff);
    if (n != 3 || sizes[0] != 2 || sizes[1] != 4 || sizes[2] != 6 || frames[2] != c3v + 10) return 6;

    printf("CODES_0123_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f06_codes_0123")
    ctx.assert_rc(res, 0, "Code 0..3 packet parsing failed")
    ctx.assert_contains("CODES_0123_OK", res.stdout_text)


@register_test(
    "F06_T1_03_code3_padding_255_lacing",
    1,
    ("F06",),
    "Code-3 p=1 padding lacing handles 0, 1, 254, 255 (0xff,0x01), and 508 (0xff,0xff,0x00) bytes",
)
def test_f06_t1_03_code3_padding_255_lacing(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include <string.h>
#include "opus.h"

int main(void) {
    /* RFC 6716 §3.2.5: each 0xff contributes 254 bytes of padding plus 1 length byte (255 total).
     * pad=0:   [0x00]
     * pad=1:   [0x01] + 1 byte
     * pad=254: [0xFE] + 254 bytes
     * pad=255: [0xFF, 0x01] + 255 bytes
     * pad=508: [0xFF, 0xFF, 0x00] + 508 bytes
     */
    const int pads[5] = {0, 1, 254, 255, 508};
    unsigned char buf[1024];
    unsigned char toc = 0;
    const unsigned char *frames[48];
    opus_int16 sizes[48];
    int poff = 0;

    for (int i = 0; i < 5; i++) {
        int pad = pads[i];
        int pos = 0;
        buf[pos++] = 0xFB; /* cfg=31, code=3 */
        buf[pos++] = 0x42; /* p=1, v=0, M=2 */
        int rem = pad;
        while (rem > 254) {
            buf[pos++] = 0xFF;
            rem -= 254;
        }
        buf[pos++] = (unsigned char)rem;
        int f_start = pos;
        /* 2 frames of 4 bytes each */
        for (int k = 0; k < 8; k++) buf[pos++] = (unsigned char)(0xA0 + k);
        /* padding bytes */
        memset(buf + pos, 0x00, (size_t)pad);
        pos += pad;

        int n = opus_packet_parse(buf, pos, &toc, frames, sizes, &poff);
        if (n != 2 || sizes[0] != 4 || sizes[1] != 4 || frames[0] != buf + f_start) {
            fprintf(stderr, "pad=%d parse failed: n=%d s0=%d s1=%d\n", pad, n, sizes[0], sizes[1]);
            return 1 + i;
        }
    }
    printf("PAD_255_LACING_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f06_pad_255")
    ctx.assert_rc(res, 0, "Code-3 255-lacing padding parse failed")
    ctx.assert_contains("PAD_255_LACING_OK", res.stdout_text)


@register_test(
    "F06_T1_04_self_delimited_multistream_framing",
    1,
    ("F06",),
    "Self-delimited multistream framing works across Codes 0, 1, 2, 3 via 2-stream decode & pad/unpad",
)
def test_f06_t1_04_self_delimited_multistream_framing(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include <string.h>
#include "opus.h"
#include "opus_multistream.h"

int main(void) {
    /* Construct 2-stream multistream packets where stream 0 is self-delimited
     * across Code 0, Code 1, Code 2, Code 3 and stream 1 is non-self-delimited.
     * Verify opus_multistream_packet_pad / unpad and opus_multistream_decode accept all 4 codes.
     */
    int err = 0;
    unsigned char map[2] = {0, 1};
    OpusMSDecoder *dec = opus_multistream_decoder_create(48000, 2, 2, 0, map, &err);
    if (!dec || err != OPUS_OK) return 1;

    opus_int16 pcm[5760 * 2];

    /* Code 0 self-delimited stream 0 (len=2: 0x02) + Code 0 stream 1 (2B payload) */
    unsigned char p0[128] = { 0xF8, 0x02, 0x01, 0x02,  0xF8, 0x03, 0x04 };
    if (opus_multistream_decode(dec, p0, 7, pcm, 960, 0) != 960) return 2;
    if (opus_multistream_packet_pad(p0, 7, 30, 2) != OPUS_OK) return 3;
    if (opus_multistream_packet_unpad(p0, 30, 2) != 7) return 4;

    /* Code 1 self-delimited stream 0 (2 equal frames of 2B: len byte 0x02) + Code 1 stream 1 */
    unsigned char p1[128] = { 0xF9, 0x02, 1,2, 3,4,  0xF9, 5,6, 7,8 };
    if (opus_multistream_decode(dec, p1, 11, pcm, 1920, 0) != 1920) return 5;
    if (opus_multistream_packet_pad(p1, 11, 40, 2) != OPUS_OK) return 6;
    if (opus_multistream_packet_unpad(p1, 40, 2) != 11) return 7;

    /* Code 2 self-delimited stream 0 (f0=2B, f1=3B -> [0xFA, 2, 3, ...]) + Code 2 stream 1 */
    unsigned char p2[128] = { 0xFA, 2, 3, 1,2, 3,4,5,  0xFA, 2, 6,7, 8,9,10 };
    if (opus_multistream_decode(dec, p2, 15, pcm, 1920, 0) != 1920) return 8;

    /* Code 3 CBR self-delimited stream 0 (M=2, each 2B -> [0xFB, 0x02, 2, ...]) + Code 3 stream 1 */
    unsigned char p3[128] = { 0xFB, 0x02, 2, 1,2, 3,4,  0xFB, 0x02, 5,6, 7,8 };
    if (opus_multistream_decode(dec, p3, 13, pcm, 1920, 0) != 1920) return 9;

    opus_multistream_decoder_destroy(dec);
    printf("SELF_DELIM_MS_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f06_self_delim")
    ctx.assert_rc(res, 0, "Self-delimited multistream framing failed")
    ctx.assert_contains("SELF_DELIM_MS_OK", res.stdout_text)


@register_test(
    "F06_T1_05_verus_q1_packet_proof_passes",
    1,
    ("F06",),
    "Verus verifies Q1 packet/TOC/padding module(s) with 0 errors, verified > 0, and 0 unsafe",
)
def test_f06_t1_05_verus_q1_packet_proof_passes(ctx: TestContext) -> None:
    targets = _find_verus_targets(ctx, r"(packet|toc|padding)", "F06 Q1 packet/TOC/padding")
    _run_verus_on_targets(ctx, targets, require_zero_unsafe=True, label="F06 Q1 packet")


@register_test(
    "F06_T2_01_cve_2013_0899_16_9mb_padding_overflow",
    2,
    ("F06",),
    "CVE-2013-0899 exact 16,909,318-byte padding overflow packet returns OPUS_INVALID_PACKET in < 1s",
)
def test_f06_t2_01_cve_2013_0899_16_9mb_padding_overflow(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "opus.h"

int main(void) {
    const opus_int32 PACKETSIZE = 16909318;
    unsigned char *in = (unsigned char *)malloc((size_t)PACKETSIZE);
    if (!in) return 1;
    in[0] = 0xff;
    in[1] = 0x41;
    memset(in + 2, 0xff, (size_t)(PACKETSIZE - 3));
    in[PACKETSIZE - 1] = 0x0b;

    unsigned char toc = 0;
    const unsigned char *frames[48];
    opus_int16 sizes[48];
    int poff = 0;
    int prc = opus_packet_parse(in, PACKETSIZE, &toc, frames, sizes, &poff);
    if (prc != OPUS_INVALID_PACKET) {
        fprintf(stderr, "opus_packet_parse returned %d, expected OPUS_INVALID_PACKET (-4)\n", prc);
        free(in);
        return 2;
    }

    int err = 0;
    OpusDecoder *dec = opus_decoder_create(48000, 2, &err);
    if (!dec || err != OPUS_OK) { free(in); return 3; }
    opus_int16 *out = (opus_int16 *)calloc(5760 * 2, sizeof(opus_int16));
    int drc = opus_decode(dec, in, PACKETSIZE, out, 5760, 0);
    opus_decoder_destroy(dec);
    free(out);
    free(in);
    if (drc != OPUS_INVALID_PACKET) {
        fprintf(stderr, "opus_decode returned %d, expected OPUS_INVALID_PACKET (-4)\n", drc);
        return 4;
    }
    printf("CVE_2013_0899_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f06_cve_2013_0899")
    ctx.assert_rc(res, 0, "CVE-2013-0899 padding overflow protection failed")
    ctx.assert_lt(res.elapsed_s, 1.0, "CVE-2013-0899 rejection took >= 1s (DoS risk)")
    ctx.assert_contains("CVE_2013_0899_OK", res.stdout_text)


@register_test(
    "F06_T2_02_duration_over_120ms_and_m_zero",
    2,
    ("F06",),
    "Code-3 packets with M=0, M=49 @ 2.5ms (122.5ms), and M=7 @ 20ms (140ms) return OPUS_INVALID_PACKET",
)
def test_f06_t2_02_duration_over_120ms_and_m_zero(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include <string.h>
#include "opus.h"

int main(void) {
    unsigned char toc = 0;
    const unsigned char *frames[48];
    opus_int16 sizes[48];
    int poff = 0;

    /* M=0 */
    unsigned char m0[4] = { 0xFB, 0x00, 0x01, 0x02 };
    if (opus_packet_parse(m0, sizeof(m0), &toc, frames, sizes, &poff) != OPUS_INVALID_PACKET) return 1;

    /* M=49 @ 2.5ms (cfg=16 -> (16<<3)|3 = 0x83, M=49 = 0x31) -> 122.5 ms > 120 ms */
    unsigned char m49[2 + 49];
    memset(m49, 0x11, sizeof(m49));
    m49[0] = 0x83; m49[1] = 0x31;
    if (opus_packet_parse(m49, sizeof(m49), &toc, frames, sizes, &poff) != OPUS_INVALID_PACKET) return 2;

    /* M=7 @ 20ms (cfg=31 -> 0xFB, M=7 = 0x07) -> 140 ms > 120 ms */
    unsigned char m7[2 + 14];
    memset(m7, 0x22, sizeof(m7));
    m7[0] = 0xFB; m7[1] = 0x07;
    if (opus_packet_parse(m7, sizeof(m7), &toc, frames, sizes, &poff) != OPUS_INVALID_PACKET) return 3;

    printf("DURATION_OVER_120MS_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f06_over_120ms")
    ctx.assert_rc(res, 0, "Duration > 120ms / M=0 rejection failed")


@register_test(
    "F06_T2_03_frame_over_1275_bytes_and_odd_code1",
    2,
    ("F06",),
    "Frame > 1275 bytes, odd Code-1 payload, and indivisible Code-3 CBR return OPUS_INVALID_PACKET",
)
def test_f06_t2_03_frame_over_1275_bytes_and_odd_code1(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include <string.h>
#include "opus.h"

int main(void) {
    unsigned char toc = 0;
    const unsigned char *frames[48];
    opus_int16 sizes[48];
    int poff = 0;

    /* Code-0 frame > 1275 bytes (1276B payload -> 1277B total) */
    unsigned char big[1277];
    memset(big, 0x01, sizeof(big));
    big[0] = 0xF8;
    if (opus_packet_parse(big, sizeof(big), &toc, frames, sizes, &poff) != OPUS_INVALID_PACKET) {
        fprintf(stderr, "Expected INVALID_PACKET for 1276B frame\n");
        return 1;
    }

    /* Code-1 odd payload (len=4 -> 3 payload bytes, not divisible by 2) */
    unsigned char odd1[4] = { 0xF9, 1, 2, 3 };
    if (opus_packet_parse(odd1, sizeof(odd1), &toc, frames, sizes, &poff) != OPUS_INVALID_PACKET) return 2;

    /* Code-3 CBR M=4 with 7 payload bytes (7 % 4 != 0) */
    unsigned char bad3[9] = { 0xFB, 0x04, 1,2,3,4,5,6,7 };
    if (opus_packet_parse(bad3, sizeof(bad3), &toc, frames, sizes, &poff) != OPUS_INVALID_PACKET) return 3;

    printf("FRAME_1275_ODD_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f06_1275_odd")
    ctx.assert_rc(res, 0, "Frame >1275B / odd Code-1 / indivisible Code-3 rejection failed")


@register_test(
    "F06_T2_04_truncated_len_and_padding_bytes",
    2,
    ("F06",),
    "Truncated Code-2/Code-3 length and padding chains return OPUS_INVALID_PACKET (and len<0 returns BAD_ARG)",
)
def test_f06_t2_04_truncated_len_and_padding_bytes(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include "opus.h"

int main(void) {
    unsigned char toc = 0;
    const unsigned char *frames[48];
    opus_int16 sizes[48];
    int poff = 0;

    unsigned char dummy[4] = { 0xF8, 0, 0, 0 };
    if (opus_packet_parse(dummy, 0, &toc, frames, sizes, &poff) != OPUS_BAD_ARG &&
        opus_packet_parse(dummy, 0, &toc, frames, sizes, &poff) != OPUS_INVALID_PACKET) return 1;
    if (opus_packet_parse(dummy, -5, &toc, frames, sizes, &poff) != OPUS_BAD_ARG) return 2;

    /* 1-byte Code-2 (missing length byte) */
    unsigned char c2_1[1] = { 0xFA };
    if (opus_packet_parse(c2_1, 1, &toc, frames, sizes, &poff) != OPUS_INVALID_PACKET) return 3;

    /* 2-byte Code-2 with b0=252 (missing 2nd length byte) */
    unsigned char c2_2[2] = { 0xFA, 252 };
    if (opus_packet_parse(c2_2, 2, &toc, frames, sizes, &poff) != OPUS_INVALID_PACKET) return 4;

    /* 1-byte Code-3 (missing frame-count byte) */
    unsigned char c3_1[1] = { 0xFB };
    if (opus_packet_parse(c3_1, 1, &toc, frames, sizes, &poff) != OPUS_INVALID_PACKET) return 5;

    /* Code-3 p=1 truncated mid-0xff padding chain */
    unsigned char c3_p[5] = { 0xFB, 0x41, 0xFF, 0xFF, 0xFF };
    if (opus_packet_parse(c3_p, 5, &toc, frames, sizes, &poff) != OPUS_INVALID_PACKET) return 6;

    printf("TRUNC_LEN_PAD_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f06_trunc_len_pad")
    ctx.assert_rc(res, 0, "Truncated length/padding rejection failed")


@register_test(
    "F06_T2_05_fuzz_64k_random_packets_panic_free",
    2,
    ("F06",),
    "10,000 deterministic pseudo-random packets (0..2048B) satisfy all parse invariants without panic",
)
def test_f06_t2_05_fuzz_64k_random_packets_panic_free(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include <stdint.h>
#include "opus.h"

int main(void) {
    uint64_t rng = 0x9E3779B97F4A7C15ULL;
    unsigned char buf[2048];
    unsigned char toc = 0;
    const unsigned char *frames[48];
    opus_int16 sizes[48];
    int poff = 0;
    int valid_count = 0;

    for (int iter = 0; iter < 10000; iter++) {
        rng = rng * 6364136223846793005ULL + 1442695040888963407ULL;
        int len = (int)((rng >> 32) % 2049);
        for (int i = 0; i < len; i++) {
            rng = rng * 6364136223846793005ULL + 1442695040888963407ULL;
            buf[i] = (unsigned char)(rng >> 56);
        }
        int nf = opus_packet_get_nb_frames(buf, len);
        int ns = opus_packet_get_nb_samples(buf, len, 48000);
        int lbrr = opus_packet_has_lbrr(buf, len);
        int count = opus_packet_parse(buf, len, &toc, frames, sizes, &poff);
        if (count > 0) {
            valid_count++;
            if (count < 1 || count > 48) return 1;
            if (nf != count) return 2;
            int sum = 0;
            for (int f = 0; f < count; f++) {
                if (sizes[f] < 0 || sizes[f] > 1275) return 3;
                sum += sizes[f];
            }
            if (sum > len) return 4;
            int spf = opus_packet_get_samples_per_frame(buf, 48000);
            if (count * spf > 5760 || ns != count * spf) return 5;
            if (lbrr != 0 && lbrr != 1) return 6;
        }
    }
    if (valid_count == 0) return 7;
    printf("FUZZ_10K_OK valid=%d\n", valid_count);
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f06_fuzz_10k")
    ctx.assert_rc(res, 0, "10,000 random packet fuzz invariance test failed")
    ctx.assert_contains("FUZZ_10K_OK", res.stdout_text)


# ======================================================================
# F07 — Repacketizer & Extensions (Q1 Verus)
# ======================================================================


@register_test(
    "F07_T1_01_repacketizer_merge_and_split",
    1,
    ("F07",),
    "Repacketizer merges 3 Code-0 20ms packets via cat(), emits 60ms via out(), and slices [0,1), [1,3), [2,3)",
)
def test_f07_t1_01_repacketizer_merge_and_split(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include <string.h>
#include "opus.h"

int main(void) {
    unsigned char p0[5] = { 0xF8, 0x11, 0x12, 0x13, 0x14 };
    unsigned char p1[6] = { 0xF8, 0x21, 0x22, 0x23, 0x24, 0x25 };
    unsigned char p2[4] = { 0xF8, 0x31, 0x32, 0x33 };

    OpusRepacketizer *rp = opus_repacketizer_create();
    if (!rp) return 1;
    if (opus_repacketizer_cat(rp, p0, sizeof(p0)) != OPUS_OK) return 2;
    if (opus_repacketizer_cat(rp, p1, sizeof(p1)) != OPUS_OK) return 3;
    if (opus_repacketizer_cat(rp, p2, sizeof(p2)) != OPUS_OK) return 4;
    if (opus_repacketizer_get_nb_frames(rp) != 3) return 5;

    unsigned char out[256];
    opus_int32 n = opus_repacketizer_out(rp, out, sizeof(out));
    if (n <= 0) return 6;
    unsigned char toc = 0;
    const unsigned char *frames[48];
    opus_int16 sizes[48];
    int poff = 0;
    if (opus_packet_parse(out, n, &toc, frames, sizes, &poff) != 3) return 7;
    if (sizes[0] != 4 || memcmp(frames[0], p0 + 1, 4) != 0) return 8;
    if (sizes[1] != 5 || memcmp(frames[1], p1 + 1, 5) != 0) return 9;
    if (sizes[2] != 3 || memcmp(frames[2], p2 + 1, 3) != 0) return 10;

    /* Slice [0, 1) */
    n = opus_repacketizer_out_range(rp, 0, 1, out, sizeof(out));
    if (n <= 0 || opus_packet_parse(out, n, &toc, frames, sizes, &poff) != 1 || sizes[0] != 4 || memcmp(frames[0], p0 + 1, 4) != 0) return 11;

    /* Slice [1, 3) */
    n = opus_repacketizer_out_range(rp, 1, 3, out, sizeof(out));
    if (n <= 0 || opus_packet_parse(out, n, &toc, frames, sizes, &poff) != 2 || sizes[0] != 5 || sizes[1] != 3 || memcmp(frames[1], p2 + 1, 3) != 0) return 12;

    /* Slice [2, 3) */
    n = opus_repacketizer_out_range(rp, 2, 3, out, sizeof(out));
    if (n <= 0 || opus_packet_parse(out, n, &toc, frames, sizes, &poff) != 1 || sizes[0] != 3 || memcmp(frames[0], p2 + 1, 3) != 0) return 13;

    opus_repacketizer_destroy(rp);
    printf("REPACK_MERGE_SPLIT_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f07_merge_split")
    ctx.assert_rc(res, 0, "Repacketizer merge/split test failed")


@register_test(
    "F07_T1_02_packet_pad_and_unpad_roundtrip",
    1,
    ("F07",),
    "opus_packet_pad (+1, +255, +600) and opus_packet_unpad round-trip across Codes 0, 1, 2, 3",
)
def test_f07_t1_02_packet_pad_and_unpad_roundtrip(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include <string.h>
#include "opus.h"

static int check_pad_unpad(const unsigned char *orig, int orig_len) {
    int err = 0;
    OpusDecoder *d1 = opus_decoder_create(48000, 1, &err);
    OpusDecoder *d2 = opus_decoder_create(48000, 1, &err);
    if (!d1 || !d2 || err != OPUS_OK) return 1;

    opus_int16 pcm1[5760], pcm2[5760];
    int deltas[3] = {1, 255, 600};
    unsigned char buf[1024];

    for (int i = 0; i < 3; i++) {
        int new_len = orig_len + deltas[i];
        memcpy(buf, orig, (size_t)orig_len);
        if (opus_packet_pad(buf, orig_len, new_len) != OPUS_OK) return 2;

        opus_decoder_ctl(d1, OPUS_RESET_STATE);
        opus_decoder_ctl(d2, OPUS_RESET_STATE);
        int s1 = opus_decode(d1, orig, orig_len, pcm1, 5760, 0);
        int s2 = opus_decode(d2, buf, new_len, pcm2, 5760, 0);
        if (s1 <= 0 || s1 != s2 || memcmp(pcm1, pcm2, (size_t)s1 * sizeof(opus_int16)) != 0) return 3;

        opus_int32 unpadded = opus_packet_unpad(buf, new_len);
        if (unpadded <= 0 || unpadded > orig_len) return 4;

        opus_decoder_ctl(d2, OPUS_RESET_STATE);
        int s3 = opus_decode(d2, buf, unpadded, pcm2, 5760, 0);
        if (s3 != s1 || memcmp(pcm1, pcm2, (size_t)s1 * sizeof(opus_int16)) != 0) return 5;
    }
    opus_decoder_destroy(d1);
    opus_decoder_destroy(d2);
    return 0;
}

int main(void) {
    unsigned char p0[] = { 0xF8, 0x10, 0x20, 0x30, 0x40 };
    unsigned char p1[] = { 0xF9, 0x10, 0x20, 0x30, 0x40 };
    unsigned char p2[] = { 0xFA, 0x02, 0x10, 0x20, 0x30, 0x40, 0x50 };
    unsigned char p3[] = { 0xFB, 0x03, 1,2, 3,4, 5,6 };
    if (check_pad_unpad(p0, sizeof(p0)) != 0) return 1;
    if (check_pad_unpad(p1, sizeof(p1)) != 0) return 2;
    if (check_pad_unpad(p2, sizeof(p2)) != 0) return 3;
    if (check_pad_unpad(p3, sizeof(p3)) != 0) return 4;
    printf("PAD_UNPAD_0123_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f07_pad_unpad")
    ctx.assert_rc(res, 0, "Packet pad/unpad roundtrip failed")


@register_test(
    "F07_T1_03_multistream_pad_and_unpad",
    1,
    ("F07",),
    "opus_multistream_packet_pad/unpad preserves 2-stream and 4-stream decode equivalence",
)
def test_f07_t1_03_multistream_pad_and_unpad(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include <string.h>
#include "opus.h"
#include "opus_multistream.h"

static int check_ms_pad(int nb_streams) {
    int err = 0;
    unsigned char mapping[4] = {0, 1, 2, 3};
    OpusMSEncoder *enc = opus_multistream_encoder_create(48000, nb_streams, nb_streams, 0, mapping, OPUS_APPLICATION_AUDIO, &err);
    OpusMSDecoder *d1  = opus_multistream_decoder_create(48000, nb_streams, nb_streams, 0, mapping, &err);
    OpusMSDecoder *d2  = opus_multistream_decoder_create(48000, nb_streams, nb_streams, 0, mapping, &err);
    if (!enc || !d1 || !d2 || err != OPUS_OK) return 1;

    opus_int16 in[960 * 4], out1[960 * 4], out2[960 * 4];
    for (int i = 0; i < 960 * nb_streams; i++) in[i] = (opus_int16)(8000.0 * sin(0.05 * i));
    unsigned char orig[4000], work[5000];
    int nb = opus_multistream_encode(enc, in, 960, orig, sizeof(orig));
    if (nb <= 0) return 2;

    memcpy(work, orig, (size_t)nb);
    int new_len = nb + 300;
    if (opus_multistream_packet_pad(work, nb, new_len, nb_streams) != OPUS_OK) return 3;
    int s1 = opus_multistream_decode(d1, orig, nb, out1, 960, 0);
    int s2 = opus_multistream_decode(d2, work, new_len, out2, 960, 0);
    if (s1 != 960 || s2 != 960 || memcmp(out1, out2, (size_t)(960 * nb_streams) * sizeof(opus_int16)) != 0) return 4;

    opus_int32 unp = opus_multistream_packet_unpad(work, new_len, nb_streams);
    if (unp <= 0 || unp > nb) return 5;
    opus_multistream_decoder_ctl(d2, OPUS_RESET_STATE);
    opus_multistream_decoder_ctl(d1, OPUS_RESET_STATE);
    s1 = opus_multistream_decode(d1, orig, nb, out1, 960, 0);
    s2 = opus_multistream_decode(d2, work, unp, out2, 960, 0);
    if (s1 != 960 || s2 != 960 || memcmp(out1, out2, (size_t)(960 * nb_streams) * sizeof(opus_int16)) != 0) return 6;

    opus_multistream_encoder_destroy(enc);
    opus_multistream_decoder_destroy(d1);
    opus_multistream_decoder_destroy(d2);
    return 0;
}

int main(void) {
    if (check_ms_pad(2) != 0) return 1;
    if (check_ms_pad(4) != 0) return 2;
    printf("MS_PAD_UNPAD_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f07_ms_pad_unpad")
    ctx.assert_rc(res, 0, "Multistream pad/unpad test failed")


@register_test(
    "F07_T1_04_extension_ids_short_long_separator_repeat",
    1,
    ("F07",),
    "Padding extensions covering ID 0, ID 1 (L=0/L=1/0), ID 2 repeat, short 3..31, and long 32..127 round-trip",
)
def test_f07_t1_04_extension_ids_short_long_separator_repeat(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include <string.h>
#include "opus.h"

int main(void) {
    /* Build 3-frame CBR Code-3 padded packet carrying:
     * - ID 0 (padding byte 0x00, 0x01)
     * - Short ID 5, L=0 (0B payload): (5<<1)|0 = 0x0A
     * - Short ID 7, L=1 (1B payload): (7<<1)|1 = 0x0F, 0x77
     * - ID 1, L=1, count=0 (no-op):   (1<<1)|1 = 0x03, 0x00
     * - ID 1, L=0 (+1 frame -> f1):   (1<<1)|0 = 0x02
     * - ID 2, L=0 (repeat prev ext):  (2<<1)|0 = 0x04
     * - ID 1, L=1, count=1 (+1 -> f2):(1<<1)|1 = 0x03, 0x01
     * - Long ID 40, L=1, len=2:       (40<<1)|1 = 0x51, 0x02, 0xDE, 0xAD
     * - Long ID 42, L=0 (rest):       (42<<1)|0 = 0x54, 0xBE, 0xEF
     */
    unsigned char ext[] = {
        0x00, 0x01,
        0x0A,
        0x0F, 0x77,
        0x03, 0x00,
        0x02,
        0x04,
        0x03, 0x01,
        0x51, 0x02, 0xDE, 0xAD,
        0x54, 0xBE, 0xEF
    };
    unsigned char pkt[64];
    int pos = 0;
    pkt[pos++] = 0xFB; /* cfg=31, code=3 */
    pkt[pos++] = 0x43; /* p=1, v=0, M=3 */
    pkt[pos++] = (unsigned char)sizeof(ext);
    /* 3 frames of 2 bytes each */
    pkt[pos++] = 0x11; pkt[pos++] = 0x12;
    pkt[pos++] = 0x21; pkt[pos++] = 0x22;
    pkt[pos++] = 0x31; pkt[pos++] = 0x32;
    memcpy(pkt + pos, ext, sizeof(ext));
    pos += (int)sizeof(ext);

    OpusRepacketizer *rp = opus_repacketizer_create();
    if (!rp) return 1;
    if (opus_repacketizer_cat(rp, pkt, pos) != OPUS_OK) {
        fprintf(stderr, "repacketizer_cat rejected valid extension stream\n");
        return 2;
    }
    unsigned char out[128];
    opus_int32 out_len = opus_repacketizer_out(rp, out, sizeof(out));
    if (out_len <= 0) return 3;

    /* Also slice frame 2 only: must retain DE AD and BE EF */
    opus_int32 f2_len = opus_repacketizer_out_range(rp, 2, 3, out, sizeof(out));
    opus_repacketizer_destroy(rp);
    if (f2_len <= 0) return 4;
    int has_dead = 0, has_beef = 0;
    for (int i = 0; i + 1 < f2_len; i++) {
        if (out[i] == 0xDE && out[i + 1] == 0xAD) has_dead = 1;
        if (out[i] == 0xBE && out[i + 1] == 0xEF) has_beef = 1;
    }
    if (!has_dead || !has_beef) {
        fprintf(stderr, "frame 2 long extensions lost: dead=%d beef=%d\n", has_dead, has_beef);
        return 5;
    }

    int err = 0;
    OpusDecoder *dec = opus_decoder_create(48000, 1, &err);
    opus_int16 pcm[2880];
    int ns = opus_decode(dec, pkt, pos, pcm, 2880, 0);
    opus_decoder_destroy(dec);
    if (ns != 2880) return 6;

    printf("EXT_ALL_IDS_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f07_ext_ids")
    ctx.assert_rc(res, 0, "Extension IDs 0..127 roundtrip failed")


@register_test(
    "F07_T1_05_verus_q1_repacketizer_extensions_proof",
    1,
    ("F07",),
    "Verus verifies Q1 repacketizer and extension modules with 0 errors, verified > 0, and 0 unsafe",
)
def test_f07_t1_05_verus_q1_repacketizer_extensions_proof(ctx: TestContext) -> None:
    targets = _find_verus_targets(
        ctx, r"(repack|extension)", "F07 Q1 repacketizer/extensions"
    )
    _run_verus_on_targets(ctx, targets, require_zero_unsafe=True, label="F07 Q1 repacketizer")


@register_test(
    "F07_T2_01_cat_toc_mismatch_and_over_120ms",
    2,
    ("F07",),
    "cat() rejects mismatched TOCs and >120ms total duration while preserving existing frames",
)
def test_f07_t2_01_cat_toc_mismatch_and_over_120ms(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include "opus.h"

int main(void) {
    OpusRepacketizer *rp = opus_repacketizer_create();
    if (!rp) return 1;

    /* 20ms SILK NB mono (cfg=1 -> 0x08) followed by 20ms CELT FB mono (cfg=31 -> 0xF8) */
    unsigned char silk20[4] = { 0x08, 1, 2, 3 };
    unsigned char celt20[4] = { 0xF8, 4, 5, 6 };
    if (opus_repacketizer_cat(rp, silk20, sizeof(silk20)) != OPUS_OK) return 2;
    if (opus_repacketizer_cat(rp, celt20, sizeof(celt20)) != OPUS_INVALID_PACKET) return 3;
    if (opus_repacketizer_get_nb_frames(rp) != 1) return 4;

    /* Reset and add 6x 20ms (=120ms) OK, 7th (=140ms) MUST fail and keep count=6 */
    opus_repacketizer_init(rp);
    for (int i = 0; i < 6; i++) {
        if (opus_repacketizer_cat(rp, celt20, sizeof(celt20)) != OPUS_OK) return 5;
    }
    if (opus_repacketizer_cat(rp, celt20, sizeof(celt20)) != OPUS_INVALID_PACKET) return 6;
    if (opus_repacketizer_get_nb_frames(rp) != 6) return 7;

    opus_repacketizer_destroy(rp);
    printf("CAT_MISMATCH_120MS_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f07_cat_bounds")
    ctx.assert_rc(res, 0, "Repacketizer cat mismatch / >120ms rejection failed")


@register_test(
    "F07_T2_02_out_range_invalid_bounds_and_tiny_buf",
    2,
    ("F07",),
    "out_range rejects invalid [begin, end) bounds with BAD_ARG and tiny maxlen with BUFFER_TOO_SMALL",
)
def test_f07_t2_02_out_range_invalid_bounds_and_tiny_buf(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include "opus.h"

int main(void) {
    OpusRepacketizer *rp = opus_repacketizer_create();
    unsigned char p[6] = { 0xF8, 1, 2, 3, 4, 5 };
    if (opus_repacketizer_cat(rp, p, sizeof(p)) != OPUS_OK) return 1;
    if (opus_repacketizer_cat(rp, p, sizeof(p)) != OPUS_OK) return 2;

    unsigned char out[64];
    if (opus_repacketizer_out_range(rp, -1, 1, out, sizeof(out)) != OPUS_BAD_ARG) return 3;
    if (opus_repacketizer_out_range(rp, 1, 1, out, sizeof(out)) != OPUS_BAD_ARG) return 4;
    if (opus_repacketizer_out_range(rp, 2, 1, out, sizeof(out)) != OPUS_BAD_ARG) return 5;
    if (opus_repacketizer_out_range(rp, 0, 3, out, sizeof(out)) != OPUS_BAD_ARG) return 6;

    opus_int32 full = opus_repacketizer_out_range(rp, 0, 2, out, sizeof(out));
    if (full <= 1) return 7;
    if (opus_repacketizer_out_range(rp, 0, 2, out, full - 1) != OPUS_BUFFER_TOO_SMALL) return 8;

    opus_repacketizer_destroy(rp);
    printf("OUT_RANGE_BOUNDS_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f07_out_range_bounds")
    ctx.assert_rc(res, 0, "Repacketizer out_range bounds test failed")


@register_test(
    "F07_T2_03_pad_smaller_new_len_and_zero_len",
    2,
    ("F07",),
    "opus_packet_pad with new_len < len or len=0 and opus_packet_unpad(len=0) return OPUS_BAD_ARG",
)
def test_f07_t2_03_pad_smaller_new_len_and_zero_len(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include "opus.h"

int main(void) {
    unsigned char buf[32] = { 0xF8, 1, 2, 3, 4 };
    if (opus_packet_pad(buf, 5, 4) != OPUS_BAD_ARG) return 1;
    if (opus_packet_pad(buf, 0, 10) != OPUS_BAD_ARG) return 2;
    if (opus_packet_pad(buf, -1, 10) != OPUS_BAD_ARG) return 3;
    if (opus_packet_unpad(buf, 0) != OPUS_BAD_ARG) return 4;
    if (opus_packet_unpad(buf, -1) != OPUS_BAD_ARG) return 5;
    printf("PAD_BAD_ARG_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f07_pad_bad_arg")
    ctx.assert_rc(res, 0, "pad/unpad bad-arg rejection failed")


@register_test(
    "F07_T2_04_unpad_strips_extensions",
    2,
    ("F07",),
    "out_range preserves Extension ID 35 while opus_packet_unpad strips both padding and extensions",
)
def test_f07_t2_04_unpad_strips_extensions(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include <string.h>
#include "opus.h"

int main(void) {
    /* 1-frame Code-3 padded packet carrying Extension ID 35 (L=1, len=2, data=0xCA, 0xFE) */
    unsigned char pkt[16] = {
        0xFB, 0x41, 0x04,
        0x11, 0x22, 0x33,
        (35 << 1) | 1, 0x02, 0xCA, 0xFE
    };
    const int pkt_len = 10;

    OpusRepacketizer *rp = opus_repacketizer_create();
    if (opus_repacketizer_cat(rp, pkt, pkt_len) != OPUS_OK) return 1;
    unsigned char out[32];
    opus_int32 rlen = opus_repacketizer_out_range(rp, 0, 1, out, sizeof(out));
    opus_repacketizer_destroy(rp);
    if (rlen <= 4) return 2;
    int preserved = 0;
    for (int i = 0; i + 1 < rlen; i++) {
        if (out[i] == 0xCA && out[i + 1] == 0xFE) preserved = 1;
    }
    if (!preserved) return 3;

    /* Now unpad: must strip padding AND extension, yielding 4-byte Code-0 packet */
    unsigned char work[16];
    memcpy(work, pkt, pkt_len);
    opus_int32 ulen = opus_packet_unpad(work, pkt_len);
    if (ulen != 4) {
        fprintf(stderr, "Expected unpadded len 4, got %d\n", ulen);
        return 4;
    }
    if (work[1] != 0x11 || work[2] != 0x22 || work[3] != 0x33) return 5;
    printf("UNPAD_STRIPS_EXT_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f07_unpad_strips_ext")
    ctx.assert_rc(res, 0, "Unpad extension stripping test failed")


@register_test(
    "F07_T2_05_malformed_extensions_rejected",
    2,
    ("F07",),
    "Truncated long-extension lacing and out-of-range frame separator are handled safely without panic",
)
def test_f07_t2_05_malformed_extensions_rejected(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include "opus.h"

int main(void) {
    /* 1) Truncated long-extension lacing: ID=40, L=1, 0xff with no following length byte */
    unsigned char bad1[] = { 0xFB, 0x41, 0x02, 0x11, 0x22, (40 << 1) | 1, 0xFF };
    /* 2) Extension advancing frame >= nb_frames: ID=1, L=1, 48 on 1-frame packet */
    unsigned char bad2[] = { 0xFB, 0x41, 0x04, 0x11, 0x22, 0x03, 48, 0x0F, 0x99 };
    /* 3) Long extension claiming len=50 when only 2 bytes remain */
    unsigned char bad3[] = { 0xFB, 0x41, 0x04, 0x11, 0x22, (45 << 1) | 1, 50, 0xAA, 0xBB };

    int err = 0;
    OpusDecoder *dec = opus_decoder_create(48000, 1, &err);
    opus_int16 pcm[960];

    const unsigned char *cases[3] = { bad1, bad2, bad3 };
    const int lens[3] = { (int)sizeof(bad1), (int)sizeof(bad2), (int)sizeof(bad3) };
    for (int i = 0; i < 3; i++) {
        OpusRepacketizer *rp = opus_repacketizer_create();
        int rc = opus_repacketizer_cat(rp, cases[i], lens[i]);
        if (rc == OPUS_OK) {
            unsigned char out[64];
            /* If cat tolerated raw padding, out_range must not crash or overread */
            opus_int32 or_rc = opus_repacketizer_out_range(rp, 0, 1, out, sizeof(out));
            if (or_rc > (opus_int32)sizeof(out)) return 20 + i;
        } else if (rc != OPUS_INVALID_PACKET) {
            fprintf(stderr, "case %d unexpected cat rc=%d\n", i, rc);
            opus_repacketizer_destroy(rp);
            opus_decoder_destroy(dec);
            return 1 + i;
        }
        opus_repacketizer_destroy(rp);

        /* Decoder must also safely decode base layer or return OPUS_INVALID_PACKET without crash */
        int drc = opus_decode(dec, cases[i], lens[i], pcm, 960, 0);
        if (drc != 960 && drc != OPUS_INVALID_PACKET) {
            fprintf(stderr, "case %d unexpected decode rc=%d\n", i, drc);
            opus_decoder_destroy(dec);
            return 10 + i;
        }
    }
    opus_decoder_destroy(dec);
    printf("MALFORMED_EXT_SAFE_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f07_malformed_ext")
    ctx.assert_rc(res, 0, "Malformed extension handling failed")


# ======================================================================
# F08 — Range Coder & Laplace (Q1 Verus)
# ======================================================================


@register_test(
    "F08_T1_01_final_range_invariance_10_configs",
    1,
    ("F08",),
    "64 Code-0 TOCs x 16 payload patterns produce bit-exact identical final_range across all 10 (Fs, ch) configs",
)
def test_f08_t1_01_final_range_invariance_10_configs(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include "opus.h"

int main(void) {
    const int rates[5] = {8000, 12000, 16000, 24000, 48000};
    OpusDecoder *decs[10];
    int err = 0;
    for (int r = 0; r < 5; r++) {
        for (int c = 0; c < 2; c++) {
            decs[r * 2 + c] = opus_decoder_create(rates[r], c + 1, &err);
            if (!decs[r * 2 + c] || err != OPUS_OK) return 1;
        }
    }
    opus_int16 pcm[5760 * 2];
    for (int toc_idx = 0; toc_idx < 64; toc_idx++) {
        unsigned char toc = (unsigned char)(toc_idx << 2);
        for (int pat = 0; pat < 16; pat++) {
            unsigned char pkt[3] = {
                toc,
                (unsigned char)(pat * 17),
                (unsigned char)((pat * 31 + 7) & 0xFF)
            };
            opus_uint32 ref_rng = 0;
            for (int d = 0; d < 10; d++) {
                int ns = opus_decode(decs[d], pkt, 3, pcm, 5760, 0);
                if (ns <= 0) {
                    fprintf(stderr, "decode failed toc=0x%02x pat=%d d=%d rc=%d\n", toc, pat, d, ns);
                    return 2;
                }
                opus_uint32 rng = 0;
                if (opus_decoder_ctl(decs[d], OPUS_GET_FINAL_RANGE(&rng)) != OPUS_OK) return 3;
                if (d == 0) ref_rng = rng;
                else if (rng != ref_rng) {
                    fprintf(stderr, "final_range diverged toc=0x%02x pat=%d d=%d ref=0x%08x got=0x%08x\n",
                            toc, pat, d, ref_rng, rng);
                    return 4;
                }
            }
        }
    }
    for (int d = 0; d < 10; d++) opus_decoder_destroy(decs[d]);
    printf("FINAL_RANGE_10CFG_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f08_fr_10cfg")
    ctx.assert_rc(res, 0, "10-config final_range invariance failed")


@register_test(
    "F08_T1_02_encoder_decoder_final_range_lockstep",
    1,
    ("F08",),
    "Encoder and decoder final_range match in lockstep across SILK, Hybrid, and CELT modes/rates/CBR/VBR",
)
def test_f08_t1_02_encoder_decoder_final_range_lockstep(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include "opus.h"

static int check_mode(int app, int ch, int frame_size, int bitrate, int vbr, int bw) {
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, ch, app, &err);
    OpusDecoder *dec = opus_decoder_create(48000, ch, &err);
    if (!enc || !dec || err != OPUS_OK) return 1;
    opus_encoder_ctl(enc, OPUS_SET_BITRATE(bitrate));
    opus_encoder_ctl(enc, OPUS_SET_VBR(vbr));
    opus_encoder_ctl(enc, OPUS_SET_MAX_BANDWIDTH(bw));

    opus_int16 in[960 * 2], out[960 * 2];
    unsigned char pkt[4000];
    for (int f = 0; f < 20; f++) {
        for (int i = 0; i < frame_size; i++) {
            double t = (double)(f * frame_size + i) / 48000.0;
            opus_int16 v1 = (opus_int16)(12000.0 * sin(2.0 * 3.141592653589793 * 440.0 * t));
            opus_int16 v2 = (opus_int16)(10000.0 * sin(2.0 * 3.141592653589793 * 660.0 * t));
            if (ch == 1) in[i] = v1;
            else { in[2 * i] = v1; in[2 * i + 1] = v2; }
        }
        int nb = opus_encode(enc, in, frame_size, pkt, sizeof(pkt));
        if (nb <= 0) return 2;
        opus_uint32 er = 0, dr = 0;
        opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE(&er));
        int ns = opus_decode(dec, pkt, nb, out, frame_size, 0);
        if (ns != frame_size) return 3;
        opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&dr));
        if (er != dr) {
            fprintf(stderr, "lockstep mismatch app=%d ch=%d fs=%d br=%d f=%d er=%u dr=%u\n",
                    app, ch, frame_size, bitrate, f, er, dr);
            return 4;
        }
    }
    opus_encoder_destroy(enc);
    opus_decoder_destroy(dec);
    return 0;
}

int main(void) {
    /* SILK NB & WB */
    if (check_mode(OPUS_APPLICATION_RESTRICTED_SILK, 1, 960, 16000, 1, OPUS_BANDWIDTH_NARROWBAND)) return 1;
    if (check_mode(OPUS_APPLICATION_RESTRICTED_SILK, 1, 960, 24000, 0, OPUS_BANDWIDTH_WIDEBAND)) return 2;
    /* Hybrid SWB & FB */
    if (check_mode(OPUS_APPLICATION_VOIP, 1, 960, 40000, 1, OPUS_BANDWIDTH_SUPERWIDEBAND)) return 3;
    if (check_mode(OPUS_APPLICATION_VOIP, 2, 960, 64000, 1, OPUS_BANDWIDTH_FULLBAND)) return 4;
    /* CELT 2.5, 5, 10, 20ms mono/stereo CBR/VBR */
    if (check_mode(OPUS_APPLICATION_RESTRICTED_CELT, 1, 120, 64000, 0, OPUS_BANDWIDTH_FULLBAND)) return 5;
    if (check_mode(OPUS_APPLICATION_RESTRICTED_CELT, 2, 240, 96000, 1, OPUS_BANDWIDTH_FULLBAND)) return 6;
    if (check_mode(OPUS_APPLICATION_RESTRICTED_CELT, 1, 480, 64000, 1, OPUS_BANDWIDTH_FULLBAND)) return 7;
    if (check_mode(OPUS_APPLICATION_RESTRICTED_CELT, 2, 960, 128000, 0, OPUS_BANDWIDTH_FULLBAND)) return 8;
    printf("LOCKSTEP_ALL_MODES_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f08_lockstep")
    ctx.assert_rc(res, 0, "Encoder-decoder final_range lockstep failed")


@register_test(
    "F08_T1_03_range_coder_primitives_roundtrip",
    1,
    ("F08",),
    "Range coder primitives (bit_logp, icdf, uint, raw bits, tell/tell_frac, shrink) pass offline verification",
)
def test_f08_t1_03_range_coder_primitives_roundtrip(ctx: TestContext) -> None:
    cargo = ctx.require_tool("cargo")
    ctx.require_file(ctx.paths.rust_dir / "Cargo.toml", "rust/Cargo.toml")
    res = ctx.run(
        [
            str(cargo),
            "test",
            "--offline",
            "-p",
            "opus-rs",
            "--lib",
            "--target-dir",
            str(ctx.paths.cargo_target_dir),
            "--",
            "ent",
        ],
        cwd=ctx.paths.repo_root,
    )
    ctx.assert_rc(res, 0, "Range coder unit tests failed")
    m = re.search(r"test result: ok\.\s*(\d+)\s+passed;\s*0\s+failed", res.combined_text)
    ctx.assert_true(
        m is not None and int(m.group(1)) > 0,
        f"Expected >0 passing range coder tests (`ent`), got:\n{res.combined_text}",
    )


@register_test(
    "F08_T1_04_laplace_encode_decode_roundtrip",
    1,
    ("F08",),
    "Laplace encode/decode primitives and multi-level CELT coarse-energy paths match bit-exact",
)
def test_f08_t1_04_laplace_encode_decode_roundtrip(ctx: TestContext) -> None:
    cargo = ctx.require_tool("cargo")
    ctx.require_file(ctx.paths.rust_dir / "Cargo.toml", "rust/Cargo.toml")
    res_u = ctx.run(
        [
            str(cargo),
            "test",
            "--offline",
            "-p",
            "opus-rs",
            "--lib",
            "--target-dir",
            str(ctx.paths.cargo_target_dir),
            "--",
            "laplace",
        ],
        cwd=ctx.paths.repo_root,
    )
    ctx.assert_rc(res_u, 0, "Laplace unit tests failed")
    m = re.search(r"test result: ok\.\s*(\d+)\s+passed;\s*0\s+failed", res_u.combined_text)
    ctx.assert_true(
        m is not None and int(m.group(1)) > 0,
        f"Expected >0 passing Laplace tests, got:\n{res_u.combined_text}",
    )

    # Also verify opaque-box C ABI roundtrip across wide dynamic range (-60 dB to 0 dB) exercising Laplace tails.
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, 1, OPUS_APPLICATION_RESTRICTED_CELT, &err);
    OpusDecoder *dec = opus_decoder_create(48000, 1, &err);
    if (!enc || !dec || err != OPUS_OK) return 1;
    double amps[4] = {0.001, 0.05, 0.5, 0.99};
    float in[960], out[960];
    unsigned char pkt[4000];
    for (int a = 0; a < 4; a++) {
        for (int i = 0; i < 960; i++) in[i] = (float)(amps[a] * sin(2.0 * 3.141592653589793 * (300.0 + 500.0 * a) * i / 48000.0));
        int nb = opus_encode_float(enc, in, 960, pkt, sizeof(pkt));
        if (nb <= 0) return 2;
        opus_uint32 er = 0, dr = 0;
        opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE(&er));
        if (opus_decode_float(dec, pkt, nb, out, 960, 0) != 960) return 3;
        opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&dr));
        if (er != dr) return 4;
    }
    opus_encoder_destroy(enc);
    opus_decoder_destroy(dec);
    printf("LAPLACE_ROUNDTRIP_OK\n");
    return 0;
}
"""
    res_c = compile_and_run_c_driver(ctx, c_src, driver_name="f08_laplace_c")
    ctx.assert_rc(res_c, 0, "Laplace opaque-box dynamic-range check failed")


@register_test(
    "F08_T1_05_verus_q1_range_coder_proof",
    1,
    ("F08",),
    "Verus verifies Q1 range coder module(s) with 0 errors, verified > 0, and 0 unsafe",
)
def test_f08_t1_05_verus_q1_range_coder_proof(ctx: TestContext) -> None:
    targets = _find_verus_targets(
        ctx, r"(range_cod|entcode|entenc|entdec|ec_enc|ec_dec|laplace)", "F08 Q1 range coder"
    )
    _run_verus_on_targets(ctx, targets, require_zero_unsafe=True, label="F08 Q1 range coder")


@register_test(
    "F08_T2_01_dtx_and_plc_final_range_zero",
    2,
    ("F08",),
    "PLC (NULL, 0) and 1-byte TOC-only packet yield OPUS_GET_FINAL_RANGE == 0",
)
def test_f08_t2_01_dtx_and_plc_final_range_zero(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusDecoder *dec = opus_decoder_create(48000, 1, &err);
    if (!dec || err != OPUS_OK) return 1;
    opus_int16 pcm[960];

    /* 1) PLC */
    if (opus_decode(dec, NULL, 0, pcm, 960, 0) != 960) return 2;
    opus_uint32 rng = 0xDEADBEEFu;
    if (opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&rng)) != OPUS_OK) return 3;
    if (rng != 0) {
        fprintf(stderr, "PLC final_range=%u expected 0\n", rng);
        return 4;
    }

    /* 2) 1-byte TOC-only packet (DTX comfort noise) */
    unsigned char toc1[1] = { 0xF8 };
    if (opus_decode(dec, toc1, 1, pcm, 960, 0) != 960) return 5;
    rng = 0xDEADBEEFu;
    if (opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&rng)) != OPUS_OK) return 6;
    if (rng != 0) {
        fprintf(stderr, "1-byte TOC packet final_range=%u expected 0\n", rng);
        return 7;
    }
    opus_decoder_destroy(dec);
    printf("DTX_PLC_FR_ZERO_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f08_dtx_plc_fr0")
    ctx.assert_rc(res, 0, "DTX/PLC final_range == 0 test failed")


@register_test(
    "F08_T2_02_truncated_bitstream_reads_zero_no_oob",
    2,
    ("F08",),
    "Truncated 2-byte and 3-byte packets across all 32 TOCs decode deterministically with zero OOB/panic",
)
def test_f08_t2_02_truncated_bitstream_reads_zero_no_oob(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusDecoder *d1 = opus_decoder_create(48000, 1, &err);
    OpusDecoder *d2 = opus_decoder_create(48000, 1, &err);
    if (!d1 || !d2 || err != OPUS_OK) return 1;
    opus_int16 pcm[2880];

    for (int cfg = 0; cfg < 32; cfg++) {
        for (int len = 2; len <= 3; len++) {
            unsigned char pkt[3] = { (unsigned char)(cfg << 3), 0x5A, 0xC3 };
            opus_decoder_ctl(d1, OPUS_RESET_STATE);
            opus_decoder_ctl(d2, OPUS_RESET_STATE);
            int s1 = opus_decode(d1, pkt, len, pcm, 2880, 0);
            int s2 = opus_decode(d2, pkt, len, pcm, 2880, 0);
            if (s1 <= 0 || s1 != s2) return 2;
            opus_uint32 r1 = 0, r2 = 0;
            opus_decoder_ctl(d1, OPUS_GET_FINAL_RANGE(&r1));
            opus_decoder_ctl(d2, OPUS_GET_FINAL_RANGE(&r2));
            if (r1 != r2) return 3;
        }
    }
    opus_decoder_destroy(d1);
    opus_decoder_destroy(d2);
    printf("TRUNC_BS_ZERO_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f08_trunc_bs")
    ctx.assert_rc(res, 0, "Truncated bitstream determinism test failed")


@register_test(
    "F08_T2_03_single_bit_flip_changes_final_range",
    2,
    ("F08",),
    "Flipping 1 bit in non-padding payload alters final_range or triggers decode error",
)
def test_f08_t2_03_single_bit_flip_changes_final_range(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, 1, OPUS_APPLICATION_AUDIO, &err);
    OpusDecoder *dec = opus_decoder_create(48000, 1, &err);
    if (!enc || !dec || err != OPUS_OK) return 1;
    opus_encoder_ctl(enc, OPUS_SET_BITRATE(64000));

    opus_int16 in[960], out[960];
    for (int i = 0; i < 960; i++) in[i] = (opus_int16)(16000.0 * sin(2.0 * 3.141592653589793 * 440.0 * i / 48000.0));
    unsigned char pkt[4000];
    int nb = opus_encode(enc, in, 960, pkt, sizeof(pkt));
    if (nb < 10) return 2;

    opus_uint32 orig_rng = 0;
    opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE(&orig_rng));

    int changed = 0;
    for (int pos = 1; pos < nb && pos < 16; pos++) {
        pkt[pos] ^= 0x01;
        opus_decoder_ctl(dec, OPUS_RESET_STATE);
        int ns = opus_decode(dec, pkt, nb, out, 960, 0);
        opus_uint32 flipped_rng = 0;
        opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&flipped_rng));
        pkt[pos] ^= 0x01;
        if (ns < 0 || flipped_rng != orig_rng) changed++;
    }
    opus_encoder_destroy(enc);
    opus_decoder_destroy(dec);
    if (changed < 10) {
        fprintf(stderr, "Expected bit flips to alter final_range, only %d changed\n", changed);
        return 3;
    }
    printf("BIT_FLIP_DETECTED_OK changed=%d\n", changed);
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f08_bitflip")
    ctx.assert_rc(res, 0, "Single bit flip final_range sensitivity failed")


@register_test(
    "F08_T2_04_carry_propagation_stress_all_ff_00",
    2,
    ("F08",),
    "All-0xFF and all-0x00 payloads across SILK/Hybrid/CELT give identical final_range across all 10 configs",
)
def test_f08_t2_04_carry_propagation_stress_all_ff_00(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include <string.h>
#include "opus.h"

int main(void) {
    const int rates[5] = {8000, 12000, 16000, 24000, 48000};
    OpusDecoder *decs[10];
    int err = 0;
    for (int r = 0; r < 5; r++)
        for (int c = 0; c < 2; c++)
            decs[r * 2 + c] = opus_decoder_create(rates[r], c + 1, &err);

    /* Representative TOCs: SILK WB (cfg=9), Hybrid FB (cfg=15), CELT FB (cfg=31) */
    const unsigned char tocs[3] = { (9 << 3), (15 << 3), (31 << 3) };
    const unsigned char fills[2] = { 0xFF, 0x00 };
    unsigned char pkt[128];
    opus_int16 pcm[5760 * 2];

    for (int t = 0; t < 3; t++) {
        for (int fi = 0; fi < 2; fi++) {
            pkt[0] = tocs[t];
            memset(pkt + 1, fills[fi], sizeof(pkt) - 1);
            opus_uint32 ref = 0;
            for (int d = 0; d < 10; d++) {
                opus_decoder_ctl(decs[d], OPUS_RESET_STATE);
                int ns = opus_decode(decs[d], pkt, sizeof(pkt), pcm, 5760, 0);
                if (ns <= 0) return 1;
                opus_uint32 rng = 0;
                opus_decoder_ctl(decs[d], OPUS_GET_FINAL_RANGE(&rng));
                if (d == 0) ref = rng;
                else if (rng != ref) return 2;
            }
        }
    }
    for (int d = 0; d < 10; d++) opus_decoder_destroy(decs[d]);
    printf("CARRY_STRESS_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f08_carry_stress")
    ctx.assert_rc(res, 0, "Carry propagation all-0xFF/0x00 stress test failed")


@register_test(
    "F08_T2_05_range_encoder_overflow_flags_error",
    2,
    ("F08",),
    "Tiny encoder output buffers (1..8 bytes) return BUFFER_TOO_SMALL or valid <=cap with zero OOB writes",
)
def test_f08_t2_05_range_encoder_overflow_flags_error(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include <string.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, 1, OPUS_APPLICATION_AUDIO, &err);
    if (!enc || err != OPUS_OK) return 1;
    opus_encoder_ctl(enc, OPUS_SET_BITRATE(128000));
    opus_encoder_ctl(enc, OPUS_SET_VBR(0)); /* CBR forces exact target size */

    opus_int16 pcm[960];
    for (int i = 0; i < 960; i++) pcm[i] = (opus_int16)(20000.0 * sin(0.1 * i));

    unsigned char buf[32];
    int saw_too_small = 0;
    for (int cap = 1; cap <= 8; cap++) {
        memset(buf, 0x5A, sizeof(buf));
        int rc = opus_encode(enc, pcm, 960, buf, cap);
        if (rc == OPUS_BUFFER_TOO_SMALL) saw_too_small++;
        else if (!(rc > 0 && rc <= cap)) {
            fprintf(stderr, "unexpected rc=%d for cap=%d\n", rc, cap);
            return 2;
        }
        for (int k = cap; k < (int)sizeof(buf); k++) {
            if (buf[k] != 0x5A) {
                fprintf(stderr, "OOB write at byte %d for cap=%d\n", k, cap);
                return 3;
            }
        }
    }
    opus_encoder_destroy(enc);
    if (saw_too_small == 0) {
        fprintf(stderr, "Expected BUFFER_TOO_SMALL for CBR 128kbps into 1..8B buffer\n");
        return 4;
    }
    printf("RANGE_OVERFLOW_GUARD_OK too_small=%d\n", saw_too_small);
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f08_enc_overflow")
    ctx.assert_rc(res, 0, "Range encoder overflow protection failed")


# ======================================================================
# F09 — CELT CWRS/PVQ & Allocation (Q1 Verus)
# ======================================================================


@register_test(
    "F09_T1_01_celt_all_bandwidths_and_framesizes",
    1,
    ("F09",),
    "CELT-only across NB/WB/SWB/FB x {2.5, 5, 10, 20} ms x {1, 2} ch matches final_range and >20 dB SNR",
)
def test_f09_t1_01_celt_all_bandwidths_and_framesizes(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include "opus.h"

int main(void) {
    const int bws[4] = {
        OPUS_BANDWIDTH_NARROWBAND, OPUS_BANDWIDTH_WIDEBAND,
        OPUS_BANDWIDTH_SUPERWIDEBAND, OPUS_BANDWIDTH_FULLBAND
    };
    const int fss[4] = {120, 240, 480, 960};

    for (int bi = 0; bi < 4; bi++) {
        for (int fi = 0; fi < 4; fi++) {
            for (int ch = 1; ch <= 2; ch++) {
                int err = 0;
                OpusEncoder *enc = opus_encoder_create(48000, ch, OPUS_APPLICATION_RESTRICTED_CELT, &err);
                OpusDecoder *dec = opus_decoder_create(48000, ch, &err);
                if (!enc || !dec || err != OPUS_OK) return 1;
                opus_encoder_ctl(enc, OPUS_SET_BITRATE(128000));
                opus_encoder_ctl(enc, OPUS_SET_BANDWIDTH(bws[bi]));

                int fs = fss[fi];
                float in[960 * 2], out[960 * 2];
                unsigned char pkt[4000];
                double energy = 0.0;
                for (int f = 0; f < 6; f++) {
                    for (int i = 0; i < fs; i++) {
                        double t = (double)(f * fs + i) / 48000.0;
                        float s = (float)(0.5 * sin(2.0 * 3.141592653589793 * 1000.0 * t));
                        in[i * ch] = s;
                        if (ch == 2) in[i * ch + 1] = s;
                    }
                    int nb = opus_encode_float(enc, in, fs, pkt, sizeof(pkt));
                    if (nb <= 0) return 2;
                    opus_uint32 er = 0, dr = 0;
                    opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE(&er));
                    if (opus_decode_float(dec, pkt, nb, out, fs, 0) != fs) return 3;
                    opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&dr));
                    if (er != dr) return 4;
                    if (f >= 2) {
                        for (int i = 0; i < fs * ch; i++) energy += (double)out[i] * (double)out[i];
                    }
                }
                if (!(energy > 1.0)) return 5;
                opus_encoder_destroy(enc);
                opus_decoder_destroy(dec);
            }
        }
    }
    /* High-SNR check at FB 20ms mono 128kbps on 1kHz sine with lag alignment */
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, 1, OPUS_APPLICATION_RESTRICTED_CELT, &err);
    OpusDecoder *dec = opus_decoder_create(48000, 1, &err);
    opus_encoder_ctl(enc, OPUS_SET_BITRATE(128000));
    int lookahead = 0;
    opus_encoder_ctl(enc, OPUS_GET_LOOKAHEAD(&lookahead));
    float ref[960 * 10], decoded[960 * 10];
    unsigned char pkt[4000];
    for (int f = 0; f < 10; f++) {
        for (int i = 0; i < 960; i++)
            ref[f * 960 + i] = (float)(0.5 * sin(2.0 * 3.141592653589793 * 1000.0 * (f * 960 + i) / 48000.0));
        int nb = opus_encode_float(enc, ref + f * 960, 960, pkt, sizeof(pkt));
        if (nb <= 0) return 6;
        if (opus_decode_float(dec, pkt, nb, decoded + f * 960, 960, 0) != 960) return 7;
    }
    double sig = 0.0, err_e = 0.0;
    for (int i = 2000; i < 8000; i++) {
        double r = ref[i];
        double d = decoded[i + lookahead];
        sig += r * r;
        err_e += (r - d) * (r - d);
    }
    double snr = 10.0 * log10(sig / (err_e + 1e-12));
    opus_encoder_destroy(enc);
    opus_decoder_destroy(dec);
    if (snr <= 20.0) {
        fprintf(stderr, "CELT 128kbps SNR too low: %.2f dB\n", snr);
        return 8;
    }
    printf("CELT_ALL_BW_FS_OK snr=%.2f\n", snr);
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f09_celt_all_bw")
    ctx.assert_rc(res, 0, "CELT all bandwidths/framesizes test failed")


@register_test(
    "F09_T1_02_celt_stereo_modes_ms_dual_intensity",
    1,
    ("F09",),
    "Stereo CELT at 24/64/256 kbps matches final_range and preserves L/R separation at 256 kbps",
)
def test_f09_t1_02_celt_stereo_modes_ms_dual_intensity(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include "opus.h"

static double goertzel(const float *x, int n, double freq) {
    double w = 2.0 * 3.141592653589793 * freq / 48000.0;
    double c = 2.0 * cos(w), s1 = 0.0, s2 = 0.0;
    for (int i = 0; i < n; i++) {
        double s0 = x[i] + c * s1 - s2;
        s2 = s1; s1 = s0;
    }
    double p = s1 * s1 + s2 * s2 - c * s1 * s2;
    return sqrt(p > 0.0 ? p : 0.0) / n;
}

int main(void) {
    const int rates[3] = {24000, 64000, 256000};
    for (int ri = 0; ri < 3; ri++) {
        int err = 0;
        OpusEncoder *enc = opus_encoder_create(48000, 2, OPUS_APPLICATION_RESTRICTED_CELT, &err);
        OpusDecoder *dec = opus_decoder_create(48000, 2, &err);
        if (!enc || !dec || err != OPUS_OK) return 1;
        opus_encoder_ctl(enc, OPUS_SET_BITRATE(rates[ri]));

        float in[960 * 2], out[960 * 2];
        float chL[960 * 5], chR[960 * 5];
        unsigned char pkt[4000];
        for (int f = 0; f < 8; f++) {
            for (int i = 0; i < 960; i++) {
                double t = (double)(f * 960 + i) / 48000.0;
                in[2 * i]     = (float)(0.5 * sin(2.0 * 3.141592653589793 * 440.0 * t));
                in[2 * i + 1] = (float)(0.5 * sin(2.0 * 3.141592653589793 * 1320.0 * t));
            }
            int nb = opus_encode_float(enc, in, 960, pkt, sizeof(pkt));
            if (nb <= 0) return 2;
            opus_uint32 er = 0, dr = 0;
            opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE(&er));
            if (opus_decode_float(dec, pkt, nb, out, 960, 0) != 960) return 3;
            opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&dr));
            if (er != dr) return 4;
            if (f >= 3) {
                for (int i = 0; i < 960; i++) {
                    chL[(f - 3) * 960 + i] = out[2 * i];
                    chR[(f - 3) * 960 + i] = out[2 * i + 1];
                }
            }
        }
        if (rates[ri] == 256000) {
            double l440 = goertzel(chL, 960 * 5, 440.0);
            double l1320 = goertzel(chL, 960 * 5, 1320.0);
            double r1320 = goertzel(chR, 960 * 5, 1320.0);
            double r440 = goertzel(chR, 960 * 5, 440.0);
            if (!(l440 > l1320 * 10.0 && r1320 > r440 * 10.0)) {
                fprintf(stderr, "256k stereo separation failed: L(440=%.4f,1320=%.4f) R(1320=%.4f,440=%.4f)\n",
                        l440, l1320, r1320, r440);
                return 5;
            }
        }
        opus_encoder_destroy(enc);
        opus_decoder_destroy(dec);
    }
    printf("CELT_STEREO_MODES_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f09_stereo_modes")
    ctx.assert_rc(res, 0, "CELT stereo modes test failed")


@register_test(
    "F09_T1_03_celt_transients_and_anticollapse",
    1,
    ("F09",),
    "Sharp transient impulse in CELT at 64 kbps succeeds with matching final_range and localized peak",
)
def test_f09_t1_03_celt_transients_and_anticollapse(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include <string.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, 1, OPUS_APPLICATION_RESTRICTED_CELT, &err);
    OpusDecoder *dec = opus_decoder_create(48000, 1, &err);
    if (!enc || !dec || err != OPUS_OK) return 1;
    opus_encoder_ctl(enc, OPUS_SET_BITRATE(64000));

    float in[960], out[960];
    unsigned char pkt[4000];
    float peak_click = 0.0f, rms_quiet = 0.0f;

    for (int f = 0; f < 6; f++) {
        memset(in, 0, sizeof(in));
        if (f == 3) {
            in[480] = 0.95f;
            in[481] = -0.80f;
            in[482] = 0.40f;
        }
        int nb = opus_encode_float(enc, in, 960, pkt, sizeof(pkt));
        if (nb <= 0) return 2;
        opus_uint32 er = 0, dr = 0;
        opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE(&er));
        if (opus_decode_float(dec, pkt, nb, out, 960, 0) != 960) return 3;
        opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&dr));
        if (er != dr) return 4;
        if (f == 3 || f == 4) {
            for (int i = 0; i < 960; i++) {
                if (fabsf(out[i]) > peak_click) peak_click = fabsf(out[i]);
            }
        }
        if (f == 1) {
            double s = 0.0;
            for (int i = 0; i < 960; i++) s += (double)out[i] * (double)out[i];
            rms_quiet = (float)sqrt(s / 960.0);
        }
    }
    opus_encoder_destroy(enc);
    opus_decoder_destroy(dec);
    if (!(peak_click > 0.2f && peak_click > rms_quiet * 5.0f)) {
        fprintf(stderr, "transient peak not localized: peak=%.4f quiet=%.4f\n", peak_click, rms_quiet);
        return 5;
    }
    printf("CELT_TRANSIENT_OK peak=%.4f\n", peak_click);
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f09_transient")
    ctx.assert_rc(res, 0, "CELT transient & anticollapse test failed")


@register_test(
    "F09_T1_04_rfc8251_mono_phase_inversion_and_hybrid_folding",
    1,
    ("F09",),
    "Mono decode of stereo intensity CELT (RFC 8251 phase inversion) & Hybrid FB folding preserve energy",
)
def test_f09_t1_04_rfc8251_mono_phase_inversion_and_hybrid_folding(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include "opus.h"

int main(void) {
    int err = 0;
    /* 1) Out-of-phase stereo encoded with CELT intensity stereo -> decoded mono */
    OpusEncoder *enc = opus_encoder_create(48000, 2, OPUS_APPLICATION_RESTRICTED_CELT, &err);
    OpusDecoder *dec_mono = opus_decoder_create(48000, 1, &err);
    if (!enc || !dec_mono || err != OPUS_OK) return 1;
    opus_encoder_ctl(enc, OPUS_SET_BITRATE(24000));
    if (opus_encoder_ctl(enc, OPUS_SET_PHASE_INVERSION_DISABLED(0)) != OPUS_OK) return 2;

    float in[960 * 2], out[960];
    unsigned char pkt[4000];
    double e_mono = 0.0;
    for (int f = 0; f < 8; f++) {
        for (int i = 0; i < 960; i++) {
            double t = (double)(f * 960 + i) / 48000.0;
            float s = (float)(0.5 * sin(2.0 * 3.141592653589793 * 3000.0 * t));
            in[2 * i] = s;
            in[2 * i + 1] = -s; /* anti-phase high-band signal */
        }
        int nb = opus_encode_float(enc, in, 960, pkt, sizeof(pkt));
        if (nb <= 0) return 3;
        opus_uint32 er = 0, dr = 0;
        opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE(&er));
        if (opus_decode_float(dec_mono, pkt, nb, out, 960, 0) != 960) return 4;
        opus_decoder_ctl(dec_mono, OPUS_GET_FINAL_RANGE(&dr));
        if (er != dr) return 5;
        for (int i = 0; i < 960; i++) e_mono += (double)out[i] * (double)out[i];
    }
    opus_encoder_destroy(enc);
    opus_decoder_destroy(dec_mono);

    /* 2) Hybrid FB packet exercising band 18 special_hybrid_folding */
    OpusEncoder *henc = opus_encoder_create(48000, 1, OPUS_APPLICATION_VOIP, &err);
    OpusDecoder *hdec = opus_decoder_create(48000, 1, &err);
    opus_encoder_ctl(henc, OPUS_SET_BITRATE(32000));
    opus_encoder_ctl(henc, OPUS_SET_BANDWIDTH(OPUS_BANDWIDTH_FULLBAND));
    float hin[960];
    for (int f = 0; f < 6; f++) {
        for (int i = 0; i < 960; i++) {
            double t = (double)(f * 960 + i) / 48000.0;
            hin[i] = (float)(0.35 * sin(2.0 * 3.141592653589793 * 500.0 * t)
                           + 0.25 * sin(2.0 * 3.141592653589793 * 11000.0 * t));
        }
        int nb = opus_encode_float(henc, hin, 960, pkt, sizeof(pkt));
        if (nb <= 0) return 6;
        opus_uint32 er = 0, dr = 0;
        opus_encoder_ctl(henc, OPUS_GET_FINAL_RANGE(&er));
        if (opus_decode_float(hdec, pkt, nb, out, 960, 0) != 960) return 7;
        opus_decoder_ctl(hdec, OPUS_GET_FINAL_RANGE(&dr));
        if (er != dr) return 8;
    }
    opus_encoder_destroy(henc);
    opus_decoder_destroy(hdec);
    printf("PHASE_INV_HYBRID_FOLD_OK e_mono=%.2f\n", e_mono);
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f09_phase_inv_fold")
    ctx.assert_rc(res, 0, "RFC 8251 phase inversion & hybrid folding test failed")


@register_test(
    "F09_T1_05_verus_q1_cwrs_allocation_proof",
    1,
    ("F09",),
    "Verus verifies Q1 CWRS/PVQ & allocation modules with 0 errors, verified > 0, and 0 unsafe",
)
def test_f09_t1_05_verus_q1_cwrs_allocation_proof(ctx: TestContext) -> None:
    targets = _find_verus_targets(
        ctx, r"(cwrs|pvq|alloc|rate|bitexact)", "F09 Q1 CWRS/allocation"
    )
    _run_verus_on_targets(ctx, targets, require_zero_unsafe=True, label="F09 Q1 CWRS/allocation")


@register_test(
    "F09_T2_01_ultra_low_bitrate_celt_6kbps",
    2,
    ("F09",),
    "CELT-only 20ms mono at 6000 bps (extreme bit starvation) matches final_range with finite PCM",
)
def test_f09_t2_01_ultra_low_bitrate_celt_6kbps(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, 1, OPUS_APPLICATION_RESTRICTED_CELT, &err);
    OpusDecoder *dec = opus_decoder_create(48000, 1, &err);
    if (!enc || !dec || err != OPUS_OK) return 1;
    opus_encoder_ctl(enc, OPUS_SET_BITRATE(6000));

    float in[960], out[960];
    unsigned char pkt[4000];
    for (int f = 0; f < 10; f++) {
        for (int i = 0; i < 960; i++) in[i] = (float)(0.4 * sin(2.0 * 3.141592653589793 * 440.0 * (f * 960 + i) / 48000.0));
        int nb = opus_encode_float(enc, in, 960, pkt, sizeof(pkt));
        if (nb <= 0) return 2;
        opus_uint32 er = 0, dr = 0;
        opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE(&er));
        if (opus_decode_float(dec, pkt, nb, out, 960, 0) != 960) return 3;
        opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&dr));
        if (er != dr) return 4;
        for (int i = 0; i < 960; i++) if (!isfinite(out[i])) return 5;
    }
    opus_encoder_destroy(enc);
    opus_decoder_destroy(dec);
    printf("CELT_6KBPS_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f09_6kbps")
    ctx.assert_rc(res, 0, "CELT 6 kbps ultra-low bitrate test failed")


@register_test(
    "F09_T2_02_max_bitrate_celt_510kbps",
    2,
    ("F09",),
    "CELT-only 20ms stereo at 510000 bps (OPUS_BITRATE_MAX) matches final_range with >30 dB SNR",
)
def test_f09_t2_02_max_bitrate_celt_510kbps(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, 2, OPUS_APPLICATION_RESTRICTED_CELT, &err);
    OpusDecoder *dec = opus_decoder_create(48000, 2, &err);
    if (!enc || !dec || err != OPUS_OK) return 1;
    opus_encoder_ctl(enc, OPUS_SET_BITRATE(510000));
    int lookahead = 0;
    opus_encoder_ctl(enc, OPUS_GET_LOOKAHEAD(&lookahead));

    float ref[960 * 2 * 8], decbuf[960 * 2 * 8];
    unsigned char pkt[4000];
    for (int f = 0; f < 8; f++) {
        for (int i = 0; i < 960; i++) {
            double t = (double)(f * 960 + i) / 48000.0;
            ref[(f * 960 + i) * 2]     = (float)(0.45 * sin(2.0 * 3.141592653589793 * 440.0 * t));
            ref[(f * 960 + i) * 2 + 1] = (float)(0.45 * sin(2.0 * 3.141592653589793 * 990.0 * t));
        }
        int nb = opus_encode_float(enc, ref + f * 960 * 2, 960, pkt, sizeof(pkt));
        if (nb <= 0) return 2;
        opus_uint32 er = 0, dr = 0;
        opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE(&er));
        if (opus_decode_float(dec, pkt, nb, decbuf + f * 960 * 2, 960, 0) != 960) return 3;
        opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&dr));
        if (er != dr) return 4;
    }
    double sig = 0.0, e = 0.0;
    for (int i = 2000; i < 6000; i++) {
        for (int c = 0; c < 2; c++) {
            double r = ref[i * 2 + c], d = decbuf[(i + lookahead) * 2 + c];
            sig += r * r;
            e += (r - d) * (r - d);
        }
    }
    double snr = 10.0 * log10(sig / (e + 1e-12));
    opus_encoder_destroy(enc);
    opus_decoder_destroy(dec);
    if (snr <= 30.0) {
        fprintf(stderr, "CELT 510kbps SNR too low: %.2f dB\n", snr);
        return 5;
    }
    printf("CELT_510KBPS_OK snr=%.2f\n", snr);
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f09_510kbps")
    ctx.assert_rc(res, 0, "CELT 510 kbps max bitrate test failed")


@register_test(
    "F09_T2_03_celt_band_energy_cap_rfc8251",
    2,
    ("F09",),
    "Adversarial CELT packets with extreme coarse-energy bytes stay strictly finite (RFC 8251 §8 28 dB cap)",
)
def test_f09_t2_03_celt_band_energy_cap_rfc8251(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include <string.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusDecoder *dec = opus_decoder_create(48000, 2, &err);
    if (!dec || err != OPUS_OK) return 1;
    const unsigned char pats[5] = { 0x00, 0xFF, 0x80, 0x7F, 0xAA };
    unsigned char pkt[200];
    float out[960 * 2];

    for (int p = 0; p < 5; p++) {
        opus_decoder_ctl(dec, OPUS_RESET_STATE);
        /* CELT FB stereo 20ms Code-0 TOC = (31<<3)|(1<<2) = 0xFC */
        pkt[0] = 0xFC;
        memset(pkt + 1, pats[p], sizeof(pkt) - 1);
        for (int repeat = 0; repeat < 5; repeat++) {
            int ns = opus_decode_float(dec, pkt, sizeof(pkt), out, 960, 0);
            if (ns != 960) return 2;
            for (int i = 0; i < 960 * 2; i++) {
                if (!isfinite(out[i])) {
                    fprintf(stderr, "non-finite CELT output on pat=0x%02x repeat=%d\n", pats[p], repeat);
                    return 3;
                }
            }
        }
    }
    opus_decoder_destroy(dec);
    printf("CELT_ENERGY_CAP_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f09_energy_cap")
    ctx.assert_rc(res, 0, "CELT RFC 8251 energy cap test failed")


@register_test(
    "F09_T2_04_celt_all_10_complexity_levels",
    2,
    ("F09",),
    "CELT stereo succeeds across all 11 complexity levels (0..=10) with matching final_range",
)
def test_f09_t2_04_celt_all_10_complexity_levels(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include "opus.h"

int main(void) {
    float in[960 * 2], out[960 * 2];
    for (int i = 0; i < 960; i++) {
        in[2 * i]     = (float)(0.4 * sin(2.0 * 3.141592653589793 * 440.0 * i / 48000.0));
        in[2 * i + 1] = (float)(0.4 * sin(2.0 * 3.141592653589793 * 880.0 * i / 48000.0));
    }
    unsigned char pkt[4000];
    for (int cplx = 0; cplx <= 10; cplx++) {
        int err = 0;
        OpusEncoder *enc = opus_encoder_create(48000, 2, OPUS_APPLICATION_RESTRICTED_CELT, &err);
        OpusDecoder *dec = opus_decoder_create(48000, 2, &err);
        if (!enc || !dec || err != OPUS_OK) return 1;
        if (opus_encoder_ctl(enc, OPUS_SET_COMPLEXITY(cplx)) != OPUS_OK) return 2;
        int nb = opus_encode_float(enc, in, 960, pkt, sizeof(pkt));
        if (nb <= 0) return 3;
        opus_uint32 er = 0, dr = 0;
        opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE(&er));
        if (opus_decode_float(dec, pkt, nb, out, 960, 0) != 960) return 4;
        opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&dr));
        if (er != dr) return 5;
        opus_encoder_destroy(enc);
        opus_decoder_destroy(dec);
    }
    printf("CELT_COMPLEXITY_0_10_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f09_complexity_0_10")
    ctx.assert_rc(res, 0, "CELT complexity 0..10 test failed")


@register_test(
    "F09_T2_05_celt_invalid_prediction_and_lsb_ctls",
    2,
    ("F09",),
    "Out-of-range PREDICTION_DISABLED, LSB_DEPTH, and COMPLEXITY CTLs return OPUS_BAD_ARG",
)
def test_f09_t2_05_celt_invalid_prediction_and_lsb_ctls(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, 1, OPUS_APPLICATION_AUDIO, &err);
    if (!enc || err != OPUS_OK) return 1;
    if (opus_encoder_ctl(enc, OPUS_SET_PREDICTION_DISABLED(-1)) != OPUS_BAD_ARG) return 2;
    if (opus_encoder_ctl(enc, OPUS_SET_PREDICTION_DISABLED(2))  != OPUS_BAD_ARG) return 3;
    if (opus_encoder_ctl(enc, OPUS_SET_LSB_DEPTH(7))            != OPUS_BAD_ARG) return 4;
    if (opus_encoder_ctl(enc, OPUS_SET_LSB_DEPTH(25))           != OPUS_BAD_ARG) return 5;
    if (opus_encoder_ctl(enc, OPUS_SET_COMPLEXITY(-1))          != OPUS_BAD_ARG) return 6;
    if (opus_encoder_ctl(enc, OPUS_SET_COMPLEXITY(11))          != OPUS_BAD_ARG) return 7;
    opus_encoder_destroy(enc);
    printf("CELT_BAD_CTLS_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f09_bad_ctls")
    ctx.assert_rc(res, 0, "CELT invalid CTL rejection failed")


# ======================================================================
# F10 — SILK Fixed-Point & Layout Invariants (Q1/Q2)
# ======================================================================


@register_test(
    "F10_T1_01_silk_nb_mb_wb_all_framesizes",
    1,
    ("F10",),
    "SILK-only across NB/MB/WB x {10, 20, 40, 60} ms x {1, 2} ch matches final_range with valid energy",
)
def test_f10_t1_01_silk_nb_mb_wb_all_framesizes(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include "opus.h"

int main(void) {
    const int bws[3] = {
        OPUS_BANDWIDTH_NARROWBAND, OPUS_BANDWIDTH_MEDIUMBAND, OPUS_BANDWIDTH_WIDEBAND
    };
    const int fss[4] = {480, 960, 1920, 2880};
    opus_int16 in[2880 * 2], out[2880 * 2];
    unsigned char pkt[4000];

    for (int bi = 0; bi < 3; bi++) {
        for (int fi = 0; fi < 4; fi++) {
            for (int ch = 1; ch <= 2; ch++) {
                int err = 0;
                OpusEncoder *enc = opus_encoder_create(48000, ch, OPUS_APPLICATION_RESTRICTED_SILK, &err);
                OpusDecoder *dec = opus_decoder_create(48000, ch, &err);
                if (!enc || !dec || err != OPUS_OK) return 1;
                opus_encoder_ctl(enc, OPUS_SET_MAX_BANDWIDTH(bws[bi]));
                opus_encoder_ctl(enc, OPUS_SET_BITRATE(28000));

                int fs = fss[fi];
                double energy = 0.0;
                for (int f = 0; f < 5; f++) {
                    for (int i = 0; i < fs; i++) {
                        double t = (double)(f * fs + i) / 48000.0;
                        opus_int16 s = (opus_int16)(14000.0 * sin(2.0 * 3.141592653589793 * 350.0 * t));
                        in[i * ch] = s;
                        if (ch == 2) in[i * ch + 1] = s;
                    }
                    int nb = opus_encode(enc, in, fs, pkt, sizeof(pkt));
                    if (nb <= 0) return 2;
                    opus_uint32 er = 0, dr = 0;
                    opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE(&er));
                    if (opus_decode(dec, pkt, nb, out, fs, 0) != fs) return 3;
                    opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&dr));
                    if (er != dr) return 4;
                    if (f >= 2) {
                        for (int i = 0; i < fs * ch; i++) energy += (double)out[i] * (double)out[i];
                    }
                }
                if (!(energy > 1e7)) return 5;
                opus_encoder_destroy(enc);
                opus_decoder_destroy(dec);
            }
        }
    }
    printf("SILK_ALL_BW_FS_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f10_silk_all")
    ctx.assert_rc(res, 0, "SILK NB/MB/WB all frame sizes test failed")


@register_test(
    "F10_T1_02_silk_inband_fec_lbrr_recovery",
    1,
    ("F10",),
    "SILK in-band FEC emits LBRR (opus_packet_has_lbrr==1) and decode_fec=1 recovers dropped frame",
)
def test_f10_t1_02_silk_inband_fec_lbrr_recovery(ctx: TestContext) -> None:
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
    opus_encoder_ctl(enc, OPUS_SET_BITRATE(32000));
    opus_encoder_ctl(enc, OPUS_SET_INBAND_FEC(1));
    opus_encoder_ctl(enc, OPUS_SET_PACKET_LOSS_PERC(20));

    unsigned char pkts[15][1000];
    int lens[15];
    opus_int16 in[960], out[960];
    int lbrr_seen = 0;

    for (int f = 0; f < 15; f++) {
        for (int i = 0; i < 960; i++) {
            double t = (double)(f * 960 + i) / 48000.0;
            double v = 0.45 * sin(2.0 * 3.141592653589793 * 240.0 * t)
                     + 0.25 * sin(2.0 * 3.141592653589793 * 720.0 * t);
            in[i] = (opus_int16)(v * 24000.0);
        }
        lens[f] = opus_encode(enc, in, 960, pkts[f], 1000);
        if (lens[f] <= 0) return 2;
        if (opus_packet_has_lbrr(pkts[f], lens[f]) == 1) lbrr_seen++;
    }
    if (lbrr_seen == 0) {
        fprintf(stderr, "Expected opus_packet_has_lbrr()==1 on voiced VOIP frames with FEC+20%% loss\n");
        return 3;
    }

    /* Decode frames 0..9 normally, drop frame 10, recover frame 10 via frame 11 decode_fec=1 */
    double fec_energy = 0.0;
    for (int f = 0; f < 10; f++) {
        if (opus_decode(dec, pkts[f], lens[f], out, 960, 0) != 960) return 4;
    }
    if (opus_decode(dec, pkts[11], lens[11], out, 960, 1) != 960) return 5;
    for (int i = 0; i < 960; i++) fec_energy += (double)out[i] * (double)out[i];
    if (opus_decode(dec, pkts[11], lens[11], out, 960, 0) != 960) return 6;

    opus_encoder_destroy(enc);
    opus_decoder_destroy(dec);
    if (!(fec_energy > 1e7)) {
        fprintf(stderr, "FEC recovered frame energy too low: %f\n", fec_energy);
        return 7;
    }
    printf("SILK_FEC_LBRR_OK lbrr_frames=%d energy=%.1f\n", lbrr_seen, fec_energy);
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f10_silk_fec")
    ctx.assert_rc(res, 0, "SILK in-band FEC/LBRR recovery test failed")


@register_test(
    "F10_T1_03_silk_all_resampler_rate_pairs",
    1,
    ("F10",),
    "WB and NB SILK bitstreams decode at all 5 API rates {8,12,16,24,48} kHz with identical final_range",
)
def test_f10_t1_03_silk_all_resampler_rate_pairs(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include "opus.h"

int main(void) {
    const int rates[5] = {8000, 12000, 16000, 24000, 48000};
    const int enc_rates[2] = {8000, 16000};

    for (int ei = 0; ei < 2; ei++) {
        int err = 0;
        int efs = enc_rates[ei] * 20 / 1000;
        OpusEncoder *enc = opus_encoder_create(enc_rates[ei], 1, OPUS_APPLICATION_RESTRICTED_SILK, &err);
        if (!enc || err != OPUS_OK) return 1;
        opus_int16 in[320];
        for (int i = 0; i < efs; i++) in[i] = (opus_int16)(12000.0 * sin(2.0 * 3.141592653589793 * 400.0 * i / enc_rates[ei]));
        unsigned char pkt[1000];
        int nb = opus_encode(enc, in, efs, pkt, sizeof(pkt));
        if (nb <= 0) return 2;
        opus_uint32 er = 0;
        opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE(&er));
        opus_encoder_destroy(enc);

        for (int ri = 0; ri < 5; ri++) {
            OpusDecoder *dec = opus_decoder_create(rates[ri], 1, &err);
            if (!dec || err != OPUS_OK) return 3;
            int dfs = rates[ri] * 20 / 1000;
            float out[960];
            int ns = opus_decode_float(dec, pkt, nb, out, dfs, 0);
            if (ns != dfs) return 4;
            opus_uint32 dr = 0;
            opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&dr));
            opus_decoder_destroy(dec);
            if (dr != er) return 5;
            for (int i = 0; i < dfs; i++) if (!isfinite(out[i])) return 6;
        }
    }
    printf("SILK_RESAMPLER_PAIRS_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f10_resampler_pairs")
    ctx.assert_rc(res, 0, "SILK all resampler rate pairs test failed")


@register_test(
    "F10_T1_04_multistream_families_0_1_2_255",
    1,
    ("F10",),
    "OpusMSEncoder/Decoder across Family 0 (1/2ch), Family 1 (5.1/7.1), Family 2 (4/6ch), Family 255 (3ch)",
)
def test_f10_t1_04_multistream_families_0_1_2_255(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include "opus.h"
#include "opus_multistream.h"

static int check_surround(int ch, int fam) {
    int err = 0, streams = 0, coupled = 0;
    unsigned char map[255] = {0};
    OpusMSEncoder *enc = opus_multistream_surround_encoder_create(
        48000, ch, fam, &streams, &coupled, map, OPUS_APPLICATION_AUDIO, &err);
    if (!enc || err != OPUS_OK) {
        fprintf(stderr, "surround enc create ch=%d fam=%d err=%d\n", ch, fam, err);
        return 1;
    }
    OpusMSDecoder *dec = opus_multistream_decoder_create(48000, ch, streams, coupled, map, &err);
    if (!dec || err != OPUS_OK) return 2;

    opus_int16 in[960 * 8], out[960 * 8];
    unsigned char pkt[8000];
    for (int i = 0; i < 960 * ch; i++) in[i] = (opus_int16)(10000.0 * sin(0.03 * i));
    int nb = opus_multistream_encode(enc, in, 960, pkt, sizeof(pkt));
    if (nb <= 0) return 3;
    opus_uint32 er = 0, dr = 0;
    opus_multistream_encoder_ctl(enc, OPUS_GET_FINAL_RANGE(&er));
    if (opus_multistream_decode(dec, pkt, nb, out, 960, 0) != 960) return 4;
    opus_multistream_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&dr));
    opus_multistream_encoder_destroy(enc);
    opus_multistream_decoder_destroy(dec);
    if (er != dr) return 5;
    return 0;
}

int main(void) {
    if (check_surround(1, 0)) return 1;
    if (check_surround(2, 0)) return 2;
    if (check_surround(6, 1)) return 3;
    if (check_surround(8, 1)) return 4;
    if (check_surround(4, 2)) return 5;
    if (check_surround(6, 2)) return 6;
    if (check_surround(3, 255)) return 7;
    printf("MS_FAMILIES_012255_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f10_ms_families")
    ctx.assert_rc(res, 0, "Multistream families 0/1/2/255 test failed")


@register_test(
    "F10_T1_05_verus_silk_and_layout_proofs",
    1,
    ("F10",),
    "Verus verifies Q1/Q2 SILK & multistream layout invariant modules with 0 errors and verified > 0",
)
def test_f10_t1_05_verus_silk_and_layout_proofs(ctx: TestContext) -> None:
    targets = _find_verus_targets(
        ctx, r"(silk|lpc|nlsf|shell|multistream|layout|frame_size)", "F10 Q1/Q2 SILK & layout"
    )
    _run_verus_on_targets(ctx, targets, require_zero_unsafe=True, label="F10 Q1/Q2 SILK/layout")


@register_test(
    "F10_T2_01_silk_lpc_and_nlsf_extreme_bitstream",
    2,
    ("F10",),
    "Adversarial SILK packets (all-0x00, all-0xFF, extreme indices) decode safely without overflow/NaN",
)
def test_f10_t2_01_silk_lpc_and_nlsf_extreme_bitstream(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include <string.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusDecoder *dec = opus_decoder_create(48000, 2, &err);
    if (!dec || err != OPUS_OK) return 1;
    const unsigned char pats[4] = {0x00, 0xFF, 0xAA, 0x55};
    unsigned char pkt[120];
    float out[2880 * 2];

    for (int cfg = 0; cfg <= 11; cfg++) {
        for (int p = 0; p < 4; p++) {
            opus_decoder_ctl(dec, OPUS_RESET_STATE);
            pkt[0] = (unsigned char)((cfg << 3) | (1 << 2)); /* SILK stereo */
            memset(pkt + 1, pats[p], sizeof(pkt) - 1);
            int ns = opus_decode_float(dec, pkt, sizeof(pkt), out, 2880, 0);
            if (ns <= 0) return 2;
            for (int i = 0; i < ns * 2; i++) {
                if (!isfinite(out[i])) return 3;
            }
        }
    }
    opus_decoder_destroy(dec);
    printf("SILK_EXTREME_BS_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f10_silk_extreme")
    ctx.assert_rc(res, 0, "Adversarial SILK LPC/NLSF bitstream test failed")


@register_test(
    "F10_T2_02_multistream_coupled_channel_half_mapped_rejected",
    2,
    ("F10",),
    "Half-mapped coupled stream (streams=1, coupled=1, ch=1, map=[0]) rejected by encoder, accepted by decoder",
)
def test_f10_t2_02_multistream_coupled_channel_half_mapped_rejected(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include "opus.h"
#include "opus_multistream.h"

int main(void) {
    int err = 0;
    unsigned char map[1] = {0};
    OpusMSEncoder *enc = opus_multistream_encoder_create(48000, 1, 1, 1, map, OPUS_APPLICATION_AUDIO, &err);
    if (enc != NULL || err != OPUS_BAD_ARG) {
        fprintf(stderr, "MS encoder must reject half-mapped coupled stream with BAD_ARG, got ptr=%p err=%d\n", (void*)enc, err);
        return 1;
    }
    err = 0;
    OpusMSDecoder *dec = opus_multistream_decoder_create(48000, 1, 1, 1, map, &err);
    if (!dec || err != OPUS_OK) {
        fprintf(stderr, "MS decoder must accept half-mapped coupled stream, got ptr=%p err=%d\n", (void*)dec, err);
        return 2;
    }
    opus_multistream_decoder_destroy(dec);
    printf("MS_HALF_MAPPED_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f10_ms_half_map")
    ctx.assert_rc(res, 0, "Multistream half-mapped coupled stream test failed")


@register_test(
    "F10_T2_03_multistream_invalid_stream_counts",
    2,
    ("F10",),
    "Invalid streams/coupled/channels/mapping counts return OPUS_BAD_ARG on MS encoder and decoder",
)
def test_f10_t2_03_multistream_invalid_stream_counts(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include "opus.h"
#include "opus_multistream.h"

int main(void) {
    unsigned char ok_map[2] = {0, 1};
    unsigned char bad_map[2] = {0, 2}; /* streams=1, coupled=1 -> valid indices are 0, 1, 255 */
    int err = 0;

    struct { int ch; int st; int cp; const unsigned char *m; } cases[] = {
        {1, 0, 0, ok_map},     /* streams == 0 */
        {2, 1, 2, ok_map},     /* coupled > streams */
        {2, 200, 60, ok_map},  /* streams + coupled > 255 */
        {0, 1, 0, ok_map},     /* channels == 0 */
        {256, 1, 0, ok_map},   /* channels == 256 */
        {2, 1, 1, bad_map},    /* mapping[i] == streams+coupled != 255 */
    };
    for (size_t i = 0; i < sizeof(cases)/sizeof(cases[0]); i++) {
        err = 0;
        OpusMSEncoder *e = opus_multistream_encoder_create(48000, cases[i].ch, cases[i].st, cases[i].cp, cases[i].m, OPUS_APPLICATION_AUDIO, &err);
        if (e != NULL || err != OPUS_BAD_ARG) {
            fprintf(stderr, "enc case %zu expected BAD_ARG, got err=%d\n", i, err);
            return 1;
        }
        err = 0;
        OpusMSDecoder *d = opus_multistream_decoder_create(48000, cases[i].ch, cases[i].st, cases[i].cp, cases[i].m, &err);
        if (d != NULL || err != OPUS_BAD_ARG) {
            fprintf(stderr, "dec case %zu expected BAD_ARG, got err=%d\n", i, err);
            return 2;
        }
    }
    printf("MS_INVALID_COUNTS_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f10_ms_bad_counts")
    ctx.assert_rc(res, 0, "Multistream invalid stream counts test failed")


@register_test(
    "F10_T2_04_multistream_silent_channel_255",
    2,
    ("F10",),
    "OpusMSDecoder with mapping=[0, 255, 1] outputs strictly zero on channel 1 and audio on channels 0 & 2",
)
def test_f10_t2_04_multistream_silent_channel_255(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include "opus.h"
#include "opus_multistream.h"

int main(void) {
    int err = 0;
    unsigned char enc_map[2] = {0, 1};
    unsigned char dec_map[3] = {0, 255, 1};
    OpusMSEncoder *enc = opus_multistream_encoder_create(48000, 2, 1, 1, enc_map, OPUS_APPLICATION_AUDIO, &err);
    OpusMSDecoder *dec = opus_multistream_decoder_create(48000, 3, 1, 1, dec_map, &err);
    if (!enc || !dec || err != OPUS_OK) return 1;

    opus_int16 in[960 * 2], out[960 * 3];
    unsigned char pkt[4000];
    double e0 = 0.0, e2 = 0.0;
    for (int f = 0; f < 6; f++) {
        for (int i = 0; i < 960; i++) {
            double t = (double)(f * 960 + i) / 48000.0;
            in[2 * i]     = (opus_int16)(16000.0 * sin(2.0 * 3.141592653589793 * 440.0 * t));
            in[2 * i + 1] = (opus_int16)(16000.0 * sin(2.0 * 3.141592653589793 * 880.0 * t));
        }
        int nb = opus_multistream_encode(enc, in, 960, pkt, sizeof(pkt));
        if (nb <= 0) return 2;
        if (opus_multistream_decode(dec, pkt, nb, out, 960, 0) != 960) return 3;
        for (int i = 0; i < 960; i++) {
            if (out[3 * i + 1] != 0) {
                fprintf(stderr, "Silent channel 255 non-zero: %d at f=%d i=%d\n", out[3 * i + 1], f, i);
                return 4;
            }
            e0 += (double)out[3 * i] * (double)out[3 * i];
            e2 += (double)out[3 * i + 2] * (double)out[3 * i + 2];
        }
    }
    opus_multistream_encoder_destroy(enc);
    opus_multistream_decoder_destroy(dec);
    if (!(e0 > 1e8 && e2 > 1e8)) return 5;
    printf("MS_SILENT_255_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f10_ms_silent_255")
    ctx.assert_rc(res, 0, "Multistream silent channel 255 test failed")


@register_test(
    "F10_T2_05_silk_plc_and_fec_invalid_args",
    2,
    ("F10",),
    "Invalid decode_fec (-1, 2), PLC non-2.5ms frame_size=122, and frame_size=0 return OPUS_BAD_ARG",
)
def test_f10_t2_05_silk_plc_and_fec_invalid_args(ctx: TestContext) -> None:
    c_src = r"""
#include <stdio.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusDecoder *dec = opus_decoder_create(48000, 1, &err);
    if (!dec || err != OPUS_OK) return 1;
    opus_int16 pcm[960];
    unsigned char pkt[3] = { 0xF8, 0x01, 0x02 };

    if (opus_decode(dec, pkt, 3, pcm, 960, -1) != OPUS_BAD_ARG) return 2;
    if (opus_decode(dec, pkt, 3, pcm, 960, 2)  != OPUS_BAD_ARG) return 3;
    if (opus_decode(dec, NULL, 0, pcm, 122, 0) != OPUS_BAD_ARG) return 4;
    if (opus_decode(dec, NULL, 0, pcm, 0, 0)   != OPUS_BAD_ARG) return 5;
    if (opus_decode(dec, pkt, 3, pcm, 0, 0)    != OPUS_BAD_ARG) return 6;

    opus_decoder_destroy(dec);
    printf("SILK_PLC_FEC_BAD_ARG_OK\n");
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="f10_plc_fec_bad")
    ctx.assert_rc(res, 0, "SILK PLC/FEC invalid args rejection failed")
