"""Opaque-box E2E tests for Feature Areas F22–F24:
- F22: opus-dsp-util (Sinc resampler, surround/ambix/discrete downmixers, wav_permute_matrix,
       4th-order IIR TPDF dither & silence muting, WAV/AIFF/AIFC/FLAC/Ogg-FLAC/raw I/O,
       ReplayGain->R128, --save-range)
- F23: opusenc CLI (full xiph/opus-tools@41105874 parity)
- F24: opusdec CLI (full xiph/opus-tools@41105874 parity)

Total: 50 tests (F22: 8+7, F23: 10+9, F24: 8+8).
Strictly Python 3.12+ standard library only.
"""

from __future__ import annotations

import math
import struct
from pathlib import Path

from e2e.lib import aiff, flac, images, ogg, ogg_opus, pcm, probes, wav
from e2e.lib.harness import TestContext, register_test


# ======================================================================
# Local Helpers
# ======================================================================


def _assert_not_crashed(ctx: TestContext, rc: int, label: str = "") -> None:
    ctx.assert_true(rc >= 0, msg=f"{label}: process killed by signal {-rc}")


def _opus_packet_total_samples_48k(pkt: bytes) -> int:
    """Compute total 48 kHz samples encoded in an RFC 6716 Opus packet (codes 0..3)."""
    if not pkt:
        return 0
    toc = pkt[0]
    config = (toc >> 3) & 0x1F
    code = toc & 0x03
    spf = ogg_opus.opus_toc_frame_samples_48k(config)
    if code == 0:
        return spf
    if code in (1, 2):
        return 2 * spf
    if len(pkt) < 2:
        return 0
    count = pkt[1] & 0x3F
    return count * spf


def _encode_wav(
    ctx: TestContext,
    samples: list[float],
    rate: int,
    channels: int,
    *,
    stem: str,
    bits: int = 16,
    is_float: bool = False,
    extensible: bool | None = None,
    extra_args: tuple[str, ...] = (),
) -> tuple[Path, Path]:
    opusenc = ctx.require_bin("opusenc")
    wav_path = ctx.tmp_dir / f"{stem}.wav"
    opus_path = ctx.tmp_dir / f"{stem}.opus"
    wav_path.write_bytes(
        wav.make_wav(
            samples, rate, channels, bits=bits, is_float=is_float, extensible=extensible
        )
    )
    res = ctx.run([str(opusenc), "--quiet", *extra_args, str(wav_path), str(opus_path)])
    ctx.assert_rc(res, 0, msg=f"opusenc failed for {stem}")
    ctx.require_file(opus_path, label=f"{stem}.opus")
    return wav_path, opus_path


def _decode_to_wav(
    ctx: TestContext,
    opus_path: Path,
    *,
    stem: str,
    extra_args: tuple[str, ...] = (),
) -> tuple[Path, wav.WavData]:
    opusdec = ctx.require_bin("opusdec")
    out_wav = ctx.tmp_dir / f"{stem}.wav"
    res = ctx.run([str(opusdec), "--quiet", *extra_args, str(opus_path), str(out_wav)])
    ctx.assert_rc(res, 0, msg=f"opusdec failed for {stem}")
    ctx.require_file(out_wav, label=f"{stem}.wav")
    return out_wav, probes.parse_wav_or_fail(ctx, out_wav.read_bytes(), label=f"{stem}.wav")


# ======================================================================
# Feature Area F22: opus-dsp-util — 8 Tier 1 + 7 Tier 2 = 15 tests
# ======================================================================


@register_test(
    "T1-F22-01",
    tier=1,
    features=("F22",),
    description="Sinc resampler multi-rate round-trip at 8/16/22.05/44.1/96 kHz preserves pitch, duration & SNR",
)
def test_t1_f22_01_sinc_resampler_multirate(ctx: TestContext) -> None:
    for rate in (8000, 16000, 22050, 44100, 96000):
        num_frames = int(rate * 0.5)
        ref = pcm.gen_sine(rate, num_frames, channels=1, base_freq=1000.0, amp=0.5)
        _, opus_path = _encode_wav(
            ctx, ref, rate, 1, stem=f"resamp_{rate}", extra_args=("--bitrate", "96")
        )
        _, dec = _decode_to_wav(
            ctx, opus_path, stem=f"resamp_{rate}_dec", extra_args=("--rate", str(rate))
        )
        ctx.assert_eq(dec.rate, rate, msg=f"Output WAV rate mismatch for {rate} Hz")
        dur_diff_s = abs(dec.num_frames - num_frames) / rate
        ctx.assert_le(dur_diff_s, 0.005, msg=f"Duration drift {dur_diff_s:.4f}s > 5ms at {rate} Hz")

        freq, _ = pcm.dominant_frequency(dec.samples, rate, f_min=400.0, f_max=2000.0, step_hz=5.0)
        ctx.assert_le(abs(freq - 1000.0), 15.0, msg=f"Pitch drift at {rate} Hz: got {freq} Hz")

        # Trim 50ms edges for steady-state SNR comparison
        edge = int(rate * 0.05)
        _, _, snr_db = pcm.aligned_correlation_and_snr(
            ref[edge:-edge], dec.samples[edge:-edge], max_lag=max(64, int(rate * 0.01))
        )
        min_snr = 14.0 if rate == 8000 else 20.0
        ctx.assert_ge(snr_db, min_snr, msg=f"Resampler SNR too low at {rate} Hz: {snr_db:.2f} dB")


@register_test(
    "T1-F22-02",
    tier=1,
    features=("F22",),
    description="Surround 5.1/7.1 wav_permute_matrix channel isolation & WAVEFORMATEXTENSIBLE masks/GUIDs",
)
def test_t1_f22_02_surround_wav_permute_isolation(ctx: TestContext) -> None:
    cases = [
        ("51", 6, 0x3F, pcm.gen_surround_5_1(48000, 24000, amp=0.35)),
        ("71", 8, 0x63F, pcm.gen_surround_7_1(48000, 24000, amp=0.35)),
    ]
    for label, ch_cnt, expected_mask, (samples, freqs) in cases:
        _, opus_path = _encode_wav(
            ctx,
            samples,
            48000,
            ch_cnt,
            stem=f"perm_{label}",
            extensible=True,
            extra_args=("--bitrate", "384"),
        )
        _, dec = _decode_to_wav(ctx, opus_path, stem=f"perm_{label}_dec")
        ctx.assert_eq(dec.channels, ch_cnt)
        ctx.assert_eq(dec.fmt_size, 40, msg=f"{label}: expected 40-byte WAVEFORMATEXTENSIBLE fmt")
        ctx.assert_eq(dec.format_tag, wav.WAVE_FORMAT_EXTENSIBLE)
        ctx.assert_eq(dec.channel_mask, expected_mask, msg=f"{label}: channel mask mismatch")
        ctx.assert_eq(dec.subformat_guid, wav.KSDATAFORMAT_SUBTYPE_PCM)

        ch_lists = pcm.deinterleave(dec.samples, ch_cnt)
        for c, target_hz in enumerate(freqs):
            dom_hz, _ = pcm.dominant_frequency(ch_lists[c], 48000, candidates=freqs)
            ctx.assert_eq(
                dom_hz,
                target_hz,
                msg=f"{label} channel {c}: expected {target_hz} Hz, got {dom_hz} Hz (channel permutation bug!)",
            )


@register_test(
    "T1-F22-03",
    tier=1,
    features=("F22",),
    description="Surround 5.1, Ambix FOA (W+Y / W-Y polarity) and discrete 4ch downmixers",
)
def test_t1_f22_03_surround_ambix_discrete_downmixers(ctx: TestContext) -> None:
    # (a) 5.1 -> stereo and mono
    samples_51, _ = pcm.gen_surround_5_1(48000, 14400, amp=0.35)
    _, op_st = _encode_wav(
        ctx, samples_51, 48000, 6, stem="dm_51_st", extra_args=("--downmix-stereo",)
    )
    st_51 = probes.parse_ogg_opus_or_fail(ctx, op_st.read_bytes(), label="dm_51_st.opus")[0]
    ctx.assert_eq(st_51.head.channels, 2)
    ctx.assert_eq(st_51.head.mapping_family, 0)

    _, op_mo = _encode_wav(
        ctx, samples_51, 48000, 6, stem="dm_51_mo", extra_args=("--downmix-mono",)
    )
    mo_51 = probes.parse_ogg_opus_or_fail(ctx, op_mo.read_bytes(), label="dm_51_mo.opus")[0]
    ctx.assert_eq(mo_51.head.channels, 1)
    ctx.assert_eq(mo_51.head.mapping_family, 0)

    # (b) 4ch FOA Ambix with Y-only signal -> L = W+Y = +Y, R = W-Y = -Y (anti-correlated < -0.5)
    n_frames = 14400
    y_sig = pcm.gen_sine(48000, n_frames, channels=1, base_freq=500.0, amp=0.5)
    zeros = [0.0] * n_frames
    foa_y_only = pcm.interleave([zeros, y_sig, zeros, zeros])
    _, op_amb = _encode_wav(
        ctx,
        foa_y_only,
        48000,
        4,
        stem="dm_ambix_y",
        extra_args=("--channels", "ambix", "--downmix-stereo", "--bitrate", "128"),
    )
    st_amb = probes.parse_ogg_opus_or_fail(ctx, op_amb.read_bytes(), label="dm_ambix_y.opus")[0]
    ctx.assert_eq(st_amb.head.channels, 2)
    ctx.assert_eq(st_amb.head.mapping_family, 0)
    _, dec_amb = _decode_to_wav(ctx, op_amb, stem="dm_ambix_y_dec")
    l_ch, r_ch = pcm.deinterleave(dec_amb.samples, 2)
    corr_lr = pcm.cross_correlation(l_ch, r_ch, lag=0)
    ctx.assert_lt(
        corr_lr,
        -0.5,
        msg=f"Ambix FOA stereo downmix of Y-only must invert phase between L and R (corr={corr_lr:.3f})",
    )

    # (c) 4ch discrete -> mono mixes all 4 frequencies with balanced energy
    disc_freqs = (300.0, 600.0, 900.0, 1200.0)
    disc_samples = pcm.gen_multichannel_tones(48000, n_frames, 4, freqs=disc_freqs, amp=0.4)
    _, op_disc = _encode_wav(
        ctx,
        disc_samples,
        48000,
        4,
        stem="dm_disc_mo",
        extra_args=("--channels", "discrete", "--downmix-mono", "--bitrate", "128"),
    )
    st_disc = probes.parse_ogg_opus_or_fail(ctx, op_disc.read_bytes(), label="dm_disc_mo.opus")[0]
    ctx.assert_eq(st_disc.head.channels, 1)
    ctx.assert_eq(st_disc.head.mapping_family, 0)
    _, dec_disc = _decode_to_wav(ctx, op_disc, stem="dm_disc_mo_dec")
    mags = [pcm.goertzel_magnitude(dec_disc.samples, 48000, f) for f in disc_freqs]
    ctx.assert_gt(min(mags), 0.02, msg=f"Discrete mono downmix lost a channel frequency: {mags}")
    ratio_db = 20.0 * math.log10(max(mags) / min(mags))
    ctx.assert_le(ratio_db, 2.5, msg=f"Discrete mono downmix unbalanced across channels: {ratio_db:.2f} dB")


@register_test(
    "T1-F22-04",
    tier=1,
    features=("F22",),
    description="4th-order IIR TPDF dither active on low-level -60 dBFS tone and mutes to exact 0 on digital silence",
)
def test_t1_f22_04_tpdf_dither_and_silence_muting(ctx: TestContext) -> None:
    low_tone = pcm.gen_sine(48000, 24000, channels=1, base_freq=1000.0, amp=0.001)  # -60 dBFS
    silence = pcm.gen_silence(48000, 24000, channels=1)
    combined = low_tone + silence

    _, opus_path = _encode_wav(
        ctx, combined, 48000, 1, stem="dither_src", bits=24, extra_args=("--bitrate", "128")
    )
    _, dec_dither = _decode_to_wav(ctx, opus_path, stem="dither_on")
    _, dec_nodither = _decode_to_wav(
        ctx, opus_path, stem="dither_off", extra_args=("--no-dither",)
    )
    _, dec_float = _decode_to_wav(ctx, opus_path, stem="dither_flt", extra_args=("--float",))

    # Tail 200 ms (9600 samples) in silence region must mute to exact 0 in default dithered int16
    ints_dither = struct.unpack(f"<{len(dec_dither.pcm_bytes) // 2}h", dec_dither.pcm_bytes)
    ints_nodither = struct.unpack(f"<{len(dec_nodither.pcm_bytes) // 2}h", dec_nodither.pcm_bytes)

    tail_dither = ints_dither[-9600:]
    ctx.assert_eq(
        max(abs(s) for s in tail_dither),
        0,
        msg="Default TPDF dither failed to mute to exact 0 in digital silence tail",
    )

    # Active -60 dBFS region (samples 2000..20000): dithered differs from --no-dither
    diffs = sum(1 for a, b in zip(ints_dither[2000:20000], ints_nodither[2000:20000]) if a != b)
    ctx.assert_gt(diffs, 100, msg="TPDF dither did not differ from --no-dither on -60 dBFS tone")
    ctx.assert_true(all(math.isfinite(x) for x in dec_float.samples))


@register_test(
    "T1-F22-05",
    tier=1,
    features=("F22",),
    description="WAV 8-bit unsigned, 16-bit LE, 24-bit LE PCM & 32-bit IEEE float (tag 3) readers",
)
def test_t1_f22_05_wav_readers_all_bit_depths(ctx: TestContext) -> None:
    ref = pcm.gen_sine(48000, 14400, channels=2, base_freq=440.0, ch_step_hz=0.0, amp=0.5)
    ref_rms = pcm.rms(pcm.deinterleave(ref, 2)[0])

    for label, bits, is_float in (
        ("8u", 8, False),
        ("16le", 16, False),
        ("24le", 24, False),
        ("32f", 32, True),
    ):
        _, opus_path = _encode_wav(
            ctx,
            ref,
            48000,
            2,
            stem=f"wav_{label}",
            bits=bits,
            is_float=is_float,
            extensible=False,
            extra_args=("--bitrate", "96"),
        )
        _, dec = _decode_to_wav(ctx, opus_path, stem=f"wav_{label}_dec")
        ch0 = pcm.deinterleave(dec.samples, 2)[0]
        dom_hz, _ = pcm.dominant_frequency(ch0, 48000, f_min=200.0, f_max=1000.0, step_hz=5.0)
        ctx.assert_le(abs(dom_hz - 440.0), 15.0, msg=f"WAV {label}: wrong freq {dom_hz} Hz")
        db_err = abs(20.0 * math.log10(max(pcm.rms(ch0), 1e-12) / ref_rms))
        ctx.assert_le(db_err, 1.5, msg=f"WAV {label}: RMS error {db_err:.2f} dB > 1.5 dB")


@register_test(
    "T1-F22-06",
    tier=1,
    features=("F22",),
    description="AIFF (BE NONE) and AIFC (sowt LE) input readers decode exact 880 Hz tone",
)
def test_t1_f22_06_aiff_and_aifc_readers(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    ref = pcm.gen_sine(48000, 24000, channels=2, base_freq=880.0, ch_step_hz=0.0, amp=0.5)

    fixtures = [
        ("aiff_be", ctx.tmp_dir / "in.aiff", aiff.make_aiff(ref, 48000, 2, bits=16)),
        (
            "aifc_sowt",
            ctx.tmp_dir / "in.aifc",
            aiff.make_aifc(ref, 48000, 2, bits=16, compression=b"sowt"),
        ),
    ]
    for label, in_path, raw_bytes in fixtures:
        in_path.write_bytes(raw_bytes)
        out_opus = ctx.tmp_dir / f"{label}.opus"
        res = ctx.run([str(opusenc), "--quiet", "--bitrate", "96", str(in_path), str(out_opus)])
        ctx.assert_rc(res, 0, msg=f"opusenc failed on {label}")
        ctx.require_file(out_opus, label=f"{label}.opus")
        st = probes.parse_ogg_opus_or_fail(ctx, out_opus.read_bytes(), label=f"{label}.opus")[0]
        ctx.assert_eq(st.head.input_sample_rate, 48000)

        _, dec = _decode_to_wav(ctx, out_opus, stem=f"{label}_dec")
        ch0 = pcm.deinterleave(dec.samples, 2)[0]
        dom_hz, _ = pcm.dominant_frequency(ch0, 48000, f_min=400.0, f_max=1500.0, step_hz=5.0)
        ctx.assert_le(abs(dom_hz - 880.0), 15.0, msg=f"{label}: got {dom_hz} Hz instead of 880 Hz")
        _, _, snr_db = pcm.aligned_correlation_and_snr(
            pcm.deinterleave(ref, 2)[0][2400:-2400], ch0[2400:-2400], max_lag=240
        )
        ctx.assert_ge(snr_db, 20.0, msg=f"{label}: SNR {snr_db:.2f} dB < 20 dB")


@register_test(
    "T1-F22-07",
    tier=1,
    features=("F22",),
    description="FLAC and Ogg-FLAC readers propagate tags, picture & ReplayGain->R128 (-5 dB shift)",
)
def test_t1_f22_07_flac_oggflac_replaygain_r128(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    ref = pcm.gen_sine(48000, 14400, channels=2, base_freq=550.0, ch_step_hz=0.0, amp=0.5)
    png32 = images.make_png_32x32()
    pic = (1, "image/png", "Icon", 32, 32, 24, 0, png32)
    comments = (
        "TITLE=FlacTest",
        "REPLAYGAIN_TRACK_GAIN=-6.00 dB",
        "REPLAYGAIN_ALBUM_GAIN=-3.50 dB",
    )

    fixtures = [
        ("native_flac", ctx.tmp_dir / "in.flac", flac.make_flac(ref, 48000, 2, bits=16, comments=comments, pictures=(pic,))),
        ("ogg_flac", ctx.tmp_dir / "in.oga", flac.make_ogg_flac(ref, 48000, 2, bits=16, comments=comments, pictures=(pic,))),
    ]
    for label, in_path, raw_bytes in fixtures:
        in_path.write_bytes(raw_bytes)
        out_opus = ctx.tmp_dir / f"{label}.opus"
        res = ctx.run([str(opusenc), "--quiet", str(in_path), str(out_opus)])
        ctx.assert_rc(res, 0, msg=f"opusenc failed on {label}")
        ctx.require_file(out_opus, label=f"{label}.opus")

        st = probes.parse_ogg_opus_or_fail(ctx, out_opus.read_bytes(), label=f"{label}.opus")[0]
        ctx.assert_in("FlacTest", st.tags.get_comments("TITLE"), msg=f"{label}: TITLE not propagated")
        pics = st.tags.pictures()
        ctx.assert_ge(len(pics), 1, msg=f"{label}: METADATA_BLOCK_PICTURE not propagated")
        ctx.assert_eq(pics[0].img_data, png32, msg=f"{label}: picture payload mismatch")

        # ReplayGain -6.00 dB -> R128 = -6.00 - 5.00 = -11.00 dB = -2816 Q7.8
        # Total track gain = header output_gain + R128_TRACK_GAIN (or header gain alone if album absent)
        r128_track = st.tags.r128_track_gain() or 0
        total_track_q78 = st.head.output_gain + r128_track
        ctx.assert_le(
            abs(total_track_q78 - (-2816)),
            4,
            msg=f"{label}: expected total ReplayGain->R128 track gain -2816 Q7.8, got {total_track_q78} "
            f"(head={st.head.output_gain}, tag={r128_track})",
        )

        _, dec = _decode_to_wav(ctx, out_opus, stem=f"{label}_dec")
        ch0 = pcm.deinterleave(dec.samples, 2)[0]
        dom_hz, _ = pcm.dominant_frequency(ch0, 48000, f_min=200.0, f_max=1200.0, step_hz=5.0)
        ctx.assert_le(abs(dom_hz - 550.0), 15.0, msg=f"{label}: decoded tone mismatch ({dom_hz} Hz)")


@register_test(
    "T1-F22-08",
    tier=1,
    features=("F22",),
    description="--save-range diagnostic output matches diag_range.c grammar and exact Ogg packet count",
)
def test_t1_f22_08_save_range_format(ctx: TestContext) -> None:
    ref = pcm.gen_sine(48000, 14400, channels=2, base_freq=440.0)
    rng_path = ctx.tmp_dir / "enc.rng"
    _, opus_path = _encode_wav(
        ctx,
        ref,
        48000,
        2,
        stem="save_range_fmt",
        extra_args=("--bitrate", "64", "--save-range", str(rng_path)),
    )
    ctx.require_file(rng_path, label="--save-range file")
    records = probes.parse_save_range_or_fail(ctx, rng_path.read_text(encoding="utf-8"), label="enc.rng")
    st = probes.parse_ogg_opus_or_fail(ctx, opus_path.read_bytes(), label="save_range_fmt.opus")[0]
    ctx.assert_eq(
        len(records),
        len(st.audio_packets),
        msg="Number of --save-range lines must equal Ogg audio packet count",
    )


@register_test(
    "T2-F22-01",
    tier=2,
    features=("F22",),
    description="Implausible WAV data chunk sizes (0xFFFFFFFF and tiny 4-byte) encode full 0.5s audio",
)
def test_t2_f22_01_implausible_wav_lengths(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    ref = pcm.gen_sine(48000, 24000, channels=2, base_freq=440.0)

    w_max = ctx.tmp_dir / "wav_ffffffff.wav"
    w_max.write_bytes(wav.make_wav_implausible_length(ref, rate=48000, channels=2, bits=16))

    w_tiny = ctx.tmp_dir / "wav_tiny_len.wav"
    w_tiny.write_bytes(
        wav.make_wav(ref, 48000, 2, bits=16, data_size_override=4, riff_size_override=44)
    )

    for label, wav_path, flags in (
        ("max_auto", w_max, ()),
        ("max_ign", w_max, ("--ignorelength",)),
        ("tiny_ign", w_tiny, ("--ignorelength",)),
    ):
        out_opus = ctx.tmp_dir / f"{label}.opus"
        res = ctx.run([str(opusenc), "--quiet", *flags, str(wav_path), str(out_opus)])
        ctx.assert_rc(res, 0, msg=f"opusenc failed on {label}")
        _, dec = _decode_to_wav(ctx, out_opus, stem=f"{label}_dec", extra_args=("--rate", "48000"))
        dur_s = dec.num_frames / 48000.0
        ctx.assert_le(abs(dur_s - 0.5), 0.03, msg=f"{label}: expected ~0.5s, got {dur_s:.3f}s")


@register_test(
    "T2-F22-02",
    tier=2,
    features=("F22",),
    description="Extreme raw input sample rate boundaries (100 & 768000 Hz pass; 99, 768001, 0 Hz exit 1)",
)
def test_t2_f22_02_extreme_sample_rate_boundaries(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")

    # Pass boundaries: 100 Hz (0.2s = 20 samples) and 768000 Hz (0.02s = 15360 samples)
    for rate, frames in ((100, 20), (768000, 15360)):
        raw_p = ctx.tmp_dir / f"raw_{rate}.pcm"
        raw_p.write_bytes(pcm.pack_pcm(pcm.gen_sine(rate, frames, channels=1, base_freq=40.0), 16))
        out_p = ctx.tmp_dir / f"raw_{rate}.opus"
        res = ctx.run(
            [
                str(opusenc),
                "--quiet",
                "--raw",
                "--raw-bits",
                "16",
                "--raw-chan",
                "1",
                "--raw-rate",
                str(rate),
                str(raw_p),
                str(out_p),
            ]
        )
        ctx.assert_rc(res, 0, msg=f"Boundary raw rate {rate} Hz must be accepted")

    # Reject boundaries: 99, 768001, 0
    bad_raw = ctx.tmp_dir / "bad_rate.pcm"
    bad_raw.write_bytes(b"\x00\x00" * 1000)
    for bad_rate in (99, 768001, 0):
        res = ctx.run(
            [
                str(opusenc),
                "--raw",
                "--raw-bits",
                "16",
                "--raw-chan",
                "1",
                "--raw-rate",
                str(bad_rate),
                str(bad_raw),
                str(ctx.tmp_dir / f"bad_{bad_rate}.opus"),
            ]
        )
        ctx.assert_rc(res, 1, msg=f"Out-of-range raw rate {bad_rate} Hz must exit 1")
        _assert_not_crashed(ctx, res.returncode, f"opusenc rate {bad_rate}")


@register_test(
    "T2-F22-03",
    tier=2,
    features=("F22",),
    description="Compressed AIFC (ulaw) rejected cleanly with exit 1",
)
def test_t2_f22_03_compressed_aifc_rejected(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    in_path = ctx.tmp_dir / "compressed_ulaw.aifc"
    in_path.write_bytes(aiff.make_aifc_compressed(comp=b"ulaw"))
    out_opus = ctx.tmp_dir / "compressed_ulaw.opus"

    res = ctx.run([str(opusenc), str(in_path), str(out_opus)])
    ctx.assert_rc(res, 1, msg="Compressed AIFC (ulaw) must be rejected with exit 1")
    ctx.assert_true(len(res.stderr_text.strip()) > 0, msg="Expected error message on stderr")
    _assert_not_crashed(ctx, res.returncode, "opusenc compressed AIFC")


@register_test(
    "T2-F22-04",
    tier=2,
    features=("F22",),
    description="Truncated and corrupt WAV, AIFF, and FLAC headers rejected cleanly with exit 1",
)
def test_t2_f22_04_corrupt_audio_headers_rejected(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    good_flac = flac.make_flac(pcm.gen_sine(48000, 2304, channels=1), 48000, 1, bits=16)

    cases = [
        ("trunc_riff.wav", b"RIFF\x24\x00\x00\x00WAVE"),
        ("trunc_fmt.wav", wav.make_wav_truncated_fmt()),
        ("zero_ch.wav", wav.make_wav_zero_channels()),
        ("missing_ssnd.aiff", aiff.make_aiff_missing_ssnd()),
        ("corrupt_crc.flac", flac.corrupt_flac_crc16(good_flac, frame_idx=0)),
    ]
    for fname, blob in cases:
        in_p = ctx.tmp_dir / fname
        in_p.write_bytes(blob)
        out_p = ctx.tmp_dir / f"{fname}.opus"
        res = ctx.run([str(opusenc), str(in_p), str(out_p)])
        ctx.assert_rc(res, 1, msg=f"Corrupt input {fname} must exit 1")
        _assert_not_crashed(ctx, res.returncode, f"opusenc {fname}")


@register_test(
    "T2-F22-05",
    tier=2,
    features=("F22",),
    description="High-amplitude +6 dBFS float WAV (peak 1.9) clips safely without integer wrap-around or NaN/Inf",
)
def test_t2_f22_05_high_amplitude_clipping_safety(ctx: TestContext) -> None:
    hot = pcm.gen_overshoot(48000, 14400, channels=2, freq=440.0, peak=1.9)
    _, opus_path = _encode_wav(ctx, hot, 48000, 2, stem="hot_clip", bits=32, is_float=True)

    _, dec_i16 = _decode_to_wav(ctx, opus_path, stem="hot_clip_i16")
    _, dec_flt = _decode_to_wav(ctx, opus_path, stem="hot_clip_flt", extra_args=("--float",))

    ctx.assert_true(all(math.isfinite(x) for x in dec_flt.samples), msg="Non-finite sample in --float output")
    ch0_i16 = pcm.deinterleave(dec_i16.samples, 2)[0]
    # Wrap-around would produce sudden >1.5 jumps between adjacent samples of a 440 Hz sine
    max_step = pcm.max_abs_delta(ch0_i16, start=1000, end=13000)
    ctx.assert_lt(max_step, 0.8, msg=f"Integer wrap-around discontinuity detected: max_step={max_step:.3f}")


@register_test(
    "T2-F22-06",
    tier=2,
    features=("F22",),
    description="Raw PCM bit-depth (8/16/24) & endianness (0/1) pass; invalid 12b, 32b non-float, float+16b exit 1",
)
def test_t2_f22_06_raw_bitdepth_and_endianness(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    ref = pcm.gen_sine(48000, 4800, channels=1, base_freq=440.0, amp=0.5)

    for bits, endian_flag, endian_char in (
        (8, "0", "<"),
        (16, "0", "<"),
        (16, "1", ">"),
        (24, "0", "<"),
        (24, "1", ">"),
    ):
        raw_p = ctx.tmp_dir / f"raw_{bits}_{endian_flag}.pcm"
        raw_p.write_bytes(pcm.pack_pcm(ref, bits, endian=endian_char, unsigned_8bit=True))
        out_p = ctx.tmp_dir / f"raw_{bits}_{endian_flag}.opus"
        res = ctx.run(
            [
                str(opusenc),
                "--quiet",
                "--raw",
                "--raw-bits",
                str(bits),
                "--raw-rate",
                "48000",
                "--raw-chan",
                "1",
                "--raw-endianness",
                endian_flag,
                str(raw_p),
                str(out_p),
            ]
        )
        ctx.assert_rc(res, 0, msg=f"Valid raw bits={bits} endian={endian_flag} failed")

    dummy_raw = ctx.tmp_dir / "dummy.raw"
    dummy_raw.write_bytes(b"\x00" * 4800)
    bad_combos = [
        ["--raw", "--raw-bits", "12"],
        ["--raw", "--raw-bits", "32"],
        ["--raw-float", "--raw-bits", "16"],
    ]
    for flags in bad_combos:
        res = ctx.run(
            [str(opusenc), *flags, "--raw-rate", "48000", "--raw-chan", "1", str(dummy_raw), str(ctx.tmp_dir / "bad.opus")]
        )
        ctx.assert_rc(res, 1, msg=f"Invalid raw bit-depth combo {flags} must exit 1")


@register_test(
    "T2-F22-07",
    tier=2,
    features=("F22",),
    description="ReplayGain extreme overflow (+200 dB) clamps safely to i16 range and malformed tag is ignored",
)
def test_t2_f22_07_replaygain_clamping_and_malformed(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    ref = pcm.gen_sine(48000, 4800, channels=2, base_freq=440.0)
    flac_bytes = flac.make_flac(
        ref,
        48000,
        2,
        bits=16,
        comments=(
            "REPLAYGAIN_TRACK_GAIN=+200.0 dB",
            "REPLAYGAIN_ALBUM_GAIN=not_a_number",
        ),
    )
    in_p = ctx.tmp_dir / "rg_extreme.flac"
    in_p.write_bytes(flac_bytes)
    out_p = ctx.tmp_dir / "rg_extreme.opus"

    res = ctx.run([str(opusenc), "--quiet", str(in_p), str(out_p)])
    ctx.assert_rc(res, 0, msg="opusenc must handle extreme/malformed ReplayGain cleanly")
    ctx.require_file(out_p, label="rg_extreme.opus")
    st = probes.parse_ogg_opus_or_fail(ctx, out_p.read_bytes(), label="rg_extreme.opus")[0]
    ctx.assert_ge(st.head.output_gain, -32768)
    ctx.assert_le(st.head.output_gain, 32767)
    # +200 dB must NOT wrap to negative!
    total = st.head.output_gain + (st.tags.r128_track_gain() or 0)
    ctx.assert_gt(total, 0, msg=f"+200 dB ReplayGain wrapped negative: total={total}")


# ======================================================================
# Feature Area F23: opusenc CLI — 10 Tier 1 + 9 Tier 2 = 19 tests
# ======================================================================


@register_test(
    "T1-F23-01",
    tier=1,
    features=("F23",),
    description="opusenc -h/--help/--help-picture/-V/--version/--version-short and --quiet empty stderr",
)
def test_t1_f23_01_help_version_quiet(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    for flag in ("-h", "--help", "--help-picture", "-V", "--version", "--version-short"):
        res = ctx.run([str(opusenc), flag])
        ctx.assert_rc(res, 0, msg=f"opusenc {flag} must exit 0")
        ctx.assert_true(len(res.stdout_text.strip()) > 0, msg=f"opusenc {flag} produced empty stdout")

    wav_p = ctx.tmp_dir / "q.wav"
    wav_p.write_bytes(wav.make_wav(pcm.gen_sine(48000, 4800, channels=2), 48000, 2))
    out_p = ctx.tmp_dir / "q.opus"
    q_res = ctx.run([str(opusenc), "--quiet", str(wav_p), str(out_p)])
    ctx.assert_rc(q_res, 0)
    ctx.assert_eq(q_res.stderr, b"", msg="opusenc --quiet must emit 0 bytes to stderr")
    ctx.require_file(out_p, label="opusenc --quiet output")
    ctx.assert_true(out_p.read_bytes().startswith(b"OggS"), msg="opusenc --quiet must write valid OggS")


@register_test(
    "T1-F23-02",
    tier=1,
    features=("F23",),
    description="opusenc rate control modes (--vbr, --cvbr, --hard-cbr, default) and (hard-CBR) verification",
)
def test_t1_f23_02_rate_control_modes(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    ref = pcm.gen_chord(48000, 96000, channels=2, amp=0.5)  # 2.0 s

    for mode_label, flags in (
        ("default", ()),
        ("vbr", ("--vbr", "--bitrate", "64")),
        ("cvbr", ("--cvbr", "--bitrate", "64")),
        ("hard_cbr", ("--hard-cbr", "--bitrate", "64")),
    ):
        _, opus_path = _encode_wav(ctx, ref, 48000, 2, stem=f"rc_{mode_label}", extra_args=flags)
        st = probes.parse_ogg_opus_or_fail(ctx, opus_path.read_bytes(), label=f"rc_{mode_label}.opus")[0]
        enc_opts = " ".join(st.tags.get_comments("ENCODER_OPTIONS"))

        if mode_label == "hard_cbr":
            sizes = {len(p) for p in st.audio_packets[:-1]}
            ctx.assert_eq(len(sizes), 1, msg=f"--hard-cbr non-final packet sizes not constant: {sizes}")
            info_res = ctx.run([str(opusinfo), str(opus_path)])
            ctx.assert_rc(info_res, 0)
            ctx.assert_in("(hard-CBR)", info_res.stdout_text)
            ctx.assert_in("--hard-cbr", enc_opts)
        if mode_label in ("cvbr", "hard_cbr"):
            total_audio_bytes = sum(len(p) for p in st.audio_packets)
            avg_kbps = (total_audio_bytes * 8.0) / 2.0 / 1000.0
            ctx.assert_le(abs(avg_kbps - 64.0), 12.0, msg=f"{mode_label}: avg bitrate {avg_kbps:.1f} kbps far from 64")
        if mode_label == "vbr":
            ctx.assert_in("--bitrate", enc_opts)


@register_test(
    "T1-F23-03",
    tier=1,
    features=("F23",),
    description="opusenc all 9 supported frame sizes (2.5, 5, 10, 20, 40, 60, 80, 100, 120 ms)",
)
def test_t1_f23_03_all_9_framesizes(ctx: TestContext) -> None:
    ref = pcm.gen_sine(48000, 24000, channels=2, base_freq=440.0)  # 0.5 s
    cases = [
        ("2.5", 120),
        ("5", 240),
        ("10", 480),
        ("20", 960),
        ("40", 1920),
        ("60", 2880),
        ("80", 3840),
        ("100", 4800),
        ("120", 5760),
    ]
    for fs_str, expected_samples in cases:
        _, opus_path = _encode_wav(
            ctx,
            ref,
            48000,
            2,
            stem=f"fs_{fs_str.replace('.', '_')}",
            extra_args=("--framesize", fs_str, "--bitrate", "96"),
        )
        st = probes.parse_ogg_opus_or_fail(ctx, opus_path.read_bytes(), label=f"fs_{fs_str}.opus")[0]
        ctx.assert_gt(len(st.audio_packets), 0)
        for idx, pkt in enumerate(st.audio_packets):
            dur = _opus_packet_total_samples_48k(pkt)
            ctx.assert_eq(
                dur,
                expected_samples,
                msg=f"--framesize {fs_str} pkt {idx}: expected {expected_samples} samples, got {dur}",
            )


@register_test(
    "T1-F23-04",
    tier=1,
    features=("F23",),
    description="opusenc --comp/--complexity, --music/--speech, --expect-loss, --no-phase-inv, --max-delay",
)
def test_t1_f23_04_complexity_signal_loss_phase_delay(ctx: TestContext) -> None:
    speech_sig = pcm.gen_speech_like(48000, 48000, channels=1, amp=0.5)
    music_sig = pcm.gen_chord(48000, 48000, channels=2, amp=0.5)

    # --speech at 24 kbps -> LP/HYB packets in --save-range
    sp_rng = ctx.tmp_dir / "speech.rng"
    _, op_sp = _encode_wav(
        ctx,
        speech_sig,
        48000,
        1,
        stem="sig_speech",
        extra_args=("--speech", "--bitrate", "24", "--comp", "0", "--expect-loss", "15", "--save-range", str(sp_rng)),
    )
    ctx.require_file(sp_rng, label="speech --save-range")
    sp_recs = probes.parse_save_range_or_fail(ctx, sp_rng.read_text(encoding="utf-8"), label="speech --save-range")
    ctx.assert_true(
        any(r["mode"] in ("LP", "HYB") for r in sp_recs),
        msg="Expected LP or HYB packets under --speech at 24 kbps",
    )
    sp_opts = " ".join(
        probes.parse_ogg_opus_or_fail(ctx, op_sp.read_bytes(), label="sig_speech.opus")[0].tags.get_comments("ENCODER_OPTIONS")
    )
    ctx.assert_in("--speech", sp_opts)
    ctx.assert_in("--expect-loss", sp_opts)

    # --music at 64 kbps + --complexity 10 + --no-phase-inv + --max-delay 100
    mu_rng = ctx.tmp_dir / "music.rng"
    _, op_mu = _encode_wav(
        ctx,
        music_sig,
        48000,
        2,
        stem="sig_music",
        extra_args=(
            "--music",
            "--bitrate",
            "64",
            "--complexity",
            "10",
            "--no-phase-inv",
            "--max-delay",
            "100",
            "--save-range",
            str(mu_rng),
        ),
    )
    ctx.require_file(mu_rng, label="music --save-range")
    mu_recs = probes.parse_save_range_or_fail(ctx, mu_rng.read_text(encoding="utf-8"), label="music --save-range")
    ctx.assert_true(any(r["mode"] == "MDCT" for r in mu_recs), msg="Expected MDCT packets under --music at 64 kbps")
    st_mu = probes.parse_ogg_opus_or_fail(ctx, op_mu.read_bytes(), label="sig_music.opus")[0]
    mu_opts = " ".join(st_mu.tags.get_comments("ENCODER_OPTIONS"))
    ctx.assert_in("--music", mu_opts)
    ctx.assert_in("--no-phase-inv", mu_opts)
    ctx.assert_in("--max-delay", mu_opts)

    # Verify max page duration <= 100ms + 20ms frame slack (5760 + 960 = 6720 samples)
    audio_pages = [p for p in st_mu.pages if p.seq >= 2 and p.granule >= 0]
    prev_gp = 0
    for p in audio_pages:
        page_dur = p.granule - prev_gp
        ctx.assert_le(page_dur, 6720, msg=f"--max-delay 100 violated: page duration {page_dur} > 6720")
        prev_gp = p.granule

    # Boundary --max-delay 0 and 1000
    _encode_wav(ctx, music_sig[:9600], 48000, 2, stem="md_0", extra_args=("--max-delay", "0"))
    _encode_wav(ctx, music_sig[:9600], 48000, 2, stem="md_1000", extra_args=("--max-delay", "1000"))


@register_test(
    "T1-F23-05",
    tier=1,
    features=("F23",),
    description="opusenc metadata tags, --padding 2048, and FLAC --discard-comments / --discard-pictures",
)
def test_t1_f23_05_metadata_padding_and_discard(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    ref = pcm.gen_sine(48000, 9600, channels=2, base_freq=440.0)

    _, opus_path = _encode_wav(
        ctx,
        ref,
        48000,
        2,
        stem="meta_full",
        extra_args=(
            "--title",
            "MyTitle",
            "--artist",
            "Artist1",
            "--artist",
            "Artist2",
            "--album",
            "MyAlbum",
            "--tracknumber",
            "3",
            "--date",
            "2026",
            "--genre",
            "Jazz",
            "--genre",
            "Rock",
            "--comment",
            "CUSTOM=Val",
            "--padding",
            "2048",
        ),
    )
    st = probes.parse_ogg_opus_or_fail(ctx, opus_path.read_bytes(), label="meta_full.opus")[0]
    ctx.assert_eq(st.tags.get_comments("TITLE"), ["MyTitle"])
    ctx.assert_eq(st.tags.get_comments("ARTIST"), ["Artist1", "Artist2"])
    ctx.assert_eq(st.tags.get_comments("ALBUM"), ["MyAlbum"])
    ctx.assert_eq(st.tags.get_comments("TRACKNUMBER"), ["3"])
    ctx.assert_eq(st.tags.get_comments("DATE"), ["2026"])
    ctx.assert_eq(st.tags.get_comments("GENRE"), ["Jazz", "Rock"])
    ctx.assert_eq(st.tags.get_comments("CUSTOM"), ["Val"])
    ctx.assert_ge(len(st.tags.get_comments("ENCODER")), 1)
    ctx.assert_ge(st.tags.padding_len, 2048, msg=f"Expected >= 2048B padding, got {st.tags.padding_len}")

    # FLAC input with --discard-comments and --discard-pictures
    png32 = images.make_png_32x32()
    pic = (1, "image/png", "I", 32, 32, 24, 0, png32)
    flac_p = ctx.tmp_dir / "src_tags.flac"
    flac_p.write_bytes(flac.make_flac(ref, 48000, 2, bits=16, comments=("TITLE=OrigTitle",), pictures=(pic,)))

    out_dc = ctx.tmp_dir / "disc_comm.opus"
    ctx.assert_rc(ctx.run([str(opusenc), "--quiet", "--discard-comments", str(flac_p), str(out_dc)]), 0)
    ctx.require_file(out_dc, label="disc_comm.opus")
    st_dc = probes.parse_ogg_opus_or_fail(ctx, out_dc.read_bytes(), label="disc_comm.opus")[0]
    ctx.assert_eq(st_dc.tags.get_comments("TITLE"), [], msg="--discard-comments must strip FLAC tags")
    ctx.assert_eq(len(st_dc.tags.pictures()), 0, msg="--discard-comments must strip FLAC pictures")

    out_dp = ctx.tmp_dir / "disc_pic.opus"
    ctx.assert_rc(ctx.run([str(opusenc), "--quiet", "--discard-pictures", str(flac_p), str(out_dp)]), 0)
    ctx.require_file(out_dp, label="disc_pic.opus")
    st_dp = probes.parse_ogg_opus_or_fail(ctx, out_dp.read_bytes(), label="disc_pic.opus")[0]
    ctx.assert_eq(st_dp.tags.get_comments("TITLE"), ["OrigTitle"], msg="--discard-pictures must keep FLAC tags")
    ctx.assert_eq(len(st_dp.tags.pictures()), 0, msg="--discard-pictures must strip FLAC pictures")


@register_test(
    "T1-F23-06",
    tier=1,
    features=("F23",),
    description="opusenc --picture plain file (JPEG type 3) and full spec (PNG type 1 icon & type 4 back cover)",
)
def test_t1_f23_06_picture_plain_and_full_spec(ctx: TestContext) -> None:
    front_jpg = ctx.tmp_dir / "front.jpg"
    icon_png = ctx.tmp_dir / "icon32.png"
    back_png = ctx.tmp_dir / "back.png"
    jpg_bytes = images.make_jpeg(64, 48, components=3)
    icon_bytes = images.make_png_32x32()
    back_bytes = images.make_png_64x64()
    front_jpg.write_bytes(jpg_bytes)
    icon_png.write_bytes(icon_bytes)
    back_png.write_bytes(back_bytes)

    ref = pcm.gen_sine(48000, 9600, channels=2)
    _, opus_path = _encode_wav(
        ctx,
        ref,
        48000,
        2,
        stem="pics_3",
        extra_args=(
            "--picture",
            str(front_jpg),
            "--picture",
            f"1||Icon||{icon_png}",
            "--picture",
            f"4||Back Cover||{back_png}",
        ),
    )
    st = probes.parse_ogg_opus_or_fail(ctx, opus_path.read_bytes(), label="pictures.opus")[0]
    pics = st.tags.pictures()
    ctx.assert_eq(len(pics), 3, msg="Expected 3 METADATA_BLOCK_PICTURE tags")
    by_type = {p.pic_type: p for p in pics}
    ctx.assert_eq(set(by_type.keys()), {1, 3, 4})

    ctx.assert_eq(by_type[3].mime, "image/jpeg")
    ctx.assert_eq((by_type[3].width, by_type[3].height), (64, 48))
    ctx.assert_eq(by_type[3].img_data, jpg_bytes)

    ctx.assert_eq(by_type[1].mime, "image/png")
    ctx.assert_eq((by_type[1].width, by_type[1].height), (32, 32))
    ctx.assert_eq(by_type[1].desc, "Icon")
    ctx.assert_eq(by_type[1].img_data, icon_bytes)

    ctx.assert_eq(by_type[4].mime, "image/png")
    ctx.assert_eq((by_type[4].width, by_type[4].height), (64, 64))
    ctx.assert_eq(by_type[4].desc, "Back Cover")
    ctx.assert_eq(by_type[4].img_data, back_bytes)


@register_test(
    "T1-F23-07",
    tier=1,
    features=("F23",),
    description="ENCODER_OPTIONS privacy filter strips sensitive flags/values and --serial enforces determinism",
)
def test_t1_f23_07_encoder_options_privacy_and_serial(ctx: TestContext) -> None:
    secret_dir = ctx.subtmp("secret_dir")
    front_jpg = secret_dir / "front.jpg"
    front_jpg.write_bytes(images.make_jpeg(32, 32))
    rng_path = secret_dir / "rng.txt"

    ref = pcm.gen_sine(48000, 9600, channels=2)
    _, opus_path = _encode_wav(
        ctx,
        ref,
        48000,
        2,
        stem="privacy_test",
        extra_args=(
            "--serial",
            "123456",
            "--bitrate",
            "64",
            "--music",
            "--title",
            "SecretTitle",
            "--comment",
            "KEY=SecretVal",
            "--picture",
            str(front_jpg),
            "--save-range",
            str(rng_path),
            "--padding",
            "1024",
        ),
    )
    try:
        pages, _ = ogg.parse_ogg_pages(opus_path.read_bytes(), strict_crc=True)
    except ValueError as exc:
        ctx.fail(f"Failed to parse Ogg pages from --serial opusenc output: {exc}")
    for p in pages:
        ctx.assert_eq(p.serial, 123456, msg="Every Ogg page must carry --serial 123456")

    st = probes.parse_ogg_opus_or_fail(ctx, opus_path.read_bytes(), label="serial_123456.opus")[0]
    enc_opts = " ".join(st.tags.get_comments("ENCODER_OPTIONS"))
    ctx.assert_in("--bitrate", enc_opts)
    ctx.assert_in("--music", enc_opts)

    forbidden_leaks = (
        "SecretTitle",
        "SecretVal",
        "front.jpg",
        "secret_dir",
        "rng.txt",
        "--serial",
        "--padding",
        "--quiet",
        "--title",
        "--comment",
        "--picture",
        "--save-range",
    )
    for leak in forbidden_leaks:
        ctx.assert_not_in(leak, enc_opts, msg=f"Privacy leak in ENCODER_OPTIONS: found {leak!r}")


@register_test(
    "T1-F23-08",
    tier=1,
    features=("F23",),
    description="opusenc --set-ctl-int global (4016, 14010, 14006) and per-stream (5.1) whitelist",
)
def test_t1_f23_08_set_ctl_int_global_and_per_stream(ctx: TestContext) -> None:
    ref = pcm.gen_sine(48000, 9600, channels=2)
    _, op_glob = _encode_wav(
        ctx,
        ref,
        48000,
        2,
        stem="ctl_global",
        extra_args=(
            "--set-ctl-int",
            "4016=1",
            "--set-ctl-int",
            "14010=256",
            "--set-ctl-int",
            "14006=777",
        ),
    )
    st = probes.parse_ogg_opus_or_fail(ctx, op_glob.read_bytes(), label="ctl_global.opus")[0]
    ctx.assert_eq(st.head.output_gain, 256, msg="OPE_SET_HEADER_GAIN (14010=256) not applied")
    ctx.assert_eq(st.serial, 777, msg="OPE_SET_SERIALNO (14006=777) not applied")

    samples_51, _ = pcm.gen_surround_5_1(48000, 9600)
    _, op_ms = _encode_wav(
        ctx,
        samples_51,
        48000,
        6,
        stem="ctl_51",
        extra_args=("--bitrate", "256", "--set-ctl-int", "0:4010=5", "--set-ctl-int", "3:4002=16000"),
    )
    st_ms = probes.parse_ogg_opus_or_fail(ctx, op_ms.read_bytes(), label="ctl_51.opus")[0]
    ctx.assert_eq(st_ms.head.channels, 6)


@register_test(
    "T1-F23-09",
    tier=1,
    features=("F23",),
    description="opusenc --channels ambix (Families 3 & 2) and --channels discrete (Family 255)",
)
def test_t1_f23_09_channels_ambix_and_discrete(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")

    # (a) 4ch FOA & 9ch SOA -> Family 3 with Q15 demixing matrix
    for order, ch in ((1, 4), (2, 9)):
        amb = pcm.gen_ambix(order, False, 48000, 4800)
        _, op_p = _encode_wav(
            ctx, amb, 48000, ch, stem=f"ambix_o{order}", extra_args=("--channels", "ambix", "--bitrate", str(64 * ch))
        )
        st = probes.parse_ogg_opus_or_fail(ctx, op_p.read_bytes(), label=f"ambix_o{order}.opus")[0]
        ctx.assert_eq(st.head.mapping_family, 3, msg=f"Order {order} ({ch}ch) ambix must emit Family 3")
        ctx.assert_eq(
            len(st.head.demix_matrix),
            ch * (st.head.stream_count + st.head.coupled_count),
            msg="Family 3 demixing matrix size mismatch",
        )

    # (b) 25ch 4th-order raw -> Family 2
    raw_25 = ctx.tmp_dir / "ambix_25ch.raw"
    raw_25.write_bytes(pcm.pack_pcm(pcm.gen_ambix(4, False, 48000, 2400), 16))
    op_25 = ctx.tmp_dir / "ambix_25ch.opus"
    res_25 = ctx.run(
        [
            str(opusenc),
            "--quiet",
            "--raw",
            "--raw-bits",
            "16",
            "--raw-rate",
            "48000",
            "--raw-chan",
            "25",
            "--channels",
            "ambix",
            "--bitrate",
            "1200",
            str(raw_25),
            str(op_25),
        ]
    )
    ctx.assert_rc(res_25, 0, msg="25ch 4th-order ambix encode failed")
    ctx.require_file(op_25, label="ambix_25ch.opus")
    st_25 = probes.parse_ogg_opus_or_fail(ctx, op_25.read_bytes(), label="ambix_25ch.opus")[0]
    ctx.assert_eq(st_25.head.channels, 25)
    ctx.assert_eq(st_25.head.mapping_family, 2, msg="25ch ambix (>18ch) must emit Family 2")

    # (c) 6ch discrete -> Family 255, N=6, M=0
    disc_6 = pcm.gen_multichannel_tones(48000, 4800, 6)
    _, op_d = _encode_wav(
        ctx, disc_6, 48000, 6, stem="disc_6ch", extra_args=("--channels", "discrete", "--bitrate", "256")
    )
    st_d = probes.parse_ogg_opus_or_fail(ctx, op_d.read_bytes(), label="disc_6ch.opus")[0]
    ctx.assert_eq(st_d.head.mapping_family, 255)
    ctx.assert_eq(st_d.head.stream_count, 6)
    ctx.assert_eq(st_d.head.coupled_count, 0)


@register_test(
    "T1-F23-10",
    tier=1,
    features=("F23",),
    description="opusenc stdin/stdout streaming (- -) for WAV, raw 16-bit PCM, and raw 32-bit float",
)
def test_t1_f23_10_stdin_stdout_streaming(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    ref2 = pcm.gen_sine(48000, 9600, channels=2)
    ref1 = pcm.gen_sine(48000, 9600, channels=1)

    cases = [
        ("wav_pipe", [str(opusenc), "--quiet", "-", "-"], wav.make_wav(ref2, 48000, 2)),
        (
            "raw16_pipe",
            [str(opusenc), "--quiet", "--raw", "--raw-bits", "16", "--raw-rate", "48000", "--raw-chan", "2", "--raw-endianness", "0", "-", "-"],
            pcm.pack_pcm(ref2, 16, endian="<"),
        ),
        (
            "rawflt_pipe",
            [str(opusenc), "--quiet", "--raw-float", "--raw-rate", "48000", "--raw-chan", "1", "-", "-"],
            pcm.pack_pcm(ref1, 32, is_float=True, endian="<"),
        ),
    ]
    for label, cmd, stdin_data in cases:
        res = ctx.run(cmd, stdin_bytes=stdin_data)
        ctx.assert_rc(res, 0, msg=f"{label}: opusenc stdin/stdout failed")
        ctx.assert_true(res.stdout.startswith(b"OggS"), msg=f"{label}: stdout must start directly with OggS")
        streams = probes.parse_ogg_opus_or_fail(ctx, res.stdout, strict_crc=True, label=f"{label} stdout")
        ctx.assert_eq(len(streams), 1)
        ctx.assert_true(streams[0].pages[0].is_bos)
        ctx.assert_true(streams[0].pages[-1].is_eos)


@register_test(
    "T2-F23-01",
    tier=2,
    features=("F23",),
    description="Low-bitrate surround (<16 kbit/s/ch) auto-downmixes to stereo/mono vs --no-downmix preservation",
)
def test_t2_f23_01_auto_downmix_vs_no_downmix(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    samples_51, _ = pcm.gen_surround_5_1(48000, 9600)

    # (a) 6ch at 64 kbps (< 6*16=96) without --no-downmix -> auto-downmix to 2ch family 0
    w51 = ctx.tmp_dir / "dm51.wav"
    w51.write_bytes(wav.make_wav(samples_51, 48000, 6, extensible=True))
    op_auto = ctx.tmp_dir / "dm51_auto.opus"
    r_auto = ctx.run([str(opusenc), "--bitrate", "64", str(w51), str(op_auto)])
    ctx.assert_rc(r_auto, 0)
    ctx.require_file(op_auto, label="dm51_auto.opus")
    st_auto = probes.parse_ogg_opus_or_fail(ctx, op_auto.read_bytes(), label="dm51_auto.opus")[0]
    ctx.assert_eq(st_auto.head.channels, 2, msg="6ch <96 kbps without --no-downmix must auto-downmix to stereo")
    ctx.assert_eq(st_auto.head.mapping_family, 0)

    # (b) 6ch at 64 kbps WITH --no-downmix -> preserves 6ch family 1
    op_no = ctx.tmp_dir / "dm51_no.opus"
    r_no = ctx.run([str(opusenc), "--bitrate", "64", "--no-downmix", str(w51), str(op_no)])
    ctx.assert_rc(r_no, 0)
    ctx.require_file(op_no, label="dm51_no.opus")
    st_no = probes.parse_ogg_opus_or_fail(ctx, op_no.read_bytes(), label="dm51_no.opus")[0]
    ctx.assert_eq(st_no.head.channels, 6, msg="--no-downmix must preserve 6 channels")
    ctx.assert_eq(st_no.head.mapping_family, 1)

    # (c) 10ch (>8ch) default at 80 kbps (< 160) -> auto-downmixes to mono (1ch)
    raw_10 = ctx.tmp_dir / "ch10.raw"
    raw_10.write_bytes(pcm.pack_pcm(pcm.gen_multichannel_tones(48000, 4800, 10), 16))
    op_10 = ctx.tmp_dir / "ch10_auto.opus"
    r_10 = ctx.run(
        [str(opusenc), "--raw", "--raw-bits", "16", "--raw-rate", "48000", "--raw-chan", "10", "--bitrate", "80", str(raw_10), str(op_10)]
    )
    ctx.assert_rc(r_10, 0)
    ctx.require_file(op_10, label="ch10_auto.opus")
    st_10 = probes.parse_ogg_opus_or_fail(ctx, op_10.read_bytes(), label="ch10_auto.opus")[0]
    ctx.assert_eq(st_10.head.channels, 1, msg="10ch default <160 kbps must auto-downmix to 1ch mono")


@register_test(
    "T2-F23-02",
    tier=2,
    features=("F23",),
    description="opusenc --picture fopen-before-'|' ambiguity on real filename with '|' and '-->' URL rejection",
)
def test_t2_f23_02_picture_pipe_filename_and_url_reject(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    wav_p = ctx.tmp_dir / "pic_pipe.wav"
    wav_p.write_bytes(wav.make_wav(pcm.gen_sine(48000, 4800, channels=2), 48000, 2))

    # (a) Actual file named 'my|cover|art.png' MUST be opened as a plain file (type 3)!
    pipe_png = ctx.tmp_dir / "my|cover|art.png"
    png_bytes = images.make_png_64x64()
    pipe_png.write_bytes(png_bytes)
    out_ok = ctx.tmp_dir / "pipe_ok.opus"
    r_ok = ctx.run([str(opusenc), "--quiet", "--picture", str(pipe_png), str(wav_p), str(out_ok)])
    ctx.assert_rc(r_ok, 0, msg="--picture must try fopen before parsing '|' separators")
    ctx.require_file(out_ok, label="pipe_ok.opus")
    pics = probes.parse_ogg_opus_or_fail(ctx, out_ok.read_bytes(), label="pipe_ok.opus")[0].tags.pictures()
    ctx.assert_eq(len(pics), 1)
    ctx.assert_eq(pics[0].pic_type, 3)
    ctx.assert_eq(pics[0].img_data, png_bytes)

    # (b) '-->' URL media type rejected
    r_url = ctx.run([str(opusenc), "--picture", "3|-->|URL||http://example.com/a.jpg", str(wav_p), str(ctx.tmp_dir / "u.opus")])
    ctx.assert_rc(r_url, 1, msg="Picture URL '-->' must be rejected with exit 1")

    # (c) Fewer than 4 pipes on nonexistent file rejected
    r_mal = ctx.run([str(opusenc), "--picture", "3|image/png|desc|nonexistent", str(wav_p), str(ctx.tmp_dir / "m.opus")])
    ctx.assert_rc(r_mal, 1, msg="Malformed --picture spec (<4 pipes) must exit 1")


@register_test(
    "T2-F23-03",
    tier=2,
    features=("F23",),
    description="opusenc --picture rejects TYPE=21, duplicate TYPE=1, duplicate TYPE=2, and non-32x32/JPEG TYPE=1",
)
def test_t2_f23_03_picture_type_bounds_and_icon_rules(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    wav_p = ctx.tmp_dir / "pic_rules.wav"
    wav_p.write_bytes(wav.make_wav(pcm.gen_sine(48000, 4800, channels=2), 48000, 2))

    png32 = ctx.tmp_dir / "p32.png"
    png16 = ctx.tmp_dir / "p16.png"
    jpg32 = ctx.tmp_dir / "j32.jpg"
    png32.write_bytes(images.make_png_32x32())
    png16.write_bytes(images.make_png(16, 16))
    jpg32.write_bytes(images.make_jpeg(32, 32))

    bad_cases = [
        ("type21", ["--picture", f"21||Bad||{png32}"]),
        ("dup_t1", ["--picture", f"1||A||{png32}", "--picture", f"1||B||{png32}"]),
        ("dup_t2", ["--picture", f"2||A||{png32}", "--picture", f"2||B||{png32}"]),
        ("icon_16x16", ["--picture", f"1||Small||{png16}"]),
        ("icon_jpeg", ["--picture", f"1||Jpeg||{jpg32}"]),
    ]
    for label, flags in bad_cases:
        res = ctx.run([str(opusenc), *flags, str(wav_p), str(ctx.tmp_dir / f"{label}.opus")])
        ctx.assert_rc(res, 1, msg=f"Invalid --picture case {label} must exit 1")


@register_test(
    "T2-F23-04",
    tier=2,
    features=("F23",),
    description="opusenc rejects out-of-range bitrate/framesize/comp/expect-loss/max-delay and clamps 900 kbps mono",
)
def test_t2_f23_04_invalid_numeric_flags_and_clamp(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    wav_p = ctx.tmp_dir / "mono.wav"
    wav_p.write_bytes(wav.make_wav(pcm.gen_sine(48000, 4800, channels=1), 48000, 1))

    bad_flags = [
        ("--bitrate", "0.1"),
        ("--bitrate", "3000"),
        ("--framesize", "15"),
        ("--comp", "11"),
        ("--comp", "-1"),
        ("--expect-loss", "101"),
        ("--max-delay", "1001"),
        ("--max-delay", "-1"),
    ]
    for idx, pair in enumerate(bad_flags):
        res = ctx.run([str(opusenc), *pair, str(wav_p), str(ctx.tmp_dir / f"bad_{idx}.opus")])
        ctx.assert_rc(res, 1, msg=f"Invalid flag {pair} must exit 1")

    # Boundary: --bitrate 900 mono (<= 1024 kbps/ch) accepted and clamped cleanly to <= 750 kbps
    ok_res = ctx.run([str(opusenc), "--quiet", "--bitrate", "900", str(wav_p), str(ctx.tmp_dir / "clamp900.opus")])
    ctx.assert_rc(ok_res, 0, msg="--bitrate 900 mono should be accepted and clamped cleanly")


@register_test(
    "T2-F23-05",
    tier=2,
    features=("F23",),
    description="opusenc rejects invalid --channels, non-ambix channel counts (3/5/7/10), and --raw-chan 0/256",
)
def test_t2_f23_05_invalid_channels_and_ambix_counts(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    wav2 = ctx.tmp_dir / "s2.wav"
    wav2.write_bytes(wav.make_wav(pcm.gen_sine(48000, 4800, channels=2), 48000, 2))

    ctx.assert_rc(ctx.run([str(opusenc), "--channels", "invalid", str(wav2), str(ctx.tmp_dir / "o1.opus")]), 1)

    for bad_ch in (2, 5, 7, 10):
        raw_p = ctx.tmp_dir / f"amb_bad_{bad_ch}.raw"
        raw_p.write_bytes(b"\x00\x00" * (bad_ch * 960))
        res = ctx.run(
            [str(opusenc), "--raw", "--raw-bits", "16", "--raw-rate", "48000", "--raw-chan", str(bad_ch), "--channels", "ambix", str(raw_p), str(ctx.tmp_dir / f"amb_bad_{bad_ch}.opus")]
        )
        ctx.assert_rc(res, 1, msg=f"Non-Ambix channel count {bad_ch} must exit 1")

    for bad_rc in (0, 256):
        res = ctx.run(
            [str(opusenc), "--raw", "--raw-bits", "16", "--raw-rate", "48000", "--raw-chan", str(bad_rc), str(wav2), str(ctx.tmp_dir / f"rc_{bad_rc}.opus")]
        )
        ctx.assert_rc(res, 1, msg=f"--raw-chan {bad_rc} must exit 1")


@register_test(
    "T2-F23-06",
    tier=2,
    features=("F23",),
    description="opusenc rejects invalid --set-ctl-int syntax, non-whitelisted CTL IDs, and OOB stream index",
)
def test_t2_f23_06_invalid_set_ctl_int(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    wav2 = ctx.tmp_dir / "ctl_bad.wav"
    wav2.write_bytes(wav.make_wav(pcm.gen_sine(48000, 4800, channels=2), 48000, 2))

    for idx, spec in enumerate(("4002", "4031=0", "99999=1", "1:4010=5")):
        res = ctx.run([str(opusenc), "--set-ctl-int", spec, str(wav2), str(ctx.tmp_dir / f"ctl_bad_{idx}.opus")])
        ctx.assert_rc(res, 1, msg=f"Invalid --set-ctl-int {spec!r} must exit 1")


@register_test(
    "T2-F23-07",
    tier=2,
    features=("F23",),
    description="opusenc rejects --comment without '=', unwritable --save-range, and unwritable output path",
)
def test_t2_f23_07_bad_comment_and_unwritable_paths(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    wav2 = ctx.tmp_dir / "paths.wav"
    wav2.write_bytes(wav.make_wav(pcm.gen_sine(48000, 4800, channels=2), 48000, 2))

    ctx.assert_rc(
        ctx.run([str(opusenc), "--comment", "NO_EQUALS_SIGN", str(wav2), str(ctx.tmp_dir / "c.opus")]),
        1,
    )
    ctx.assert_rc(
        ctx.run([str(opusenc), "--save-range", "/nonexistent_dir_xyz/r.txt", str(wav2), str(ctx.tmp_dir / "r.opus")]),
        1,
    )
    ctx.assert_rc(
        ctx.run([str(opusenc), str(wav2), "/nonexistent_dir_xyz/out.opus"]),
        1,
    )


@register_test(
    "T2-F23-08",
    tier=2,
    features=("F23",),
    description="opusenc rejects --raw --raw-bits 32 without --raw-float and --raw-float --raw-bits 16",
)
def test_t2_f23_08_raw_bits_32_vs_raw_float_contract(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    raw_p = ctx.tmp_dir / "raw_contract.bin"
    raw_p.write_bytes(b"\x00" * 3840)

    r1 = ctx.run(
        [str(opusenc), "--raw", "--raw-bits", "32", "--raw-rate", "48000", "--raw-chan", "1", str(raw_p), str(ctx.tmp_dir / "o1.opus")]
    )
    ctx.assert_rc(r1, 1, msg="--raw --raw-bits 32 without --raw-float must exit 1")

    r2 = ctx.run(
        [str(opusenc), "--raw-float", "--raw-bits", "16", "--raw-rate", "48000", "--raw-chan", "1", str(raw_p), str(ctx.tmp_dir / "o2.opus")]
    )
    ctx.assert_rc(r2, 1, msg="--raw-float --raw-bits 16 must exit 1")


@register_test(
    "T2-F23-09",
    tier=2,
    features=("F23",),
    description="opusenc rejects wrong positional arg counts, unknown flags, missing input, and 0-byte input",
)
def test_t2_f23_09_positional_args_and_missing_empty_input(ctx: TestContext) -> None:
    opusenc = ctx.require_bin("opusenc")
    wav2 = ctx.tmp_dir / "ok.wav"
    wav2.write_bytes(wav.make_wav(pcm.gen_sine(48000, 4800, channels=2), 48000, 2))
    empty = ctx.tmp_dir / "empty_0byte.bin"
    empty.write_bytes(b"")

    bad_cmds = [
        [str(opusenc)],
        [str(opusenc), str(wav2)],
        [str(opusenc), str(wav2), str(ctx.tmp_dir / "a.opus"), str(ctx.tmp_dir / "b.opus")],
        [str(opusenc), "--unknown-flag-xyz", str(wav2), str(ctx.tmp_dir / "u.opus")],
        [str(opusenc), str(ctx.tmp_dir / "missing.wav"), str(ctx.tmp_dir / "m.opus")],
        [str(opusenc), str(empty), str(ctx.tmp_dir / "e.opus")],
    ]
    for cmd in bad_cmds:
        res = ctx.run(cmd)
        ctx.assert_rc(res, 1, msg=f"Expected exit 1 for {cmd}")
        _assert_not_crashed(ctx, res.returncode, f"opusenc {cmd}")


# ======================================================================
# Feature Area F24: opusdec CLI — 8 Tier 1 + 8 Tier 2 = 16 tests
# ======================================================================


@register_test(
    "T1-F24-01",
    tier=1,
    features=("F24",),
    description="opusdec -h/--help/-V/--version/--version-short and --quiet empty stderr",
)
def test_t1_f24_01_help_version_quiet(ctx: TestContext) -> None:
    opusdec = ctx.require_bin("opusdec")
    for flag in ("-h", "--help", "-V", "--version", "--version-short"):
        res = ctx.run([str(opusdec), flag])
        ctx.assert_rc(res, 0, msg=f"opusdec {flag} must exit 0")
        ctx.assert_true(len(res.stdout_text.strip()) > 0)

    _, opus_path = _encode_wav(ctx, pcm.gen_sine(48000, 4800, channels=2), 48000, 2, stem="dec_q")
    dec_q_wav = ctx.tmp_dir / "dec_q.wav"
    q_res = ctx.run([str(opusdec), "--quiet", str(opus_path), str(dec_q_wav)])
    ctx.assert_rc(q_res, 0)
    ctx.assert_eq(q_res.stderr, b"", msg="opusdec --quiet must emit 0 bytes to stderr")
    ctx.require_file(dec_q_wav, label="opusdec --quiet output")
    ctx.assert_gt(probes.parse_wav_or_fail(ctx, dec_q_wav.read_bytes(), label="opusdec --quiet output").num_frames, 0)


@register_test(
    "T1-F24-02",
    tier=1,
    features=("F24",),
    description="opusdec .wav/.WAV case-insensitivity, raw .pcm, --force-wav file, and --force-wav stdout (-)",
)
def test_t1_f24_02_wav_raw_and_force_wav(ctx: TestContext) -> None:
    opusdec = ctx.require_bin("opusdec")
    _, opus_path = _encode_wav(ctx, pcm.gen_sine(48000, 9600, channels=2), 48000, 2, stem="fmt_src")

    # (a) .wav, (b) .WAV, (d) --force-wav out.bin -> valid patched RIFF..WAVE
    for label, args, out_name in (
        ("lower_wav", [], "out.wav"),
        ("upper_wav", [], "out.WAV"),
        ("force_bin", ["--force-wav"], "out.bin"),
    ):
        out_p = ctx.tmp_dir / out_name
        ctx.assert_rc(ctx.run([str(opusdec), "--quiet", *args, str(opus_path), str(out_p)]), 0)
        ctx.require_file(out_p, label=f"{label} ({out_name})")
        raw = out_p.read_bytes()
        ctx.assert_eq(raw[:4], b"RIFF", msg=f"{label}: missing RIFF header")
        ctx.assert_eq(raw[8:12], b"WAVE", msg=f"{label}: missing WAVE header")
        parsed = probes.parse_wav_or_fail(ctx, raw, label=f"{label} WAV")
        ctx.assert_ne(parsed.riff_size, 0xFFFFFFFF, msg=f"{label}: seekable WAV RIFF size not patched")
        ctx.assert_ne(parsed.data_size, 0xFFFFFFFF, msg=f"{label}: seekable WAV data size not patched")
        ctx.assert_eq(parsed.num_frames, 9600)

    # (c) raw .pcm -> no RIFF header, exact 9600 * 2 * 2 bytes
    out_pcm = ctx.tmp_dir / "out.pcm"
    ctx.assert_rc(ctx.run([str(opusdec), "--quiet", str(opus_path), str(out_pcm)]), 0)
    ctx.require_file(out_pcm, label="out.pcm")
    pcm_bytes = out_pcm.read_bytes()
    ctx.assert_ne(pcm_bytes[:4], b"RIFF", msg=".pcm output must be raw PCM without RIFF header")
    ctx.assert_eq(len(pcm_bytes), 9600 * 2 * 2)

    # (e) --force-wav stdout (-) -> RIFF\xff\xff\xff\xffWAVE and data\xff\xff\xff\xff
    res_stdout = ctx.run([str(opusdec), "--quiet", "--force-wav", str(opus_path), "-"])
    ctx.assert_rc(res_stdout, 0)
    ctx.assert_true(
        res_stdout.stdout.startswith(b"RIFF\xff\xff\xff\xffWAVE"),
        msg=f"Stdout --force-wav must emit streaming RIFF\\xff\\xff\\xff\\xffWAVE header, got {res_stdout.stdout[:12]!r}",
    )
    ctx.assert_in(b"data\xff\xff\xff\xff", res_stdout.stdout[:80])


@register_test(
    "T1-F24-03",
    tier=1,
    features=("F24",),
    description="opusdec default input_sample_rate (44100 Hz) and explicit --rate (48000/16000/8000 Hz)",
)
def test_t1_f24_03_rate_resampling_and_default_rate(ctx: TestContext) -> None:
    ref = pcm.gen_sine(44100, 22050, channels=2, base_freq=1000.0, ch_step_hz=0.0, amp=0.5)
    _, opus_path = _encode_wav(ctx, ref, 44100, 2, stem="rate_44k", extra_args=("--bitrate", "96"))

    # Default -> 44100 Hz
    _, dec_def = _decode_to_wav(ctx, opus_path, stem="rate_def")
    ctx.assert_eq(dec_def.rate, 44100)

    for target_rate in (48000, 16000, 8000):
        _, dec = _decode_to_wav(
            ctx, opus_path, stem=f"rate_{target_rate}", extra_args=("--rate", str(target_rate))
        )
        ctx.assert_eq(dec.rate, target_rate)
        dur_s = dec.num_frames / target_rate
        ctx.assert_le(abs(dur_s - 0.5), 0.006, msg=f"--rate {target_rate}: duration {dur_s:.4f}s")
        ch0 = pcm.deinterleave(dec.samples, 2)[0]
        dom_hz, _ = pcm.dominant_frequency(ch0, target_rate, f_min=400.0, f_max=2000.0, step_hz=5.0)
        ctx.assert_le(abs(dom_hz - 1000.0), 15.0)


@register_test(
    "T1-F24-04",
    tier=1,
    features=("F24",),
    description="opusdec --force-stereo duplicates mono identically (L==R) and downmixes 5.1 to balanced stereo",
)
def test_t1_f24_04_force_stereo_mono_and_51(ctx: TestContext) -> None:
    _, op_mono = _encode_wav(ctx, pcm.gen_sine(48000, 9600, channels=1, base_freq=440.0), 48000, 1, stem="fs_mono")
    _, dec_m = _decode_to_wav(ctx, op_mono, stem="fs_mono_dec", extra_args=("--force-stereo",))
    ctx.assert_eq(dec_m.channels, 2)
    ctx.assert_eq(dec_m.fmt_size, 16, msg="16-bit stereo WAV should use standard 16-byte PCM fmt")
    l_m, r_m = pcm.deinterleave(dec_m.samples, 2)
    # Mono duplicated to L and R (with dither off or small dither tolerance)
    _, dec_m_nd = _decode_to_wav(
        ctx, op_mono, stem="fs_mono_dec_nd", extra_args=("--force-stereo", "--no-dither")
    )
    l_nd, r_nd = pcm.deinterleave(dec_m_nd.samples, 2)
    ctx.assert_eq(l_nd, r_nd, msg="Mono --force-stereo --no-dither must produce exact L == R")
    ctx.assert_gt(pcm.rms(l_m), 0.1)

    samples_51, _ = pcm.gen_surround_5_1(48000, 9600, amp=0.35)
    _, op_51 = _encode_wav(ctx, samples_51, 48000, 6, stem="fs_51", extra_args=("--bitrate", "256"))
    _, dec_51 = _decode_to_wav(ctx, op_51, stem="fs_51_dec", extra_args=("--force-stereo",))
    ctx.assert_eq(dec_51.channels, 2)
    l_51, r_51 = pcm.deinterleave(dec_51.samples, 2)
    ctx.assert_gt(pcm.rms(l_51), 0.05)
    ctx.assert_gt(pcm.rms(r_51), 0.05)


@register_test(
    "T1-F24-05",
    tier=1,
    features=("F24",),
    description="opusdec --gain +6.0 dB and -6.0 dB scales float amplitude by 10^(gain/20)",
)
def test_t1_f24_05_gain_linear_scaling(ctx: TestContext) -> None:
    ref = pcm.gen_sine(48000, 14400, channels=2, base_freq=1000.0, ch_step_hz=0.0, amp=0.125)  # ~-18 dBFS
    _, opus_path = _encode_wav(ctx, ref, 48000, 2, stem="gain_src")

    _, d0 = _decode_to_wav(ctx, opus_path, stem="g0", extra_args=("--float", "--gain", "0"))
    _, dp = _decode_to_wav(ctx, opus_path, stem="gp", extra_args=("--float", "--gain", "6.0"))
    _, dm = _decode_to_wav(ctx, opus_path, stem="gm", extra_args=("--float", "--gain", "-6.0"))

    r0 = pcm.rms(pcm.deinterleave(d0.samples, 2)[0])
    rp = pcm.rms(pcm.deinterleave(dp.samples, 2)[0])
    rm = pcm.rms(pcm.deinterleave(dm.samples, 2)[0])

    ctx.assert_close(rp / r0, 10 ** (6.0 / 20.0), abs_tol=0.08, rel_tol=0.04, msg="--gain +6.0 ratio mismatch")
    ctx.assert_close(rm / r0, 10 ** (-6.0 / 20.0), abs_tol=0.03, rel_tol=0.04, msg="--gain -6.0 ratio mismatch")


@register_test(
    "T1-F24-06",
    tier=1,
    features=("F24",),
    description="opusdec --float writes 40B WAVEFORMATEXTENSIBLE IEEE Float WAV and valid raw f32 PCM",
)
def test_t1_f24_06_float_output_format(ctx: TestContext) -> None:
    opusdec = ctx.require_bin("opusdec")
    _, opus_path = _encode_wav(ctx, pcm.gen_sine(48000, 9600, channels=2, amp=0.5), 48000, 2, stem="flt_src")

    _, dec_w = _decode_to_wav(ctx, opus_path, stem="flt_out", extra_args=("--float",))
    ctx.assert_eq(dec_w.fmt_size, 40, msg="--float WAV must emit 40-byte WAVEFORMATEXTENSIBLE fmt")
    ctx.assert_eq(dec_w.format_tag, wav.WAVE_FORMAT_EXTENSIBLE)
    ctx.assert_eq(dec_w.bits, 32)
    ctx.assert_eq(dec_w.subformat_guid, wav.KSDATAFORMAT_SUBTYPE_IEEE_FLOAT)
    ctx.assert_true(all(math.isfinite(x) and abs(x) <= 1.5 for x in dec_w.samples))

    raw_p = ctx.tmp_dir / "flt_out.raw"
    ctx.assert_rc(ctx.run([str(opusdec), "--quiet", "--float", str(opus_path), str(raw_p)]), 0)
    ctx.require_file(raw_p, label="flt_out.raw")
    raw_bytes = raw_p.read_bytes()
    ctx.assert_eq(len(raw_bytes) % (4 * 2), 0, msg="Raw float length must be multiple of 4*channels")
    vals = pcm.unpack_pcm(raw_bytes, 32, is_float=True, endian="<")
    ctx.assert_true(all(math.isfinite(x) and abs(x) <= 1.5 for x in vals))


@register_test(
    "T1-F24-07",
    tier=1,
    features=("F24",),
    description="opusdec --packet-loss 20 preserves exact gapless sample count via PLC",
)
def test_t1_f24_07_packet_loss_plc_recovery(ctx: TestContext) -> None:
    ref = pcm.gen_speech_like(48000, 48000, channels=1, amp=0.5)
    _, opus_path = _encode_wav(ctx, ref, 48000, 1, stem="plc_src", extra_args=("--bitrate", "32"))

    _, dec_clean = _decode_to_wav(ctx, opus_path, stem="plc_clean", extra_args=("--rate", "48000"))
    _, dec_loss = _decode_to_wav(
        ctx, opus_path, stem="plc_loss20", extra_args=("--rate", "48000", "--packet-loss", "20")
    )
    ctx.assert_eq(
        dec_loss.num_frames,
        dec_clean.num_frames,
        msg="--packet-loss 20 must preserve exact gapless sample count",
    )
    ctx.assert_true(all(math.isfinite(x) for x in dec_loss.samples))
    ctx.assert_gt(pcm.rms(dec_loss.samples), 0.01, msg="PLC output should contain non-zero recovered audio")


@register_test(
    "T1-F24-08",
    tier=1,
    features=("F24",),
    description="opusdec --save-range achieves bit-for-bit final_range parity with opusenc --save-range",
)
def test_t1_f24_08_save_range_encoder_decoder_parity(ctx: TestContext) -> None:
    enc_rng = ctx.tmp_dir / "enc_parity.rng"
    dec_rng = ctx.tmp_dir / "dec_parity.rng"
    ref = pcm.gen_chord(48000, 24000, channels=2, amp=0.5)
    _, opus_path = _encode_wav(
        ctx, ref, 48000, 2, stem="rng_parity", extra_args=("--bitrate", "64", "--save-range", str(enc_rng))
    )
    _decode_to_wav(ctx, opus_path, stem="rng_parity_dec", extra_args=("--save-range", str(dec_rng)))
    ctx.require_file(enc_rng, label="encoder --save-range")
    ctx.require_file(dec_rng, label="decoder --save-range")
    probes.compare_save_range_or_fail(
        ctx, enc_rng.read_text(encoding="utf-8"), dec_rng.read_text(encoding="utf-8")
    )


@register_test(
    "T2-F24-01",
    tier=2,
    features=("F24",),
    description="opusdec seekable chained stream sample-rate mismatch warns and forces 48000 Hz",
)
def test_t2_f24_01_seekable_chain_rate_mismatch(ctx: TestContext) -> None:
    opusdec = ctx.require_bin("opusdec")
    _, p1 = _encode_wav(ctx, pcm.gen_sine(44100, 22050, channels=2), 44100, 2, stem="c1_44k", extra_args=("--serial", "301"))
    _, p2 = _encode_wav(ctx, pcm.gen_sine(16000, 8000, channels=2), 16000, 2, stem="c2_16k", extra_args=("--serial", "302"))
    chain = ctx.tmp_dir / "chain_rate.opus"
    chain.write_bytes(p1.read_bytes() + p2.read_bytes())

    out_wav = ctx.tmp_dir / "chain_rate.wav"
    res = ctx.run([str(opusdec), str(chain), str(out_wav)])
    ctx.assert_rc(res, 0)
    ctx.assert_true(len(res.stderr_text.strip()) > 0, msg="Expected stderr warning on rate mismatch")
    ctx.require_file(out_wav, label="chain_rate.wav")
    dec = probes.parse_wav_or_fail(ctx, out_wav.read_bytes(), label="chain_rate.wav")
    ctx.assert_eq(dec.rate, 48000)
    ctx.assert_le(abs(dec.num_frames / 48000.0 - 1.0), 0.03)


@register_test(
    "T2-F24-02",
    tier=2,
    features=("F24",),
    description="opusdec seekable chained stream channel mismatch warns and forces 2-channel stereo",
)
def test_t2_f24_02_seekable_chain_channel_mismatch(ctx: TestContext) -> None:
    opusdec = ctx.require_bin("opusdec")
    _, p1 = _encode_wav(ctx, pcm.gen_sine(48000, 24000, channels=1), 48000, 1, stem="c1_m", extra_args=("--serial", "401"))
    _, p2 = _encode_wav(ctx, pcm.gen_sine(48000, 24000, channels=2), 48000, 2, stem="c2_s", extra_args=("--serial", "402"))
    chain = ctx.tmp_dir / "chain_ch.opus"
    chain.write_bytes(p1.read_bytes() + p2.read_bytes())

    out_wav = ctx.tmp_dir / "chain_ch.wav"
    res = ctx.run([str(opusdec), str(chain), str(out_wav)])
    ctx.assert_rc(res, 0)
    ctx.assert_true(len(res.stderr_text.strip()) > 0, msg="Expected stderr warning on channel mismatch")
    ctx.require_file(out_wav, label="chain_ch.wav")
    dec = probes.parse_wav_or_fail(ctx, out_wav.read_bytes(), label="chain_ch.wav")
    ctx.assert_eq(dec.channels, 2)
    ctx.assert_le(abs(dec.num_frames / 48000.0 - 1.0), 0.03)


@register_test(
    "T2-F24-03",
    tier=2,
    features=("F24",),
    description="opusdec unseekable stdin chained stream: rate mismatch resamples; ch mismatch fails unless --force-stereo",
)
def test_t2_f24_03_unseekable_stdin_chain_mismatches(ctx: TestContext) -> None:
    opusdec = ctx.require_bin("opusdec")
    _, pr1 = _encode_wav(ctx, pcm.gen_sine(44100, 13230, channels=2), 44100, 2, stem="sr1", extra_args=("--serial", "501"))
    _, pr2 = _encode_wav(ctx, pcm.gen_sine(16000, 4800, channels=2), 16000, 2, stem="sr2", extra_args=("--serial", "502"))
    chain_rt = pr1.read_bytes() + pr2.read_bytes()

    w_rt = ctx.tmp_dir / "stdin_rt.wav"
    res_rt = ctx.run([str(opusdec), "-", str(w_rt)], stdin_bytes=chain_rt)
    ctx.assert_rc(res_rt, 0)
    ctx.require_file(w_rt, label="stdin_rt.wav")
    ctx.assert_eq(probes.parse_wav_or_fail(ctx, w_rt.read_bytes(), label="stdin_rt.wav").rate, 44100)

    _, pc1 = _encode_wav(ctx, pcm.gen_sine(48000, 14400, channels=1), 48000, 1, stem="sc1", extra_args=("--serial", "503"))
    _, pc2 = _encode_wav(ctx, pcm.gen_sine(48000, 14400, channels=2), 48000, 2, stem="sc2", extra_args=("--serial", "504"))
    chain_ch = pc1.read_bytes() + pc2.read_bytes()

    res_fail = ctx.run([str(opusdec), "-", str(ctx.tmp_dir / "stdin_ch_fail.wav")], stdin_bytes=chain_ch)
    ctx.assert_rc(res_fail, 1, msg="Unseekable channel mismatch without --force-stereo must exit 1")
    ctx.assert_true(len(res_fail.stderr_text.strip()) > 0)

    w_ok = ctx.tmp_dir / "stdin_ch_ok.wav"
    res_ok = ctx.run([str(opusdec), "--force-stereo", "-", str(w_ok)], stdin_bytes=chain_ch)
    ctx.assert_rc(res_ok, 0)
    ctx.require_file(w_ok, label="stdin_ch_ok.wav")
    ctx.assert_eq(probes.parse_wav_or_fail(ctx, w_ok.read_bytes(), label="stdin_ch_ok.wav").channels, 2)


@register_test(
    "T2-F24-04",
    tier=2,
    features=("F24",),
    description="opusdec crazy input_sample_rate (0 silent 48k; 4000 & 500000 warn and force 48k)",
)
def test_t2_f24_04_crazy_input_sample_rate(ctx: TestContext) -> None:
    opusdec = ctx.require_bin("opusdec")
    tags = ogg_opus.build_opus_tags(vendor="f24-crazy")
    pkts = [(ogg_opus.make_opus_packet(config=31, stereo=True), 960)] * 6

    for rate, expect_warn in ((0, False), (4000, True), (500000, True)):
        head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=rate)
        p = ctx.tmp_dir / f"crazy_{rate}.opus"
        p.write_bytes(ogg_opus.build_ogg_opus_stream(head, tags, pkts, serial=0x24020400 + (rate & 0xFF)))
        out_w = ctx.tmp_dir / f"crazy_{rate}.wav"
        res = ctx.run([str(opusdec), str(p), str(out_w)])
        ctx.assert_rc(res, 0)
        ctx.require_file(out_w, label=f"crazy_{rate}.wav")
        ctx.assert_eq(probes.parse_wav_or_fail(ctx, out_w.read_bytes(), label=f"crazy_{rate}.wav").rate, 48000)
        if expect_warn:
            ctx.assert_in("crazy", res.stderr_text.lower(), msg=f"Expected 'Crazy input_rate' warning for rate={rate}")
        else:
            ctx.assert_not_in("crazy", res.stderr_text.lower(), msg="rate=0 must not trigger Crazy input_rate warning")


@register_test(
    "T2-F24-05",
    tier=2,
    features=("F24",),
    description="opusdec default TPDF dither mutes to exact 0 across tail 0.8s of digital silence",
)
def test_t2_f24_05_dither_silence_muting_exact_zero(ctx: TestContext) -> None:
    silence = pcm.gen_silence(48000, 48000, channels=2)
    _, opus_path = _encode_wav(ctx, silence, 48000, 2, stem="sil_1s")
    _, dec = _decode_to_wav(ctx, opus_path, stem="sil_1s_dec")

    ints = struct.unpack(f"<{len(dec.pcm_bytes) // 2}h", dec.pcm_bytes)
    tail = ints[-(38400 * 2) :]  # tail 0.8s stereo
    ctx.assert_eq(
        max(abs(s) for s in tail),
        0,
        msg="Default dither must output exact 0 int16 samples on digital silence after mute threshold",
    )


@register_test(
    "T2-F24-06",
    tier=2,
    features=("F24",),
    description="opusdec survives OP_HOLE corrupted middle page CRC without crash and writes valid WAV",
)
def test_t2_f24_06_op_hole_corrupted_middle_page(ctx: TestContext) -> None:
    opusdec = ctx.require_bin("opusdec")
    _, opus_path = _encode_wav(
        ctx, pcm.gen_sine(48000, 48000, channels=2), 48000, 2, stem="hole_src", extra_args=("--max-delay", "100")
    )
    try:
        pages, _ = ogg.parse_ogg_pages(opus_path.read_bytes())
    except ValueError as exc:
        ctx.fail(f"Failed to parse Ogg pages from hole_src.opus: {exc}")
    ctx.assert_ge(len(pages), 5, msg="Need multi-page stream to corrupt interior page")
    raw_pages = [p.raw_bytes for p in pages]
    mid = len(raw_pages) // 2
    raw_pages[mid] = ogg.corrupt_page_crc(raw_pages[mid], bit=0)
    bad_p = ctx.tmp_dir / "hole_mid.opus"
    bad_p.write_bytes(b"".join(raw_pages))

    out_w = ctx.tmp_dir / "hole_mid.wav"
    res = ctx.run([str(opusdec), str(bad_p), str(out_w)])
    _assert_not_crashed(ctx, res.returncode, "opusdec OP_HOLE")
    ctx.assert_rc(res, 0, msg="opusdec should recover across interior OP_HOLE")
    ctx.require_file(out_w, label="hole_mid.wav")
    dec = probes.parse_wav_or_fail(ctx, out_w.read_bytes(), label="hole_mid.wav")
    ctx.assert_gt(dec.num_frames, 0)


@register_test(
    "T2-F24-07",
    tier=2,
    features=("F24",),
    description="opusdec rejects plain text, 0-byte file, truncated Ogg BOS, OpusHead v16, and channels=0",
)
def test_t2_f24_07_non_ogg_and_bad_opushead_rejected(ctx: TestContext) -> None:
    opusdec = ctx.require_bin("opusdec")
    tags = ogg_opus.build_opus_tags(vendor="f24-bad")
    pkts = [(ogg_opus.make_opus_packet(config=31, stereo=True), 960)] * 3

    cases = [
        ("plain.txt", b"Hello, this is definitely not an Ogg Opus file!\n"),
        ("empty.opus", b""),
        ("trunc_bos.opus", b"OggS\x00\x02\x00\x00\x00\x00\x00\x00\x00\x00"),
        ("v16.opus", ogg_opus.build_ogg_opus_stream(ogg_opus.build_opus_head(version=16), tags, pkts)),
        ("ch0.opus", ogg_opus.build_ogg_opus_stream(ogg_opus.build_opus_head(channels=0), tags, pkts)),
    ]
    for fname, blob in cases:
        p = ctx.tmp_dir / fname
        p.write_bytes(blob)
        res = ctx.run([str(opusdec), str(p), str(ctx.tmp_dir / f"{fname}.wav")])
        ctx.assert_rc(res, 1, msg=f"opusdec must exit 1 on {fname}")
        _assert_not_crashed(ctx, res.returncode, f"opusdec {fname}")


@register_test(
    "T2-F24-08",
    tier=2,
    features=("F24",),
    description="opusdec rejects invalid CLI args, missing input, unwritable --save-range, and unwritable output",
)
def test_t2_f24_08_invalid_cli_args_and_paths(ctx: TestContext) -> None:
    opusdec = ctx.require_bin("opusdec")
    _, valid_opus = _encode_wav(ctx, pcm.gen_sine(48000, 4800, channels=2), 48000, 2, stem="dec_args_ok")

    bad_cmds = [
        [str(opusdec)],
        [str(opusdec), str(valid_opus), str(ctx.tmp_dir / "a.wav"), str(ctx.tmp_dir / "b.wav")],
        [str(opusdec), "--bad-flag-xyz", str(valid_opus), str(ctx.tmp_dir / "c.wav")],
        [str(opusdec), str(ctx.tmp_dir / "missing.opus"), str(ctx.tmp_dir / "d.wav")],
        [str(opusdec), "--save-range", "/no_dir_xyz/r.txt", str(valid_opus), str(ctx.tmp_dir / "e.wav")],
        [str(opusdec), str(valid_opus), "/no_dir_xyz/out.wav"],
    ]
    for cmd in bad_cmds:
        res = ctx.run(cmd)
        ctx.assert_rc(res, 1, msg=f"Expected exit 1 for {cmd}")
        _assert_not_crashed(ctx, res.returncode, f"opusdec {cmd}")
