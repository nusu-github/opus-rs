"""Zero-Rust-dependency self-test suite for the opus-rs E2E test infrastructure.

Invoked via ``python3 e2e/run_e2e.py --self-test`` (or directly as a script).
Runs completely offline with ZERO compiled Rust binaries and verifies:
  1. All 8 pure-Python generator/parser modules against RFC KATs & round-trips
  2. All oracles in e2e/lib/probes.py & e2e/lib/pcm.py
  3. Core harness mechanics (TestRegistry, timeout enforcement, mktemp cleanup,
     JSON & JUnit XML emission)
  4. Negative / mutation / broken-binary checks (Ogg bit-flip, 5.1 channel swap,
     sorryAx/custom Lean axiom, panic_bounds_check in objdump, altered final_range,
     non-zero silence tail, AND running real Tier 1/2/3/4 E2E tests against
     missing binaries and fake `exit 0` stub binaries -> MUST genuinely FAIL!)
  5. Full F01..F28 Coverage Inventory Audit across all 10 suite modules

Returns 0 if 100% of checks pass, 1 if any check fails.
Strictly Python 3.12+ standard library only.
"""

from __future__ import annotations

import importlib
import json
import math
import os
import shutil
import socket
import stat
import subprocess
import sys
import tempfile
import traceback
import xml.etree.ElementTree as ET
from pathlib import Path
from typing import Callable, Sequence

from e2e import ALL_FEATURES, REPO_ROOT, STANDARD_LEAN_AXIOMS
from e2e.lib import aiff, flac, images, ogg, ogg_opus, pcm, rtp_pcap, wav
from e2e.lib.harness import (
    REGISTRY,
    RepoPaths,
    TestCase,
    TestContext,
    TestRegistry,
    run_selected_tests,
    write_json_report,
    write_junit_xml,
)
from e2e.lib.probes import (
    analyze_objdump_disasm,
    assert_lean_axioms_clean,
    compare_save_range,
    compare_save_range_or_fail,
    extract_lean_hex_constants,
    extract_rust_hex_constants,
    parse_ogg_opus_or_fail,
    parse_opus_compare_or_fail,
    parse_opus_compare_output,
    parse_save_range,
    parse_save_range_or_fail,
    parse_wav_or_fail,
    run_opus_compare,
    run_opus_compare_rfc8251,
    scan_forbidden_patterns,
)

EXPECTED_SUITE_FILES: tuple[str, ...] = (
    "test_f01_f05_core.py",
    "test_f06_f10_q1_q2.py",
    "test_f11_f16_simd_fp.py",
    "test_f17_c_abi.py",
    "test_f18_f21_container.py",
    "test_f22_f24_dsp_enc_dec.py",
    "test_f25_f26_info_rtp.py",
    "test_f27_f28_ci_vec.py",
    "test_tier3_pairwise.py",
    "test_tier4_scenarios.py",
)


def _assert(cond: bool, msg: str) -> None:
    if not cond:
        raise AssertionError(msg)


def _assert_raises(exc_type: type[BaseException], fn: Callable[[], object], msg: str) -> None:
    try:
        fn()
    except exc_type:
        return
    raise AssertionError(f"Expected {exc_type.__name__} to be raised: {msg}")


# ======================================================================
# 1. All 8 Generator / Parser Modules (RFC KATs & Round-Trips)
# ======================================================================


def check_generators_and_parsers() -> None:
    # --- Ogg CRC32 KATs, lacing (0/255/510/70000), multi-page & muxing ---
    _assert(ogg.ogg_crc32(b"") == 0x00000000, "ogg_crc32(b'') must be 0")
    _assert(
        ogg.ogg_crc32(b"123456789") == 0x89A1897F,
        f"ogg_crc32('123456789') expected 0x89A1897F, got 0x{ogg.ogg_crc32(b'123456789'):08X}",
    )
    for plen, expected_lace in (
        (0, bytes([0])),
        (1, bytes([1])),
        (254, bytes([254])),
        (255, bytes([255, 0])),
        (256, bytes([255, 1])),
        (510, bytes([255, 255, 0])),
    ):
        encoded = ogg.encode_lacing(plen)
        _assert(encoded == expected_lace, f"encode_lacing({plen}) = {list(encoded)} != {list(expected_lace)}")
        lengths, continued = ogg.decode_lacing(encoded)
        _assert(lengths == [plen] and not continued, f"decode_lacing({plen}) mismatch")

    sb = ogg.OggStreamBuilder(serial=0x11223344)
    big_pkt = bytes((i * 13) & 0xFF for i in range(70000))
    sb.add_packet(b"small", granule=0, flush_after=True)
    sb.add_packet(big_pkt, granule=960, eos=True)
    raw_ogg = sb.to_bytes()
    pages, skipped = ogg.parse_ogg_pages(raw_ogg, strict_crc=True)
    _assert(skipped == 0 and len(pages) >= 3, f"expected >= 3 pages for 70000B spanning packet, got {len(pages)}")
    _assert(pages[1].granule == -1, "spanning page must have granule == -1")
    _assert(pages[2].is_continuation, "continuation page must set OGG_FLAG_CONTINUATION")
    streams = ogg.demux_ogg_streams(raw_ogg, strict_crc=True)
    _assert(len(streams) == 1 and streams[0].packets == [b"small", big_pkt], "demux 70000B round-trip mismatch")

    # --- FLAC CRC-8 / CRC-16 KATs, VERBATIM FLAC & Ogg-FLAC ---
    _assert(flac.flac_crc8(b"123456789") == 0xF4, "flac_crc8('123456789') != 0xF4")
    _assert(flac.flac_crc16(b"123456789") == 0xFEE8, "flac_crc16('123456789') != 0xFEE8")
    for v in (0, 127, 128, 2047, 65535, 0x1FFFFF, 0xFFFFFFFF):
        enc_u = flac.encode_flac_utf8(v)
        dec_v, consumed = flac.decode_flac_utf8(enc_u)
        _assert(dec_v == v and consumed == len(enc_u), f"FLAC UTF-8 round-trip failed for {v}")

    sig_fl = pcm.gen_sine(48000, 2304, channels=2, freqs=(440.0, 660.0), amp=0.5)
    png32 = images.make_png_32x32(color_type=2)
    fpic = (1, "image/png", "Icon", 32, 32, 24, 0, png32)
    fl_bytes = flac.make_flac(sig_fl, 48000, 2, bits=16, comments=["TITLE=Kat", "REPLAYGAIN_TRACK_GAIN=-6.00 dB"], pictures=[fpic])
    fl_data = flac.validate_flac(fl_bytes)
    _assert(fl_data.rate == 48000 and fl_data.channels == 2 and fl_data.total_samples == 2304, "FLAC validate mismatch")
    _assert(len(fl_data.pictures) == 1 and fl_data.pictures[0].img_data == png32, "FLAC picture mismatch")

    oga_bytes = flac.make_ogg_flac(sig_fl, 48000, 2, bits=16, comments=["TITLE=OggFlacKat"])
    _assert(oga_bytes[28:33] == b"\x7fFLAC", "Ogg-FLAC mapping header must start with \\x7fFLAC at offset 28")
    oga_data = flac.validate_ogg_flac(oga_bytes)
    _assert(oga_data.total_samples == 2304 and oga_data.rate == 48000, "Ogg-FLAC validate mismatch")

    # --- AIFF IEEE-80 KATs & AIFF/AIFC round-trips ---
    _assert(
        aiff.encode_ieee80(44100.0) == bytes.fromhex("400eac44000000000000"),
        "IEEE-80 44100.0 KAT mismatch",
    )
    _assert(
        aiff.encode_ieee80(48000.0) == bytes.fromhex("400ebb80000000000000"),
        "IEEE-80 48000.0 KAT mismatch",
    )
    _assert(aiff.decode_ieee80(aiff.encode_ieee80(44100.0)) == 44100.0, "IEEE-80 decode 44100 mismatch")
    _assert(aiff.decode_ieee80(aiff.encode_ieee80(48000.0)) == 48000.0, "IEEE-80 decode 48000 mismatch")

    aiff_s = pcm.gen_sine(48000, 1024, channels=2, amp=0.5)
    pa = aiff.parse_aiff(aiff.make_aiff(aiff_s, 48000, 2, bits=16))
    pc = aiff.parse_aiff(aiff.make_aifc(aiff_s, 48000, 2, bits=16, compression=b"sowt"))
    _assert(pa.form_type == b"AIFF" and pa.rate == 48000.0 and pa.num_frames == 1024, "AIFF round-trip mismatch")
    _assert(pc.form_type == b"AIFC" and pc.compression == b"sowt" and pc.num_frames == 1024, "AIFC sowt mismatch")

    # --- WAV & WAVEFORMATEXTENSIBLE ---
    for bits, is_flt in ((8, False), (16, False), (24, False), (32, True)):
        wb = wav.make_wav(aiff_s, 48000, 2, bits=bits, is_float=is_flt)
        pw = wav.parse_wav(wb)
        _assert(pw.bits == bits and pw.is_float == is_flt and pw.num_frames == 1024, f"WAV {bits}/{is_flt} mismatch")
    s71, _ = pcm.gen_surround_7_1(48000, 256)
    p71 = wav.parse_wav(wav.make_wav(s71, 48000, 8, bits=16, extensible=True))
    _assert(p71.is_extensible and p71.channel_mask == 0x63F and p71.fmt_size == 40, "7.1 WAVEFORMATEXTENSIBLE mismatch")
    # Permutation bijection check for 1..8 channels
    for ch in range(1, 9):
        ch_lists = [[float(c)] for c in range(ch)]
        rt = wav.vorbis_to_wav_channels(wav.wav_to_vorbis_channels(ch_lists))
        _assert(rt == ch_lists, f"WAV_PERMUTE_MATRIX bijection failed for {ch}ch")

    # Odd-length implausible WAV (0xFFFFFFFF) round-trips (8-bit 3 frames & 24-bit 1 frame mono)
    w8_imp = wav.make_wav_implausible_length([0.0, 0.5, -0.5], rate=48000, channels=1, bits=8)
    p8_imp = wav.parse_wav(w8_imp, allow_implausible_size=True)
    _assert(
        p8_imp.num_frames == 3 and len(p8_imp.pcm_bytes) == 3 and p8_imp.data_size == 0xFFFFFFFF,
        f"Odd-length 8-bit implausible WAV mismatch: frames={p8_imp.num_frames}, bytes={len(p8_imp.pcm_bytes)}",
    )
    w24_imp = wav.make_wav_implausible_length([0.5], rate=48000, channels=1, bits=24)
    p24_imp = wav.parse_wav(w24_imp, allow_implausible_size=True)
    _assert(
        p24_imp.num_frames == 1 and len(p24_imp.pcm_bytes) == 3 and abs(p24_imp.samples[0] - 0.5) < 1e-4,
        f"Odd-length 24-bit implausible WAV mismatch: frames={p24_imp.num_frames}, bytes={len(p24_imp.pcm_bytes)}",
    )

    # --- Images (PNG RGB/RGBA/Gray/PLTE + JPEG + GIF) ---
    for ct in (0, 2, 3, 6):
        pi = images.parse_png_info(images.make_png(32, 32, color_type=ct))
        _assert(pi.width == 32 and pi.height == 32 and pi.color_type == ct, f"PNG color_type {ct} mismatch")
    ji = images.parse_jpeg_info(images.make_jpeg(64, 64, components=3))
    _assert(ji.width == 64 and ji.height == 64 and ji.components == 3, "JPEG 64x64 mismatch")
    gi = images.parse_gif_info(images.make_gif(32, 32))
    _assert(gi.width == 32 and gi.height == 32, "GIF 32x32 mismatch")

    # --- OpusHead (Families 0/1/2/3/255, silent 255, v2) + OpusTags + Exact 255/510B Packets ---
    h0 = ogg_opus.parse_opus_head(ogg_opus.build_opus_head(channels=2, mapping_family=0))
    _assert(h0.channels == 2 and h0.mapping_family == 0, "OpusHead Fam 0 mismatch")
    h1 = ogg_opus.parse_opus_head(
        ogg_opus.build_opus_head(channels=3, mapping_family=1, stream_count=1, coupled_count=1, channel_mapping=(0, 255, 1))
    )
    _assert(h1.channel_mapping == (0, 255, 1), "OpusHead Fam 1 silent ch 255 mismatch")
    h2 = ogg_opus.parse_opus_head(ogg_opus.build_opus_head(channels=4, mapping_family=2))
    _assert(h2.mapping_family == 2 and h2.channels == 4, "OpusHead Fam 2 mismatch")
    mat = ogg_opus.make_identity_demix_matrix(4)
    h3 = ogg_opus.parse_opus_head(
        ogg_opus.build_opus_head(channels=4, mapping_family=3, stream_count=2, coupled_count=2, demix_matrix=mat)
    )
    _assert(h3.mapping_family == 3 and list(h3.demix_matrix) == mat, "OpusHead Fam 3 Q15 matrix mismatch")
    h255 = ogg_opus.parse_opus_head(ogg_opus.build_opus_head(channels=4, mapping_family=255))
    _assert(h255.mapping_family == 255 and h255.stream_count == 4 and h255.coupled_count == 0, "OpusHead Fam 255 mismatch")
    hv2 = ogg_opus.parse_opus_head(ogg_opus.build_opus_head(channels=2, version=2, trailing_bytes=b"\x01\x02\x03\x04"))
    _assert(hv2.version == 2 and hv2.trailing_bytes == b"\x01\x02\x03\x04", "OpusHead v2 trailing mismatch")

    pic_tag = ogg_opus.make_picture_comment(1, "image/png", "Icon", 32, 32, 24, 0, png32)
    tags_b = ogg_opus.build_opus_tags(
        vendor="self-test",
        comments=["TITLE=日本語", ogg_opus.r128_gain_tag("track", -256), pic_tag],
        padding_bytes=64,
    )
    ptags = ogg_opus.parse_opus_tags(tags_b, strict_utf8=True)
    _assert(
        ptags.r128_track_gain() == -256 and len(ptags.pictures()) == 1 and ptags.padding_len == 64,
        "OpusTags padded round-trip mismatch",
    )
    tags_bin = ogg_opus.build_opus_tags(
        vendor="self-test",
        comments=["TITLE=BinSuffix"],
        binary_suffix=b"\x01\xAB\xCD",
    )
    ptags_bin = ogg_opus.parse_opus_tags(tags_bin, strict_utf8=True)
    _assert(ptags_bin.binary_suffix == b"\x01\xAB\xCD", "OpusTags binary_suffix round-trip mismatch")

    p255 = ogg_opus.make_exact_len_opus_packet(255)
    p510 = ogg_opus.make_exact_len_opus_packet(510)
    _assert(len(p255) == 255 and len(p510) == 510, "exact-len 255/510B Opus packet mismatch")
    opus_stream = ogg_opus.build_ogg_opus_stream(ogg_opus.build_opus_head(2), tags_b, [(p255, 960), (p510, 960)])
    parsed_os = ogg_opus.parse_ogg_opus_stream(opus_stream)
    _assert(len(parsed_os) == 1 and list(parsed_os[0].audio_packets) == [p255, p510], "Ogg Opus stream round-trip mismatch")

    # --- RFC 1071 Checksum KAT + RTP (CC/X/P) + PCAP 3 DLTs + IPv4/IPv6 + UdpCaptureServer ---
    _assert(
        rtp_pcap.inet_checksum(bytes.fromhex("0001f203f4f5f6f7")) == 0x220D,
        "RFC 1071 inet_checksum KAT != 0x220D",
    )
    rtp_raw = rtp_pcap.build_rtp_packet(
        p255, seq=65535, timestamp=960, ssrc=0x12345678, payload_type=120,
        csrcs=(0xAABBCCDD, 0x11223344), ext_profile=0xBEDE, ext_words=(0xDEADBEEF,), pad_len=4,
    )
    prtp = rtp_pcap.parse_rtp_packet(rtp_raw)
    _assert(
        prtp.version == 2 and prtp.seq == 65535 and prtp.payload == p255
        and len(prtp.csrcs) == 2 and prtp.extension and prtp.padding and prtp.pad_len == 4,
        "RTP CC/X/P round-trip mismatch",
    )
    for dlt, frame in (
        (
            rtp_pcap.DLT_EN10MB,
            rtp_pcap.wrap_eth(
                rtp_pcap.wrap_ipv4(rtp_pcap.wrap_udp(rtp_raw)),
                vlan_tags=((rtp_pcap.ETHERTYPE_VLAN_8021Q, 100),),
            ),
        ),
        (rtp_pcap.DLT_EN10MB, rtp_pcap.wrap_eth(rtp_pcap.wrap_ipv6(rtp_pcap.wrap_udp(rtp_raw, src_ip="::1", dst_ip="::1", ipv6=True)), ethertype=rtp_pcap.ETHERTYPE_IPV6)),
        (rtp_pcap.DLT_NULL, rtp_pcap.wrap_loopback(rtp_pcap.wrap_ipv4(rtp_pcap.wrap_udp(rtp_raw)))),
        (rtp_pcap.DLT_LINUX_SLL, rtp_pcap.wrap_linux_sll(rtp_pcap.wrap_ipv4(rtp_pcap.wrap_udp(rtp_raw)))),
    ):
        pf = rtp_pcap.parse_pcap(rtp_pcap.build_pcap([frame], linktype=dlt))
        _assert(pf.linktype == dlt and len(pf.records) == 1 and pf.records[0].data == frame, f"PCAP DLT {dlt} mismatch")

    with rtp_pcap.UdpCaptureServer(host="127.0.0.1", port=0) as srv:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as tx:
            tx.sendto(rtp_raw, ("127.0.0.1", srv.port))
        pkts = srv.wait_for_packets(1, timeout=2.0)
        _assert(len(pkts) == 1 and pkts[0] == rtp_raw, "UdpCaptureServer loopback capture mismatch")


# ======================================================================
# 2. All Oracles in probes.py & pcm.py
# ======================================================================


def check_oracles() -> None:
    # --- pcm.py DSP oracles ---
    for rate, target_hz in ((48000, 440.0), (48000, 1000.0), (96000, 28000.0)):
        sig = pcm.gen_sine(rate, rate // 4, channels=1, base_freq=target_hz, amp=0.5)
        dom, _ = pcm.dominant_frequency(sig, rate, f_min=100.0, f_max=rate * 0.45, step_hz=20.0)
        _assert(abs(dom - target_hz) <= 20.0, f"dominant_frequency({target_hz}) got {dom}")

    s_ref = pcm.gen_sine(48000, 4800, channels=1, base_freq=1000.0, amp=0.25)
    s_plus6 = [x * (10.0 ** (6.0 / 20.0)) for x in s_ref]
    s_minus6 = [x * (10.0 ** (-6.0 / 20.0)) for x in s_ref]
    _assert(abs(pcm.rms(s_plus6) / pcm.rms(s_ref) - 1.99526) < 0.01, "+6 dB gain ratio mismatch")
    _assert(abs(pcm.rms(s_minus6) / pcm.rms(s_ref) - 0.50119) < 0.01, "-6 dB gain ratio mismatch")
    _assert(pcm.cross_correlation(s_ref, s_ref) > 0.999, "in-phase cross_correlation failed")
    _assert(pcm.cross_correlation(s_ref, [-x for x in s_ref]) < -0.999, "anti-phase cross_correlation failed")
    lag, corr, snr_db = pcm.aligned_correlation_and_snr(s_ref, [0.0] * 12 + s_ref[:-12], max_lag=32)
    _assert(lag == 12 and corr > 0.99 and snr_db > 40.0, f"aligned_correlation_and_snr mismatch: {(lag, corr, snr_db)}")

    sil = [0.0] * 500
    ok_sil, _, _ = pcm.check_silence_tail(sil, 200, max_rms=0.0, max_peak=0.0)
    _assert(ok_sil, "check_silence_tail should pass on exact zero tail")

    # --- probes.py --save-range parser & comparator ---
    rng_text = (
        "960, 80, [[1, 79], MDCT, FB, S, 960, 123456789]\n"
        "960, 140, [[1, 69], MDCT, FB, S, 960, 111], [[1, 68], LP, WB, M, 960, 222]\n"
    )
    recs = parse_save_range(rng_text)
    _assert(len(recs) == 2 and recs[0]["final_range"] == 123456789 and recs[1]["final_ranges"] == [111, 222], "parse_save_range mismatch")
    compare_save_range(rng_text, rng_text)

    # --- probes.py opus_compare output parser ---
    passed, q, err = parse_opus_compare_output(
        "Internal weighted error is 0.0123\nOpus quality metric: 98.4 %\nTest vector PASSES\n"
    )
    _assert(passed and q == 98.4 and abs((err or 0.0) - 0.0123) < 1e-6, "opus_compare PASS parse failed")
    passed_f, q_f, _ = parse_opus_compare_output(
        "Internal weighted error is 42.5\nOpus quality metric: -12.3 %\nTest vector FAILS\n"
    )
    _assert((not passed_f) and q_f == -12.3, "opus_compare FAIL parse failed")

    # --- probes.py Lean #print axioms ---
    clean_ax = (
        "'Opus.fft_equiv' depends on axioms: [propext, Classical.choice, Quot.sound]\n"
        "'Opus.cwrs_card' does not depend on any axioms\n"
    )
    ax_map = assert_lean_axioms_clean(clean_ax, allowed_axioms=STANDARD_LEAN_AXIOMS, min_theorems=2)
    _assert(len(ax_map) == 2, "clean Lean axioms count mismatch")

    # --- probes.py Rust <-> Lean hex constant extraction ---
    rs_src = "// f32::from_bits(0xDEADBEEF)\nconst C: [f32; 2] = [f32::from_bits(0x3f80_0000_u32), f32::from_bits(0xbf800000)];"
    ln_src = "-- 0xDEADBEEF\ndef c0 := toBits32 0x3f800000\ndef c1 := ofBits 0xbf800000"
    _assert(extract_rust_hex_constants(rs_src) == [0x3F800000, 0xBF800000], "extract_rust_hex_constants mismatch")
    _assert(extract_lean_hex_constants(ln_src) == [0x3F800000, 0xBF800000], "extract_lean_hex_constants mismatch")

    # --- probes.py objdump -d analyzer ---
    disasm = (
        "0000000000001000 <opus_rs::verified_fp::mdct_kernel>:\n"
        "    1000:\tc4 e2 75 b8 c2\tvfmadd231ps %ymm2,%ymm1,%ymm0\n"
        "    1005:\tc4 e2 6d a8 cb\tvfmadd213ps %ymm3,%ymm2,%ymm1\n"
        "    100a:\tc5 f5 fe c1\tvpaddd %ymm1,%ymm1,%ymm0\n"
        "    100e:\tc3\tret\n"
    )
    st = analyze_objdump_disasm(disasm, symbol_filter=r"verified_fp")
    _assert(
        st["fma_ops"] == 2 and st["avx2_int_ops"] == 1 and st["panic_bounds_checks"] == 0 and st["x87_ops"] == 0,
        f"analyze_objdump_disasm mismatch: {st}",
    )

    # --- probes.py forbidden pattern scanner (line + block comments + # in .sh/.toml) ---
    with tempfile.TemporaryDirectory(prefix="opus_st_scan_") as td:
        p = Path(td)
        (p / "ok.rs").write_text(
            "// admit() in line comment\n"
            "/* multi-line\n"
            "   admit() /* nested admit() */\n"
            "*/\n"
            "fn f() -> u32 { 1 }\n",
            encoding="utf-8",
        )
        (p / "bad.rs").write_text("/* ok */\nfn g() { admit(); }\n", encoding="utf-8")
        hits = scan_forbidden_patterns([p], [r"\badmit\s*\("], extensions=(".rs",), ignore_comments=True)
        _assert(
            len(hits) == 1 and hits[0][0].name == "bad.rs" and hits[0][1] == 2,
            f"scan_forbidden_patterns Rust comment stripping mismatch: {hits}",
        )

        (p / "ok.lean").write_text(
            "-- sorry in line comment\n"
            "/- multi-line\n"
            "   sorry /- nested sorry -/\n"
            "-/\n"
            "theorem ok : True := trivial\n",
            encoding="utf-8",
        )
        (p / "bad.lean").write_text("/- comment -/\ntheorem bad : False := by sorry\n", encoding="utf-8")
        lean_hits = scan_forbidden_patterns([p], [r"\bsorry\b"], extensions=(".lean",), ignore_comments=True)
        _assert(
            len(lean_hits) == 1 and lean_hits[0][0].name == "bad.lean" and lean_hits[0][1] == 2,
            f"scan_forbidden_patterns Lean comment stripping mismatch: {lean_hits}",
        )

        (p / "gate.sh").write_text("# never use -ffast-math or -Ofast\necho clean\n", encoding="utf-8")
        (p / "bad.toml").write_text('# -ffast-math in comment\nflags = ["-Ofast"]\n', encoding="utf-8")
        sh_toml_hits = scan_forbidden_patterns(
            [p / "gate.sh", p / "bad.toml"],
            [r"-ffast-math\b", r"-Ofast\b"],
            ignore_comments=True,
        )
        _assert(
            len(sh_toml_hits) == 1 and sh_toml_hits[0][0].name == "bad.toml" and sh_toml_hits[0][1] == 2,
            f"scan_forbidden_patterns # comment stripping mismatch: {sh_toml_hits}",
        )

    # --- probes.py run_opus_compare ref_is_mono=True upmix & run_opus_compare_rfc8251 ---
    with tempfile.TemporaryDirectory(prefix="opus_st_cmp_") as td:
        td_path = Path(td)
        mock_c_dir = td_path / "c_ref"
        mock_c_dir.mkdir()
        mock_cmp = mock_c_dir / "opus_compare"
        mock_cmp.write_text(
            "#!/usr/bin/env python3\n"
            "import sys\n"
            "from pathlib import Path\n"
            "args = sys.argv[1:]\n"
            "ref_p = Path(args[-2])\n"
            "tst_p = Path(args[-1])\n"
            "if ref_p.name.startswith('fail_'):\n"
            "    print('Internal weighted error is 99.0')\n"
            "    print('Opus quality metric: -50.0 %')\n"
            "    print('Test vector FAILS')\n"
            "    sys.exit(1)\n"
            "if '-s' not in args:\n"
            "    # Verify ref_p is 2x test_p (mono upmixed to stereo (s, s))\n"
            "    ref_b = ref_p.read_bytes()\n"
            "    tst_b = tst_p.read_bytes()\n"
            "    if len(ref_b) != 2 * len(tst_b):\n"
            "        sys.stderr.write(f'Sample counts do not match ({len(ref_b)} vs 2*{len(tst_b)})\\n')\n"
            "        sys.exit(1)\n"
            "    for i in range(0, len(tst_b), 2):\n"
            "        s = tst_b[i:i+2]\n"
            "        if ref_b[2*i:2*i+4] != s + s:\n"
            "            sys.stderr.write('Stereo upmix sample mismatch\\n')\n"
            "            sys.exit(1)\n"
            "print('Internal weighted error is 0.000000')\n"
            "print('Opus quality metric: 100.0 %')\n"
            "print('Test vector PASSES')\n",
            encoding="utf-8",
        )
        mock_cmp.chmod(mock_cmp.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)

        ctx_cmp = TestContext(
            tmp_dir=td_path / "work",
            paths=RepoPaths.from_root(td_path, c_ref_dir=mock_c_dir),
            timeout=10.0,
        )
        ctx_cmp.tmp_dir.mkdir(parents=True, exist_ok=True)
        mono_raw = pcm.pack_pcm([0.0, 0.25, -0.5, 0.75], bits=16, is_float=False, endian="<")
        mono_ref = ctx_cmp.tmp_dir / "mono_ref.pcm"
        mono_tst = ctx_cmp.tmp_dir / "mono_tst.pcm"
        mono_ref.write_bytes(mono_raw)
        mono_tst.write_bytes(mono_raw)

        q_m, err_m = run_opus_compare(
            ctx_cmp, mono_ref, mono_tst, stereo=False, rate=48000, min_q=99.0, ref_is_mono=True
        )
        _assert(q_m == 100.0 and err_m == 0.0, f"run_opus_compare ref_is_mono failed: {(q_m, err_m)}")

        # RFC 8251 fallback: primary fails, alt passes -> returns alt filename
        ref_fail = ctx_cmp.tmp_dir / "fail_v01.dec"
        ref_alt = ctx_cmp.tmp_dir / "pass_v01m.dec"
        st_raw = mono_raw + mono_raw
        ref_fail.write_bytes(st_raw)
        ref_alt.write_bytes(st_raw)
        q_r, err_r, matched = run_opus_compare_rfc8251(
            ctx_cmp, ref_fail, ref_alt, mono_tst, stereo=True, rate=48000, min_q=0.0
        )
        _assert(
            q_r == 100.0 and err_r == 0.0 and matched == "pass_v01m.dec",
            f"run_opus_compare_rfc8251 fallback mismatch: {(q_r, err_r, matched)}",
        )
        # RFC 8251 both fail -> raises AssertionError
        ref_fail2 = ctx_cmp.tmp_dir / "fail_v01m.dec"
        ref_fail2.write_bytes(st_raw)
        _assert_raises(
            AssertionError,
            lambda: run_opus_compare_rfc8251(
                ctx_cmp, ref_fail, ref_fail2, mono_tst, stereo=True, rate=48000, min_q=0.0
            ),
            "run_opus_compare_rfc8251 must fail when both references fail",
        )

        # --- parse_*_or_fail wrappers must raise AssertionError (clean FAIL) on garbage ---
        _assert_raises(
            AssertionError,
            lambda: parse_wav_or_fail(ctx_cmp, b"GARBAGE_NOT_WAV"),
            "parse_wav_or_fail must raise AssertionError on garbage",
        )
        _assert_raises(
            AssertionError,
            lambda: parse_ogg_opus_or_fail(ctx_cmp, b"GARBAGE_NOT_OGG"),
            "parse_ogg_opus_or_fail must raise AssertionError on garbage",
        )
        _assert_raises(
            AssertionError,
            lambda: parse_ogg_opus_or_fail(ctx_cmp, b"", min_streams=1),
            "parse_ogg_opus_or_fail must raise AssertionError on empty bytes with min_streams=1",
        )
        _assert_raises(
            AssertionError,
            lambda: parse_save_range_or_fail(ctx_cmp, "NOT_A_VALID_RANGE_LINE\n"),
            "parse_save_range_or_fail must raise AssertionError on garbage",
        )
        _assert_raises(
            AssertionError,
            lambda: compare_save_range_or_fail(ctx_cmp, "GARBAGE", "GARBAGE"),
            "compare_save_range_or_fail must raise AssertionError on garbage",
        )
        _assert_raises(
            AssertionError,
            lambda: parse_opus_compare_or_fail(ctx_cmp, "stub error without PASS or FAIL"),
            "parse_opus_compare_or_fail must raise AssertionError on unrecognized text",
        )


# ======================================================================
# 3. Harness Mechanics (Registry, Timeout, Cleanup, JSON & JUnit XML)
# ======================================================================


def check_harness_mechanics() -> None:
    reg = TestRegistry()

    @reg.decorator("S-01", tier=1, features=("F01",), description="passing check")
    def _ok(ctx: TestContext) -> None:
        ctx.assert_eq(2 + 2, 4)

    @reg.decorator("S-02", tier=2, features=("F02",), description="timeout check")
    def _timeout(ctx: TestContext) -> None:
        ctx.run(["sleep", "5"], timeout=0.15)

    @reg.decorator("S-03", tier=3, features=("F15",), description="slow lean", slow_lean=True)
    def _lean(ctx: TestContext) -> None:
        ctx.assert_true(True)

    # Duplicate ID & invalid tier/feature must raise ValueError
    _assert_raises(
        ValueError,
        lambda: reg.register(TestCase("S-01", 1, ("F01",), "dup", lambda c: None)),
        "duplicate test_id must raise ValueError",
    )
    _assert_raises(
        ValueError,
        lambda: reg.register(TestCase("S-BAD-T", 9, ("F01",), "bad tier", lambda c: None)),
        "invalid tier must raise ValueError",
    )
    _assert_raises(
        ValueError,
        lambda: reg.register(TestCase("S-BAD-F", 1, ("F99",), "bad feat", lambda c: None)),
        "invalid feature must raise ValueError",
    )

    # Filtering including skip_slow_lean
    _assert([c.test_id for c in reg.filter(tiers=[1])] == ["S-01"], "tier filter failed")
    _assert([c.test_id for c in reg.filter(features=["F02"])] == ["S-02"], "feature filter failed")
    _assert([c.test_id for c in reg.filter(skip_slow_lean=True)] == ["S-01", "S-02"], "skip_slow_lean failed")

    # Execution, timeout enforcement, mktemp cleanup, JSON & JUnit XML reports
    with tempfile.TemporaryDirectory(prefix="opus_st_harness_") as td:
        td_path = Path(td)
        paths = RepoPaths.from_root(td_path)
        results = run_selected_tests(reg.filter(tiers=[1, 2]), paths, jobs=1, timeout=5.0, keep_tmp=False)
        _assert(len(results) == 2, "expected 2 harness results")
        _assert(results[0].status == "PASS", f"S-01 expected PASS, got {results[0].status}")
        _assert(results[1].status == "FAIL" and "timed out" in results[1].message.lower(), f"S-02 timeout failed: {results[1]}")
        _assert(results[1].tmp_dir is None, "keep_tmp=False must auto-clean failed tmp_dir")

        # Verify keep_tmp=True preserves tmp_dir on failure and we clean it up cleanly
        kept = run_selected_tests([reg.get("S-02")], paths, jobs=1, timeout=5.0, keep_tmp=True)
        _assert(kept[0].tmp_dir is not None and Path(kept[0].tmp_dir).is_dir(), "keep_tmp=True must preserve failed tmp_dir")
        shutil.rmtree(kept[0].tmp_dir, ignore_errors=True)

        # JSON & JUnit XML report emission
        j_path = td_path / "report.json"
        x_path = td_path / "report.xml"
        write_json_report(j_path, results, meta={"self_test": True})
        write_junit_xml(x_path, results)
        j_obj = json.loads(j_path.read_text("utf-8"))
        _assert(j_obj["summary"]["total"] == 2 and j_obj["summary"]["passed"] == 1 and j_obj["summary"]["failed"] == 1, "JSON schema mismatch")
        root = ET.fromstring(x_path.read_text("utf-8"))
        suite_el = root.find("testsuite")
        _assert(
            root.tag == "testsuites"
            and suite_el is not None
            and suite_el.attrib["tests"] == "2"
            and suite_el.attrib["failures"] == "1",
            "JUnit XML schema mismatch",
        )

        # Verify TestContext.run() defaults cwd to ctx.tmp_dir (never repo_root)
        ctx_cwd = TestContext(tmp_dir=td_path / "cwd_sandbox", paths=paths, timeout=5.0)
        ctx_cwd.tmp_dir.mkdir(parents=True, exist_ok=True)
        res_cwd = ctx_cwd.run([sys.executable, "-c", "import os; print(os.getcwd())"])
        _assert(
            res_cwd.returncode == 0
            and Path(res_cwd.stdout_text.strip()).resolve() == ctx_cwd.tmp_dir.resolve(),
            f"TestContext.run() must default cwd to tmp_dir ({ctx_cwd.tmp_dir}), got {res_cwd.stdout_text!r}",
        )

        # Verify non-finite timeouts raise ValueError in harness and exit 2 in run_e2e.py
        for bad_to in (float("nan"), float("inf"), float("-inf"), 0.0, -1.0):
            _assert_raises(
                ValueError,
                lambda b=bad_to: TestContext(tmp_dir=ctx_cwd.tmp_dir, paths=paths, timeout=b),
                f"TestContext must reject timeout={bad_to}",
            )
            _assert_raises(
                ValueError,
                lambda b=bad_to: ctx_cwd.run([sys.executable, "-c", "pass"], timeout=b),
                f"TestContext.run must reject timeout={bad_to}",
            )
            _assert_raises(
                ValueError,
                lambda b=bad_to: run_selected_tests([], paths, timeout=b),
                f"run_selected_tests must reject timeout={bad_to}",
            )
        for bad_arg in ("nan", "inf", "-inf"):
            p_bad = subprocess.run(
                [sys.executable, str(REPO_ROOT / "e2e" / "run_e2e.py"), f"--timeout={bad_arg}", "--list"],
                capture_output=True,
                text=True,
                check=False,
            )
            _assert(
                p_bad.returncode == 2,
                f"run_e2e --timeout={bad_arg} --list must return exit code 2, got {p_bad.returncode} (stderr={p_bad.stderr!r})",
            )


# ======================================================================
# 4. Negative / Mutation / Broken-Binary Checks
# ======================================================================


def check_negative_mutations() -> None:
    # 4a. Bit-flip in Ogg page -> parse_ogg_pages MUST raise ValueError
    sb = ogg.OggStreamBuilder(serial=0x4242)
    sb.add_packet(b"OpusHead" + b"\x00" * 11, granule=0, flush_after=True, eos=True)
    raw = bytearray(sb.to_bytes())
    raw[-1] ^= 0x01
    _assert_raises(
        ValueError,
        lambda: ogg.parse_ogg_pages(bytes(raw), strict_crc=True),
        "1-bit flip in Ogg page must fail strict CRC check",
    )

    # 4b. Swapped channels in 5.1 WAV -> channel-frequency isolation check MUST fail
    s51, freqs51 = pcm.gen_surround_5_1(48000, 4800)
    ch_lists = pcm.deinterleave(s51, 6)
    ch_lists[2], ch_lists[3] = ch_lists[3], ch_lists[2]  # swap FC (440 Hz) and LFE (80 Hz)
    swapped_wav = wav.parse_wav(wav.make_wav(pcm.interleave(ch_lists), 48000, 6, extensible=True))
    swapped_ch = pcm.deinterleave(swapped_wav.samples, 6)
    dom2, _ = pcm.dominant_frequency(swapped_ch[2], 48000, f_min=40.0, f_max=1000.0, step_hz=5.0)
    _assert(abs(dom2 - freqs51[2]) > 50.0, "swapped 5.1 channel 2 must be detected as frequency mismatch")

    # 4c. sorryAx & custom axiom -> assert_lean_axioms_clean MUST raise AssertionError
    _assert_raises(
        AssertionError,
        lambda: assert_lean_axioms_clean("'Thm.bad' depends on axioms: [propext, sorryAx]"),
        "sorryAx must be rejected",
    )
    _assert_raises(
        AssertionError,
        lambda: assert_lean_axioms_clean("'Thm.custom' depends on axioms: [propext, MyCustomAxiom]"),
        "custom axiom must be rejected",
    )

    # 4d. panic_bounds_check in objdump -> analyze_objdump_disasm detects count > 0
    bad_disasm = (
        "0000000000002000 <opus_rs::verified_fp::bad_loop>:\n"
        "    2000:\te8 00 00 00 00\tcallq  2005 <core::panicking::panic_bounds_check>\n"
    )
    bad_stats = analyze_objdump_disasm(bad_disasm, symbol_filter=r"verified_fp")
    _assert(bad_stats["panic_bounds_checks"] > 0, "panic_bounds_check must be detected")

    # 4e. Altered 1 frame final_range -> compare_save_range MUST raise AssertionError
    r1 = "960, 50, [[1, 49], MDCT, FB, S, 960, 1000]\n960, 50, [[1, 49], MDCT, FB, S, 960, 2000]\n"
    r2 = "960, 50, [[1, 49], MDCT, FB, S, 960, 1000]\n960, 50, [[1, 49], MDCT, FB, S, 960, 2001]\n"
    _assert_raises(AssertionError, lambda: compare_save_range(r1, r2), "altered final_range must fail")

    # 4f. Non-zero sample in silence tail -> check_silence_tail returns False
    dirty_tail = [0.0] * 300
    dirty_tail[-5] = 1.0 / 32768.0
    ok_dirty, _, _ = pcm.check_silence_tail(dirty_tail, 200, max_rms=0.0, max_peak=0.0)
    _assert(not ok_dirty, "non-zero sample in silence tail must make check_silence_tail return False")


def check_broken_and_fake_stub_binaries(cases: Sequence[TestCase]) -> None:
    """Verify selected real E2E tests genuinely FAIL against missing AND fake `exit 0` stub binaries."""
    _assert(len(cases) >= 2, f"Expected >= 2 test cases for broken-binary verification, got {len(cases)}")
    stub_bins = ("opusenc", "opusdec", "opusinfo", "opusrtp", "opus_rs_bench", "opus_rs_oracle", "opus_compare")

    with tempfile.TemporaryDirectory(prefix="opus_st_broken_") as td:
        td_path = Path(td)
        empty_bin_dir = td_path / "empty_bins"
        empty_bin_dir.mkdir()
        stub_bin_dir = td_path / "stub_bins"
        stub_bin_dir.mkdir()
        empty_vecs = td_path / "empty_vecs"
        empty_vecs.mkdir()

        for name in stub_bins:
            p = stub_bin_dir / name
            p.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            p.chmod(p.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)

        # (a) Missing binaries -> EVERY test MUST FAIL (never PASS!)
        missing_paths = RepoPaths.from_root(
            REPO_ROOT,
            rust_bin_dir=empty_bin_dir,
            c_ref_dir=empty_bin_dir,
            vectors_dir=empty_vecs,
        )
        res_missing = run_selected_tests(cases, missing_paths, jobs=1, timeout=15.0, keep_tmp=False)
        for r in res_missing:
            _assert(
                r.status == "FAIL",
                f"Test {r.test_id} MUST FAIL when binaries are missing, got status={r.status} ({r.message})",
            )

        # (b) Fake `exit 0` stub binaries -> EVERY test MUST STILL FAIL (never PASS!)
        stub_paths = RepoPaths.from_root(
            REPO_ROOT,
            rust_bin_dir=stub_bin_dir,
            c_ref_dir=stub_bin_dir,
            vectors_dir=empty_vecs,
        )
        res_stub = run_selected_tests(cases, stub_paths, jobs=1, timeout=15.0, keep_tmp=False)
        for r in res_stub:
            _assert(
                (not r.passed) and r.status in {"FAIL", "ERROR"},
                f"Test {r.test_id} MUST FAIL against fake `exit 0` stub binaries, got status={r.status} ({r.message})",
            )


# ======================================================================
# 5. Full Coverage Inventory Audit (All 10 Suites & F01..F28 Floors)
# ======================================================================


def check_coverage_inventory_and_suite_broken_bins() -> None:
    suites_dir = REPO_ROOT / "e2e" / "suites"
    missing_files = [f for f in EXPECTED_SUITE_FILES if not (suites_dir / f).is_file()]
    _assert(
        not missing_files,
        f"Missing expected suite module(s) under {suites_dir}: {missing_files}",
    )

    # Import e2e.suites (will fail loudly on any syntax/import/duplicate-ID error)
    importlib.import_module("e2e.suites")
    cases = REGISTRY.all()
    _assert(len(cases) >= 322, f"Expected >= 322 total E2E tests, found {len(cases)}")

    # Zero duplicate test IDs
    ids = [c.test_id for c in cases]
    _assert(len(ids) == len(set(ids)), "Duplicate test_id detected in REGISTRY")

    # Per-feature Tier 1 >= 5 AND Tier 2 >= 5 for every F01..F28
    t1_counts = {f: 0 for f in ALL_FEATURES}
    t2_counts = {f: 0 for f in ALL_FEATURES}
    t3_cases: list[TestCase] = []
    t4_cases: list[TestCase] = []
    for c in cases:
        if c.tier == 1:
            for f in c.features:
                t1_counts[f] += 1
        elif c.tier == 2:
            for f in c.features:
                t2_counts[f] += 1
        elif c.tier == 3:
            t3_cases.append(c)
        elif c.tier == 4:
            t4_cases.append(c)

    under_t1 = {f: n for f, n in t1_counts.items() if n < 5}
    under_t2 = {f: n for f, n in t2_counts.items() if n < 5}
    _assert(not under_t1, f"Features below Tier 1 floor (>=5): {under_t1}")
    _assert(not under_t2, f"Features below Tier 2 floor (>=5): {under_t2}")
    _assert(len(t3_cases) >= 28, f"Tier 3 count {len(t3_cases)} below floor 28 (34 expected)")
    _assert(len(t4_cases) >= 14, f"Tier 4 count {len(t4_cases)} below floor 14 (18 expected)")

    # Verify real representative tests from ALL 4 tiers fail against missing & fake `exit 0` binaries
    sample_cases: list[TestCase] = []
    # Pick 1 CLI-driven test from Tier 1 (F23), 1 from Tier 2 (F23 or F24), plus T3-01, T3-02, T4-02, T4-06
    t1_f23 = REGISTRY.filter(tiers=[1], features=["F23"])
    t2_f24 = REGISTRY.filter(tiers=[2], features=["F24"])
    _assert(bool(t1_f23), "No Tier 1 F23 test registered")
    _assert(bool(t2_f24), "No Tier 2 F24 test registered")
    sample_cases.append(t1_f23[0])
    sample_cases.append(t2_f24[0])
    for tid in ("T3-01", "T3-02", "T4-02", "T4-06"):
        _assert(tid in REGISTRY, f"Expected test {tid} in REGISTRY")
        sample_cases.append(REGISTRY.get(tid))
    check_broken_and_fake_stub_binaries(sample_cases)


def run_self_tests(verbose: bool = False) -> int:
    """Execute all E2E infrastructure self-tests. Returns 0 on 100% pass, 1 on failure."""
    checks: list[tuple[str, Callable[[], None]]] = [
        ("1. Generators & Parsers (RFC KATs across 8 modules)", check_generators_and_parsers),
        ("2. Audio & Option R1 Oracles (pcm.py & probes.py)", check_oracles),
        ("3. Harness Mechanics (Registry, Timeout, Cleanup, JSON/JUnit)", check_harness_mechanics),
        ("4. Negative Mutation Checks (CRC/5.1/sorryAx/objdump/range/silence)", check_negative_mutations),
        ("5. Coverage Inventory Audit & Broken/Fake-Stub Binary Checks (Tiers 1-4)", check_coverage_inventory_and_suite_broken_bins),
    ]

    passed = 0
    failed = 0
    for label, fn in checks:
        try:
            fn()
            passed += 1
            print(f"[PASS] {label}")
        except Exception as exc:
            failed += 1
            print(f"[FAIL] {label}: {exc}", file=sys.stderr)
            if verbose:
                traceback.print_exc(file=sys.stderr)

    print(f"\nSelf-test summary: {passed}/{len(checks)} passed, {failed} failed")
    return 0 if failed == 0 else 1


def main() -> int:
    verbose = "-v" in sys.argv or "--verbose" in sys.argv
    return run_self_tests(verbose=verbose)


if __name__ == "__main__":
    raise SystemExit(main())
