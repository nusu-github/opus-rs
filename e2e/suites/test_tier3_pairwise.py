"""Tier 3 Cross-Feature Pairwise Matrix (T3-01 .. T3-34).

Verifies multi-feature interactions across all 28 opus-rs requirement feature
areas (F01..F28) strictly through opaque-box external interfaces:
- CLI binaries (opusenc, opusdec, opusinfo, opusrtp)
- C reference binaries (opusenc, opusdec, opusinfo, opusrtp, opus_compare)
- Public C ABI libraries (libopus_rs.so / libopus_rs.a vs C libopus)
- Isolated offline external Cargo probes against workspace crates
- Option R1 formal verification & numerical contract gates (Verus, Gappa,
  Lean 4, objdump -d, MXCSR, hex constant table sync, audit_option_r1.sh)

Strictly Python 3.12+ standard library only. Zero silent skips.
"""

from __future__ import annotations

import json
import math
import os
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
    parse_save_range_or_fail,
    parse_wav_or_fail,
    run_external_rust_probe,
    run_opus_compare,
    scan_forbidden_patterns,
)


def _find_rust_release_artifact(ctx: TestContext) -> Path:
    """Locate a compiled release artifact for objdump -d disassembly checks."""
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
    ctx.fail(
        f"No compiled Rust release artifact found under {ctx.paths.rust_bin_dir} "
        "for objdump -d inspection (expected libopus_rs.so/.a/.rlib or opusenc/opusdec)."
    )


def _db_ratio(a: float, b: float) -> float:
    if a <= 0.0 or b <= 0.0:
        return -999.0
    return 20.0 * math.log10(a / b)


def _extract_audio_packets(ctx: TestContext, opus_path: Path) -> list[bytes]:
    ctx.require_file(opus_path, label=f"Ogg Opus file {opus_path.name}")
    streams = parse_ogg_opus_or_fail(ctx, opus_path.read_bytes(), min_streams=1, label=opus_path.name)
    pkts = streams[0].audio_packets
    ctx.assert_ge(len(pkts), 1, f"Expected >= 1 audio packet in {opus_path}")
    return list(pkts)


def _unpack_raw_pcm16_or_fail(ctx: TestContext, path: Path, label: str = "raw PCM") -> list[float]:
    ctx.require_file(path, label=label)
    raw = path.read_bytes()
    try:
        return pcm.unpack_pcm(raw, bits=16, is_float=False, endian="<")
    except (ValueError, struct.error) as exc:
        ctx.fail(f"Failed to unpack {label} ({len(raw)} bytes): {exc}")


# ---------------------------------------------------------------------------
# T3-01 .. T3-10: CLI Pipeline (WAV/CBR/CVBR/AIFF/FLAC/Ogg-FLAC/Surround/Ambix/Discrete)
# ---------------------------------------------------------------------------


@register_test(
    "T3-01",
    tier=3,
    features=("F23", "F24", "F25"),
    description="opusenc (48k stereo WAV VBR 96k) -> opusinfo -> opusdec gapless & SNR parity",
)
def test_t3_01_wav_vbr_roundtrip(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    rate = 48000
    num_frames = 48000  # 1.0 s exact
    src_samples = pcm.gen_sine(rate, num_frames, channels=2, freqs=(440.0, 660.0), amp=0.5)
    in_wav = ctx.tmp_dir / "in.wav"
    out_opus = ctx.tmp_dir / "out.opus"
    dec_wav = ctx.tmp_dir / "dec.wav"
    in_wav.write_bytes(wav.make_wav(src_samples, rate, channels=2, bits=16))

    r_enc = ctx.run([opusenc, "--vbr", "--bitrate", "96", str(in_wav), str(out_opus)])
    ctx.assert_rc(r_enc, 0, "opusenc VBR 96k failed")
    ctx.require_file(out_opus, "encoded VBR .opus")

    r_info = ctx.run([opusinfo, str(out_opus)])
    ctx.assert_rc(r_info, 0, "opusinfo reported warnings/errors on valid VBR stream")
    ctx.assert_not_in("WARNING:", r_info.stdout_text)
    ctx.assert_not_in("ERROR:", r_info.stdout_text)

    r_dec = ctx.run([opusdec, str(out_opus), str(dec_wav)])
    ctx.assert_rc(r_dec, 0, "opusdec failed")
    ctx.require_file(dec_wav, label="T3-01 dec.wav")
    parsed = parse_wav_or_fail(ctx, dec_wav.read_bytes(), label="T3-01 dec.wav")
    ctx.assert_eq(parsed.rate, rate, "decoded sample rate")
    ctx.assert_eq(parsed.channels, 2, "decoded channel count")
    ctx.assert_eq(
        parsed.num_frames,
        num_frames,
        "gapless pre-skip + end-trim must preserve exact sample count",
    )

    src_ch = pcm.deinterleave(src_samples, 2)
    dec_ch = pcm.deinterleave(parsed.samples, 2)
    for idx, expected_hz in enumerate((440.0, 660.0)):
        dom_hz, _ = pcm.dominant_frequency(dec_ch[idx], rate, f_min=100.0, f_max=2000.0, step_hz=5.0)
        ctx.assert_close(dom_hz, expected_hz, abs_tol=10.0, rel_tol=0.0, msg=f"ch {idx} freq")
        _, corr, snr_db = pcm.aligned_correlation_and_snr(src_ch[idx], dec_ch[idx], max_lag=240)
        ctx.assert_ge(corr, 0.98, f"ch {idx} correlation")
        ctx.assert_ge(snr_db, 20.0, f"ch {idx} SNR dB")


@register_test(
    "T3-02",
    tier=3,
    features=("F23", "F24", "F25"),
    description="opusenc --hard-cbr --save-range -> opusinfo (hard-CBR) -> opusdec --save-range bit-exact",
)
def test_t3_02_hard_cbr_save_range(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    src = pcm.gen_chord(48000, 48000, channels=2, amp=0.5)
    in_wav = ctx.tmp_dir / "in.wav"
    out_opus = ctx.tmp_dir / "cbr.opus"
    dec_wav = ctx.tmp_dir / "dec.wav"
    enc_rng = ctx.tmp_dir / "e.rng"
    dec_rng = ctx.tmp_dir / "d.rng"
    in_wav.write_bytes(wav.make_wav(src, 48000, channels=2, bits=16))

    r_enc = ctx.run([
        opusenc, "--hard-cbr", "--bitrate", "64", "--framesize", "20",
        "--save-range", str(enc_rng), str(in_wav), str(out_opus),
    ])
    ctx.assert_rc(r_enc, 0, "opusenc --hard-cbr failed")
    ctx.require_file(enc_rng, "encoder --save-range output")

    r_info = ctx.run([opusinfo, str(out_opus)])
    ctx.assert_rc(r_info, 0, "opusinfo failed on hard-CBR stream")
    ctx.assert_in("(hard-CBR)", r_info.stdout_text, "opusinfo must tag hard-CBR stream")

    r_dec = ctx.run([opusdec, "--save-range", str(dec_rng), str(out_opus), str(dec_wav)])
    ctx.assert_rc(r_dec, 0, "opusdec --save-range failed")
    ctx.require_file(dec_rng, "decoder --save-range output")

    compare_save_range_or_fail(ctx, enc_rng.read_text("utf-8"), dec_rng.read_text("utf-8"))
    recs = parse_save_range_or_fail(ctx, enc_rng.read_text("utf-8"), label="T3-02 enc.rng")
    ctx.assert_ge(len(recs), 45, "expected ~50 20ms frames for 1s audio")


@register_test(
    "T3-03",
    tier=3,
    features=("F23", "F24", "F25"),
    description="opusenc --cvbr --framesize 60 -> opusinfo 60ms duration -> opusdec exact duration",
)
def test_t3_03_cvbr_framesize_60(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    rate = 48000
    num_frames = 48000
    src = pcm.gen_sine(rate, num_frames, channels=2, base_freq=520.0, amp=0.5)
    in_wav = ctx.tmp_dir / "in.wav"
    out_opus = ctx.tmp_dir / "cvbr60.opus"
    dec_wav = ctx.tmp_dir / "dec.wav"
    in_wav.write_bytes(wav.make_wav(src, rate, channels=2, bits=16))

    r_enc = ctx.run([opusenc, "--cvbr", "--framesize", "60", "--bitrate", "48", str(in_wav), str(out_opus)])
    ctx.assert_rc(r_enc, 0, "opusenc --cvbr --framesize 60 failed")

    r_info = ctx.run([opusinfo, str(out_opus)])
    ctx.assert_rc(r_info, 0, "opusinfo failed on CVBR 60ms stream")
    ctx.assert_true(
        re.search(r"60(?:\.0+)?\s*ms", r_info.stdout_text) is not None,
        f"opusinfo should report 60.0ms packet duration:\n{r_info.stdout_text}",
    )

    # Also verify container packets have 60ms (2880 samples @ 48kHz) frames via Ogg Opus parser
    ctx.require_file(out_opus, label="T3-03 out.opus")
    streams = parse_ogg_opus_or_fail(ctx, out_opus.read_bytes(), label="T3-03 out.opus")
    ctx.assert_eq(len(streams), 1)
    ctx.assert_ge(len(streams[0].audio_packets), 15)

    r_dec = ctx.run([opusdec, str(out_opus), str(dec_wav)])
    ctx.assert_rc(r_dec, 0, "opusdec failed")
    ctx.require_file(dec_wav, label="T3-03 dec.wav")
    parsed = parse_wav_or_fail(ctx, dec_wav.read_bytes(), label="T3-03 dec.wav")
    ctx.assert_le(abs(parsed.num_frames - num_frames), 48, "duration within +-1 ms (48 samples)")


@register_test(
    "T3-04",
    tier=3,
    features=("F22", "F23", "F24", "F25"),
    description="AIFF BE & AIFC sowt LE -> opusenc -> opusinfo -> opusdec tone & amplitude parity",
)
def test_t3_04_aiff_aifc_pipeline(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    rate = 48000
    num_frames = 36000  # 0.75s
    src = pcm.gen_sine(rate, num_frames, channels=2, freqs=(440.0, 880.0), amp=0.45)
    src_ch = pcm.deinterleave(src, 2)
    src_rms = [pcm.rms(c) for c in src_ch]

    variants = [
        ("be.aiff", aiff.make_aiff(src, rate, channels=2, bits=16)),
        ("le_sowt.aifc", aiff.make_aifc(src, rate, channels=2, bits=16, compression=b"sowt")),
    ]
    for name, blob in variants:
        in_path = ctx.tmp_dir / name
        out_opus = ctx.tmp_dir / f"{name}.opus"
        dec_wav = ctx.tmp_dir / f"{name}.wav"
        in_path.write_bytes(blob)

        ctx.assert_rc(ctx.run([opusenc, "--bitrate", "128", str(in_path), str(out_opus)]), 0, f"opusenc {name}")
        ctx.assert_rc(ctx.run([opusinfo, str(out_opus)]), 0, f"opusinfo {name}")
        ctx.assert_rc(ctx.run([opusdec, str(out_opus), str(dec_wav)]), 0, f"opusdec {name}")

        ctx.require_file(dec_wav, label=f"T3-04 {name} dec.wav")
        parsed = parse_wav_or_fail(ctx, dec_wav.read_bytes(), label=f"T3-04 {name} dec.wav")
        ctx.assert_eq(parsed.rate, rate, f"{name} rate")
        ctx.assert_eq(parsed.channels, 2, f"{name} channels")
        dec_ch = pcm.deinterleave(parsed.samples, 2)
        for idx, hz in enumerate((440.0, 880.0)):
            dom, _ = pcm.dominant_frequency(dec_ch[idx], rate, f_min=100.0, f_max=2000.0, step_hz=5.0)
            ctx.assert_close(dom, hz, abs_tol=10.0, rel_tol=0.0, msg=f"{name} ch {idx} freq")
            diff_db = abs(_db_ratio(pcm.rms(dec_ch[idx]), src_rms[idx]))
            ctx.assert_le(diff_db, 1.0, f"{name} ch {idx} amplitude diff dB")


@register_test(
    "T3-05",
    tier=3,
    features=("F19", "F22", "F23", "F24", "F25"),
    description="FLAC with ReplayGain (-6 dB) + UTF-8 tags + 32x32 PNG -> opusenc -> opusinfo -> opusdec --float",
)
def test_t3_05_flac_r128_picture_pipeline(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    rate = 48000
    num_frames = 46080  # multiple of 1152
    src = pcm.gen_sine(rate, num_frames, channels=2, freqs=(600.0, 600.0), amp=0.5)
    icon_png = images.make_png_32x32(color_type=2)
    pic = (1, "image/png", "UTF8 Icon", 32, 32, 24, 0, icon_png)

    in_flac_rg = ctx.tmp_dir / "rg.flac"
    in_flac_ref = ctx.tmp_dir / "ref.flac"
    in_flac_rg.write_bytes(
        flac.make_flac(
            src,
            rate,
            channels=2,
            bits=16,
            comments=[
                "TITLE=日本語FLACテスト",
                "ARTIST=OpusRS",
                "REPLAYGAIN_TRACK_GAIN=-6.00 dB",
            ],
            pictures=[pic],
        )
    )
    in_flac_ref.write_bytes(flac.make_flac(src, rate, channels=2, bits=16))

    rg_opus = ctx.tmp_dir / "rg.opus"
    ref_opus = ctx.tmp_dir / "ref.opus"
    rg_wav = ctx.tmp_dir / "rg.wav"
    ref_wav = ctx.tmp_dir / "ref.wav"

    ctx.assert_rc(ctx.run([opusenc, "--bitrate", "128", str(in_flac_rg), str(rg_opus)]), 0, "opusenc rg.flac")
    ctx.assert_rc(ctx.run([opusenc, "--bitrate", "128", str(in_flac_ref), str(ref_opus)]), 0, "opusenc ref.flac")

    r_info = ctx.run([opusinfo, str(rg_opus)])
    ctx.assert_rc(r_info, 0, "opusinfo failed on FLAC-derived Opus with picture & R128")
    ctx.assert_in("日本語FLACテスト", r_info.stdout_text)

    ctx.require_file(rg_opus, label="FLAC-derived rg.opus")
    streams = parse_ogg_opus_or_fail(ctx, rg_opus.read_bytes(), label="FLAC-derived rg.opus")
    ctx.assert_eq(len(streams), 1)
    pics = streams[0].tags.pictures()
    ctx.assert_ge(len(pics), 1, "METADATA_BLOCK_PICTURE must be propagated")
    ctx.assert_eq(pics[0].pic_type, 1)
    ctx.assert_eq(pics[0].img_data, icon_png)

    ctx.assert_rc(ctx.run([opusdec, "--float", str(rg_opus), str(rg_wav)]), 0, "opusdec --float rg")
    ctx.assert_rc(ctx.run([opusdec, "--float", str(ref_opus), str(ref_wav)]), 0, "opusdec --float ref")

    ctx.require_file(rg_wav, label="T3-05 rg.wav")
    ctx.require_file(ref_wav, label="T3-05 ref.wav")
    rg_parsed = parse_wav_or_fail(ctx, rg_wav.read_bytes(), label="T3-05 rg.wav")
    ref_parsed = parse_wav_or_fail(ctx, ref_wav.read_bytes(), label="T3-05 ref.wav")
    rg_rms = pcm.rms(pcm.deinterleave(rg_parsed.samples, 2)[0])
    ref_rms = pcm.rms(pcm.deinterleave(ref_parsed.samples, 2)[0])
    gain_shift_db = _db_ratio(rg_rms, ref_rms)
    # ReplayGain -6 dB + (-23 - (-18) = -5 dB) R128 reference shift == -11.0 dB
    ctx.assert_close(
        gain_shift_db,
        -11.0,
        abs_tol=1.5,
        rel_tol=0.0,
        msg=f"ReplayGain -> R128 shift expected -11.0 +- 1.5 dB, got {gain_shift_db:.2f} dB",
    )


@register_test(
    "T3-06",
    tier=3,
    features=("F22", "F23", "F24", "F25"),
    description="Ogg-FLAC input -> opusenc -> opusinfo -> opusdec tags & tone preservation",
)
def test_t3_06_ogg_flac_pipeline(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    rate = 48000
    num_frames = 34560  # 30 * 1152
    src = pcm.gen_sine(rate, num_frames, channels=2, freqs=(750.0, 1050.0), amp=0.45)
    in_oga = ctx.tmp_dir / "in.oga"
    out_opus = ctx.tmp_dir / "out.opus"
    dec_wav = ctx.tmp_dir / "dec.wav"
    in_oga.write_bytes(
        flac.make_ogg_flac(
            src, rate, channels=2, bits=16, comments=["TITLE=OggFlacRoundtrip", "ALBUM=SuiteT3"]
        )
    )

    ctx.assert_rc(ctx.run([opusenc, "--bitrate", "128", str(in_oga), str(out_opus)]), 0, "opusenc Ogg-FLAC")
    r_info = ctx.run([opusinfo, str(out_opus)])
    ctx.assert_rc(r_info, 0, "opusinfo Ogg-FLAC output")
    ctx.assert_in("OggFlacRoundtrip", r_info.stdout_text)
    ctx.assert_in("SuiteT3", r_info.stdout_text)

    ctx.assert_rc(ctx.run([opusdec, str(out_opus), str(dec_wav)]), 0, "opusdec Ogg-FLAC output")
    ctx.require_file(dec_wav, label="T3-06 dec.wav")
    parsed = parse_wav_or_fail(ctx, dec_wav.read_bytes(), label="T3-06 dec.wav")
    dec_ch = pcm.deinterleave(parsed.samples, 2)
    for idx, hz in enumerate((750.0, 1050.0)):
        dom, _ = pcm.dominant_frequency(dec_ch[idx], rate, f_min=100.0, f_max=2000.0, step_hz=5.0)
        ctx.assert_close(dom, hz, abs_tol=10.0, rel_tol=0.0, msg=f"Ogg-FLAC ch {idx} freq")


@register_test(
    "T3-07",
    tier=3,
    features=("F22", "F23", "F24", "F25"),
    description="7.1 WAVEFORMATEXTENSIBLE -> opusenc (Fam 1) -> opusinfo -> opusdec 7.1 & --force-stereo",
)
def test_t3_07_surround_7_1_permutation(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    rate = 48000
    num_frames = 48000
    src, freqs = pcm.gen_surround_7_1(rate, num_frames, amp=0.4)
    in_wav = ctx.tmp_dir / "in_7_1.wav"
    out_opus = ctx.tmp_dir / "out_7_1.opus"
    dec_71 = ctx.tmp_dir / "dec_7_1.wav"
    dec_st = ctx.tmp_dir / "dec_stereo.wav"
    in_wav.write_bytes(wav.make_wav(src, rate, channels=8, bits=16, extensible=True))

    ctx.assert_rc(ctx.run([opusenc, "--bitrate", "450", str(in_wav), str(out_opus)]), 0, "opusenc 7.1")

    r_info = ctx.run([opusinfo, str(out_opus)])
    ctx.assert_rc(r_info, 0, "opusinfo 7.1")
    ctx.assert_in("Channel Mapping Family: 1", r_info.stdout_text)
    ctx.require_file(out_opus, label="T3-07 7.1 out.opus")
    streams = parse_ogg_opus_or_fail(ctx, out_opus.read_bytes(), label="T3-07 7.1 out.opus")
    ctx.assert_eq(streams[0].head.mapping_family, 1)
    ctx.assert_eq(streams[0].head.stream_count, 5, "7.1 stream count")
    ctx.assert_eq(streams[0].head.coupled_count, 3, "7.1 coupled stream count")

    ctx.assert_rc(ctx.run([opusdec, str(out_opus), str(dec_71)]), 0, "opusdec 7.1")
    ctx.require_file(dec_71, label="T3-07 dec_71.wav")
    parsed_71 = parse_wav_or_fail(ctx, dec_71.read_bytes(), label="T3-07 dec_71.wav")
    ctx.assert_true(parsed_71.is_extensible, "7.1 output WAV must be WAVEFORMATEXTENSIBLE")
    ctx.assert_eq(parsed_71.channel_mask, wav.WAV_CHANNEL_MASKS[8], "7.1 channel mask 0x63F")
    ctx.assert_eq(parsed_71.channels, 8)
    dec_ch = pcm.deinterleave(parsed_71.samples, 8)
    for ch_idx, expected_hz in enumerate(freqs):
        dom, _ = pcm.dominant_frequency(dec_ch[ch_idx], rate, f_min=40.0, f_max=1500.0, step_hz=5.0)
        ctx.assert_close(
            dom,
            expected_hz,
            abs_tol=15.0,
            rel_tol=0.0,
            msg=f"7.1 channel {ch_idx} frequency mismatch (channel swap bug?)",
        )

    ctx.assert_rc(ctx.run([opusdec, "--force-stereo", str(out_opus), str(dec_st)]), 0, "opusdec --force-stereo")
    ctx.require_file(dec_st, label="T3-07 dec_st.wav")
    parsed_st = parse_wav_or_fail(ctx, dec_st.read_bytes(), label="T3-07 dec_st.wav")
    ctx.assert_eq(parsed_st.channels, 2)
    st_ch = pcm.deinterleave(parsed_st.samples, 2)
    ctx.assert_gt(pcm.rms(st_ch[0]), 0.05, "downmixed stereo L non-silent")
    ctx.assert_gt(pcm.rms(st_ch[1]), 0.05, "downmixed stereo R non-silent")


@register_test(
    "T3-08",
    tier=3,
    features=("F03", "F19", "F23", "F24", "F25"),
    description="9-ch 2nd-order Ambix -> opusenc --channels ambix (Fam 3) -> opusinfo -> opusdec",
)
def test_t3_08_ambisonics_family_3(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    rate = 48000
    num_frames = 36000
    src = pcm.gen_ambix(order=2, non_diegetic=False, rate=rate, num_frames=num_frames, amp=0.4)
    in_raw = ctx.tmp_dir / "soa_9ch.raw"
    out_opus = ctx.tmp_dir / "soa.opus"
    dec_raw = ctx.tmp_dir / "dec_9ch.raw"
    dec_st = ctx.tmp_dir / "dec_st.wav"
    in_raw.write_bytes(pcm.pack_pcm(src, bits=16, is_float=False, endian="<"))

    r_enc = ctx.run([
        opusenc, "--raw", "--raw-bits", "16", "--raw-rate", str(rate),
        "--raw-chan", "9", "--channels", "ambix", "--bitrate", "450",
        str(in_raw), str(out_opus),
    ])
    ctx.assert_rc(r_enc, 0, "opusenc 9-ch ambix Family 3 failed")

    r_info = ctx.run([opusinfo, str(out_opus)])
    ctx.assert_rc(r_info, 0, "opusinfo 9-ch ambix Family 3 failed")
    ctx.assert_in("Channel Mapping Family: 3", r_info.stdout_text)
    ctx.assert_in("Demixing Matrix", r_info.stdout_text)

    ctx.require_file(out_opus, label="T3-08 soa.opus")
    streams = parse_ogg_opus_or_fail(ctx, out_opus.read_bytes(), label="T3-08 soa.opus")
    ctx.assert_eq(streams[0].head.mapping_family, 3)
    ctx.assert_eq(streams[0].head.channels, 9)
    ctx.assert_gt(len(streams[0].head.demix_matrix), 0, "Family 3 Q15 demixing matrix must be present")

    ctx.assert_rc(ctx.run([opusdec, str(out_opus), str(dec_raw)]), 0, "opusdec 9-ch ambix raw")
    dec_samples = _unpack_raw_pcm16_or_fail(ctx, dec_raw, label="T3-08 dec_9ch.raw")
    ctx.assert_eq(len(dec_samples) // 9, num_frames, "9-ch Ambix decoded frame count")

    src_ch = pcm.deinterleave(src, 9)
    dec_ch = pcm.deinterleave(dec_samples, 9)
    active_checked = 0
    for c in range(9):
        if pcm.rms(src_ch[c]) > 0.05:
            _, corr, _ = pcm.aligned_correlation_and_snr(src_ch[c], dec_ch[c], max_lag=240)
            ctx.assert_ge(corr, 0.90, f"SOA ACN channel {c} correlation")
            active_checked += 1
    ctx.assert_ge(active_checked, 4, "expected >= 4 active ACN channels checked")

    ctx.assert_rc(ctx.run([opusdec, "--force-stereo", str(out_opus), str(dec_st)]), 0, "opusdec 9-ch --force-stereo")
    ctx.require_file(dec_st, label="T3-08 dec_st.wav")
    parsed_st = parse_wav_or_fail(ctx, dec_st.read_bytes(), label="T3-08 dec_st.wav")
    ctx.assert_eq(parsed_st.channels, 2)


@register_test(
    "T3-09",
    tier=3,
    features=("F19", "F23", "F24", "F25"),
    description="25-ch 4th-order Ambix raw -> opusenc --channels ambix (Fam 2) -> opusinfo -> opusdec",
)
def test_t3_09_ambisonics_family_2_25ch(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    rate = 48000
    num_frames = 24000  # 0.5 s
    src = pcm.gen_ambix(order=4, non_diegetic=False, rate=rate, num_frames=num_frames, amp=0.35)
    in_raw = ctx.tmp_dir / "ambix_25ch.raw"
    out_opus = ctx.tmp_dir / "ambix_25ch.opus"
    dec_raw = ctx.tmp_dir / "dec_25ch.raw"
    in_raw.write_bytes(pcm.pack_pcm(src, bits=16, is_float=False, endian="<"))

    r_enc = ctx.run([
        opusenc, "--raw", "--raw-bits", "16", "--raw-rate", str(rate),
        "--raw-chan", "25", "--channels", "ambix", "--bitrate", "800",
        str(in_raw), str(out_opus),
    ])
    ctx.assert_rc(r_enc, 0, "opusenc 25-ch ambix Family 2 failed")

    r_info = ctx.run([opusinfo, str(out_opus)])
    ctx.assert_rc(r_info, 0, "opusinfo 25-ch ambix Family 2 failed")
    ctx.assert_in("Channel Mapping Family: 2", r_info.stdout_text)
    ctx.assert_in("Channels: 25", r_info.stdout_text)

    ctx.require_file(out_opus, label="T3-09 25ch ambix.opus")
    streams = parse_ogg_opus_or_fail(ctx, out_opus.read_bytes(), label="T3-09 25ch ambix.opus")
    ctx.assert_eq(streams[0].head.mapping_family, 2)
    ctx.assert_eq(streams[0].head.channels, 25)

    ctx.assert_rc(ctx.run([opusdec, str(out_opus), str(dec_raw)]), 0, "opusdec 25-ch ambix")
    dec_samples = _unpack_raw_pcm16_or_fail(ctx, dec_raw, label="T3-09 dec_raw")
    ctx.assert_le(abs((len(dec_samples) // 25) - num_frames), 48, "25-ch decoded duration")
    dec_w = pcm.deinterleave(dec_samples, 25)[0]
    ctx.assert_gt(pcm.rms(dec_w), 0.05, "25-ch Ambix W channel non-silent")


@register_test(
    "T3-10",
    tier=3,
    features=("F19", "F23", "F24", "F25"),
    description="4-ch discrete WAV -> opusenc --channels discrete (Fam 255) -> opusinfo -> opusdec contract",
)
def test_t3_10_discrete_family_255(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    rate = 48000
    num_frames = 24000
    src, freqs = pcm.gen_discrete_multichannel(rate, num_frames, channels=4, amp=0.4)
    in_wav = ctx.tmp_dir / "disc4.wav"
    out_opus = ctx.tmp_dir / "disc4.opus"
    dec_raw = ctx.tmp_dir / "disc4.raw"
    in_wav.write_bytes(wav.make_wav(src, rate, channels=4, bits=16, extensible=True))

    ctx.assert_rc(
        ctx.run([opusenc, "--channels", "discrete", "--bitrate", "192", str(in_wav), str(out_opus)]),
        0,
        "opusenc --channels discrete failed",
    )

    r_info = ctx.run([opusinfo, str(out_opus)])
    ctx.assert_rc(r_info, 0, "opusinfo Family 255 failed")
    ctx.assert_in("Channel Mapping Family: 255", r_info.stdout_text)
    ctx.require_file(out_opus, label="T3-10 disc4.opus")
    streams = parse_ogg_opus_or_fail(ctx, out_opus.read_bytes(), label="T3-10 disc4.opus")
    ctx.assert_eq(streams[0].head.mapping_family, 255)
    ctx.assert_eq(streams[0].head.stream_count, 4)
    ctx.assert_eq(streams[0].head.coupled_count, 0)

    r_dec = ctx.run([opusdec, str(out_opus), str(dec_raw)])
    # Must never crash by signal; either decodes cleanly (rc 0) OR matches opusfile OP_EIMPL rejection (rc 1 + stderr)
    ctx.assert_ge(r_dec.returncode, 0, "opusdec must not crash on Family 255")
    if r_dec.returncode == 0:
        dec_samples = _unpack_raw_pcm16_or_fail(ctx, dec_raw, label="T3-10 disc4.raw")
        ctx.assert_le(abs((len(dec_samples) // 4) - num_frames), 48, "Family 255 decoded frame count")
        dec_ch = pcm.deinterleave(dec_samples, 4)
        for c, hz in enumerate(freqs):
            dom, _ = pcm.dominant_frequency(dec_ch[c], rate, f_min=80.0, f_max=1500.0, step_hz=5.0)
            ctx.assert_close(dom, hz, abs_tol=15.0, rel_tol=0.0, msg=f"discrete ch {c} freq")
    else:
        ctx.assert_eq(r_dec.returncode, 1, "Family 255 unsupported rejection should exit 1")
        ctx.assert_true(bool(r_dec.stderr_text.strip()), "opusdec Family 255 rejection must explain error on stderr")


# ---------------------------------------------------------------------------
# T3-11 .. T3-16: Chaining, RTP/PCAP Pipelines, Unix Pipes, Resampler+Gain+Dither
# ---------------------------------------------------------------------------


@register_test(
    "T3-11",
    tier=3,
    features=("F18", "F20", "F24", "F25"),
    description="Gapless chained stream (serial 101 + 202) -> opusinfo (2 links) -> opusdec exact sample sum",
)
def test_t3_11_gapless_chained_stream(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    rate = 48000
    n1, n2 = 24000, 36000
    w1 = ctx.tmp_dir / "t1.wav"
    w2 = ctx.tmp_dir / "t2.wav"
    o1 = ctx.tmp_dir / "t1.opus"
    o2 = ctx.tmp_dir / "t2.opus"
    chain = ctx.tmp_dir / "chain.opus"
    dec_wav = ctx.tmp_dir / "chain_dec.wav"

    w1.write_bytes(wav.make_wav(pcm.gen_sine(rate, n1, channels=2, base_freq=400.0), rate, 2))
    w2.write_bytes(wav.make_wav(pcm.gen_sine(rate, n2, channels=2, base_freq=800.0), rate, 2))

    ctx.assert_rc(ctx.run([opusenc, "--serial", "101", "--bitrate", "96", str(w1), str(o1)]), 0)
    ctx.assert_rc(ctx.run([opusenc, "--serial", "202", "--bitrate", "96", str(w2), str(o2)]), 0)
    ctx.require_file(o1, label="T3-11 t1.opus")
    ctx.require_file(o2, label="T3-11 t2.opus")
    chain.write_bytes(o1.read_bytes() + o2.read_bytes())

    r_info = ctx.run([opusinfo, str(chain)])
    ctx.assert_rc(r_info, 0, "opusinfo failed on valid 2-link chained stream")
    ctx.assert_in("New logical stream (#1", r_info.stdout_text)
    ctx.assert_in("New logical stream (#2", r_info.stdout_text)
    ctx.assert_not_in("WARNING:", r_info.stdout_text)

    ctx.assert_rc(ctx.run([opusdec, str(chain), str(dec_wav)]), 0, "opusdec chained stream failed")
    ctx.require_file(dec_wav, label="T3-11 chain_dec.wav")
    parsed = parse_wav_or_fail(ctx, dec_wav.read_bytes(), label="T3-11 chain_dec.wav")
    ctx.assert_eq(parsed.num_frames, n1 + n2, "chained gapless sample count must equal n1 + n2")
    ch0 = pcm.deinterleave(parsed.samples, 2)[0]
    f1, _ = pcm.dominant_frequency(ch0[1000 : n1 - 1000], rate, f_min=100.0, f_max=1500.0, step_hz=5.0)
    f2, _ = pcm.dominant_frequency(ch0[n1 + 1000 : n1 + n2 - 1000], rate, f_min=100.0, f_max=1500.0, step_hz=5.0)
    ctx.assert_close(f1, 400.0, abs_tol=10.0, rel_tol=0.0, msg="link 1 tone")
    ctx.assert_close(f2, 800.0, abs_tol=10.0, rel_tol=0.0, msg="link 2 tone")


@register_test(
    "T3-12",
    tier=3,
    features=("F20", "F24"),
    description="Chained rate-mismatch stream (44100 + 24000 Hz): seekable (48000 Hz) vs unseekable stdin (44100 Hz)",
)
def test_t3_12_chained_seekable_vs_unseekable(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusdec = ctx.require_bin("opusdec")

    w1 = ctx.tmp_dir / "r44.wav"
    w2 = ctx.tmp_dir / "r24.wav"
    o1 = ctx.tmp_dir / "r44.opus"
    o2 = ctx.tmp_dir / "r24.opus"
    chain = ctx.tmp_dir / "chain.opus"
    dec_seek = ctx.tmp_dir / "dec_seek.wav"
    dec_pipe = ctx.tmp_dir / "dec_pipe.wav"

    w1.write_bytes(wav.make_wav(pcm.gen_sine(44100, 22050, channels=2, base_freq=440.0), 44100, 2))
    w2.write_bytes(wav.make_wav(pcm.gen_sine(24000, 12000, channels=2, base_freq=660.0), 24000, 2))
    ctx.assert_rc(ctx.run([opusenc, "--serial", "301", str(w1), str(o1)]), 0)
    ctx.assert_rc(ctx.run([opusenc, "--serial", "302", str(w2), str(o2)]), 0)
    ctx.require_file(o1, label="T3-12 r44.opus")
    ctx.require_file(o2, label="T3-12 r24.opus")
    chain_bytes = o1.read_bytes() + o2.read_bytes()
    chain.write_bytes(chain_bytes)

    r_seek = ctx.run([opusdec, str(chain), str(dec_seek)])
    ctx.assert_rc(r_seek, 0, "seekable chained decode failed")
    ctx.require_file(dec_seek, label="T3-12 dec_seek.wav")
    parsed_seek = parse_wav_or_fail(ctx, dec_seek.read_bytes(), label="T3-12 dec_seek.wav")
    ctx.assert_eq(parsed_seek.rate, 48000, "seekable rate-mismatch chain must force 48000 Hz")
    dur_seek = parsed_seek.num_frames / float(parsed_seek.rate)
    ctx.assert_close(dur_seek, 1.0, abs_tol=0.02, rel_tol=0.0, msg="seekable chain duration")

    r_pipe = ctx.run([opusdec, "-", str(dec_pipe)], stdin_bytes=chain_bytes)
    ctx.assert_rc(r_pipe, 0, "unseekable stdin chained decode failed")
    ctx.require_file(dec_pipe, label="T3-12 dec_pipe.wav")
    parsed_pipe = parse_wav_or_fail(ctx, dec_pipe.read_bytes(), label="T3-12 dec_pipe.wav")
    ctx.assert_eq(parsed_pipe.rate, 44100, "unseekable rate-mismatch chain must stay at link-0 44100 Hz")
    dur_pipe = parsed_pipe.num_frames / float(parsed_pipe.rate)
    ctx.assert_close(dur_pipe, 1.0, abs_tol=0.02, rel_tol=0.0, msg="unseekable chain duration")


@register_test(
    "T3-13",
    tier=3,
    features=("F23", "F24", "F25", "F26"),
    description="5-stage live UDP RTP -> PCAP -> opusrtp --extract -> opusinfo -> opusdec pipeline",
)
def test_t3_13_live_udp_rtp_pcap_extract_decode(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusrtp = ctx.require_bin("opusrtp")
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    rate = 48000
    num_frames = 9600  # 0.2 s (10 x 20ms packets -> fast real-time pacing)
    src = pcm.gen_sine(rate, num_frames, channels=2, freqs=(500.0, 750.0), amp=0.5)
    in_wav = ctx.tmp_dir / "tone.wav"
    tx_opus = ctx.tmp_dir / "tx.opus"
    cap_pcap = ctx.tmp_dir / "cap.pcap"
    ext_opus = ctx.tmp_dir / "ext.opus"
    dec_wav = ctx.tmp_dir / "dec.wav"
    in_wav.write_bytes(wav.make_wav(src, rate, 2))

    ctx.assert_rc(ctx.run([opusenc, "--bitrate", "96", "--framesize", "20", str(in_wav), str(tx_opus)]), 0)
    expected_pkts = len(_extract_audio_packets(ctx, tx_opus))

    with rtp_pcap.UdpCaptureServer(host="127.0.0.1", port=0) as srv:
        port = srv.port
        r_tx = ctx.run([opusrtp, "-d", "127.0.0.1", "-p", str(port), "-t", "120", str(tx_opus)])
        ctx.assert_rc(r_tx, 0, "opusrtp UDP transmit failed")
        captured = srv.wait_for_packets(expected_pkts, timeout=3.0)

    ctx.assert_eq(len(captured), expected_pkts, "captured UDP packet count vs source Ogg Opus packets")
    frames = [
        rtp_pcap.wrap_eth(
            rtp_pcap.wrap_ipv4(
                rtp_pcap.wrap_udp(dgram, src_port=45000, dst_port=port, src_ip="127.0.0.1", dst_ip="127.0.0.1"),
                src_ip="127.0.0.1",
                dst_ip="127.0.0.1",
            )
        )
        for dgram in captured
    ]
    cap_pcap.write_bytes(rtp_pcap.build_pcap(frames, linktype=rtp_pcap.DLT_EN10MB))

    r_ext = ctx.run([
        opusrtp, "--extract", str(cap_pcap), "-p", str(port), "-t", "120",
        "-r", str(rate), "-c", "2", "-o", str(ext_opus),
    ])
    ctx.assert_rc(r_ext, 0, "opusrtp --extract failed")

    r_info = ctx.run([opusinfo, str(ext_opus)])
    ctx.assert_rc(r_info, 0, "opusinfo failed on extracted .opus")

    ctx.assert_rc(ctx.run([opusdec, str(ext_opus), str(dec_wav)]), 0, "opusdec extracted .opus")
    ctx.require_file(dec_wav, label="T3-13 dec.wav")
    parsed = parse_wav_or_fail(ctx, dec_wav.read_bytes(), label="T3-13 dec.wav")
    dec_ch = pcm.deinterleave(parsed.samples, 2)
    src_ch = pcm.deinterleave(src, 2)
    for idx, hz in enumerate((500.0, 750.0)):
        dom, _ = pcm.dominant_frequency(dec_ch[idx], rate, f_min=100.0, f_max=1500.0, step_hz=5.0)
        ctx.assert_close(dom, hz, abs_tol=15.0, rel_tol=0.0, msg=f"RTP ch {idx} freq")
        _, _, snr_db = pcm.aligned_correlation_and_snr(src_ch[idx], dec_ch[idx], max_lag=480)
        ctx.assert_ge(snr_db, 18.0, f"RTP ch {idx} SNR dB")


@register_test(
    "T3-14",
    tier=3,
    features=("F21", "F25", "F26"),
    description="PCAP multi-encapsulation (802.1Q + IPv6 + UDP + RTP X=1/P=1/CC=1) -> opusrtp --extract -> opusinfo",
)
def test_t3_14_pcap_multi_encap_extract_info(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusrtp = ctx.require_bin("opusrtp")
    opusinfo = ctx.require_bin("opusinfo")

    in_wav = ctx.tmp_dir / "src.wav"
    src_opus = ctx.tmp_dir / "src.opus"
    in_wav.write_bytes(wav.make_wav(pcm.gen_sine(48000, 19200, channels=2), 48000, 2))
    ctx.assert_rc(ctx.run([opusenc, "--bitrate", "64", "--framesize", "20", str(in_wav), str(src_opus)]), 0)
    audio_pkts = _extract_audio_packets(ctx, src_opus)

    frames: list[bytes] = []
    for idx, payload in enumerate(audio_pkts):
        rtp_raw = rtp_pcap.build_rtp_packet(
            payload,
            seq=(1000 + idx) & 0xFFFF,
            timestamp=idx * 960,
            ssrc=0xCAFEBABE,
            payload_type=115,
            csrcs=(0x11223344,),
            ext_profile=0xBEDE,
            ext_words=(0x01020304, 0x05060708),
            pad_len=4,
        )
        udp = rtp_pcap.wrap_udp(rtp_raw, src_port=41000, dst_port=5004, src_ip="::1", dst_ip="::1", ipv6=True)
        ip6 = rtp_pcap.wrap_ipv6(udp, src_ip="::1", dst_ip="::1")
        eth = rtp_pcap.wrap_eth(
            ip6, ethertype=rtp_pcap.ETHERTYPE_IPV6, vlan_tags=((rtp_pcap.ETHERTYPE_VLAN_8021Q, 100),)
        )
        frames.append(eth)

    in_pcap = ctx.tmp_dir / "multi_encap.pcap"
    ext_opus = ctx.tmp_dir / "ext.opus"
    in_pcap.write_bytes(rtp_pcap.build_pcap(frames, linktype=rtp_pcap.DLT_EN10MB))

    ctx.assert_rc(
        ctx.run([opusrtp, "--extract", str(in_pcap), "-p", "5004", "-t", "115", "-o", str(ext_opus)]),
        0,
        "opusrtp --extract on 802.1Q + IPv6 + X=1/P=1/CC=1 failed",
    )
    r_info = ctx.run([opusinfo, str(ext_opus)])
    ctx.assert_rc(r_info, 0, "opusinfo failed on multi-encap extracted stream")
    ctx.assert_not_in("WARNING:", r_info.stdout_text)
    ext_pkts = _extract_audio_packets(ctx, ext_opus)
    ctx.assert_eq(ext_pkts, audio_pkts, "extracted Opus payloads must match source payloads byte-for-byte")


@register_test(
    "T3-15",
    tier=3,
    features=("F23", "F24"),
    description="Zero-disk Unix pipe streaming: opusenc - - | opusdec --force-wav - - matches file roundtrip",
)
def test_t3_15_unix_pipe_streaming(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusdec = ctx.require_bin("opusdec")

    rate = 48000
    num_frames = 24000
    src = pcm.gen_sine(rate, num_frames, channels=2, freqs=(440.0, 550.0), amp=0.5)
    wav_bytes = wav.make_wav(src, rate, 2)

    r_enc = ctx.run([opusenc, "--quiet", "--bitrate", "96", "-", "-"], stdin_bytes=wav_bytes)
    ctx.assert_rc(r_enc, 0, "piped opusenc - - failed")
    ctx.assert_true(r_enc.stdout.startswith(b"OggS"), "opusenc stdout must start with OggS without log leakage")

    r_dec = ctx.run([opusdec, "--quiet", "--force-wav", "-", "-"], stdin_bytes=r_enc.stdout)
    ctx.assert_rc(r_dec, 0, "piped opusdec --force-wav - - failed")
    ctx.assert_true(
        r_dec.stdout.startswith(b"RIFF\xff\xff\xff\xffWAVE"),
        "piped opusdec --force-wav stdout must emit RIFF\\xff\\xff\\xff\\xffWAVE header",
    )
    parsed = parse_wav_or_fail(ctx, r_dec.stdout, allow_implausible_size=True, label="T3-15 piped WAV")
    ctx.assert_eq(parsed.num_frames, num_frames, "piped decoded sample count")
    dec_ch = pcm.deinterleave(parsed.samples, 2)
    dom0, _ = pcm.dominant_frequency(dec_ch[0], rate, f_min=100.0, f_max=1500.0, step_hz=5.0)
    ctx.assert_close(dom0, 440.0, abs_tol=10.0, rel_tol=0.0, msg="piped L tone")


@register_test(
    "T3-16",
    tier=3,
    features=("F22", "F23", "F24"),
    description="Resampler (44.1kHz) + --gain -3.0 dB + dither vs --no-dither vs --float combined",
)
def test_t3_16_resampler_gain_dither_combined(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusdec = ctx.require_bin("opusdec")

    rate = 44100
    num_frames = 44100
    src = pcm.gen_sine(rate, num_frames, channels=2, freqs=(1000.0, 1000.0), amp=0.5)
    in_wav = ctx.tmp_dir / "in44.wav"
    out_opus = ctx.tmp_dir / "out44.opus"
    in_wav.write_bytes(wav.make_wav(src, rate, 2))

    ctx.assert_rc(ctx.run([opusenc, "--bitrate", "128", str(in_wav), str(out_opus)]), 0)

    w_unity = ctx.tmp_dir / "unity.wav"
    w_dither = ctx.tmp_dir / "dither_m3.wav"
    w_nodith = ctx.tmp_dir / "nodith_m3.wav"
    w_float = ctx.tmp_dir / "float_m3.wav"

    ctx.assert_rc(ctx.run([opusdec, "--rate", "44100", "--gain", "0", str(out_opus), str(w_unity)]), 0)
    ctx.assert_rc(ctx.run([opusdec, "--rate", "44100", "--gain", "-3.0", str(out_opus), str(w_dither)]), 0)
    ctx.assert_rc(ctx.run([opusdec, "--rate", "44100", "--gain", "-3.0", "--no-dither", str(out_opus), str(w_nodith)]), 0)
    ctx.assert_rc(ctx.run([opusdec, "--rate", "44100", "--gain", "-3.0", "--float", str(out_opus), str(w_float)]), 0)

    for label, p in (("unity", w_unity), ("dither", w_dither), ("no-dither", w_nodith), ("float", w_float)):
        ctx.require_file(p, label=f"T3-16 {label}.wav")
    p_u = parse_wav_or_fail(ctx, w_unity.read_bytes(), label="T3-16 unity.wav")
    p_d = parse_wav_or_fail(ctx, w_dither.read_bytes(), label="T3-16 dither.wav")
    p_n = parse_wav_or_fail(ctx, w_nodith.read_bytes(), label="T3-16 no-dither.wav")
    p_f = parse_wav_or_fail(ctx, w_float.read_bytes(), label="T3-16 float.wav")
    for label, parsed in (("unity", p_u), ("dither", p_d), ("no-dither", p_n), ("float", p_f)):
        ctx.assert_eq(parsed.rate, 44100, f"{label} output rate")

    rms_u = pcm.rms(pcm.deinterleave(p_u.samples, 2)[0])
    for label, parsed in (("dither", p_d), ("no-dither", p_n), ("float", p_f)):
        rms_v = pcm.rms(pcm.deinterleave(parsed.samples, 2)[0])
        delta_db = _db_ratio(rms_v, rms_u)
        ctx.assert_close(delta_db, -3.0, abs_tol=0.4, rel_tol=0.0, msg=f"{label} gain shift dB")
        ctx.assert_le(pcm.peak_abs(parsed.samples), 1.0, f"{label} zero clipping/wrap")


# ---------------------------------------------------------------------------
# T3-17 .. T3-22: Bidirectional C Reference & C ABI Interop
# ---------------------------------------------------------------------------


@register_test(
    "T3-17",
    tier=3,
    features=("F01", "F23", "F24"),
    description="C ref opusenc -> Rust opusinfo + Rust opusdec vs C opusdec (bit-exact range + opus_compare)",
)
def test_t3_17_c_enc_to_rust_info_dec(ctx: TestContext) -> None:
    c_enc = ctx.require_bin("opusenc", from_c_ref=True)
    c_dec = ctx.require_bin("opusdec", from_c_ref=True)
    r_info = ctx.require_bin("opusinfo")
    r_dec = ctx.require_bin("opusdec")

    src_st = pcm.gen_chord(48000, 48000, channels=2, amp=0.5)
    w_st = ctx.tmp_dir / "st.wav"
    w_st.write_bytes(wav.make_wav(src_st, 48000, 2))

    src_51, _ = pcm.gen_surround_5_1(48000, 24000, amp=0.4)
    w_51 = ctx.tmp_dir / "s51.wav"
    w_51.write_bytes(wav.make_wav(src_51, 48000, 6, extensible=True))
    cover = ctx.tmp_dir / "cover.png"
    cover.write_bytes(images.make_png_32x32())

    cases = [
        ("vbr", [str(c_enc), "--vbr", "--bitrate", "96", "--title", "CRefVBR", "--picture", str(cover), str(w_st)], True),
        ("cbr", [str(c_enc), "--hard-cbr", "--bitrate", "64", str(w_st)], True),
        ("s51", [str(c_enc), "--bitrate", "256", str(w_51)], False),
    ]
    for tag, base_cmd, run_cmp in cases:
        opus_p = ctx.tmp_dir / f"{tag}.opus"
        ctx.assert_rc(ctx.run([*base_cmd, str(opus_p)]), 0, f"C opusenc {tag}")
        ctx.assert_rc(ctx.run([r_info, str(opus_p)]), 0, f"Rust opusinfo on C {tag}")

        r_raw = ctx.tmp_dir / f"{tag}_rust.raw"
        c_raw = ctx.tmp_dir / f"{tag}_c.raw"
        r_rng = ctx.tmp_dir / f"{tag}_rust.rng"
        c_rng = ctx.tmp_dir / f"{tag}_c.rng"

        ctx.assert_rc(ctx.run([r_dec, "--no-dither", "--save-range", str(r_rng), str(opus_p), str(r_raw)]), 0)
        ctx.assert_rc(ctx.run([c_dec, "--no-dither", "--save-range", str(c_rng), str(opus_p), str(c_raw)]), 0)
        ctx.require_file(c_rng, label="T3-17 c_rng")
        ctx.require_file(r_rng, label="T3-17 r_rng")
        compare_save_range_or_fail(ctx, c_rng.read_text("utf-8"), r_rng.read_text("utf-8"))
        if run_cmp:
            run_opus_compare(ctx, c_raw, r_raw, stereo=True, rate=48000, min_q=0.0)


@register_test(
    "T3-18",
    tier=3,
    features=("F01", "F23", "F24"),
    description="Rust opusenc -> C ref opusinfo + C opusdec vs Rust opusdec (VBR/CBR/5.1/Ambix/Tags)",
)
def test_t3_18_rust_enc_to_c_info_dec(ctx: TestContext) -> None:
    r_enc = ctx.require_bin("opusenc")
    r_dec = ctx.require_bin("opusdec")
    c_info = ctx.require_bin("opusinfo", from_c_ref=True)
    c_dec = ctx.require_bin("opusdec", from_c_ref=True)

    src_st = pcm.gen_chord(48000, 48000, channels=2, amp=0.5)
    w_st = ctx.tmp_dir / "st.wav"
    w_st.write_bytes(wav.make_wav(src_st, 48000, 2))
    src_51, _ = pcm.gen_surround_5_1(48000, 24000, amp=0.4)
    w_51 = ctx.tmp_dir / "s51.wav"
    w_51.write_bytes(wav.make_wav(src_51, 48000, 6, extensible=True))
    src_foa = pcm.gen_ambix(1, False, 48000, 24000, amp=0.4)
    raw_foa = ctx.tmp_dir / "foa.raw"
    raw_foa.write_bytes(pcm.pack_pcm(src_foa, 16))
    cover = ctx.tmp_dir / "cover.jpg"
    cover.write_bytes(images.make_jpeg(64, 64))

    cases = [
        ("vbr", [str(r_enc), "--vbr", "--bitrate", "96", "--title", "RustEnc", "--picture", str(cover), str(w_st)], True),
        ("cbr", [str(r_enc), "--hard-cbr", "--bitrate", "64", str(w_st)], True),
        ("s51", [str(r_enc), "--bitrate", "256", str(w_51)], False),
        ("foa", [str(r_enc), "--raw", "--raw-bits", "16", "--raw-rate", "48000", "--raw-chan", "4", "--channels", "ambix", str(raw_foa)], False),
    ]
    for tag, base_cmd, run_cmp in cases:
        opus_p = ctx.tmp_dir / f"{tag}.opus"
        ctx.assert_rc(ctx.run([*base_cmd, str(opus_p)]), 0, f"Rust opusenc {tag}")
        ctx.assert_rc(ctx.run([c_info, str(opus_p)]), 0, f"C opusinfo rejected Rust-encoded {tag}")

        r_raw = ctx.tmp_dir / f"{tag}_rust.raw"
        c_raw = ctx.tmp_dir / f"{tag}_c.raw"
        r_rng = ctx.tmp_dir / f"{tag}_rust.rng"
        c_rng = ctx.tmp_dir / f"{tag}_c.rng"

        ctx.assert_rc(ctx.run([r_dec, "--no-dither", "--save-range", str(r_rng), str(opus_p), str(r_raw)]), 0)
        ctx.assert_rc(ctx.run([c_dec, "--no-dither", "--save-range", str(c_rng), str(opus_p), str(c_raw)]), 0)
        ctx.require_file(r_rng, label="T3-18 r_rng")
        ctx.require_file(c_rng, label="T3-18 c_rng")
        compare_save_range_or_fail(ctx, r_rng.read_text("utf-8"), c_rng.read_text("utf-8"))
        if run_cmp:
            run_opus_compare(ctx, c_raw, r_raw, stereo=True, rate=48000, min_q=0.0)


@register_test(
    "T3-19",
    tier=3,
    features=("F01", "F26"),
    description="Bidirectional Rust opusrtp <-> C ref opusrtp UDP transmit & PCAP extract interop",
)
def test_t3_19_rust_c_opusrtp_interop(ctx: TestContext) -> None:
    r_enc = ctx.require_bin("opusenc")
    r_info = ctx.require_bin("opusinfo")
    r_rtp = ctx.require_bin("opusrtp")
    c_rtp = ctx.require_bin("opusrtp", from_c_ref=True)

    in_wav = ctx.tmp_dir / "short.wav"
    in_opus = ctx.tmp_dir / "short.opus"
    in_wav.write_bytes(wav.make_wav(pcm.gen_sine(48000, 9600, channels=2), 48000, 2))
    ctx.assert_rc(ctx.run([r_enc, "--bitrate", "64", "--framesize", "20", str(in_wav), str(in_opus)]), 0)
    expected_pkts = len(_extract_audio_packets(ctx, in_opus))

    for label, tx_bin, rx_bin in (("rust_tx_c_rx", r_rtp, c_rtp), ("c_tx_rust_rx", c_rtp, r_rtp)):
        with rtp_pcap.UdpCaptureServer(host="127.0.0.1", port=0) as srv:
            port = srv.port
            ctx.assert_rc(ctx.run([tx_bin, "-d", "127.0.0.1", "-p", str(port), "-t", "120", str(in_opus)]), 0, f"{label} tx")
            dgrams = srv.wait_for_packets(expected_pkts, timeout=3.0)
        ctx.assert_eq(len(dgrams), expected_pkts, f"{label} captured packet count")

        pcap_p = ctx.tmp_dir / f"{label}.pcap"
        ext_p = ctx.tmp_dir / f"{label}.opus"
        frames = [
            rtp_pcap.wrap_eth(rtp_pcap.wrap_ipv4(rtp_pcap.wrap_udp(d, src_port=40001, dst_port=port)))
            for d in dgrams
        ]
        pcap_p.write_bytes(rtp_pcap.build_pcap(frames, linktype=rtp_pcap.DLT_EN10MB))
        ctx.assert_rc(
            ctx.run([rx_bin, "--extract", str(pcap_p), "-p", str(port), "-t", "120", "-o", str(ext_p)]),
            0,
            f"{label} extract",
        )
        ctx.assert_rc(ctx.run([r_info, str(ext_p)]), 0, f"{label} opusinfo")
        ctx.assert_eq(len(_extract_audio_packets(ctx, ext_p)), expected_pkts, f"{label} extracted count")


_C_XCODEC_DRIVER = r"""
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "opus.h"

static void write_u32(FILE *f, uint32_t v) {
    unsigned char b[4] = {
        (unsigned char)((v >> 24) & 0xff), (unsigned char)((v >> 16) & 0xff),
        (unsigned char)((v >> 8) & 0xff),  (unsigned char)(v & 0xff)
    };
    fwrite(b, 1, 4, f);
}
static int read_u32(FILE *f, uint32_t *out) {
    unsigned char b[4];
    if (fread(b, 1, 4, f) != 4) return 0;
    *out = ((uint32_t)b[0] << 24) | ((uint32_t)b[1] << 16) | ((uint32_t)b[2] << 8) | b[3];
    return 1;
}

int main(int argc, char **argv) {
    if (argc < 5) return 2;
    const char *mode = argv[1];
    int channels = atoi(argv[2]);
    const char *bit_path = argv[3];
    const char *pcm_path = argv[4];
    const int rate = 48000;
    const int frame = 960;
    const int nframes = 40;
    int err = 0;

    if (strcmp(mode, "enc") == 0) {
        int bitrate = (argc >= 6) ? atoi(argv[5]) : 64000;
        int app = (bitrate <= 20000) ? OPUS_APPLICATION_VOIP : OPUS_APPLICATION_AUDIO;
        OpusEncoder *enc = opus_encoder_create(rate, channels, app, &err);
        if (!enc || err != OPUS_OK) return 10;
        opus_encoder_ctl(enc, OPUS_SET_BITRATE(bitrate));
        FILE *fb = fopen(bit_path, "wb");
        FILE *fp = fopen(pcm_path, "wb");
        if (!fb || !fp) return 11;
        opus_int16 pcm[960 * 2];
        unsigned char pkt[4000];
        for (int f = 0; f < nframes; f++) {
            for (int i = 0; i < frame; i++) {
                double t = (double)(f * frame + i) / (double)rate;
                opus_int16 s0 = (opus_int16)(16000.0 * sin(2.0 * 3.141592653589793 * 440.0 * t));
                opus_int16 s1 = (opus_int16)(14000.0 * sin(2.0 * 3.141592653589793 * 660.0 * t));
                if (channels == 1) pcm[i] = s0;
                else { pcm[2 * i] = s0; pcm[2 * i + 1] = s1; }
            }
            opus_int32 nb = opus_encode(enc, pcm, frame, pkt, sizeof(pkt));
            if (nb <= 0) return 12;
            opus_uint32 rng = 0;
            opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE(&rng));
            write_u32(fb, (uint32_t)nb);
            write_u32(fb, (uint32_t)rng);
            fwrite(pkt, 1, (size_t)nb, fb);
            fwrite(pcm, sizeof(opus_int16), (size_t)(frame * channels), fp);
        }
        fclose(fb); fclose(fp);
        opus_encoder_destroy(enc);
        return 0;
    } else if (strcmp(mode, "dec") == 0) {
        OpusDecoder *dec = opus_decoder_create(rate, channels, &err);
        if (!dec || err != OPUS_OK) return 20;
        FILE *fb = fopen(bit_path, "rb");
        FILE *fp = fopen(pcm_path, "wb");
        if (!fb || !fp) return 21;
        unsigned char pkt[4000];
        opus_int16 out[960 * 2];
        uint32_t nb = 0, enc_rng = 0;
        int idx = 0;
        while (read_u32(fb, &nb) && read_u32(fb, &enc_rng)) {
            if (nb > sizeof(pkt) || fread(pkt, 1, nb, fb) != nb) return 22;
            int ns = opus_decode(dec, pkt, (opus_int32)nb, out, frame, 0);
            if (ns != frame) { fprintf(stderr, "frame %d ns=%d\n", idx, ns); return 23; }
            opus_uint32 dec_rng = 0;
            opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&dec_rng));
            if ((uint32_t)dec_rng != enc_rng) {
                fprintf(stderr, "range mismatch frame %d: enc=%u dec=%u\n", idx, enc_rng, (unsigned)dec_rng);
                return 24;
            }
            fwrite(out, sizeof(opus_int16), (size_t)(ns * channels), fp);
            idx++;
        }
        fclose(fb); fclose(fp);
        opus_decoder_destroy(dec);
        return (idx == nframes) ? 0 : 25;
    }
    return 3;
}
"""


@register_test(
    "T3-20",
    tier=3,
    features=("F01", "F17"),
    description="C ABI libopus_rs <-> C ref libopus bidirectional SILK/Hybrid/CELT encode/decode parity",
)
def test_t3_20_c_abi_vs_c_ref_libopus(ctx: TestContext) -> None:
    # Test mono SILK (16k), stereo Hybrid (32k), stereo CELT (96k) in both directions
    for tag, ch, br in (("mono_silk", 1, 16000), ("stereo_hyb", 2, 32000), ("stereo_celt", 2, 96000)):
        r_bit = ctx.tmp_dir / f"{tag}_r.bit"
        r_src = ctx.tmp_dir / f"{tag}_r_src.pcm"
        c_dec_pcm = ctx.tmp_dir / f"{tag}_c_dec.pcm"
        r_self_pcm = ctx.tmp_dir / f"{tag}_r_self.pcm"

        # Rust libopus_rs encodes -> C libopus & Rust libopus_rs decode
        ctx.assert_rc(
            compile_and_run_c_driver(
                ctx, _C_XCODEC_DRIVER, driver_name=f"r_enc_{tag}", use_c_ref_lib=False,
                run_args=("enc", str(ch), str(r_bit), str(r_src), str(br)),
            ),
            0,
            f"libopus_rs encode {tag}",
        )
        ctx.assert_rc(
            compile_and_run_c_driver(
                ctx, _C_XCODEC_DRIVER, driver_name=f"c_dec_{tag}", use_c_ref_lib=True,
                run_args=("dec", str(ch), str(r_bit), str(c_dec_pcm)),
            ),
            0,
            f"C libopus decode of libopus_rs {tag} (final_range bit-exact check)",
        )
        ctx.assert_rc(
            compile_and_run_c_driver(
                ctx, _C_XCODEC_DRIVER, driver_name=f"r_self_{tag}", use_c_ref_lib=False,
                run_args=("dec", str(ch), str(r_bit), str(r_self_pcm)),
            ),
            0,
            f"libopus_rs self decode {tag}",
        )
        run_opus_compare(
            ctx, c_dec_pcm, r_self_pcm, stereo=(ch == 2), rate=48000, min_q=0.0, ref_is_mono=(ch == 1)
        )

        # C libopus encodes -> Rust libopus_rs & C libopus decode
        c_bit = ctx.tmp_dir / f"{tag}_c.bit"
        c_src = ctx.tmp_dir / f"{tag}_c_src.pcm"
        r_dec_pcm = ctx.tmp_dir / f"{tag}_r_dec.pcm"
        c_self_pcm = ctx.tmp_dir / f"{tag}_c_self.pcm"
        ctx.assert_rc(
            compile_and_run_c_driver(
                ctx, _C_XCODEC_DRIVER, driver_name=f"c_enc_{tag}", use_c_ref_lib=True,
                run_args=("enc", str(ch), str(c_bit), str(c_src), str(br)),
            ),
            0,
            f"C libopus encode {tag}",
        )
        ctx.assert_rc(
            compile_and_run_c_driver(
                ctx, _C_XCODEC_DRIVER, driver_name=f"r_dec_{tag}", use_c_ref_lib=False,
                run_args=("dec", str(ch), str(c_bit), str(r_dec_pcm)),
            ),
            0,
            f"libopus_rs decode of C libopus {tag} (final_range bit-exact check)",
        )
        ctx.assert_rc(
            compile_and_run_c_driver(
                ctx, _C_XCODEC_DRIVER, driver_name=f"c_self_{tag}", use_c_ref_lib=True,
                run_args=("dec", str(ch), str(c_bit), str(c_self_pcm)),
            ),
            0,
            f"C libopus self decode {tag}",
        )
        run_opus_compare(
            ctx, c_self_pcm, r_dec_pcm, stereo=(ch == 2), rate=48000, min_q=0.0, ref_is_mono=(ch == 1)
        )


@register_test(
    "T3-21",
    tier=3,
    features=("F06", "F07", "F17"),
    description="C ABI repacketizer cat/out_range + pad/unpad + CVE-2013-0899 + OPUS_GET_GAIN(4045) reset",
)
def test_t3_21_c_abi_repacketizer_pad_gain(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, 2, OPUS_APPLICATION_AUDIO, &err);
    OpusDecoder *dec1 = opus_decoder_create(48000, 2, &err);
    OpusDecoder *dec2 = opus_decoder_create(48000, 2, &err);
    OpusRepacketizer *rp = opus_repacketizer_create();
    if (!enc || !dec1 || !dec2 || !rp) return 1;

    /* 1. Verify OPUS_GET_GAIN_REQUEST (4045) persists across OPUS_RESET_STATE */
    if (opus_decoder_ctl(dec1, OPUS_SET_GAIN(512)) != OPUS_OK) return 2;
    if (opus_decoder_ctl(dec1, OPUS_RESET_STATE) != OPUS_OK) return 3;
    opus_int32 gain = 0;
    if (opus_decoder_ctl(dec1, OPUS_GET_GAIN(&gain)) != OPUS_OK || gain != 512) {
        fprintf(stderr, "OPUS_GET_GAIN after reset = %d\n", (int)gain);
        return 4;
    }
    opus_decoder_ctl(dec1, OPUS_SET_GAIN(0));

    /* 2. Encode 2 frames, repacketize into 1 combined packet, pad & unpad */
    opus_int16 pcm[960 * 2];
    unsigned char p1[1000], p2[1000], merged[2500];
    for (int i = 0; i < 960; i++) {
        opus_int16 s = (opus_int16)(12000.0 * sin(2.0 * 3.14159265 * 440.0 * i / 48000.0));
        pcm[2 * i] = s; pcm[2 * i + 1] = s;
    }
    opus_int32 n1 = opus_encode(enc, pcm, 960, p1, sizeof(p1));
    opus_int32 n2 = opus_encode(enc, pcm, 960, p2, sizeof(p2));
    if (n1 <= 0 || n2 <= 0) return 5;

    if (opus_repacketizer_cat(rp, p1, n1) != OPUS_OK) return 6;
    if (opus_repacketizer_cat(rp, p2, n2) != OPUS_OK) return 7;
    if (opus_repacketizer_get_nb_frames(rp) != 2) return 8;
    opus_int32 nm = opus_repacketizer_out_range(rp, 0, 2, merged, sizeof(merged));
    if (nm <= 0) return 9;

    /* Pad to 510 bytes and unpad back */
    if (opus_packet_pad(merged, nm, 510) != OPUS_OK) return 10;
    opus_int32 unp = opus_packet_unpad(merged, 510);
    if (unp <= 0 || unp > 510) return 11;

    /* Parse and decode merged vs separate frames -> identical final_range */
    unsigned char toc = 0;
    const unsigned char *frames[48];
    opus_int16 sizes[48];
    int payload_off = 0;
    if (opus_packet_parse(merged, unp, &toc, frames, sizes, &payload_off) != 2) return 12;

    opus_int16 out1[1920 * 2], out2[1920 * 2];
    if (opus_decode(dec1, p1, n1, out1, 960, 0) != 960) return 13;
    if (opus_decode(dec1, p2, n2, out1 + 960 * 2, 960, 0) != 960) return 14;
    if (opus_decode(dec2, merged, unp, out2, 1920, 0) != 1920) return 15;
    opus_uint32 r1 = 0, r2 = 0;
    opus_decoder_ctl(dec1, OPUS_GET_FINAL_RANGE(&r1));
    opus_decoder_ctl(dec2, OPUS_GET_FINAL_RANGE(&r2));
    if (r1 != r2) { fprintf(stderr, "merged range mismatch %u vs %u\n", (unsigned)r1, (unsigned)r2); return 16; }

    /* 3. CVE-2013-0899 oversized padding must return OPUS_INVALID_PACKET (-4) */
    unsigned char bomb[400];
    bomb[0] = (31 << 3) | 3;  /* code 3 */
    bomb[1] = 0x41;           /* 1 frame + padding flag */
    memset(bomb + 2, 255, 350);
    bomb[352] = 0;
    int parse_rc = opus_packet_parse(bomb, 353, &toc, frames, sizes, &payload_off);
    if (parse_rc != OPUS_INVALID_PACKET) {
        fprintf(stderr, "CVE-2013-0899 returned %d instead of -4\n", parse_rc);
        return 17;
    }

    opus_repacketizer_destroy(rp);
    opus_decoder_destroy(dec2);
    opus_decoder_destroy(dec1);
    opus_encoder_destroy(enc);
    return 0;
}
"""
    res = compile_and_run_c_driver(ctx, c_src, driver_name="t3_21_repack_pad")
    ctx.assert_rc(res, 0, "C ABI repacketizer/pad/CVE-2013-0899/gain test failed")


@register_test(
    "T3-22",
    tier=3,
    features=("F17", "F19", "F20"),
    description="C ABI opus_projection_ambisonics_encoder -> Ogg Opus Fam 3 -> opusinfo & opusdec",
)
def test_t3_22_c_abi_projection_to_ogg_opus(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    dump_bin = ctx.tmp_dir / "proj_dump.bin"
    c_src = r"""
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include "opus.h"
#include "opus_projection.h"

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    int streams = 0, coupled = 0, err = 0;
    const int ch = 4;
    OpusProjectionEncoder *enc = opus_projection_ambisonics_encoder_create(
        48000, ch, 3, &streams, &coupled, OPUS_APPLICATION_AUDIO, &err);
    if (!enc || err != OPUS_OK) { fprintf(stderr, "proj create err=%d\n", err); return 3; }

    opus_int32 mat_size = 0, mat_gain = 0;
    if (opus_projection_encoder_ctl(enc, OPUS_PROJECTION_GET_DEMIXING_MATRIX_SIZE(&mat_size)) != OPUS_OK) return 4;
    if (opus_projection_encoder_ctl(enc, OPUS_PROJECTION_GET_DEMIXING_MATRIX_GAIN(&mat_gain)) != OPUS_OK) return 5;
    unsigned char *mat = (unsigned char *)malloc((size_t)mat_size);
    if (!mat) return 6;
    if (opus_projection_encoder_ctl(enc, OPUS_PROJECTION_GET_DEMIXING_MATRIX(mat, mat_size)) != OPUS_OK) return 7;

    FILE *f = fopen(argv[1], "wb");
    if (!f) return 8;
    int32_t hdr[4] = { streams, coupled, mat_gain, mat_size };
    fwrite(hdr, sizeof(int32_t), 4, f);
    fwrite(mat, 1, (size_t)mat_size, f);

    opus_int16 pcm[960 * 4];
    unsigned char pkt[4000];
    for (int fr = 0; fr < 25; fr++) {
        for (int i = 0; i < 960; i++) {
            double t = (double)(fr * 960 + i) / 48000.0;
            double s = 12000.0 * sin(2.0 * 3.141592653589793 * 440.0 * t);
            pcm[4 * i + 0] = (opus_int16)(s * 0.707);
            pcm[4 * i + 1] = (opus_int16)(s * 0.5);
            pcm[4 * i + 2] = (opus_int16)(s * 0.25);
            pcm[4 * i + 3] = (opus_int16)(s * 0.5);
        }
        opus_int32 nb = opus_projection_encode(enc, pcm, 960, pkt, sizeof(pkt));
        if (nb <= 0) return 9;
        uint32_t u = (uint32_t)nb;
        fwrite(&u, sizeof(uint32_t), 1, f);
        fwrite(pkt, 1, (size_t)nb, f);
    }
    fclose(f);
    free(mat);
    opus_projection_encoder_destroy(enc);
    return 0;
}
"""
    ctx.assert_rc(
        compile_and_run_c_driver(ctx, c_src, driver_name="t3_22_proj", run_args=(str(dump_bin),)),
        0,
        "C ABI projection encoder driver failed",
    )

    ctx.require_file(dump_bin, label="T3-22 projection dump")
    blob = dump_bin.read_bytes()
    ctx.assert_ge(len(blob), 16, "T3-22 projection dump header truncated")
    streams_cnt, coupled_cnt, mat_gain, mat_size = struct.unpack_from("<4i", blob, 0)
    off = 16
    mat_raw = blob[off : off + mat_size]
    off += mat_size
    ctx.assert_eq(mat_size % 2, 0, "demixing matrix byte size must be even (Q15 i16 entries)")
    demix_q15 = list(struct.unpack(f"<{mat_size // 2}h", mat_raw))

    packets: list[bytes] = []
    while off < len(blob):
        (plen,) = struct.unpack_from("<I", blob, off)
        off += 4
        packets.append(blob[off : off + plen])
        off += plen
    ctx.assert_eq(len(packets), 25, "expected 25 encoded projection packets")

    head = ogg_opus.build_opus_head(
        channels=4,
        pre_skip=312,
        input_sample_rate=48000,
        output_gain=mat_gain,
        mapping_family=3,
        stream_count=streams_cnt,
        coupled_count=coupled_cnt,
        demix_matrix=demix_q15,
    )
    tags = ogg_opus.build_opus_tags(vendor="opus-rs-e2e-proj")
    opus_file = ctx.tmp_dir / "proj_fam3.opus"
    opus_file.write_bytes(ogg_opus.build_ogg_opus_stream(head, tags, [(p, 960) for p in packets]))

    r_info = ctx.run([opusinfo, str(opus_file)])
    ctx.assert_rc(r_info, 0, "opusinfo rejected C ABI Family 3 Ogg Opus stream")
    ctx.assert_in("Channel Mapping Family: 3", r_info.stdout_text)
    ctx.assert_in("Demixing Matrix", r_info.stdout_text)

    dec_raw = ctx.tmp_dir / "proj_dec.raw"
    ctx.assert_rc(ctx.run([opusdec, str(opus_file), str(dec_raw)]), 0, "opusdec Family 3 failed")
    dec_samples = _unpack_raw_pcm16_or_fail(ctx, dec_raw, label="T3-22 proj_dec.raw")
    ch0 = pcm.deinterleave(dec_samples, 4)[0]
    dom, _ = pcm.dominant_frequency(ch0, 48000, f_min=100.0, f_max=1500.0, step_hz=5.0)
    ctx.assert_close(dom, 440.0, abs_tol=15.0, rel_tol=0.0, msg="decoded Ambix W channel frequency")


# ---------------------------------------------------------------------------
# T3-23 .. T3-30: SIMD Equivalence, QEXT, DNN, Core Parity, Ogg/OpusHead/Seek
# ---------------------------------------------------------------------------


@register_test(
    "T3-23",
    tier=3,
    features=("F11", "F12", "F16", "F28"),
    description="force-scalar vs Option R1 AVX2+FMA build equivalence (bit-exact final_range & opus_compare Q >= 95%)",
)
def test_t3_23_scalar_vs_avx2_fma_equivalence(ctx: TestContext) -> None:
    vec_file = ctx.require_file(ctx.paths.vectors_dir / "testvector01.bit", label="RFC 8251 testvector01.bit")
    scalar_pcm = ctx.tmp_dir / "scalar.pcm"
    avx2_pcm = ctx.tmp_dir / "avx2.pcm"
    scalar_rng = ctx.tmp_dir / "scalar_ranges.txt"
    avx2_rng = ctx.tmp_dir / "avx2_ranges.txt"

    rust_probe_template = r"""
use core::ffi::{c_int, c_uchar};
use opus_rs as _;
use std::fs::{self, File};
use std::io::Write;

#[repr(C)]
pub struct OpusEncoder { _private: [u8; 0] }
#[repr(C)]
pub struct OpusDecoder { _private: [u8; 0] }

const OPUS_OK: c_int = 0;
const OPUS_APPLICATION_AUDIO: c_int = 2049;
const OPUS_GET_FINAL_RANGE_REQUEST: c_int = 4031;
const OPUS_GET_LAST_PACKET_DURATION_REQUEST: c_int = 4039;
const OPUS_SET_IGNORE_EXTENSIONS_REQUEST: c_int = 4058;

extern "C" {
    fn opus_encoder_create(fs: i32, channels: c_int, application: c_int, error: *mut c_int) -> *mut OpusEncoder;
    fn opus_encoder_destroy(st: *mut OpusEncoder);
    fn opus_encode(st: *mut OpusEncoder, pcm: *const i16, frame_size: c_int, data: *mut c_uchar, max_data_bytes: i32) -> i32;
    fn opus_encoder_ctl(st: *mut OpusEncoder, request: c_int, ...) -> c_int;
    fn opus_decoder_create(fs: i32, channels: c_int, error: *mut c_int) -> *mut OpusDecoder;
    fn opus_decoder_destroy(st: *mut OpusDecoder);
    fn opus_decode(st: *mut OpusDecoder, data: *const c_uchar, len: i32, pcm: *mut i16, frame_size: c_int, decode_fec: c_int) -> c_int;
    fn opus_decoder_ctl(st: *mut OpusDecoder, request: c_int, ...) -> c_int;
}

fn main() {
    let bit_path = BIT_PATH_PLACEHOLDER;
    let pcm_out = PCM_OUT_PLACEHOLDER;
    let rng_out = RNG_OUT_PLACEHOLDER;

    let data = fs::read(bit_path).expect("read vec");
    let mut err: c_int = 0;
    let dec = unsafe { opus_decoder_create(48000, 2, &mut err) };
    assert!(err == OPUS_OK && !dec.is_null(), "decoder create failed");
    assert_eq!(unsafe { opus_decoder_ctl(dec, OPUS_SET_IGNORE_EXTENSIONS_REQUEST, 1i32) }, OPUS_OK);

    let mut out_file = File::create(pcm_out).expect("create pcm");
    let mut rng_file = File::create(rng_out).expect("create rng");
    let mut pcm_buf = vec![0i16; 5760 * 2];

    let mut pos = 0usize;
    let mut count = 0usize;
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
            unsafe { opus_decode(dec, core::ptr::null(), 0, pcm_buf.as_mut_ptr(), last_ns, 0) }
        } else {
            unsafe { opus_decode(dec, pkt.as_ptr(), len as i32, pcm_buf.as_mut_ptr(), 5760, 0) }
        };
        assert!(ns > 0, "decode failed at packet {count}: ns={ns}");
        let mut got_rng: u32 = 0;
        assert_eq!(unsafe { opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE_REQUEST, &mut got_rng) }, OPUS_OK);
        if expected_rng != 0 && !lost && !lost_prev {
            assert_eq!(got_rng, expected_rng, "final_range mismatch at packet {count}");
        }
        lost_prev = lost;
        writeln!(rng_file, "{got_rng}").unwrap();
        for &s in &pcm_buf[..(ns as usize) * 2] {
            out_file.write_all(&s.to_le_bytes()).unwrap();
        }
        count += 1;
    }
    assert!(count > 10, "decoded too few packets");
    unsafe { opus_decoder_destroy(dec); }

    // Also run an encode+decode cycle verifying encoder range matches decoder range
    let enc = unsafe { opus_encoder_create(48000, 2, OPUS_APPLICATION_AUDIO, &mut err) };
    assert!(err == OPUS_OK && !enc.is_null(), "enc create failed");
    let enc_dec = unsafe { opus_decoder_create(48000, 2, &mut err) };
    assert!(err == OPUS_OK && !enc_dec.is_null(), "enc_dec create failed");
    let mut in_pcm = vec![0i16; 960 * 2];
    for i in 0..960 {
        let t = (i as f64) / 48000.0;
        let s = (15000.0 * (2.0 * std::f64::consts::PI * 440.0 * t).sin()) as i16;
        in_pcm[2 * i] = s;
        in_pcm[2 * i + 1] = s;
    }
    let mut pkt = vec![0u8; 4000];
    let nb = unsafe { opus_encode(enc, in_pcm.as_ptr(), 960, pkt.as_mut_ptr(), pkt.len() as i32) };
    assert!(nb > 0, "encode failed: {nb}");
    let mut er: u32 = 0;
    assert_eq!(unsafe { opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE_REQUEST, &mut er) }, OPUS_OK);
    let dn = unsafe { opus_decode(enc_dec, pkt.as_ptr(), nb, pcm_buf.as_mut_ptr(), 960, 0) };
    assert_eq!(dn, 960, "enc_dec decode failed: {dn}");
    let mut dr: u32 = 0;
    assert_eq!(unsafe { opus_decoder_ctl(enc_dec, OPUS_GET_FINAL_RANGE_REQUEST, &mut dr) }, OPUS_OK);
    assert_eq!(er, dr, "encode/decode range mismatch");
    unsafe {
        opus_decoder_destroy(enc_dec);
        opus_encoder_destroy(enc);
    }
}
"""
    # Run force-scalar build
    r_sc = run_external_rust_probe(
        ctx,
        rust_probe_template.replace("BIT_PATH_PLACEHOLDER", json.dumps(str(vec_file)))
        .replace("PCM_OUT_PLACEHOLDER", json.dumps(str(scalar_pcm)))
        .replace("RNG_OUT_PLACEHOLDER", json.dumps(str(scalar_rng))),
        features=("c-abi", "force-scalar"),
        probe_name="t3_23_scalar",
        timeout=180.0,
    )
    ctx.assert_rc(r_sc, 0, "force-scalar probe failed")

    # Run Option R1 AVX2+FMA build
    r_avx = run_external_rust_probe(
        ctx,
        rust_probe_template.replace("BIT_PATH_PLACEHOLDER", json.dumps(str(vec_file)))
        .replace("PCM_OUT_PLACEHOLDER", json.dumps(str(avx2_pcm)))
        .replace("RNG_OUT_PLACEHOLDER", json.dumps(str(avx2_rng))),
        features=("c-abi",),
        extra_rustflags="-C target-feature=+avx2,+fma,+bmi2",
        probe_name="t3_23_avx2",
        timeout=180.0,
    )
    ctx.assert_rc(r_avx, 0, "AVX2+FMA probe failed")

    ctx.require_file(scalar_rng, label="T3-23 scalar_ranges.txt")
    ctx.require_file(avx2_rng, label="T3-23 avx2_ranges.txt")
    ctx.assert_eq(
        scalar_rng.read_text("utf-8"),
        avx2_rng.read_text("utf-8"),
        "force-scalar vs AVX2+FMA final_range must be bit-exact identical",
    )
    run_opus_compare(ctx, scalar_pcm, avx2_pcm, stereo=True, rate=48000, min_q=95.0)


@register_test(
    "T3-24",
    tier=3,
    features=("F04", "F07", "F23", "F24"),
    description="QEXT 96 kHz 24-bit ultrasonic (1kHz + 28kHz) + legacy OPUS_SET_IGNORE_EXTENSIONS(1) fallback",
)
def test_t3_24_qext_96khz_and_legacy_ignore_ext(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusdec = ctx.require_bin("opusdec")

    # Part A: CLI --set-ctl-int 4056=1 (OPUS_SET_QEXT_REQUEST) with 96 kHz 24-bit dual-tone WAV
    rate = 96000
    num_frames = 48000  # 0.5 s
    s1 = pcm.gen_sine(rate, num_frames, channels=2, freqs=(1000.0, 1000.0), amp=0.35)
    s2 = pcm.gen_sine(rate, num_frames, channels=2, freqs=(28000.0, 28000.0), amp=0.30)
    dual = [a + b for a, b in zip(s1, s2)]
    in_wav = ctx.tmp_dir / "hd96.wav"
    out_opus = ctx.tmp_dir / "hd96_qext.opus"
    dec_wav = ctx.tmp_dir / "hd96_dec.wav"
    in_wav.write_bytes(wav.make_wav(dual, rate, channels=2, bits=24))

    r_enc = ctx.run([
        opusenc, "--bitrate", "384", "--set-ctl-int", "4056=1", str(in_wav), str(out_opus)
    ])
    ctx.assert_rc(r_enc, 0, "opusenc --set-ctl-int 4056=1 (QEXT) failed")
    ctx.assert_rc(ctx.run([opusdec, "--rate", "48000", str(out_opus), str(dec_wav)]), 0, "opusdec base layer")
    ctx.require_file(dec_wav, label="T3-24 hd96_dec.wav")
    p_base = parse_wav_or_fail(ctx, dec_wav.read_bytes(), label="T3-24 hd96_dec.wav")
    base_dom, _ = pcm.dominant_frequency(pcm.deinterleave(p_base.samples, 2)[0], 48000, f_min=200.0, f_max=4000.0, step_hz=10.0)
    ctx.assert_close(base_dom, 1000.0, abs_tol=20.0, rel_tol=0.0, msg="CLI QEXT base 1 kHz tone")

    # Part B: Direct C ABI 96 kHz QEXT encode -> QEXT 96 kHz decode (recovers 28 kHz) vs legacy ignore-extensions 48 kHz decode
    c_src = r"""
#include <math.h>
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
    OpusDecoder *dec_qext = opus_decoder_create(96000, 1, &err);
    OpusDecoder *dec_leg = opus_decoder_create(48000, 1, &err);
    if (!enc || !dec_qext || !dec_leg) return 1;

    if (opus_encoder_ctl(enc, OPUS_SET_BITRATE(320000)) != OPUS_OK) return 2;
    if (opus_encoder_ctl(enc, OPUS_SET_QEXT(1)) != OPUS_OK) return 3;
    if (opus_decoder_ctl(dec_leg, OPUS_SET_IGNORE_EXTENSIONS(1)) != OPUS_OK) return 4;

    const int nframes = 25;
    float *qext_all = (float *)calloc((size_t)(nframes * 1920), sizeof(float));
    float *leg_all = (float *)calloc((size_t)(nframes * 960), sizeof(float));
    float in_buf[1920];
    unsigned char pkt[4000];
    for (int f = 0; f < nframes; f++) {
        for (int i = 0; i < 1920; i++) {
            double t = (double)(f * 1920 + i) / 96000.0;
            in_buf[i] = (float)(0.35 * sin(2.0 * 3.141592653589793 * 1000.0 * t)
                              + 0.30 * sin(2.0 * 3.141592653589793 * 28000.0 * t));
        }
        opus_int32 nb = opus_encode_float(enc, in_buf, 1920, pkt, sizeof(pkt));
        if (nb <= 0) return 5;
        if (opus_decode_float(dec_qext, pkt, nb, qext_all + f * 1920, 1920, 0) != 1920) return 6;
        if (opus_decode_float(dec_leg, pkt, nb, leg_all + f * 960, 960, 0) != 960) return 7;
    }

    int skip = 5 * 1920;
    int len = (nframes - 5) * 1920;
    double m28 = goertzel(qext_all + skip, len, 96000, 28000.0);
    double m_noise = goertzel(qext_all + skip, len, 96000, 25000.0);
    double m1_leg = goertzel(leg_all + 5 * 960, (nframes - 5) * 960, 48000, 1000.0);
    double mn_leg = goertzel(leg_all + 5 * 960, (nframes - 5) * 960, 48000, 3500.0);

    free(qext_all); free(leg_all);
    opus_decoder_destroy(dec_leg); opus_decoder_destroy(dec_qext); opus_encoder_destroy(enc);

    if (m28 <= m_noise * 5.0 || m28 < 0.02) {
        fprintf(stderr, "QEXT 28kHz tone not recovered: m28=%f noise=%f\n", m28, m_noise);
        return 8;
    }
    if (m1_leg <= mn_leg * 5.0 || m1_leg < 0.05) {
        fprintf(stderr, "Legacy 1kHz base layer not recovered: m1=%f noise=%f\n", m1_leg, mn_leg);
        return 9;
    }
    return 0;
}
"""
    ctx.assert_rc(compile_and_run_c_driver(ctx, c_src, driver_name="t3_24_qext"), 0, "QEXT 96kHz + legacy ignore-ext C ABI check failed")


@register_test(
    "T3-25",
    tier=3,
    features=("F05", "F07"),
    description="DRED / Deep-PLC / OSCE feature integration & SILK(OSCE)->CELT transition reset contract",
)
def test_t3_25_dnn_osce_dred_integration(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include "opus.h"

int main(void) {
    int err = 0;
    OpusEncoder *enc_silk = opus_encoder_create(48000, 1, OPUS_APPLICATION_RESTRICTED_SILK, &err);
    OpusEncoder *enc_celt = opus_encoder_create(48000, 1, OPUS_APPLICATION_RESTRICTED_CELT, &err);
    OpusDecoder *dec = opus_decoder_create(48000, 1, &err);
    if (!enc_silk || !enc_celt || !dec) return 1;

    /* Probe optional DNN CTLs: MUST either succeed (OPUS_OK) or cleanly return OPUS_UNIMPLEMENTED (-5) */
    int rc_dred = opus_encoder_ctl(enc_silk, OPUS_SET_DRED_DURATION(20));
    if (rc_dred != OPUS_OK && rc_dred != OPUS_UNIMPLEMENTED) {
        fprintf(stderr, "Unexpected OPUS_SET_DRED_DURATION rc=%d\n", rc_dred);
        return 2;
    }
    int rc_osce = opus_decoder_ctl(dec, OPUS_SET_OSCE_BWE(1));
    if (rc_osce != OPUS_OK && rc_osce != OPUS_UNIMPLEMENTED) {
        fprintf(stderr, "Unexpected OPUS_SET_OSCE_BWE rc=%d\n", rc_osce);
        return 3;
    }
    opus_decoder_ctl(dec, OPUS_SET_COMPLEXITY(7));
    opus_encoder_ctl(enc_silk, OPUS_SET_BANDWIDTH(OPUS_BANDWIDTH_WIDEBAND));
    opus_encoder_ctl(enc_silk, OPUS_SET_BITRATE(16000));
    opus_encoder_ctl(enc_celt, OPUS_SET_BANDWIDTH(OPUS_BANDWIDTH_FULLBAND));
    opus_encoder_ctl(enc_celt, OPUS_SET_BITRATE(96000));

    /* Feed WB SILK frames followed immediately by FB CELT frames into the SAME OpusDecoder to verify osce_extended_mode reset & zero range desync */
    opus_int16 pcm[960], out[960];
    unsigned char pkt[2000];
    for (int f = 0; f < 30; f++) {
        OpusEncoder *active_enc = (f < 15) ? enc_silk : enc_celt;
        for (int i = 0; i < 960; i++) {
            double t = (double)(f * 960 + i) / 48000.0;
            pcm[i] = (opus_int16)(12000.0 * sin(2.0 * 3.141592653589793 * 300.0 * t));
        }
        opus_int32 nb = opus_encode(active_enc, pcm, 960, pkt, sizeof(pkt));
        if (nb <= 0) return 4;
        int ns = opus_decode(dec, pkt, nb, out, 960, 0);
        if (ns != 960) return 5;
        opus_uint32 er = 0, dr = 0;
        opus_encoder_ctl(active_enc, OPUS_GET_FINAL_RANGE(&er));
        opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&dr));
        if (er != dr) {
            fprintf(stderr, "SILK->CELT transition range desync at frame %d: enc=%u dec=%u\n", f, (unsigned)er, (unsigned)dr);
            return 6;
        }
    }
    /* Exercise PLC loss frame cleanly */
    if (opus_decode(dec, NULL, 0, out, 960, 0) != 960) return 7;

    opus_decoder_destroy(dec);
    opus_encoder_destroy(enc_celt);
    opus_encoder_destroy(enc_silk);
    return 0;
}
"""
    ctx.assert_rc(compile_and_run_c_driver(ctx, c_src, driver_name="t3_25_dnn_osce"), 0, "DNN/OSCE/DRED integration failed")


@register_test(
    "T3-26",
    tier=3,
    features=("F08", "F09", "F10"),
    description="Range coder + CWRS + SILK core final_range invariance across all 10 (Fs, ch) decoder configs",
)
def test_t3_26_range_cwrs_silk_10_configs(ctx: TestContext) -> None:
    c_src = r"""
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include "opus.h"

int main(void) {
    const int rates[5] = {8000, 12000, 16000, 24000, 48000};
    /* Public applications for SILK, Hybrid (VOIP FB @ 36 kbps), and CELT */
    const int apps[3] = {
        OPUS_APPLICATION_RESTRICTED_SILK,
        OPUS_APPLICATION_VOIP,
        OPUS_APPLICATION_RESTRICTED_CELT
    };
    const int bws[3] = {
        OPUS_BANDWIDTH_WIDEBAND,
        OPUS_BANDWIDTH_FULLBAND,
        OPUS_BANDWIDTH_FULLBAND
    };
    const int bitrates[3] = {16000, 36000, 96000};
    int err = 0;

    for (int m = 0; m < 3; m++) {
        OpusEncoder *enc = opus_encoder_create(48000, 2, apps[m], &err);
        if (!enc || err != OPUS_OK) return 1;
        opus_encoder_ctl(enc, OPUS_SET_BANDWIDTH(bws[m]));
        opus_encoder_ctl(enc, OPUS_SET_BITRATE(bitrates[m]));

        unsigned char pkts[12][1000];
        opus_int32 lens[12];
        opus_uint32 enc_rngs[12];
        opus_int16 pcm[960 * 2];
        for (int f = 0; f < 12; f++) {
            for (int i = 0; i < 960; i++) {
                double t = (double)(f * 960 + i) / 48000.0;
                pcm[2 * i] = (opus_int16)(14000.0 * sin(2.0 * 3.14159265 * 440.0 * t));
                pcm[2 * i + 1] = (opus_int16)(14000.0 * cos(2.0 * 3.14159265 * 660.0 * t));
            }
            lens[f] = opus_encode(enc, pcm, 960, pkts[f], sizeof(pkts[f]));
            if (lens[f] <= 0) return 2;
            opus_encoder_ctl(enc, OPUS_GET_FINAL_RANGE(&enc_rngs[f]));
        }
        opus_encoder_destroy(enc);

        for (int r = 0; r < 5; r++) {
            for (int ch = 1; ch <= 2; ch++) {
                OpusDecoder *dec = opus_decoder_create(rates[r], ch, &err);
                if (!dec || err != OPUS_OK) return 3;
                int fsize = rates[r] / 50;
                opus_int16 out[960 * 2];
                for (int f = 0; f < 12; f++) {
                    int ns = opus_decode(dec, pkts[f], lens[f], out, fsize, 0);
                    if (ns != fsize) return 4;
                    opus_uint32 dr = 0;
                    opus_decoder_ctl(dec, OPUS_GET_FINAL_RANGE(&dr));
                    if (dr != enc_rngs[f]) {
                        fprintf(stderr, "mode=%d Fs=%d ch=%d f=%d range enc=%u dec=%u\n",
                                m, rates[r], ch, f, (unsigned)enc_rngs[f], (unsigned)dr);
                        return 5;
                    }
                }
                opus_decoder_destroy(dec);
            }
        }
    }
    return 0;
}
"""
    ctx.assert_rc(compile_and_run_c_driver(ctx, c_src, driver_name="t3_26_10cfg"), 0, "10-config final_range invariance failed")


@register_test(
    "T3-27",
    tier=3,
    features=("F06", "F08", "F18"),
    description="Ogg lacing exact 255B & 510B padded multi-frame Opus packets -> opusinfo & opusdec",
)
def test_t3_27_ogg_lacing_255_510_opus_packets(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    p255 = ogg_opus.make_exact_len_opus_packet(255, stereo=True, config=31)
    p510 = ogg_opus.make_exact_len_opus_packet(510, stereo=True, config=31)
    p100 = ogg_opus.make_exact_len_opus_packet(100, stereo=True, config=31)
    ctx.assert_eq(len(p255), 255)
    ctx.assert_eq(len(p510), 510)

    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags = ogg_opus.build_opus_tags(vendor="lacing-test")
    stream_bytes = ogg_opus.build_ogg_opus_stream(
        head, tags, [(p, 960) for p in (p255, p510, p100, p255, p510)], packets_per_page=5
    )

    pages, skipped = ogg.parse_ogg_pages(stream_bytes, strict_crc=True)
    ctx.assert_eq(skipped, 0)
    audio_page = pages[2]
    # Verify exact lacing table: [255, 0, 255, 255, 0, 100, 255, 0, 255, 255, 0]
    ctx.assert_eq(
        list(audio_page.segments),
        [255, 0, 255, 255, 0, 100, 255, 0, 255, 255, 0],
        "Ogg lacing table must emit trailing 0 after 255 and [255, 255]",
    )

    out_opus = ctx.tmp_dir / "lacing_255_510.opus"
    dec_wav = ctx.tmp_dir / "dec.wav"
    out_opus.write_bytes(stream_bytes)

    r_info = ctx.run([opusinfo, str(out_opus)])
    ctx.assert_rc(r_info, 0, "opusinfo failed on exact 255/510B laced Opus stream")
    ctx.assert_rc(ctx.run([opusdec, str(out_opus), str(dec_wav)]), 0, "opusdec failed on 255/510B laced stream")
    ctx.require_file(dec_wav, label="T3-27 dec.wav")
    parsed = parse_wav_or_fail(ctx, dec_wav.read_bytes(), label="T3-27 dec.wav")
    ctx.assert_gt(parsed.num_frames, 0)


@register_test(
    "T3-28",
    tier=3,
    features=("F19", "F20", "F24"),
    description="OpusHead version extensibility: v2 + trailing bytes accepted vs v1 + trailing bytes rejected",
)
def test_t3_28_opus_head_v2_vs_v1_trailing_bytes(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    in_wav = ctx.tmp_dir / "src.wav"
    src_opus = ctx.tmp_dir / "src.opus"
    in_wav.write_bytes(wav.make_wav(pcm.gen_sine(48000, 14400, channels=2), 48000, 2))
    ctx.assert_rc(ctx.run([opusenc, "--bitrate", "64", str(in_wav), str(src_opus)]), 0)
    pkts = _extract_audio_packets(ctx, src_opus)
    tags = ogg_opus.build_opus_tags(vendor="ver-ext")

    head_v2 = ogg_opus.build_opus_head(channels=2, version=2, pre_skip=312, trailing_bytes=b"\xDE\xAD\xBE\xEF")
    head_v1_bad = ogg_opus.build_opus_head(channels=2, version=1, pre_skip=312, trailing_bytes=b"\xDE\xAD\xBE\xEF")

    opus_v2 = ctx.tmp_dir / "v2.opus"
    opus_v1_bad = ctx.tmp_dir / "v1_bad.opus"
    pkt_tuples = [(p, 960) for p in pkts]
    opus_v2.write_bytes(ogg_opus.build_ogg_opus_stream(head_v2, tags, pkt_tuples))
    opus_v1_bad.write_bytes(ogg_opus.build_ogg_opus_stream(head_v1_bad, tags, pkt_tuples))

    dec_v2 = ctx.tmp_dir / "v2.wav"
    r_dec_v2 = ctx.run([opusdec, str(opus_v2), str(dec_v2)])
    ctx.assert_rc(r_dec_v2, 0, "OpusHead version=2 with trailing bytes must be accepted")
    ctx.require_file(dec_v2, label="T3-28 v2.wav")
    parsed_v2 = parse_wav_or_fail(ctx, dec_v2.read_bytes(), label="T3-28 v2.wav")
    ctx.assert_gt(parsed_v2.num_frames, 0)

    r_info_v2 = ctx.run([opusinfo, str(opus_v2)])
    ctx.assert_ge(r_info_v2.returncode, 0, "opusinfo must not crash on v2 header")
    ctx.assert_in("v2", r_info_v2.stdout_text.lower())

    dec_v1 = ctx.tmp_dir / "v1.wav"
    r_dec_v1 = ctx.run([opusdec, str(opus_v1_bad), str(dec_v1)])
    ctx.assert_rc_nonzero(r_dec_v1, "OpusHead version=1 with trailing bytes MUST be rejected (OP_EBADHEADER)")


@register_test(
    "T3-29",
    tier=3,
    features=("F19", "F20", "F24"),
    description="Silent channel index 255 in 3-ch Family 1 multistream -> exact zero on silent channel",
)
def test_t3_29_silent_channel_255(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    in_wav = ctx.tmp_dir / "st.wav"
    st_opus = ctx.tmp_dir / "st.opus"
    in_wav.write_bytes(wav.make_wav(pcm.gen_sine(48000, 24000, channels=2, freqs=(440.0, 880.0)), 48000, 2))
    ctx.assert_rc(ctx.run([opusenc, "--bitrate", "96", str(in_wav), str(st_opus)]), 0)
    pkts = _extract_audio_packets(ctx, st_opus)

    # 3-ch Family 1: stream_count=1, coupled_count=1, Vorbis order [FL=0, FC=255 (silent), FR=1]
    # Per WAV_PERMUTE_MATRIX[3] = [0, 2, 1], WAV slots are: ch0=FL(0), ch1=FR(1), ch2=FC(255 -> exact silence!)
    head = ogg_opus.build_opus_head(
        channels=3,
        pre_skip=312,
        input_sample_rate=48000,
        mapping_family=1,
        stream_count=1,
        coupled_count=1,
        channel_mapping=(0, 255, 1),
    )
    tags = ogg_opus.build_opus_tags(vendor="silent-ch-255")
    ch3_opus = ctx.tmp_dir / "ch3_silent.opus"
    ch3_opus.write_bytes(ogg_opus.build_ogg_opus_stream(head, tags, [(p, 960) for p in pkts]))

    ctx.assert_rc(ctx.run([opusinfo, str(ch3_opus)]), 0, "opusinfo failed on Family 1 silent channel 255")

    dec_wav = ctx.tmp_dir / "ch3_dec.wav"
    ctx.assert_rc(ctx.run([opusdec, "--no-dither", str(ch3_opus), str(dec_wav)]), 0, "opusdec ch3 silent 255")
    ctx.require_file(dec_wav, label="T3-29 ch3_dec.wav")
    parsed = parse_wav_or_fail(ctx, dec_wav.read_bytes(), label="T3-29 ch3_dec.wav")
    ctx.assert_eq(parsed.channels, 3)
    ch_lists = pcm.deinterleave(parsed.samples, 3)
    # WAV ch2 is FC (Vorbis index 1 mapped to 255) -> exact silence
    ctx.assert_eq(pcm.peak_abs(ch_lists[2]), 0.0, "channel mapped to 255 (WAV FC ch2) must be exact 0")
    ctx.assert_gt(pcm.rms(ch_lists[0]), 0.1, "WAV FL ch0 must be active")
    ctx.assert_gt(pcm.rms(ch_lists[1]), 0.1, "WAV FR ch1 must be active")


@register_test(
    "T3-30",
    tier=3,
    features=("F20", "F24"),
    description="ogg-opus 80 ms (3840-sample) pre-roll bisection seek matches sequential decode across links",
)
def test_t3_30_bisection_seek_preroll_accuracy(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")

    rate = 48000
    w1 = ctx.tmp_dir / "l1.wav"
    w2 = ctx.tmp_dir / "l2.wav"
    o1 = ctx.tmp_dir / "l1.opus"
    o2 = ctx.tmp_dir / "l2.opus"
    chain = ctx.tmp_dir / "seek_chain.opus"
    w1.write_bytes(wav.make_wav(pcm.gen_chord(rate, rate * 2, channels=2, amp=0.5), rate, 2))
    w2.write_bytes(wav.make_wav(pcm.gen_sine(rate, rate * 2, channels=2, freqs=(500.0, 750.0), amp=0.5), rate, 2))
    ctx.assert_rc(ctx.run([opusenc, "--serial", "701", "--bitrate", "96", str(w1), str(o1)]), 0)
    ctx.assert_rc(ctx.run([opusenc, "--serial", "702", "--bitrate", "96", str(w2), str(o2)]), 0)
    ctx.require_file(o1, label="T3-30 l1.opus")
    ctx.require_file(o2, label="T3-30 l2.opus")
    chain.write_bytes(o1.read_bytes() + o2.read_bytes())

    rust_probe = f"""
use std::fs::File;
use ogg_opus::OggOpusFile;

fn main() {{
    let path = {json.dumps(str(chain))};
    // 1. Sequential decode of entire 4s chained stream
    let mut seq = OggOpusFile::open_reader(File::open(path).unwrap()).expect("open seq");
    let mut all_pcm: Vec<f32> = Vec::new();
    let mut buf = vec![0.0f32; 5760 * 2];
    loop {{
        let n = seq.read_float(&mut buf).expect("read_float");
        if n == 0 {{ break; }}
        all_pcm.extend_from_slice(&buf[..n * 2]);
    }}
    let total_frames = all_pcm.len() / 2;
    assert!(total_frames >= 48000 * 3, "unexpected short decode: {{total_frames}}");

    // 2. Seek into mid-link-1 (0.75s = 36000) and mid-link-2 (2.75s = 132000)
    for &target in &[36000i64, 132000i64] {{
        let mut seeker = OggOpusFile::open_reader(File::open(path).unwrap()).expect("open seek");
        seeker.pcm_seek(target).expect("pcm_seek");
        let mut got: Vec<f32> = Vec::new();
        while got.len() < 960 * 2 {{
            let n = seeker.read_float(&mut buf).expect("read after seek");
            assert!(n > 0, "unexpected EOF after seek to {{target}}");
            got.extend_from_slice(&buf[..n * 2]);
        }}
        got.truncate(960 * 2);
        let start = (target as usize) * 2;
        let expected = &all_pcm[start..start + 960 * 2];
        let mut dot = 0.0f64;
        let mut n1 = 0.0f64;
        let mut n2 = 0.0f64;
        let mut sq_err = 0.0f64;
        for (a, b) in expected.iter().zip(got.iter()) {{
            let fa = *a as f64;
            let fb = *b as f64;
            dot += fa * fb;
            n1 += fa * fa;
            n2 += fb * fb;
            sq_err += (fa - fb) * (fa - fb);
        }}
        let corr = dot / (n1.sqrt() * n2.sqrt());
        let rms_diff = (sq_err / (expected.len() as f64)).sqrt();
        assert!(corr > 0.99, "seek @{{target}} corr={{corr}} <= 0.99");
        assert!(rms_diff < 1e-2, "seek @{{target}} rms_diff={{rms_diff}} >= 1e-2");
    }}
}}
"""
    res = run_external_rust_probe(
        ctx,
        rust_probe,
        deps={"ogg_opus": {"package": "ogg-opus"}},
        probe_name="t3_30_seek",
        timeout=180.0,
    )
    ctx.assert_rc(res, 0, "ogg-opus 80ms pre-roll bisection seek probe failed")


# ---------------------------------------------------------------------------
# T3-31 .. T3-34: Option R1 Combined Gates & Pipe-Filename End-to-End
# ---------------------------------------------------------------------------


@register_test(
    "T3-31",
    tier=3,
    features=("F11", "F12", "F16", "F27"),
    description="Option R1 combined gate: Verus --compile + objdump -d (0 panic_bounds_check, FMA) + MXCSR=0x1f80",
)
def test_t3_31_verus_objdump_mxcsr_gate(ctx: TestContext) -> None:
    verus_bin = ctx.require_tool("verus")
    objdump_bin = ctx.require_tool("objdump")

    verus_dir = ctx.paths.proofs_dir / "verus"
    verus_targets = sorted(verus_dir.glob("*.rs")) if verus_dir.is_dir() else []
    ctx.assert_ge(len(verus_targets), 1, f"No Verus proof files found under {verus_dir}")

    # 1. Run Verus verification on proof targets
    for target in verus_targets:
        r_v = ctx.run([verus_bin, str(target)], cwd=ctx.paths.repo_root, timeout=180.0)
        ctx.assert_rc(r_v, 0, f"verus failed on {target}")
        ctx.assert_in("0 errors", r_v.combined_text, f"verus output missing '0 errors' for {target}")

    # 2. Disassemble compiled release artifact and check Option R1 contracts
    artifact = _find_rust_release_artifact(ctx)
    r_obj = ctx.run([objdump_bin, "-d", "-C", str(artifact)], timeout=120.0)
    ctx.assert_rc(r_obj, 0, f"objdump -d failed on {artifact}")
    stats = analyze_objdump_disasm(r_obj.stdout_text, symbol_filter=r"verified_fp|simd_f32|simd_i32|opus_verified")
    ctx.assert_gt(
        len(stats["matched_symbols"]),
        0,
        f"objdump -d found 0 verified/SIMD symbols in {artifact}",
    )
    ctx.assert_eq(
        stats["panic_bounds_checks"],
        0,
        f"Hot verified loops must have 0 panic_bounds_check: {stats['panic_bounds_lines'][:5]}",
    )
    ctx.assert_eq(stats["x87_ops"], 0, "x87 80-bit instructions are forbidden under Option R1")
    ctx.assert_gt(stats["fma_ops"] + stats["fma_ss_ops"], 0, "Expected explicit FMA instructions in AVX2+FMA build")

    # 3. Runtime MXCSR=0x1f80 & explicit FMA witness (C99 compiled with -ffp-contract=off -mfpmath=sse)
    mxcsr_c = r"""
#include <float.h>
#include <immintrin.h>
#include <math.h>
#include <stdio.h>
#include "opus.h"

int main(void) {
    unsigned int mxcsr = _mm_getcsr();
    /* Bits 15 (FTZ)=0, 6 (DAZ)=0, 14:13 (RC)=00 (RNE), 12:7 (masks)=111111 => (mxcsr & 0xFFC0) == 0x1F80 */
    if ((mxcsr & 0xFFC0u) != 0x1F80u) {
        fprintf(stderr, "Unexpected MXCSR=0x%08x (masked=0x%04x, expected 0x1F80)\n", mxcsr, mxcsr & 0xFFC0u);
        return 1;
    }
    int err = 0;
    OpusEncoder *enc = opus_encoder_create(48000, 1, OPUS_APPLICATION_AUDIO, &err);
    if (!enc || err != OPUS_OK) return 2;
    opus_encoder_destroy(enc);
    unsigned int mxcsr_after = _mm_getcsr();
    if ((mxcsr_after & 0xFFC0u) != 0x1F80u) {
        fprintf(stderr, "libopus_rs mutated MXCSR to 0x%08x\n", mxcsr_after);
        return 3;
    }
    return 0;
}
"""
    ctx.assert_rc(
        compile_and_run_c_driver(
            ctx,
            mxcsr_c,
            driver_name="t3_31_mxcsr",
            extra_cflags=("-ffp-contract=off", "-mfpmath=sse", "-msse2"),
        ),
        0,
        "MXCSR=0x1f80 runtime numerical contract witness failed",
    )


@register_test(
    "T3-32",
    tier=3,
    features=("F13", "F14", "F15", "F27"),
    description="Option R1 Tier-2 combined gate: Gappa + Lean 4 lake build + #print axioms + Rust<->Lean hex table sync",
    slow_lean=True,
)
def test_t3_32_gappa_lean_axioms_hex_sync(ctx: TestContext) -> None:
    gappa_bin = ctx.require_tool("gappa")
    lake_bin = ctx.require_tool("lake")

    # 1. Run Standalone Gappa on all proofs/gappa/*.g
    gappa_dir = ctx.paths.proofs_dir / "gappa"
    gappa_files = sorted(gappa_dir.glob("*.g")) if gappa_dir.is_dir() else []
    ctx.assert_ge(len(gappa_files), 1, f"No Gappa proof scripts found in {gappa_dir}")
    for gf in gappa_files:
        r_g = ctx.run([gappa_bin, str(gf)], timeout=60.0)
        ctx.assert_rc(r_g, 0, f"Gappa failed on {gf}")

    # 2. Build Lean 4 project & verify zero sorry + standard 3 axioms only
    lean_dir = ctx.paths.proofs_dir / "lean"
    ctx.require_file(lean_dir / "lakefile.lean", label="proofs/lean/lakefile.lean")
    lean_files = sorted(lean_dir.rglob("*.lean"))
    lean_src_files = [p for p in lean_files if ".lake" not in p.parts]
    ctx.assert_ge(len(lean_src_files), 1, f"No .lean source files in {lean_dir}")

    sorry_hits = scan_forbidden_patterns(
        lean_src_files, [r"\bsorry\b", r"\badmit\b"], extensions=(".lean",), ignore_comments=True
    )
    ctx.assert_eq(len(sorry_hits), 0, f"Forbidden sorry/admit in Lean proofs: {sorry_hits[:5]}")

    r_lake = ctx.run([lake_bin, "build"], cwd=lean_dir, timeout=600.0)
    ctx.assert_rc(r_lake, 0, "lake build failed in proofs/lean")

    ci_t2 = ctx.require_file(ctx.paths.scripts_dir / "ci_tier2.sh", label="scripts/ci_tier2.sh")
    r_t2 = ctx.run(["bash", str(ci_t2)], cwd=ctx.paths.repo_root, timeout=600.0)
    ctx.assert_rc(r_t2, 0, "scripts/ci_tier2.sh failed")
    assert_lean_axioms_clean(r_t2.combined_text, allowed_axioms=STANDARD_LEAN_AXIOMS, min_theorems=1)

    # 3. Verify Rust f32::from_bits(0x...) <-> Lean toBits32 hex constant table synchronization
    rust_hex: set[int] = set()
    for rs_file in sorted((ctx.paths.rust_dir / "src").rglob("*.rs")):
        rust_hex.update(extract_rust_hex_constants(rs_file.read_text("utf-8", errors="replace")))
    lean_hex: set[int] = set()
    for lf in lean_src_files:
        lean_hex.update(extract_lean_hex_constants(lf.read_text("utf-8", errors="replace")))

    ctx.assert_ge(len(rust_hex), 8, f"Expected >= 8 f32::from_bits hex constants in rust/src, found {len(rust_hex)}")
    ctx.assert_ge(len(lean_hex), 8, f"Expected >= 8 hex constants in proofs/lean, found {len(lean_hex)}")
    overlap = rust_hex & lean_hex
    ctx.assert_ge(
        len(overlap),
        8,
        f"Rust<->Lean hex constant overlap too small ({len(overlap)}); rust={len(rust_hex)}, lean={len(lean_hex)}",
    )


@register_test(
    "T3-33",
    tier=3,
    features=("F02", "F11", "F12", "F17", "F27"),
    description="#![no_std] opus-rs build + scripts/audit_option_r1.sh + unsafe/external_body isolation audit",
)
def test_t3_33_nostd_and_isolation_audit(ctx: TestContext) -> None:
    cargo_bin = ctx.require_tool("cargo")
    audit_sh = ctx.require_file(ctx.paths.scripts_dir / "audit_option_r1.sh", label="scripts/audit_option_r1.sh")
    ctx.require_file(ctx.paths.rust_dir / "Cargo.toml", label="rust/Cargo.toml")

    # 1. Verify opus-rs compiles with --no-default-features (#![no_std] + alloc)
    r_nostd = ctx.run(
        [
            cargo_bin, "check", "--offline", "-p", "opus-rs", "--no-default-features",
            "--target-dir", str(ctx.paths.cargo_target_dir),
        ],
        cwd=ctx.paths.repo_root,
        timeout=180.0,
    )
    ctx.assert_rc(r_nostd, 0, "cargo check -p opus-rs --no-default-features (#![no_std]) failed")

    # 2. Run scripts/audit_option_r1.sh
    r_audit = ctx.run(["bash", str(audit_sh)], cwd=ctx.paths.repo_root, timeout=120.0)
    ctx.assert_rc(r_audit, 0, "scripts/audit_option_r1.sh failed")

    # 3. Independent opaque-box source scan for unsafe / admit / assume / sorry isolation
    rust_src = ctx.paths.rust_dir / "src"
    crates_dir = ctx.paths.crates_dir
    ctx.assert_true(rust_src.is_dir(), f"Missing {rust_src}")
    ctx.assert_true(crates_dir.is_dir(), f"Missing {crates_dir}")

    cheat_hits = scan_forbidden_patterns(
        [rust_src, crates_dir],
        [r"\badmit\s*\(", r"\bassume\s*\("],
        extensions=(".rs",),
        ignore_comments=True,
    )
    ctx.assert_eq(len(cheat_hits), 0, f"Forbidden admit()/assume() found: {cheat_hits[:5]}")

    unsafe_hits = scan_forbidden_patterns(
        [rust_src, crates_dir],
        [r"\bunsafe\b"],
        allow_files=frozenset({"simd_i32.rs", "simd_f32.rs", "ffi.rs"}),
        extensions=(".rs",),
        ignore_comments=True,
    )
    # Exclude #![deny(unsafe_code)] and #![forbid(unsafe_code)] attribute lines
    real_unsafe = [
        h for h in unsafe_hits if "unsafe_code" not in h[2]
    ]
    ctx.assert_eq(
        len(real_unsafe),
        0,
        f"unsafe found outside simd_i32.rs/simd_f32.rs/ffi.rs: {real_unsafe[:5]}",
    )

    for crate_name in ("ogg-core", "ogg-opus", "opus-rtp", "opus-dsp-util", "opus-tools"):
        lib_rs = crates_dir / crate_name / "src" / "lib.rs"
        main_rs = crates_dir / crate_name / "src" / "main.rs"
        entry = lib_rs if lib_rs.is_file() else main_rs
        ctx.require_file(entry, label=f"crates/{crate_name} entry file")
        ctx.assert_in(
            "forbid(unsafe_code)",
            entry.read_text("utf-8"),
            f"crates/{crate_name} must declare #![forbid(unsafe_code)]",
        )


@register_test(
    "T3-34",
    tier=3,
    features=("F23", "F24", "F25"),
    description="--picture filename containing '|' on disk + pipe metadata -> opusinfo -> opusdec",
)
def test_t3_34_picture_pipe_filename_pipeline(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    pic_path = ctx.tmp_dir / "a|b.png"
    pic_bytes = images.make_png_64x64(color_type=2)
    pic_path.write_bytes(pic_bytes)

    in_wav = ctx.tmp_dir / "in.wav"
    out_opus = ctx.tmp_dir / "pipe_pic.opus"
    dec_wav = ctx.tmp_dir / "dec.wav"
    in_wav.write_bytes(wav.make_wav(pcm.gen_sine(48000, 14400, channels=2, base_freq=500.0), 48000, 2))

    r_enc = ctx.run(
        [
            opusenc, "--bitrate", "96",
            "--picture", "a|b.png",
            "--title", "Pipe|Test",
            str(in_wav), str(out_opus),
        ],
        cwd=ctx.tmp_dir,
    )
    ctx.assert_rc(r_enc, 0, "opusenc failed with existing file 'a|b.png' (fopen must precede '|' parsing)")

    ctx.require_file(out_opus, label="T3-34 pipe_pic.opus")
    streams = parse_ogg_opus_or_fail(ctx, out_opus.read_bytes(), label="T3-34 pipe_pic.opus")
    pics = streams[0].tags.pictures()
    ctx.assert_eq(len(pics), 1, "expected 1 embedded picture")
    ctx.assert_eq(pics[0].pic_type, 3, "plain filename picture defaults to type 3")
    ctx.assert_eq(pics[0].img_data, pic_bytes)
    ctx.assert_in("Pipe|Test", streams[0].tags.get_comments("TITLE"))

    r_info = ctx.run([opusinfo, str(out_opus)])
    ctx.assert_rc(r_info, 0, "opusinfo failed on pipe-filename picture stream")
    ctx.assert_in("Pipe|Test", r_info.stdout_text)

    r_dec = ctx.run([opusdec, str(out_opus), str(dec_wav)])
    ctx.assert_rc(r_dec, 0, "opusdec failed on pipe-filename picture stream")
    ctx.assert_in("Pipe|Test", r_dec.combined_text)
    ctx.require_file(dec_wav, label="T3-34 dec.wav")
    parsed = parse_wav_or_fail(ctx, dec_wav.read_bytes(), label="T3-34 dec.wav")
    ctx.assert_eq(parsed.num_frames, 14400)
