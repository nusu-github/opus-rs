use std::io::Cursor;
use std::net::UdpSocket;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ogg_core::{OggStreamState, OggSyncState};
use ogg_opus::{OggOpusEncoder, OggOpusFile, OpusTags};

use crate::{
    extract_pcap_to_ogg_opus, extract_udp_from_frame, is_dynamic_payload_type,
    opus_packet_samples_48k, parse_pcap_global_header, parse_pcap_record_header, parse_rtp,
    parse_rtp_bounds, seq_diff, seq_is_newer, serialize_rtp, serialize_rtp_checked, ts_diff,
    verified_rtp_roundtrip, PcapExtractConfig, PcapLinkType, PcapReader, RtpError, RtpHeader,
    RtpReceiver, RtpSender, DLT_EN10MB, DLT_LINUX_SLL, DLT_NULL, MAX_PCAP_PACKET_LEN,
};

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempFileGuard(PathBuf);

impl TempFileGuard {
    fn new(suffix: &str) -> Self {
        let id = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("opus_rtp_test_{pid}_{id}_{suffix}"));
        Self(path)
    }

    fn path(&self) -> &PathBuf {
        &self.0
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Generates a real Ogg Opus byte stream encoding a 440 Hz stereo 48 kHz sine wave.
fn encode_real_ogg_opus(num_20ms_frames: usize) -> Vec<u8> {
    let sample_rate = 48_000u32;
    let channels = 2u8;
    let total_per_ch = num_20ms_frames * 960;
    let mut pcm = Vec::with_capacity(total_per_ch * 2);
    for i in 0..total_per_ch {
        let t = (i as f32) / (sample_rate as f32);
        let l = 0.35 * (2.0 * core::f32::consts::PI * 440.0 * t).sin();
        let r = 0.35 * (2.0 * core::f32::consts::PI * 660.0 * t).sin();
        pcm.push(l);
        pcm.push(r);
    }
    let tags = OpusTags::new("opus-rtp-test");
    let mut enc = OggOpusEncoder::new_writer(Vec::new(), &tags, sample_rate, channels, 0)
        .expect("OggOpusEncoder::new_writer");
    enc.write_float(&pcm, total_per_ch).expect("write_float");
    enc.drain().expect("drain")
}

/// Demuxes raw Opus audio packets (skipping OpusHead and OpusTags) from an Ogg Opus byte buffer.
fn demux_raw_opus_packets(ogg_bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut sync = OggSyncState::new();
    sync.write(ogg_bytes);
    let mut stream: Option<OggStreamState> = None;
    let mut pkt_idx = 0usize;
    let mut out = Vec::new();
    while let (Some(page), _) = sync.page_out_with_skipped_eof() {
        if page.is_bos() {
            let mut s = OggStreamState::new(page.bitstream_serial_number);
            s.page_in(&page).expect("page_in bos");
            stream = Some(s);
        } else if let Some(ref mut s) = stream {
            s.page_in(&page).expect("page_in");
        }
        if let Some(ref mut s) = stream {
            while let Some(pkt) = s.packet_out().expect("packet_out") {
                if pkt_idx >= 2 && !pkt.data.is_empty() {
                    out.push(pkt.data);
                }
                pkt_idx += 1;
            }
        }
    }
    out
}

/// Valid minimal 3-byte Opus silence/comfort packet (config=31, stereo=1, code=0 -> 20 ms = 960 samples).
fn minimal_20ms_opus_packet() -> Vec<u8> {
    vec![0xFC, 0xFF, 0xFE]
}

/// Valid minimal 2.5 ms CELT Opus packet (config=16, mono, code=0 -> 120 samples at 48 kHz).
fn minimal_2_5ms_opus_packet() -> Vec<u8> {
    vec![16 << 3, 0xFF, 0xFE]
}

fn build_pcap_bytes(big_endian: bool, nanosecond: bool, linktype: u32, records: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let magic: [u8; 4] = match (big_endian, nanosecond) {
        (false, false) => [0xD4, 0xC3, 0xB2, 0xA1],
        (true, false) => [0xA1, 0xB2, 0xC3, 0xD4],
        (false, true) => [0x4D, 0x3C, 0xB2, 0xA1],
        (true, true) => [0xA1, 0xB2, 0x3C, 0x4D],
    };
    out.extend_from_slice(&magic);
    let push_u16 = |buf: &mut Vec<u8>, v: u16| {
        if big_endian {
            buf.extend_from_slice(&v.to_be_bytes());
        } else {
            buf.extend_from_slice(&v.to_le_bytes());
        }
    };
    let push_u32 = |buf: &mut Vec<u8>, v: u32| {
        if big_endian {
            buf.extend_from_slice(&v.to_be_bytes());
        } else {
            buf.extend_from_slice(&v.to_le_bytes());
        }
    };
    push_u16(&mut out, 2);
    push_u16(&mut out, 4);
    push_u32(&mut out, 0);
    push_u32(&mut out, 0);
    push_u32(&mut out, 65535);
    push_u32(&mut out, linktype);

    for (idx, (orig_len, data)) in records.iter().enumerate() {
        push_u32(&mut out, 1_700_000_000 + idx as u32);
        push_u32(&mut out, 0);
        push_u32(&mut out, data.len() as u32);
        push_u32(&mut out, *orig_len);
        out.extend_from_slice(data);
    }
    out
}

fn wrap_udp(src_port: u16, dst_port: u16, payload: &[u8]) -> Vec<u8> {
    let len = (8 + payload.len()) as u16;
    let mut out = Vec::with_capacity(len as usize);
    out.extend_from_slice(&src_port.to_be_bytes());
    out.extend_from_slice(&dst_port.to_be_bytes());
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

fn wrap_ipv4_with_options(proto: u8, options: &[u8], flags_frag: u16, l4: &[u8]) -> Vec<u8> {
    assert_eq!(options.len() % 4, 0);
    let ihl = (5 + options.len() / 4) as u8;
    let total_len = (20 + options.len() + l4.len()) as u16;
    let mut out = Vec::with_capacity(total_len as usize);
    out.push((4u8 << 4) | ihl);
    out.push(0);
    out.extend_from_slice(&total_len.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&flags_frag.to_be_bytes());
    out.push(64);
    out.push(proto);
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&[127, 0, 0, 1]);
    out.extend_from_slice(&[127, 0, 0, 1]);
    out.extend_from_slice(options);
    out.extend_from_slice(l4);
    out
}

fn wrap_ipv4_udp(src_port: u16, dst_port: u16, payload: &[u8]) -> Vec<u8> {
    let udp = wrap_udp(src_port, dst_port, payload);
    wrap_ipv4_with_options(17, &[], 0, &udp)
}

fn wrap_ipv6(first_next_hdr: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(40 + body.len());
    out.extend_from_slice(&[0x60, 0x00, 0x00, 0x00]);
    out.extend_from_slice(&(body.len() as u16).to_be_bytes());
    out.push(first_next_hdr);
    out.push(64);
    out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
    out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
    out.extend_from_slice(body);
    out
}

fn wrap_ethernet(vlans: &[(u16, u16)], ethertype: u16, l3: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(14 + vlans.len() * 4 + l3.len());
    out.extend_from_slice(&[0x00, 0x11, 0x22, 0x33, 0x44, 0x55]);
    out.extend_from_slice(&[0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB]);
    for &(tpid, tci) in vlans {
        out.extend_from_slice(&tpid.to_be_bytes());
        out.extend_from_slice(&tci.to_be_bytes());
    }
    out.extend_from_slice(&ethertype.to_be_bytes());
    out.extend_from_slice(l3);
    out
}

fn wrap_dlt_null(af: u32, big_endian: bool, l3: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + l3.len());
    if big_endian {
        out.extend_from_slice(&af.to_be_bytes());
    } else {
        out.extend_from_slice(&af.to_le_bytes());
    }
    out.extend_from_slice(l3);
    out
}

fn wrap_linux_sll(vlans: &[(u16, u16)], proto: u16, l3: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + vlans.len() * 4 + l3.len());
    out.extend_from_slice(&[0u8; 14]);
    for &(tpid, tci) in vlans {
        out.extend_from_slice(&tpid.to_be_bytes());
        out.extend_from_slice(&tci.to_be_bytes());
    }
    out.extend_from_slice(&proto.to_be_bytes());
    out.extend_from_slice(l3);
    out
}

#[allow(clippy::too_many_arguments)]
fn build_rtp_with_csrc_ext_pad(
    pt: u8,
    seq: u16,
    ts: u32,
    ssrc: u32,
    csrcs: &[u32],
    ext_profile: Option<(u16, &[u32])>,
    payload: &[u8],
    pad_len: u8,
) -> Vec<u8> {
    let has_pad = pad_len > 0;
    let has_ext = ext_profile.is_some();
    let mut out = Vec::new();
    let b0 = (2u8 << 6)
        | (if has_pad { 0x20 } else { 0 })
        | (if has_ext { 0x10 } else { 0 })
        | ((csrcs.len() as u8) & 0x0F);
    out.push(b0);
    out.push(pt & 0x7F);
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(&ts.to_be_bytes());
    out.extend_from_slice(&ssrc.to_be_bytes());
    for &c in csrcs {
        out.extend_from_slice(&c.to_be_bytes());
    }
    if let Some((profile, words)) = ext_profile {
        out.extend_from_slice(&profile.to_be_bytes());
        out.extend_from_slice(&(words.len() as u16).to_be_bytes());
        for &w in words {
            out.extend_from_slice(&w.to_be_bytes());
        }
    }
    out.extend_from_slice(payload);
    if has_pad {
        out.resize(out.len() + usize::from(pad_len - 1), 0x00);
        out.push(pad_len);
    }
    out
}

fn assert_c_opusinfo_clean(ogg_bytes: &[u8]) {
    let opusinfo_path = PathBuf::from("/usr/bin/opusinfo");
    if !opusinfo_path.exists() {
        return;
    }
    let tmp = TempFileGuard::new("validate.opus");
    std::fs::write(tmp.path(), ogg_bytes).expect("write temp opus");
    let output = Command::new(&opusinfo_path)
        .arg(tmp.path())
        .output()
        .expect("run /usr/bin/opusinfo");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "opusinfo failed (code={:?})\nstdout:\n{stdout}\nstderr:\n{stderr}",
        output.status.code()
    );
    assert!(
        !stdout.contains("WARNING:") && !stderr.contains("WARNING:"),
        "opusinfo emitted WARNING:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        !stdout.contains("ERROR:") && !stderr.contains("ERROR:"),
        "opusinfo emitted ERROR:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
}

fn assert_c_opusdec_clean(ogg_bytes: &[u8]) {
    let opusdec_path = PathBuf::from("/usr/bin/opusdec");
    if !opusdec_path.exists() {
        return;
    }
    let tmp_in = TempFileGuard::new("dec_in.opus");
    let tmp_wav = TempFileGuard::new("dec_out.wav");
    std::fs::write(tmp_in.path(), ogg_bytes).expect("write temp opus");
    let output = Command::new(&opusdec_path)
        .arg("--quiet")
        .arg(tmp_in.path())
        .arg(tmp_wav.path())
        .output()
        .expect("run /usr/bin/opusdec");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "opusdec failed (code={:?}): {stderr}",
        output.status.code()
    );
    let wav = std::fs::read(tmp_wav.path()).expect("read decoded wav");
    assert!(wav.len() > 44 && &wav[0..4] == b"RIFF", "invalid WAV output from opusdec");
}

#[test]
fn rtp_roundtrip_minimal_and_csrcs() {
    for csrc_count in [0usize, 1, 3, 15] {
        let csrcs: Vec<u32> = (0..csrc_count)
            .map(|i| 0x1020_3040u32.wrapping_add(i as u32))
            .collect();
        for &(marker, pt, seq, ts, ssrc) in &[
            (false, 96u8, 0u16, 0u32, 1u32),
            (true, 111u8, u16::MAX, u32::MAX, 0xDEAD_BEEFu32),
            (false, 120u8, 42u16, 9600u32, 0x1234_5678u32),
            (true, 127u8, 32768u16, 0x8000_0000u32, 0xCAFE_BABEu32),
        ] {
            let hdr = RtpHeader {
                version: 2,
                padding: false,
                extension: false,
                marker,
                payload_type: pt,
                sequence_number: seq,
                timestamp: ts,
                ssrc,
                csrcs: csrcs.clone(),
            };
            for payload in [&[][..], &[0xFC, 0xFF, 0xFE][..], &[0xAB; 64][..]] {
                let wire = serialize_rtp_checked(&hdr, payload).expect("serialize_rtp_checked");
                assert_eq!(wire.len(), 12 + 4 * csrc_count + payload.len());
                let rt = verified_rtp_roundtrip(&hdr, payload).expect("verified_rtp_roundtrip");
                assert_eq!(rt.header, hdr);
                assert_eq!(rt.payload.as_slice(), payload);
                let parsed = parse_rtp(&wire).expect("parse_rtp");
                assert_eq!(parsed, rt);
            }
        }
    }
}

#[test]
fn rtp_serialize_infallible_clamping_and_checked_errors() {
    let bad_csrcs = RtpHeader {
        version: 2,
        padding: false,
        extension: false,
        marker: false,
        payload_type: 120,
        sequence_number: 1,
        timestamp: 960,
        ssrc: 0x0102_0304,
        csrcs: (0..20).collect(),
    };
    assert!(matches!(
        serialize_rtp_checked(&bad_csrcs, &[1, 2, 3]),
        Err(RtpError::TooManyCsrcs(20))
    ));
    let wire = serialize_rtp(&bad_csrcs, &[1, 2, 3]);
    assert_eq!(wire.len(), 12 + 15 * 4 + 3);
    let parsed = parse_rtp(&wire).expect("clamped wire parses");
    assert_eq!(parsed.header.csrcs.len(), 15);
    assert_eq!(parsed.payload, vec![1, 2, 3]);

    let mut bad_v = bad_csrcs.clone();
    bad_v.csrcs.clear();
    bad_v.version = 3;
    assert!(matches!(
        serialize_rtp_checked(&bad_v, &[]),
        Err(RtpError::InvalidVersion(3))
    ));

    let mut bad_pt = bad_v.clone();
    bad_pt.version = 2;
    bad_pt.payload_type = 128;
    assert!(matches!(
        serialize_rtp_checked(&bad_pt, &[]),
        Err(RtpError::InvalidPayloadType(128))
    ));

    let mut bad_p = bad_pt.clone();
    bad_p.payload_type = 120;
    bad_p.padding = true;
    assert!(matches!(
        serialize_rtp_checked(&bad_p, &[]),
        Err(RtpError::InvalidPadding)
    ));

    let mut bad_x = bad_p;
    bad_x.padding = false;
    bad_x.extension = true;
    assert!(matches!(
        serialize_rtp_checked(&bad_x, &[]),
        Err(RtpError::InvalidExtension)
    ));
}

#[test]
fn rtp_parse_strip_csrc_extension_padding() {
    let expected: Vec<u8> = (0..24u8).map(|i| 0x40u8.wrapping_add(i)).collect();
    let raw = build_rtp_with_csrc_ext_pad(
        120,
        777,
        9600,
        0x1122_3344,
        &[0xAAAA_0001, 0xBBBB_0002, 0xCCCC_0003],
        Some((0xBEDE, &[0x1111_2222, 0x3333_4444])),
        &expected,
        4,
    );
    let parsed = parse_rtp(&raw).expect("parse_rtp CC=3/X=1/P=1");
    assert_eq!(parsed.header.version, 2);
    assert!(parsed.header.padding);
    assert!(parsed.header.extension);
    assert_eq!(parsed.header.payload_type, 120);
    assert_eq!(parsed.header.sequence_number, 777);
    assert_eq!(parsed.header.timestamp, 9600);
    assert_eq!(parsed.header.ssrc, 0x1122_3344);
    assert_eq!(
        parsed.header.csrcs,
        vec![0xAAAA_0001, 0xBBBB_0002, 0xCCCC_0003]
    );
    assert_eq!(parsed.payload.as_slice(), expected.as_slice());

    // X=1 with ext_words == 0 is valid per RFC 3550 §5.3.1
    let zero_word_ext = build_rtp_with_csrc_ext_pad(
        111,
        1,
        0,
        9,
        &[],
        Some((0xBEDE, &[])),
        &[0xFC, 0xFF, 0xFE],
        0,
    );
    let parsed_z = parse_rtp(&zero_word_ext).expect("X=1 ext_words=0 valid");
    assert_eq!(parsed_z.payload, vec![0xFC, 0xFF, 0xFE]);

    // P=1 with pad_len == rem yields empty payload at RTP layer
    let all_pad = build_rtp_with_csrc_ext_pad(111, 2, 0, 9, &[], None, &[], 5);
    let parsed_p = parse_rtp(&all_pad).expect("pad_len == rem yields empty payload");
    assert!(parsed_p.payload.is_empty());
}

#[test]
fn rtp_invalid_versions_debug_contains_version() {
    for bad_v in [0u8, 1u8, 3u8] {
        let mut pkt = [0u8; 15];
        pkt[0] = bad_v << 6;
        pkt[1] = 120;
        pkt[12] = 0xFC;
        pkt[13] = 0xFF;
        pkt[14] = 0xFE;
        let err = parse_rtp(&pkt).expect_err("V != 2 must fail");
        assert!(matches!(err, RtpError::InvalidVersion(v) if v == bad_v));
        let dbg = format!("{err:?}").to_lowercase();
        assert!(dbg.contains("version"), "expected version in Debug: {dbg}");
    }
    let mut good = [0u8; 15];
    good[0] = 2u8 << 6;
    good[1] = 120;
    good[12] = 0xFC;
    good[13] = 0xFF;
    good[14] = 0xFE;
    assert!(parse_rtp(&good).is_ok());
}

#[test]
fn rtp_adversarial_truncation_and_overflow() {
    for len in 0..12 {
        let buf = vec![0x80u8; len];
        assert!(matches!(parse_rtp(&buf), Err(RtpError::Truncated)));
    }

    // CC=15 in 12B packet
    let mut cc15 = [0u8; 12];
    cc15[0] = (2u8 << 6) | 15;
    assert!(matches!(parse_rtp(&cc15), Err(RtpError::Truncated)));

    // X=1 with fewer than 4 bytes remaining
    let mut ext_short = [0u8; 14];
    ext_short[0] = (2u8 << 6) | 0x10;
    assert!(matches!(parse_rtp(&ext_short), Err(RtpError::InvalidExtension)));

    // X=1 with ext_words = u16::MAX (65535 -> 262140 bytes, overflow-free)
    let mut ext_max = [0u8; 20];
    ext_max[0] = (2u8 << 6) | 0x10;
    ext_max[14] = 0xFF;
    ext_max[15] = 0xFF;
    assert!(matches!(parse_rtp(&ext_max), Err(RtpError::InvalidExtension)));

    // P=1 with 0 bytes remaining
    let mut pad_empty = [0u8; 12];
    pad_empty[0] = (2u8 << 6) | 0x20;
    assert!(matches!(parse_rtp(&pad_empty), Err(RtpError::InvalidPadding)));

    // P=1 with pad_len == 0
    let mut pad_zero = [0u8; 16];
    pad_zero[0] = (2u8 << 6) | 0x20;
    pad_zero[15] = 0;
    assert!(matches!(parse_rtp(&pad_zero), Err(RtpError::InvalidPadding)));

    // P=1 with pad_len == 250 > rem
    let mut pad_over = [0u8; 16];
    pad_over[0] = (2u8 << 6) | 0x20;
    pad_over[15] = 250;
    assert!(matches!(parse_rtp(&pad_over), Err(RtpError::InvalidPadding)));

    // parse_rtp_bounds returns valid range
    let mut ok = [0u8; 15];
    ok[0] = 2u8 << 6;
    ok[1] = 111;
    let range = parse_rtp_bounds(&ok).expect("bounds ok");
    assert_eq!(range.payload_start, 12);
    assert_eq!(range.payload_end, 15);
}

#[test]
fn rtp_modular_seq_ts_and_dynamic_pt() {
    assert!(!seq_is_newer(100, 100));
    assert!(seq_is_newer(101, 100));
    assert!(!seq_is_newer(99, 101));
    assert!(seq_is_newer(0, 65535));
    assert!(seq_is_newer(1, 65534));
    assert!(!seq_is_newer(65535, 0));
    assert!(seq_is_newer(32767, 0));
    assert!(!seq_is_newer(32768, 0));
    assert_eq!(seq_diff(0, 65535), 1);
    assert_eq!(seq_diff(65535, 0), -1);

    assert_eq!(ts_diff(0x0000_01C0, 0xFFFF_FE00), 960);
    assert_eq!(ts_diff(0xFFFF_FE00, 0x0000_01C0), -960);

    assert!(!is_dynamic_payload_type(0));
    assert!(!is_dynamic_payload_type(95));
    assert!(is_dynamic_payload_type(96));
    assert!(is_dynamic_payload_type(120));
    assert!(is_dynamic_payload_type(127));
    assert!(!is_dynamic_payload_type(128));
}

#[test]
fn pcap_global_and_record_headers_and_anti_oom() {
    for &(be, ns) in &[(false, false), (true, false), (false, true), (true, true)] {
        let bytes = build_pcap_bytes(be, ns, DLT_EN10MB, &[]);
        let hdr = parse_pcap_global_header(&bytes).expect("valid global header");
        assert_eq!(hdr.big_endian, be);
        assert_eq!(hdr.nanosecond, ns);
        assert_eq!(hdr.link_type().expect("linktype"), PcapLinkType::Ethernet);
    }

    // Bad magic and truncated header
    assert!(matches!(
        parse_pcap_global_header(&[0xDE, 0xAD, 0xBE, 0xEF, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
        Err(RtpError::InvalidPcap)
    ));
    assert!(matches!(
        parse_pcap_global_header(&[0xD4, 0xC3, 0xB2, 0xA1, 0, 2, 0, 4, 0, 0]),
        Err(RtpError::InvalidPcap)
    ));
    assert!(matches!(
        parse_pcap_record_header(&[0u8; 15], false),
        Err(RtpError::Truncated)
    ));

    // Unrecognized linktype 999
    let bad_dlt = build_pcap_bytes(false, false, 999, &[]);
    let mut r = PcapReader::open(Cursor::new(bad_dlt)).expect("open succeeds");
    assert!(matches!(r.link_type(), Err(RtpError::InvalidPcap)));
    assert!(matches!(r.next_udp_payload(), Err(RtpError::InvalidPcap)));

    // Anti-OOM: incl_len > MAX_PCAP_PACKET_LEN rejected prior to allocation
    let mut oom_pcap = build_pcap_bytes(false, false, DLT_EN10MB, &[]);
    oom_pcap.extend_from_slice(&0u32.to_le_bytes());
    oom_pcap.extend_from_slice(&0u32.to_le_bytes());
    oom_pcap.extend_from_slice(&((MAX_PCAP_PACKET_LEN as u32) + 1).to_le_bytes());
    oom_pcap.extend_from_slice(&((MAX_PCAP_PACKET_LEN as u32) + 1).to_le_bytes());
    let mut r_oom = PcapReader::open(Cursor::new(oom_pcap)).expect("open ok");
    assert!(matches!(r_oom.next_udp_payload(), Err(RtpError::InvalidPcap)));

    // Truncated body claiming incl_len = MAX_PCAP_PACKET_LEN in tiny file stops cleanly
    let mut trunc_body = build_pcap_bytes(false, false, DLT_EN10MB, &[]);
    trunc_body.extend_from_slice(&0u32.to_le_bytes());
    trunc_body.extend_from_slice(&0u32.to_le_bytes());
    trunc_body.extend_from_slice(&(MAX_PCAP_PACKET_LEN as u32).to_le_bytes());
    trunc_body.extend_from_slice(&(MAX_PCAP_PACKET_LEN as u32).to_le_bytes());
    trunc_body.extend_from_slice(&[1, 2, 3, 4]);
    let mut r_tb = PcapReader::open(Cursor::new(trunc_body)).expect("open ok");
    assert_eq!(r_tb.next_udp_payload().expect("clean EOF"), None);
}

#[test]
fn frame_encapsulations_ipv4_ipv6_vlans_null_sll() {
    let payload = b"OPUS_TEST_PAYLOAD";

    // 1. Ethernet + IPv4 with 8 bytes IP options + 10 bytes Ethernet trailing padding
    let udp = wrap_udp(1234, 5004, payload);
    let ipv4_opt = wrap_ipv4_with_options(17, &[0x01; 8], 0, &udp);
    let mut eth_padded = wrap_ethernet(&[], 0x0800, &ipv4_opt);
    eth_padded.extend_from_slice(&[0xEE; 10]); // Ethernet trailing padding / FCS
    let s = extract_udp_from_frame(&eth_padded, PcapLinkType::Ethernet, false).expect("ipv4 opt");
    assert_eq!((s.src_port, s.dst_port), (1234, 5004));
    assert_eq!(&eth_padded[s.payload_start..s.payload_end], payload);

    // 2. Fragmented IPv4 skipped
    let ipv4_frag = wrap_ipv4_with_options(17, &[], 0x2000, &udp);
    let eth_frag = wrap_ethernet(&[], 0x0800, &ipv4_frag);
    assert_eq!(extract_udp_from_frame(&eth_frag, PcapLinkType::Ethernet, false), None);

    // 3. Stacked VLANs: Q-in-Q (0x88A8) + 802.1Q (0x8100) + legacy 0x9100
    let eth_vlan = wrap_ethernet(
        &[(0x88A8, 100), (0x8100, 42), (0x9100, 7)],
        0x0800,
        &wrap_ipv4_udp(4000, 5004, payload),
    );
    let sv = extract_udp_from_frame(&eth_vlan, PcapLinkType::Ethernet, false).expect("vlans");
    assert_eq!((sv.src_port, sv.dst_port), (4000, 5004));
    assert_eq!(&eth_vlan[sv.payload_start..sv.payload_end], payload);

    // 4. DLT_NULL IPv4 (AF=2) and IPv6 (AF=10/24/28/30) in both LE and BE
    let null_v4 = wrap_dlt_null(2, false, &wrap_ipv4_udp(2222, 5004, payload));
    let sn4 = extract_udp_from_frame(&null_v4, PcapLinkType::Null, false).expect("null v4");
    assert_eq!(&null_v4[sn4.payload_start..sn4.payload_end], payload);

    for &af6 in &[10u32, 24, 28, 30] {
        let ipv6_plain = wrap_ipv6(17, &udp);
        let null_v6 = wrap_dlt_null(af6, true, &ipv6_plain);
        let sn6 = extract_udp_from_frame(&null_v6, PcapLinkType::Null, true).expect("null v6");
        assert_eq!(&null_v6[sn6.payload_start..sn6.payload_end], payload);
    }

    // 5. DLT_LINUX_SLL with optional VLAN tag
    let sll = wrap_linux_sll(&[(0x8100, 12)], 0x0800, &wrap_ipv4_udp(3333, 5004, payload));
    let ss = extract_udp_from_frame(&sll, PcapLinkType::LinuxSll, false).expect("sll");
    assert_eq!((ss.src_port, ss.dst_port), (3333, 5004));
    assert_eq!(&sll[ss.payload_start..ss.payload_end], payload);

    // 6. IPv6 chained extension headers: Hop-by-Hop (0) -> DestOpts (60) -> Fragment non-frag (44) -> AH (51, RFC 4302) -> UDP (17)
    let mut v6_body = Vec::new();
    // Hop-by-Hop (0): next=60, len=0 -> 8 bytes
    v6_body.extend_from_slice(&[60, 0, 0, 0, 0, 0, 0, 0]);
    // DestOpts (60): next=44, len=1 -> 16 bytes
    v6_body.extend_from_slice(&[44, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    // Fragment (44): next=51, reserved=0, offset=0, M=0 -> 8 bytes
    v6_body.extend_from_slice(&[51, 0, 0, 0, 0, 0, 0, 1]);
    // AH (51): next=17, payload_len=1 -> (1 + 2) * 4 = 12 bytes
    v6_body.extend_from_slice(&[17, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    v6_body.extend_from_slice(&udp);
    let mut eth_v6 = wrap_ethernet(&[], 0x86DD, &wrap_ipv6(0, &v6_body));
    eth_v6.extend_from_slice(&[0xAA; 6]); // trailing padding trimmed by IPv6 payload_len
    let sv6 = extract_udp_from_frame(&eth_v6, PcapLinkType::Ethernet, false).expect("ipv6 chain");
    assert_eq!(&eth_v6[sv6.payload_start..sv6.payload_end], payload);

    // Fragmented IPv6 (M=1) skipped
    let mut v6_frag_body = Vec::new();
    v6_frag_body.extend_from_slice(&[17, 0, 0, 1, 0, 0, 0, 1]); // M=1
    v6_frag_body.extend_from_slice(&udp);
    let eth_v6_frag = wrap_ethernet(&[], 0x86DD, &wrap_ipv6(44, &v6_frag_body));
    assert_eq!(extract_udp_from_frame(&eth_v6_frag, PcapLinkType::Ethernet, false), None);
}

#[test]
fn udp_loopback_sender_receiver_and_filtering() {
    assert!(matches!(
        RtpSender::bind("127.0.0.1", 0, 111),
        Err(RtpError::Io(_))
    ));
    assert!(matches!(
        RtpSender::bind("127.0.0.1", 5004, 128),
        Err(RtpError::InvalidPayloadType(128))
    ));
    assert!(matches!(
        RtpReceiver::bind(0, Some(128)),
        Err(RtpError::InvalidPayloadType(128))
    ));

    let mut rx = RtpReceiver::bind(0, Some(111)).expect("bind receiver");
    rx.set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set_read_timeout");
    let rx_port = rx.local_addr().expect("local_addr").port();

    // Inject malformed non-RTP datagram and mismatched-PT RTP datagram first
    let noise_sock = UdpSocket::bind("127.0.0.1:0").expect("noise sock");
    noise_sock
        .send_to(b"NOT_RTP", ("127.0.0.1", rx_port))
        .expect("send noise");
    let wrong_pt_pkt = serialize_rtp(
        &RtpHeader {
            version: 2,
            padding: false,
            extension: false,
            marker: false,
            payload_type: 99,
            sequence_number: 1,
            timestamp: 0,
            ssrc: 0x1234,
            csrcs: Vec::new(),
        },
        &minimal_20ms_opus_packet(),
    );
    noise_sock
        .send_to(&wrong_pt_pkt, ("127.0.0.1", rx_port))
        .expect("send wrong pt");

    let mut tx = RtpSender::bind("127.0.0.1", rx_port, 111).expect("bind sender");
    tx.set_pacing(false);
    let ssrc = tx.ssrc();
    let seq0 = tx.sequence_number();
    let ts0 = tx.timestamp();

    let p0 = minimal_20ms_opus_packet();
    let p1 = minimal_2_5ms_opus_packet();
    let p2 = vec![0xFC, 0xAA, 0xBB, 0xCC];
    tx.send_opus_packet(&p0, 960).expect("send p0");
    tx.send_opus_packet(&p1, 120).expect("send p1");
    tx.send_opus_packet(&p2, 960).expect("send p2");

    let r0 = rx.recv_rtp().expect("recv 0");
    let r1 = rx.recv_rtp().expect("recv 1");
    let r2 = rx.recv_rtp().expect("recv 2");

    assert_eq!(r0.header.ssrc, ssrc);
    assert_eq!(r1.header.ssrc, ssrc);
    assert_eq!(r2.header.ssrc, ssrc);
    assert_eq!(r0.header.payload_type, 111);
    assert_eq!(r0.header.sequence_number, seq0);
    assert_eq!(r1.header.sequence_number, seq0.wrapping_add(1));
    assert_eq!(r2.header.sequence_number, seq0.wrapping_add(2));
    assert_eq!(r0.header.timestamp, ts0);
    assert_eq!(r1.header.timestamp, ts0.wrapping_add(960));
    assert_eq!(r2.header.timestamp, ts0.wrapping_add(960 + 120));
    assert_eq!(r0.payload, p0);
    assert_eq!(r1.payload, p1);
    assert_eq!(r2.payload, p2);
}

#[test]
fn udp_loopback_send_ogg_opus_multifile_and_reject_corrupt() {
    let ogg1 = encode_real_ogg_opus(5);
    let ogg2 = encode_real_ogg_opus(4);
    let expected1 = demux_raw_opus_packets(&ogg1);
    let expected2 = demux_raw_opus_packets(&ogg2);
    assert!(!expected1.is_empty() && !expected2.is_empty());

    let mut rx = RtpReceiver::bind(0, Some(120)).expect("bind rx");
    rx.set_read_timeout(Some(Duration::from_millis(150)))
        .expect("timeout");
    let port = rx.local_addr().expect("addr").port();

    let mut tx = RtpSender::bind("127.0.0.1", port, 120).expect("bind tx");
    tx.set_pacing(false);

    // Corrupt non-Ogg input must fail with 0 UDP datagrams sent
    assert!(tx.send_ogg_opus_reader(Cursor::new(b"NOT_AN_OGG_FILE")).is_err());
    assert!(rx.recv_rtp().is_err(), "zero UDP packets must be sent on invalid input");

    rx.set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    let n1 = tx
        .send_ogg_opus_reader(Cursor::new(&ogg1))
        .expect("send file 1");
    let n2 = tx
        .send_ogg_opus_reader(Cursor::new(&ogg2))
        .expect("send file 2");
    assert_eq!(n1, expected1.len());
    assert_eq!(n2, expected2.len());

    let mut all_expected = expected1;
    all_expected.extend(expected2);

    let mut prev_seq: Option<u16> = None;
    let mut prev_ts: Option<u32> = None;
    let mut prev_dur: Option<u32> = None;
    let mut session_ssrc: Option<u32> = None;

    for want in &all_expected {
        let pkt = rx.recv_rtp().expect("recv pkt");
        assert_eq!(pkt.header.version, 2);
        assert!(!pkt.header.padding);
        assert!(!pkt.header.extension);
        assert!(pkt.header.csrcs.is_empty());
        assert!(!pkt.header.marker);
        assert_eq!(pkt.header.payload_type, 120);
        assert_eq!(&pkt.payload, want);

        if let Some(s) = session_ssrc {
            assert_eq!(pkt.header.ssrc, s);
        } else {
            session_ssrc = Some(pkt.header.ssrc);
        }
        if let Some(ps) = prev_seq {
            assert_eq!(pkt.header.sequence_number, ps.wrapping_add(1));
        }
        if let (Some(pt), Some(pd)) = (prev_ts, prev_dur) {
            assert_eq!(pkt.header.timestamp, pt.wrapping_add(pd));
        }
        prev_seq = Some(pkt.header.sequence_number);
        prev_ts = Some(pkt.header.timestamp);
        prev_dur = Some(opus_packet_samples_48k(&pkt.payload).expect("valid opus"));
    }
}

#[test]
fn udp_loopback_realtime_pacing() {
    let mut rx = RtpReceiver::bind(0, Some(120)).expect("rx");
    rx.set_read_timeout(Some(Duration::from_secs(2))).expect("timeout");
    let port = rx.local_addr().expect("addr").port();

    let mut tx = RtpSender::bind("127.0.0.1", port, 120).expect("tx");
    assert!(tx.pacing());
    let pkt = minimal_20ms_opus_packet();

    let start = Instant::now();
    for _ in 0..3 {
        tx.send_opus_packet(&pkt, 960).expect("send paced");
    }
    let elapsed = start.elapsed();
    // 3 packets => 2 inter-packet intervals of 20 ms = 40 ms nominal
    assert!(
        elapsed >= Duration::from_millis(30),
        "paced 3x20ms completed too fast: {elapsed:?}"
    );
    for _ in 0..3 {
        let _ = rx.recv_rtp().expect("recv paced");
    }
}

#[test]
fn extract_pcap_real_opus_all_encaps_and_c_interop() {
    let ogg_src = encode_real_ogg_opus(25);
    let opus_pkts = demux_raw_opus_packets(&ogg_src);
    assert!(opus_pkts.len() >= 20);

    let encap_cases: &[(&str, bool, u32)] = &[
        ("eth_ipv4", false, DLT_EN10MB),
        ("eth_vlan_qinq", false, DLT_EN10MB),
        ("dlt_null_le", false, DLT_NULL),
        ("dlt_null_be", true, DLT_NULL),
        ("linux_sll", false, DLT_LINUX_SLL),
        ("ipv6_destopts_csrc_ext_pad", false, DLT_EN10MB),
    ];

    for &(name, big_endian, linktype) in encap_cases {
        let mut records = Vec::new();
        for (i, payload) in opus_pkts.iter().enumerate() {
            let rtp = if name == "ipv6_destopts_csrc_ext_pad" {
                build_rtp_with_csrc_ext_pad(
                    115,
                    100 + i as u16,
                    9600 + (i as u32) * 960,
                    0x5566_7788,
                    &[0x1111_1111, 0x2222_2222, 0x3333_3333],
                    Some((0xBEDE, &[0xAABB_CCDD, 0xEEFF_0011])),
                    payload,
                    4,
                )
            } else {
                build_rtp_with_csrc_ext_pad(
                    120,
                    100 + i as u16,
                    9600 + (i as u32) * 960,
                    0x1122_3344,
                    &[],
                    None,
                    payload,
                    0,
                )
            };
            let frame = match name {
                "eth_ipv4" => wrap_ethernet(&[], 0x0800, &wrap_ipv4_udp(4000, 5004, &rtp)),
                "eth_vlan_qinq" => wrap_ethernet(
                    &[(0x88A8, 100), (0x8100, 42)],
                    0x0800,
                    &wrap_ipv4_udp(4000, 5004, &rtp),
                ),
                "dlt_null_le" => wrap_dlt_null(2, false, &wrap_ipv4_udp(4000, 5004, &rtp)),
                "dlt_null_be" => wrap_dlt_null(2, true, &wrap_ipv4_udp(4000, 5004, &rtp)),
                "linux_sll" => wrap_linux_sll(&[], 0x0800, &wrap_ipv4_udp(4000, 5004, &rtp)),
                "ipv6_destopts_csrc_ext_pad" => {
                    let udp = wrap_udp(4000, 5004, &rtp);
                    let mut v6_body = vec![17, 0, 1, 4, 0, 0, 0, 0]; // DestOpts -> UDP
                    v6_body.extend_from_slice(&udp);
                    wrap_ethernet(&[(0x8100, 100)], 0x86DD, &wrap_ipv6(60, &v6_body))
                }
                _ => unreachable!(),
            };
            records.push((frame.len() as u32, frame));
        }

        let pcap_bytes = build_pcap_bytes(big_endian, false, linktype, &records);
        let mut ogg_out = Vec::new();
        let stats = extract_pcap_to_ogg_opus(
            Cursor::new(&pcap_bytes),
            &mut ogg_out,
            &PcapExtractConfig::default(),
        )
        .unwrap_or_else(|e| panic!("extract failed for {name}: {e}"));

        assert_eq!(stats.packets_written, opus_pkts.len(), "count for {name}");
        assert_eq!(stats.packets_dropped_ooo, 0);
        assert_eq!(stats.total_samples_48k, (opus_pkts.len() as u64) * 960);
        assert_eq!(stats.locked_port, Some(5004));

        // Verify payloads byte-for-byte
        let extracted_pkts = demux_raw_opus_packets(&ogg_out);
        assert_eq!(extracted_pkts, opus_pkts, "payload match for {name}");

        // Verify OggOpusFile decodes cleanly
        let mut of = OggOpusFile::open_reader(Cursor::new(&ogg_out))
            .unwrap_or_else(|e| panic!("OggOpusFile open failed for {name}: {e}"));
        let mut pcm = vec![0.0f32; 4096];
        let mut total_decoded = 0usize;
        let mut energy = 0.0f64;
        loop {
            let n = of.read_float(&mut pcm).expect("read_float");
            if n == 0 {
                break;
            }
            for &s in &pcm[..n * 2] {
                assert!(s.is_finite());
                energy += f64::from(s) * f64::from(s);
            }
            total_decoded += n;
        }
        assert!(total_decoded > 0 && energy > 1.0, "decoded audio check for {name}");

        // Validate with C /usr/bin/opusinfo and /usr/bin/opusdec
        assert_c_opusinfo_clean(&ogg_out);
        assert_c_opusdec_clean(&ogg_out);
    }
}

#[test]
fn extract_pcap_dual_stream_autolock_and_explicit_filter() {
    let p = minimal_20ms_opus_packet();
    let mut records = Vec::new();
    for i in 0..5u16 {
        let rtp_a = build_rtp_with_csrc_ext_pad(111, 10 + i, (i as u32) * 960, 0xAAAA_0001, &[], None, &p, 0);
        let f_a = wrap_ethernet(&[], 0x0800, &wrap_ipv4_udp(4000, 5000, &rtp_a));
        records.push((f_a.len() as u32, f_a));
    }
    for i in 0..7u16 {
        let rtp_b = build_rtp_with_csrc_ext_pad(120, 20 + i, (i as u32) * 960, 0xBBBB_0002, &[], None, &p, 0);
        let f_b = wrap_ethernet(&[], 0x0800, &wrap_ipv4_udp(4000, 6000, &rtp_b));
        records.push((f_b.len() as u32, f_b));
    }
    let pcap = build_pcap_bytes(false, false, DLT_EN10MB, &records);

    // (a) Auto-lock picks stream A (5 packets)
    let mut out_a = Vec::new();
    let stats_a = extract_pcap_to_ogg_opus(Cursor::new(&pcap), &mut out_a, &PcapExtractConfig::default())
        .expect("extract auto");
    assert_eq!(stats_a.packets_written, 5);
    assert_eq!(stats_a.locked_port, Some(5000));
    assert_eq!(stats_a.locked_payload_type, Some(111));
    assert_eq!(stats_a.locked_ssrc, Some(0xAAAA_0001));
    assert_c_opusinfo_clean(&out_a);

    // (b) Explicit filter picks stream B (7 packets, 16 kHz mono)
    let mut out_b = Vec::new();
    let cfg_b = PcapExtractConfig {
        port: Some(6000),
        payload_type: Some(120),
        sample_rate: 16_000,
        channels: 1,
        ..PcapExtractConfig::default()
    };
    let stats_b = extract_pcap_to_ogg_opus(Cursor::new(&pcap), &mut out_b, &cfg_b)
        .expect("extract explicit");
    assert_eq!(stats_b.packets_written, 7);
    assert_eq!(stats_b.locked_port, Some(6000));
    assert_eq!(stats_b.locked_payload_type, Some(120));
    assert_eq!(stats_b.locked_ssrc, Some(0xBBBB_0002));
    assert_c_opusinfo_clean(&out_b);
}

#[test]
fn extract_pcap_seq_wrap_ooo_noise_adversarial_short_and_long() {
    let p = minimal_20ms_opus_packet();

    // 1. 16-bit seq wraparound + 32-bit timestamp wraparound
    let mut wrap_records = Vec::new();
    for (i, &seq) in [65534u16, 65535, 0, 1, 2, 3].iter().enumerate() {
        let ts = 0xFFFF_F800u32.wrapping_add((i as u32) * 960);
        let rtp = build_rtp_with_csrc_ext_pad(120, seq, ts, 0x0102_0304, &[], None, &p, 0);
        let frame = wrap_ethernet(&[], 0x0800, &wrap_ipv4_udp(4000, 5004, &rtp));
        wrap_records.push((frame.len() as u32, frame));
    }
    let pcap_wrap = build_pcap_bytes(false, false, DLT_EN10MB, &wrap_records);
    let mut out_wrap = Vec::new();
    let st_wrap = extract_pcap_to_ogg_opus(Cursor::new(&pcap_wrap), &mut out_wrap, &PcapExtractConfig::default())
        .expect("wrap extract");
    assert_eq!(st_wrap.packets_written, 6);
    assert_eq!(st_wrap.total_samples_48k, 6 * 960);
    assert_c_opusinfo_clean(&out_wrap);

    // 2. OOO and duplicates: 100, 101, 99(drop), 101(drop), 102, 103 -> 4 written, 2 dropped
    let mut ooo_records = Vec::new();
    for &(seq, ts) in &[
        (100u16, 9600u32),
        (101, 10560),
        (99, 8640),
        (101, 10560),
        (102, 11520),
        (103, 12480),
    ] {
        let rtp = build_rtp_with_csrc_ext_pad(120, seq, ts, 0x0102_0304, &[], None, &p, 0);
        let frame = wrap_ethernet(&[], 0x0800, &wrap_ipv4_udp(4000, 5004, &rtp));
        ooo_records.push((frame.len() as u32, frame));
    }
    let pcap_ooo = build_pcap_bytes(false, false, DLT_EN10MB, &ooo_records);
    let mut out_ooo = Vec::new();
    let st_ooo = extract_pcap_to_ogg_opus(Cursor::new(&pcap_ooo), &mut out_ooo, &PcapExtractConfig::default())
        .expect("ooo extract");
    assert_eq!(st_ooo.packets_written, 4);
    assert_eq!(st_ooo.packets_dropped_ooo, 2);
    assert_c_opusinfo_clean(&out_ooo);

    // 3. Mixed noise + post-lock invalid Opus payload b"\x03\x00" + adversarial frames + incl_len < orig_len
    let mut adv_records: Vec<(u32, Vec<u8>)> = Vec::new();
    // ARP (0x0806)
    let arp = wrap_ethernet(&[], 0x0806, &[0u8; 28]);
    adv_records.push((arp.len() as u32, arp));
    // TCP (proto=6)
    let tcp = wrap_ethernet(&[], 0x0800, &wrap_ipv4_with_options(6, &[], 0, &[0u8; 20]));
    adv_records.push((tcp.len() as u32, tcp));
    // Static PT=0 RTP
    let static_pt = wrap_ethernet(
        &[],
        0x0800,
        &wrap_ipv4_udp(4000, 5004, &build_rtp_with_csrc_ext_pad(0, 1, 0, 99, &[], None, &p, 0)),
    );
    adv_records.push((static_pt.len() as u32, static_pt));
    // Invalid RTP versions V=0, 1, 3
    for v in [0u8, 1, 3] {
        let mut bad = vec![v << 6, 120, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0xFC, 0xFF, 0xFE];
        let f = wrap_ethernet(&[], 0x0800, &wrap_ipv4_udp(4000, 5004, &bad));
        bad.clear();
        adv_records.push((f.len() as u32, f));
    }
    // Valid packet 0 (locks stream: port=5004, pt=120, ssrc=0xABCD)
    let v0 = wrap_ethernet(
        &[],
        0x0800,
        &wrap_ipv4_udp(4000, 5004, &build_rtp_with_csrc_ext_pad(120, 10, 0, 0xABCD, &[], None, &p, 0)),
    );
    adv_records.push((v0.len() as u32, v0));
    // Post-lock invalid Opus payload b"\x03\x00" (code 3, M=0)
    let bad_opus = wrap_ethernet(
        &[],
        0x0800,
        &wrap_ipv4_udp(4000, 5004, &build_rtp_with_csrc_ext_pad(120, 11, 960, 0xABCD, &[], None, &[0x03, 0x00], 0)),
    );
    adv_records.push((bad_opus.len() as u32, bad_opus));
    // Adversarial truncated frames: 6B Eth, 12B IPv4, 4B UDP, 8B RTP, CC=15 in 12B, X=1 ext_words=500, P=1 pad=0/250
    adv_records.push((6, vec![0u8; 6]));
    adv_records.push((26, wrap_ethernet(&[], 0x0800, &[0x45; 12])));
    adv_records.push((38, wrap_ethernet(&[], 0x0800, &wrap_ipv4_with_options(17, &[], 0, &[0u8; 4]))));
    adv_records.push((50, wrap_ethernet(&[], 0x0800, &wrap_ipv4_udp(4000, 5004, &[0x80; 8]))));
    let mut ext500 = vec![0x90, 120, 0, 12, 0, 0, 0, 0, 0, 0, 0xAB, 0xCD, 0xBE, 0xDE, 0x01, 0xF4, 0, 0, 0, 0];
    let f_ext500 = wrap_ethernet(&[], 0x0800, &wrap_ipv4_udp(4000, 5004, &ext500));
    ext500.clear();
    adv_records.push((f_ext500.len() as u32, f_ext500));
    let pad250 = vec![0xA0, 120, 0, 13, 0, 0, 0, 0, 0, 0, 0xAB, 0xCD, 0xFC, 0xFF, 0xFE, 250];
    let f_pad250 = wrap_ethernet(&[], 0x0800, &wrap_ipv4_udp(4000, 5004, &pad250));
    adv_records.push((f_pad250.len() as u32, f_pad250));
    // Capture truncation incl_len = 60 < orig_len = 200
    let big_valid = wrap_ethernet(
        &[],
        0x0800,
        &wrap_ipv4_udp(4000, 5004, &build_rtp_with_csrc_ext_pad(120, 14, 1920, 0xABCD, &[], None, &[0xFC; 140], 0)),
    );
    adv_records.push((big_valid.len() as u32, big_valid[..60].to_vec()));
    // Valid packets 1..4
    for i in 1..5u16 {
        let vi = wrap_ethernet(
            &[],
            0x0800,
            &wrap_ipv4_udp(
                4000,
                5004,
                &build_rtp_with_csrc_ext_pad(120, 10 + i, (i as u32) * 960, 0xABCD, &[], None, &p, 0),
            ),
        );
        adv_records.push((vi.len() as u32, vi));
    }

    let pcap_adv = build_pcap_bytes(false, false, DLT_EN10MB, &adv_records);
    let mut out_adv = Vec::new();
    let st_adv = extract_pcap_to_ogg_opus(Cursor::new(&pcap_adv), &mut out_adv, &PcapExtractConfig::default())
        .expect("adversarial extract");
    assert_eq!(st_adv.packets_written, 5);
    assert_c_opusinfo_clean(&out_adv);

    // 4. Single 2.5 ms packet (120 samples): auto pre_skip clamps to 120 -> opusinfo clean!
    let p_short = minimal_2_5ms_opus_packet();
    let rtp_short = build_rtp_with_csrc_ext_pad(120, 1, 0, 0x1234, &[], None, &p_short, 0);
    let f_short = wrap_ethernet(&[], 0x0800, &wrap_ipv4_udp(4000, 5004, &rtp_short));
    let pcap_short = build_pcap_bytes(false, false, DLT_EN10MB, &[(f_short.len() as u32, f_short)]);
    let mut out_short = Vec::new();
    let st_short = extract_pcap_to_ogg_opus(Cursor::new(&pcap_short), &mut out_short, &PcapExtractConfig::default())
        .expect("short extract");
    assert_eq!(st_short.packets_written, 1);
    assert_eq!(st_short.total_samples_48k, 120);
    assert_c_opusinfo_clean(&out_short);

    // 5. Long stream of 300 tiny 20ms packets (6.0 seconds): page flush cap prevents 5s muxing delay warning!
    let mut long_records = Vec::with_capacity(300);
    for i in 0..300u16 {
        let rtp = build_rtp_with_csrc_ext_pad(120, i, (i as u32) * 960, 0x7777, &[], None, &p, 0);
        let f = wrap_ethernet(&[], 0x0800, &wrap_ipv4_udp(4000, 5004, &rtp));
        long_records.push((f.len() as u32, f));
    }
    let pcap_long = build_pcap_bytes(false, false, DLT_EN10MB, &long_records);
    let mut out_long = Vec::new();
    let st_long = extract_pcap_to_ogg_opus(Cursor::new(&pcap_long), &mut out_long, &PcapExtractConfig::default())
        .expect("long extract");
    assert_eq!(st_long.packets_written, 300);
    assert_eq!(st_long.total_samples_48k, 300 * 960);
    assert_c_opusinfo_clean(&out_long);
}
