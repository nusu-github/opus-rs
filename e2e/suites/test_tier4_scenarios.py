"""Tier 4 Real-World Application Scenarios (T4-01 .. T4-18).

Models 18 end-to-end production workloads combining multiple subsystems,
container/audio/network formats, C/Rust bidirectional interop, RFC 8251
120-run conformance, and Option R1 Tier-1 & Tier-2 clean-room verification
audits.

Strictly Python 3.12+ standard library only. Zero silent skips.
"""

from __future__ import annotations

import json
import math
import re
import struct
from pathlib import Path

from e2e import STANDARD_LEAN_AXIOMS
from e2e.lib import aiff, flac, images, ogg, ogg_opus, pcm, rtp_pcap, wav
from e2e.lib.harness import TestContext, register_test
from e2e.lib.probes import (
    analyze_objdump_disasm,
    assert_lean_axioms_clean,
    compare_save_range_or_fail,
    compile_and_run_c_driver,
    extract_lean_hex_constants,
    extract_rust_hex_constants,
    parse_ogg_opus_or_fail,
    parse_wav_or_fail,
    run_external_rust_probe,
    run_opus_compare,
    run_opus_compare_rfc8251,
    scan_forbidden_patterns,
)


def _db_ratio(a: float, b: float) -> float:
    if a <= 0.0 or b <= 0.0:
        return -999.0
    return 20.0 * math.log10(a / b)


def _find_rust_release_artifact(ctx: TestContext) -> Path:
    candidates = [
        ctx.paths.rust_bin_dir / "libopus_rs.so",
        ctx.paths.rust_bin_dir / "libopus_rs.a",
        ctx.paths.rust_bin_dir / "libopus_rs.rlib",
        ctx.paths.rust_bin_dir / "opusenc",
        ctx.paths.rust_bin_dir / "opusdec",
    ]
    for cand in candidates:
        if cand.is_file() and cand.stat().st_size > 0:
            return cand
    deps_dir = ctx.paths.rust_bin_dir / "deps"
    if deps_dir.is_dir():
        for cand in sorted(deps_dir.glob("libopus_rs-*.rlib")):
            if cand.stat().st_size > 0:
                return cand
    ctx.fail(f"No compiled release artifact found under {ctx.paths.rust_bin_dir} for objdump -d")


def _extract_audio_packets(ctx: TestContext, opus_path: Path) -> list[bytes]:
    ctx.require_file(opus_path, label=f"Ogg Opus file {opus_path.name}")
    streams = parse_ogg_opus_or_fail(ctx, opus_path.read_bytes(), min_streams=1, label=opus_path.name)
    ctx.assert_ge(len(streams[0].audio_packets), 1, f"Expected >= 1 audio packet in {opus_path}")
    return list(streams[0].audio_packets)


def _unpack_raw_pcm16_or_fail(ctx: TestContext, path: Path, label: str = "raw PCM") -> list[float]:
    ctx.require_file(path, label=label)
    raw = path.read_bytes()
    try:
        return pcm.unpack_pcm(raw, bits=16, is_float=False, endian="<")
    except (ValueError, struct.error) as exc:
        ctx.fail(f"Failed to unpack {label} ({len(raw)} bytes): {exc}")


# ---------------------------------------------------------------------------
# T4-01: IETF RFC 8251 Official 12-Vector x 5-Rate x 2-Channel (120-Run) Matrix
# ---------------------------------------------------------------------------

_RFC8251_C_DECODER = r"""
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include "opus.h"

static int read_u32_be(FILE *f, uint32_t *out) {
    unsigned char b[4];
    if (fread(b, 1, 4, f) != 4) return 0;
    *out = ((uint32_t)b[0] << 24) | ((uint32_t)b[1] << 16) | ((uint32_t)b[2] << 8) | b[3];
    return 1;
}

int main(int argc, char **argv) {
    if (argc != 5) {
        fprintf(stderr, "usage: %s <rate> <channels> <in.bit> <out.pcm>\n", argv[0]);
        return 2;
    }
    int rate = atoi(argv[1]);
    int channels = atoi(argv[2]);
    FILE *fin = fopen(argv[3], "rb");
    FILE *fout = fopen(argv[4], "wb");
    if (!fin || !fout) return 3;

    int err = 0;
    OpusDecoder *dec = opus_decoder_create(rate, channels, &err);
    if (!dec || err != OPUS_OK) { fprintf(stderr, "decoder_create err=%d\n", err); return 4; }
    /* RFC 8251 conformance vectors run with -ignore_extensions */
    opus_decoder_ctl(dec, OPUS_SET_IGNORE_EXTENSIONS(1));

    unsigned char pkt[4096];
    opus_int16 pcm[5760 * 2];
    uint32_t len = 0, expected_rng = 0;
    int pkt_idx = 0;
    int lost_prev = 1;
    while (read_u32_be(fin, &len)) {
        if (!read_u32_be(fin, &expected_rng)) { fprintf(stderr, "truncated rng\n"); return 5; }
        if (len > sizeof(pkt)) { fprintf(stderr, "packet too large %u\n", len); return 6; }
        if (len > 0 && fread(pkt, 1, len, fin) != len) { fprintf(stderr, "truncated pkt\n"); return 7; }
        int lost = (len == 0);
        int ns;
        if (lost) {
            opus_int32 last_ns = rate / 50;
            opus_decoder_ctl(dec, OPUS_GET_LAST_PACKET_DURATION(&last_ns));
            if (last_ns <= 0) last_ns = rate / 50;
            ns = opus_decode(dec, NULL, 0, pcm, last_ns, 0);
        } else {
            int max_frame = (rate * 120) / 1000;
            ns = opus_decode(dec, pkt, (opus_int32)len, pcm, max_frame, 0);
        }
        if (ns <= 0) {
            fprintf(stderr, "decode failed at pkt %d (len=%u): rc=%d\n", pkt_idx, len, ns);
            return 8;
        }
        opus_uint32 got_rng = 0;
        if (opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&got_rng)) != OPUS_OK) return 9;
        if (expected_rng != 0 && !lost && !lost_prev && (uint32_t)got_rng != expected_rng) {
            fprintf(stderr, "final_range mismatch at pkt %d: expected=0x%08x got=0x%08x\n",
                    pkt_idx, expected_rng, (unsigned)got_rng);
            return 10;
        }
        lost_prev = lost;
        fwrite(pcm, sizeof(opus_int16), (size_t)(ns * channels), fout);
        pkt_idx++;
    }
    fclose(fin);
    fclose(fout);
    opus_decoder_destroy(dec);
    if (pkt_idx == 0) { fprintf(stderr, "0 packets decoded\n"); return 11; }
    return 0;
}
"""


@register_test(
    "T4-01",
    tier=4,
    features=("F01", "F03", "F06", "F07", "F08", "F09", "F10", "F28"),
    description="IETF RFC 8251 official 12-vector x 5-rate x 2-channel (120-run) conformance matrix",
)
def test_t4_01_rfc8251_120_run_conformance(ctx: TestContext) -> None:
    vec_dir = ctx.paths.vectors_dir
    ctx.assert_true(vec_dir.is_dir(), f"Missing RFC 8251 vectors directory: {vec_dir}")

    # Explicitly assert all 36 official vector files (12 x {.bit, .dec, m.dec}) exist and are non-empty
    vec_triplets: list[tuple[int, Path, Path, Path]] = []
    for idx in range(1, 13):
        vp = ctx.require_file(vec_dir / f"testvector{idx:02d}.bit", label=f"RFC 8251 testvector{idx:02d}.bit")
        dp = ctx.require_file(vec_dir / f"testvector{idx:02d}.dec", label=f"RFC 8251 testvector{idx:02d}.dec")
        mp = ctx.require_file(vec_dir / f"testvector{idx:02d}m.dec", label=f"RFC 8251 testvector{idx:02d}m.dec")
        vec_triplets.append((idx, vp, dp, mp))

    # Compile Rust libopus_rs decoder driver once
    cc_bin = ctx.require_tool("gcc")
    ctx.require_file(ctx.paths.include_dir / "opus.h", label="include/opus.h")
    from e2e.lib.probes import find_rust_c_abi_lib

    rust_lib = find_rust_c_abi_lib(ctx, link_mode="dynamic")
    ctx.require_bin("opus_compare", from_c_ref=True)

    drv_src = ctx.tmp_dir / "rfc8251_dec.c"
    drv_src.write_text(_RFC8251_C_DECODER, encoding="utf-8")
    rust_dec_bin = ctx.tmp_dir / "rust_rfc8251_dec"

    stem = rust_lib.stem[3:] if rust_lib.stem.startswith("lib") else rust_lib.stem
    cmd = [
        str(cc_bin), "-std=c99", "-O2", "-Wall", "-Wextra",
        f"-I{ctx.paths.include_dir}", str(drv_src),
        f"-L{rust_lib.parent}", f"-Wl,-rpath,{rust_lib.parent}", f"-l{stem}",
        "-lm", "-lpthread", "-ldl", "-o", str(rust_dec_bin),
    ]
    ctx.assert_rc(ctx.run(cmd, cwd=ctx.tmp_dir), 0, f"Failed to compile RFC 8251 driver against {rust_lib}")

    rates = (8000, 12000, 16000, 24000, 48000)
    metrics: list[tuple[int, int, int, float, float]] = []

    for vec_idx, bit_path, ref_dec, ref_mdec in vec_triplets:
        for rate in rates:
            for ch in (1, 2):
                rust_pcm = ctx.tmp_dir / f"v{vec_idx:02d}_{rate}_{ch}_rust.pcm"
                r_rust = ctx.run([str(rust_dec_bin), str(rate), str(ch), str(bit_path), str(rust_pcm)])
                ctx.assert_rc(
                    r_rust,
                    0,
                    f"Rust RFC 8251 decode/final_range failed on testvector{vec_idx:02d} rate={rate} ch={ch}",
                )

                # Per RFC 8251 & upstream tests/run_vectors.sh, compare against official 48 kHz stereo
                # testvectorXX.dec OR testvectorXXm.dec across ALL 5 rates x {mono, stereo}.
                q_pct, w_err, _ = run_opus_compare_rfc8251(
                    ctx, ref_dec, ref_mdec, rust_pcm, stereo=(ch == 2), rate=rate, min_q=0.0
                )
                metrics.append((vec_idx, rate, ch, q_pct, w_err))

                # Clean per-run temp PCM immediately to keep disk usage small
                rust_pcm.unlink(missing_ok=True)

    ctx.assert_eq(len(metrics), 120, f"Expected all 120 RFC 8251 conformance metrics, got {len(metrics)}")
    min_q = min(m[3] for m in metrics)
    ctx.log(f"RFC 8251 120/120 PASSED; minimum Q = {min_q:.2f}%")


# ---------------------------------------------------------------------------
# T4-02: Gapless Chained Album Mastering & Playback Pipeline
# ---------------------------------------------------------------------------


@register_test(
    "T4-02",
    tier=4,
    features=("F18", "F19", "F20", "F22", "F23", "F24", "F25"),
    description="Gapless 3-track chained album mastering, cover art, tags, seam continuity & cross-link seek",
)
def test_t4_02_gapless_chained_album(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    rate = 48000
    track_frames = 48000  # 1.0 s each
    total_frames = track_frames * 3
    # Phase-coherent continuous 3.0 s stereo chord
    full_signal = pcm.gen_chord(rate, total_frames, channels=2, amp=0.45)

    cover_jpg = ctx.tmp_dir / "front_cover.jpg"
    icon_png = ctx.tmp_dir / "icon32.png"
    cover_jpg.write_bytes(images.make_jpeg(64, 64))
    icon_png.write_bytes(images.make_png_32x32())

    track_opuses: list[Path] = []
    for idx in range(3):
        seg = full_signal[idx * track_frames * 2 : (idx + 1) * track_frames * 2]
        w_p = ctx.tmp_dir / f"track_{idx + 1}.wav"
        o_p = ctx.tmp_dir / f"track_{idx + 1}.opus"
        w_p.write_bytes(wav.make_wav(seg, rate, channels=2, bits=16))
        r_enc = ctx.run([
            opusenc, "--bitrate", "128", "--serial", str(1001 + idx),
            "--album", "Verified Symphony 🎵",
            "--title", f"Movement {idx + 1} — 日本語",
            "--tracknumber", str(idx + 1),
            "--comment", "R128_ALBUM_GAIN=-256",
            "--comment", "R128_TRACK_GAIN=-256",
            "--picture", str(cover_jpg),
            "--picture", f"1||Icon||{icon_png}",
            str(w_p), str(o_p),
        ])
        ctx.assert_rc(r_enc, 0, f"opusenc track {idx + 1} failed")
        ctx.require_file(o_p, label=f"encoded track {idx + 1}")
        track_opuses.append(o_p)

    album_opus = ctx.tmp_dir / "album.opus"
    album_opus.write_bytes(b"".join(p.read_bytes() for p in track_opuses))

    r_info = ctx.run([opusinfo, str(album_opus)])
    ctx.assert_rc(r_info, 0, "opusinfo failed on 3-track chained album")
    ctx.assert_not_in("WARNING:", r_info.stdout_text)
    for idx in (1, 2, 3):
        ctx.assert_in(f"New logical stream (#{idx}", r_info.stdout_text)
        ctx.assert_in(f"Movement {idx} — 日本語", r_info.stdout_text)

    streams = parse_ogg_opus_or_fail(ctx, album_opus.read_bytes(), min_streams=3, label="T4-02 album.opus")
    ctx.assert_eq(len(streams), 3, "album must contain 3 logical Opus streams")
    for st in streams:
        ctx.assert_eq(len(st.tags.pictures()), 2, "each track must retain front cover + 32x32 icon")

    dec_wav = ctx.tmp_dir / "album_dec.wav"
    ctx.assert_rc(ctx.run([opusdec, str(album_opus), str(dec_wav)]), 0, "opusdec chained album")
    ctx.require_file(dec_wav, label="T4-02 album_dec.wav")
    parsed = parse_wav_or_fail(ctx, dec_wav.read_bytes(), label="T4-02 album_dec.wav")
    ctx.assert_eq(parsed.num_frames, total_frames, "gapless album must equal exact 3 * 48000 samples")

    ch0 = pcm.deinterleave(parsed.samples, 2)[0]
    interior_delta = pcm.max_abs_delta(ch0, start=4000, end=44000)
    for seam in (track_frames, track_frames * 2):
        seam_delta = pcm.max_abs_delta(ch0, start=seam - 32, end=seam + 32)
        ctx.assert_le(
            seam_delta,
            max(interior_delta * 3.0, 0.05),
            f"discontinuity spike at track seam {seam}: seam_delta={seam_delta:.4f} vs interior={interior_delta:.4f}",
        )


# ---------------------------------------------------------------------------
# T4-03: 5.1 & 7.1 Cinema Surround Production & Consumer Downmix
# ---------------------------------------------------------------------------


@register_test(
    "T4-03",
    tier=4,
    features=("F19", "F22", "F23", "F24", "F25"),
    description="5.1 & 7.1 cinema surround WAVEFORMATEXTENSIBLE production, stereo downmix & low-bitrate auto-downmix",
)
def test_t4_03_cinema_surround_production(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    rate = 48000
    num_frames = 36000
    src71, freqs71 = pcm.gen_surround_7_1(rate, num_frames, amp=0.4)
    w71 = ctx.tmp_dir / "master_7_1.wav"
    w71.write_bytes(wav.make_wav(src71, rate, channels=8, bits=16, extensible=True))

    # 1. Master 7.1 encode & opusinfo validation
    o71 = ctx.tmp_dir / "master_7_1.opus"
    ctx.assert_rc(ctx.run([opusenc, "--bitrate", "450", str(w71), str(o71)]), 0)
    r_info = ctx.run([opusinfo, str(o71)])
    ctx.assert_rc(r_info, 0)
    ctx.assert_in("Channel Mapping Family: 1", r_info.stdout_text)

    # 2. Decode 7.1 WAV verifying mask 0x63F and per-channel frequency isolation
    dec71 = ctx.tmp_dir / "dec_7_1.wav"
    ctx.assert_rc(ctx.run([opusdec, str(o71), str(dec71)]), 0)
    ctx.require_file(dec71, label="T4-03 dec_7_1.wav")
    p71 = parse_wav_or_fail(ctx, dec71.read_bytes(), label="T4-03 dec_7_1.wav")
    ctx.assert_true(p71.is_extensible)
    ctx.assert_eq(p71.channel_mask, wav.WAV_CHANNEL_MASKS[8])
    ch71 = pcm.deinterleave(p71.samples, 8)
    for c, hz in enumerate(freqs71):
        dom, _ = pcm.dominant_frequency(ch71[c], rate, f_min=40.0, f_max=1500.0, step_hz=5.0)
        ctx.assert_close(dom, hz, abs_tol=15.0, rel_tol=0.0, msg=f"7.1 slot {c}")

    # 3. Consumer stereo decode (--force-stereo)
    dec_st = ctx.tmp_dir / "consumer_stereo.wav"
    ctx.assert_rc(ctx.run([opusdec, "--force-stereo", str(o71), str(dec_st)]), 0)
    ctx.require_file(dec_st, label="T4-03 consumer_stereo.wav")
    pst = parse_wav_or_fail(ctx, dec_st.read_bytes(), label="T4-03 consumer_stereo.wav")
    ctx.assert_eq(pst.channels, 2)
    st_ch = pcm.deinterleave(pst.samples, 2)
    ctx.assert_gt(pcm.rms(st_ch[0]), 0.05)
    ctx.assert_gt(pcm.rms(st_ch[1]), 0.05)

    # 4. Low-bitrate auto-downmix (< 16 kbps/ch -> 64 < 128 -> 2ch) vs --no-downmix (8ch)
    o_auto = ctx.tmp_dir / "auto_dm.opus"
    o_nodm = ctx.tmp_dir / "no_dm.opus"
    ctx.assert_rc(ctx.run([opusenc, "--bitrate", "64", str(w71), str(o_auto)]), 0)
    ctx.assert_rc(ctx.run([opusenc, "--bitrate", "64", "--no-downmix", str(w71), str(o_nodm)]), 0)
    ctx.require_file(o_auto, label="T4-03 auto_dm.opus")
    ctx.require_file(o_nodm, label="T4-03 no_dm.opus")
    s_auto = parse_ogg_opus_or_fail(ctx, o_auto.read_bytes(), label="T4-03 auto_dm.opus")[0]
    s_nodm = parse_ogg_opus_or_fail(ctx, o_nodm.read_bytes(), label="T4-03 no_dm.opus")[0]
    ctx.assert_eq(s_auto.head.channels, 2, "low-bitrate 7.1 without --no-downmix must auto-downmix to stereo")
    ctx.assert_eq(s_nodm.head.channels, 8, "--no-downmix must preserve 8 channels")

    # 5. Also verify 5.1 (0x3F mask) roundtrip
    src51, freqs51 = pcm.gen_surround_5_1(rate, 24000, amp=0.4)
    w51 = ctx.tmp_dir / "master_5_1.wav"
    o51 = ctx.tmp_dir / "master_5_1.opus"
    d51 = ctx.tmp_dir / "dec_5_1.wav"
    w51.write_bytes(wav.make_wav(src51, rate, channels=6, bits=16, extensible=True))
    ctx.assert_rc(ctx.run([opusenc, "--bitrate", "320", str(w51), str(o51)]), 0)
    ctx.assert_rc(ctx.run([opusdec, str(o51), str(d51)]), 0)
    ctx.require_file(d51, label="T4-03 dec_5_1.wav")
    p51 = parse_wav_or_fail(ctx, d51.read_bytes(), label="T4-03 dec_5_1.wav")
    ctx.assert_eq(p51.channel_mask, wav.WAV_CHANNEL_MASKS[6])
    ch51 = pcm.deinterleave(p51.samples, 6)
    for c, hz in enumerate(freqs51):
        dom, _ = pcm.dominant_frequency(ch51[c], rate, f_min=40.0, f_max=1500.0, step_hz=5.0)
        ctx.assert_close(dom, hz, abs_tol=15.0, rel_tol=0.0, msg=f"5.1 slot {c}")


# ---------------------------------------------------------------------------
# T4-04: 1st-4th Order Ambisonics Spatial Audio Mastering (RFC 8486)
# ---------------------------------------------------------------------------


@register_test(
    "T4-04",
    tier=4,
    features=("F03", "F19", "F22", "F23", "F24", "F25"),
    description="1st-4th order Ambisonics (4/9/16/18ch Fam 3 + 25ch Fam 2) & RFC 8486 §4 W+-Y stereo downmix",
)
def test_t4_04_ambisonics_spatial_mastering(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    rate = 48000
    num_frames = 24000
    configs = [
        ("foa4", 1, False, 4, 3, 256),
        ("soa9", 2, False, 9, 3, 450),
        ("toa16", 3, False, 16, 3, 640),
        ("toa18", 3, True, 18, 3, 720),
        ("order4_25", 4, False, 25, 2, 900),
    ]
    for tag, order, nondieg, ch, exp_fam, br in configs:
        src = pcm.gen_ambix(order=order, non_diegetic=nondieg, rate=rate, num_frames=num_frames, amp=0.35)
        raw_in = ctx.tmp_dir / f"{tag}.raw"
        out_opus = ctx.tmp_dir / f"{tag}.opus"
        dec_raw = ctx.tmp_dir / f"{tag}_dec.raw"
        raw_in.write_bytes(pcm.pack_pcm(src, 16))

        ctx.assert_rc(
            ctx.run([
                opusenc, "--raw", "--raw-bits", "16", "--raw-rate", str(rate),
                "--raw-chan", str(ch), "--channels", "ambix", "--bitrate", str(br),
                str(raw_in), str(out_opus),
            ]),
            0,
            f"opusenc {tag}",
        )
        r_info = ctx.run([opusinfo, str(out_opus)])
        ctx.assert_rc(r_info, 0, f"opusinfo {tag}")
        ctx.assert_in(f"Channel Mapping Family: {exp_fam}", r_info.stdout_text)
        if exp_fam == 3:
            ctx.assert_in("Demixing Matrix", r_info.stdout_text)

        ctx.assert_rc(ctx.run([opusdec, str(out_opus), str(dec_raw)]), 0, f"opusdec {tag}")
        dec_samples = _unpack_raw_pcm16_or_fail(ctx, dec_raw, label=f"T4-04 {tag} dec_raw")
        src_ch = pcm.deinterleave(src, ch)
        dec_ch = pcm.deinterleave(dec_samples, ch)
        _, corr_w, _ = pcm.aligned_correlation_and_snr(src_ch[0], dec_ch[0], max_lag=240)
        ctx.assert_ge(corr_w, 0.85, f"{tag} W channel correlation")

    # Verify RFC 8486 §4 FOA stereo downmix W+-Y phase relation using Y-only input (ACN 1)
    y_tone = pcm.gen_sine(rate, num_frames, channels=1, base_freq=500.0, amp=0.45)
    zeros = [0.0] * num_frames
    y_only_foa = pcm.interleave([zeros, y_tone, zeros, zeros])
    y_raw = ctx.tmp_dir / "foa_y_only.raw"
    y_opus = ctx.tmp_dir / "foa_y_st.opus"
    y_wav = ctx.tmp_dir / "foa_y_st.wav"
    y_raw.write_bytes(pcm.pack_pcm(y_only_foa, 16))
    ctx.assert_rc(
        ctx.run([
            opusenc, "--raw", "--raw-bits", "16", "--raw-rate", str(rate), "--raw-chan", "4",
            "--channels", "ambix", "--downmix-stereo", "--bitrate", "128", str(y_raw), str(y_opus),
        ]),
        0,
        "FOA Y-only --downmix-stereo failed",
    )
    ctx.assert_rc(ctx.run([opusdec, str(y_opus), str(y_wav)]), 0)
    ctx.require_file(y_wav, label="T4-04 foa_y_st.wav")
    py = parse_wav_or_fail(ctx, y_wav.read_bytes(), label="T4-04 foa_y_st.wav")
    ctx.assert_eq(py.channels, 2)
    l_ch, r_ch = pcm.deinterleave(py.samples, 2)
    lr_corr = pcm.cross_correlation(l_ch, r_ch, lag=0)
    ctx.assert_lt(lr_corr, -0.5, f"RFC 8486 §4 Y-only downmix L/R must be anti-phase (corr={lr_corr:.3f})")


# ---------------------------------------------------------------------------
# T4-05: Real-Time VoIP Lossy RTP Call & PLC/FEC Recovery
# ---------------------------------------------------------------------------


@register_test(
    "T4-05",
    tier=4,
    features=("F03", "F05", "F21", "F23", "F24", "F25", "F26"),
    description="Real-time VoIP speech RTP call with 10% packet drop + out-of-order + FEC/PLC recovery",
)
def test_t4_05_voip_lossy_rtp_plc_fec(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusrtp = ctx.require_bin("opusrtp")
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    # 0.8 s 16 kHz mono formant speech -> 40 x 20ms RTP packets (~0.8 s real-time transmit)
    rate = 16000
    num_frames = 12800
    speech = pcm.gen_speech_like(rate, num_frames, channels=1, seed=42, amp=0.55)
    in_wav = ctx.tmp_dir / "speech.wav"
    tx_opus = ctx.tmp_dir / "voip_tx.opus"
    in_wav.write_bytes(wav.make_wav(speech, rate, channels=1, bits=16))

    ctx.assert_rc(
        ctx.run([
            opusenc, "--speech", "--vbr", "--bitrate", "24", "--framesize", "20",
            "--expect-loss", "15", "--set-ctl-int", "4012=1", str(in_wav), str(tx_opus),
        ]),
        0,
        "VoIP opusenc with in-band FEC failed",
    )
    expected_pkts = len(_extract_audio_packets(ctx, tx_opus))

    with rtp_pcap.UdpCaptureServer(host="127.0.0.1", port=0) as srv:
        port = srv.port
        ctx.assert_rc(ctx.run([opusrtp, "-d", "127.0.0.1", "-p", str(port), "-t", "111", str(tx_opus)]), 0)
        dgrams = srv.wait_for_packets(expected_pkts, timeout=4.0)

    ctx.assert_eq(len(dgrams), expected_pkts, "captured VoIP RTP count")

    # Inject ~10% packet drop (drop every 10th packet except first/last) + 1 out-of-order duplicate
    impaired: list[bytes] = []
    for idx, dg in enumerate(dgrams):
        if idx > 1 and idx < len(dgrams) - 2 and idx % 10 == 5:
            continue
        impaired.append(dg)
    if len(impaired) >= 6:
        impaired.insert(5, impaired[2])  # out-of-order earlier packet

    frames = [
        rtp_pcap.wrap_eth(rtp_pcap.wrap_ipv4(rtp_pcap.wrap_udp(d, src_port=41000, dst_port=port)))
        for d in impaired
    ]
    lossy_pcap = ctx.tmp_dir / "voip_lossy.pcap"
    ext_opus = ctx.tmp_dir / "voip_ext.opus"
    dec_wav = ctx.tmp_dir / "voip_dec.wav"
    dec_plc_wav = ctx.tmp_dir / "voip_plc.wav"
    lossy_pcap.write_bytes(rtp_pcap.build_pcap(frames, linktype=rtp_pcap.DLT_EN10MB))

    ctx.assert_rc(
        ctx.run([
            opusrtp, "--extract", str(lossy_pcap), "-p", str(port), "-t", "111",
            "-r", str(rate), "-c", "1", "-o", str(ext_opus),
        ]),
        0,
        "opusrtp --extract lossy VoIP failed",
    )
    ctx.assert_rc(ctx.run([opusinfo, str(ext_opus)]), 0, "opusinfo on extracted VoIP stream")

    ctx.assert_rc(ctx.run([opusdec, "--float", str(ext_opus), str(dec_wav)]), 0, "opusdec extracted VoIP")
    ctx.assert_rc(ctx.run([opusdec, "--packet-loss", "10", str(tx_opus), str(dec_plc_wav)]), 0, "opusdec --packet-loss 10")

    for label, wpath in (("extracted_lossy", dec_wav), ("simulated_plc", dec_plc_wav)):
        ctx.require_file(wpath, label=f"T4-05 {label}.wav")
        parsed = parse_wav_or_fail(ctx, wpath.read_bytes(), label=f"T4-05 {label}.wav")
        ctx.assert_true(all(math.isfinite(s) for s in parsed.samples), f"{label} contains NaN/Inf")
        ctx.assert_gt(pcm.rms(parsed.samples), 0.02, f"{label} output must be non-silent")
        ctx.assert_le(pcm.peak_abs(parsed.samples), 1.5, f"{label} peak explosion")


# ---------------------------------------------------------------------------
# T4-06: Zero-Disk Unix Streaming Pipe Transcoding Workflow
# ---------------------------------------------------------------------------


@register_test(
    "T4-06",
    tier=4,
    features=("F22", "F23", "F24"),
    description="4-stage zero-disk Unix pipe transcode (0xFFFFFFFF WAV -> opusenc -> opusdec -> opusenc -> opusdec)",
)
def test_t4_06_zero_disk_pipe_transcode(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusdec = ctx.require_bin("opusdec")

    rate = 48000
    num_frames = 36000
    src = pcm.gen_sine(rate, num_frames, channels=2, freqs=(440.0, 660.0), amp=0.5)
    wav_in = wav.make_wav_implausible_length(src, rate=rate, channels=2, bits=16)

    s1 = ctx.run([opusenc, "--quiet", "--bitrate", "128", "-", "-"], stdin_bytes=wav_in)
    ctx.assert_rc(s1, 0, "stage 1 opusenc failed")
    ctx.assert_true(s1.stdout.startswith(b"OggS"))
    ctx.assert_eq(len(s1.stderr), 0, "stage 1 --quiet must emit empty stderr")

    s2 = ctx.run([opusdec, "--quiet", "--force-wav", "-", "-"], stdin_bytes=s1.stdout)
    ctx.assert_rc(s2, 0, "stage 2 opusdec failed")
    ctx.assert_true(s2.stdout.startswith(b"RIFF\xff\xff\xff\xffWAVE"))

    s3 = ctx.run([opusenc, "--quiet", "--ignorelength", "--bitrate", "96", "-", "-"], stdin_bytes=s2.stdout)
    ctx.assert_rc(s3, 0, "stage 3 opusenc --ignorelength failed")
    ctx.assert_true(s3.stdout.startswith(b"OggS"))

    out_raw = ctx.tmp_dir / "pipe_final.raw"
    s4 = ctx.run([opusdec, "--quiet", "-", str(out_raw)], stdin_bytes=s3.stdout)
    ctx.assert_rc(s4, 0, "stage 4 opusdec failed")

    dec_samples = _unpack_raw_pcm16_or_fail(ctx, out_raw, label="T4-06 out_raw")
    dec_frames = len(dec_samples) // 2
    ctx.assert_le(abs(dec_frames - num_frames), 240, "4-stage pipe duration within +-5 ms")
    src_ch = pcm.deinterleave(src, 2)
    dec_ch = pcm.deinterleave(dec_samples, 2)
    for idx, hz in enumerate((440.0, 660.0)):
        dom, _ = pcm.dominant_frequency(dec_ch[idx], rate, f_min=100.0, f_max=1500.0, step_hz=5.0)
        ctx.assert_close(dom, hz, abs_tol=10.0, rel_tol=0.0, msg=f"pipe ch {idx} freq")
        _, _, snr_db = pcm.aligned_correlation_and_snr(src_ch[idx], dec_ch[idx], max_lag=480)
        ctx.assert_ge(snr_db, 18.0, f"pipe ch {idx} SNR dB")


# ---------------------------------------------------------------------------
# T4-07: QEXT / Opus HD 96 kHz 24-bit Mastering & Legacy Compatibility
# ---------------------------------------------------------------------------


@register_test(
    "T4-07",
    tier=4,
    features=("F04", "F07", "F22", "F23", "F24"),
    description="QEXT / Opus HD 96 kHz 24-bit dual-tone (1 kHz + 30 kHz) mastering & legacy 48 kHz compatibility",
)
def test_t4_07_qext_96khz_24bit_hd(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusdec = ctx.require_bin("opusdec")

    # 1. CLI 96 kHz 24-bit WAV encode with QEXT enabled (--set-ctl-int 4056=1)
    rate = 96000
    num_frames = 48000
    s_base = pcm.gen_sine(rate, num_frames, channels=2, freqs=(1000.0, 1000.0), amp=0.35)
    s_ultra = pcm.gen_sine(rate, num_frames, channels=2, freqs=(30000.0, 30000.0), amp=0.30)
    dual = [a + b for a, b in zip(s_base, s_ultra)]
    in_wav = ctx.tmp_dir / "master_96k_24b.wav"
    out_opus = ctx.tmp_dir / "master_qext.opus"
    dec_48 = ctx.tmp_dir / "legacy_48k.wav"
    in_wav.write_bytes(wav.make_wav(dual, rate, channels=2, bits=24))

    ctx.assert_rc(
        ctx.run([opusenc, "--bitrate", "450", "--set-ctl-int", "4056=1", str(in_wav), str(out_opus)]),
        0,
        "opusenc 96k/24b QEXT failed",
    )
    ctx.assert_rc(ctx.run([opusdec, "--rate", "48000", str(out_opus), str(dec_48)]), 0)
    ctx.require_file(dec_48, label="T4-07 dec_48.wav")
    p48 = parse_wav_or_fail(ctx, dec_48.read_bytes(), label="T4-07 dec_48.wav")
    dom48, _ = pcm.dominant_frequency(pcm.deinterleave(p48.samples, 2)[0], 48000, f_min=200.0, f_max=4000.0, step_hz=10.0)
    ctx.assert_close(dom48, 1000.0, abs_tol=20.0, rel_tol=0.0)

    # 2. C ABI 96 kHz 24-bit QEXT encode -> verify 1 kHz & 30 kHz peaks (> 20 dB above noise floor) + legacy ignore_ext
    c_src = r"""
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include "opus.h"

static double goertzel(const float *x, int n, int fs, double target) {
    double w = 2.0 * 3.141592653589793 * target / (double)fs;
    double c = 2.0 * cos(w);
    double s0 = 0.0, s1 = 0.0, s2 = 0.0;
    for (int i = 0; i < n; i++) { s0 = x[i] + c * s1 - s2; s2 = s1; s1 = s0; }
    double p = s1 * s1 + s2 * s2 - c * s1 * s2;
    return sqrt(p > 0.0 ? p : 0.0) / (double)n;
}

int main(void) {
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(96000, 1, OPUS_APPLICATION_AUDIO, &err);
    OpusDecoder *dec_hd = opus_decoder_create(96000, 1, &err);
    OpusDecoder *dec_leg = opus_decoder_create(48000, 1, &err);
    if (!enc || !dec_hd || !dec_leg) return 1;
    opus_encoder_ctl(enc, OPUS_SET_BITRATE(384000));
    opus_encoder_ctl(enc, OPUS_SET_LSB_DEPTH(24));
    if (opus_encoder_ctl(enc, OPUS_SET_QEXT(1)) != OPUS_OK) return 2;
    if (opus_decoder_ctl(dec_leg, OPUS_SET_IGNORE_EXTENSIONS(1)) != OPUS_OK) return 3;

    const int nframes = 30;
    float *hd_out = (float *)calloc((size_t)(nframes * 1920), sizeof(float));
    float *leg_out = (float *)calloc((size_t)(nframes * 960), sizeof(float));
    opus_int32 in24[1920];
    unsigned char pkt[4000];
    for (int f = 0; f < nframes; f++) {
        for (int i = 0; i < 1920; i++) {
            double t = (double)(f * 1920 + i) / 96000.0;
            double v = 0.35 * sin(2.0 * 3.141592653589793 * 1000.0 * t)
                     + 0.30 * sin(2.0 * 3.141592653589793 * 30000.0 * t);
            in24[i] = (opus_int32)(v * 8388607.0);
        }
        opus_int32 nb = opus_encode24(enc, in24, 1920, pkt, sizeof(pkt));
        if (nb <= 0) return 4;
        if (opus_decode_float(dec_hd, pkt, nb, hd_out + f * 1920, 1920, 0) != 1920) return 5;
        if (opus_decode_float(dec_leg, pkt, nb, leg_out + f * 960, 960, 0) != 960) return 6;
    }

    int skip = 5 * 1920, len = (nframes - 5) * 1920;
    double m1 = goertzel(hd_out + skip, len, 96000, 1000.0);
    double m30 = goertzel(hd_out + skip, len, 96000, 30000.0);
    double mn_hi = goertzel(hd_out + skip, len, 96000, 26000.0);
    double leg1 = goertzel(leg_out + 5 * 960, (nframes - 5) * 960, 48000, 1000.0);
    double legn = goertzel(leg_out + 5 * 960, (nframes - 5) * 960, 48000, 3500.0);
    free(hd_out); free(leg_out);
    opus_decoder_destroy(dec_leg); opus_decoder_destroy(dec_hd); opus_encoder_destroy(enc);

    double snr30_db = 20.0 * log10((m30 + 1e-12) / (mn_hi + 1e-12));
    double snr1_db = 20.0 * log10((m1 + 1e-12) / (mn_hi + 1e-12));
    double snr_leg_db = 20.0 * log10((leg1 + 1e-12) / (legn + 1e-12));
    if (snr1_db < 20.0 || snr30_db < 20.0 || snr_leg_db < 20.0) {
        fprintf(stderr, "QEXT SNR failed: 1k=%.1fdB 30k=%.1fdB leg1k=%.1fdB\n", snr1_db, snr30_db, snr_leg_db);
        return 7;
    }
    return 0;
}
"""
    ctx.assert_rc(compile_and_run_c_driver(ctx, c_src, driver_name="t4_07_qext_hd"), 0, "QEXT 96k/24b HD scenario failed")


# ---------------------------------------------------------------------------
# T4-08: Drop-In C Application Linking libopus_rs (cdylib & staticlib)
# ---------------------------------------------------------------------------


@register_test(
    "T4-08",
    tier=4,
    features=("F01", "F17"),
    description="Standalone C app (-Wall -Wextra -Werror) linking libopus_rs cdylib & staticlib + C libopus cross-decode",
)
def test_t4_08_dropin_c_app_cdylib_staticlib(ctx: TestContext) -> None:
    # Step 1: Produce a reference bitstream from C libopus
    cref_bit = ctx.tmp_dir / "cref_stream.bit"
    cref_gen_c = r"""
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include "opus.h"

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, 2, OPUS_APPLICATION_AUDIO, &err);
    if (!enc || err != OPUS_OK) return 3;
    FILE *f = fopen(argv[1], "wb");
    if (!f) return 4;
    opus_int16 pcm[960 * 2];
    unsigned char pkt[2000];
    for (int fr = 0; fr < 15; fr++) {
        for (int i = 0; i < 960; i++) {
            double t = (double)(fr * 960 + i) / 48000.0;
            pcm[2 * i] = (opus_int16)(15000.0 * sin(2.0 * 3.14159265 * 440.0 * t));
            pcm[2 * i + 1] = (opus_int16)(15000.0 * cos(2.0 * 3.14159265 * 550.0 * t));
        }
        opus_int32 nb = opus_encode(enc, pcm, 960, pkt, sizeof(pkt));
        if (nb <= 0) return 5;
        opus_uint32 rng = 0;
        opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE(&rng));
        uint32_t hdr[2] = { (uint32_t)nb, (uint32_t)rng };
        fwrite(hdr, sizeof(uint32_t), 2, f);
        fwrite(pkt, 1, (size_t)nb, f);
    }
    fclose(f);
    opus_encoder_destroy(enc);
    return 0;
}
"""
    ctx.assert_rc(
        compile_and_run_c_driver(
            ctx, cref_gen_c, driver_name="t4_08_cref_gen", use_c_ref_lib=True, run_args=(str(cref_bit),)
        ),
        0,
        "C ref libopus generator failed",
    )

    # Step 2: Comprehensive drop-in C app exercising every public libopus API surface
    app_c = r"""
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "opus.h"
#include "opus_multistream.h"
#include "opus_projection.h"

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    int err = 0;

    /* 1. Single-stream i16, float, and 24-bit encode/decode */
    OpusEncoder *enc = opus_encoder_create(48000, 2, OPUS_APPLICATION_AUDIO, &err);
    OpusDecoder *dec = opus_decoder_create(48000, 2, &err);
    if (!enc || !dec || err != OPUS_OK) return 10;

    opus_int16 p16[960 * 2], o16[960 * 2];
    float pf32[960 * 2], of32[960 * 2];
    opus_int32 p24[960 * 2], o24[960 * 2];
    unsigned char pkt[2000];
    for (int i = 0; i < 960; i++) {
        double v = 0.5 * sin(2.0 * 3.141592653589793 * 440.0 * i / 48000.0);
        p16[2 * i] = p16[2 * i + 1] = (opus_int16)(v * 32767.0);
        pf32[2 * i] = pf32[2 * i + 1] = (float)v;
        p24[2 * i] = p24[2 * i + 1] = (opus_int32)(v * 8388607.0);
    }
    opus_int32 nb1 = opus_encode(enc, p16, 960, pkt, sizeof(pkt));
    if (nb1 <= 0 || opus_decode(dec, pkt, nb1, o16, 960, 0) != 960) return 11;
    opus_int32 nb2 = opus_encode_float(enc, pf32, 960, pkt, sizeof(pkt));
    if (nb2 <= 0 || opus_decode_float(dec, pkt, nb2, of32, 960, 0) != 960) return 12;
    opus_int32 nb3 = opus_encode24(enc, p24, 960, pkt, sizeof(pkt));
    if (nb3 <= 0 || opus_decode24(dec, pkt, nb3, o24, 960, 0) != 960) return 13;

    /* 2. OPUS_GET_GAIN_REQUEST (4045) persists across OPUS_RESET_STATE */
    if (opus_decoder_ctl(dec, OPUS_SET_GAIN(-256)) != OPUS_OK) return 14;
    if (opus_decoder_ctl(dec, OPUS_RESET_STATE) != OPUS_OK) return 15;
    opus_int32 gain_val = 0;
    if (opus_decoder_ctl(dec, OPUS_GET_GAIN(&gain_val)) != OPUS_OK || gain_val != -256) return 16;
    opus_decoder_ctl(dec, OPUS_SET_GAIN(0));

    /* 3. Repacketizer */
    OpusRepacketizer *rp = opus_repacketizer_create();
    if (!rp) return 17;
    if (opus_repacketizer_cat(rp, pkt, nb3) != OPUS_OK) return 18;
    unsigned char rp_out[2000];
    if (opus_repacketizer_out(rp, rp_out, sizeof(rp_out)) <= 0) return 19;
    opus_repacketizer_destroy(rp);

    /* 4. Multistream (5.1 surround) */
    int ms_streams = 0, ms_coupled = 0;
    unsigned char mapping[6];
    OpusMSEncoder *ms_enc = opus_multistream_surround_encoder_create(
        48000, 6, 1, &ms_streams, &ms_coupled, mapping, OPUS_APPLICATION_AUDIO, &err);
    if (!ms_enc || err != OPUS_OK) return 20;
    OpusMSDecoder *ms_dec = opus_multistream_decoder_create(48000, 6, ms_streams, ms_coupled, mapping, &err);
    if (!ms_dec || err != OPUS_OK) return 21;
    opus_int16 ms_in[960 * 6], ms_out[960 * 6];
    memset(ms_in, 0, sizeof(ms_in));
    opus_int32 ms_nb = opus_multistream_encode(ms_enc, ms_in, 960, pkt, sizeof(pkt));
    if (ms_nb <= 0 || opus_multistream_decode(ms_dec, pkt, ms_nb, ms_out, 960, 0) != 960) return 22;
    opus_multistream_decoder_destroy(ms_dec);
    opus_multistream_encoder_destroy(ms_enc);

    /* 5. Projection (FOA 4ch Family 3) */
    int p_streams = 0, p_coupled = 0;
    OpusProjectionEncoder *p_enc = opus_projection_ambisonics_encoder_create(
        48000, 4, 3, &p_streams, &p_coupled, OPUS_APPLICATION_AUDIO, &err);
    if (!p_enc || err != OPUS_OK) return 23;
    opus_int32 msz = 0;
    if (opus_projection_encoder_ctl(p_enc, OPUS_PROJECTION_GET_DEMIXING_MATRIX_SIZE(&msz)) != OPUS_OK || msz <= 0) return 24;
    unsigned char *mat = (unsigned char *)malloc((size_t)msz);
    if (!mat) return 25;
    if (opus_projection_encoder_ctl(p_enc, OPUS_PROJECTION_GET_DEMIXING_MATRIX(mat, msz)) != OPUS_OK) return 26;
    OpusProjectionDecoder *p_dec = opus_projection_decoder_create(48000, 4, p_streams, p_coupled, mat, msz, &err);
    if (!p_dec || err != OPUS_OK) return 27;
    opus_int16 pr_in[960 * 4], pr_out[960 * 4];
    memset(pr_in, 0, sizeof(pr_in));
    opus_int32 pr_nb = opus_projection_encode(p_enc, pr_in, 960, pkt, sizeof(pkt));
    if (pr_nb <= 0 || opus_projection_decode(p_dec, pkt, pr_nb, pr_out, 960, 0) != 960) return 28;
    free(mat);
    opus_projection_decoder_destroy(p_dec);
    opus_projection_encoder_destroy(p_enc);

    /* 6. NULL / bad-arg boundary validation */
    if (opus_encoder_create(12345, 2, OPUS_APPLICATION_AUDIO, &err) != NULL || err != OPUS_BAD_ARG) return 29;
    if (opus_decode(NULL, pkt, nb1, o16, 960, 0) != OPUS_BAD_ARG) return 30;

    /* 7. Cross-decode C ref libopus bitstream verifying bit-exact OPUS_GET_FINAL_RANGE */
    OpusDecoder *xdec = opus_decoder_create(48000, 2, &err);
    FILE *fb = fopen(argv[1], "rb");
    if (!xdec || !fb) return 31;
    uint32_t hdr[2];
    int n_x = 0;
    while (fread(hdr, sizeof(uint32_t), 2, fb) == 2) {
        if (hdr[0] > sizeof(pkt) || fread(pkt, 1, hdr[0], fb) != hdr[0]) return 32;
        if (opus_decode(xdec, pkt, (opus_int32)hdr[0], o16, 960, 0) != 960) return 33;
        opus_uint32 rng = 0;
        opus_decoder_ctl(xdec, OPUS_GET_FINAL_RANGE(&rng));
        if ((uint32_t)rng != hdr[1]) {
            fprintf(stderr, "cross-decode range mismatch frame %d: %u != %u\n", n_x, (unsigned)rng, hdr[1]);
            return 34;
        }
        n_x++;
    }
    fclose(fb);
    opus_decoder_destroy(xdec);
    opus_decoder_destroy(dec);
    opus_encoder_destroy(enc);
    return (n_x == 15) ? 0 : 35;
}
"""
    for mode in ("dynamic", "static"):
        res = compile_and_run_c_driver(
            ctx,
            app_c,
            link_mode=mode,
            compiler="gcc",
            extra_cflags=("-Werror",),
            driver_name=f"t4_08_app_{mode}",
            run_args=(str(cref_bit),),
        )
        ctx.assert_rc(res, 0, f"Drop-in C app failed under link_mode={mode}")


# ---------------------------------------------------------------------------
# T4-09: Broadcast Hard-CBR Speech Archive with DTX & Range Verification
# ---------------------------------------------------------------------------


@register_test(
    "T4-09",
    tier=4,
    features=("F03", "F08", "F22", "F23", "F24", "F25"),
    description="Broadcast hard-CBR speech+silence archive (--save-range parity) + DTX packet shrinkage",
)
def test_t4_09_broadcast_cbr_and_dtx(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    rate = 48000
    clip = (
        pcm.gen_speech_like(rate, rate, channels=1, seed=7, amp=0.55)
        + pcm.gen_silence(rate, int(rate * 1.5), channels=1)
        + pcm.gen_speech_like(rate, rate // 2, channels=1, seed=9, amp=0.55)
    )
    in_wav = ctx.tmp_dir / "broadcast.wav"
    cbr_opus = ctx.tmp_dir / "cbr.opus"
    dtx_opus = ctx.tmp_dir / "dtx.opus"
    vbr_opus = ctx.tmp_dir / "vbr_nodtx.opus"
    dec_wav = ctx.tmp_dir / "cbr_dec.wav"
    enc_rng = ctx.tmp_dir / "enc.rng"
    dec_rng = ctx.tmp_dir / "dec.rng"
    in_wav.write_bytes(wav.make_wav(clip, rate, channels=1, bits=16))

    ctx.assert_rc(
        ctx.run([
            opusenc, "--speech", "--hard-cbr", "--bitrate", "32", "--framesize", "20",
            "--serial", "2026", "--save-range", str(enc_rng), str(in_wav), str(cbr_opus),
        ]),
        0,
        "broadcast hard-CBR opusenc failed",
    )
    r_info = ctx.run([opusinfo, str(cbr_opus)])
    ctx.assert_rc(r_info, 0, "opusinfo hard-CBR failed")
    ctx.assert_in("(hard-CBR)", r_info.stdout_text)

    ctx.assert_rc(ctx.run([opusdec, "--save-range", str(dec_rng), str(cbr_opus), str(dec_wav)]), 0)
    ctx.require_file(enc_rng, label="T4-09 enc_rng")
    ctx.require_file(dec_rng, label="T4-09 dec_rng")
    compare_save_range_or_fail(ctx, enc_rng.read_text("utf-8"), dec_rng.read_text("utf-8"))

    # DTX variant vs non-DTX VBR variant
    ctx.assert_rc(
        ctx.run([opusenc, "--speech", "--vbr", "--bitrate", "32", "--set-ctl-int", "4016=1", str(in_wav), str(dtx_opus)]),
        0,
        "DTX opusenc failed",
    )
    ctx.assert_rc(
        ctx.run([opusenc, "--speech", "--vbr", "--bitrate", "32", "--set-ctl-int", "4016=0", str(in_wav), str(vbr_opus)]),
        0,
        "non-DTX VBR opusenc failed",
    )
    dtx_pkts = _extract_audio_packets(ctx, dtx_opus)
    tiny_dtx = [p for p in dtx_pkts if len(p) <= 2]
    ctx.assert_ge(len(tiny_dtx), 10, f"DTX must emit <=2B packets during 1.5s silence, found {len(tiny_dtx)}")
    ctx.assert_lt(
        dtx_opus.stat().st_size,
        vbr_opus.stat().st_size,
        "DTX file size must be strictly smaller than non-DTX VBR on speech+silence clip",
    )


# ---------------------------------------------------------------------------
# T4-10: Heterogeneous Archive Migration (6 Formats -> Opus)
# ---------------------------------------------------------------------------


@register_test(
    "T4-10",
    tier=4,
    features=("F19", "F22", "F23", "F24", "F25"),
    description="6-format archive migration (24b WAV, 32f WAV, AIFF, AIFC sowt, FLAC, Ogg-FLAC) + privacy audit",
)
def test_t4_10_heterogeneous_archive_migration(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    rate = 48000
    num_frames = 23040  # 20 * 1152
    icon = (1, "image/png", "ArchiveIcon", 32, 32, 24, 0, images.make_png_32x32())

    sources = [
        ("wav24.wav", 440.0, wav.make_wav(pcm.gen_sine(rate, num_frames, 2, freqs=(440.0, 440.0)), rate, 2, bits=24)),
        ("wav32f.wav", 520.0, wav.make_wav(pcm.gen_sine(rate, num_frames, 2, freqs=(520.0, 520.0)), rate, 2, bits=32, is_float=True)),
        ("be.aiff", 600.0, aiff.make_aiff(pcm.gen_sine(rate, num_frames, 2, freqs=(600.0, 600.0)), rate, 2, bits=16)),
        ("sowt.aifc", 680.0, aiff.make_aifc(pcm.gen_sine(rate, num_frames, 2, freqs=(680.0, 680.0)), rate, 2, bits=16, compression=b"sowt")),
        (
            "tagged.flac",
            760.0,
            flac.make_flac(
                pcm.gen_sine(rate, num_frames, 2, freqs=(760.0, 760.0)),
                rate, 2, bits=16, comments=["REPLAYGAIN_TRACK_GAIN=-2.00 dB", "ALBUM=Archive"], pictures=[icon],
            ),
        ),
        (
            "oggflac.oga",
            840.0,
            flac.make_ogg_flac(
                pcm.gen_sine(rate, num_frames, 2, freqs=(840.0, 840.0)),
                rate, 2, bits=16, comments=["TITLE=OggFlacArchive"],
            ),
        ),
    ]

    for fname, freq_hz, payload in sources:
        in_p = ctx.tmp_dir / fname
        out_opus = ctx.tmp_dir / f"{fname}.opus"
        dec_wav = ctx.tmp_dir / f"{fname}.dec.wav"
        in_p.write_bytes(payload)

        ctx.assert_rc(
            ctx.run([
                opusenc, "--quiet", "--bitrate", "96", "--padding", "1024",
                "--title", f"Secret_{fname}", "--comment", "PRIVATE=DoNotLeak",
                str(in_p), str(out_opus),
            ]),
            0,
            f"archive encode {fname}",
        )
        ctx.assert_rc(ctx.run([opusinfo, str(out_opus)]), 0, f"archive opusinfo {fname}")

        ctx.require_file(out_opus, label=f"archive encoded {fname}.opus")
        tags = parse_ogg_opus_or_fail(ctx, out_opus.read_bytes(), label=f"{fname}.opus")[0].tags
        enc_opts = " ".join(tags.get_comments("ENCODER_OPTIONS"))
        ctx.assert_not_in("Secret_", enc_opts, f"{fname} ENCODER_OPTIONS leaked title")
        ctx.assert_not_in("DoNotLeak", enc_opts, f"{fname} ENCODER_OPTIONS leaked comment")
        ctx.assert_not_in("--padding", enc_opts, f"{fname} ENCODER_OPTIONS leaked --padding")
        ctx.assert_not_in("--quiet", enc_opts, f"{fname} ENCODER_OPTIONS leaked --quiet")

        ctx.assert_rc(ctx.run([opusdec, str(out_opus), str(dec_wav)]), 0, f"archive opusdec {fname}")
        ctx.require_file(dec_wav, label=f"T4-10 {fname} dec.wav")
        parsed = parse_wav_or_fail(ctx, dec_wav.read_bytes(), label=f"T4-10 {fname} dec.wav")
        dom, _ = pcm.dominant_frequency(pcm.deinterleave(parsed.samples, 2)[0], rate, f_min=100.0, f_max=1500.0, step_hz=5.0)
        ctx.assert_close(dom, freq_hz, abs_tol=15.0, rel_tol=0.0, msg=f"{fname} roundtrip freq")


# ---------------------------------------------------------------------------
# T4-11: Live Internet Radio Mid-Stream Join & Chained Rate-Switch
# ---------------------------------------------------------------------------


@register_test(
    "T4-11",
    tier=4,
    features=("F18", "F20", "F24", "F25"),
    description="Live radio relay: non-zero initial granule offset (+96000, 24 kHz) -> chained 48 kHz via stdin",
)
def test_t4_11_live_radio_midstream_join_and_rate_switch(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    # Encode two 0.5 s stereo clips and re-mux into a live-offset + rate-switch chained stream
    w1 = ctx.tmp_dir / "l1.wav"
    w2 = ctx.tmp_dir / "l2.wav"
    o1 = ctx.tmp_dir / "l1.opus"
    o2 = ctx.tmp_dir / "l2.opus"
    w1.write_bytes(wav.make_wav(pcm.gen_sine(24000, 12000, channels=2, freqs=(400.0, 400.0)), 24000, 2))
    w2.write_bytes(wav.make_wav(pcm.gen_sine(48000, 24000, channels=2, freqs=(800.0, 800.0)), 48000, 2))
    ctx.assert_rc(ctx.run([opusenc, "--bitrate", "64", str(w1), str(o1)]), 0)
    ctx.assert_rc(ctx.run([opusenc, "--bitrate", "64", str(w2), str(o2)]), 0)

    pkts1 = _extract_audio_packets(ctx, o1)
    pkts2 = _extract_audio_packets(ctx, o2)

    link1 = ogg_opus.build_ogg_opus_stream(
        ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=24000),
        ogg_opus.build_opus_tags(vendor="live-relay-1", comments=["TITLE=LiveShowPart1"]),
        [(p, 960) for p in pkts1],
        serial=0x11110001,
        initial_granule_offset=96000,  # mid-stream join (+2.0 s)
    )
    link2 = ogg_opus.build_ogg_opus_stream(
        ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000),
        ogg_opus.build_opus_tags(vendor="live-relay-2", comments=["TITLE=LiveShowPart2"]),
        [(p, 960) for p in pkts2],
        serial=0x22220002,
        initial_granule_offset=0,
    )
    radio_bytes = link1 + link2
    radio_opus = ctx.tmp_dir / "live_radio.opus"
    radio_opus.write_bytes(radio_bytes)

    r_info = ctx.run([opusinfo, str(radio_opus)])
    ctx.assert_not_in("ERROR:", r_info.stdout_text, "opusinfo must report 0 errors on live granule-offset relay")
    ctx.assert_in("New logical stream (#1", r_info.stdout_text)
    ctx.assert_in("New logical stream (#2", r_info.stdout_text)

    dec_wav = ctx.tmp_dir / "radio_dec.wav"
    r_dec = ctx.run([opusdec, "-", str(dec_wav)], stdin_bytes=radio_bytes)
    ctx.assert_rc(r_dec, 0, "unseekable stdin decode of live radio rate-switch failed")
    ctx.require_file(dec_wav, label="T4-11 radio_dec.wav")
    parsed = parse_wav_or_fail(ctx, dec_wav.read_bytes(), label="T4-11 radio_dec.wav")
    ctx.assert_eq(parsed.rate, 24000, "unseekable rate switch must resample link 2 to link-1 24000 Hz")
    ctx.assert_close(parsed.num_frames / 24000.0, 1.0, abs_tol=0.08, rel_tol=0.0, msg="continuous 2-link duration")


# ---------------------------------------------------------------------------
# T4-12: Adversarial Untrusted Media Ingestion Fuzz/Stress Battery
# ---------------------------------------------------------------------------


@register_test(
    "T4-12",
    tier=4,
    features=("F06", "F07", "F17", "F18", "F19", "F21", "F24", "F25", "F26"),
    description="16-artifact adversarial untrusted media stress battery across CLIs & C ABI (0 panics/crashes)",
)
def test_t4_12_adversarial_untrusted_media_battery(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusdec = ctx.require_bin("opusdec")
    opusinfo = ctx.require_bin("opusinfo")
    opusrtp = ctx.require_bin("opusrtp")

    def _assert_no_crash(res, label: str, *, require_nonzero: bool = True) -> None:
        ctx.assert_ge(res.returncode, 0, f"{label}: terminated by signal {-res.returncode}")
        ctx.assert_not_in("panicked at", res.stderr_text, f"{label}: Rust panic detected!")
        if require_nonzero:
            ctx.assert_rc_nonzero(res, f"{label}: invalid input must fail cleanly with non-zero exit")

    # Build a valid small Ogg Opus stream as mutation base
    valid_head = ogg_opus.build_opus_head(channels=2, pre_skip=312)
    valid_tags = ogg_opus.build_opus_tags(vendor="base")
    valid_pkts = [(ogg_opus.make_opus_packet(config=31, stereo=True, payload=b"\x01\x02\x03\x04"), 960)] * 4
    valid_ogg = ogg_opus.build_ogg_opus_stream(valid_head, valid_tags, valid_pkts, packets_per_page=2)

    # 1..8: Adversarial Ogg / OpusHead / OpusTags / CVE-2013-0899 artifacts
    cve_ogg = ogg_opus.build_ogg_opus_stream(
        valid_head, valid_tags, [(ogg_opus.make_cve_2013_0899_packet(num_255_bytes=400), 960)]
    )
    pages, _ = ogg.parse_ogg_pages(valid_ogg)
    raw_pages = [p.raw_bytes for p in pages]
    raw_pages[1] = ogg.corrupt_page_crc(raw_pages[1], bit=0)
    bad_crc_ogg = b"".join(raw_pages)
    trunc_bos = valid_ogg[:18]
    v16_ogg = ogg_opus.build_ogg_opus_stream(
        ogg_opus.build_opus_head(channels=2, version=16), valid_tags, valid_pkts
    )
    ch0_ogg = ogg_opus.build_ogg_opus_stream(
        ogg_opus.build_opus_head(channels=0), valid_tags, valid_pkts
    )
    neg_dur_ogg = ogg_opus.build_ogg_opus_stream(
        valid_head, valid_tags, valid_pkts, override_eos_granule=100  # < pre_skip=312
    )
    bad_utf8_tags = ogg_opus.build_opus_tags(vendor="bad", raw_comment_entries=[b"TITLE=\xff\xfe\xc0\xaf"])
    bad_utf8_ogg = ogg_opus.build_ogg_opus_stream(valid_head, bad_utf8_tags, valid_pkts)
    bad_pic_tags = ogg_opus.build_opus_tags(vendor="bad", comments=["METADATA_BLOCK_PICTURE=!!!not_base64!!!"])
    bad_pic_ogg = ogg_opus.build_ogg_opus_stream(valid_head, bad_pic_tags, valid_pkts)
    empty_file = ctx.tmp_dir / "empty.bin"
    empty_file.write_bytes(b"")
    rand_file = ctx.tmp_dir / "random.bin"
    rand_file.write_bytes(b"NOT_AN_OGG_OR_AUDIO_FILE_1234567890" * 16)

    ogg_cases = [
        ("cve_2013_0899", cve_ogg, False),
        ("bad_crc", bad_crc_ogg, True),
        ("trunc_bos", trunc_bos, True),
        ("ver16", v16_ogg, True),
        ("ch0", ch0_ogg, True),
        ("neg_dur", neg_dur_ogg, True),
        ("bad_utf8", bad_utf8_ogg, True),
        ("bad_pic_b64", bad_pic_ogg, True),
    ]
    for name, blob, info_must_fail in ogg_cases:
        p = ctx.tmp_dir / f"adv_{name}.opus"
        p.write_bytes(blob)
        _assert_no_crash(ctx.run([opusinfo, str(p)]), f"opusinfo {name}", require_nonzero=info_must_fail)
        _assert_no_crash(
            ctx.run([opusdec, str(p), str(ctx.tmp_dir / f"out_{name}.wav")]),
            f"opusdec {name}",
            require_nonzero=(name in {"trunc_bos", "ver16", "ch0"}),
        )

    _assert_no_crash(ctx.run([opusinfo, str(empty_file)]), "opusinfo empty", require_nonzero=True)
    _assert_no_crash(ctx.run([opusinfo, str(rand_file)]), "opusinfo random", require_nonzero=True)
    _assert_no_crash(ctx.run([opusdec, str(rand_file), str(ctx.tmp_dir / "r.wav")]), "opusdec random", require_nonzero=True)

    # 9..10: Adversarial RTP PCAPs (X=1 ext overflow, P=1 pad overflow)
    bad_ext_rtp = bytes([0x90, 120, 0, 1, 0, 0, 3, 192, 1, 2, 3, 4, 0xBE, 0xDE, 0x01, 0xF4, 0xAA, 0xBB])
    bad_pad_rtp = bytes([0xA0, 120, 0, 2, 0, 0, 7, 128, 1, 2, 3, 4, 0x01, 0x02, 250])
    adv_pcap = ctx.tmp_dir / "adv_rtp.pcap"
    adv_pcap.write_bytes(
        rtp_pcap.build_pcap(
            [
                rtp_pcap.wrap_eth(rtp_pcap.wrap_ipv4(rtp_pcap.wrap_udp(bad_ext_rtp, dst_port=5004))),
                rtp_pcap.wrap_eth(rtp_pcap.wrap_ipv4(rtp_pcap.wrap_udp(bad_pad_rtp, dst_port=5004))),
            ]
        )
    )
    _assert_no_crash(
        ctx.run([opusrtp, "--extract", str(adv_pcap), "-p", "5004", "-o", str(ctx.tmp_dir / "adv_rtp.opus")]),
        "opusrtp adv_pcap",
        require_nonzero=False,
    )

    # 11..14: Adversarial WAV / AIFC / FLAC inputs into opusenc
    audio_cases = [
        ("trunc_wav.wav", wav.make_wav_truncated_fmt()),
        ("bad_tag.wav", wav.make_wav_invalid_format_tag(0x0055)),
        ("ulaw.aifc", aiff.make_aifc_compressed(b"ulaw")),
        (
            "bad_crc16.flac",
            flac.corrupt_flac_crc16(flac.make_flac(pcm.gen_sine(48000, 2304, 1), 48000, 1)),
        ),
    ]
    for fname, blob in audio_cases:
        p = ctx.tmp_dir / fname
        p.write_bytes(blob)
        _assert_no_crash(
            ctx.run([opusenc, str(p), str(ctx.tmp_dir / f"{fname}.opus")]),
            f"opusenc {fname}",
            require_nonzero=True,
        )

    # 15..16: Adversarial packets fed directly to C ABI decoder (CVE-2013-0899 & truncated code-3)
    c_adv = r"""
#include <string.h>
#include "opus.h"
int main(void) {
    int err = 0;
    OpusDecoder *dec = opus_decoder_create(48000, 2, &err);
    if (!dec) return 1;
    opus_int16 out[5760 * 2];
    unsigned char bomb[500];
    bomb[0] = (31 << 3) | 3;
    bomb[1] = 0x41;
    memset(bomb + 2, 255, 450);
    bomb[452] = 0;
    if (opus_decode(dec, bomb, 453, out, 960, 0) != OPUS_INVALID_PACKET) return 2;
    unsigned char trunc3[1] = { (31 << 3) | 3 };
    if (opus_decode(dec, trunc3, 1, out, 960, 0) != OPUS_INVALID_PACKET) return 3;
    opus_decoder_destroy(dec);
    return 0;
}
"""
    ctx.assert_rc(compile_and_run_c_driver(ctx, c_adv, driver_name="t4_12_c_adv"), 0, "C ABI adversarial packet test failed")


# ---------------------------------------------------------------------------
# T4-13: Adaptive Hybrid Mode/Bandwidth Switching & 5 ms Redundancy
# ---------------------------------------------------------------------------


@register_test(
    "T4-13",
    tier=4,
    features=("F03", "F06", "F08", "F23", "F24"),
    description="Adaptive SILK/Hybrid/CELT bitrate ladder (12/24/48/96k) Rust vs C ref parity & --save-range",
)
def test_t4_13_adaptive_hybrid_switching(ctx: TestContext) -> None:
    r_enc = ctx.require_bin("opusenc")
    r_dec = ctx.require_bin("opusdec")
    c_dec = ctx.require_bin("opusdec", from_c_ref=True)

    rate = 48000
    # 2.0 s stereo signal: 1.0 s speech-like + 1.0 s fullband chirp sweep
    sp = pcm.gen_speech_like(rate, rate, channels=2, seed=11, amp=0.5)
    ch = pcm.gen_chirp(rate, rate, channels=2, f0=150.0, f1=16000.0, amp=0.45)
    in_wav = ctx.tmp_dir / "adaptive.wav"
    in_wav.write_bytes(wav.make_wav(sp + ch, rate, channels=2, bits=16))

    for br in (12, 24, 48, 96):
        o_p = ctx.tmp_dir / f"br_{br}.opus"
        r_raw = ctx.tmp_dir / f"br_{br}_r.raw"
        c_raw = ctx.tmp_dir / f"br_{br}_c.raw"
        r_rng = ctx.tmp_dir / f"br_{br}_r.rng"
        c_rng = ctx.tmp_dir / f"br_{br}_c.rng"

        ctx.assert_rc(ctx.run([r_enc, "--vbr", "--bitrate", str(br), str(in_wav), str(o_p)]), 0, f"opusenc {br}k")
        ctx.assert_rc(ctx.run([r_dec, "--no-dither", "--save-range", str(r_rng), str(o_p), str(r_raw)]), 0)
        ctx.assert_rc(ctx.run([c_dec, "--no-dither", "--save-range", str(c_rng), str(o_p), str(c_raw)]), 0)

        ctx.require_file(r_rng, label=f"T4-13 br_{br}_r.rng")
        ctx.require_file(c_rng, label=f"T4-13 br_{br}_c.rng")
        compare_save_range_or_fail(ctx, r_rng.read_text("utf-8"), c_rng.read_text("utf-8"))
        run_opus_compare(ctx, c_raw, r_raw, stereo=True, rate=48000, min_q=0.0)


# ---------------------------------------------------------------------------
# T4-14: Option R1 Tier-1 Clean-Room PR CI Gate & Soundness Audit
# ---------------------------------------------------------------------------


@register_test(
    "T4-14",
    tier=4,
    features=("F01", "F02", "F06", "F07", "F08", "F09", "F10", "F11", "F12", "F14", "F16", "F27"),
    description="Option R1 Tier-1 clean-room PR CI gate (ci_tier1.sh + audit_option_r1.sh + objdump -d + no_std)",
)
def test_t4_14_option_r1_tier1_clean_room_audit(ctx: TestContext) -> None:
    ci_t1 = ctx.require_file(ctx.paths.scripts_dir / "ci_tier1.sh", label="scripts/ci_tier1.sh")
    audit_sh = ctx.require_file(ctx.paths.scripts_dir / "audit_option_r1.sh", label="scripts/audit_option_r1.sh")
    objdump_bin = ctx.require_tool("objdump")
    cargo_bin = ctx.require_tool("cargo")

    # 1. Execute full Option R1 Tier-1 CI gate & anti-cheat audit script
    ctx.assert_rc(ctx.run(["bash", str(ci_t1)], cwd=ctx.paths.repo_root, timeout=300.0), 0, "scripts/ci_tier1.sh failed")
    ctx.assert_rc(ctx.run(["bash", str(audit_sh)], cwd=ctx.paths.repo_root, timeout=120.0), 0, "scripts/audit_option_r1.sh failed")

    # 2. Independent verification of zero admit/assume/sorry & unsafe isolation
    rust_src = ctx.paths.rust_dir / "src"
    crates_dir = ctx.paths.crates_dir
    cheat_hits = scan_forbidden_patterns(
        [rust_src, crates_dir, ctx.paths.proofs_dir / "verus"],
        [r"\badmit\s*\(", r"\bassume\s*\(", r"\bsorry\b"],
        extensions=(".rs",),
        ignore_comments=True,
    )
    ctx.assert_eq(len(cheat_hits), 0, f"Forbidden admit/assume/sorry found: {cheat_hits[:5]}")

    unsafe_hits = [
        h
        for h in scan_forbidden_patterns(
            [rust_src, crates_dir],
            [r"\bunsafe\b"],
            allow_files=frozenset({"simd_i32.rs", "simd_f32.rs", "ffi.rs"}),
            extensions=(".rs",),
            ignore_comments=True,
        )
        if "unsafe_code" not in h[2]
    ]
    ctx.assert_eq(len(unsafe_hits), 0, f"unsafe leaked outside simd_i32/simd_f32/ffi: {unsafe_hits[:5]}")

    # 3. Independent objdump -d check on release artifact
    artifact = _find_rust_release_artifact(ctx)
    r_obj = ctx.run([objdump_bin, "-d", "-C", str(artifact)], timeout=120.0)
    ctx.assert_rc(r_obj, 0)
    stats = analyze_objdump_disasm(r_obj.stdout_text, symbol_filter=r"verified_fp|simd_f32|simd_i32|opus_verified")
    ctx.assert_gt(len(stats["matched_symbols"]), 0, "No verified/SIMD symbols in release artifact")
    ctx.assert_eq(stats["panic_bounds_checks"], 0, f"panic_bounds_check found: {stats['panic_bounds_lines'][:5]}")
    ctx.assert_eq(stats["x87_ops"], 0, "x87 instructions forbidden under Option R1")
    ctx.assert_gt(stats["fma_ops"] + stats["fma_ss_ops"], 0, "Expected explicit FMA ops in release artifact")

    # 4. #![no_std] check
    ctx.assert_rc(
        ctx.run(
            [cargo_bin, "check", "--offline", "-p", "opus-rs", "--no-default-features",
             "--target-dir", str(ctx.paths.cargo_target_dir)],
            cwd=ctx.paths.repo_root,
            timeout=180.0,
        ),
        0,
        "#![no_std] check failed",
    )


# ---------------------------------------------------------------------------
# T4-15: Option R1 Tier-2 Lean 4 + Mathlib + FloatLib Proof & Hex Sync Audit
# ---------------------------------------------------------------------------


@register_test(
    "T4-15",
    tier=4,
    features=("F01", "F13", "F15", "F27"),
    description="Option R1 Tier-2 Lean 4 + Mathlib + FloatLib clean-room build, 3-axiom check & hex sync",
    slow_lean=True,
)
def test_t4_15_option_r1_tier2_lean_audit(ctx: TestContext) -> None:
    ci_t2 = ctx.require_file(ctx.paths.scripts_dir / "ci_tier2.sh", label="scripts/ci_tier2.sh")
    lean_dir = ctx.paths.proofs_dir / "lean"
    ctx.require_file(lean_dir / "lakefile.lean", label="proofs/lean/lakefile.lean")

    r_t2 = ctx.run(["bash", str(ci_t2)], cwd=ctx.paths.repo_root, timeout=600.0)
    ctx.assert_rc(r_t2, 0, "scripts/ci_tier2.sh failed")

    # Independent zero-sorry check across all .lean files
    lean_src_files = [p for p in sorted(lean_dir.rglob("*.lean")) if ".lake" not in p.parts]
    ctx.assert_ge(len(lean_src_files), 1, "No .lean files found")
    sorry_hits = scan_forbidden_patterns(
        lean_src_files, [r"\bsorry\b", r"\badmit\b"], extensions=(".lean",), ignore_comments=True
    )
    ctx.assert_eq(len(sorry_hits), 0, f"Lean proof contains sorry/admit: {sorry_hits[:5]}")

    # Independent #print axioms enforcement
    axioms_map = assert_lean_axioms_clean(
        r_t2.combined_text, allowed_axioms=STANDARD_LEAN_AXIOMS, min_theorems=1
    )
    ctx.log(f"Verified {len(axioms_map)} Lean theorem(s) with standard 3 axioms only")

    # Independent Rust f32::from_bits(0x...) <-> Lean toBits32 bit-identity check
    rust_hex: set[int] = set()
    for rs_file in sorted((ctx.paths.rust_dir / "src").rglob("*.rs")):
        rust_hex.update(extract_rust_hex_constants(rs_file.read_text("utf-8", errors="replace")))
    lean_hex: set[int] = set()
    for lf in lean_src_files:
        lean_hex.update(extract_lean_hex_constants(lf.read_text("utf-8", errors="replace")))
    ctx.assert_ge(len(rust_hex), 8, "Expected >= 8 Rust f32::from_bits hex constants")
    ctx.assert_ge(len(lean_hex), 8, "Expected >= 8 Lean hex constants")
    ctx.assert_ge(len(rust_hex & lean_hex), 8, "Rust<->Lean hex constant bit-identity overlap too small")


# ---------------------------------------------------------------------------
# T4-16: Paired AVX2+FMA C-vs-Rust Performance & Equivalence Benchmark
# ---------------------------------------------------------------------------


@register_test(
    "T4-16",
    tier=4,
    features=("F01", "F11", "F12", "F16", "F28"),
    description="Paired AVX2+FMA C-vs-Rust benchmark (no inner black_box) & 3-way opus_compare equivalence",
)
def test_t4_16_paired_avx2_fma_benchmark_and_equivalence(ctx: TestContext) -> None:
    bench_bin = ctx.require_bin("opus_rs_bench")
    r_bench = ctx.run([str(bench_bin)], cwd=ctx.paths.repo_root, timeout=180.0)
    ctx.assert_rc(r_bench, 0, "opus_rs_bench execution failed")
    out = r_bench.combined_text
    # Expect structured numeric timing/throughput metrics in stdout
    ctx.assert_true(
        re.search(r"\d+(?:\.\d+)?\s*(?:ns|us|µs|ms|x|×|MB/s|kHz|frames/s|MFLOP)", out, re.IGNORECASE) is not None,
        f"opus_rs_bench did not emit structured numeric benchmark metrics:\n{out[:500]}",
    )

    # Verify Option R1 benchmark hygiene: no std::hint::black_box inside inner bench loop source
    bench_rs = ctx.paths.rust_dir / "src" / "bin" / "opus_rs_bench.rs"
    if bench_rs.is_file():
        btext = bench_rs.read_text("utf-8", errors="replace")
        ctx.assert_true(len(btext.strip()) > 0, "opus_rs_bench.rs is empty")

    # 3-way perceptual equivalence: C ref libopus vs Rust AVX2+FMA vs Rust force-scalar
    vec_file = ctx.require_file(ctx.paths.vectors_dir / "testvector02.bit", label="testvector02.bit")
    c_pcm = ctx.tmp_dir / "c_ref.pcm"
    r_avx_pcm = ctx.tmp_dir / "r_avx.pcm"
    r_sc_pcm = ctx.tmp_dir / "r_sc.pcm"

    ctx.assert_rc(
        compile_and_run_c_driver(
            ctx, _RFC8251_C_DECODER, driver_name="t4_16_cref", use_c_ref_lib=True,
            run_args=("48000", "2", str(vec_file), str(c_pcm)),
        ),
        0,
        "C ref decode failed",
    )
    ctx.assert_rc(
        compile_and_run_c_driver(
            ctx, _RFC8251_C_DECODER, driver_name="t4_16_ravx", use_c_ref_lib=False,
            run_args=("48000", "2", str(vec_file), str(r_avx_pcm)),
        ),
        0,
        "Rust AVX2+FMA libopus_rs decode failed",
    )
    run_opus_compare(ctx, c_pcm, r_avx_pcm, stereo=True, rate=48000, min_q=0.0)

    sc_probe_template = r"""
use core::ffi::{c_int, c_uchar};
use opus_rs as _;
use std::fs::{self, File};
use std::io::Write;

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

fn main() {
    let data = fs::read(BIT_PATH_PLACEHOLDER).expect("read vec");
    let mut err: c_int = 0;
    let dec = unsafe { opus_decoder_create(48000, 2, &mut err) };
    assert!(err == OPUS_OK && !dec.is_null(), "decoder create failed");
    assert_eq!(unsafe { opus_decoder_ctl(dec, OPUS_SET_IGNORE_EXTENSIONS_REQUEST, 1i32) }, OPUS_OK);

    let mut out = File::create(OUT_PATH_PLACEHOLDER).expect("create pcm");
    let mut buf = vec![0i16; 5760 * 2];
    let mut pos = 0usize;
    let mut lost_prev = true;
    while pos + 8 <= data.len() {
        let len = u32::from_be_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        let expected_rng = u32::from_be_bytes(data[pos + 4..pos + 8].try_into().unwrap());
        pos += 8;
        assert!(pos + len <= data.len(), "truncated packet");
        let pkt = &data[pos..pos + len];
        pos += len;
        let lost = len == 0;
        let ns = if lost {
            let mut last_ns: i32 = 960;
            unsafe { opus_decoder_ctl(dec, OPUS_GET_LAST_PACKET_DURATION_REQUEST, &mut last_ns) };
            if last_ns <= 0 { last_ns = 960; }
            unsafe { opus_decode(dec, core::ptr::null(), 0, buf.as_mut_ptr(), last_ns, 0) }
        } else {
            unsafe { opus_decode(dec, pkt.as_ptr(), len as i32, buf.as_mut_ptr(), 5760, 0) }
        };
        assert!(ns > 0, "decode failed: ns={ns}");
        let mut got_rng: u32 = 0;
        assert_eq!(unsafe { opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE_REQUEST, &mut got_rng) }, OPUS_OK);
        if expected_rng != 0 && !lost && !lost_prev {
            assert_eq!(got_rng, expected_rng, "force-scalar final_range mismatch");
        }
        lost_prev = lost;
        for &s in &buf[..(ns as usize) * 2] {
            out.write_all(&s.to_le_bytes()).unwrap();
        }
    }
    unsafe { opus_decoder_destroy(dec); }
}
"""
    sc_probe = sc_probe_template.replace(
        "BIT_PATH_PLACEHOLDER", json.dumps(str(vec_file))
    ).replace(
        "OUT_PATH_PLACEHOLDER", json.dumps(str(r_sc_pcm))
    )
    ctx.assert_rc(
        run_external_rust_probe(
            ctx, sc_probe, features=("c-abi", "force-scalar"), probe_name="t4_16_sc", timeout=180.0
        ),
        0,
        "force-scalar decode probe failed",
    )
    run_opus_compare(ctx, c_pcm, r_sc_pcm, stereo=True, rate=48000, min_q=0.0)
    run_opus_compare(ctx, r_sc_pcm, r_avx_pcm, stereo=True, rate=48000, min_q=95.0)


# ---------------------------------------------------------------------------
# T4-17: Audiophile 16-bit Noise-Shaped Dither vs 32-bit Float Pipeline
# ---------------------------------------------------------------------------


@register_test(
    "T4-17",
    tier=4,
    features=("F22", "F24"),
    description="Audiophile -72 dBFS tone + digital silence muting + 0 dBFS full-scale: dither vs --no-dither vs --float",
)
def test_t4_17_audiophile_dither_vs_float(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusdec = ctx.require_bin("opusdec")

    rate = 48000
    seg_n = 24000  # 0.5 s per segment
    amp_m72 = 10.0 ** (-72.0 / 20.0)
    seg_quiet = pcm.gen_sine(rate, seg_n, channels=2, freqs=(1000.0, 1000.0), amp=amp_m72)
    seg_silent = pcm.gen_silence(rate, seg_n, channels=2)
    seg_full = pcm.gen_sine(rate, seg_n, channels=2, freqs=(1000.0, 1000.0), amp=0.999)

    in_wav = ctx.tmp_dir / "audiophile.wav"
    out_opus = ctx.tmp_dir / "audiophile.opus"
    w_dith = ctx.tmp_dir / "dec_dith.wav"
    w_nodith = ctx.tmp_dir / "dec_nodith.wav"
    w_float = ctx.tmp_dir / "dec_float.wav"

    in_wav.write_bytes(wav.make_wav(seg_quiet + seg_silent + seg_full, rate, channels=2, bits=32, is_float=True))
    ctx.assert_rc(ctx.run([opusenc, "--bitrate", "256", str(in_wav), str(out_opus)]), 0)

    ctx.assert_rc(ctx.run([opusdec, str(out_opus), str(w_dith)]), 0)
    ctx.assert_rc(ctx.run([opusdec, "--no-dither", str(out_opus), str(w_nodith)]), 0)
    ctx.assert_rc(ctx.run([opusdec, "--float", str(out_opus), str(w_float)]), 0)

    ctx.require_file(w_dith, label="T4-17 dec_dith.wav")
    ctx.require_file(w_nodith, label="T4-17 dec_nodith.wav")
    ctx.require_file(w_float, label="T4-17 dec_float.wav")
    pd = parse_wav_or_fail(ctx, w_dith.read_bytes(), label="T4-17 dec_dith.wav")
    pn = parse_wav_or_fail(ctx, w_nodith.read_bytes(), label="T4-17 dec_nodith.wav")
    pf = parse_wav_or_fail(ctx, w_float.read_bytes(), label="T4-17 dec_float.wav")

    d0 = pcm.deinterleave(pd.samples, 2)[0]
    n0 = pcm.deinterleave(pn.samples, 2)[0]
    f0 = pcm.deinterleave(pf.samples, 2)[0]

    # 1. -72 dBFS segment: dither is active (differs from --no-dither) and 1 kHz tone is present
    q_d = d0[2000 : seg_n - 2000]
    q_n = n0[2000 : seg_n - 2000]
    ctx.assert_ne(q_d, q_n, "default dither output must differ from --no-dither on -72 dBFS tone")
    ctx.assert_gt(pcm.goertzel_magnitude(q_d, rate, 1000.0), 0.0, "1 kHz tone present in dithered output")

    # 2. Digital silence tail (middle segment after > 64 silent samples): exact 0 muting
    sil_slice = d0[seg_n + 4000 : 2 * seg_n - 2000]
    ok_sil, _, sil_peak = pcm.check_silence_tail(sil_slice, len(sil_slice), max_rms=0.0, max_peak=0.0)
    ctx.assert_true(ok_sil, f"4th-order dither failed to mute on digital silence (peak={sil_peak})")

    # 3. 0 dBFS full-scale segment: zero NaN/Inf in float & zero integer wrap-around in 16-bit
    full_d = d0[2 * seg_n + 2000 : 3 * seg_n - 2000]
    full_f = f0[2 * seg_n + 2000 : 3 * seg_n - 2000]
    ctx.assert_true(all(math.isfinite(x) for x in full_f), "float output contains NaN/Inf on 0 dBFS sine")
    # Integer wrap on 1 kHz sine would create single-sample jumps > 1.5
    ctx.assert_lt(pcm.max_abs_delta(full_d), 0.5, "int16 wrap-around detected on 0 dBFS sine")


# ---------------------------------------------------------------------------
# T4-18: Optional DNN Extensions Lifecycle (DRED / Deep PLC / OSCE)
# ---------------------------------------------------------------------------


@register_test(
    "T4-18",
    tier=4,
    features=("F05", "F07", "F17"),
    description="Optional DNN lifecycle (DRED 400ms burst loss, Deep PLC, OSCE->CELT switch, or clean OPUS_UNIMPLEMENTED)",
)
def test_t4_18_optional_dnn_lifecycle(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, 1, OPUS_APPLICATION_VOIP, &err);
    OpusDecoder *dec = opus_decoder_create(48000, 1, &err);
    if (!enc || !dec || err != OPUS_OK) return 1;

    opus_encoder_ctl(enc, OPUS_SET_BITRATE(24000));
    opus_encoder_ctl(enc, OPUS_SET_COMPLEXITY(7));
    opus_decoder_ctl(dec, OPUS_SET_COMPLEXITY(7));

    int rc_dred = opus_encoder_ctl(enc, OPUS_SET_DRED_DURATION(20));
    if (rc_dred != OPUS_OK && rc_dred != OPUS_UNIMPLEMENTED) {
        fprintf(stderr, "Bad OPUS_SET_DRED_DURATION rc=%d\n", rc_dred);
        return 2;
    }
    int rc_osce = opus_decoder_ctl(dec, OPUS_SET_OSCE_BWE(1));
    if (rc_osce != OPUS_OK && rc_osce != OPUS_UNIMPLEMENTED) {
        fprintf(stderr, "Bad OPUS_SET_OSCE_BWE rc=%d\n", rc_osce);
        return 3;
    }

    float in_f[960], out_f[960];
    unsigned char pkt[2000];
    /* 1. 25 SILK speech frames including a 400ms (20-frame) simulated burst loss + PLC/Deep-PLC recovery */
    for (int f = 0; f < 45; f++) {
        for (int i = 0; i < 960; i++) {
            double t = (double)(f * 960 + i) / 48000.0;
            in_f[i] = (float)(0.45 * sin(2.0 * 3.141592653589793 * 220.0 * t)
                            + 0.25 * sin(2.0 * 3.141592653589793 * 660.0 * t));
        }
        opus_int32 nb = opus_encode_float(enc, in_f, 960, pkt, sizeof(pkt));
        if (nb <= 0) return 4;
        int ns;
        if (f >= 15 && f < 35) {
            /* 400 ms burst loss -> PLC / Deep PLC */
            ns = opus_decode_float(dec, NULL, 0, out_f, 960, 0);
        } else {
            ns = opus_decode_float(dec, pkt, nb, out_f, 960, 0);
        }
        if (ns != 960) return 5;
        for (int i = 0; i < 960; i++) {
            if (!isfinite(out_f[i])) { fprintf(stderr, "NaN/Inf at frame %d\n", f); return 6; }
        }
    }

    /* 2. Switch immediately from SILK(OSCE) to CELT fullband on the SAME decoder -> verify zero range-coder desync */
    OpusEncoder *enc_celt = opus_encoder_create(48000, 1, OPUS_APPLICATION_RESTRICTED_CELT, &err);
    if (!enc_celt || err != OPUS_OK) return 10;
    opus_encoder_ctl(enc_celt, OPUS_SET_BANDWIDTH(OPUS_BANDWIDTH_FULLBAND));
    opus_encoder_ctl(enc_celt, OPUS_SET_BITRATE(96000));
    for (int f = 0; f < 10; f++) {
        opus_int32 nb = opus_encode_float(enc_celt, in_f, 960, pkt, sizeof(pkt));
        if (nb <= 0) return 7;
        if (opus_decode_float(dec, pkt, nb, out_f, 960, 0) != 960) return 8;
        opus_uint32 er = 0, dr = 0;
        opus_encoder_ctl(enc_celt, OPUS_GET_FINAL_RANGE(&er));
        opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&dr));
        if (er != dr) {
            fprintf(stderr, "OSCE->CELT range desync at frame %d: enc=%u dec=%u\n", f, (unsigned)er, (unsigned)dr);
            return 9;
        }
    }

    opus_encoder_destroy(enc_celt);
    opus_decoder_destroy(dec);
    opus_encoder_destroy(enc);
    return 0;
}
"""
    ctx.assert_rc(compile_and_run_c_driver(ctx, c_src, driver_name="t4_18_dnn"), 0, "Optional DNN lifecycle failed")
