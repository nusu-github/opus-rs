//! Comprehensive unit and adversarial tests for Sub-Milestone M2a
//! (F06 Packet/TOC/Padding, F07 Repacketizer & Extensions ID 0..127,
//!  F10 `frame_size_select` overflow & Multistream `ChannelLayout`).
//!
//! Compiled as a `#![no_std]` + `alloc` test module via `rust/src/verified/mod.rs`.

use alloc::vec;
use alloc::vec::Vec;

use crate::extensions::{
    ExtensionError, OpusExtensionData, OpusExtensionIterator, opus_packet_extensions_count,
    opus_packet_extensions_count_ext, opus_packet_extensions_generate,
    opus_packet_extensions_parse, opus_packet_extensions_parse_ext,
};
use crate::opus_encoder::frame_size_select;
use crate::opus_multistream::{
    OpusMultistreamDecoderError, OpusMultistreamEncoderError, opus_multistream_decoder_create,
    opus_multistream_encoder_create,
};
use crate::packet::{
    Bandwidth, Mode, PacketError, opus_packet_get_bandwidth, opus_packet_get_mode,
    opus_packet_get_nb_channels, opus_packet_get_nb_frames, opus_packet_get_nb_samples,
    opus_packet_get_samples_per_frame, opus_packet_has_lbrr, opus_packet_parse,
    opus_packet_parse_impl,
};
use crate::repacketizer::{
    OpusRepacketizer, RepacketizerError, opus_multistream_packet_pad,
    opus_multistream_packet_unpad, opus_packet_pad, opus_packet_unpad,
};
use crate::verified;

struct XorShift64(u64);

impl XorShift64 {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn next_byte(&mut self) -> u8 {
        (self.next_u64() & 0xFF) as u8
    }

    fn next_range(&mut self, upper_exclusive: usize) -> usize {
        (self.next_u64() as usize) % upper_exclusive
    }
}

#[test]
fn f06_exhaustive_toc_all_256_bytes_and_sample_rates() {
    let rates: [u32; 6] = [8_000, 12_000, 16_000, 24_000, 48_000, 96_000];
    let exp_spf48: [usize; 32] = [
        480, 960, 1920, 2880, // SILK NB
        480, 960, 1920, 2880, // SILK MB
        480, 960, 1920, 2880, // SILK WB
        480, 960, // Hybrid SWB
        480, 960, // Hybrid FB
        120, 240, 480, 960, // CELT NB
        120, 240, 480, 960, // CELT WB
        120, 240, 480, 960, // CELT SWB
        120, 240, 480, 960, // CELT FB
    ];

    for toc in 0u8..=255 {
        let fields = verified::packet::decode_toc(toc);
        let cfg = (toc >> 3) as usize;
        assert_eq!(fields.config as usize, cfg);
        assert_eq!(fields.code, toc & 0x03);
        assert_eq!(fields.nb_channels, if toc & 0x04 != 0 { 2 } else { 1 });
        assert_eq!(fields.samples_per_frame_48k as usize, exp_spf48[cfg]);

        let expected_mode = if cfg < 12 {
            Mode::SILK
        } else if cfg < 16 {
            Mode::HYBRID
        } else {
            Mode::CELT
        };
        assert_eq!(opus_packet_get_mode(&[toc]), Ok(expected_mode));

        let expected_bw = match cfg {
            0..=3 | 16..=19 => Bandwidth::Narrow,
            4..=7 => Bandwidth::Medium,
            8..=11 | 20..=23 => Bandwidth::Wide,
            12..=13 | 24..=27 => Bandwidth::SuperWide,
            _ => Bandwidth::Full,
        };
        assert_eq!(opus_packet_get_bandwidth(&[toc]), Ok(expected_bw));
        assert_eq!(
            opus_packet_get_nb_channels(&[toc]),
            Ok(usize::from(fields.nb_channels))
        );

        for &fs in &rates {
            let expected_spf = (exp_spf48[cfg] * (fs as usize)) / 48_000;
            assert_eq!(
                opus_packet_get_samples_per_frame(&[toc], fs),
                Ok(expected_spf)
            );
        }
    }
}

#[test]
fn f06_codes_0_to_3_padding_lacing_and_rejections() {
    // Code 0: 0-byte DTX, 1275B max, 1276B rejected
    let p0_dtx = [0xFCu8];
    let parsed0 = opus_packet_parse(&p0_dtx, 1).unwrap();
    assert_eq!(parsed0.frame_count, 1);
    assert_eq!(parsed0.frame_sizes[0], 0);
    assert_eq!(parsed0.packet_offset, 1);

    let mut p0_max = vec![0xAAu8; 1276];
    p0_max[0] = 0xFC;
    assert_eq!(opus_packet_parse(&p0_max, 1276).unwrap().frame_sizes[0], 1275);
    let mut p0_too_big = vec![0xAAu8; 1277];
    p0_too_big[0] = 0xFC;
    assert_eq!(
        opus_packet_parse(&p0_too_big, 1277),
        Err(PacketError::InvalidPacket)
    );

    // Code 1: even valid, odd rejected, >1275 per frame rejected
    assert_eq!(
        opus_packet_parse(&[0xFD, 1, 2, 3, 4], 5).unwrap().frame_sizes[..2],
        [2, 2]
    );
    assert_eq!(
        opus_packet_parse(&[0xFD, 1, 2, 3], 4),
        Err(PacketError::InvalidPacket)
    );
    let mut p1_too_big = vec![0x11u8; 1 + 2 * 1276];
    p1_too_big[0] = 0xFD;
    assert_eq!(
        opus_packet_parse(&p1_too_big, p1_too_big.len()),
        Err(PacketError::InvalidPacket)
    );

    // Code 2: 1-byte (<252) and 2-byte (252..=1275)
    let mut p2_2b = vec![0x55u8; 1 + 2 + 1275 + 10];
    p2_2b[0] = 0xFE;
    p2_2b[1] = 255; // 4 * 255 + 255 = 1275
    p2_2b[2] = 255;
    let parsed2 = opus_packet_parse(&p2_2b, p2_2b.len()).unwrap();
    assert_eq!(parsed2.frame_count, 2);
    assert_eq!(parsed2.frame_sizes[..2], [1275, 10]);

    // Code 3 padding lacing: 0, 1, 254, 255=[0xff, 0x01], 508=[0xff, 0xff, 0x00]
    let pad_cases: [(&[u8], usize); 5] = [
        (&[0x00], 0),
        (&[0x01], 1),
        (&[0xFE], 254),
        (&[0xFF, 0x01], 255),
        (&[0xFF, 0xFF, 0x00], 508),
    ];
    for (hdr, expected_pad) in pad_cases {
        let mut pkt = Vec::new();
        pkt.push(0xFF); // CELT FB stereo Code 3
        pkt.push(0x41); // pad=1, CBR, M=1
        pkt.extend_from_slice(hdr);
        pkt.extend_from_slice(&[0x12, 0x34, 0x56]); // 3-byte frame
        pkt.resize(pkt.len() + expected_pad, 0x00);
        let parsed = opus_packet_parse(&pkt, pkt.len()).unwrap();
        assert_eq!(parsed.frame_count, 1);
        assert_eq!(parsed.frame_sizes[0], 3);
        assert_eq!(parsed.padding.len(), expected_pad);
        assert_eq!(parsed.packet_offset, pkt.len());
    }

    // Invalid counts and durations: M=0, M=49 @ 2.5ms, M=7 @ 20ms (140ms), truncated 0xFF chain
    assert_eq!(
        opus_packet_parse(&[0x83, 0x00], 2),
        Err(PacketError::InvalidPacket)
    );
    assert_eq!(
        opus_packet_parse(&[0x83, 49], 2),
        Err(PacketError::InvalidPacket)
    );
    assert_eq!(
        opus_packet_parse(&[0xFB, 0x07, 1, 2, 3, 4, 5, 6, 7], 9),
        Err(PacketError::InvalidPacket)
    );
    assert_eq!(
        opus_packet_parse(&[0xFB, 0x41, 0xFF, 0xFF, 0xFF], 5),
        Err(PacketError::InvalidPacket)
    );
    assert_eq!(opus_packet_parse(&[], 0), Err(PacketError::InvalidPacket));
    assert_eq!(opus_packet_parse(&[0x00], 2), Err(PacketError::BadArgument));
}

#[test]
fn f06_cve_2013_0899_16mb_padding_dos_rejected() {
    // Exact CVE-2013-0899 packet: 16,909,318 bytes with 0xFF padding lacing overflow trap.
    let total = 16_909_318usize;
    let mut pkt = vec![0xFFu8; total];
    pkt[0] = 0xFF;
    pkt[1] = 0x41; // pad=1, M=1
    pkt[total - 1] = 0x0B;
    assert_eq!(
        opus_packet_parse(&pkt, pkt.len()),
        Err(PacketError::InvalidPacket)
    );
}

#[test]
fn f06_10000_adversarial_random_packets_invariants() {
    let mut rng = XorShift64(0x9E37_79B9_7F4A_7C15);
    let mut buf = vec![0u8; 2048];
    let mut valid_count = 0usize;

    for _ in 0..10_000 {
        let len = rng.next_range(2049);
        for b in buf[..len].iter_mut() {
            *b = rng.next_byte();
        }
        let slice = &buf[..len];
        let self_delim = (rng.next_u64() & 1) != 0;

        if let Ok(parsed) = opus_packet_parse_impl(slice, len, self_delim) {
            valid_count += 1;
            assert!(parsed.frame_count >= 1 && parsed.frame_count <= 48);
            assert_eq!(parsed.toc, slice[0]);
            let spf48 = opus_packet_get_samples_per_frame(slice, 48_000).unwrap();
            let total_samples = parsed.frame_count * spf48;
            assert!(total_samples >= 120 && total_samples <= 5760);
            assert_eq!(total_samples % 120, 0);

            let mut sum = 0usize;
            for f in 0..parsed.frame_count {
                let sz = usize::from(parsed.frame_sizes[f]);
                assert!(sz <= 1275);
                assert_eq!(parsed.frames[f].len(), sz);
                sum += sz;
            }
            assert!(sum <= len);
            assert_eq!(
                parsed.payload_offset + sum + parsed.padding.len(),
                parsed.packet_offset
            );
            assert!(parsed.packet_offset <= len);
            if !self_delim {
                assert_eq!(parsed.packet_offset, len);
            }
            assert_eq!(
                opus_packet_get_nb_frames(slice, len).unwrap(),
                parsed.frame_count
            );
            assert_eq!(
                opus_packet_get_nb_samples(slice, len, 48_000).unwrap(),
                total_samples
            );
            let _ = opus_packet_has_lbrr(slice, len);
        }
    }
    assert!(valid_count > 100);
}

#[test]
fn f07_extensions_id_0_to_127_rte_noop_lacing_and_adversarial() {
    // ID 0 (0x01 pad), ID 3 short L=1, ID 1 incr==0 no-op (0x03, 0x00), ID 32 long, ID 2 RTE (0x04)
    let stream: [u8; 16] = [
        0x01, // ID 0, L=1 (1-byte pad)
        0x07, 0xAB, // ID 3, L=1 (short 1B = 0xAB)
        0x03, 0x00, // ID 1, L=1, incr=0 (NO-OP: must NOT reset repeat_start!)
        0x41, 0x02, 0x10, 0x20, // ID 32, L=1, len=2 ([0x10, 0x20])
        0x04, // ID 2, L=0 (repeat to remaining frames; last long uses L=0 override)
        0xCD, // frame 1: ID 3 payload = 0xCD
        0x30, 0x40, 0x50, // frame 1: ID 32 payload (rest of stream!)
        0x60, 0x70,
    ];
    let mut out = [OpusExtensionData::default(); 8];
    let parsed_n = opus_packet_extensions_parse(&stream, stream.len(), 2, &mut out).unwrap();
    assert_eq!(parsed_n, 4);
    assert_eq!((out[0].id, out[0].frame, out[0].data), (3, 0, &[0xAB][..]));
    assert_eq!(
        (out[1].id, out[1].frame, out[1].data),
        (32, 0, &[0x10, 0x20][..])
    );
    assert_eq!((out[2].id, out[2].frame, out[2].data), (3, 1, &[0xCD][..]));
    assert_eq!(
        (out[3].id, out[3].frame, out[3].data),
        (32, 1, &[0x30, 0x40, 0x50, 0x60, 0x70][..])
    );

    // Long extension 255-lacing round-trip across boundary sizes 0, 254, 255, 510
    for ext_len in [0usize, 1, 254, 255, 510] {
        let payload = vec![0x5Au8; ext_len];
        let exts = [
            OpusExtensionData {
                id: 32,
                frame: 0,
                data: &payload,
                len: ext_len as i32,
            },
            OpusExtensionData {
                id: 127,
                frame: 1,
                data: &[0xEE, 0xFF],
                len: 2,
            },
        ];
        let mut encoded = vec![0u8; ext_len + 64];
        let enc_cap = encoded.len();
        let written =
            opus_packet_extensions_generate(Some(&mut encoded), enc_cap, &exts, 2, false)
                .unwrap();
        let mut counts = [0i32; 2];
        assert_eq!(
            opus_packet_extensions_count_ext(&encoded, written, &mut counts, 2).unwrap(),
            2
        );
        assert_eq!(counts, [1, 1]);
        let mut decoded = [OpusExtensionData::default(); 2];
        assert_eq!(
            opus_packet_extensions_parse_ext(&encoded, written, 2, &mut decoded, &counts).unwrap(),
            2
        );
        assert_eq!(decoded[0].id, 32);
        assert_eq!(decoded[0].data, &payload[..]);
        assert_eq!(decoded[1].id, 127);
        assert_eq!(decoded[1].data, &[0xEE, 0xFF]);
    }

    // Malformed extensions: truncated 0xFF lacing, frame >= nb_frames
    let trunc_lacing = [0x41u8, 0xFF, 0xFF, 0xFF];
    let mut it = OpusExtensionIterator::new(&trunc_lacing, 2);
    assert_eq!(it.next_extension(), Err(ExtensionError::InvalidPacket));

    let bad_sep = [0x03u8, 0x05]; // +5 frames when nb_frames=2
    let mut it2 = OpusExtensionIterator::new(&bad_sep, 2);
    assert_eq!(it2.next_extension(), Err(ExtensionError::InvalidPacket));
    // Subsequent call stays invalid
    assert_eq!(it2.next_extension(), Err(ExtensionError::InvalidPacket));

    // 1,000 adversarial random extension streams never panic or overread
    let mut rng = XorShift64(0xD1B5_4A32_D192_ED03);
    let mut scratch = vec![0u8; 256];
    for _ in 0..1_000 {
        let len = rng.next_range(257);
        let nb_frames = 1 + rng.next_range(48);
        for b in scratch[..len].iter_mut() {
            *b = rng.next_byte();
        }
        let n = opus_packet_extensions_count(&scratch, len, nb_frames).unwrap();
        let mut per_frame = vec![0i32; nb_frames];
        let n2 =
            opus_packet_extensions_count_ext(&scratch, len, &mut per_frame, nb_frames).unwrap();
        assert_eq!(n, n2);
        let sum_pf: usize = per_frame.iter().map(|&c| c as usize).sum();
        assert_eq!(sum_pf, n);
    }
}

#[test]
fn f07_extensions_sticky_error_state_regressions() {
    // Reproducer A: Repeat-mode payload truncation must stay sticky on subsequent calls
    // (must NOT skip the corrupt repeated extension and yield bogus Ok(Some(...))).
    let rep_a = [0x41u8, 0x02, 0xAA, 0xBB, 0x06, 0x05, 0x05, 0xCC];
    let mut iter_a = OpusExtensionIterator::new(&rep_a, 2);
    let ext1 = iter_a.next_extension().unwrap().unwrap();
    assert_eq!((ext1.id, ext1.frame, ext1.data), (32, 0, &[0xAA, 0xBB][..]));
    let ext2 = iter_a.next_extension().unwrap().unwrap();
    assert_eq!((ext2.id, ext2.frame, ext2.data), (3, 0, &[][..]));
    assert_eq!(iter_a.next_extension(), Err(ExtensionError::InvalidPacket));
    assert_eq!(iter_a.next_extension(), Err(ExtensionError::InvalidPacket));
    assert_eq!(iter_a.next_extension(), Err(ExtensionError::InvalidPacket));

    // Reproducer B (`rte_48_frames_truncated`): 48-frame RTE truncated at final frame
    // must remain Err(InvalidPacket) rather than returning Ok(None).
    let mut rep_b = vec![0xBBu8; 3 + 46];
    rep_b[0] = 0x07; // ID=3, L=1 (1B short payload)
    rep_b[1] = 0xAA; // Frame 0 payload
    rep_b[2] = 0x04; // ID=2, L=0 (RTE across remaining 47 frames; only 46 bytes provided)
    let mut iter_b = OpusExtensionIterator::new(&rep_b, 48);
    for f in 0..47i32 {
        let ext = iter_b.next_extension().unwrap().unwrap();
        assert_eq!(ext.id, 3);
        assert_eq!(ext.frame, f);
    }
    assert_eq!(iter_b.next_extension(), Err(ExtensionError::InvalidPacket));
    assert_eq!(iter_b.next_extension(), Err(ExtensionError::InvalidPacket));

    // Reproducer C: Error before `set_frame_max(0)` must STILL return Err(InvalidPacket);
    // `reset()` clears sticky error state and restarts cleanly.
    let rep_c = [0x41u8, 0x05, 0xAA];
    let mut iter_c = OpusExtensionIterator::new(&rep_c, 2);
    assert_eq!(iter_c.next_extension(), Err(ExtensionError::InvalidPacket));
    iter_c.set_frame_max(0);
    assert_eq!(iter_c.next_extension(), Err(ExtensionError::InvalidPacket));
    iter_c.reset();
    // frame_max is still 0 after reset (matching C `opus_extension_iterator_reset`),
    // so with frame_max=0 it terminates cleanly at Ok(None), and after restoring frame_max=2
    // it cleanly parses from the beginning and fails with Err(InvalidPacket) again.
    assert_eq!(iter_c.next_extension(), Ok(None));
    iter_c.set_frame_max(2);
    iter_c.reset();
    assert_eq!(iter_c.next_extension(), Err(ExtensionError::InvalidPacket));
    assert_eq!(iter_c.next_extension(), Err(ExtensionError::InvalidPacket));
}

#[test]
fn f07_repacketizer_size_bijection_slicing_a136e7f_and_pad_unpad() {
    // Exhaustive encode_size_verified <-> parse_size_verified bijection across 0..=1275
    let mut buf = [0u8; 2];
    for sz in 0usize..=1275 {
        let n = verified::repacketizer::encode_size_verified(sz, &mut buf);
        assert_eq!(n, if sz < 252 { 1 } else { 2 });
        assert_eq!(
            verified::repacketizer::parse_size_verified(&buf[..n]),
            Some((n, sz))
        );
    }

    // Build a 3-frame packet carrying per-frame extensions (frames 0, 1, 2) and test a136e7f slicing
    let f0 = [0xFCu8, 0x10, 0x11]; // CELT FB stereo 20ms, 2B frame
    let f1 = [0xFCu8, 0x20, 0x21, 0x22]; // 3B frame
    let f2 = [0xFCu8, 0x30, 0x31, 0x32, 0x33]; // 4B frame
    let mut rp_build = OpusRepacketizer::new();
    rp_build.opus_repacketizer_cat(&f0, f0.len()).unwrap();
    rp_build.opus_repacketizer_cat(&f1, f1.len()).unwrap();
    rp_build.opus_repacketizer_cat(&f2, f2.len()).unwrap();

    let exts = [
        OpusExtensionData {
            id: 33,
            frame: 0,
            data: &[0xA0],
            len: 1,
        },
        OpusExtensionData {
            id: 34,
            frame: 1,
            data: &[0xB1, 0xB2],
            len: 2,
        },
        OpusExtensionData {
            id: 35,
            frame: 2,
            data: &[0xC3],
            len: 1,
        },
    ];
    let mut pkt3 = vec![0u8; 128];
    let pkt3_len = rp_build
        .opus_repacketizer_out_range_impl(0, 3, &mut pkt3, 128, false, false, &exts)
        .unwrap();

    // Feed multi-frame packet back into a fresh repacketizer and slice [1, 3)
    let mut rp_slice = OpusRepacketizer::new();
    rp_slice.opus_repacketizer_cat(&pkt3, pkt3_len).unwrap();
    // TOC mismatch must be rejected without mutating existing 3 frames
    assert_eq!(
        rp_slice.opus_repacketizer_cat(&[0x00, 0x99], 2),
        Err(RepacketizerError::InvalidPacket)
    );
    assert_eq!(rp_slice.opus_repacketizer_get_nb_frames(), 3);

    let mut sub = vec![0u8; 128];
    let sub_len = rp_slice
        .opus_repacketizer_out_range(1, 3, &mut sub, 128)
        .unwrap();
    let parsed_sub = opus_packet_parse(&sub, sub_len).unwrap();
    assert_eq!(parsed_sub.frame_count, 2);
    assert_eq!(parsed_sub.frames[0], &[0x20, 0x21, 0x22]);
    assert_eq!(parsed_sub.frames[1], &[0x30, 0x31, 0x32, 0x33]);

    let mut sliced_exts = [OpusExtensionData::default(); 4];
    let n_sliced = opus_packet_extensions_parse(
        parsed_sub.padding,
        parsed_sub.padding.len(),
        parsed_sub.frame_count,
        &mut sliced_exts,
    )
    .unwrap();
    assert_eq!(n_sliced, 2);
    assert_eq!((sliced_exts[0].id, sliced_exts[0].frame), (34, 0));
    assert_eq!((sliced_exts[1].id, sliced_exts[1].frame), (35, 1));

    // Unpad strips BOTH padding and extensions losslessly
    let unpad_len = opus_packet_unpad(&mut sub, sub_len).unwrap();
    let parsed_unpad = opus_packet_parse(&sub, unpad_len).unwrap();
    assert_eq!(parsed_unpad.frame_count, 2);
    assert!(parsed_unpad.padding.is_empty());
    assert_eq!(parsed_unpad.frames[0], &[0x20, 0x21, 0x22]);
    assert_eq!(parsed_unpad.frames[1], &[0x30, 0x31, 0x32, 0x33]);

    // Pad +1, +255, +600 and unpad round-trip on Code 0 (including +1B Code-0 edge case!)
    for delta in [1usize, 2, 255, 600] {
        let mut p = vec![0u8; f0.len() + delta];
        p[..f0.len()].copy_from_slice(&f0);
        opus_packet_pad(&mut p, f0.len(), f0.len() + delta).unwrap();
        let parsed_p = opus_packet_parse(&p, p.len()).unwrap();
        assert_eq!(parsed_p.frame_count, 1);
        assert_eq!(parsed_p.frames[0], &f0[1..]);
        let p_len = p.len();
        let back = opus_packet_unpad(&mut p, p_len).unwrap();
        assert_eq!(back, f0.len());
        assert_eq!(&p[..back], &f0[..]);
    }

    // Multistream 2-stream pad & unpad round-trip
    let s0_sd = [0xFCu8, 0x02, 0xAA, 0xBB]; // self-delimited Code 0, 2B frame
    let s1 = [0xFCu8, 0xCC, 0xDD, 0xEE]; // non-self-delimited Code 0, 3B frame
    let mut ms = vec![0u8; s0_sd.len() + s1.len() + 300];
    ms[..s0_sd.len()].copy_from_slice(&s0_sd);
    ms[s0_sd.len()..s0_sd.len() + s1.len()].copy_from_slice(&s1);
    let orig_ms_len = s0_sd.len() + s1.len();
    opus_multistream_packet_pad(&mut ms, orig_ms_len, orig_ms_len + 300, 2).unwrap();
    let unpadded_ms = opus_multistream_packet_unpad(&mut ms, orig_ms_len + 300, 2).unwrap();
    assert_eq!(unpadded_ms, orig_ms_len);
    assert_eq!(&ms[..unpadded_ms], &[0xFC, 0x02, 0xAA, 0xBB, 0xFC, 0xCC, 0xDD, 0xEE]);
}

#[test]
fn f10_frame_size_select_gh491_overflow_and_all_rates_durations() {
    use verified::layout::{
        OPUS_FRAMESIZE_2_5_MS, OPUS_FRAMESIZE_5_MS, OPUS_FRAMESIZE_10_MS, OPUS_FRAMESIZE_20_MS,
        OPUS_FRAMESIZE_40_MS, OPUS_FRAMESIZE_60_MS, OPUS_FRAMESIZE_80_MS, OPUS_FRAMESIZE_100_MS,
        OPUS_FRAMESIZE_120_MS, OPUS_FRAMESIZE_ARG,
    };

    // GH-491 / commit 677070e overflow witnesses
    assert_eq!(frame_size_select(1_073_741_864, OPUS_FRAMESIZE_ARG, 8_000), None);
    assert_eq!(frame_size_select(i32::MAX, OPUS_FRAMESIZE_ARG, 8_000), None);
    assert_eq!(frame_size_select(i32::MAX, OPUS_FRAMESIZE_ARG, 48_000), None);
    assert_eq!(frame_size_select(i32::MIN, OPUS_FRAMESIZE_ARG, 48_000), None);
    assert_eq!(frame_size_select(0, OPUS_FRAMESIZE_ARG, 0), None);
    assert_eq!(frame_size_select(960, OPUS_FRAMESIZE_ARG, -48_000), None);
    assert_eq!(frame_size_select(48_001, OPUS_FRAMESIZE_ARG, 48_000), None);

    let rates = [8_000i32, 12_000, 16_000, 24_000, 48_000, 96_000];
    let vd_table: [(i32, i32, i32); 9] = [
        (OPUS_FRAMESIZE_2_5_MS, 1, 400),
        (OPUS_FRAMESIZE_5_MS, 1, 200),
        (OPUS_FRAMESIZE_10_MS, 1, 100),
        (OPUS_FRAMESIZE_20_MS, 1, 50),
        (OPUS_FRAMESIZE_40_MS, 1, 25),
        (OPUS_FRAMESIZE_60_MS, 3, 50),
        (OPUS_FRAMESIZE_80_MS, 4, 50),
        (OPUS_FRAMESIZE_100_MS, 5, 50),
        (OPUS_FRAMESIZE_120_MS, 6, 50),
    ];

    for &fs in &rates {
        for &(vd, num, den) in &vd_table {
            let expected = (fs / den) * num;
            assert_eq!(frame_size_select(expected, OPUS_FRAMESIZE_ARG, fs), Some(expected));
            assert_eq!(frame_size_select(expected, vd, fs), Some(expected));
            assert_eq!(frame_size_select(expected - 1, vd, fs), None);
        }
    }
}

#[test]
fn f10_multistream_channel_layout_and_ambisonics_edge_cases() {
    // Half-mapped coupled stream: decoder ACCEPTS, encoder REJECTS
    let half_map = [0u8];
    assert!(opus_multistream_decoder_create(48_000, 1, 1, 1, &half_map).is_ok());
    assert!(matches!(
        opus_multistream_encoder_create(48_000, 1, 1, 1, &half_map, 2049),
        Err(OpusMultistreamEncoderError::BadArgument)
    ));

    // Silent channel 255 accepted by decoder
    let silent_map = [0u8, 255, 1];
    assert!(opus_multistream_decoder_create(48_000, 3, 1, 1, &silent_map).is_ok());

    // Invalid stream / coupled / channel / mapping bounds rejected by both
    assert!(matches!(
        opus_multistream_decoder_create(48_000, 1, 0, 0, &[0]),
        Err(OpusMultistreamDecoderError::BadArgument)
    ));
    assert!(matches!(
        opus_multistream_decoder_create(48_000, 2, 1, 2, &[0, 1]),
        Err(OpusMultistreamDecoderError::BadArgument)
    ));
    assert!(matches!(
        opus_multistream_decoder_create(48_000, 1, 200, 56, &[0]),
        Err(OpusMultistreamDecoderError::BadArgument)
    ));
    assert!(matches!(
        opus_multistream_decoder_create(48_000, 0, 1, 0, &[]),
        Err(OpusMultistreamDecoderError::BadArgument)
    ));
    assert!(matches!(
        opus_multistream_decoder_create(48_000, 2, 1, 1, &[0, 2]),
        Err(OpusMultistreamDecoderError::BadArgument)
    ));
    assert!(matches!(
        opus_multistream_encoder_create(48_000, 2, 1, 1, &[0, 2], 2049),
        Err(OpusMultistreamEncoderError::BadArgument)
    ));

    // Exhaustive Ambisonics validation across 0..=260
    for ch in 0usize..=260 {
        let res = verified::layout::validate_ambisonics_channels(ch);
        let mut expected = None;
        if (1..=227).contains(&ch) {
            for k in 1usize..=15 {
                if ch == k * k {
                    expected = Some((k * k, 0));
                } else if ch == k * k + 2 {
                    expected = Some((k * k + 1, 1));
                }
            }
        }
        assert_eq!(res, expected, "ambisonics mismatch at channels={ch}");
    }
}
