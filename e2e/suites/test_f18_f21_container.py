"""Opaque-box E2E tests for Feature Areas F18–F21:
- F18: ogg-core (RFC 3533 Ogg framing, CRC32, lacing, sync, chained/muxed)
- F19: ogg-opus Headers & Tags (RFC 7845 / RFC 8486 OpusHead, OpusTags, R128, Picture)
- F20: ogg-opus Muxer, Demuxer & Seeking (pre-skip, end-trim, gain, soft-clip, bisection seek, chaining)
- F21: opus-rtp (RFC 7587 / RFC 3550 RTP, pure-Rust .pcap, UDP loopback transport)

Total: 62 tests (F18: 6+8, F19: 8+10, F20: 7+8, F21: 7+8).
Strictly Python 3.12+ standard library only.
"""

from __future__ import annotations

import base64
import math
import struct
from pathlib import Path

from e2e.lib import images, ogg, ogg_opus, pcm, probes, rtp_pcap, wav
from e2e.lib.harness import TestContext, register_test


# ======================================================================
# Local Helpers (Deterministic Fixture Encoding & Inspection)
# ======================================================================


def _encode_wav_to_opus(
    ctx: TestContext,
    samples: list[float],
    rate: int,
    channels: int,
    *,
    stem: str = "clip",
    bits: int = 16,
    is_float: bool = False,
    extra_args: tuple[str, ...] = (),
) -> Path:
    """Write a deterministic WAV and encode it via compiled opusenc."""
    opusenc = ctx.require_bin("opusenc")
    wav_path = ctx.tmp_dir / f"{stem}.wav"
    opus_path = ctx.tmp_dir / f"{stem}.opus"
    wav_path.write_bytes(
        wav.make_wav(samples, rate, channels, bits=bits, is_float=is_float)
    )
    res = ctx.run([str(opusenc), "--quiet", *extra_args, str(wav_path), str(opus_path)])
    ctx.assert_rc(res, 0, msg=f"opusenc failed for {stem}")
    ctx.require_file(opus_path, label=f"encoded {stem}.opus")
    return opus_path


def _make_valid_audio_packets(
    count: int = 10, *, stereo: bool = True, config: int = 31
) -> list[tuple[bytes, int]]:
    dur = ogg_opus.opus_toc_frame_samples_48k(config)
    pkt = ogg_opus.make_opus_packet(config=config, stereo=stereo)
    return [(pkt, dur) for _ in range(count)]


def _assert_not_crashed(ctx: TestContext, returncode: int, label: str = "") -> None:
    """Ensure a subprocess did not terminate via fatal signal (e.g. SIGSEGV/SIGABRT)."""
    ctx.assert_true(
        returncode >= 0,
        msg=f"{label}: process killed by signal {-returncode}",
    )


def _rewrite_opus_head_and_tags(
    ctx: TestContext,
    src_opus_bytes: bytes,
    *,
    new_head: bytes | None = None,
    new_tags: bytes | None = None,
    serial: int | None = None,
) -> bytes:
    """Rebuild an Ogg Opus file preserving real encoded audio packets and granules."""
    streams = probes.parse_ogg_opus_or_fail(
        ctx, src_opus_bytes, min_streams=1, label="source Ogg Opus"
    )
    st = streams[0]
    head_bytes = new_head if new_head is not None else st.pages[0].body
    tags_bytes = new_tags if new_tags is not None else st.pages[1].body
    out_serial = st.serial if serial is None else serial

    builder = ogg.OggStreamBuilder(serial=out_serial)
    builder.add_packet(head_bytes, granule=0, flush_after=True, eos=False)
    builder.add_packet(tags_bytes, granule=0, flush_after=True, eos=(len(st.audio_packets) == 0))

    # Replay remaining audio pages verbatim (updating serial/seq/CRC cleanly)
    # by copying audio packets page-by-page with original page granules.
    audio_pages = [p for p in st.pages if not p.is_bos and p.seq >= 2]
    # Reconstruct packets per page from original pages
    next_seq = len(builder.pages)
    raw_pages = [p for p in builder.pages]
    for p in audio_pages:
        raw_pages.append(
            ogg.build_ogg_page(
                p.body,
                p.segments,
                serial=out_serial,
                seq=next_seq,
                granule=p.granule,
                flags=p.flags,
                version=p.version,
            )
        )
        next_seq += 1
    return b"".join(raw_pages)


# ======================================================================
# Feature Area F18: ogg-core (RFC 3533) — 6 Tier 1 + 8 Tier 2 = 14 tests
# ======================================================================


@register_test(
    "F18-T1-01",
    tier=1,
    features=("F18",),
    description="Ogg framing, CRC32 (0x04c11db7), BOS/EOS flags, contiguous seq & page size <= 65307",
)
def test_f18_t1_01_ogg_framing_crc_bos_eos(ctx: TestContext) -> None:
    samples = pcm.gen_sine(48000, 48000, channels=2, base_freq=440.0)
    opus_path = _encode_wav_to_opus(ctx, samples, 48000, 2, stem="f18_t1_01")
    data = opus_path.read_bytes()

    try:
        pages, holes = ogg.parse_ogg_pages(data, strict_crc=True, strict_version=True)
    except ValueError as exc:
        ctx.fail(f"Failed to parse Ogg pages from opusenc output ({len(data)} bytes): {exc}")
    ctx.assert_eq(holes, 0, msg="Unexpected sync hole bytes in opusenc output")
    ctx.assert_ge(len(pages), 3, msg="Expected at least BOS + OpusTags + audio/EOS pages")

    for expected_seq, page in enumerate(pages):
        ctx.assert_eq(page.raw_bytes[:4], b"OggS", msg=f"Page {expected_seq} missing OggS magic")
        ctx.assert_eq(page.version, 0, msg=f"Page {expected_seq} non-zero Ogg version")
        ctx.assert_le(
            page.total_size,
            ogg.OGG_MAX_PAGE_SIZE,
            msg=f"Page {expected_seq} exceeds RFC 3533 max page size 65307",
        )
        ctx.assert_eq(page.seq, expected_seq, msg="Non-contiguous Ogg page sequence number")
        zeroed = bytearray(page.raw_bytes)
        zeroed[22:26] = b"\x00\x00\x00\x00"
        recomputed = ogg.ogg_crc32(zeroed)
        ctx.assert_eq(page.crc, recomputed, msg=f"Page {expected_seq} CRC32 mismatch")

    ctx.assert_eq(pages[0].flags, ogg.OGG_FLAG_BOS, msg="Page 0 must have exact BOS flag 0x02")
    ctx.assert_true(pages[-1].is_eos, msg="Final page must set EOS flag 0x04")


@register_test(
    "F18-T1-02",
    tier=1,
    features=("F18",),
    description="Ogg lacing exact 255-multiple (255B/510B padded Opus packets) via CLI and ogg_core probe",
)
def test_f18_t1_02_lacing_255_multiples(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    pkt_255 = ogg_opus.make_exact_len_opus_packet(255, stereo=True, config=31)
    pkt_510 = ogg_opus.make_exact_len_opus_packet(510, stereo=True, config=31)
    ctx.assert_eq(len(pkt_255), 255)
    ctx.assert_eq(len(pkt_510), 510)

    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags = ogg_opus.build_opus_tags(vendor="f18-lacing-test")
    audio_pkts = [(pkt_255, 960), (pkt_510, 960), (pkt_255, 960), (pkt_510, 960)]
    stream_bytes = ogg_opus.build_ogg_opus_stream(
        head, tags, audio_pkts, serial=0x18010200, packets_per_page=4
    )

    pages, holes = ogg.parse_ogg_pages(stream_bytes, strict_crc=True)
    ctx.assert_eq(holes, 0)
    audio_segs = pages[2].segments
    ctx.assert_in(b"\xff\x00", audio_segs, msg="Expected 255-byte lacing [0xff, 0x00]")
    ctx.assert_in(b"\xff\xff\x00", audio_segs, msg="Expected 510-byte lacing [0xff, 0xff, 0x00]")

    opus_path = ctx.tmp_dir / "lacing_255_510.opus"
    wav_path = ctx.tmp_dir / "lacing_255_510.wav"
    opus_path.write_bytes(stream_bytes)

    info_res = ctx.run([str(opusinfo), str(opus_path)])
    ctx.assert_rc(info_res, 0, msg="opusinfo rejected valid 255/510-byte laced Ogg Opus")
    ctx.assert_not_in("WARNING:", info_res.stdout_text)
    ctx.assert_not_in("ERROR:", info_res.stdout_text)

    dec_res = ctx.run([str(opusdec), "--quiet", "--rate", "48000", str(opus_path), str(wav_path)])
    ctx.assert_rc(dec_res, 0, msg="opusdec failed on 255/510-byte laced packets")
    ctx.require_file(wav_path, label="decoded lacing WAV")
    decoded = probes.parse_wav_or_fail(ctx, wav_path.read_bytes(), label="decoded lacing WAV")
    ctx.assert_eq(decoded.num_frames, 4 * 960 - 312, msg="Decoded frame count mismatch")

    rust_probe = """
use ogg_core::{encode_lacing, decode_lacing};

fn main() {
    let cases: &[(usize, &[u8])] = &[
        (0, &[0]),
        (1, &[1]),
        (254, &[254]),
        (255, &[255, 0]),
        (256, &[255, 1]),
        (510, &[255, 255, 0]),
    ];
    for &(len, expected) in cases {
        let enc = encode_lacing(len);
        assert_eq!(enc.as_slice(), expected, "encode_lacing({len}) mismatch");
    }
    let mut concat = Vec::new();
    for &(_, exp) in cases {
        concat.extend_from_slice(exp);
    }
    let decoded = decode_lacing(&concat).expect("decode_lacing failed");
    assert_eq!(format!("{:?}", decoded).contains("510"), true, "decoded lacing missing 510");
    println!("LACING_PROBE_OK");
}
"""
    probe_res = probes.run_external_rust_probe(
        ctx,
        rust_probe,
        deps={"ogg_core": {"package": "ogg-core"}},
        probe_name="f18_t1_02_lacing",
    )
    ctx.assert_rc(probe_res, 0, msg="ogg_core encode_lacing/decode_lacing probe failed")
    ctx.assert_in("LACING_PROBE_OK", probe_res.stdout_text)


@register_test(
    "F18-T1-03",
    tier=1,
    features=("F18",),
    description="Multi-page spanning packet (>65025B OpusTags) with granule=-1 and cont=0x01",
)
def test_f18_t1_03_multipage_spanning_packet(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags = ogg_opus.build_opus_tags(
        vendor="f18-multipage",
        comments=("TITLE=LargeTagTest",),
        padding_bytes=70000,
    )
    ctx.assert_gt(len(tags), ogg.OGG_MAX_BODY_SIZE, msg="OpusTags must exceed 65025B")

    stream_bytes = ogg_opus.build_ogg_opus_stream(
        head, tags, _make_valid_audio_packets(6), serial=0x18010300, packets_per_page=6
    )
    pages, holes = ogg.parse_ogg_pages(stream_bytes, strict_crc=True)
    ctx.assert_eq(holes, 0)
    ctx.assert_ge(len(pages), 4, msg="Expected OpusHead + 2 OpusTags pages + audio page")
    ctx.assert_eq(pages[1].granule, -1, msg="Unfinished OpusTags page must have granule == -1")
    ctx.assert_true(pages[2].is_continuation, msg="Second OpusTags page must set cont flag 0x01")
    ctx.assert_eq(pages[2].granule, 0, msg="Completed OpusTags page must have granule == 0")

    opus_path = ctx.tmp_dir / "multipage_tags.opus"
    wav_path = ctx.tmp_dir / "multipage_tags.wav"
    opus_path.write_bytes(stream_bytes)

    info_res = ctx.run([str(opusinfo), str(opus_path)])
    ctx.assert_rc(info_res, 0, msg="opusinfo failed on >65025B multi-page OpusTags")
    ctx.assert_in("LargeTagTest", info_res.stdout_text)
    ctx.assert_not_in("WARNING:", info_res.stdout_text)
    ctx.assert_not_in("ERROR:", info_res.stdout_text)

    dec_res = ctx.run([str(opusdec), "--quiet", "--rate", "48000", str(opus_path), str(wav_path)])
    ctx.assert_rc(dec_res, 0, msg="opusdec failed on multi-page OpusTags")
    ctx.require_file(wav_path, label="multi-page OpusTags WAV")
    decoded = probes.parse_wav_or_fail(ctx, wav_path.read_bytes(), label="multi-page OpusTags WAV")
    ctx.assert_eq(decoded.num_frames, 6 * 960 - 312)


@register_test(
    "F18-T1-04",
    tier=1,
    features=("F18",),
    description="Chained Ogg Opus (2 sequential logical streams) decoded gaplessly to exact 1.0s",
)
def test_f18_t1_04_chained_streams(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    s1 = pcm.gen_sine(48000, 24000, channels=2, base_freq=440.0)
    s2 = pcm.gen_sine(48000, 24000, channels=2, base_freq=880.0)
    p1 = _encode_wav_to_opus(ctx, s1, 48000, 2, stem="chain_a", extra_args=("--serial", "286331153"))
    p2 = _encode_wav_to_opus(ctx, s2, 48000, 2, stem="chain_b", extra_args=("--serial", "572662306"))

    chained_path = ctx.tmp_dir / "chained.opus"
    chained_path.write_bytes(p1.read_bytes() + p2.read_bytes())

    info_res = ctx.run([str(opusinfo), str(chained_path)])
    ctx.assert_rc(info_res, 0, msg="opusinfo failed on valid 2-link chained stream")
    ctx.assert_in("stream 1", info_res.stdout_text.lower())
    ctx.assert_in("stream 2", info_res.stdout_text.lower())

    wav_path = ctx.tmp_dir / "chained.wav"
    dec_res = ctx.run([str(opusdec), "--quiet", "--rate", "48000", str(chained_path), str(wav_path)])
    ctx.assert_rc(dec_res, 0, msg="opusdec failed on chained Ogg Opus")
    ctx.require_file(wav_path, label="chained WAV")
    decoded = probes.parse_wav_or_fail(ctx, wav_path.read_bytes(), label="chained WAV")
    ctx.assert_eq(decoded.num_frames, 48000, msg="Chained gapless decode must be exact 48000 frames")


@register_test(
    "F18-T1-05",
    tier=1,
    features=("F18",),
    description="Multiplexed Ogg (2 interleaved logical Opus streams with valid BOS-first ordering)",
)
def test_f18_t1_05_multiplexed_streams(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")

    head_a = ogg_opus.build_opus_head(channels=1, pre_skip=312, input_sample_rate=48000)
    tags_a = ogg_opus.build_opus_tags(vendor="mux-a", comments=("TITLE=StreamA",))
    raw_a = ogg_opus.build_ogg_opus_stream(
        head_a, tags_a, _make_valid_audio_packets(6, stereo=False), serial=0x10000001, packets_per_page=3
    )

    head_b = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags_b = ogg_opus.build_opus_tags(vendor="mux-b", comments=("TITLE=StreamB",))
    raw_b = ogg_opus.build_ogg_opus_stream(
        head_b, tags_b, _make_valid_audio_packets(6, stereo=True), serial=0x20000002, packets_per_page=3
    )

    pages_a, _ = ogg.parse_ogg_pages(raw_a)
    pages_b, _ = ogg.parse_ogg_pages(raw_b)
    muxed = ogg.interleave_multiplexed_streams(
        [[p.raw_bytes for p in pages_a], [p.raw_bytes for p in pages_b]]
    )

    mux_path = ctx.tmp_dir / "multiplexed.ogg"
    mux_path.write_bytes(muxed)

    info_res = ctx.run([str(opusinfo), str(mux_path)])
    ctx.assert_rc(info_res, 0, msg="opusinfo failed on valid multiplexed 2-stream Ogg")
    ctx.assert_in("StreamA", info_res.stdout_text)
    ctx.assert_in("StreamB", info_res.stdout_text)
    ctx.assert_not_in("muxing", info_res.stdout_text.lower())


@register_test(
    "F18-T1-06",
    tier=1,
    features=("F18",),
    description="Direct ogg_core::ogg_crc32 KATs (empty, '123456789', 27B Ogg header, 65307B max page)",
)
def test_f18_t1_06_ogg_crc32_kats_probe(ctx: TestContext) -> None:
    hdr_27 = b"OggS" + bytes(range(1, 24))
    max_page = bytes(((i * 37 + 13) & 0xFF) for i in range(ogg.OGG_MAX_PAGE_SIZE))
    expected_hdr = ogg.ogg_crc32(hdr_27)
    expected_max = ogg.ogg_crc32(max_page)
    ctx.assert_eq(ogg.ogg_crc32(b""), 0x00000000)
    ctx.assert_eq(ogg.ogg_crc32(b"123456789"), 0x89A1897F)

    rust_probe = f"""
use ogg_core::ogg_crc32;

fn main() {{
    assert_eq!(ogg_crc32(b""), 0x0000_0000_u32);
    assert_eq!(ogg_crc32(b"123456789"), 0x89A1_897F_u32);
    let mut hdr = Vec::with_capacity(27);
    hdr.extend_from_slice(b"OggS");
    for i in 1u8..24u8 {{
        hdr.push(i);
    }}
    assert_eq!(ogg_crc32(&hdr), {expected_hdr:#010x}_u32);
    let max_page: Vec<u8> = (0usize..65307usize).map(|i| ((i * 37 + 13) & 0xFF) as u8).collect();
    assert_eq!(ogg_crc32(&max_page), {expected_max:#010x}_u32);
    println!("OGG_CRC32_KATS_OK");
}}
"""
    res = probes.run_external_rust_probe(
        ctx,
        rust_probe,
        deps={"ogg_core": {"package": "ogg-core"}},
        probe_name="f18_t1_06_crc32",
    )
    ctx.assert_rc(res, 0, msg="ogg_core::ogg_crc32 KAT probe failed")
    ctx.assert_in("OGG_CRC32_KATS_OK", res.stdout_text)


@register_test(
    "F18-T2-01",
    tier=2,
    features=("F18",),
    description="Corrupted CRC bit flip on audio page triggers opusinfo flaw & clean opusdec handling",
)
def test_f18_t2_01_corrupt_page_crc(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags = ogg_opus.build_opus_tags(vendor="f18-bad-crc")
    valid = ogg_opus.build_ogg_opus_stream(
        head, tags, _make_valid_audio_packets(20), serial=0x18020100, packets_per_page=5
    )
    pages, _ = ogg.parse_ogg_pages(valid)
    raw_pages = [p.raw_bytes for p in pages]
    raw_pages[3] = ogg.corrupt_page_crc(raw_pages[3], bit=3)

    bad_path = ctx.tmp_dir / "bad_crc.opus"
    bad_path.write_bytes(b"".join(raw_pages))

    info_res = ctx.run([str(opusinfo), str(bad_path)])
    ctx.assert_rc(info_res, 1, msg="opusinfo must exit 1 on corrupted page CRC")
    ctx.assert_true(
        "warning" in info_res.stdout_text.lower() or "error" in info_res.stdout_text.lower(),
        msg=f"Expected warning/error diagnostic on bad CRC, got: {info_res.stdout_text!r}",
    )

    wav_path = ctx.tmp_dir / "bad_crc.wav"
    dec_res = ctx.run([str(opusdec), str(bad_path), str(wav_path)])
    _assert_not_crashed(ctx, dec_res.returncode, "opusdec on bad CRC page")


@register_test(
    "F18-T2-02",
    tier=2,
    features=("F18",),
    description="Missing BOS flag on page 0 rejected by opusinfo and opusdec",
)
def test_f18_t2_02_strip_bos_flag(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags = ogg_opus.build_opus_tags(vendor="f18-no-bos")
    valid = ogg_opus.build_ogg_opus_stream(
        head, tags, _make_valid_audio_packets(6), serial=0x18020200, packets_per_page=6
    )
    pages, _ = ogg.parse_ogg_pages(valid)
    raw_pages = [p.raw_bytes for p in pages]
    raw_pages[0] = ogg.strip_bos_flag(raw_pages[0])

    bad_path = ctx.tmp_dir / "no_bos.opus"
    bad_path.write_bytes(b"".join(raw_pages))

    info_res = ctx.run([str(opusinfo), str(bad_path)])
    ctx.assert_rc(info_res, 1, msg="opusinfo must flag missing BOS flag (exit 1)")

    dec_res = ctx.run([str(opusdec), str(bad_path), str(ctx.tmp_dir / "no_bos.wav")])
    ctx.assert_rc_nonzero(dec_res, msg="opusdec must reject Ogg stream missing BOS flag")
    _assert_not_crashed(ctx, dec_res.returncode, "opusdec missing BOS")


@register_test(
    "F18-T2-03",
    tier=2,
    features=("F18",),
    description="Valid-CRC page appended after EOS flag triggers opusinfo constraint violation",
)
def test_f18_t2_03_page_after_eos(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")

    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags = ogg_opus.build_opus_tags(vendor="f18-after-eos")
    serial = 0x18020300
    valid = ogg_opus.build_ogg_opus_stream(
        head, tags, _make_valid_audio_packets(6), serial=serial, packets_per_page=6
    )
    pages, _ = ogg.parse_ogg_pages(valid)
    corrupted = ogg.append_page_after_eos(
        valid, serial=serial, next_seq=pages[-1].seq + 1, granule=pages[-1].granule + 960
    )

    bad_path = ctx.tmp_dir / "after_eos.opus"
    bad_path.write_bytes(corrupted)

    info_res = ctx.run([str(opusinfo), str(bad_path)])
    ctx.assert_rc(info_res, 1, msg="opusinfo must exit 1 on page after EOS")
    ctx.assert_true(
        "warning" in info_res.stdout_text.lower() or "error" in info_res.stdout_text.lower(),
        msg=f"Expected EOS violation diagnostic, got: {info_res.stdout_text!r}",
    )


@register_test(
    "F18-T2-04",
    tier=2,
    features=("F18",),
    description="Continuation page with 0 completed packets and non-(-1) granule triggers opusinfo error/warning",
)
def test_f18_t2_04_nonzero_granule_continuation_page(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")

    serial = 0x18020400
    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags = ogg_opus.build_opus_tags(vendor="f18-bad-cont-gp")
    p0 = ogg.build_ogg_page(head, ogg.encode_lacing(len(head)), serial=serial, seq=0, granule=0, flags=ogg.OGG_FLAG_BOS)
    p1 = ogg.build_ogg_page(tags, ogg.encode_lacing(len(tags)), serial=serial, seq=1, granule=0, flags=0)
    # Page 2: starts a packet (255x0xFF) with illegal granule=960 instead of -1
    p2 = ogg.make_nonzero_granule_continuation_page(serial=serial, seq=2, granule=960, flags=0)
    tail_pkt = ogg_opus.make_opus_packet(config=31, stereo=True)
    p3 = ogg.build_ogg_page(
        tail_pkt,
        ogg.encode_lacing(len(tail_pkt)),
        serial=serial,
        seq=3,
        granule=1920,
        flags=ogg.OGG_FLAG_CONTINUATION | ogg.OGG_FLAG_EOS,
    )

    bad_path = ctx.tmp_dir / "bad_cont_gp.opus"
    bad_path.write_bytes(p0 + p1 + p2 + p3)

    info_res = ctx.run([str(opusinfo), str(bad_path)])
    ctx.assert_rc(info_res, 1, msg="opusinfo must exit 1 on non-(-1) granule with 0 completed packets")
    ctx.assert_true(
        "warning" in info_res.stdout_text.lower() or "error" in info_res.stdout_text.lower(),
        msg=f"Expected granule diagnostic, got: {info_res.stdout_text!r}",
    )


@register_test(
    "F18-T2-05",
    tier=2,
    features=("F18",),
    description="Leading and mid-stream garbage holes reported by opusinfo while recovering valid pages",
)
def test_f18_t2_05_garbage_holes_resync(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")

    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags = ogg_opus.build_opus_tags(vendor="f18-hole-resync")
    valid = ogg_opus.build_ogg_opus_stream(
        head, tags, _make_valid_audio_packets(15), serial=0x18020500, packets_per_page=5
    )
    pages, _ = ogg.parse_ogg_pages(valid)
    split_offset = len(pages[0].raw_bytes) + len(pages[1].raw_bytes) + len(pages[2].raw_bytes)
    with_mid = ogg.inject_garbage_hole(valid, split_offset, garbage=b"\xAA\xBB\xCC\xDD" * 16)
    with_both = ogg.inject_garbage_hole(with_mid, 0, garbage=b"LEAD_JUNK_BYTES_" * 8)

    bad_path = ctx.tmp_dir / "garbage_holes.opus"
    bad_path.write_bytes(with_both)

    info_res = ctx.run([str(opusinfo), str(bad_path)])
    ctx.assert_rc(info_res, 1, msg="opusinfo must exit 1 when holes/garbage bytes exist")
    out_lower = info_res.stdout_text.lower()
    ctx.assert_true(
        "hole" in out_lower or "warning" in out_lower,
        msg=f"Expected hole warning in opusinfo stdout: {info_res.stdout_text!r}",
    )
    ctx.assert_in("opus", out_lower, msg="opusinfo should resync and identify remaining Opus stream")


@register_test(
    "F18-T2-06",
    tier=2,
    features=("F18",),
    description="Dropped interior page creating sequence gap flagged by opusinfo and survived by opusdec",
)
def test_f18_t2_06_page_sequence_gap(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags = ogg_opus.build_opus_tags(vendor="f18-seq-gap")
    valid = ogg_opus.build_ogg_opus_stream(
        head, tags, _make_valid_audio_packets(25), serial=0x18020600, packets_per_page=5
    )
    pages, _ = ogg.parse_ogg_pages(valid)
    gap_bytes = ogg.drop_page_create_seq_gap([p.raw_bytes for p in pages], drop_idx=3)

    bad_path = ctx.tmp_dir / "seq_gap.opus"
    bad_path.write_bytes(gap_bytes)

    info_res = ctx.run([str(opusinfo), str(bad_path)])
    ctx.assert_rc(info_res, 1, msg="opusinfo must exit 1 on page sequence gap")
    ctx.assert_true(
        "warning" in info_res.stdout_text.lower() or "hole" in info_res.stdout_text.lower(),
        msg=f"Expected sequence discontinuity warning, got: {info_res.stdout_text!r}",
    )

    dec_res = ctx.run([str(opusdec), str(bad_path), str(ctx.tmp_dir / "seq_gap.wav")])
    _assert_not_crashed(ctx, dec_res.returncode, "opusdec on sequence gap")


@register_test(
    "F18-T2-07",
    tier=2,
    features=("F18",),
    description="Muxing violation (BOS of stream 2 after non-BOS page of stream 1) flagged by opusinfo",
)
def test_f18_t2_07_muxing_violation(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")

    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags = ogg_opus.build_opus_tags(vendor="f18-mux-bad")
    s1 = ogg_opus.build_ogg_opus_stream(
        head, tags, _make_valid_audio_packets(6), serial=0x18020701, packets_per_page=3
    )
    s2 = ogg_opus.build_ogg_opus_stream(
        head, tags, _make_valid_audio_packets(6), serial=0x18020702, packets_per_page=3
    )
    p1, _ = ogg.parse_ogg_pages(s1)
    p2, _ = ogg.parse_ogg_pages(s2)
    bad_mux = ogg.create_muxing_violation([p.raw_bytes for p in p1], [p.raw_bytes for p in p2])

    bad_path = ctx.tmp_dir / "mux_violation.ogg"
    bad_path.write_bytes(bad_mux)

    info_res = ctx.run([str(opusinfo), str(bad_path)])
    ctx.assert_rc(info_res, 1, msg="opusinfo must exit 1 on muxing/BOS ordering violation")
    _assert_not_crashed(ctx, info_res.returncode, "opusinfo mux violation")


@register_test(
    "F18-T2-08",
    tier=2,
    features=("F18",),
    description="Edge serials (0 and 0xFFFFFFFF) accepted; invalid Ogg version=1 and truncated 15B OggS rejected",
)
def test_f18_t2_08_edge_serials_bad_version_truncated(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags = ogg_opus.build_opus_tags(vendor="f18-edge-serial")

    for edge_serial, label in ((0x00000000, "zero"), (0xFFFFFFFF, "max")):
        stream = ogg_opus.build_ogg_opus_stream(
            head, tags, _make_valid_audio_packets(4), serial=edge_serial, packets_per_page=4
        )
        p = ctx.tmp_dir / f"serial_{label}.opus"
        p.write_bytes(stream)
        info_res = ctx.run([str(opusinfo), str(p)])
        ctx.assert_rc(info_res, 0, msg=f"Valid edge serial {label} must be accepted by opusinfo")

    # Invalid Ogg version=1
    valid = ogg_opus.build_ogg_opus_stream(
        head, tags, _make_valid_audio_packets(4), serial=0x18020800, packets_per_page=4
    )
    pages, _ = ogg.parse_ogg_pages(valid)
    raw_pages = [p.raw_bytes for p in pages]
    raw_pages[0] = ogg.set_invalid_ogg_version(raw_pages[0], version=1)
    bad_ver = ctx.tmp_dir / "bad_ogg_ver.opus"
    bad_ver.write_bytes(b"".join(raw_pages))

    info_ver = ctx.run([str(opusinfo), str(bad_ver)])
    ctx.assert_rc(info_ver, 1, msg="opusinfo must reject Ogg version=1")
    dec_ver = ctx.run([str(opusdec), str(bad_ver), str(ctx.tmp_dir / "bad_ver.wav")])
    ctx.assert_rc_nonzero(dec_ver, msg="opusdec must reject Ogg version=1")
    _assert_not_crashed(ctx, dec_ver.returncode, "opusdec Ogg version=1")

    # Truncated 15-byte OggS file
    trunc = ctx.tmp_dir / "trunc_15b.opus"
    trunc.write_bytes(valid[:15])
    info_trunc = ctx.run([str(opusinfo), str(trunc)])
    ctx.assert_rc(info_trunc, 1, msg="opusinfo must reject truncated 15B OggS")
    dec_trunc = ctx.run([str(opusdec), str(trunc), str(ctx.tmp_dir / "trunc.wav")])
    ctx.assert_rc_nonzero(dec_trunc, msg="opusdec must reject truncated 15B OggS")
    _assert_not_crashed(ctx, dec_trunc.returncode, "opusdec truncated 15B")


# ======================================================================
# Feature Area F19: ogg-opus Headers & Tags — 8 Tier 1 + 10 Tier 2 = 18 tests
# ======================================================================


@register_test(
    "F19-T1-01",
    tier=1,
    features=("F19",),
    description="OpusHead Family 0 (mono 48k gain=0 and stereo 44.1k gain=-2dB) parsed accurately",
)
def test_f19_t1_01_opushead_family0(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    head_m = ogg_opus.build_opus_head(
        channels=1, pre_skip=312, input_sample_rate=48000, output_gain=0, mapping_family=0
    )
    tags = ogg_opus.build_opus_tags(vendor="f19-fam0")
    p_m = ctx.tmp_dir / "fam0_mono.opus"
    p_m.write_bytes(
        ogg_opus.build_ogg_opus_stream(head_m, tags, _make_valid_audio_packets(6, stereo=False))
    )
    res_m = ctx.run([str(opusinfo), str(p_m)])
    ctx.assert_rc(res_m, 0)
    ctx.assert_in("Channels: 1", res_m.stdout_text)
    ctx.assert_in("312", res_m.stdout_text)
    ctx.assert_in("48000", res_m.stdout_text)

    head_s = ogg_opus.build_opus_head(
        channels=2, pre_skip=384, input_sample_rate=44100, output_gain=-512, mapping_family=0
    )
    p_s = ctx.tmp_dir / "fam0_stereo.opus"
    p_s.write_bytes(
        ogg_opus.build_ogg_opus_stream(head_s, tags, _make_valid_audio_packets(6, stereo=True))
    )
    res_s = ctx.run([str(opusinfo), str(p_s)])
    ctx.assert_rc(res_s, 0)
    ctx.assert_in("Channels: 2", res_s.stdout_text)
    ctx.assert_in("384", res_s.stdout_text)
    ctx.assert_in("44100", res_s.stdout_text)
    ctx.assert_in("-2", res_s.stdout_text)

    dec_s = ctx.run([str(opusdec), "--quiet", str(p_s), str(ctx.tmp_dir / "fam0_stereo.wav")])
    ctx.assert_rc(dec_s, 0)


@register_test(
    "F19-T1-02",
    tier=1,
    features=("F19",),
    description="OpusHead Family 1 (5.1 and 7.1 Vorbis surround) accepted by opusinfo and opusdec",
)
def test_f19_t1_02_opushead_family1_surround(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    tags = ogg_opus.build_opus_tags(vendor="f19-fam1")
    configs = [
        ("51", 6, 4, 2, (0, 4, 1, 2, 3, 5)),
        ("71", 8, 5, 3, (0, 6, 1, 2, 3, 4, 5, 7)),
    ]
    for label, ch, n_st, m_cp, cmap in configs:
        head = ogg_opus.build_opus_head(
            channels=ch,
            pre_skip=312,
            input_sample_rate=48000,
            mapping_family=1,
            stream_count=n_st,
            coupled_count=m_cp,
            channel_mapping=cmap,
        )
        pkt = ogg_opus.make_multistream_opus_packet(n_st, m_cp, config=31)
        p = ctx.tmp_dir / f"fam1_{label}.opus"
        p.write_bytes(
            ogg_opus.build_ogg_opus_stream(head, tags, [(pkt, 960)] * 6, serial=0x19010200 + ch)
        )
        res_i = ctx.run([str(opusinfo), str(p)])
        ctx.assert_rc(res_i, 0, msg=f"opusinfo failed on Family 1 {label}")
        ctx.assert_in(f"Channels: {ch}", res_i.stdout_text)
        ctx.assert_in("Channel Mapping Family: 1", res_i.stdout_text)

        wav_out = ctx.tmp_dir / f"fam1_{label}.wav"
        res_d = ctx.run([str(opusdec), "--quiet", str(p), str(wav_out)])
        ctx.assert_rc(res_d, 0, msg=f"opusdec failed on Family 1 {label}")
        ctx.require_file(wav_out, label=f"Family 1 {label} WAV")
        decoded = probes.parse_wav_or_fail(ctx, wav_out.read_bytes(), label=f"Family 1 {label} WAV")
        ctx.assert_eq(decoded.channels, ch)


@register_test(
    "F19-T1-03",
    tier=1,
    features=("F19",),
    description="OpusHead Family 1 silent channel 255 outputs exact 0.0 on mapped silent channels",
)
def test_f19_t1_03_opushead_silent_channel_255(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    # Encode real stereo audio packets, then repackage into a 4ch Family-1 stream [0, 1, 255, 255]
    stereo_samples = pcm.gen_sine(48000, 14400, channels=2, base_freq=440.0, ch_step_hz=220.0, amp=0.5)
    src_opus = _encode_wav_to_opus(ctx, stereo_samples, 48000, 2, stem="f19_silent_src")
    head_4ch = ogg_opus.build_opus_head(
        channels=4,
        pre_skip=probes.parse_ogg_opus_or_fail(
            ctx, src_opus.read_bytes(), label="f19_silent_src.opus"
        )[0].head.pre_skip,
        input_sample_rate=48000,
        mapping_family=1,
        stream_count=1,
        coupled_count=1,
        channel_mapping=(0, 1, 255, 255),
    )
    rebuilt = _rewrite_opus_head_and_tags(ctx, src_opus.read_bytes(), new_head=head_4ch)
    out_opus = ctx.tmp_dir / "silent_255.opus"
    out_opus.write_bytes(rebuilt)

    info_res = ctx.run([str(opusinfo), str(out_opus)])
    ctx.assert_rc(info_res, 0, msg="opusinfo rejected valid silent channel 255 mapping")

    wav_out = ctx.tmp_dir / "silent_255.wav"
    dec_res = ctx.run([str(opusdec), "--quiet", "--float", str(out_opus), str(wav_out)])
    ctx.assert_rc(dec_res, 0, msg="opusdec failed on silent channel 255 mapping")
    ctx.require_file(wav_out, label="silent_255.wav")
    decoded = probes.parse_wav_or_fail(ctx, wav_out.read_bytes(), label="silent_255.wav")
    ctx.assert_eq(decoded.channels, 4)
    ch = pcm.deinterleave(decoded.samples, 4)
    ctx.assert_gt(pcm.rms(ch[0]), 0.1, msg="Active channel 0 should contain decoded sine")
    ctx.assert_gt(pcm.rms(ch[1]), 0.1, msg="Active channel 1 should contain decoded sine")
    ctx.assert_eq(pcm.peak_abs(ch[2]), 0.0, msg="Silent channel 2 (map=255) must be exact 0.0")
    ctx.assert_eq(pcm.peak_abs(ch[3]), 0.0, msg="Silent channel 3 (map=255) must be exact 0.0")


@register_test(
    "F19-T1-04",
    tier=1,
    features=("F19",),
    description="OpusHead Family 2 (RFC 8486 Ambisonics ACN/SN3D): 4ch FOA and 6ch FOA+non-diegetic",
)
def test_f19_t1_04_opushead_family2_ambisonics(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")
    tags = ogg_opus.build_opus_tags(vendor="f19-fam2")

    for label, ch, n_st, m_cp, cmap in (
        ("foa4", 4, 4, 0, (0, 1, 2, 3)),
        ("foa6", 6, 5, 1, (0, 1, 2, 3, 4, 5)),
    ):
        head = ogg_opus.build_opus_head(
            channels=ch,
            pre_skip=312,
            input_sample_rate=48000,
            mapping_family=2,
            stream_count=n_st,
            coupled_count=m_cp,
            channel_mapping=cmap,
        )
        pkt = ogg_opus.make_multistream_opus_packet(n_st, m_cp, config=31)
        p = ctx.tmp_dir / f"fam2_{label}.opus"
        p.write_bytes(ogg_opus.build_ogg_opus_stream(head, tags, [(pkt, 960)] * 6, serial=0x19010400 + ch))

        info_res = ctx.run([str(opusinfo), str(p)])
        ctx.assert_rc(info_res, 0, msg=f"opusinfo failed on Family 2 {label}")
        ctx.assert_in("Channel Mapping Family: 2", info_res.stdout_text)
        ctx.assert_in(f"Channels: {ch}", info_res.stdout_text)

        wav_out = ctx.tmp_dir / f"fam2_{label}.wav"
        dec_res = ctx.run([str(opusdec), "--quiet", str(p), str(wav_out)])
        ctx.assert_rc(dec_res, 0, msg=f"opusdec failed on Family 2 {label}")
        ctx.require_file(wav_out, label=f"Family 2 {label} WAV")
        decoded = probes.parse_wav_or_fail(ctx, wav_out.read_bytes(), label=f"Family 2 {label} WAV")
        ctx.assert_eq(decoded.channels, ch)


@register_test(
    "F19-T1-05",
    tier=1,
    features=("F19",),
    description="OpusHead Family 3 (RFC 8486 Ambisonics projection) Q15 demixing matrix printed & decoded",
)
def test_f19_t1_05_opushead_family3_projection(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    mat = ogg_opus.make_identity_demix_matrix(4, 4)
    head = ogg_opus.build_opus_head(
        channels=4,
        pre_skip=312,
        input_sample_rate=48000,
        mapping_family=3,
        stream_count=2,
        coupled_count=2,
        demix_matrix=mat,
    )
    tags = ogg_opus.build_opus_tags(vendor="f19-fam3")
    pkt = ogg_opus.make_multistream_opus_packet(2, 2, config=31)
    p = ctx.tmp_dir / "fam3_foa.opus"
    p.write_bytes(ogg_opus.build_ogg_opus_stream(head, tags, [(pkt, 960)] * 6, serial=0x19010500))

    info_res = ctx.run([str(opusinfo), str(p)])
    ctx.assert_rc(info_res, 0, msg="opusinfo failed on Family 3 Ambisonics projection")
    ctx.assert_in("Channel Mapping Family: 3", info_res.stdout_text)
    ctx.assert_in("Demixing Matrix", info_res.stdout_text)
    ctx.assert_in("32767", info_res.stdout_text)

    wav_out = ctx.tmp_dir / "fam3_foa.wav"
    dec_res = ctx.run([str(opusdec), "--quiet", str(p), str(wav_out)])
    ctx.assert_rc(dec_res, 0, msg="opusdec failed on Family 3 Ambisonics projection")
    ctx.require_file(wav_out, label="Family 3 FOA WAV")
    decoded = probes.parse_wav_or_fail(ctx, wav_out.read_bytes(), label="Family 3 FOA WAV")
    ctx.assert_eq(decoded.channels, 4)


@register_test(
    "F19-T1-06",
    tier=1,
    features=("F19",),
    description="OpusHead Family 255 (10ch discrete) accepted by opusinfo; OpusHead::parse preserves family 255",
)
def test_f19_t1_06_opushead_family255_discrete(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")

    head = ogg_opus.build_opus_head(
        channels=10,
        pre_skip=312,
        input_sample_rate=48000,
        mapping_family=255,
        stream_count=10,
        coupled_count=0,
        channel_mapping=tuple(range(10)),
    )
    tags = ogg_opus.build_opus_tags(vendor="f19-fam255")
    pkt = ogg_opus.make_multistream_opus_packet(10, 0, config=31)
    p = ctx.tmp_dir / "fam255_10ch.opus"
    p.write_bytes(ogg_opus.build_ogg_opus_stream(head, tags, [(pkt, 960)] * 4, serial=0x19010600))

    info_res = ctx.run([str(opusinfo), str(p)])
    ctx.assert_rc(info_res, 0, msg="opusinfo failed on valid Family 255 10ch discrete stream")
    ctx.assert_in("Channels: 10", info_res.stdout_text)
    ctx.assert_in("Channel Mapping Family: 255", info_res.stdout_text)

    # Also verify via opusdec that Family 255 does not crash (opusfile rejects with OP_EIMPL)
    opusdec = ctx.require_bin("opusdec")
    dec_res = ctx.run([str(opusdec), str(p), str(ctx.tmp_dir / "fam255.wav")])
    _assert_not_crashed(ctx, dec_res.returncode, "opusdec on Family 255")


@register_test(
    "F19-T1-07",
    tier=1,
    features=("F19",),
    description="OpusHead minor version forward compatibility (version=2 and version=15 with trailing bytes)",
)
def test_f19_t1_07_opushead_minor_version_trailing(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")
    tags = ogg_opus.build_opus_tags(vendor="f19-minor-ver")

    for ver in (2, 15):
        head = ogg_opus.build_opus_head(
            channels=2,
            version=ver,
            pre_skip=312,
            input_sample_rate=48000,
            mapping_family=0,
            trailing_bytes=b"\xde\xad\xbe\xef\x01\x02\x03\x04",
        )
        p = ctx.tmp_dir / f"head_v{ver}.opus"
        p.write_bytes(ogg_opus.build_ogg_opus_stream(head, tags, _make_valid_audio_packets(6), serial=0x19010700 + ver))

        info_res = ctx.run([str(opusinfo), str(p)])
        ctx.assert_rc(info_res, 0, msg=f"opusinfo must accept OpusHead version={ver} with trailing bytes")
        ctx.assert_in("Channels: 2", info_res.stdout_text)

        out_wav = ctx.tmp_dir / f"head_v{ver}.wav"
        dec_res = ctx.run([str(opusdec), "--quiet", "--rate", "48000", str(p), str(out_wav)])
        ctx.assert_rc(dec_res, 0, msg=f"opusdec must accept OpusHead version={ver} with trailing bytes")
        ctx.require_file(out_wav, label=f"decoded v{ver} WAV")
        ctx.assert_eq(
            probes.parse_wav_or_fail(ctx, out_wav.read_bytes(), label=f"decoded v{ver} WAV").num_frames,
            6 * 960 - 312,
        )


@register_test(
    "F19-T1-08",
    tier=1,
    features=("F19",),
    description="OpusTags UTF-8 comments, R128 gains, PNG/JPEG METADATA_BLOCK_PICTURE, 512B padding & binary suffix",
)
def test_f19_t1_08_opustags_full_suite(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")

    png_32 = images.make_png_32x32()
    jpg_64 = images.make_jpeg(64, 64, components=3)
    pic1 = ogg_opus.make_picture_comment(1, "image/png", "Icon32", 32, 32, 24, 0, png_32)
    pic3 = ogg_opus.make_picture_comment(3, "image/jpeg", "Cover64", 64, 64, 24, 0, jpg_64)

    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags_pad = ogg_opus.build_opus_tags(
        vendor="f19-tags-full",
        comments=(
            "TITLE=テスト🎵",
            ogg_opus.r128_gain_tag("track", -256),
            ogg_opus.r128_gain_tag("album", 128),
            pic1,
            pic3,
        ),
        padding_bytes=512,
    )
    p_pad = ctx.tmp_dir / "tags_padded.opus"
    p_pad.write_bytes(ogg_opus.build_ogg_opus_stream(head, tags_pad, _make_valid_audio_packets(6)))

    res_pad = ctx.run([str(opusinfo), str(p_pad)])
    ctx.assert_rc(res_pad, 0, msg="opusinfo failed on full valid OpusTags with 512B zero padding")
    ctx.assert_in("テスト🎵", res_pad.stdout_text)
    ctx.assert_in("R128_TRACK_GAIN=-256", res_pad.stdout_text)
    ctx.assert_in("R128_ALBUM_GAIN=128", res_pad.stdout_text)
    ctx.assert_in("32x32", res_pad.stdout_text)
    ctx.assert_in("64x64", res_pad.stdout_text)

    # Separate file with legal RFC 7845 §5.2 binary suffix (bit 0 == 1)
    tags_bin = ogg_opus.build_opus_tags(
        vendor="f19-tags-bin",
        comments=("TITLE=BinarySuffixTest",),
        binary_suffix=b"\x01\xaa\xbb\xcc\xdd",
    )
    p_bin = ctx.tmp_dir / "tags_binsuffix.opus"
    p_bin.write_bytes(ogg_opus.build_ogg_opus_stream(head, tags_bin, _make_valid_audio_packets(6)))

    res_bin = ctx.run([str(opusinfo), str(p_bin)])
    ctx.assert_rc(res_bin, 0, msg="opusinfo must accept OpusTags with legal binary suffix (bit0=1)")
    ctx.assert_in("BinarySuffixTest", res_bin.stdout_text)


@register_test(
    "F19-T2-01",
    tier=2,
    features=("F19",),
    description="OpusHead unsupported major versions (version=16 and version=255) rejected",
)
def test_f19_t2_01_opushead_bad_major_version(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")
    tags = ogg_opus.build_opus_tags(vendor="f19-bad-ver")

    for ver in (16, 255):
        head = ogg_opus.build_opus_head(channels=2, version=ver, pre_skip=312, input_sample_rate=48000)
        p = ctx.tmp_dir / f"bad_ver_{ver}.opus"
        p.write_bytes(ogg_opus.build_ogg_opus_stream(head, tags, _make_valid_audio_packets(4)))
        ctx.assert_rc(ctx.run([str(opusinfo), str(p)]), 1, msg=f"opusinfo must reject version={ver}")
        dec_res = ctx.run([str(opusdec), str(p), str(ctx.tmp_dir / f"bad_ver_{ver}.wav")])
        ctx.assert_rc_nonzero(dec_res, msg=f"opusdec must reject version={ver}")
        _assert_not_crashed(ctx, dec_res.returncode, f"opusdec version={ver}")


@register_test(
    "F19-T2-02",
    tier=2,
    features=("F19",),
    description="OpusHead version=1 and version=0 with illegal trailing byte rejected (RFC 7845 §5.1)",
)
def test_f19_t2_02_opushead_v0_v1_trailing_rejected(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")
    tags = ogg_opus.build_opus_tags(vendor="f19-v1-trail")

    for ver in (0, 1):
        head = ogg_opus.build_opus_head(
            channels=2, version=ver, pre_skip=312, input_sample_rate=48000, trailing_bytes=b"\x00"
        )
        p = ctx.tmp_dir / f"v{ver}_trail.opus"
        p.write_bytes(ogg_opus.build_ogg_opus_stream(head, tags, _make_valid_audio_packets(4)))
        ctx.assert_rc(ctx.run([str(opusinfo), str(p)]), 1, msg=f"opusinfo must reject v{ver} trailing byte")
        dec_res = ctx.run([str(opusdec), str(p), str(ctx.tmp_dir / f"v{ver}_trail.wav")])
        ctx.assert_rc_nonzero(dec_res, msg=f"opusdec must reject v{ver} trailing byte")


@register_test(
    "F19-T2-03",
    tier=2,
    features=("F19",),
    description="OpusHead channels=0, truncated 18B, and wrong magic 'OpusHed!' rejected without panic",
)
def test_f19_t2_03_opushead_zero_ch_truncated_magic(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")
    tags = ogg_opus.build_opus_tags(vendor="f19-bad-head")

    bad_heads = [
        ("ch0", ogg_opus.build_opus_head(channels=0, pre_skip=312, input_sample_rate=48000)),
        ("trunc18", ogg_opus.build_opus_head(channels=2)[:18]),
        ("badmagic", b"OpusHed!" + ogg_opus.build_opus_head(channels=2)[8:]),
    ]
    for label, head_b in bad_heads:
        p = ctx.tmp_dir / f"head_{label}.opus"
        p.write_bytes(ogg_opus.build_ogg_opus_stream(head_b, tags, _make_valid_audio_packets(4)))
        dec_res = ctx.run([str(opusdec), str(p), str(ctx.tmp_dir / f"head_{label}.wav")])
        ctx.assert_rc_nonzero(dec_res, msg=f"opusdec must reject {label}")
        _assert_not_crashed(ctx, dec_res.returncode, f"opusdec {label}")
        info_res = ctx.run([str(opusinfo), str(p)])
        _assert_not_crashed(ctx, info_res.returncode, f"opusinfo {label}")
        if label != "badmagic":
            ctx.assert_rc(info_res, 1, msg=f"opusinfo must exit 1 on {label}")


@register_test(
    "F19-T2-04",
    tier=2,
    features=("F19",),
    description="OpusHead invalid mapping tables (fam0 C=3, fam1 C=9, N=0, M>N, N+M>255, map>=N+M) rejected",
)
def test_f19_t2_04_opushead_invalid_mapping_tables(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")
    tags = ogg_opus.build_opus_tags(vendor="f19-bad-map")

    cases = [
        ("fam0_c3", ogg_opus.build_opus_head(channels=3, mapping_family=0)),
        (
            "fam1_c9",
            ogg_opus.build_opus_head(
                channels=9, mapping_family=1, stream_count=9, coupled_count=0, channel_mapping=tuple(range(9))
            ),
        ),
        (
            "fam1_n0",
            ogg_opus.build_opus_head(
                channels=2, mapping_family=1, stream_count=0, coupled_count=0, channel_mapping=(255, 255)
            ),
        ),
        (
            "fam1_m_gt_n",
            ogg_opus.build_opus_head(
                channels=2, mapping_family=1, stream_count=1, coupled_count=2, channel_mapping=(0, 1)
            ),
        ),
        (
            "fam1_nm_gt_255",
            ogg_opus.build_opus_head(
                channels=2, mapping_family=1, stream_count=200, coupled_count=100, channel_mapping=(0, 1)
            ),
        ),
        (
            "fam1_map_oob",
            ogg_opus.build_opus_head(
                channels=2, mapping_family=1, stream_count=1, coupled_count=1, channel_mapping=(0, 2)
            ),
        ),
    ]
    for label, head_b in cases:
        p = ctx.tmp_dir / f"map_{label}.opus"
        p.write_bytes(ogg_opus.build_ogg_opus_stream(head_b, tags, _make_valid_audio_packets(4)))
        ctx.assert_rc(ctx.run([str(opusinfo), str(p)]), 1, msg=f"opusinfo must reject {label}")
        dec_res = ctx.run([str(opusdec), str(p), str(ctx.tmp_dir / f"map_{label}.wav")])
        ctx.assert_rc_nonzero(dec_res, msg=f"opusdec must reject {label}")
        _assert_not_crashed(ctx, dec_res.returncode, f"opusdec {label}")


@register_test(
    "F19-T2-05",
    tier=2,
    features=("F19",),
    description="OpusHead invalid Ambisonics (Family 2 C=5; Family 3 truncated demix matrix) rejected",
)
def test_f19_t2_05_opushead_invalid_ambisonics(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")
    tags = ogg_opus.build_opus_tags(vendor="f19-bad-ambix")

    bad_fam2 = ogg_opus.build_opus_head(
        channels=5, mapping_family=2, stream_count=5, coupled_count=0, channel_mapping=(0, 1, 2, 3, 4)
    )
    good_fam3 = ogg_opus.build_opus_head(
        channels=4, mapping_family=3, stream_count=2, coupled_count=2, demix_matrix=ogg_opus.make_identity_demix_matrix(4, 4)
    )
    trunc_fam3 = good_fam3[:-2]

    for label, head_b in (("fam2_c5", bad_fam2), ("fam3_trunc_mat", trunc_fam3)):
        p = ctx.tmp_dir / f"{label}.opus"
        p.write_bytes(ogg_opus.build_ogg_opus_stream(head_b, tags, _make_valid_audio_packets(4)))
        ctx.assert_rc(ctx.run([str(opusinfo), str(p)]), 1, msg=f"opusinfo must reject {label}")
        dec_res = ctx.run([str(opusdec), str(p), str(ctx.tmp_dir / f"{label}.wav")])
        ctx.assert_rc_nonzero(dec_res, msg=f"opusdec must reject {label}")
        _assert_not_crashed(ctx, dec_res.returncode, f"opusdec {label}")


@register_test(
    "F19-T2-06",
    tier=2,
    features=("F19",),
    description="OpusTags invalid UTF-8 sequences (overlong, surrogate, truncated, bare continuation) flagged",
)
def test_f19_t2_06_opustags_invalid_utf8(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)

    bad_utf8_cases = [
        ("overlong", b"TITLE=\xc0\xaf"),
        ("surrogate", b"TITLE=\xed\xa0\x80"),
        ("truncated", b"TITLE=\xe2\x82"),
        ("bare_cont", b"TITLE=\x80"),
    ]
    for label, raw_comment in bad_utf8_cases:
        tags = ogg_opus.build_opus_tags(vendor="f19-bad-utf8", raw_comment_entries=(raw_comment,))
        p = ctx.tmp_dir / f"utf8_{label}.opus"
        p.write_bytes(ogg_opus.build_ogg_opus_stream(head, tags, _make_valid_audio_packets(4)))
        info_res = ctx.run([str(opusinfo), str(p)])
        ctx.assert_rc(info_res, 1, msg=f"opusinfo must flag invalid UTF-8 ({label})")
        ctx.assert_in("utf-8", info_res.stdout_text.lower(), msg=f"Expected UTF-8 warning for {label}")


@register_test(
    "F19-T2-07",
    tier=2,
    features=("F19",),
    description="OpusTags truncated and integer-overflow length fields rejected without OOM or panic",
)
def test_f19_t2_07_opustags_overflow_lengths(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")
    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)

    bad_tags = [
        ("vendor_u32_max", b"OpusTags" + struct.pack("<I", 0xFFFFFFFF) + b"abc"),
        ("count_u32_max", b"OpusTags" + struct.pack("<I", 3) + b"abc" + struct.pack("<I", 0xFFFFFFFF)),
        (
            "comment_len_oob",
            b"OpusTags" + struct.pack("<I", 3) + b"abc" + struct.pack("<II", 1, 999999) + b"TITLE=x",
        ),
    ]
    for label, tags_b in bad_tags:
        p = ctx.tmp_dir / f"tags_{label}.opus"
        p.write_bytes(ogg_opus.build_ogg_opus_stream(head, tags_b, _make_valid_audio_packets(4)))
        ctx.assert_rc(ctx.run([str(opusinfo), str(p)]), 1, msg=f"opusinfo must reject {label}")
        dec_res = ctx.run([str(opusdec), str(p), str(ctx.tmp_dir / f"tags_{label}.wav")])
        ctx.assert_rc_nonzero(dec_res, msg=f"opusdec must reject {label}")
        _assert_not_crashed(ctx, dec_res.returncode, f"opusdec {label}")


@register_test(
    "F19-T2-08",
    tier=2,
    features=("F19",),
    description="OpusTags malformed R128_TRACK_GAIN ignored cleanly and falls back to subsequent valid tag",
)
def test_f19_t2_08_opustags_malformed_r128(ctx: TestContext) -> None:
    opusdec = ctx.require_bin("opusdec")

    base_samples = pcm.gen_sine(48000, 14400, channels=2, base_freq=440.0, amp=0.4)
    src_opus = _encode_wav_to_opus(ctx, base_samples, 48000, 2, stem="f19_r128_base")
    src_bytes = src_opus.read_bytes()

    # Decode unity baseline
    base_wav = ctx.tmp_dir / "r128_unity.wav"
    ctx.assert_rc(ctx.run([str(opusdec), "--quiet", "--float", str(src_opus), str(base_wav)]), 0)
    ctx.require_file(base_wav, label="r128_unity.wav")
    unity_rms = pcm.rms(
        pcm.deinterleave(probes.parse_wav_or_fail(ctx, base_wav.read_bytes(), label="r128_unity.wav").samples, 2)[0]
    )

    # Malformed-only R128 tags -> ignored (RMS stays ~unity)
    malformed_tags = ogg_opus.build_opus_tags(
        vendor="f19-bad-r128",
        comments=(
            "R128_TRACK_GAIN=+256",
            "R128_TRACK_GAIN=99999",
            "R128_TRACK_GAIN=-40000",
            "R128_TRACK_GAIN=abc",
            "R128_TRACK_GAIN=256 dB",
        ),
    )
    p_mal = ctx.tmp_dir / "r128_malformed.opus"
    p_mal.write_bytes(_rewrite_opus_head_and_tags(ctx, src_bytes, new_tags=malformed_tags))
    w_mal = ctx.tmp_dir / "r128_malformed.wav"
    ctx.assert_rc(ctx.run([str(opusdec), "--quiet", "--float", str(p_mal), str(w_mal)]), 0)
    ctx.require_file(w_mal, label="r128_malformed.wav")
    mal_rms = pcm.rms(
        pcm.deinterleave(probes.parse_wav_or_fail(ctx, w_mal.read_bytes(), label="r128_malformed.wav").samples, 2)[0]
    )
    db_diff_mal = 20.0 * math.log10(max(mal_rms, 1e-12) / max(unity_rms, 1e-12))
    ctx.assert_le(abs(db_diff_mal), 0.5, msg=f"Malformed R128 should be ignored (0 dB), got {db_diff_mal:.2f} dB")

    # Malformed followed by valid R128_TRACK_GAIN=-1536 (-6 dB) -> fallback applies -6 dB
    fallback_tags = ogg_opus.build_opus_tags(
        vendor="f19-fallback-r128",
        comments=("R128_TRACK_GAIN=+256", "R128_TRACK_GAIN=abc", "R128_TRACK_GAIN=-1536"),
    )
    p_fb = ctx.tmp_dir / "r128_fallback.opus"
    p_fb.write_bytes(_rewrite_opus_head_and_tags(ctx, src_bytes, new_tags=fallback_tags))
    w_fb = ctx.tmp_dir / "r128_fallback.wav"
    ctx.assert_rc(ctx.run([str(opusdec), "--quiet", "--float", str(p_fb), str(w_fb)]), 0)
    ctx.require_file(w_fb, label="r128_fallback.wav")
    fb_rms = pcm.rms(
        pcm.deinterleave(probes.parse_wav_or_fail(ctx, w_fb.read_bytes(), label="r128_fallback.wav").samples, 2)[0]
    )
    db_diff_fb = 20.0 * math.log10(max(fb_rms, 1e-12) / max(unity_rms, 1e-12))
    ctx.assert_le(
        abs(db_diff_fb - (-6.0)),
        0.75,
        msg=f"Fallback R128_TRACK_GAIN=-1536 should yield -6.0 dB, got {db_diff_fb:.2f} dB",
    )


@register_test(
    "F19-T2-09",
    tier=2,
    features=("F19",),
    description="OpusTags adversarial METADATA_BLOCK_PICTURE (bad b64, type 21, non-32x32/JPEG icon, dim mismatch, dup type 1)",
)
def test_f19_t2_09_opustags_adversarial_pictures(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)

    png32 = images.make_png_32x32()
    png64 = images.make_png_64x64()
    jpg32 = images.make_jpeg(32, 32, components=3)

    cases = [
        ("bad_b64", ("METADATA_BLOCK_PICTURE=!!!not_valid_base64!!!",)),
        ("type_21", (ogg_opus.make_picture_comment(21, "image/png", "BadType", 32, 32, 24, 0, png32),)),
        ("icon_64x64", (ogg_opus.make_picture_comment(1, "image/png", "TooBigIcon", 64, 64, 24, 0, png64),)),
        ("icon_jpeg", (ogg_opus.make_picture_comment(1, "image/jpeg", "JpegIcon", 32, 32, 24, 0, jpg32),)),
        ("dim_mismatch", (ogg_opus.make_picture_comment(3, "image/png", "Mismatch", 64, 64, 24, 0, png32),)),
        (
            "dup_type1",
            (
                ogg_opus.make_picture_comment(1, "image/png", "IconA", 32, 32, 24, 0, png32),
                ogg_opus.make_picture_comment(1, "image/png", "IconB", 32, 32, 24, 0, png32),
            ),
        ),
    ]
    for label, comment_tuple in cases:
        tags = ogg_opus.build_opus_tags(vendor="f19-bad-pic", comments=comment_tuple)
        p = ctx.tmp_dir / f"pic_{label}.opus"
        p.write_bytes(ogg_opus.build_ogg_opus_stream(head, tags, _make_valid_audio_packets(4)))
        info_res = ctx.run([str(opusinfo), str(p)])
        ctx.assert_rc(info_res, 1, msg=f"opusinfo must flag adversarial picture case: {label}")
        _assert_not_crashed(ctx, info_res.returncode, f"opusinfo picture {label}")


@register_test(
    "F19-T2-10",
    tier=2,
    features=("F19",),
    description="OpusTags missing '=', control char in tag name, and OpusHead pre_skip < 120 flagged by opusinfo",
)
def test_f19_t2_10_opustags_name_and_low_preskip(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    valid_head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)

    # 1. Missing '='
    t_noeq = ogg_opus.build_opus_tags(vendor="f19-noeq", raw_comment_entries=(b"NO_EQUALS_HERE",))
    p1 = ctx.tmp_dir / "tag_noeq.opus"
    p1.write_bytes(ogg_opus.build_ogg_opus_stream(valid_head, t_noeq, _make_valid_audio_packets(4)))
    ctx.assert_rc(ctx.run([str(opusinfo), str(p1)]), 1, msg="opusinfo must warn on tag missing '='")

    # 2. Control char in tag name
    t_ctrl = ogg_opus.build_opus_tags(vendor="f19-ctrl", raw_comment_entries=(b"BAD\x01NAME=val",))
    p2 = ctx.tmp_dir / "tag_ctrl.opus"
    p2.write_bytes(ogg_opus.build_ogg_opus_stream(valid_head, t_ctrl, _make_valid_audio_packets(4)))
    ctx.assert_rc(ctx.run([str(opusinfo), str(p2)]), 1, msg="opusinfo must warn on control char in tag name")

    # 3. pre_skip = 80 (< 120)
    low_head = ogg_opus.build_opus_head(channels=2, pre_skip=80, input_sample_rate=48000)
    t_ok = ogg_opus.build_opus_tags(vendor="f19-low-ps")
    p3 = ctx.tmp_dir / "low_preskip.opus"
    p3.write_bytes(ogg_opus.build_ogg_opus_stream(low_head, t_ok, _make_valid_audio_packets(4)))
    r3 = ctx.run([str(opusinfo), str(p3)])
    ctx.assert_rc(r3, 1, msg="opusinfo must warn on pre_skip < 120")
    ctx.assert_in("warning", r3.stdout_text.lower())


# ======================================================================
# Feature Area F20: ogg-opus Muxer, Demuxer & Seeking — 7 T1 + 8 T2 = 15 tests
# ======================================================================


@register_test(
    "F20-T1-01",
    tier=1,
    features=("F20",),
    description="Gapless exact non-frame-multiple 50000-sample pre-skip and end-trim round-trip",
)
def test_f20_t1_01_gapless_preskip_endtrim(ctx: TestContext) -> None:
    opusdec = ctx.require_bin("opusdec")

    samples = pcm.gen_sine(48000, 50000, channels=2, base_freq=440.0)
    opus_path = _encode_wav_to_opus(ctx, samples, 48000, 2, stem="f20_50000")

    streams = probes.parse_ogg_opus_or_fail(ctx, opus_path.read_bytes(), label="f20_50000.opus")
    ctx.assert_eq(len(streams), 1)
    st = streams[0]
    eos_gp = st.pages[-1].granule
    ctx.assert_eq(
        eos_gp - st.head.pre_skip,
        50000,
        msg=f"eos_granule ({eos_gp}) - pre_skip ({st.head.pre_skip}) must equal 50000",
    )

    wav_out = ctx.tmp_dir / "f20_50000_dec.wav"
    ctx.assert_rc(ctx.run([str(opusdec), "--quiet", "--rate", "48000", str(opus_path), str(wav_out)]), 0)
    ctx.require_file(wav_out, label="f20_50000_dec.wav")
    decoded = probes.parse_wav_or_fail(ctx, wav_out.read_bytes(), label="f20_50000_dec.wav")
    ctx.assert_eq(decoded.num_frames, 50000, msg="Decoded WAV must have exact 50000 frames")


@register_test(
    "F20-T1-02",
    tier=1,
    features=("F20",),
    description="Live-stream initial granule offset (first_gp > page_samples) decoded to exact 9288 samples",
)
def test_f20_t1_02_live_initial_granule_offset(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags = ogg_opus.build_opus_tags(vendor="f20-live-offset")
    stream = ogg_opus.build_ogg_opus_stream(
        head,
        tags,
        _make_valid_audio_packets(10),
        serial=0x20010200,
        initial_granule_offset=48000,
        packets_per_page=1,
    )
    p = ctx.tmp_dir / "live_offset.opus"
    p.write_bytes(stream)

    info_res = ctx.run([str(opusinfo), str(p)])
    ctx.assert_rc(info_res, 0, msg="opusinfo failed on live-stream initial granule offset")
    ctx.assert_in("0.193", info_res.stdout_text)

    wav_out = ctx.tmp_dir / "live_offset.wav"
    dec_res = ctx.run([str(opusdec), "--quiet", "--rate", "48000", str(p), str(wav_out)])
    ctx.assert_rc(dec_res, 0, msg="opusdec failed on live-stream initial granule offset")
    ctx.require_file(wav_out, label="live_offset.wav")
    decoded = probes.parse_wav_or_fail(ctx, wav_out.read_bytes(), label="live_offset.wav")
    ctx.assert_eq(decoded.num_frames, 9600 - 312, msg="Expected exact 9288 decoded frames")


@register_test(
    "F20-T1-03",
    tier=1,
    features=("F20",),
    description="Output gain (+6 dB OpusHead.output_gain) and R128_TRACK_GAIN (-6 dB) formula verification",
)
def test_f20_t1_03_gain_formula_verification(ctx: TestContext) -> None:
    opusdec = ctx.require_bin("opusdec")

    samples = pcm.gen_sine(48000, 14400, channels=2, base_freq=440.0, amp=0.25)
    src_opus = _encode_wav_to_opus(ctx, samples, 48000, 2, stem="f20_gain_src")
    src_bytes = src_opus.read_bytes()
    st = probes.parse_ogg_opus_or_fail(ctx, src_bytes, label="f20_gain_src.opus")[0]

    w_base = ctx.tmp_dir / "gain_base.wav"
    ctx.assert_rc(ctx.run([str(opusdec), "--quiet", "--float", str(src_opus), str(w_base)]), 0)
    ctx.require_file(w_base, label="gain_base.wav")
    rms_base = pcm.rms(
        pcm.deinterleave(probes.parse_wav_or_fail(ctx, w_base.read_bytes(), label="gain_base.wav").samples, 2)[0]
    )

    # +6.0 dB via OpusHead.output_gain = +1536
    head_plus6 = ogg_opus.build_opus_head(
        channels=2, pre_skip=st.head.pre_skip, input_sample_rate=48000, output_gain=1536
    )
    p_plus6 = ctx.tmp_dir / "gain_plus6.opus"
    p_plus6.write_bytes(_rewrite_opus_head_and_tags(ctx, src_bytes, new_head=head_plus6))
    w_plus6 = ctx.tmp_dir / "gain_plus6.wav"
    ctx.assert_rc(ctx.run([str(opusdec), "--quiet", "--float", str(p_plus6), str(w_plus6)]), 0)
    ctx.require_file(w_plus6, label="gain_plus6.wav")
    rms_p6 = pcm.rms(
        pcm.deinterleave(probes.parse_wav_or_fail(ctx, w_plus6.read_bytes(), label="gain_plus6.wav").samples, 2)[0]
    )
    db_p6 = 20.0 * math.log10(rms_p6 / rms_base)
    ctx.assert_le(abs(db_p6 - 6.0), 0.35, msg=f"Expected +6.0 dB header gain, got {db_p6:.2f} dB")

    # -6.0 dB via R128_TRACK_GAIN = -1536
    tags_minus6 = ogg_opus.build_opus_tags(
        vendor="f20-r128", comments=(ogg_opus.r128_gain_tag("track", -1536),)
    )
    p_minus6 = ctx.tmp_dir / "gain_minus6.opus"
    p_minus6.write_bytes(_rewrite_opus_head_and_tags(ctx, src_bytes, new_tags=tags_minus6))
    w_minus6 = ctx.tmp_dir / "gain_minus6.wav"
    ctx.assert_rc(ctx.run([str(opusdec), "--quiet", "--float", str(p_minus6), str(w_minus6)]), 0)
    ctx.require_file(w_minus6, label="gain_minus6.wav")
    rms_m6 = pcm.rms(
        pcm.deinterleave(probes.parse_wav_or_fail(ctx, w_minus6.read_bytes(), label="gain_minus6.wav").samples, 2)[0]
    )
    db_m6 = 20.0 * math.log10(rms_m6 / rms_base)
    ctx.assert_le(abs(db_m6 - (-6.0)), 0.35, msg=f"Expected -6.0 dB R128 gain, got {db_m6:.2f} dB")


@register_test(
    "F20-T1-04",
    tier=1,
    features=("F20",),
    description="Soft clipping on overshoot (peak ~2.0) keeps decoded float within [-1.0, +1.0] ceiling",
)
def test_f20_t1_04_soft_clipping_overshoot(ctx: TestContext) -> None:
    opusdec = ctx.require_bin("opusdec")

    overshoot = pcm.gen_overshoot(48000, 14400, channels=2, freq=440.0, peak=2.0)
    opus_path = _encode_wav_to_opus(
        ctx, overshoot, 48000, 2, stem="f20_overshoot", bits=32, is_float=True
    )
    wav_out = ctx.tmp_dir / "f20_overshoot_dec.wav"
    ctx.assert_rc(
        ctx.run([str(opusdec), "--quiet", "--float", "--gain", "6.0", str(opus_path), str(wav_out)]),
        0,
    )
    ctx.require_file(wav_out, label="softclip WAV")
    decoded = probes.parse_wav_or_fail(ctx, wav_out.read_bytes(), label="softclip WAV")
    ch0 = pcm.deinterleave(decoded.samples, 2)[0]
    ctx.assert_true(all(math.isfinite(x) for x in ch0), msg="Non-finite float sample detected")
    peak = pcm.peak_abs(ch0)
    ctx.assert_le(peak, 1.0005, msg=f"opus_pcm_soft_clip ceiling exceeded: peak={peak}")
    freq, _ = pcm.dominant_frequency(ch0, 48000, f_min=200.0, f_max=2000.0, step_hz=10.0)
    ctx.assert_le(abs(freq - 440.0), 15.0, msg=f"Soft-clipped tone lost 440 Hz fundamental (got {freq} Hz)")


@register_test(
    "F20-T1-05",
    tier=1,
    features=("F20",),
    description="Surround 5.1 -> stereo downmix via opusdec --force-stereo preserves L/R/C channel energy",
)
def test_f20_t1_05_surround_51_downmix_stereo(ctx: TestContext) -> None:
    opusdec = ctx.require_bin("opusdec")

    samples_51, freqs = pcm.gen_surround_5_1(48000, 24000, amp=0.35)
    # freqs = (300=FL, 500=FR, 700=FC, 90=LFE, 1100=BL, 1300=BR)
    opus_path = _encode_wav_to_opus(
        ctx, samples_51, 48000, 6, stem="f20_51_src", extra_args=("--bitrate", "320")
    )
    wav_out = ctx.tmp_dir / "f20_51_stereo.wav"
    ctx.assert_rc(
        ctx.run([str(opusdec), "--quiet", "--force-stereo", str(opus_path), str(wav_out)]), 0
    )
    ctx.require_file(wav_out, label="force_stereo WAV")
    decoded = probes.parse_wav_or_fail(ctx, wav_out.read_bytes(), label="force_stereo WAV")
    ctx.assert_eq(decoded.channels, 2)
    left, right = pcm.deinterleave(decoded.samples, 2)

    fl_l = pcm.goertzel_magnitude(left, 48000, freqs[0])
    fl_r = pcm.goertzel_magnitude(right, 48000, freqs[0])
    fr_l = pcm.goertzel_magnitude(left, 48000, freqs[1])
    fr_r = pcm.goertzel_magnitude(right, 48000, freqs[1])
    fc_l = pcm.goertzel_magnitude(left, 48000, freqs[2])
    fc_r = pcm.goertzel_magnitude(right, 48000, freqs[2])

    ctx.assert_gt(fl_l, fl_r * 3.0, msg="FL tone must dominate Left downmix channel")
    ctx.assert_gt(fr_r, fr_l * 3.0, msg="FR tone must dominate Right downmix channel")
    ctx.assert_gt(fc_l, 0.05, msg="FC tone must appear in Left downmix channel")
    ctx.assert_gt(fc_r, 0.05, msg="FC tone must appear in Right downmix channel")


@register_test(
    "F20-T1-06",
    tier=1,
    features=("F20",),
    description="OggOpusFile bisection seek with 80ms (3840-sample) pre-roll achieves >=35 dB SNR vs continuous decode",
)
def test_f20_t1_06_bisection_seek_80ms_preroll_probe(ctx: TestContext) -> None:
    samples = pcm.gen_chord(48000, 144000, channels=2, amp=0.5)
    opus_path = _encode_wav_to_opus(
        ctx, samples, 48000, 2, stem="f20_seek_3s", extra_args=("--bitrate", "96")
    )
    escaped_path = str(opus_path).replace("\\", "\\\\").replace('"', '\\"')

    rust_probe = f"""
use std::fs::File;
use ogg_opus::OggOpusFile;

fn read_all_f32(f: &mut OggOpusFile<File>) -> Vec<f32> {{
    let mut out = Vec::new();
    let mut buf = vec![0.0f32; 960 * 2];
    loop {{
        let n = f.read_float(&mut buf).expect("read_float failed");
        if n == 0 {{
            break;
        }}
        out.extend_from_slice(&buf[..n * 2]);
    }}
    out
}}

fn read_exact_frames(f: &mut OggOpusFile<File>, frames: usize) -> Vec<f32> {{
    let mut out = Vec::with_capacity(frames * 2);
    let mut buf = vec![0.0f32; 960 * 2];
    while out.len() < frames * 2 {{
        let want = (frames * 2 - out.len()).min(buf.len());
        let n = f.read_float(&mut buf[..want]).expect("read_float after seek failed");
        if n == 0 {{
            break;
        }}
        out.extend_from_slice(&buf[..n * 2]);
    }}
    out
}}

fn main() {{
    let path = "{escaped_path}";
    let mut full_f = OggOpusFile::open_reader(File::open(path).unwrap()).expect("open full");
    let full_pcm = read_all_f32(&mut full_f);
    assert_eq!(full_pcm.len(), 144000 * 2, "expected 144000 stereo frames");

    let targets: &[i64] = &[0, 4800, 48000, 96000, 130000];
    let mut seek_f = OggOpusFile::open_reader(File::open(path).unwrap()).expect("open seek");
    for &t in targets {{
        seek_f.pcm_seek(t).expect("pcm_seek failed");
        let chunk = read_exact_frames(&mut seek_f, 4800);
        assert_eq!(chunk.len(), 4800 * 2, "short read at target {{t}}");
        let start = (t as usize) * 2;
        let ref_slice = &full_pcm[start..start + chunk.len()];
        let mut sig = 0.0f64;
        let mut err = 0.0f64;
        for (&r, &s) in ref_slice.iter().zip(chunk.iter()) {{
            sig += (r as f64) * (r as f64);
            let d = (r as f64) - (s as f64);
            err += d * d;
        }}
        let snr_db = if err <= 1e-18 {{ 120.0 }} else {{ 10.0 * (sig / err).log10() }};
        assert!(snr_db >= 35.0, "seek target {{t}} SNR {{snr_db:.2}} dB < 35 dB (80ms pre-roll failed)");
    }}
    println!("BISECTION_SEEK_PREROLL_OK");
}}
"""
    res = probes.run_external_rust_probe(
        ctx,
        rust_probe,
        deps={"ogg_opus": {"package": "ogg-opus"}},
        probe_name="f20_t1_06_seek",
    )
    ctx.assert_rc(res, 0, msg="OggOpusFile bisection seek + 80ms pre-roll probe failed")
    ctx.assert_in("BISECTION_SEEK_PREROLL_OK", res.stdout_text)


@register_test(
    "F20-T1-07",
    tier=1,
    features=("F20",),
    description="Gapless chaining via OggOpusEncoder produces 2 serials and zero discontinuity across chain boundary",
)
def test_f20_t1_07_gapless_chaining_encoder_probe(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    out_opus = ctx.tmp_dir / "gapless_chain.opus"
    escaped_out = str(out_opus).replace("\\", "\\\\").replace('"', '\\"')

    rust_probe = f"""
use std::fs::File;
use ogg_opus::{{OggOpusEncoder, OpusTags}};

fn main() {{
    let file = File::create("{escaped_out}").unwrap();
    let mut tags1 = OpusTags::new("opus-rs-chain-probe");
    tags1.add_comment("TITLE", "Link1").unwrap();
    let mut enc = OggOpusEncoder::new_writer(file, &tags1, 48000, 2, 0).expect("new_writer");
    let mut pcm1 = Vec::with_capacity(24000 * 2);
    for n in 0..24000usize {{
        let v = 0.5f32 * (2.0 * std::f32::consts::PI * 440.0 * (n as f32) / 48000.0).sin();
        pcm1.push(v);
        pcm1.push(v);
    }}
    enc.write_float(&pcm1, 24000).expect("write link 1");

    let mut tags2 = OpusTags::new("opus-rs-chain-probe");
    tags2.add_comment("TITLE", "Link2").unwrap();
    enc.continue_new_comments(&tags2).expect("continue_new_comments");
    let mut pcm2 = Vec::with_capacity(24000 * 2);
    for n in 24000..48000usize {{
        let v = 0.5f32 * (2.0 * std::f32::consts::PI * 440.0 * (n as f32) / 48000.0).sin();
        pcm2.push(v);
        pcm2.push(v);
    }}
    enc.write_float(&pcm2, 24000).expect("write link 2");
    enc.drain().expect("drain");
    println!("GAPLESS_CHAIN_ENCODED");
}}
"""
    probe_res = probes.run_external_rust_probe(
        ctx,
        rust_probe,
        deps={"ogg_opus": {"package": "ogg-opus"}},
        probe_name="f20_t1_07_chain",
    )
    ctx.assert_rc(probe_res, 0, msg="OggOpusEncoder gapless chaining probe failed")
    ctx.assert_in("GAPLESS_CHAIN_ENCODED", probe_res.stdout_text)

    ctx.require_file(out_opus, label="gapless_chain.opus")
    streams = probes.parse_ogg_opus_or_fail(ctx, out_opus.read_bytes(), min_streams=2, label="gapless_chain.opus")
    ctx.assert_eq(len(streams), 2, msg="Expected 2 chained logical streams")
    ctx.assert_ne(streams[0].serial, streams[1].serial, msg="Chained links must use distinct serials")
    ctx.assert_true(streams[0].pages[-1].is_eos, msg="Link 1 must end with EOS")
    ctx.assert_true(streams[1].pages[0].is_bos, msg="Link 2 must begin with BOS")

    info_res = ctx.run([str(opusinfo), str(out_opus)])
    ctx.assert_rc(info_res, 0)
    ctx.assert_in("Link1", info_res.stdout_text)
    ctx.assert_in("Link2", info_res.stdout_text)

    wav_out = ctx.tmp_dir / "gapless_chain.wav"
    ctx.assert_rc(ctx.run([str(opusdec), "--quiet", "--float", "--rate", "48000", str(out_opus), str(wav_out)]), 0)
    ctx.require_file(wav_out, label="gapless_chain.wav")
    decoded = probes.parse_wav_or_fail(ctx, wav_out.read_bytes(), label="gapless_chain.wav")
    ctx.assert_eq(decoded.num_frames, 48000)
    ch0 = pcm.deinterleave(decoded.samples, 2)[0]
    boundary_delta = pcm.max_abs_delta(ch0, start=23950, end=24050)
    # 440 Hz @ 48 kHz amp=0.5 has max sample-to-sample delta ~ 0.5 * 2*pi*440/48000 = 0.0288
    ctx.assert_le(boundary_delta, 0.12, msg=f"Discontinuity/click at chain boundary: max_delta={boundary_delta:.4f}")


@register_test(
    "F20-T2-01",
    tier=2,
    features=("F20",),
    description="Single audio page that is also EOS with granule < page_samples (RFC 7845 §4.5 legal short trim)",
)
def test_f20_t2_01_single_audio_page_eos_short_trim(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags = ogg_opus.build_opus_tags(vendor="f20-short-eos")
    stream = ogg_opus.build_ogg_opus_stream(
        head,
        tags,
        _make_valid_audio_packets(1),
        serial=0x20020100,
        override_eos_granule=600,
        single_audio_page_eos=True,
    )
    p = ctx.tmp_dir / "short_eos.opus"
    p.write_bytes(stream)

    info_res = ctx.run([str(opusinfo), str(p)])
    ctx.assert_rc(info_res, 0, msg="Single-page EOS short trim (gp=600 < 960) is legal per RFC 7845 §4.5")
    ctx.assert_in("0.006", info_res.stdout_text)

    wav_out = ctx.tmp_dir / "short_eos.wav"
    ctx.assert_rc(ctx.run([str(opusdec), "--quiet", "--rate", "48000", str(p), str(wav_out)]), 0)
    ctx.require_file(wav_out, label="short_eos.wav")
    decoded = probes.parse_wav_or_fail(ctx, wav_out.read_bytes(), label="short_eos.wav")
    ctx.assert_eq(decoded.num_frames, 288, msg="Expected exact 600 - 312 = 288 decoded frames")


@register_test(
    "F20-T2-02",
    tier=2,
    features=("F20",),
    description="Negative duration stream (eos_granule=200 < pre_skip=312) rejected without underflow",
)
def test_f20_t2_02_negative_duration_stream(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags = ogg_opus.build_opus_tags(vendor="f20-neg-dur")
    stream = ogg_opus.build_ogg_opus_stream(
        head,
        tags,
        _make_valid_audio_packets(1),
        serial=0x20020200,
        override_eos_granule=200,
        single_audio_page_eos=True,
    )
    p = ctx.tmp_dir / "neg_dur.opus"
    p.write_bytes(stream)

    info_res = ctx.run([str(opusinfo), str(p)])
    ctx.assert_rc(info_res, 1, msg="opusinfo must exit 1 on negative duration")
    ctx.assert_in("error", info_res.stdout_text.lower())

    dec_res = ctx.run([str(opusdec), str(p), str(ctx.tmp_dir / "neg_dur.wav")])
    _assert_not_crashed(ctx, dec_res.returncode, "opusdec negative duration")


@register_test(
    "F20-T2-03",
    tier=2,
    features=("F20",),
    description="High muxing delay (>=240000 samples) warning and excessive end-trimming (>1 pkt / >1 page)",
)
def test_f20_t2_03_high_muxing_delay_and_end_trim(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags = ogg_opus.build_opus_tags(vendor="f20-mux-trim")

    # (a) 250 * 960 = 240000 samples (5.0 s) on a single Ogg page
    hi_delay = ogg_opus.build_ogg_opus_stream(
        head, tags, _make_valid_audio_packets(250), serial=0x20020301, single_audio_page_eos=True
    )
    p_hi = ctx.tmp_dir / "hi_delay.opus"
    p_hi.write_bytes(hi_delay)
    r_hi = ctx.run([str(opusinfo), str(p_hi)])
    ctx.assert_rc(r_hi, 1, msg="opusinfo must warn on >= 5s muxing delay")
    ctx.assert_in("warning", r_hi.stdout_text.lower())

    # (b1) > 1 packet end trim (1500 samples trimmed from 3-packet EOS page)
    trim_1pkt = ogg_opus.build_ogg_opus_stream(
        head, tags, _make_valid_audio_packets(6), serial=0x20020302, packets_per_page=3, end_trim_samples=1500
    )
    p_t1 = ctx.tmp_dir / "trim_1pkt.opus"
    p_t1.write_bytes(trim_1pkt)
    r_t1 = ctx.run([str(opusinfo), str(p_t1)])
    ctx.assert_rc(r_t1, 1, msg="opusinfo must warn on >1 packet end trim")
    ctx.assert_in("warning", r_t1.stdout_text.lower())

    # (b2) > 1 page end trim (5000 samples trimmed from 2-page 6-packet stream)
    trim_1pg = ogg_opus.build_ogg_opus_stream(
        head, tags, _make_valid_audio_packets(6), serial=0x20020303, packets_per_page=3, end_trim_samples=5000
    )
    p_t2 = ctx.tmp_dir / "trim_1pg.opus"
    p_t2.write_bytes(trim_1pg)
    r_t2 = ctx.run([str(opusinfo), str(p_t2)])
    ctx.assert_rc(r_t2, 1, msg="opusinfo must error on >1 page end trim")
    ctx.assert_in("error", r_t2.stdout_text.lower())


@register_test(
    "F20-T2-04",
    tier=2,
    features=("F20",),
    description="Granule regression (page 3 granule < page 2 granule) flagged by opusinfo without panic",
)
def test_f20_t2_04_granule_regression(ctx: TestContext) -> None:
    opusinfo = ctx.require_bin("opusinfo")
    opusdec = ctx.require_bin("opusdec")

    serial = 0x20020400
    head = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    tags = ogg_opus.build_opus_tags(vendor="f20-gp-regress")
    pkt = ogg_opus.make_opus_packet(config=31, stereo=True)

    b = ogg.OggStreamBuilder(serial=serial)
    b.add_packet(head, granule=0, flush_after=True)
    b.add_packet(tags, granule=0, flush_after=True)
    # Page 2: 3 packets -> granule = 2880
    b.add_packet(pkt, granule=960)
    b.add_packet(pkt, granule=1920)
    b.add_packet(pkt, granule=2880, flush_after=True)
    # Page 3: regresses to granule = 1920 < 2880
    b.add_packet(pkt, granule=1920, flush_after=True, eos=True)

    p = ctx.tmp_dir / "gp_regress.opus"
    p.write_bytes(b.to_bytes())

    info_res = ctx.run([str(opusinfo), str(p)])
    ctx.assert_rc(info_res, 1, msg="opusinfo must flag decreasing granule position")
    ctx.assert_true(
        "warning" in info_res.stdout_text.lower() or "error" in info_res.stdout_text.lower(),
        msg=f"Expected decreasing granule diagnostic, got: {info_res.stdout_text!r}",
    )

    dec_res = ctx.run([str(opusdec), str(p), str(ctx.tmp_dir / "gp_regress.wav")])
    _assert_not_crashed(ctx, dec_res.returncode, "opusdec granule regression")


@register_test(
    "F20-T2-05",
    tier=2,
    features=("F20",),
    description="OggOpusFile unseekable reader returns OP_ENOSEEK and out-of-range seek returns OP_EINVAL",
)
def test_f20_t2_05_unseekable_and_oob_seek_probe(ctx: TestContext) -> None:
    samples = pcm.gen_sine(48000, 14400, channels=2, base_freq=440.0)
    opus_path = _encode_wav_to_opus(ctx, samples, 48000, 2, stem="f20_unseek")
    escaped_path = str(opus_path).replace("\\", "\\\\").replace('"', '\\"')

    rust_probe = f"""
use std::fs::File;
use std::io::{{self, Read}};
use ogg_opus::OggOpusFile;

struct UnseekableReader<R: Read>(R);
impl<R: Read> Read for UnseekableReader<R> {{
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {{
        self.0.read(buf)
    }}
}}

fn main() {{
    let path = "{escaped_path}";

    // 1. Unseekable reader -> pcm_seek must fail with OP_ENOSEEK
    let unseek = UnseekableReader(File::open(path).unwrap());
    let mut uf = OggOpusFile::open_unseekable(unseek).expect("open_unseekable failed");
    let err_noseek = uf.pcm_seek(0).expect_err("pcm_seek on unseekable must return Err");
    let msg_ns = format!("{{:?}}", err_noseek).to_lowercase();
    assert!(
        msg_ns.contains("noseek") || msg_ns.contains("notseek") || msg_ns.contains("enoseek"),
        "expected OP_ENOSEEK variant, got {{msg_ns}}"
    );

    // 2. Seekable file -> negative and past-EOF targets must fail with OP_EINVAL
    let mut sf = OggOpusFile::open_reader(File::open(path).unwrap()).expect("open_reader failed");
    let err_neg = sf.pcm_seek(-1).expect_err("pcm_seek(-1) must return Err");
    let msg_neg = format!("{{:?}}", err_neg).to_lowercase();
    assert!(
        msg_neg.contains("inval") || msg_neg.contains("range"),
        "expected OP_EINVAL for -1, got {{msg_neg}}"
    );

    let err_past = sf.pcm_seek(14400 + 5000).expect_err("pcm_seek past EOF must return Err");
    let msg_past = format!("{{:?}}", err_past).to_lowercase();
    assert!(
        msg_past.contains("inval") || msg_past.contains("range"),
        "expected OP_EINVAL for past-EOF, got {{msg_past}}"
    );
    println!("SEEK_ERRORS_OK");
}}
"""
    res = probes.run_external_rust_probe(
        ctx,
        rust_probe,
        deps={"ogg_opus": {"package": "ogg-opus"}},
        probe_name="f20_t2_05_seek_err",
    )
    ctx.assert_rc(res, 0, msg="OggOpusFile OP_ENOSEEK / OP_EINVAL probe failed")
    ctx.assert_in("SEEK_ERRORS_OK", res.stdout_text)


@register_test(
    "F20-T2-06",
    tier=2,
    features=("F20",),
    description="Seekable vs unseekable chained stream channel-count mismatch (mono -> stereo)",
)
def test_f20_t2_06_chained_channel_mismatch_seekable_vs_stdin(ctx: TestContext) -> None:
    opusdec = ctx.require_bin("opusdec")

    p1 = _encode_wav_to_opus(
        ctx, pcm.gen_sine(48000, 14400, channels=1, base_freq=440.0), 48000, 1, stem="ch_m", extra_args=("--serial", "1001")
    )
    p2 = _encode_wav_to_opus(
        ctx, pcm.gen_sine(48000, 14400, channels=2, base_freq=880.0), 48000, 2, stem="ch_s", extra_args=("--serial", "1002")
    )
    chain_bytes = p1.read_bytes() + p2.read_bytes()
    chain_path = ctx.tmp_dir / "chain_ch_mismatch.opus"
    chain_path.write_bytes(chain_bytes)

    # (a) Seekable file -> forces 2ch stereo, exit 0
    w_seek = ctx.tmp_dir / "seek_ch.wav"
    res_seek = ctx.run([str(opusdec), str(chain_path), str(w_seek)])
    ctx.assert_rc(res_seek, 0, msg="Seekable chained channel mismatch must succeed with forced stereo")
    ctx.require_file(w_seek, label="seek_ch.wav")
    ctx.assert_eq(probes.parse_wav_or_fail(ctx, w_seek.read_bytes(), label="seek_ch.wav").channels, 2)

    # (b) Unseekable stdin without --force-stereo -> exit 1
    w_unseek = ctx.tmp_dir / "unseek_ch.wav"
    res_unseek = ctx.run([str(opusdec), "-", str(w_unseek)], stdin_bytes=chain_bytes)
    ctx.assert_rc(res_unseek, 1, msg="Unseekable chained channel mismatch without --force-stereo must exit 1")

    # (c) Unseekable stdin WITH --force-stereo -> exit 0, 2ch
    w_force = ctx.tmp_dir / "unseek_force.wav"
    res_force = ctx.run([str(opusdec), "--force-stereo", "-", str(w_force)], stdin_bytes=chain_bytes)
    ctx.assert_rc(res_force, 0, msg="Unseekable chained channel mismatch WITH --force-stereo must succeed")
    ctx.require_file(w_force, label="unseek_force.wav")
    ctx.assert_eq(probes.parse_wav_or_fail(ctx, w_force.read_bytes(), label="unseek_force.wav").channels, 2)


@register_test(
    "F20-T2-07",
    tier=2,
    features=("F20",),
    description="Seekable vs unseekable chained stream sample-rate mismatch (16000 Hz -> 44100 Hz)",
)
def test_f20_t2_07_chained_rate_mismatch_seekable_vs_stdin(ctx: TestContext) -> None:
    opusdec = ctx.require_bin("opusdec")

    p1 = _encode_wav_to_opus(
        ctx, pcm.gen_sine(16000, 4800, channels=2, base_freq=440.0), 16000, 2, stem="rt_16k", extra_args=("--serial", "2001")
    )
    p2 = _encode_wav_to_opus(
        ctx, pcm.gen_sine(44100, 13230, channels=2, base_freq=880.0), 44100, 2, stem="rt_44k", extra_args=("--serial", "2002")
    )
    chain_bytes = p1.read_bytes() + p2.read_bytes()
    chain_path = ctx.tmp_dir / "chain_rate_mismatch.opus"
    chain_path.write_bytes(chain_bytes)

    # (a) Seekable -> forces 48000 Hz
    w_seek = ctx.tmp_dir / "seek_rt.wav"
    res_seek = ctx.run([str(opusdec), str(chain_path), str(w_seek)])
    ctx.assert_rc(res_seek, 0)
    ctx.require_file(w_seek, label="seek_rt.wav")
    ctx.assert_eq(
        probes.parse_wav_or_fail(ctx, w_seek.read_bytes(), label="seek_rt.wav").rate,
        48000,
        msg="Seekable rate mismatch must force 48000 Hz",
    )

    # (b) Unseekable stdin -> resamples link 2 to link 1 rate (16000 Hz)
    w_unseek = ctx.tmp_dir / "unseek_rt.wav"
    res_unseek = ctx.run([str(opusdec), "-", str(w_unseek)], stdin_bytes=chain_bytes)
    ctx.assert_rc(res_unseek, 0)
    ctx.require_file(w_unseek, label="unseek_rt.wav")
    ctx.assert_eq(
        probes.parse_wav_or_fail(ctx, w_unseek.read_bytes(), label="unseek_rt.wav").rate,
        16000,
        msg="Unseekable rate mismatch must keep link 0 sample rate (16000 Hz)",
    )


@register_test(
    "F20-T2-08",
    tier=2,
    features=("F20",),
    description="Crazy input_sample_rate (0 and 500000) and 0-audio-packet EOS stream handled safely",
)
def test_f20_t2_08_crazy_rate_and_empty_audio_stream(ctx: TestContext) -> None:
    opusdec = ctx.require_bin("opusdec")
    opusinfo = ctx.require_bin("opusinfo")
    tags = ogg_opus.build_opus_tags(vendor="f20-crazy-rate")

    # input_sample_rate = 0 -> silent 48000 Hz
    h0 = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=0)
    p0 = ctx.tmp_dir / "rate_zero.opus"
    p0.write_bytes(ogg_opus.build_ogg_opus_stream(h0, tags, _make_valid_audio_packets(6)))
    w0 = ctx.tmp_dir / "rate_zero.wav"
    r0 = ctx.run([str(opusdec), str(p0), str(w0)])
    ctx.assert_rc(r0, 0)
    ctx.require_file(w0, label="rate_zero.wav")
    ctx.assert_eq(probes.parse_wav_or_fail(ctx, w0.read_bytes(), label="rate_zero.wav").rate, 48000)
    ctx.assert_not_in("crazy", r0.stderr_text.lower())

    # input_sample_rate = 500000 -> warns and forces 48000 Hz
    h500 = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=500000)
    p500 = ctx.tmp_dir / "rate_500k.opus"
    p500.write_bytes(ogg_opus.build_ogg_opus_stream(h500, tags, _make_valid_audio_packets(6)))
    w500 = ctx.tmp_dir / "rate_500k.wav"
    r500 = ctx.run([str(opusdec), str(p500), str(w500)])
    ctx.assert_rc(r500, 0)
    ctx.require_file(w500, label="rate_500k.wav")
    ctx.assert_eq(probes.parse_wav_or_fail(ctx, w500.read_bytes(), label="rate_500k.wav").rate, 48000)
    ctx.assert_true(len(r500.stderr_text.strip()) > 0, msg="Expected stderr warning for crazy input_rate=500000")

    # Empty 0-audio-packet stream (OpusHead + OpusTags with EOS)
    h_empty = ogg_opus.build_opus_head(channels=2, pre_skip=312, input_sample_rate=48000)
    p_empty = ctx.tmp_dir / "empty_audio.opus"
    p_empty.write_bytes(ogg_opus.build_ogg_opus_stream(h_empty, tags, []))
    r_info = ctx.run([str(opusinfo), str(p_empty)])
    _assert_not_crashed(ctx, r_info.returncode, "opusinfo 0-audio-packet")
    r_dec = ctx.run([str(opusdec), str(p_empty), str(ctx.tmp_dir / "empty_audio.wav")])
    _assert_not_crashed(ctx, r_dec.returncode, "opusdec 0-audio-packet")


# ======================================================================
# Feature Area F21: opus-rtp (RFC 7587 / 3550) — 7 T1 + 8 T2 = 15 tests
# ======================================================================


def _build_rtp_eth_ipv4_frames(
    payloads: list[bytes],
    *,
    src_port: int = 40000,
    dst_port: int = 5004,
    pt: int = 120,
    ssrc: int = 0x21010100,
    seq_start: int = 1000,
    ts_start: int = 9600,
    ts_step: int = 960,
    vlan_tags: tuple[tuple[int, int], ...] = (),
) -> list[bytes]:
    frames: list[bytes] = []
    for idx, pay in enumerate(payloads):
        rtp_b = rtp_pcap.build_rtp_packet(
            pay,
            seq=(seq_start + idx) & 0xFFFF,
            timestamp=(ts_start + idx * ts_step) & 0xFFFFFFFF,
            ssrc=ssrc,
            payload_type=pt,
        )
        udp_b = rtp_pcap.wrap_udp(rtp_b, src_port=src_port, dst_port=dst_port)
        ip_b = rtp_pcap.wrap_ipv4(udp_b)
        frames.append(rtp_pcap.wrap_eth(ip_b, ethertype=rtp_pcap.ETHERTYPE_IPV4, vlan_tags=vlan_tags))
    return frames


@register_test(
    "F21-T1-01",
    tier=1,
    features=("F21",),
    description="opusrtp --extract on DLT_EN10MB + IPv4 + UDP + 25 RTP packets produces valid Ogg Opus",
)
def test_f21_t1_01_extract_en10mb_ipv4(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    opusinfo = ctx.require_bin("opusinfo")

    pkt = ogg_opus.make_opus_packet(config=31, stereo=True)
    frames = _build_rtp_eth_ipv4_frames([pkt] * 25, dst_port=5004, pt=120)
    pcap_path = ctx.tmp_dir / "en10mb_ipv4.pcap"
    pcap_path.write_bytes(rtp_pcap.build_pcap(frames, linktype=rtp_pcap.DLT_EN10MB))
    out_opus = ctx.tmp_dir / "en10mb_ipv4.opus"

    res = ctx.run([str(opusrtp), "--extract", str(pcap_path), "-o", str(out_opus), "-r", "48000", "-c", "2"])
    ctx.assert_rc(res, 0, msg="opusrtp --extract failed on DLT_EN10MB IPv4")
    ctx.require_file(out_opus, label="en10mb_ipv4.opus")

    streams = probes.parse_ogg_opus_or_fail(ctx, out_opus.read_bytes(), label="en10mb_ipv4.opus")
    ctx.assert_eq(len(streams), 1)
    st = streams[0]
    ctx.assert_eq(st.head.channels, 2)
    ctx.assert_eq(st.head.input_sample_rate, 48000)
    ctx.assert_eq(len(st.audio_packets), 25, msg="Expected exact 25 extracted Opus audio packets")
    ctx.assert_eq(st.pages[-1].granule, 25 * 960, msg="Expected cumulative granule 24000")

    ctx.assert_rc(ctx.run([str(opusinfo), str(out_opus)]), 0, msg="Extracted .opus failed opusinfo")


@register_test(
    "F21-T1-02",
    tier=1,
    features=("F21",),
    description="opusrtp --extract on DLT_EN10MB with 802.1Q VLAN (0x8100) and Q-in-Q (0x88A8+0x8100)",
)
def test_f21_t1_02_extract_vlan_and_qinq(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    opusinfo = ctx.require_bin("opusinfo")
    pkt = ogg_opus.make_opus_packet(config=31, stereo=True)

    for label, vtags in (
        ("vlan_8021q", ((rtp_pcap.ETHERTYPE_VLAN_8021Q, 100),)),
        ("vlan_qinq", ((rtp_pcap.ETHERTYPE_VLAN_8021AD, 10), (rtp_pcap.ETHERTYPE_VLAN_8021Q, 20))),
    ):
        frames = _build_rtp_eth_ipv4_frames([pkt] * 10, vlan_tags=vtags)
        pcap_path = ctx.tmp_dir / f"{label}.pcap"
        pcap_path.write_bytes(rtp_pcap.build_pcap(frames, linktype=rtp_pcap.DLT_EN10MB))
        out_opus = ctx.tmp_dir / f"{label}.opus"

        res = ctx.run([str(opusrtp), "--extract", str(pcap_path), "-o", str(out_opus)])
        ctx.assert_rc(res, 0, msg=f"opusrtp --extract failed on {label}")
        ctx.require_file(out_opus, label=f"{label}.opus")
        streams = probes.parse_ogg_opus_or_fail(ctx, out_opus.read_bytes(), label=f"{label}.opus")
        ctx.assert_eq(len(streams[0].audio_packets), 10, msg=f"{label}: expected 10 packets")
        ctx.assert_rc(ctx.run([str(opusinfo), str(out_opus)]), 0, msg=f"{label}: opusinfo failed")


@register_test(
    "F21-T1-03",
    tier=1,
    features=("F21",),
    description="opusrtp --extract on DLT_NULL (loopback) and DLT_LINUX_SLL (Linux cooked)",
)
def test_f21_t1_03_extract_loopback_and_linux_sll(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    opusinfo = ctx.require_bin("opusinfo")
    pkt = ogg_opus.make_opus_packet(config=31, stereo=True)

    def _make_ip_payloads(n: int) -> list[bytes]:
        out = []
        for i in range(n):
            rtp_b = rtp_pcap.build_rtp_packet(pkt, seq=10 + i, timestamp=960 * i, ssrc=0x21010300, payload_type=120)
            out.append(rtp_pcap.wrap_ipv4(rtp_pcap.wrap_udp(rtp_b, dst_port=5004)))
        return out

    # DLT_NULL (loopback)
    lo_frames = [rtp_pcap.wrap_loopback(ip, family=rtp_pcap.AF_INET_LOOPBACK) for ip in _make_ip_payloads(8)]
    p_lo = ctx.tmp_dir / "dlt_null.pcap"
    p_lo.write_bytes(rtp_pcap.build_pcap(lo_frames, linktype=rtp_pcap.DLT_NULL))
    o_lo = ctx.tmp_dir / "dlt_null.opus"
    ctx.assert_rc(ctx.run([str(opusrtp), "--extract", str(p_lo), "-o", str(o_lo)]), 0)
    ctx.require_file(o_lo, label="dlt_null.opus")
    ctx.assert_eq(
        len(probes.parse_ogg_opus_or_fail(ctx, o_lo.read_bytes(), label="dlt_null.opus")[0].audio_packets),
        8,
    )
    ctx.assert_rc(ctx.run([str(opusinfo), str(o_lo)]), 0)

    # DLT_LINUX_SLL
    sll_frames = [rtp_pcap.wrap_linux_sll(ip, proto=rtp_pcap.ETHERTYPE_IPV4) for ip in _make_ip_payloads(8)]
    p_sll = ctx.tmp_dir / "dlt_sll.pcap"
    p_sll.write_bytes(rtp_pcap.build_pcap(sll_frames, linktype=rtp_pcap.DLT_LINUX_SLL))
    o_sll = ctx.tmp_dir / "dlt_sll.opus"
    ctx.assert_rc(ctx.run([str(opusrtp), "--extract", str(p_sll), "-o", str(o_sll)]), 0)
    ctx.require_file(o_sll, label="dlt_sll.opus")
    ctx.assert_eq(
        len(probes.parse_ogg_opus_or_fail(ctx, o_sll.read_bytes(), label="dlt_sll.opus")[0].audio_packets),
        8,
    )
    ctx.assert_rc(ctx.run([str(opusinfo), str(o_sll)]), 0)


@register_test(
    "F21-T1-04",
    tier=1,
    features=("F21",),
    description="opusrtp --extract on IPv6 (plain and with Destination Options extension header)",
)
def test_f21_t1_04_extract_ipv6_and_ext_headers(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    opusinfo = ctx.require_bin("opusinfo")
    pkt = ogg_opus.make_opus_packet(config=31, stereo=True)

    for label, ext_hdrs in (
        ("ipv6_plain", ()),
        ("ipv6_destopts", (rtp_pcap.make_ipv6_destopts_padn(),)),
    ):
        frames = []
        for i in range(8):
            rtp_b = rtp_pcap.build_rtp_packet(pkt, seq=50 + i, timestamp=960 * i, ssrc=0x21010400, payload_type=120)
            udp_b = rtp_pcap.wrap_udp(rtp_b, src_ip="::1", dst_ip="::1", dst_port=5004, ipv6=True)
            ip6 = rtp_pcap.wrap_ipv6(udp_b, src_ip="::1", dst_ip="::1", next_hdr=rtp_pcap.IPPROTO_UDP, ext_headers=ext_hdrs)
            frames.append(rtp_pcap.wrap_eth(ip6, ethertype=rtp_pcap.ETHERTYPE_IPV6))

        pcap_path = ctx.tmp_dir / f"{label}.pcap"
        pcap_path.write_bytes(rtp_pcap.build_pcap(frames, linktype=rtp_pcap.DLT_EN10MB))
        out_opus = ctx.tmp_dir / f"{label}.opus"

        ctx.assert_rc(ctx.run([str(opusrtp), "--extract", str(pcap_path), "-o", str(out_opus)]), 0, msg=f"Failed on {label}")
        ctx.require_file(out_opus, label=f"{label}.opus")
        ctx.assert_eq(len(probes.parse_ogg_opus_or_fail(ctx, out_opus.read_bytes(), label=f"{label}.opus")[0].audio_packets), 8)
        ctx.assert_rc(ctx.run([str(opusinfo), str(out_opus)]), 0)


@register_test(
    "F21-T1-05",
    tier=1,
    features=("F21",),
    description="RTP CC=3 CSRCs, X=1 header extension, and P=1 padding stripped cleanly to exact Opus payload",
)
def test_f21_t1_05_rtp_csrc_ext_padding(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    opusinfo = ctx.require_bin("opusinfo")

    orig_payload = ogg_opus.make_exact_len_opus_packet(24, stereo=True, config=31)
    frames = []
    sample_rtp = b""
    for i in range(6):
        rtp_b = rtp_pcap.build_rtp_packet(
            orig_payload,
            seq=200 + i,
            timestamp=960 * i,
            ssrc=0x21010500,
            payload_type=120,
            csrcs=(0x11111111, 0x22222222, 0x33333333),
            ext_profile=0xBEDE,
            ext_words=(0xAABBCCDD, 0x11223344),
            pad_len=4,
        )
        if i == 0:
            sample_rtp = rtp_b
        frames.append(rtp_pcap.wrap_eth(rtp_pcap.wrap_ipv4(rtp_pcap.wrap_udp(rtp_b, dst_port=5004))))

    pcap_path = ctx.tmp_dir / "rtp_csrc_x_p.pcap"
    pcap_path.write_bytes(rtp_pcap.build_pcap(frames, linktype=rtp_pcap.DLT_EN10MB))
    out_opus = ctx.tmp_dir / "rtp_csrc_x_p.opus"

    ctx.assert_rc(ctx.run([str(opusrtp), "--extract", str(pcap_path), "-o", str(out_opus)]), 0)
    ctx.require_file(out_opus, label="rtp_csrc_x_p.opus")
    streams = probes.parse_ogg_opus_or_fail(ctx, out_opus.read_bytes(), label="rtp_csrc_x_p.opus")
    ctx.assert_eq(len(streams[0].audio_packets), 6)
    for idx, extracted in enumerate(streams[0].audio_packets):
        ctx.assert_eq(extracted, orig_payload, msg=f"Packet {idx} payload mismatch after CSRC/X/P strip")
    ctx.assert_rc(ctx.run([str(opusinfo), str(out_opus)]), 0)

    # Also verify direct opus_rtp::parse_rtp library contract
    rtp_hex = ", ".join(f"0x{b:02x}" for b in sample_rtp)
    pay_hex = ", ".join(f"0x{b:02x}" for b in orig_payload)
    rust_probe = f"""
use opus_rtp::parse_rtp;

fn main() {{
    let raw: &[u8] = &[{rtp_hex}];
    let expected: &[u8] = &[{pay_hex}];
    let parsed = parse_rtp(raw).expect("parse_rtp failed on valid CC=3/X=1/P=1 packet");
    assert_eq!(parsed.payload.as_slice(), expected, "payload mismatch after stripping CSRC/X/P");
    println!("RTP_PARSE_STRIP_OK");
}}
"""
    p_res = probes.run_external_rust_probe(
        ctx, rust_probe, deps={"opus_rtp": {"package": "opus-rtp"}}, probe_name="f21_t1_05_rtp"
    )
    ctx.assert_rc(p_res, 0, msg="opus_rtp::parse_rtp CSRC/X/P probe failed")
    ctx.assert_in("RTP_PARSE_STRIP_OK", p_res.stdout_text)


@register_test(
    "F21-T1-06",
    tier=1,
    features=("F21",),
    description="opusrtp --extract auto-lock vs explicit -p/-t/-r/-c filtering on dual-stream PCAP",
)
def test_f21_t1_06_extract_autolock_and_explicit_filters(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    pkt_a = ogg_opus.make_exact_len_opus_packet(16, stereo=True, config=31)
    pkt_b = ogg_opus.make_exact_len_opus_packet(20, stereo=False, config=31)

    frames_a = _build_rtp_eth_ipv4_frames([pkt_a] * 5, dst_port=5000, pt=111, ssrc=0xAAAA0001)
    frames_b = _build_rtp_eth_ipv4_frames([pkt_b] * 7, dst_port=6000, pt=120, ssrc=0xBBBB0002)
    mixed = frames_a + frames_b
    pcap_path = ctx.tmp_dir / "dual_stream.pcap"
    pcap_path.write_bytes(rtp_pcap.build_pcap(mixed, linktype=rtp_pcap.DLT_EN10MB))

    # (a) Auto-lock (no -p/-t) locks onto first valid dynamic PT stream (PT=111, 5 packets)
    out_auto = ctx.tmp_dir / "auto.opus"
    ctx.assert_rc(ctx.run([str(opusrtp), "--extract", str(pcap_path), "-o", str(out_auto)]), 0)
    ctx.require_file(out_auto, label="auto.opus")
    st_auto = probes.parse_ogg_opus_or_fail(ctx, out_auto.read_bytes(), label="auto.opus")[0]
    ctx.assert_eq(len(st_auto.audio_packets), 5)
    ctx.assert_eq(st_auto.audio_packets[0], pkt_a)

    # (b) Explicit -p 6000 -t 120 -r 16000 -c 1 extracts only stream B
    out_exp = ctx.tmp_dir / "explicit.opus"
    ctx.assert_rc(
        ctx.run(
            [
                str(opusrtp),
                "--extract",
                str(pcap_path),
                "-p",
                "6000",
                "-t",
                "120",
                "-r",
                "16000",
                "-c",
                "1",
                "-o",
                str(out_exp),
            ]
        ),
        0,
    )
    ctx.require_file(out_exp, label="explicit.opus")
    st_exp = probes.parse_ogg_opus_or_fail(ctx, out_exp.read_bytes(), label="explicit.opus")[0]
    ctx.assert_eq(st_exp.head.input_sample_rate, 16000)
    ctx.assert_eq(st_exp.head.channels, 1)
    ctx.assert_eq(len(st_exp.audio_packets), 7)
    ctx.assert_eq(st_exp.audio_packets[0], pkt_b)


@register_test(
    "F21-T1-07",
    tier=1,
    features=("F21",),
    description="Real-time UDP/RTP loopback transmit verifies V=2, PT=111, constant SSRC, seq+1, ts+dur & exact payloads",
)
def test_f21_t1_07_udp_rtp_transmit_loopback(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")

    # Short 0.2s clip (10 frames @ 20 ms -> fast real-time transmit)
    samples = pcm.gen_sine(48000, 9600, channels=2, base_freq=440.0)
    opus_path = _encode_wav_to_opus(ctx, samples, 48000, 2, stem="f21_tx_02s")
    src_stream = probes.parse_ogg_opus_or_fail(ctx, opus_path.read_bytes(), label="f21_tx_02s.opus")[0]
    expected_pkts = list(src_stream.audio_packets)
    ctx.assert_gt(len(expected_pkts), 0)

    with rtp_pcap.UdpCaptureServer(host="127.0.0.1", port=0) as cap:
        res = ctx.run(
            [str(opusrtp), "-d", "127.0.0.1", "-p", str(cap.port), "-t", "111", str(opus_path)],
            timeout=15.0,
        )
        ctx.assert_rc(res, 0, msg="opusrtp UDP transmit failed")
        raw_dgrams = cap.wait_for_packets(len(expected_pkts), timeout=3.0)

    ctx.assert_eq(
        len(raw_dgrams),
        len(expected_pkts),
        msg=f"Expected {len(expected_pkts)} UDP datagrams, captured {len(raw_dgrams)}",
    )
    rtp_pkts = [rtp_pcap.parse_rtp_packet(d, strict_version=True) for d in raw_dgrams]
    ssrc0 = rtp_pkts[0].ssrc
    for idx, (rp, exp_payload) in enumerate(zip(rtp_pkts, expected_pkts)):
        ctx.assert_eq(rp.version, 2)
        ctx.assert_false(rp.padding)
        ctx.assert_false(rp.extension)
        ctx.assert_eq(len(rp.csrcs), 0)
        ctx.assert_false(rp.marker)
        ctx.assert_eq(rp.payload_type, 111)
        ctx.assert_eq(rp.ssrc, ssrc0, msg="SSRC must remain constant across transmit session")
        ctx.assert_eq(rp.payload, exp_payload, msg=f"RTP packet {idx} payload mismatch")
        if idx > 0:
            ctx.assert_eq(rp.seq, (rtp_pkts[idx - 1].seq + 1) & 0xFFFF, msg="RTP seq did not increment by +1")
            prev_dur = ogg_opus.opus_toc_frame_samples_48k((expected_pkts[idx - 1][0] >> 3) & 0x1F)
            ctx.assert_eq(
                (rp.timestamp - rtp_pkts[idx - 1].timestamp) & 0xFFFFFFFF,
                prev_dur,
                msg=f"RTP timestamp delta mismatch at packet {idx}",
            )


@register_test(
    "F21-T2-01",
    tier=2,
    features=("F21",),
    description="16-bit RTP sequence number wraparound (65534 -> 65535 -> 0 -> 1) handled cleanly",
)
def test_f21_t2_01_rtp_seq_wraparound(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    opusinfo = ctx.require_bin("opusinfo")

    pkt = ogg_opus.make_opus_packet(config=31, stereo=True)
    frames = _build_rtp_eth_ipv4_frames([pkt] * 6, seq_start=65534, ts_start=0xFFFFF800)
    pcap_path = ctx.tmp_dir / "seq_wrap.pcap"
    pcap_path.write_bytes(rtp_pcap.build_pcap(frames, linktype=rtp_pcap.DLT_EN10MB))
    out_opus = ctx.tmp_dir / "seq_wrap.opus"

    res = ctx.run([str(opusrtp), "--extract", str(pcap_path), "-o", str(out_opus)])
    ctx.assert_rc(res, 0, msg="opusrtp --extract failed on 16-bit seq wraparound")
    _assert_not_crashed(ctx, res.returncode, "opusrtp seq wraparound")
    ctx.require_file(out_opus, label="seq_wrap.opus")
    streams = probes.parse_ogg_opus_or_fail(ctx, out_opus.read_bytes(), label="seq_wrap.opus")
    ctx.assert_ge(len(streams[0].audio_packets), 2)
    ctx.assert_rc(ctx.run([str(opusinfo), str(out_opus)]), 0)


@register_test(
    "F21-T2-02",
    tier=2,
    features=("F21",),
    description="Out-of-order and duplicate RTP sequence numbers skipped cleanly with monotonic granule",
)
def test_f21_t2_02_rtp_ooo_and_duplicate_seq(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    opusinfo = ctx.require_bin("opusinfo")

    pkt = ogg_opus.make_opus_packet(config=31, stereo=True)
    seq_ts = [(100, 9600), (101, 10560), (99, 8640), (101, 10560), (102, 11520), (103, 12480)]
    frames = []
    for seq, ts in seq_ts:
        rtp_b = rtp_pcap.build_rtp_packet(pkt, seq=seq, timestamp=ts, ssrc=0x21020200, payload_type=120)
        frames.append(rtp_pcap.wrap_eth(rtp_pcap.wrap_ipv4(rtp_pcap.wrap_udp(rtp_b, dst_port=5004))))

    pcap_path = ctx.tmp_dir / "ooo_dup.pcap"
    pcap_path.write_bytes(rtp_pcap.build_pcap(frames, linktype=rtp_pcap.DLT_EN10MB))
    out_opus = ctx.tmp_dir / "ooo_dup.opus"

    ctx.assert_rc(ctx.run([str(opusrtp), "--extract", str(pcap_path), "-o", str(out_opus)]), 0)
    ctx.require_file(out_opus, label="ooo_dup.opus")
    streams = probes.parse_ogg_opus_or_fail(ctx, out_opus.read_bytes(), label="ooo_dup.opus")
    ctx.assert_ge(len(streams[0].audio_packets), 4)
    ctx.assert_le(len(streams[0].audio_packets), 5, msg="Out-of-order seq=99 must be dropped")
    ctx.assert_rc(ctx.run([str(opusinfo), str(out_opus)]), 0, msg="Granules must remain monotonic")


@register_test(
    "F21-T2-03",
    tier=2,
    features=("F21",),
    description="Mixed ARP, TCP, static PT=0, and invalid Opus UDP noise ignored while extracting 5 valid packets",
)
def test_f21_t2_03_mixed_noise_in_pcap(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    opusinfo = ctx.require_bin("opusinfo")

    good_pkt = ogg_opus.make_opus_packet(config=31, stereo=True)
    arp_frame = rtp_pcap.wrap_eth(b"\x00" * 28, ethertype=rtp_pcap.ETHERTYPE_ARP)
    tcp_frame = rtp_pcap.wrap_eth(rtp_pcap.wrap_ipv4(b"\x00" * 20, proto=rtp_pcap.IPPROTO_TCP))
    static_pt_rtp = rtp_pcap.build_rtp_packet(good_pkt, seq=1, timestamp=0, payload_type=0)
    static_pt_frame = rtp_pcap.wrap_eth(rtp_pcap.wrap_ipv4(rtp_pcap.wrap_udp(static_pt_rtp, dst_port=5004)))
    bad_opus_rtp = rtp_pcap.build_rtp_packet(b"\x03\x00", seq=2, timestamp=960, payload_type=120)
    bad_opus_frame = rtp_pcap.wrap_eth(rtp_pcap.wrap_ipv4(rtp_pcap.wrap_udp(bad_opus_rtp, dst_port=5004)))
    good_frames = _build_rtp_eth_ipv4_frames([good_pkt] * 5, dst_port=5004, pt=120, seq_start=10)

    frames = [arp_frame, tcp_frame, static_pt_frame, good_frames[0], bad_opus_frame, *good_frames[1:]]
    pcap_path = ctx.tmp_dir / "mixed_noise.pcap"
    pcap_path.write_bytes(rtp_pcap.build_pcap(frames, linktype=rtp_pcap.DLT_EN10MB))
    out_opus = ctx.tmp_dir / "mixed_noise.opus"

    ctx.assert_rc(ctx.run([str(opusrtp), "--extract", str(pcap_path), "-o", str(out_opus)]), 0)
    ctx.require_file(out_opus, label="mixed_noise.opus")
    streams = probes.parse_ogg_opus_or_fail(ctx, out_opus.read_bytes(), label="mixed_noise.opus")
    ctx.assert_eq(len(streams[0].audio_packets), 5, msg="Expected exact 5 valid Opus packets extracted")
    ctx.assert_rc(ctx.run([str(opusinfo), str(out_opus)]), 0)


@register_test(
    "F21-T2-04",
    tier=2,
    features=("F21",),
    description="Truncated packets at Eth/IPv4/IPv6/UDP/RTP layers and RTP CC/X/P overflows rejected without OOB",
)
def test_f21_t2_04_truncated_and_overflow_layers(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    good_pkt = ogg_opus.make_opus_packet(config=31, stereo=True)
    good_frames = _build_rtp_eth_ipv4_frames([good_pkt] * 2, dst_port=5004, pt=120, seq_start=1)

    # Craft adversarial truncated / overflow frames
    adv_frames = [
        b"\x01\x02\x03\x04\x05\x06",  # 6B Ethernet
        rtp_pcap.wrap_eth(b"\x45\x00\x00\x20" + b"\x00" * 8),  # 12B IPv4
        rtp_pcap.wrap_eth(b"\x60\x00\x00\x00" + b"\x00" * 16, ethertype=rtp_pcap.ETHERTYPE_IPV6),  # 20B IPv6
        rtp_pcap.wrap_eth(rtp_pcap.wrap_ipv4(b"\x00\x01\x00\x02")),  # 4B UDP
        rtp_pcap.wrap_eth(rtp_pcap.wrap_ipv4(rtp_pcap.wrap_udp(b"\x80\x78\x00\x01\x00\x00\x00\x00"))),  # 8B RTP
        # RTP CC=15 with only 12 bytes total
        rtp_pcap.wrap_eth(rtp_pcap.wrap_ipv4(rtp_pcap.wrap_udp(struct.pack(">BBHII", 0x8F, 120, 2, 960, 1)))),
        # RTP X=1 claiming ext_words=100 in 20B packet
        rtp_pcap.wrap_eth(
            rtp_pcap.wrap_ipv4(
                rtp_pcap.wrap_udp(struct.pack(">BBHIIHH", 0x90, 120, 3, 1920, 1, 0xBEDE, 100) + b"\x00\x00\x00\x00")
            )
        ),
        # RTP P=1 with pad_len=0 and pad_len=250 > payload
        rtp_pcap.wrap_eth(
            rtp_pcap.wrap_ipv4(rtp_pcap.wrap_udp(struct.pack(">BBHII", 0xA0, 120, 4, 2880, 1) + b"\xfc\xff\x00"))
        ),
        rtp_pcap.wrap_eth(
            rtp_pcap.wrap_ipv4(rtp_pcap.wrap_udp(struct.pack(">BBHII", 0xA0, 120, 5, 3840, 1) + b"\xfc\xff\xfa"))
        ),
    ]
    all_frames = [good_frames[0], *adv_frames, good_frames[1]]
    pcap_path = ctx.tmp_dir / "truncated_layers.pcap"
    pcap_path.write_bytes(rtp_pcap.build_pcap(all_frames, linktype=rtp_pcap.DLT_EN10MB))
    out_opus = ctx.tmp_dir / "truncated_layers.opus"

    res = ctx.run([str(opusrtp), "--extract", str(pcap_path), "-o", str(out_opus)])
    _assert_not_crashed(ctx, res.returncode, "opusrtp truncated layers")
    ctx.assert_rc(res, 0)
    ctx.require_file(out_opus, label="truncated_layers.opus")
    streams = probes.parse_ogg_opus_or_fail(ctx, out_opus.read_bytes(), label="truncated_layers.opus")
    ctx.assert_eq(len(streams[0].audio_packets), 2, msg="Valid packets bracketing malformed ones must survive")


@register_test(
    "F21-T2-05",
    tier=2,
    features=("F21",),
    description="PCAP capture truncation (incl_len < orig_len), bad PCAP magic 0xDEADBEEF, and truncated 10B PCAP",
)
def test_f21_t2_05_pcap_truncation_and_corrupt_magic(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    pkt = ogg_opus.make_exact_len_opus_packet(60, stereo=True, config=31)
    full_frame = _build_rtp_eth_ipv4_frames([pkt], dst_port=5004, pt=120)[0]

    # (a) incl_len < orig_len (truncate capture to 60 bytes while declaring orig_len=len(full_frame))
    trunc_cap = rtp_pcap.build_pcap([(full_frame[:60], 1700000000, 0, len(full_frame))], linktype=rtp_pcap.DLT_EN10MB)
    p_a = ctx.tmp_dir / "incl_lt_orig.pcap"
    p_a.write_bytes(trunc_cap)
    r_a = ctx.run([str(opusrtp), "--extract", str(p_a), "-o", str(ctx.tmp_dir / "incl_lt_orig.opus")])
    _assert_not_crashed(ctx, r_a.returncode, "opusrtp incl_len < orig_len")

    # (b) Bad PCAP magic 0xDEADBEEF
    p_b = ctx.tmp_dir / "bad_magic.pcap"
    p_b.write_bytes(struct.pack("<IHHiIII", 0xDEADBEEF, 2, 4, 0, 0, 65535, 1))
    r_b = ctx.run([str(opusrtp), "--extract", str(p_b), "-o", str(ctx.tmp_dir / "bad_magic.opus")])
    ctx.assert_rc_nonzero(r_b, msg="Bad PCAP magic must fail with non-zero exit")
    _assert_not_crashed(ctx, r_b.returncode, "opusrtp bad magic")

    # (c) Truncated 10-byte PCAP
    p_c = ctx.tmp_dir / "trunc_10b.pcap"
    p_c.write_bytes(b"\xd4\xc3\xb2\xa1\x02\x00\x04\x00\x00\x00")
    r_c = ctx.run([str(opusrtp), "--extract", str(p_c), "-o", str(ctx.tmp_dir / "trunc_10b.opus")])
    ctx.assert_rc_nonzero(r_c, msg="Truncated 10B PCAP must fail with non-zero exit")
    _assert_not_crashed(ctx, r_c.returncode, "opusrtp trunc 10B")


@register_test(
    "F21-T2-06",
    tier=2,
    features=("F21",),
    description="Invalid RTP versions (V=0, 1, 3) rejected by opus_rtp::parse_rtp (InvalidVersion) and skipped by opusrtp",
)
def test_f21_t2_06_invalid_rtp_version(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    pkt = ogg_opus.make_opus_packet(config=31, stereo=True)

    frames = []
    for bad_v in (0, 1, 3):
        bad_rtp = rtp_pcap.build_rtp_packet(pkt, seq=bad_v, timestamp=0, payload_type=120, version=bad_v)
        frames.append(rtp_pcap.wrap_eth(rtp_pcap.wrap_ipv4(rtp_pcap.wrap_udp(bad_rtp, dst_port=5004))))
    frames.extend(_build_rtp_eth_ipv4_frames([pkt] * 3, dst_port=5004, pt=120, seq_start=10))

    pcap_path = ctx.tmp_dir / "bad_rtp_ver.pcap"
    pcap_path.write_bytes(rtp_pcap.build_pcap(frames, linktype=rtp_pcap.DLT_EN10MB))
    out_opus = ctx.tmp_dir / "bad_rtp_ver.opus"

    res = ctx.run([str(opusrtp), "--extract", str(pcap_path), "-o", str(out_opus)])
    ctx.assert_rc(res, 0)
    ctx.require_file(out_opus, label="bad_rtp_ver.opus")
    streams = probes.parse_ogg_opus_or_fail(ctx, out_opus.read_bytes(), label="bad_rtp_ver.opus")
    ctx.assert_eq(len(streams[0].audio_packets), 3, msg="Invalid V=0/1/3 RTP packets must be skipped")

    rust_probe = """
use opus_rtp::parse_rtp;

fn main() {
    for bad_v in [0u8, 1u8, 3u8] {
        let mut pkt = [0u8; 15];
        pkt[0] = bad_v << 6;
        pkt[1] = 120;
        pkt[12] = 0xfc;
        pkt[13] = 0xff;
        pkt[14] = 0xfe;
        let err = parse_rtp(&pkt).expect_err("V != 2 must return Err");
        let dbg = format!("{:?}", err).to_lowercase();
        assert!(dbg.contains("version"), "expected InvalidVersion error for V={bad_v}, got {dbg}");
    }
    let mut good = [0u8; 15];
    good[0] = 2u8 << 6;
    good[1] = 120;
    good[12] = 0xfc;
    good[13] = 0xff;
    good[14] = 0xfe;
    assert!(parse_rtp(&good).is_ok(), "V == 2 must parse");
    println!("RTP_INVALID_VERSION_OK");
}
"""
    p_res = probes.run_external_rust_probe(
        ctx, rust_probe, deps={"opus_rtp": {"package": "opus-rtp"}}, probe_name="f21_t2_06_ver"
    )
    ctx.assert_rc(p_res, 0, msg="opus_rtp::parse_rtp InvalidVersion probe failed")
    ctx.assert_in("RTP_INVALID_VERSION_OK", p_res.stdout_text)


@register_test(
    "F21-T2-07",
    tier=2,
    features=("F21",),
    description="Invalid opusrtp CLI arguments (mix file + --extract, bad port, bad PT, missing pcap) exit non-zero",
)
def test_f21_t2_07_invalid_cli_args(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    dummy_pcap = ctx.tmp_dir / "dummy.pcap"
    dummy_pcap.write_bytes(rtp_pcap.build_pcap([], linktype=rtp_pcap.DLT_EN10MB))
    dummy_opus = ctx.tmp_dir / "dummy.opus"
    dummy_opus.write_bytes(b"OggS")

    bad_invocations = [
        [str(opusrtp), "--extract", str(dummy_pcap), str(dummy_opus)],
        [str(opusrtp), "--extract", str(dummy_pcap), "-p", "0", "-o", str(ctx.tmp_dir / "o1.opus")],
        [str(opusrtp), "--extract", str(dummy_pcap), "-p", "70000", "-o", str(ctx.tmp_dir / "o2.opus")],
        [str(opusrtp), "--extract", str(dummy_pcap), "-p", "-1", "-o", str(ctx.tmp_dir / "o3.opus")],
        [str(opusrtp), "--extract", str(dummy_pcap), "-t", "200", "-o", str(ctx.tmp_dir / "o4.opus")],
        [str(opusrtp), "--extract", str(ctx.tmp_dir / "no_such_file.pcap"), "-o", str(ctx.tmp_dir / "o5.opus")],
    ]
    for cmd in bad_invocations:
        res = ctx.run(cmd)
        ctx.assert_rc_nonzero(res, msg=f"Expected non-zero exit for invalid args: {cmd}")
        _assert_not_crashed(ctx, res.returncode, f"opusrtp invalid args {cmd}")


@register_test(
    "F21-T2-08",
    tier=2,
    features=("F21",),
    description="opusrtp --extract -o - writes pure Ogg Opus to stdout without log contamination",
)
def test_f21_t2_08_extract_stdout_quiet(ctx: TestContext) -> None:
    opusrtp = ctx.require_bin("opusrtp")
    pkt = ogg_opus.make_opus_packet(config=31, stereo=True)
    frames = _build_rtp_eth_ipv4_frames([pkt] * 6, dst_port=5004, pt=120)
    pcap_path = ctx.tmp_dir / "stdout_ext.pcap"
    pcap_path.write_bytes(rtp_pcap.build_pcap(frames, linktype=rtp_pcap.DLT_EN10MB))

    res = ctx.run([str(opusrtp), "--quiet", "--extract", str(pcap_path), "-o", "-"])
    ctx.assert_rc(res, 0, msg="opusrtp --extract -o - failed")
    ctx.assert_true(
        res.stdout.startswith(b"OggS"),
        msg=f"stdout must start directly with OggS (no log leakage), got {res.stdout[:16]!r}",
    )
    streams = probes.parse_ogg_opus_or_fail(ctx, res.stdout, strict_crc=True, label="opusrtp stdout Ogg Opus")
    ctx.assert_eq(len(streams), 1)
    ctx.assert_eq(len(streams[0].audio_packets), 6)
