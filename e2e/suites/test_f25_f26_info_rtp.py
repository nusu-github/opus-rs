"""Opaque-box E2E tests for Feature Areas F25–F26:
- F25: opusinfo CLI (full xiph/opus-tools@41105874 parity: stdout routing, flawed exit=1 even under -qq,
       hard-CBR detection, Families 0/1/2/3/255 + Family-3 matrix, UTF-8/Picture/granule/end-trim/5s delay)
- F26: opusrtp CLI (full xiph/opus-tools@41105874 parity: live UDP/RTP transmit on ephemeral loopback ports,
       --extract across DLT_EN10MB/802.1Q/IPv6/DLT_NULL/DLT_LINUX_SLL, CSRC/X/P stripping, adversarial PCAP/RTP)

Total: 29 tests (F25: 7+9, F26: 6+7).
Strictly Python 3.12+ standard library only.
"""

from __future__ import annotations

import re
import struct
from pathlib import Path

from e2e.lib import images, ogg, ogg_opus, pcm, probes, rtp_pcap, wav
from e2e.lib.harness import TestContext, register_test


# ======================================================================
# Local Helpers
# ======================================================================


def _assert_not_crashed(ctx: TestContext, rc: int, label: str = "") -> None:
    ctx.assert_true(rc >= 0, msg=f"{label}: process killed by signal {-rc}")


def _encode_wav(
    ctx: TestContext,
    samples: list[float],
    rate: int,
    channels: int,
    *,
    stem: str,
    extra_args: tuple[str, ...] = (),
) -> Path:
    opusenc = ctx.require_bin("opusenc")
    wav_p = ctx.tmp_dir / f"{stem}.wav"
    opus_p = ctx.tmp_dir / f"{stem}.opus"
    wav_p.write_bytes(wav.make_wav(samples, rate, channels))
    res = ctx.run([str(opusenc), "--quiet", *extra_args, str(wav_p), str(opus_p)])
    ctx.assert_rc(res, 0, msg=f"opusenc failed for {stem}")
    ctx.require_file(opus_p, label=f"{stem}.opus")
    return opus_p


def _valid_audio_packets(count: int = 8, *, stereo: bool = True, config: int = 31) -> list[tuple[bytes, int]]:
    dur = ogg_opus.opus_toc_frame_samples_48k(config)
    pkt = ogg_opus.make_opus_packet(config=config, stereo=stereo)
    return [(pkt, dur) for _ in range(count)]


# ======================================================================
# Feature Area F25: opusinfo CLI — 7 Tier 1 + 9 Tier 2 = 16 tests
# ======================================================================


@register_test(
    "T1-F25-01",
    tier=1,
    features=("F25",),
    description="opusinfo -h, -V, default, -v, -q, and -qq output routing and exit codes on valid stream",
)
def test_t1_f25_01_help_version_and_verbosity(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")

    for flag in ("-h", "-V"):
        res = ctx.run([str(opusinfo), flag])
        ctx.assert_rc(res, 0, msg=f"opusinfo {flag} must exit 0")
        ctx.assert_true(len(res.stdout_text.strip()) > 0, msg=f"opusinfo {flag} produced empty stdout")

    opus_p = _encode_wav(ctx, pcm.gen_sine(48000, 14400, channels=2), 48000, 2, stem="info_v")

    for args in ([str(opus_p)], ["-v", str(opus_p)]):
        res = ctx.run([str(opusinfo), *args])
        ctx.assert_rc(res, 0, msg=f"opusinfo {args} failed on valid stream")
        out = res.stdout_text
        for token in ("Opus stream 1:", "Pre-skip:", "Channels:", "Playback length:", "Average bitrate:"):
            ctx.assert_in(token, out, msg=f"Missing {token!r} in opusinfo stdout")

    for q_flag in ("-q", "-qq"):
        res_q = ctx.run([str(opusinfo), q_flag, str(opus_p)])
        ctx.assert_rc(res_q, 0, msg=f"opusinfo {q_flag} must exit 0 on valid stream")
        ctx.assert_eq(res_q.stdout_text.strip(), "", msg=f"opusinfo {q_flag} must suppress info on valid stream")


@register_test(
    "T1-F25-02",
    tier=1,
    features=("F25",),
    description="opusinfo multi-file inspection and 2-link chained stream reporting",
)
def test_t1_f25_02_multifile_and_chained(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    a = _encode_wav(ctx, pcm.gen_sine(48000, 9600, channels=2), 48000, 2, stem="info_a", extra_args=("--serial", "101"))
    b = _encode_wav(ctx, pcm.gen_sine(48000, 9600, channels=2), 48000, 2, stem="info_b", extra_args=("--serial", "202"))

    res_multi = ctx.run([str(opusinfo), str(a), str(b)])
    ctx.assert_rc(res_multi, 0)
    ctx.assert_in("info_a.opus", res_multi.stdout_text)
    ctx.assert_in("info_b.opus", res_multi.stdout_text)

    chained = ctx.tmp_dir / "info_chained.opus"
    chained.write_bytes(a.read_bytes() + b.read_bytes())
    res_ch = ctx.run([str(opusinfo), str(chained)])
    ctx.assert_rc(res_ch, 0)
    out = res_ch.stdout_text
    ctx.assert_in("New logical stream (#1", out)
    ctx.assert_in("Logical stream 1 ended", out)
    ctx.assert_in("New logical stream (#2", out)
    ctx.assert_in("Logical stream 2 ended", out)


@register_test(
    "T1-F25-03",
    tier=1,
    features=("F25",),
    description="opusinfo hard-CBR detection prints '(hard-CBR)' on Average bitrate line vs VBR",
)
def test_t1_f25_03_hard_cbr_detection_vs_vbr(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    ref = pcm.gen_chord(48000, 48000, channels=2, amp=0.5)

    p_cbr = _encode_wav(ctx, ref, 48000, 2, stem="info_cbr", extra_args=("--hard-cbr", "--bitrate", "64"))
    p_vbr = _encode_wav(ctx, ref, 48000, 2, stem="info_vbr", extra_args=("--vbr", "--bitrate", "64"))

    res_cbr = ctx.run([str(opusinfo), str(p_cbr)])
    ctx.assert_rc(res_cbr, 0)
    avg_lines_cbr = [ln for ln in res_cbr.stdout_text.splitlines() if "Average bitrate:" in ln]
    ctx.assert_ge(len(avg_lines_cbr), 1, msg="Missing Average bitrate: line")
    ctx.assert_in("(hard-CBR)", avg_lines_cbr[0], msg=f"Expected '(hard-CBR)' on line: {avg_lines_cbr[0]!r}")

    res_vbr = ctx.run([str(opusinfo), str(p_vbr)])
    ctx.assert_rc(res_vbr, 0)
    ctx.assert_not_in("(hard-CBR)", res_vbr.stdout_text, msg="VBR stream must NOT report '(hard-CBR)'")


@register_test(
    "T1-F25-04",
    tier=1,
    features=("F25",),
    description="opusinfo reports Channel Mapping Families 0, 1, 2, 3 (with Q15 Demixing Matrix), and 255",
)
def test_t1_f25_04_mapping_families_and_family3_matrix(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    tags = ogg_opus.build_opus_tags(vendor="f25-fam")

    # Family 0 (stereo)
    h0 = ogg_opus.build_opus_head(channels=2, mapping_family=0)
    p0 = ctx.tmp_dir / "f0.opus"
    p0.write_bytes(ogg_opus.build_ogg_opus_stream(h0, tags, _valid_audio_packets(4), serial=0x25010400))
    r0 = ctx.run([str(opusinfo), str(p0)])
    ctx.assert_rc(r0, 0)
    ctx.assert_in("Channels: 2", r0.stdout_text)

    # Family 1 (5.1)
    h1 = ogg_opus.build_opus_head(
        channels=6, mapping_family=1, stream_count=4, coupled_count=2, channel_mapping=(0, 4, 1, 2, 3, 5)
    )
    p1 = ctx.tmp_dir / "f1.opus"
    p1.write_bytes(
        ogg_opus.build_ogg_opus_stream(h1, tags, [(ogg_opus.make_multistream_opus_packet(4, 2), 960)] * 4, serial=0x25010401)
    )
    r1 = ctx.run([str(opusinfo), str(p1)])
    ctx.assert_rc(r1, 0)
    ctx.assert_in("Channel Mapping Family: 1", r1.stdout_text)
    ctx.assert_in("Map:", r1.stdout_text)

    # Family 2 (25ch ambix)
    h2 = ogg_opus.build_opus_head(
        channels=25, mapping_family=2, stream_count=25, coupled_count=0, channel_mapping=tuple(range(25))
    )
    p2 = ctx.tmp_dir / "f2.opus"
    p2.write_bytes(
        ogg_opus.build_ogg_opus_stream(h2, tags, [(ogg_opus.make_multistream_opus_packet(25, 0), 960)] * 4, serial=0x25010402)
    )
    r2 = ctx.run([str(opusinfo), str(p2)])
    ctx.assert_rc(r2, 0)
    ctx.assert_in("Channel Mapping Family: 2", r2.stdout_text)

    # Family 3 (4ch FOA ambix with custom recognizable Q15 demix matrix)
    mat = [
        32767, 0, 0, 0,
        0, 16384, -100, 0,
        0, 200, 32767, 0,
        0, 0, 0, -32768,
    ]
    h3 = ogg_opus.build_opus_head(
        channels=4, mapping_family=3, stream_count=2, coupled_count=2, demix_matrix=mat
    )
    p3 = ctx.tmp_dir / "f3.opus"
    p3.write_bytes(
        ogg_opus.build_ogg_opus_stream(h3, tags, [(ogg_opus.make_multistream_opus_packet(2, 2), 960)] * 4, serial=0x25010403)
    )
    r3 = ctx.run([str(opusinfo), str(p3)])
    ctx.assert_rc(r3, 0)
    ctx.assert_in("Channel Mapping Family: 3", r3.stdout_text)
    ctx.assert_in("Demixing Matrix [4x4]:", r3.stdout_text)
    for val in ("32767", "16384", "-100", "200", "-32768"):
        ctx.assert_in(val, r3.stdout_text, msg=f"Missing Q15 matrix entry {val} in opusinfo output")

    # Family 255 (4ch discrete)
    h255 = ogg_opus.build_opus_head(
        channels=4, mapping_family=255, stream_count=4, coupled_count=0, channel_mapping=(0, 1, 2, 3)
    )
    p255 = ctx.tmp_dir / "f255.opus"
    p255.write_bytes(
        ogg_opus.build_ogg_opus_stream(h255, tags, [(ogg_opus.make_multistream_opus_packet(4, 0), 960)] * 4, serial=0x250104FF)
    )
    r255 = ctx.run([str(opusinfo), str(p255)])
    ctx.assert_rc(r255, 0)
    ctx.assert_in("Channel Mapping Family: 255", r255.stdout_text)


@register_test(
    "T1-F25-05",
    tier=1,
    features=("F25",),
    description="opusinfo validates UTF-8 comments, R128 tags, and PNG/JPEG METADATA_BLOCK_PICTURE with exit 0",
)
def test_t1_f25_05_utf8_r128_and_picture_validation(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    png32 = images.make_png_32x32()
    jpg64 = images.make_jpeg(64, 48, components=3)

    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags = ogg_opus.build_opus_tags(
        vendor="f25-utf8-pic",
        comments=(
            "TITLE=日本語テスト 🎵",
            "R128_TRACK_GAIN=-512",
            ogg_opus.make_picture_comment(1, "image/png", "Icon", 32, 32, 24, 0, png32),
            ogg_opus.make_picture_comment(3, "image/jpeg", "Front", 64, 48, 24, 0, jpg64),
        ),
    )
    p = ctx.tmp_dir / "utf8_pic.opus"
    p.write_bytes(ogg_opus.build_ogg_opus_stream(head, tags, _valid_audio_packets(6)))

    res = ctx.run([str(opusinfo), str(p)])
    ctx.assert_rc(res, 0, msg="opusinfo must exit 0 on valid UTF-8, R128, and pictures")
    out = res.stdout_text
    ctx.assert_in("User comments section follows:", out)
    ctx.assert_in("日本語テスト 🎵", out)
    ctx.assert_in("image/png", out)
    ctx.assert_in("32x32", out)
    ctx.assert_in("image/jpeg", out)
    ctx.assert_in("64x48", out)


@register_test(
    "T1-F25-06",
    tier=1,
    features=("F25",),
    description="opusinfo accurately computes Playback length (2.000s), Pre-skip, Total data length & overhead %",
)
def test_t1_f25_06_statistics_accuracy(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opus_p = _encode_wav(ctx, pcm.gen_sine(48000, 96000, channels=1, base_freq=440.0), 48000, 1, stem="stats_2s")
    st = probes.parse_ogg_opus_or_fail(ctx, opus_p.read_bytes(), label="stats_2s.opus")[0]
    file_size = opus_p.stat().st_size

    res = ctx.run([str(opusinfo), str(opus_p)])
    ctx.assert_rc(res, 0)
    out = res.stdout_text

    # Playback length: 0m:02.000s (±2 ms)
    m_len = re.search(r"Playback length:\s*(\d+)m:(\d+(?:\.\d+)?)s", out)
    ctx.assert_true(m_len is not None, msg=f"Could not find Playback length in:\n{out}")
    assert m_len is not None
    secs = int(m_len.group(1)) * 60.0 + float(m_len.group(2))
    ctx.assert_le(abs(secs - 2.0), 0.002, msg=f"Playback length {secs:.4f}s differs from 2.000s")

    # Pre-skip matches OpusHead.pre_skip (>= 120)
    ctx.assert_ge(st.head.pre_skip, 120)
    ctx.assert_in(f"Pre-skip: {st.head.pre_skip}", out)

    # Total data length equals exact file size
    ctx.assert_in(f"Total data length: {file_size}", out)

    # Overhead % in (0, 100)
    m_ov = re.search(r"(\d+(?:\.\d+)?)%\s*overhead", out)
    ctx.assert_true(m_ov is not None, msg=f"Missing overhead % in:\n{out}")
    assert m_ov is not None
    ov = float(m_ov.group(1))
    ctx.assert_gt(ov, 0.0)
    ctx.assert_lt(ov, 100.0)


@register_test(
    "T1-F25-07",
    tier=1,
    features=("F25",),
    description="opusinfo prints informational note for serial 0 and 0xFFFFFFFF and exits 0 (not flawed)",
)
def test_t1_f25_07_edge_serials_informational_note(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags = ogg_opus.build_opus_tags(vendor="f25-serial-edge")

    for serial, label, serial_re in (
        (0x00000000, "zero", r"(?:\b00000000\b|\bserial(?:\s+number)?\s*[:=]?\s*0(?![0-9a-f]))"),
        (0xFFFFFFFF, "max", r"(?:\bffffffff\b|\b4294967295\b|\bserial(?:\s+number)?\s*[:=]?\s*-1\b)"),
    ):
        p = ctx.tmp_dir / f"ser_{label}.opus"
        p.write_bytes(ogg_opus.build_ogg_opus_stream(head, tags, _valid_audio_packets(4), serial=serial))
        res = ctx.run([str(opusinfo), str(p)])
        ctx.assert_rc(res, 0, msg=f"Serial {label} is legal RFC 3533 and must exit 0 (not flawed)")
        out_low = res.stdout_text.lower()
        ctx.assert_in("serial", out_low)
        ctx.assert_true(
            re.search(serial_re, out_low) is not None,
            msg=f"Serial {label}: expected serial 0x{serial:08x} ({serial}) in opusinfo output, got:\n{res.stdout_text}",
        )
        ctx.assert_true(
            ("note:" in out_low or "legal" in out_low or "problems" in out_low),
            msg=f"Serial {label}: expected informational note for edge serial in opusinfo output, got:\n{res.stdout_text}",
        )
        ctx.assert_not_in("warning:", out_low, msg=f"Serial {label}: legal edge serial must not emit WARNING:")
        ctx.assert_not_in("error:", out_low, msg=f"Serial {label}: legal edge serial must not emit ERROR:")


@register_test(
    "T2-F25-01",
    tier=2,
    features=("F25",),
    description="opusinfo exits 1 on warning-only flawed stream across default, -q, AND -qq (even when -qq suppresses text)",
)
def test_t2_f25_01_quiet_flags_exit_1_on_flawed_stream(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    # pre_skip = 0 triggers WARNING only (not ERROR), setting flawed = 1
    head = ogg_opus.build_opus_head(channels=2, pre_skip=0, input_sample_rate=48000)
    tags = ogg_opus.build_opus_tags(vendor="f25-warn-only")
    p = ctx.tmp_dir / "warn_only.opus"
    p.write_bytes(ogg_opus.build_ogg_opus_stream(head, tags, _valid_audio_packets(6)))

    r_def = ctx.run([str(opusinfo), str(p)])
    ctx.assert_rc(r_def, 1, msg="Default opusinfo must exit 1 on warning-only stream")
    ctx.assert_in("WARNING:", r_def.stdout_text)

    r_q = ctx.run([str(opusinfo), "-q", str(p)])
    ctx.assert_rc(r_q, 1, msg="opusinfo -q must exit 1 on warning-only stream")
    ctx.assert_in("WARNING:", r_q.stdout_text)

    r_qq = ctx.run([str(opusinfo), "-qq", str(p)])
    ctx.assert_rc(r_qq, 1, msg="opusinfo -qq MUST STILL exit 1 on warning-only flawed stream!")
    ctx.assert_eq(r_qq.stdout_text.strip(), "", msg="opusinfo -qq must suppress WARNING text on stdout")


@register_test(
    "T2-F25-02",
    tier=2,
    features=("F25",),
    description="opusinfo flags invalid UTF-8, tag missing '=', and control char in tag name with exit 1",
)
def test_t2_f25_02_invalid_utf8_and_tag_names(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)

    cases = [
        ("bad_utf8_fffe", b"TITLE=\xff\xfe"),
        ("bad_utf8_overlong", b"TITLE=\xc0\xaf"),
        ("missing_eq", b"NO_EQUALS_SIGN"),
        ("ctrl_in_name", b"BAD\x07TAG=value"),
    ]
    for label, entry in cases:
        tags = ogg_opus.build_opus_tags(vendor="f25-bad-tags", raw_comment_entries=(entry,))
        p = ctx.tmp_dir / f"{label}.opus"
        p.write_bytes(ogg_opus.build_ogg_opus_stream(head, tags, _valid_audio_packets(4)))
        res = ctx.run([str(opusinfo), str(p)])
        ctx.assert_rc(res, 1, msg=f"opusinfo must exit 1 for {label}")
        ctx.assert_in("WARNING:", res.stdout_text)


@register_test(
    "T2-F25-03",
    tier=2,
    features=("F25",),
    description="opusinfo flags malformed METADATA_BLOCK_PICTURE (bad b64, type 21, dup type 1, 16x16 icon, dim mismatch)",
)
def test_t2_f25_03_malformed_picture_checks(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    png32 = images.make_png_32x32()
    png16 = images.make_png(16, 16)

    cases = [
        ("bad_b64", ("METADATA_BLOCK_PICTURE=***not-base64***",)),
        ("type_21", (ogg_opus.make_picture_comment(21, "image/png", "Bad", 32, 32, 24, 0, png32),)),
        (
            "dup_type1",
            (
                ogg_opus.make_picture_comment(1, "image/png", "I1", 32, 32, 24, 0, png32),
                ogg_opus.make_picture_comment(1, "image/png", "I2", 32, 32, 24, 0, png32),
            ),
        ),
        ("icon_16x16", (ogg_opus.make_picture_comment(1, "image/png", "Small", 16, 16, 24, 0, png16),)),
        ("dim_mismatch", (ogg_opus.make_picture_comment(3, "image/png", "WrongDim", 64, 64, 24, 0, png32),)),
    ]
    for label, cmts in cases:
        tags = ogg_opus.build_opus_tags(vendor="f25-bad-pic", comments=cmts)
        p = ctx.tmp_dir / f"f25_pic_{label}.opus"
        p.write_bytes(ogg_opus.build_ogg_opus_stream(head, tags, _valid_audio_packets(4)))
        res = ctx.run([str(opusinfo), str(p)])
        ctx.assert_rc(res, 1, msg=f"opusinfo must exit 1 on malformed picture {label}")
        ctx.assert_true(
            "WARNING:" in res.stdout_text or "ERROR:" in res.stdout_text,
            msg=f"Expected picture warning/error on stdout for {label}",
        )


@register_test(
    "T2-F25-04",
    tier=2,
    features=("F25",),
    description="opusinfo detects all 5 granule violations (decreasing, neg start, ahead, >0 on 0-pkt, negative duration)",
)
def test_t2_f25_04_granule_violations(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags = ogg_opus.build_opus_tags(vendor="f25-gp")
    pkt = ogg_opus.make_opus_packet(config=31, stereo=True)

    # (a) Decreasing granule (page 3 < page 2)
    ba = ogg.OggStreamBuilder(serial=0x25020401)
    ba.add_packet(head, 0, flush_after=True)
    ba.add_packet(tags, 0, flush_after=True)
    ba.add_packet(pkt, 960)
    ba.add_packet(pkt, 1920, flush_after=True)
    ba.add_packet(pkt, 960, flush_after=True, eos=True)
    pa = ctx.tmp_dir / "gp_decr.opus"
    pa.write_bytes(ba.to_bytes())
    ra = ctx.run([str(opusinfo), str(pa)])
    ctx.assert_rc(ra, 1)
    ctx.assert_in("WARNING:", ra.stdout_text)

    # (b) Non-EOS first audio page gp < page_samples (2 pkts = 1920, gp = 500)
    bb = ogg.OggStreamBuilder(serial=0x25020402)
    bb.add_packet(head, 0, flush_after=True)
    bb.add_packet(tags, 0, flush_after=True)
    bb.add_packet(pkt, 500)
    bb.add_packet(pkt, 500, flush_after=True)
    bb.add_packet(pkt, 2880, flush_after=True, eos=True)
    pb = ctx.tmp_dir / "gp_negstart.opus"
    pb.write_bytes(bb.to_bytes())
    rb = ctx.run([str(opusinfo), str(pb)])
    ctx.assert_rc(rb, 1)
    ctx.assert_in("WARNING:", rb.stdout_text)

    # (c) Granule jumps ahead of decoded sample count
    bc = ogg.OggStreamBuilder(serial=0x25020403)
    bc.add_packet(head, 0, flush_after=True)
    bc.add_packet(tags, 0, flush_after=True)
    bc.add_packet(pkt, 960, flush_after=True)
    bc.add_packet(pkt, 9600, flush_after=True, eos=True)
    pc = ctx.tmp_dir / "gp_ahead.opus"
    pc.write_bytes(bc.to_bytes())
    rc = ctx.run([str(opusinfo), str(pc)])
    ctx.assert_rc(rc, 1)
    ctx.assert_in("WARNING:", rc.stdout_text)

    # (d) Positive granule on continuation page with 0 completed packets
    p0 = ogg.build_ogg_page(head, ogg.encode_lacing(len(head)), 0x25020404, 0, 0, ogg.OGG_FLAG_BOS)
    p1 = ogg.build_ogg_page(tags, ogg.encode_lacing(len(tags)), 0x25020404, 1, 0, 0)
    p2 = ogg.make_nonzero_granule_continuation_page(0x25020404, 2, granule=960, flags=0)
    p3 = ogg.build_ogg_page(pkt, ogg.encode_lacing(len(pkt)), 0x25020404, 3, 1920, ogg.OGG_FLAG_CONTINUATION | ogg.OGG_FLAG_EOS)
    pd = ctx.tmp_dir / "gp_zero_pkt.opus"
    pd.write_bytes(p0 + p1 + p2 + p3)
    rd = ctx.run([str(opusinfo), str(pd)])
    ctx.assert_rc(rd, 1)
    ctx.assert_true("WARNING:" in rd.stdout_text or "ERROR:" in rd.stdout_text)

    # (e) Negative duration (last_gp - first_gp < pre_skip): ERROR even under -qq!
    pe = ctx.tmp_dir / "gp_negdur.opus"
    pe.write_bytes(
        ogg_opus.build_ogg_opus_stream(
            head, tags, _valid_audio_packets(1), serial=0x25020405, override_eos_granule=200, single_audio_page_eos=True
        )
    )
    re_qq = ctx.run([str(opusinfo), "-qq", str(pe)])
    ctx.assert_rc(re_qq, 1)
    ctx.assert_in("ERROR:", re_qq.stdout_text, msg="Negative duration ERROR must still print under -qq")


@register_test(
    "T2-F25-05",
    tier=2,
    features=("F25",),
    description="opusinfo end-trimming: >1 packet emits WARNING, >1 page emits ERROR",
)
def test_t2_f25_05_end_trimming_warning_vs_error(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags = ogg_opus.build_opus_tags(vendor="f25-trim")

    # (a) EOS page has 3 packets (2880 samples), trimmed by 1500 (> 1 packet of 960) -> WARNING
    p_warn = ctx.tmp_dir / "trim_gt_1pkt.opus"
    p_warn.write_bytes(
        ogg_opus.build_ogg_opus_stream(head, tags, _valid_audio_packets(6), serial=0x25020501, packets_per_page=3, end_trim_samples=1500)
    )
    rw = ctx.run([str(opusinfo), str(p_warn)])
    ctx.assert_rc(rw, 1)
    ctx.assert_in("WARNING:", rw.stdout_text)
    ctx.assert_in("end trimming", rw.stdout_text.lower())

    # (b) > 1 page trimmed (2 pages of 3 pkts = 5760, trimmed by 4000 > last page 2880) -> ERROR
    p_err = ctx.tmp_dir / "trim_gt_1page.opus"
    p_err.write_bytes(
        ogg_opus.build_ogg_opus_stream(head, tags, _valid_audio_packets(6), serial=0x25020502, packets_per_page=3, end_trim_samples=4000)
    )
    re_res = ctx.run([str(opusinfo), str(p_err)])
    ctx.assert_rc(re_res, 1)
    ctx.assert_in("ERROR:", re_res.stdout_text)
    ctx.assert_in("end trimming", re_res.stdout_text.lower())


@register_test(
    "T2-F25-06",
    tier=2,
    features=("F25",),
    description="opusinfo emits high muxing delay WARNING when a single page holds >= 240000 samples (5.0s)",
)
def test_t2_f25_06_high_muxing_delay_5s_warning(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags = ogg_opus.build_opus_tags(vendor="f25-5s-delay")
    p = ctx.tmp_dir / "delay_5s.opus"
    p.write_bytes(
        ogg_opus.build_ogg_opus_stream(head, tags, _valid_audio_packets(250), serial=0x25020600, single_audio_page_eos=True)
    )
    res = ctx.run([str(opusinfo), str(p)])
    ctx.assert_rc(res, 1)
    ctx.assert_in("WARNING:", res.stdout_text)
    ctx.assert_in("muxing delay", res.stdout_text.lower())


@register_test(
    "T2-F25-07",
    tier=2,
    features=("F25",),
    description="opusinfo warns on misplaced 'Op...' audio packet, 0-byte audio packet, and pre_skip < 120",
)
def test_t2_f25_07_misplaced_header_zero_pkt_low_preskip(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags = ogg_opus.build_opus_tags(vendor="f25-misc-warn")

    # (a) Audio packet starting with b"Op\x00\x00"
    p_op = ctx.tmp_dir / "misplaced_op.opus"
    p_op.write_bytes(
        ogg_opus.build_ogg_opus_stream(head, tags, [(b"Op\x00\x00", 960), *_valid_audio_packets(3)], serial=0x25020701)
    )
    r_op = ctx.run([str(opusinfo), str(p_op)])
    ctx.assert_rc(r_op, 1)
    ctx.assert_in("WARNING:", r_op.stdout_text)

    # (b) 0-byte audio packet (single lacing byte 0x00)
    p_zero = ctx.tmp_dir / "zero_byte_pkt.opus"
    p_zero.write_bytes(
        ogg_opus.build_ogg_opus_stream(head, tags, [(b"", 0), *_valid_audio_packets(3)], serial=0x25020702)
    )
    r_zero = ctx.run([str(opusinfo), str(p_zero)])
    ctx.assert_rc(r_zero, 1)
    ctx.assert_in("WARNING:", r_zero.stdout_text)

    # (c) pre_skip = 60 (< 120)
    head_low = ogg_opus.build_opus_head(channels=2, pre_skip=60, input_sample_rate=48000)
    p_low = ctx.tmp_dir / "preskip_60.opus"
    p_low.write_bytes(ogg_opus.build_ogg_opus_stream(head_low, tags, _valid_audio_packets(4), serial=0x25020703))
    r_low = ctx.run([str(opusinfo), str(p_low)])
    ctx.assert_rc(r_low, 1)
    ctx.assert_in("WARNING:", r_low.stdout_text)


@register_test(
    "T2-F25-08",
    tier=2,
    features=("F25",),
    description="opusinfo flags Ogg violations: page after EOS, seq jump 2->5, missing EOS, and bad mid-stream CRC",
)
def test_t2_f25_08_ogg_container_violations(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags = ogg_opus.build_opus_tags(vendor="f25-ogg-viol")
    serial = 0x25020800
    valid = ogg_opus.build_ogg_opus_stream(head, tags, _valid_audio_packets(24), serial=serial, packets_per_page=4)
    pages, _ = ogg.parse_ogg_pages(valid)
    raw = [p.raw_bytes for p in pages]

    # (a) Page after EOS
    p_after = ctx.tmp_dir / "after_eos.opus"
    p_after.write_bytes(ogg.append_page_after_eos(valid, serial=serial, next_seq=pages[-1].seq + 1, granule=pages[-1].granule + 960))

    # (b) Sequence jump 2 -> 5 (drop seq 3 and 4)
    p_gap = ctx.tmp_dir / "seq_2_5.opus"
    p_gap.write_bytes(b"".join(raw[:3] + raw[5:]))

    # (c) Truncated without EOS (drop final EOS page)
    p_noeos = ctx.tmp_dir / "no_eos.opus"
    p_noeos.write_bytes(b"".join(raw[:-1]))

    # (d) Corrupted mid-stream CRC
    bad_crc_pages = list(raw)
    bad_crc_pages[3] = ogg.corrupt_page_crc(bad_crc_pages[3], bit=2)
    p_crc = ctx.tmp_dir / "mid_crc.opus"
    p_crc.write_bytes(b"".join(bad_crc_pages))

    for label, path in (("after_eos", p_after), ("seq_gap", p_gap), ("no_eos", p_noeos), ("mid_crc", p_crc)):
        res = ctx.run([str(opusinfo), str(path)])
        ctx.assert_rc(res, 1, msg=f"opusinfo must exit 1 on {label}")
        ctx.assert_true(
            "WARNING:" in res.stdout_text or "ERROR:" in res.stdout_text,
            msg=f"Expected structural diagnostic on stdout for {label}",
        )
        _assert_not_crashed(ctx, res.returncode, f"opusinfo {label}")


@register_test(
    "T2-F25-09",
    tier=2,
    features=("F25",),
    description="opusinfo non-Ogg file, missing file, no-arg, flag-only, and invalid flag CLI errors",
)
def test_t2_f25_09_non_ogg_missing_and_cli_errors(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")

    # 0 args -> exit 1
    ctx.assert_rc(ctx.run([str(opusinfo)]), 1)

    # -q with no input files -> exit 1 + stderr "No input files"
    r_nofiles = ctx.run([str(opusinfo), "-q"])
    ctx.assert_rc(r_nofiles, 1)
    ctx.assert_in("no input files", r_nofiles.stderr_text.lower())

    # Invalid flag -Z -> exit 1
    ctx.assert_rc(ctx.run([str(opusinfo), "-Z"]), 1)

    # Missing file -> exit 1
    ctx.assert_rc(ctx.run([str(opusinfo), str(ctx.tmp_dir / "missing.opus")]), 1)

    # Random non-Ogg file -> exit 1 + ERROR on stdout
    non_ogg = ctx.tmp_dir / "random_non_ogg.bin"
    non_ogg.write_bytes(b"NOT_OGG_DATA_0123456789" * 16)
    r_non = ctx.run([str(opusinfo), str(non_ogg)])
    ctx.assert_rc(r_non, 1)
    ctx.assert_in("no ogg data found", r_non.stdout_text.lower())


# ======================================================================
# Feature Area F26: opusrtp CLI — 6 Tier 1 + 7 Tier 2 = 13 tests
# ======================================================================


@register_test(
    "T1-F26-01",
    tier=1,
    features=("F26",),
    description="opusrtp -h, --help, -V, and --version exit 0 with usage/version stdout",
)
def test_t1_f26_01_help_and_version(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    for flag in ("-h", "--help", "-V", "--version"):
        res = ctx.run([str(opusrtp), flag])
        ctx.assert_rc(res, 0, msg=f"opusrtp {flag} must exit 0")
        out_l = res.stdout_text.lower()
        ctx.assert_true(
            "opus" in out_l or "usage" in out_l,
            msg=f"opusrtp {flag} missing expected usage/version text: {res.stdout_text!r}",
        )


@register_test(
    "T1-F26-02",
    tier=1,
    features=("F26",),
    description="opusrtp live UDP/RTP transmit (-d/-p/-t) on loopback verified packet-for-packet",
)
def test_t1_f26_02_live_udp_rtp_transmit(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    opus_p = _encode_wav(ctx, pcm.gen_sine(48000, 9600, channels=2, base_freq=440.0), 48000, 2, stem="rtp_tx_02s")
    src_pkts = list(probes.parse_ogg_opus_or_fail(ctx, opus_p.read_bytes(), label="rtp_tx_02s.opus")[0].audio_packets)
    ctx.assert_gt(len(src_pkts), 0)

    with rtp_pcap.UdpCaptureServer(host="127.0.0.1", port=0) as cap:
        res = ctx.run(
            [str(opusrtp), "-d", "127.0.0.1", "-p", str(cap.port), "-t", "111", str(opus_p)],
            timeout=15.0,
        )
        ctx.assert_rc(res, 0, msg="opusrtp live UDP transmit failed")
        dgrams = cap.wait_for_packets(len(src_pkts), timeout=3.0)

    ctx.assert_eq(len(dgrams), len(src_pkts))
    parsed = [rtp_pcap.parse_rtp_packet(d, strict_version=True) for d in dgrams]
    ssrc0 = parsed[0].ssrc
    for i, (rp, exp) in enumerate(zip(parsed, src_pkts)):
        ctx.assert_eq(rp.version, 2)
        ctx.assert_false(rp.padding)
        ctx.assert_false(rp.extension)
        ctx.assert_eq(len(rp.csrcs), 0)
        ctx.assert_false(rp.marker)
        ctx.assert_eq(rp.payload_type, 111)
        ctx.assert_eq(rp.ssrc, ssrc0)
        ctx.assert_eq(rp.payload, exp, msg=f"Packet {i} payload mismatch")
        if i > 0:
            ctx.assert_eq(rp.seq, (parsed[i - 1].seq + 1) & 0xFFFF)
            prev_dur = ogg_opus.opus_toc_frame_samples_48k((src_pkts[i - 1][0] >> 3) & 0x1F)
            ctx.assert_eq((rp.timestamp - parsed[i - 1].timestamp) & 0xFFFFFFFF, prev_dur)


@register_test(
    "T1-F26-03",
    tier=1,
    features=("F26",),
    description="opusrtp multi-file UDP/RTP transmit sends all packets from both short clips",
)
def test_t1_f26_03_multifile_udp_rtp_transmit(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    pa = _encode_wav(ctx, pcm.gen_sine(48000, 7200, channels=2, base_freq=440.0), 48000, 2, stem="rtp_a")
    pb = _encode_wav(ctx, pcm.gen_sine(48000, 7200, channels=2, base_freq=880.0), 48000, 2, stem="rtp_b")
    pkts_a = list(probes.parse_ogg_opus_or_fail(ctx, pa.read_bytes(), label="rtp_a.opus")[0].audio_packets)
    pkts_b = list(probes.parse_ogg_opus_or_fail(ctx, pb.read_bytes(), label="rtp_b.opus")[0].audio_packets)
    total_exp = len(pkts_a) + len(pkts_b)

    with rtp_pcap.UdpCaptureServer(host="127.0.0.1", port=0) as cap:
        res = ctx.run(
            [str(opusrtp), "-d", "127.0.0.1", "-p", str(cap.port), str(pa), str(pb)],
            timeout=15.0,
        )
        ctx.assert_rc(res, 0)
        dgrams = cap.wait_for_packets(total_exp, timeout=3.0)

    ctx.assert_eq(len(dgrams), total_exp, msg=f"Expected {total_exp} total packets, got {len(dgrams)}")
    parsed = [rtp_pcap.parse_rtp_packet(d, strict_version=True) for d in dgrams]
    ctx.assert_eq([p.payload for p in parsed], pkts_a + pkts_b)


@register_test(
    "T1-F26-04",
    tier=1,
    features=("F26",),
    description="opusrtp --extract across DLT_EN10MB (IPv4, 802.1Q, IPv6), DLT_NULL, and DLT_LINUX_SLL decodes exact tone",
)
def test_t1_f26_04_extract_all_linktypes_ipv4_ipv6_vlan(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    # Encode real 0.25s 440 Hz stereo Opus packets so extracted stream decodes to verifiable 440 Hz tone
    src_opus = _encode_wav(
        ctx, pcm.gen_sine(48000, 12000, channels=2, base_freq=440.0, ch_step_hz=0.0, amp=0.5), 48000, 2, stem="rtp_tone"
    )
    tone_pkts = list(probes.parse_ogg_opus_or_fail(ctx, src_opus.read_bytes(), label="rtp_tone.opus")[0].audio_packets)

    def _rtp_list(pkts: list[bytes]) -> list[bytes]:
        return [
            rtp_pcap.build_rtp_packet(p, seq=500 + i, timestamp=960 * i, ssrc=0x26010400, payload_type=120)
            for i, p in enumerate(pkts)
        ]

    rtps = _rtp_list(tone_pkts)
    encaps = [
        (
            "en10mb_ipv4",
            rtp_pcap.DLT_EN10MB,
            [rtp_pcap.wrap_eth(rtp_pcap.wrap_ipv4(rtp_pcap.wrap_udp(r, dst_port=5004))) for r in rtps],
        ),
        (
            "en10mb_vlan",
            rtp_pcap.DLT_EN10MB,
            [
                rtp_pcap.wrap_eth(
                    rtp_pcap.wrap_ipv4(rtp_pcap.wrap_udp(r, dst_port=5004)),
                    vlan_tags=((rtp_pcap.ETHERTYPE_VLAN_8021Q, 42),),
                )
                for r in rtps
            ],
        ),
        (
            "en10mb_ipv6",
            rtp_pcap.DLT_EN10MB,
            [
                rtp_pcap.wrap_eth(
                    rtp_pcap.wrap_ipv6(rtp_pcap.wrap_udp(r, src_ip="::1", dst_ip="::1", dst_port=5004, ipv6=True)),
                    ethertype=rtp_pcap.ETHERTYPE_IPV6,
                )
                for r in rtps
            ],
        ),
        (
            "dlt_null",
            rtp_pcap.DLT_NULL,
            [rtp_pcap.wrap_loopback(rtp_pcap.wrap_ipv4(rtp_pcap.wrap_udp(r, dst_port=5004))) for r in rtps],
        ),
        (
            "dlt_sll",
            rtp_pcap.DLT_LINUX_SLL,
            [rtp_pcap.wrap_linux_sll(rtp_pcap.wrap_ipv4(rtp_pcap.wrap_udp(r, dst_port=5004))) for r in rtps],
        ),
    ]
    for label, linktype, frames in encaps:
        pcap_p = ctx.tmp_dir / f"{label}.pcap"
        pcap_p.write_bytes(rtp_pcap.build_pcap(frames, linktype=linktype))
        out_opus = ctx.tmp_dir / f"{label}.opus"
        out_wav = ctx.tmp_dir / f"{label}.wav"

        ctx.assert_rc(
            ctx.run([str(opusrtp), "--extract", str(pcap_p), "-o", str(out_opus), "-r", "48000", "-c", "2"]),
            0,
            msg=f"opusrtp --extract failed on {label}",
        )
        ctx.assert_rc(ctx.run([str(opusinfo), str(out_opus)]), 0, msg=f"opusinfo failed on {label}")
        ctx.assert_rc(ctx.run([str(opusdec), "--quiet", str(out_opus), str(out_wav)]), 0, msg=f"opusdec failed on {label}")
        ctx.require_file(out_wav, label=f"{label}.wav")
        dec = probes.parse_wav_or_fail(ctx, out_wav.read_bytes(), label=f"{label}.wav")
        ch0 = pcm.deinterleave(dec.samples, 2)[0]
        dom_hz, _ = pcm.dominant_frequency(ch0, 48000, f_min=200.0, f_max=1000.0, step_hz=5.0)
        ctx.assert_le(abs(dom_hz - 440.0), 15.0, msg=f"{label}: decoded freq {dom_hz} Hz != 440 Hz")


@register_test(
    "T1-F26-05",
    tier=1,
    features=("F26",),
    description="opusrtp --extract explicit -p/-t/-r/-c filtering, auto-lock, and stdout (-o -)",
)
def test_t1_f26_05_extract_filters_autolock_and_stdout(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    pkt_other = ogg_opus.make_exact_len_opus_packet(14, stereo=True, config=31)
    pkt_target = ogg_opus.make_exact_len_opus_packet(18, stereo=False, config=31)

    tcp_f = rtp_pcap.wrap_eth(rtp_pcap.wrap_ipv4(b"\x00" * 20, proto=rtp_pcap.IPPROTO_TCP))
    non_opus_udp = rtp_pcap.wrap_eth(rtp_pcap.wrap_ipv4(rtp_pcap.wrap_udp(b"NOT_RTP", dst_port=5000)))
    pt97_frames = [
        rtp_pcap.wrap_eth(
            rtp_pcap.wrap_ipv4(
                rtp_pcap.wrap_udp(
                    rtp_pcap.build_rtp_packet(pkt_other, seq=1 + i, timestamp=960 * i, ssrc=0x1111, payload_type=97),
                    dst_port=6000,
                )
            )
        )
        for i in range(4)
    ]
    pt120_frames = [
        rtp_pcap.wrap_eth(
            rtp_pcap.wrap_ipv4(
                rtp_pcap.wrap_udp(
                    rtp_pcap.build_rtp_packet(pkt_target, seq=10 + i, timestamp=960 * i, ssrc=0x2222, payload_type=120),
                    dst_port=7000,
                )
            )
        )
        for i in range(6)
    ]

    mixed_pcap = ctx.tmp_dir / "mixed_filter.pcap"
    mixed_pcap.write_bytes(rtp_pcap.build_pcap([tcp_f, non_opus_udp, *pt97_frames, *pt120_frames], linktype=rtp_pcap.DLT_EN10MB))

    # (a) Explicit -p 7000 -t 120 -r 44100 -c 1
    out_exp = ctx.tmp_dir / "exp_7000.opus"
    ctx.assert_rc(
        ctx.run([str(opusrtp), "-e", str(mixed_pcap), "-p", "7000", "-t", "120", "-r", "44100", "-c", "1", "-o", str(out_exp)]),
        0,
    )
    ctx.require_file(out_exp, label="exp_7000.opus")
    st_exp = probes.parse_ogg_opus_or_fail(ctx, out_exp.read_bytes(), label="exp_7000.opus")[0]
    ctx.assert_eq(st_exp.head.input_sample_rate, 44100)
    ctx.assert_eq(st_exp.head.channels, 1)
    ctx.assert_eq(len(st_exp.audio_packets), 6)
    ctx.assert_eq(st_exp.audio_packets[0], pkt_target)

    # (b) Auto-lock on single Opus stream PCAP
    single_pcap = ctx.tmp_dir / "single_autolock.pcap"
    single_pcap.write_bytes(rtp_pcap.build_pcap([tcp_f, non_opus_udp, *pt120_frames], linktype=rtp_pcap.DLT_EN10MB))
    out_auto = ctx.tmp_dir / "auto_lock.opus"
    ctx.assert_rc(ctx.run([str(opusrtp), "-e", str(single_pcap), "-o", str(out_auto)]), 0)
    ctx.require_file(out_auto, label="auto_lock.opus")
    ctx.assert_eq(
        len(probes.parse_ogg_opus_or_fail(ctx, out_auto.read_bytes(), label="auto_lock.opus")[0].audio_packets),
        6,
    )

    # (c) Stdout -o -
    res_out = ctx.run([str(opusrtp), "-q", "-e", str(single_pcap), "-o", "-"])
    ctx.assert_rc(res_out, 0)
    ctx.assert_true(res_out.stdout.startswith(b"OggS"))
    ctx.assert_eq(
        len(probes.parse_ogg_opus_or_fail(ctx, res_out.stdout, label="opusrtp stdout")[0].audio_packets),
        6,
    )


@register_test(
    "T1-F26-06",
    tier=1,
    features=("F26",),
    description="opusrtp --extract strips RTP CC=2 CSRC, X=1 extension, and P=1 padding to exact Opus payload",
)
def test_t1_f26_06_extract_csrc_extension_padding(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    src_opus = _encode_wav(ctx, pcm.gen_sine(48000, 7200, channels=2, base_freq=440.0), 48000, 2, stem="rtp_cxp_src")
    orig_pkts = list(probes.parse_ogg_opus_or_fail(ctx, src_opus.read_bytes(), label="rtp_cxp_src.opus")[0].audio_packets)

    frames = []
    for i, pay in enumerate(orig_pkts):
        rtp_b = rtp_pcap.build_rtp_packet(
            pay,
            seq=300 + i,
            timestamp=960 * i,
            ssrc=0x26010600,
            payload_type=120,
            csrcs=(0xDEADBEEF, 0xCAFEBABE),
            ext_profile=0x1234,
            ext_words=(0x01020304, 0x05060708),
            pad_len=4,
        )
        frames.append(rtp_pcap.wrap_eth(rtp_pcap.wrap_ipv4(rtp_pcap.wrap_udp(rtp_b, dst_port=5004))))

    pcap_p = ctx.tmp_dir / "cxp.pcap"
    pcap_p.write_bytes(rtp_pcap.build_pcap(frames, linktype=rtp_pcap.DLT_EN10MB))
    out_opus = ctx.tmp_dir / "cxp.opus"

    ctx.assert_rc(ctx.run([str(opusrtp), "-e", str(pcap_p), "-o", str(out_opus)]), 0)
    ctx.require_file(out_opus, label="cxp.opus")
    st = probes.parse_ogg_opus_or_fail(ctx, out_opus.read_bytes(), label="cxp.opus")[0]
    ctx.assert_eq(list(st.audio_packets), orig_pkts, msg="CSRC/X/P stripping corrupted Opus payloads")
    ctx.assert_rc(ctx.run([str(opusinfo), str(out_opus)]), 0)
    ctx.assert_rc(ctx.run([str(opusdec), "--quiet", str(out_opus), str(ctx.tmp_dir / "cxp.wav")]), 0)


@register_test(
    "T2-F26-01",
    tier=2,
    features=("F26",),
    description="opusrtp rejects mixing input .opus files with --extract or --sniff (exit 1)",
)
def test_t2_f26_01_mix_files_with_extract_or_sniff(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    pcap_p = ctx.tmp_dir / "a.pcap"
    pcap_p.write_bytes(rtp_pcap.build_pcap([], linktype=rtp_pcap.DLT_EN10MB))
    opus_p = ctx.tmp_dir / "in.opus"
    opus_p.write_bytes(b"OggS")

    r_ext = ctx.run([str(opusrtp), "--extract", str(pcap_p), str(opus_p)])
    ctx.assert_rc(r_ext, 1, msg="Mixing --extract with input file must exit 1")
    ctx.assert_true(len(r_ext.stderr_text.strip()) > 0)

    r_snf = ctx.run([str(opusrtp), "--sniff", "lo", str(opus_p)])
    ctx.assert_rc(r_snf, 1, msg="Mixing --sniff with input file must exit 1")
    ctx.assert_true(len(r_snf.stderr_text.strip()) > 0)


@register_test(
    "T2-F26-02",
    tier=2,
    features=("F26",),
    description="opusrtp rejects invalid ports (0, -5, 65536, 99999), no args, and unknown flag",
)
def test_t2_f26_02_invalid_ports_and_cli_args(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    pcap_p = ctx.tmp_dir / "a.pcap"
    pcap_p.write_bytes(rtp_pcap.build_pcap([], linktype=rtp_pcap.DLT_EN10MB))

    bad_cmds = [
        [str(opusrtp)],
        [str(opusrtp), "--unknown-xyz"],
        [str(opusrtp), "-e", str(pcap_p), "-p", "0", "-o", str(ctx.tmp_dir / "o1.opus")],
        [str(opusrtp), "-e", str(pcap_p), "-p", "-5", "-o", str(ctx.tmp_dir / "o2.opus")],
        [str(opusrtp), "-e", str(pcap_p), "-p", "65536", "-o", str(ctx.tmp_dir / "o3.opus")],
        [str(opusrtp), "-e", str(pcap_p), "-p", "99999", "-o", str(ctx.tmp_dir / "o4.opus")],
    ]
    for cmd in bad_cmds:
        res = ctx.run(cmd)
        ctx.assert_rc(res, 1, msg=f"Expected exit 1 for {cmd}")
        _assert_not_crashed(ctx, res.returncode, f"opusrtp {cmd}")


@register_test(
    "T2-F26-03",
    tier=2,
    features=("F26",),
    description="opusrtp --extract rejects non-existent, truncated 10B, and non-PCAP garbage files without crash",
)
def test_t2_f26_03_missing_truncated_and_non_pcap(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    trunc = ctx.tmp_dir / "truncated_10b.pcap"
    trunc.write_bytes(b"\xd4\xc3\xb2\xa1\x02\x00\x04\x00\x00\x00")
    garbage = ctx.tmp_dir / "random_garbage.bin"
    garbage.write_bytes(b"NOT_A_PCAP_FILE_AT_ALL" * 10)

    for label, path in (
        ("missing", ctx.tmp_dir / "missing.pcap"),
        ("trunc10", trunc),
        ("garbage", garbage),
    ):
        res = ctx.run([str(opusrtp), "-e", str(path), "-o", str(ctx.tmp_dir / f"{label}.opus")])
        ctx.assert_rc(res, 1, msg=f"opusrtp -e {label} must exit 1")
        _assert_not_crashed(ctx, res.returncode, f"opusrtp {label}")


@register_test(
    "T2-F26-04",
    tier=2,
    features=("F26",),
    description="opusrtp --extract skips malformed RTP (len=8, V=1, ext_words=500, pad=250) and extracts valid bracketing packets",
)
def test_t2_f26_04_malformed_rtp_packets_skipped(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    good_pkt = ogg_opus.make_opus_packet(config=31, stereo=True)

    f1 = rtp_pcap.wrap_eth(
        rtp_pcap.wrap_ipv4(
            rtp_pcap.wrap_udp(rtp_pcap.build_rtp_packet(good_pkt, seq=1, timestamp=0, ssrc=0x9999, payload_type=120), dst_port=5004)
        )
    )
    f2 = rtp_pcap.wrap_eth(
        rtp_pcap.wrap_ipv4(
            rtp_pcap.wrap_udp(rtp_pcap.build_rtp_packet(good_pkt, seq=6, timestamp=4800, ssrc=0x9999, payload_type=120), dst_port=5004)
        )
    )
    adv = [
        rtp_pcap.wrap_eth(rtp_pcap.wrap_ipv4(rtp_pcap.wrap_udp(b"\x80\x78\x00\x02\x00\x00\x00\x00", dst_port=5004))),
        rtp_pcap.wrap_eth(
            rtp_pcap.wrap_ipv4(
                rtp_pcap.wrap_udp(rtp_pcap.build_rtp_packet(good_pkt, seq=3, timestamp=1920, ssrc=0x9999, payload_type=120, version=1), dst_port=5004)
            )
        ),
        rtp_pcap.wrap_eth(
            rtp_pcap.wrap_ipv4(
                rtp_pcap.wrap_udp(struct.pack(">BBHIIHH", 0x90, 120, 4, 2880, 0x9999, 0xBEDE, 500) + b"\x00" * 4, dst_port=5004)
            )
        ),
        rtp_pcap.wrap_eth(
            rtp_pcap.wrap_ipv4(
                rtp_pcap.wrap_udp(struct.pack(">BBHII", 0xA0, 120, 5, 3840, 0x9999) + b"\xfc\xff\xfe\x00\x00\x00\x00\x00\x00\xfa", dst_port=5004)
            )
        ),
    ]
    pcap_p = ctx.tmp_dir / "adv_rtp.pcap"
    pcap_p.write_bytes(rtp_pcap.build_pcap([f1, *adv, f2], linktype=rtp_pcap.DLT_EN10MB))
    out_opus = ctx.tmp_dir / "adv_rtp.opus"

    res = ctx.run([str(opusrtp), "-e", str(pcap_p), "-o", str(out_opus)])
    _assert_not_crashed(ctx, res.returncode, "opusrtp malformed RTP")
    ctx.assert_rc(res, 0)
    ctx.require_file(out_opus, label="adv_rtp.opus")
    st = probes.parse_ogg_opus_or_fail(ctx, out_opus.read_bytes(), label="adv_rtp.opus")[0]
    ctx.assert_eq(len(st.audio_packets), 2, msg="Exactly the 2 valid bracketing packets must be extracted")


@register_test(
    "T2-F26-05",
    tier=2,
    features=("F26",),
    description="opusrtp --extract handles out-of-order and duplicate seq [100, 101, 100, 99, 102] with monotonic granules",
)
def test_t2_f26_05_out_of_order_and_duplicate_seq(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    opusinfo = ctx.require_bin("opusinfo")
    pkt = ogg_opus.make_opus_packet(config=31, stereo=True)

    seq_ts = [(100, 0), (101, 960), (100, 0), (99, 0xFFFFFC40), (102, 1920)]
    frames = [
        rtp_pcap.wrap_eth(
            rtp_pcap.wrap_ipv4(
                rtp_pcap.wrap_udp(rtp_pcap.build_rtp_packet(pkt, seq=s, timestamp=t, ssrc=0x26020500, payload_type=120), dst_port=5004)
            )
        )
        for s, t in seq_ts
    ]
    pcap_p = ctx.tmp_dir / "ooo.pcap"
    pcap_p.write_bytes(rtp_pcap.build_pcap(frames, linktype=rtp_pcap.DLT_EN10MB))
    out_opus = ctx.tmp_dir / "ooo.opus"

    ctx.assert_rc(ctx.run([str(opusrtp), "-e", str(pcap_p), "-o", str(out_opus)]), 0)
    ctx.require_file(out_opus, label="ooo.opus")
    st = probes.parse_ogg_opus_or_fail(ctx, out_opus.read_bytes(), label="ooo.opus")[0]
    ctx.assert_ge(len(st.audio_packets), 3)
    ctx.assert_le(len(st.audio_packets), 4, msg="Out-of-order seq=99 must be skipped")
    ctx.assert_rc(ctx.run([str(opusinfo), str(out_opus)]), 0, msg="Extracted Ogg Opus must have monotonic granules")


@register_test(
    "T2-F26-06",
    tier=2,
    features=("F26",),
    description="opusrtp --extract safely handles unrecognized PCAP linktype 999 and ARP/ICMP-only PCAP",
)
def test_t2_f26_06_unrecognized_linktype_and_non_udp_traffic(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")

    # (a) Unrecognized linktype 999
    p_lt = ctx.tmp_dir / "lt_999.pcap"
    p_lt.write_bytes(rtp_pcap.build_pcap([b"\x00" * 64], linktype=999))
    r_lt = ctx.run([str(opusrtp), "-e", str(p_lt), "-o", str(ctx.tmp_dir / "lt_999.opus")])
    _assert_not_crashed(ctx, r_lt.returncode, "opusrtp linktype 999")
    ctx.assert_true(
        r_lt.returncode != 0 or len(r_lt.combined_text.strip()) > 0,
        msg="opusrtp must report diagnostic or non-zero exit on unrecognized linktype 999",
    )

    # (b) ARP (0x0806) + ICMP (proto=1) only
    arp = rtp_pcap.wrap_eth(b"\x00" * 28, ethertype=rtp_pcap.ETHERTYPE_ARP)
    icmp = rtp_pcap.wrap_eth(rtp_pcap.wrap_ipv4(b"\x08\x00\xf7\xff\x00\x00\x00\x00", proto=1))
    p_non = ctx.tmp_dir / "arp_icmp.pcap"
    p_non.write_bytes(rtp_pcap.build_pcap([arp, icmp], linktype=rtp_pcap.DLT_EN10MB))
    out_non = ctx.tmp_dir / "arp_icmp.opus"
    r_non = ctx.run([str(opusrtp), "-e", str(p_non), "-o", str(out_non)])
    _assert_not_crashed(ctx, r_non.returncode, "opusrtp ARP/ICMP only")
    ctx.assert_true(
        r_non.returncode != 0 or len(r_non.combined_text.strip()) > 0 or out_non.exists(),
        msg="opusrtp produced neither output nor diagnostic on ARP/ICMP PCAP",
    )


@register_test(
    "T2-F26-07",
    tier=2,
    features=("F26",),
    description="opusrtp transmit on nonexistent or non-Ogg file reports error cleanly with 0 UDP packets sent",
)
def test_t2_f26_07_transmit_nonexistent_and_non_ogg(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    not_ogg = ctx.tmp_dir / "not_ogg.bin"
    not_ogg.write_bytes(b"THIS_IS_NOT_OGG_OPUS" * 8)

    with rtp_pcap.UdpCaptureServer(host="127.0.0.1", port=0) as cap:
        r_miss = ctx.run(
            [str(opusrtp), "-d", "127.0.0.1", "-p", str(cap.port), str(ctx.tmp_dir / "nonexistent.opus")],
            timeout=10.0,
        )
        _assert_not_crashed(ctx, r_miss.returncode, "opusrtp missing transmit file")
        ctx.assert_true(
            r_miss.returncode != 0 or len(r_miss.combined_text.strip()) > 0,
            msg="opusrtp must report error or exit non-zero for nonexistent transmit file",
        )

        r_bad = ctx.run(
            [str(opusrtp), "-d", "127.0.0.1", "-p", str(cap.port), str(not_ogg)],
            timeout=10.0,
        )
        _assert_not_crashed(ctx, r_bad.returncode, "opusrtp non-Ogg transmit file")
        ctx.assert_true(
            r_bad.returncode != 0 or len(r_bad.combined_text.strip()) > 0,
            msg="opusrtp must report error or exit non-zero for non-Ogg transmit file",
        )
        dgrams = cap.wait_for_packets(1, timeout=0.3)

    ctx.assert_eq(len(dgrams), 0, msg=f"Invalid transmit inputs must send 0 UDP packets, got {len(dgrams)}")
