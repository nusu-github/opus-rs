//! Comprehensive RFC 3533 unit test suite covering F18-T1-01..06 and F18-T2-01..08.

use alloc::format;
use alloc::vec;
use alloc::vec::Vec;

use crate::{
    decode_lacing, decode_lacing_ex, encode_lacing, ogg_crc32, ogg_crc32_update, resync_step,
    scan_next_page, verified_lacing_roundtrip, verified_page_roundtrip, OggError, OggMuxTracker,
    OggPacket, OggPage, OggStreamState, OggSyncState, ResyncAction, SyncScan, FLAG_BOS,
    FLAG_CONTINUED, FLAG_EOS, MAX_BODY_SIZE, MAX_HEADER_SIZE, MAX_PAGE_SIZE, OGG_CAPTURE_PATTERN,
    OGG_CRC_POLY,
};

fn reference_crc32_bit_by_bit(data: &[u8]) -> u32 {
    let mut crc: u32 = 0;
    for &b in data {
        crc ^= (b as u32) << 24;
        for _ in 0..8 {
            if (crc & 0x8000_0000) != 0 {
                crc = (crc << 1) ^ OGG_CRC_POLY;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

fn make_valid_page(
    serial: u32,
    seq: u32,
    header_type: u8,
    granule: i64,
    payload: &[u8],
) -> OggPage {
    let segs = encode_lacing(payload.len());
    assert!(segs.len() <= 255);
    let mut page = OggPage {
        version: 0,
        header_type,
        granule_position: granule,
        bitstream_serial_number: serial,
        page_sequence_number: seq,
        checksum: 0,
        segment_table: segs,
        body: payload.to_vec(),
    };
    let wire = page.serialize().expect("serialize valid page");
    let (parsed, consumed) = OggPage::parse(&wire).expect("parse valid page");
    assert_eq!(consumed, wire.len());
    page.checksum = parsed.checksum;
    page
}

#[test]
fn test_constants_and_error_traits() {
    assert_eq!(OGG_CAPTURE_PATTERN, *b"OggS");
    assert_eq!(OGG_CRC_POLY, 0x04c1_1db7);
    assert_eq!(MAX_HEADER_SIZE, 282);
    assert_eq!(MAX_BODY_SIZE, 65025);
    assert_eq!(MAX_PAGE_SIZE, 65307);
    assert_eq!(FLAG_CONTINUED, 0x01);
    assert_eq!(FLAG_BOS, 0x02);
    assert_eq!(FLAG_EOS, 0x04);

    let err = OggError::CrcMismatch {
        expected: 0x1234_5678,
        actual: 0x89ab_cdef,
    };
    let msg = format!("{err}");
    assert!(msg.contains("12345678"));
    assert!(msg.contains("89abcdef"));

    // Verify core::error::Error implementation works in no_std + alloc.
    let err_ref: &dyn core::error::Error = &err;
    assert!(err_ref.source().is_none());
}

#[test]
fn test_f18_t1_06_crc32_kats_and_streaming() {
    assert_eq!(ogg_crc32(b""), 0x0000_0000);
    assert_eq!(ogg_crc32(b"123456789"), 0x89A1_897F);
    assert_eq!(ogg_crc32(b"123456789"), reference_crc32_bit_by_bit(b"123456789"));

    // 27-byte Ogg header pattern: b"OggS" || 1u8..24u8
    let mut hdr27 = Vec::with_capacity(27);
    hdr27.extend_from_slice(b"OggS");
    hdr27.extend(1u8..24u8);
    assert_eq!(hdr27.len(), 27);
    assert_eq!(ogg_crc32(&hdr27), reference_crc32_bit_by_bit(&hdr27));

    // Max-size 65307-byte page pattern
    let max_page: Vec<u8> = (0..MAX_PAGE_SIZE)
        .map(|i| ((i * 37 + 13) & 0xFF) as u8)
        .collect();
    let expected_max = reference_crc32_bit_by_bit(&max_page);
    assert_eq!(ogg_crc32(&max_page), expected_max);

    // Streaming homomorphism across arbitrary split points
    let split = 12345;
    let c1 = ogg_crc32_update(0, &max_page[..split]);
    let c2 = ogg_crc32_update(c1, &max_page[split..]);
    assert_eq!(c2, expected_max);
}

#[test]
fn test_f18_t1_02_lacing_boundaries_and_bijection() {
    let cases: &[(usize, &[u8])] = &[
        (0, &[0]),
        (1, &[1]),
        (254, &[254]),
        (255, &[255, 0]),
        (256, &[255, 1]),
        (510, &[255, 255, 0]),
    ];

    let mut concat = Vec::new();
    for &(len, expected) in cases {
        let enc = encode_lacing(len);
        assert_eq!(enc.as_slice(), expected);
        let (dec, unfin) = decode_lacing_ex(&enc).expect("decode_lacing_ex");
        assert_eq!(dec, vec![len]);
        assert!(!unfin);
        let (rt, rt_unfin) = verified_lacing_roundtrip(len).expect("verified_lacing_roundtrip");
        assert_eq!(rt, vec![len]);
        assert!(!rt_unfin);
        concat.extend_from_slice(&enc);
    }

    let decoded = decode_lacing(&concat).expect("decode_lacing failed");
    assert_eq!(decoded, vec![0, 1, 254, 255, 256, 510]);
    assert!(format!("{decoded:?}").contains("510"));

    // Large spanning boundaries: 65025 (255*255 -> 256 lacing bytes) and 70000
    for &big in &[65025usize, 70000usize] {
        let enc = encode_lacing(big);
        assert_eq!(enc.len(), big / 255 + 1);
        assert_eq!(*enc.last().unwrap(), (big % 255) as u8);
        let (dec, unfin) = decode_lacing_ex(&enc).expect("decode big lacing");
        assert_eq!(dec, vec![big]);
        assert!(!unfin);
    }

    // Empty segment table and unfinished trailing 255s
    assert_eq!(decode_lacing_ex(&[]).unwrap(), (vec![], false));
    assert_eq!(decode_lacing_ex(&[255, 255]).unwrap(), (vec![], true));
    assert_eq!(decode_lacing_ex(&[10, 255, 255]).unwrap(), (vec![10], true));
}

#[test]
fn test_page_parse_serialize_roundtrip_and_errors() {
    // Max-size page (65307 bytes: 255 segments of 255 bytes each -> 65025 body bytes)
    let max_body: Vec<u8> = (0..MAX_BODY_SIZE).map(|i| (i & 0xFF) as u8).collect();
    let max_page = OggPage {
        version: 0,
        header_type: FLAG_CONTINUED,
        granule_position: -1,
        bitstream_serial_number: u32::MAX,
        page_sequence_number: 42,
        checksum: 0,
        segment_table: vec![255u8; 255],
        body: max_body,
    };
    let wire = max_page.serialize().expect("serialize max page");
    assert_eq!(wire.len(), MAX_PAGE_SIZE);
    let (parsed, consumed) = verified_page_roundtrip(&max_page).expect("verified_page_roundtrip");
    assert_eq!(consumed, MAX_PAGE_SIZE);
    assert_eq!(parsed.total_size(), MAX_PAGE_SIZE);
    assert_eq!(parsed.body_len(), MAX_BODY_SIZE);
    assert_eq!(parsed.completed_packet_count(), 0);
    assert!(parsed.ends_with_unfinished_packet());
    assert!(parsed.is_continued());
    assert!(!parsed.is_bos());
    assert!(!parsed.is_eos());

    // Exact validation order on parse
    assert_eq!(OggPage::parse(&[]), Err(OggError::Truncated));
    assert_eq!(OggPage::parse(b"Ogg"), Err(OggError::Truncated));
    assert_eq!(OggPage::parse(b"NOPE"), Err(OggError::InvalidCapturePattern));
    // 15-byte truncated OggS header (F18-T2-08)
    assert_eq!(OggPage::parse(&wire[..15]), Err(OggError::Truncated));
    // Version != 0
    let mut bad_ver = wire.clone();
    bad_ver[4] = 1;
    assert_eq!(OggPage::parse(&bad_ver), Err(OggError::InvalidVersion(1)));
    // Truncated segment table
    assert_eq!(OggPage::parse(&wire[..30]), Err(OggError::Truncated));
    // Truncated body
    assert_eq!(
        OggPage::parse(&wire[..MAX_PAGE_SIZE - 1]),
        Err(OggError::Truncated)
    );
    // 1-bit CRC flip
    let mut bad_crc = wire.clone();
    bad_crc[MAX_PAGE_SIZE - 1] ^= 0x01;
    match OggPage::parse(&bad_crc) {
        Err(OggError::CrcMismatch { expected, actual }) => {
            assert_ne!(expected, actual);
            assert_eq!(actual, parsed.checksum);
        }
        other => panic!("expected CrcMismatch, got {other:?}"),
    }

    // Serialize validation errors
    let mut invalid = parsed.clone();
    invalid.version = 2;
    assert_eq!(invalid.serialize(), Err(OggError::InvalidVersion(2)));

    let mut too_many_segs = parsed.clone();
    too_many_segs.segment_table.push(0);
    assert_eq!(too_many_segs.serialize(), Err(OggError::PageTooLarge));

    let mut bad_lacing = parsed.clone();
    bad_lacing.body.pop();
    assert_eq!(bad_lacing.serialize(), Err(OggError::InvalidLacing));
}

#[test]
fn test_f18_t1_01_and_t2_01_05_08_sync_streaming_holes_bad_crc_and_embedded_page() {
    let p0 = make_valid_page(0x1122_3344, 0, FLAG_BOS, 0, b"OpusHead-payload");
    let p1 = make_valid_page(0x1122_3344, 1, FLAG_EOS, 960, b"audio-payload");
    let w0 = p0.serialize().unwrap();
    let w1 = p1.serialize().unwrap();

    // 1. Byte-by-byte streaming across split "OggS" capture patterns
    let mut stream_bytes = Vec::new();
    stream_bytes.extend_from_slice(&w0);
    stream_bytes.extend_from_slice(&w1);
    let mut sync = OggSyncState::new();
    let mut pages = Vec::new();
    let mut total_skipped = 0usize;
    for &b in &stream_bytes {
        sync.write(&[b]);
        while let (Some(p), sk) = sync.page_out_with_skipped() {
            total_skipped += sk;
            pages.push(p);
        }
    }
    assert_eq!(total_skipped, 0);
    assert_eq!(pages, vec![p0.clone(), p1.clone()]);
    assert_eq!(sync.buffered_len(), 0);

    // 2. Leading garbage hole + mid-stream garbage hole + 1-bit CRC flip with embedded valid OggS
    let mut corrupt_with_embedded = make_valid_page(0x9999_0001, 0, FLAG_BOS, 0, &w1)
        .serialize()
        .unwrap();
    // Corrupt the outer page's CRC byte so outer page fails CRC, while inner w1 inside body is valid!
    corrupt_with_embedded[22] ^= 0x80;

    let mut damaged = Vec::new();
    damaged.extend_from_slice(b"GARBAGE_PREFIX!"); // 15 bytes
    damaged.extend_from_slice(&w0);
    damaged.extend_from_slice(b"MID_HOLE"); // 8 bytes
    // Bad version page (27 bytes with version=1)
    let mut bad_v = w0.clone();
    bad_v[4] = 1;
    damaged.extend_from_slice(&bad_v);
    damaged.extend_from_slice(&corrupt_with_embedded);
    // Trailing 15-byte truncated OggS header
    damaged.extend_from_slice(&w0[..15]);

    sync.reset();
    sync.write(&damaged);

    let (got0, skip0) = sync.page_out_with_skipped();
    assert_eq!(got0, Some(p0.clone()));
    assert_eq!(skip0, 15);

    // Next call must skip MID_HOLE + bad_v + outer corrupt header and recover embedded w1!
    let (got1, skip1) = sync.page_out_with_skipped();
    assert_eq!(got1, Some(p1.clone()));
    assert!(skip1 >= 8 + bad_v.len() + 28);
    assert!(matches!(
        sync.last_sync_error(),
        Some(OggError::CrcMismatch { .. })
    ));

    // Remaining trailing 15-byte truncated header stays buffered in streaming mode
    let (got_none, skip_none) = sync.page_out_with_skipped();
    assert_eq!(got_none, None);
    assert_eq!(skip_none, 0);
    assert_eq!(sync.buffered_len(), 15);
    assert_eq!(sync.remaining(), &w0[..15]);

    // In EOF mode, trailing truncated 15-byte header is drained and reported as Truncated
    let (eof_none, eof_skip) = sync.page_out_with_skipped_eof();
    assert_eq!(eof_none, None);
    assert_eq!(eof_skip, 15);
    assert_eq!(sync.buffered_len(), 0);
    assert_eq!(sync.last_sync_error(), Some(&OggError::Truncated));

    // Direct resync_step / scan_next_page checks
    assert_eq!(resync_step(b"Ogg", 0), ResyncAction::NeedMore);
    assert_eq!(resync_step(b"Xgg", 0), ResyncAction::Advance { next_pos: 1 });
    assert!(matches!(
        scan_next_page(&w0, 0),
        SyncScan::Page {
            skipped: 0,
            next_pos,
            ..
        } if next_pos == w0.len()
    ));
}

#[test]
fn test_f18_t1_03_04_edge_serials_zero_byte_and_70000b_spanning_packets() {
    for &serial in &[0u32, u32::MAX] {
        let mut mux = OggStreamState::new(serial);
        assert_eq!(mux.serial_no(), serial);

        let pkt0 = OggPacket {
            data: b"BOS-header".to_vec(),
            bos: true,
            eos: false,
            granule_position: 0,
            packet_no: 0,
        };
        let pkt_zero = OggPacket {
            data: Vec::new(),
            bos: false,
            eos: false,
            granule_position: 480,
            packet_no: 1,
        };
        let pkt_exact_255 = OggPacket {
            data: vec![0xA5u8; 255],
            bos: false,
            eos: false,
            granule_position: 960,
            packet_no: 2,
        };
        let pkt_span: Vec<u8> = (0..70_000usize).map(|i| ((i * 13 + 7) & 0xFF) as u8).collect();
        let pkt_big = OggPacket {
            data: pkt_span.clone(),
            bos: false,
            eos: false,
            granule_position: 1920,
            packet_no: 3,
        };
        let pkt_exact_65025 = OggPacket {
            data: vec![0x5Au8; MAX_BODY_SIZE],
            bos: false,
            eos: true,
            granule_position: 2880,
            packet_no: 4,
        };

        let input_pkts = [pkt0, pkt_zero, pkt_exact_255, pkt_big, pkt_exact_65025];
        let mut pages = Vec::new();
        for p in &input_pkts {
            mux.packet_in(p).unwrap();
            while let Some(pg) = mux.page_out().unwrap() {
                pages.push(pg);
            }
        }
        while let Some(pg) = mux.flush().unwrap() {
            pages.push(pg);
        }

        // Verify spanning pages set granule == -1 when no packet completes and FLAG_CONTINUED on continuation
        let mut saw_continued = false;
        let mut saw_neg1_granule = false;
        for pg in &pages {
            assert_eq!(pg.bitstream_serial_number, serial);
            if pg.is_continued() {
                saw_continued = true;
            }
            if pg.completed_packet_count() == 0 {
                assert_eq!(pg.granule_position, -1);
                saw_neg1_granule = true;
            }
            // Every emitted page must round-trip cleanly through wire parse
            let wire = pg.serialize().unwrap();
            assert!(wire.len() <= MAX_PAGE_SIZE);
            let (reparsed, len) = OggPage::parse(&wire).unwrap();
            assert_eq!(len, wire.len());
            assert_eq!(&reparsed, pg);
        }
        assert!(saw_continued);
        assert!(saw_neg1_granule);
        assert!(mux.has_bos());
        assert!(mux.has_eos());

        // Submitting another packet after EOS must fail
        assert_eq!(
            mux.packet_in(&OggPacket {
                data: b"late".to_vec(),
                bos: false,
                eos: false,
                granule_position: 3840,
                packet_no: 5,
            }),
            Err(OggError::Discontinuity)
        );

        // Demux all pages via OggSyncState -> OggStreamState
        let mut wire_all = Vec::new();
        for pg in &pages {
            wire_all.extend_from_slice(&pg.serialize().unwrap());
        }
        let mut sync = OggSyncState::new();
        sync.write(&wire_all);
        let mut demux = OggStreamState::new(serial);
        let mut out_pkts = Vec::new();
        while let Some(pg) = sync.page_out().unwrap() {
            let diag = demux.page_in_with_diagnostics(&pg).unwrap();
            assert!(!diag.has_warnings(), "unexpected diagnostics: {diag:?}");
            while let Some(pkt) = demux.packet_out().unwrap() {
                out_pkts.push(pkt);
            }
        }
        assert_eq!(out_pkts.len(), input_pkts.len());
        for (idx, (got, want)) in out_pkts.iter().zip(input_pkts.iter()).enumerate() {
            assert_eq!(got.data, want.data, "packet {idx} data mismatch");
            assert_eq!(got.bos, idx == 0);
            assert_eq!(got.eos, idx + 1 == input_pkts.len());
            assert_eq!(got.packet_no, idx as i64);
        }
        assert_eq!(out_pkts.last().unwrap().granule_position, 2880);
    }
}

#[test]
fn test_f18_t2_02_03_04_06_stream_diagnostics_and_discontinuity() {
    let serial = 0xCAFE_BABE;
    let mut demux = OggStreamState::new(serial);

    // Wrong serial rejected before mutating state
    let wrong_serial = make_valid_page(0xDEAD_BEEF, 0, FLAG_BOS, 0, b"wrong");
    assert_eq!(demux.page_in(&wrong_serial), Err(OggError::SerialMismatch));

    // F18-T2-02: Missing BOS on first page
    let p_no_bos = make_valid_page(serial, 0, 0, 100, b"no-bos");
    let d0 = demux.page_in_with_diagnostics(&p_no_bos).unwrap();
    assert!(d0.missing_bos);
    assert!(!d0.duplicate_bos);
    assert_eq!(demux.packet_out().unwrap().unwrap().data, b"no-bos");

    // F18-T2-06: Sequence gap (expected 1, actual 5) -> Discontinuity once, then resume!
    let p_gap = make_valid_page(serial, 5, 0, 500, b"after-gap");
    let d1 = demux.page_in_with_diagnostics(&p_gap).unwrap();
    assert_eq!(d1.sequence_gap, Some((1, 5)));
    assert_eq!(demux.packet_out(), Err(OggError::Discontinuity));
    assert_eq!(demux.packet_out().unwrap().unwrap().data, b"after-gap");

    // F18-T2-04: Continuation page with 0 completed packets and granule != -1
    let mut p_cont_bad_gp = OggPage {
        version: 0,
        header_type: FLAG_CONTINUED,
        granule_position: 999,
        bitstream_serial_number: serial,
        page_sequence_number: 6,
        checksum: 0,
        segment_table: vec![255u8],
        body: vec![0x11u8; 255],
    };
    let wire_bad_gp = p_cont_bad_gp.serialize().unwrap();
    p_cont_bad_gp = OggPage::parse(&wire_bad_gp).unwrap().0;
    let d2 = demux.page_in_with_diagnostics(&p_cont_bad_gp).unwrap();
    assert!(d2.nonzero_granule_without_packet);
    assert!(d2.unexpected_continuation);

    // EOS page followed by F18-T2-03 page-after-EOS
    let p_eos = make_valid_page(serial, 7, FLAG_EOS, 1000, b"end");
    let d3 = demux.page_in_with_diagnostics(&p_eos).unwrap();
    assert!(!d3.page_after_eos);
    assert!(demux.has_eos());

    let p_after_eos = make_valid_page(serial, 8, 0, 1100, b"stray");
    let d4 = demux.page_in_with_diagnostics(&p_after_eos).unwrap();
    assert!(d4.page_after_eos);
    assert_eq!(demux.last_page_seq(), Some(8));
}

#[test]
fn test_f18_t1_05_and_t2_07_chained_multiplexed_and_muxing_violation() {
    let mut tracker = OggMuxTracker::new();

    // Valid multiplexed group: BOS(1), BOS(2), data(1), data(2), EOS(1), EOS(2)
    let bos1 = make_valid_page(1, 0, FLAG_BOS, 0, b"h1");
    let bos2 = make_valid_page(2, 0, FLAG_BOS, 0, b"h2");
    let data1 = make_valid_page(1, 1, 0, 480, b"d1");
    let data2 = make_valid_page(2, 1, 0, 480, b"d2");
    let eos1 = make_valid_page(1, 2, FLAG_EOS, 960, b"e1");
    let eos2 = make_valid_page(2, 2, FLAG_EOS, 960, b"e2");

    let o1 = tracker.observe_page(&bos1);
    assert!(o1.new_chain_link && !o1.muxing_violation && !o1.duplicate_serial_in_group);
    let o2 = tracker.observe_page(&bos2);
    assert!(!o2.new_chain_link && !o2.muxing_violation && !o2.duplicate_serial_in_group);
    assert_eq!(tracker.active_stream_count(), 2);

    assert!(!tracker.observe_page(&data1).muxing_violation);
    assert!(!tracker.observe_page(&data2).muxing_violation);
    assert!(!tracker.observe_page(&eos1).muxing_violation);
    assert_eq!(tracker.active_stream_count(), 1);
    assert!(!tracker.observe_page(&eos2).muxing_violation);
    assert!(!tracker.has_active_streams());

    // Valid chained link after all streams in previous group reached EOS
    let bos3 = make_valid_page(3, 0, FLAG_BOS, 0, b"h3");
    let o3 = tracker.observe_page(&bos3);
    assert!(o3.new_chain_link && !o3.muxing_violation);

    // F18-T2-07: Muxing violation — BOS(4) arrives after non-BOS page of active stream 3
    let data3 = make_valid_page(3, 1, 0, 480, b"d3");
    assert!(!tracker.observe_page(&data3).muxing_violation);

    let bos4_late = make_valid_page(4, 0, FLAG_BOS, 0, b"h4");
    let o4 = tracker.observe_page(&bos4_late);
    assert!(!o4.new_chain_link);
    assert!(o4.muxing_violation);
}
