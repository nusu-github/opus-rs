//! Comprehensive unit and adversarial tests for `crates/ogg-opus` (F19 + F20 Verified Core).

use crate::granule::*;
use crate::head::*;
use crate::picture::*;
use crate::seek::*;
use crate::tags::*;
use crate::{GainType, OggOpusEncoder, OggOpusError, OggOpusFile, OpeCtl};

fn make_png_rgb(width: u32, height: u32, corrupt_crc: bool) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    out.extend_from_slice(&13u32.to_be_bytes());
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(b"IHDR");
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit_depth
    ihdr.push(2); // color_type RGB
    ihdr.push(0); // compression
    ihdr.push(0); // filter
    ihdr.push(0); // interlace
    out.extend_from_slice(&ihdr);
    let mut crc = ieee_crc32(&ihdr);
    if corrupt_crc {
        crc ^= 1;
    }
    out.extend_from_slice(&crc.to_be_bytes());
    out
}

fn make_png_indexed(width: u32, height: u32, palette_colors: usize) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    out.extend_from_slice(&13u32.to_be_bytes());
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(b"IHDR");
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit_depth
    ihdr.push(3); // indexed
    ihdr.push(0);
    ihdr.push(0);
    ihdr.push(0);
    out.extend_from_slice(&ihdr);
    out.extend_from_slice(&ieee_crc32(&ihdr).to_be_bytes());

    let plte_len = (palette_colors * 3) as u32;
    out.extend_from_slice(&plte_len.to_be_bytes());
    let mut plte = Vec::new();
    plte.extend_from_slice(b"PLTE");
    plte.resize(4 + palette_colors * 3, 0x42);
    out.extend_from_slice(&plte);
    out.extend_from_slice(&ieee_crc32(&plte).to_be_bytes());
    out
}

fn make_jpeg_sof0(width: u16, height: u16) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0xFF, 0xD8]); // SOI
    // APP0 segment with extra 0xFF fill bytes before marker
    out.extend_from_slice(&[0xFF, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00]);
    // SOF0 segment: len=11 (2 + 6 + 3), precision=8, height, width, 3 components
    out.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x0B, 0x08]);
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&[0x03, 0x01, 0x11, 0x00]);
    out.extend_from_slice(&[0xFF, 0xD9]); // EOI
    out
}

fn make_gif(version: &[u8; 6], width: u16, height: u16, has_gct: bool) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(version);
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    let packed = if has_gct { 0x80 | 0x03 } else { 0x00 }; // 2^(3+1) = 16 colors
    out.push(packed);
    out.push(0); // bg
    out.push(0); // aspect
    out.push(0x3B); // trailer
    out
}

fn ieee_crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

// =========================================================================
// F19: OpusHead (Families 0, 1, 2, 3, 255 + RFC 7845/8486 edge cases)
// =========================================================================

#[test]
fn test_opus_head_family0_mono_and_stereo_roundtrip() {
    let mono = OpusHead {
        version: 1,
        channels: 1,
        pre_skip: 312,
        input_sample_rate: 48_000,
        output_gain: 0,
        mapping_family: 0,
        mapping: ChannelMapping::Family0,
    };
    let bytes = mono.serialize().expect("serialize mono");
    assert_eq!(bytes.len(), 19);
    assert_eq!(&bytes[0..8], b"OpusHead");
    assert_eq!(verified_head_roundtrip(&mono).expect("roundtrip"), mono);
    assert_eq!(mono.stream_count(), 1);
    assert_eq!(mono.coupled_count(), 0);
    assert!(!mono.has_low_preskip_warning());

    let stereo = OpusHead {
        version: 1,
        channels: 2,
        pre_skip: 80,
        input_sample_rate: 44_100,
        output_gain: -512, // -2 dB
        mapping_family: 0,
        mapping: ChannelMapping::Family0,
    };
    assert_eq!(verified_head_roundtrip(&stereo).expect("roundtrip"), stereo);
    assert_eq!(stereo.stream_count(), 1);
    assert_eq!(stereo.coupled_count(), 1);
    assert!(stereo.has_low_preskip_warning());
    assert!((stereo.output_gain_db() - (-2.0)).abs() < 1e-12);
    let lin = stereo.output_gain_linear();
    assert!((lin - 10.0_f64.powf(-2.0 / 20.0)).abs() < 1e-12);
}

#[test]
fn test_opus_head_family1_surround_and_silent_channels() {
    let surround_51 = OpusHead {
        version: 1,
        channels: 6,
        pre_skip: 312,
        input_sample_rate: 48_000,
        output_gain: 256,
        mapping_family: 1,
        mapping: ChannelMapping::Family1 {
            stream_count: 4,
            coupled_count: 2,
            mapping: vec![0, 4, 1, 2, 3, 5],
        },
    };
    let bytes = surround_51.serialize().expect("serialize 5.1");
    assert_eq!(bytes.len(), 21 + 6);
    assert_eq!(
        verified_head_roundtrip(&surround_51).expect("roundtrip 5.1"),
        surround_51
    );

    let with_silent = OpusHead {
        version: 1,
        channels: 4,
        pre_skip: 312,
        input_sample_rate: 48_000,
        output_gain: 0,
        mapping_family: 1,
        mapping: ChannelMapping::Family1 {
            stream_count: 1,
            coupled_count: 1,
            mapping: vec![0, 1, 255, 255],
        },
    };
    assert_eq!(
        verified_head_roundtrip(&with_silent).expect("roundtrip silent"),
        with_silent
    );
}

#[test]
fn test_opus_head_family2_ambisonics_all_valid_and_invalid_counts() {
    let mut valid_count = 0usize;
    for c in 0u8..=255u8 {
        let mut expected = false;
        for n in 0u16..15u16 {
            let sq = (1 + n) * (1 + n);
            if sq == u16::from(c) || sq + 2 == u16::from(c) {
                expected = true;
            }
        }
        assert_eq!(is_valid_ambisonics_channels(c), expected, "channel={c}");
        assert_eq!(OpusHead::is_valid_ambisonics_channels(c), expected);
        if expected {
            valid_count += 1;
        }
    }
    assert_eq!(valid_count, 30);

    // Valid FOA (4ch) and FOA + stereo (6ch)
    let foa = OpusHead {
        version: 1,
        channels: 4,
        pre_skip: 312,
        input_sample_rate: 48_000,
        output_gain: 0,
        mapping_family: 2,
        mapping: ChannelMapping::Family2 {
            stream_count: 4,
            coupled_count: 0,
            mapping: vec![0, 1, 2, 3],
        },
    };
    assert_eq!(verified_head_roundtrip(&foa).expect("foa"), foa);

    // Invalid Ambix C=5
    let mut bad = foa.serialize().expect("ser");
    bad[9] = 5;
    bad.push(0);
    assert!(matches!(OpusHead::parse(&bad), Err(OggOpusError::BadHeader)));
}

#[test]
fn test_opus_head_family3_demixing_matrix_roundtrip_and_truncation() {
    let matrix: Vec<i16> = vec![
        32767, -32768, 0, 16384, -16384, 1, -1, 12345, -12345, 42, -42, 1000, -1000, 2048, -2048,
        512,
    ];
    let fam3 = OpusHead {
        version: 1,
        channels: 4,
        pre_skip: 312,
        input_sample_rate: 48_000,
        output_gain: 0,
        mapping_family: 3,
        mapping: ChannelMapping::Family3 {
            stream_count: 2,
            coupled_count: 2,
            demixing_matrix: matrix.clone(),
        },
    };
    let bytes = fam3.serialize().expect("serialize fam3");
    assert_eq!(bytes.len(), 21 + 2 * 4 * 4);
    assert_eq!(verified_head_roundtrip(&fam3).expect("roundtrip fam3"), fam3);
    assert_eq!(fam3.demixing_matrix(), Some(matrix.as_slice()));

    // Truncate by 2 bytes -> BadHeader
    assert!(matches!(
        OpusHead::parse(&bytes[..bytes.len() - 2]),
        Err(OggOpusError::BadHeader)
    ));
}

#[test]
fn test_opus_head_family255_and_version_trailing_rules() {
    let fam255 = OpusHead {
        version: 1,
        channels: 10,
        pre_skip: 312,
        input_sample_rate: 48_000,
        output_gain: 0,
        mapping_family: 255,
        mapping: ChannelMapping::Family255 {
            stream_count: 10,
            coupled_count: 0,
            mapping: (0..10).collect(),
        },
    };
    assert_eq!(
        verified_head_roundtrip(&fam255).expect("roundtrip fam255"),
        fam255
    );

    // Version 0 and 1 reject trailing bytes
    for v in [0u8, 1u8] {
        let mut h = OpusHead {
            version: v,
            channels: 2,
            pre_skip: 312,
            input_sample_rate: 48_000,
            output_gain: 0,
            mapping_family: 0,
            mapping: ChannelMapping::Family0,
        };
        let mut raw = h.serialize().expect("ser");
        raw.push(0x00);
        assert!(matches!(OpusHead::parse(&raw), Err(OggOpusError::BadHeader)));
        h.version = 2;
        let mut raw_v2 = h.serialize().expect("ser v2");
        raw_v2.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF, 1, 2, 3, 4]);
        let parsed = OpusHead::parse(&raw_v2).expect("v2 ignores trailing");
        assert_eq!(parsed, h);
    }

    // Version 15 accepts trailing bytes; 16 and 255 rejected as BadVersion
    let mut v15 = OpusHead {
        version: 15,
        channels: 1,
        pre_skip: 120,
        input_sample_rate: 48_000,
        output_gain: 0,
        mapping_family: 0,
        mapping: ChannelMapping::Family0,
    }
    .serialize()
    .expect("ser v15");
    v15.extend_from_slice(&[9, 9, 9]);
    assert!(OpusHead::parse(&v15).is_ok());

    v15[8] = 16;
    assert!(matches!(
        OpusHead::parse(&v15),
        Err(OggOpusError::BadVersion(16))
    ));
    v15[8] = 255;
    assert!(matches!(
        OpusHead::parse(&v15),
        Err(OggOpusError::BadVersion(255))
    ));
}

#[test]
fn test_opus_head_error_precedence_and_malformed_cases() {
    assert!(matches!(OpusHead::parse(b""), Err(OggOpusError::NotFormat)));
    assert!(matches!(
        OpusHead::parse(b"OpusHea"),
        Err(OggOpusError::NotFormat)
    ));
    let mut bad_magic = [0u8; 19];
    bad_magic[0..8].copy_from_slice(b"OpusHed!");
    assert!(matches!(
        OpusHead::parse(&bad_magic),
        Err(OggOpusError::NotFormat)
    ));

    // 18 bytes with valid magic -> BadHeader (F19-T2-03 trunc18)
    let mut trunc18 = vec![0u8; 18];
    trunc18[0..8].copy_from_slice(b"OpusHead");
    assert!(matches!(
        OpusHead::parse(&trunc18),
        Err(OggOpusError::BadHeader)
    ));

    // channels == 0
    let mut base = OpusHead {
        version: 1,
        channels: 2,
        pre_skip: 312,
        input_sample_rate: 48_000,
        output_gain: 0,
        mapping_family: 0,
        mapping: ChannelMapping::Family0,
    }
    .serialize()
    .expect("ser");
    base[9] = 0;
    assert!(matches!(OpusHead::parse(&base), Err(OggOpusError::BadHeader)));

    // Family 0 C=3
    base[9] = 3;
    assert!(matches!(OpusHead::parse(&base), Err(OggOpusError::BadHeader)));

    // Unknown mapping family 4..=254
    base[9] = 2;
    base[18] = 4;
    assert!(matches!(
        OpusHead::parse(&base),
        Err(OggOpusError::InvalidMappingFamily(4))
    ));
    base[18] = 254;
    assert!(matches!(
        OpusHead::parse(&base),
        Err(OggOpusError::InvalidMappingFamily(254))
    ));

    // Family 1 invalid cases: C=9, N=0, M>N, N+M>255, map[i] >= N+M
    let mk_fam1 = |c: u8, n: u8, m: u8, map: &[u8]| -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(b"OpusHead");
        v.push(1);
        v.push(c);
        v.extend_from_slice(&312u16.to_le_bytes());
        v.extend_from_slice(&48000u32.to_le_bytes());
        v.extend_from_slice(&0i16.to_le_bytes());
        v.push(1);
        v.push(n);
        v.push(m);
        v.extend_from_slice(map);
        v
    };
    assert!(matches!(
        OpusHead::parse(&mk_fam1(9, 5, 4, &[0, 1, 2, 3, 4, 5, 6, 7, 8])),
        Err(OggOpusError::BadHeader)
    ));
    assert!(matches!(
        OpusHead::parse(&mk_fam1(2, 0, 0, &[0, 0])),
        Err(OggOpusError::BadHeader)
    ));
    assert!(matches!(
        OpusHead::parse(&mk_fam1(2, 1, 2, &[0, 1])),
        Err(OggOpusError::BadHeader)
    ));
    assert!(matches!(
        OpusHead::parse(&mk_fam1(2, 200, 100, &[0, 1])),
        Err(OggOpusError::BadHeader)
    ));
    assert!(matches!(
        OpusHead::parse(&mk_fam1(2, 1, 1, &[0, 2])),
        Err(OggOpusError::BadHeader)
    ));
}

#[test]
fn test_total_gain_linear_formula() {
    // 0 dB -> 1.0
    assert!((total_gain_linear(0, 0, 0) - 1.0).abs() < 1e-12);
    // -6 dB = -1536 Q7.8 -> ~0.5011872336
    let g = total_gain_linear(0, -1536, 0);
    assert!((g - 10.0_f64.powf(-6.0 / 20.0)).abs() < 1e-12);
    // Combined header + R128 + offset
    let g2 = total_gain_linear(256, -512, 256);
    assert!((g2 - 1.0).abs() < 1e-12);
}

// =========================================================================
// F19: OpusTags (Padding, Binary Suffix, Anti-OOM, UTF-8, R128, Diagnostics)
// =========================================================================

#[test]
fn test_opus_tags_roundtrip_padding_and_binary_suffix() {
    let mut tags = OpusTags::new("opus-rs-test");
    tags.add_comment("TITLE", "Test Track").expect("add title");
    tags.add_comment("Artist", "Tester").expect("add artist");
    tags.add_comment("r128_track_gain", "-1536")
        .expect("add gain");

    // 512 B zero padding
    let bytes = tags.serialize(512).expect("serialize 512");
    let parsed = OpusTags::parse(&bytes).expect("parse padded");
    assert_eq!(parsed, tags);
    let raw = parse_tags_raw(&bytes).expect("parse raw");
    assert_eq!(raw.padding_len, 512);
    assert_eq!(raw.binary_suffix, None);
    let rt = verified_tags_roundtrip(&raw, 512).expect("verified rt");
    assert_eq!(rt, raw);

    // Case-insensitive lookup
    assert_eq!(parsed.get_first_comment("title"), Some("Test Track"));
    assert_eq!(parsed.get_comments("ARTIST"), vec!["Tester"]);
    assert_eq!(parsed.r128_track_gain().expect("track"), Some(-1536));
    assert_eq!(parsed.r128_album_gain().expect("album"), None);

    // Legal RFC 7845 §5.2 binary suffix (trailing[0] & 1 == 1)
    let mut tags_bin = tags.clone();
    tags_bin.binary_suffix = Some(vec![0x01, 0xAA, 0xBB, 0xCC, 0xDD]);
    let bytes_bin = tags_bin.serialize(0).expect("serialize bin");
    let parsed_bin = OpusTags::parse(&bytes_bin).expect("parse bin");
    assert_eq!(parsed_bin, tags_bin);
    let diag = OpusTags::parse_with_diagnostics(&bytes_bin).expect("diag bin");
    assert!(diag.diagnostics.is_empty());

    // Invalid binary suffix (LSB == 0) rejected on serialize
    let mut bad_bin = tags.clone();
    bad_bin.binary_suffix = Some(vec![0x02, 0xAA]);
    assert!(matches!(bad_bin.serialize(0), Err(OggOpusError::BadArg)));
}

#[test]
fn test_opus_tags_anti_oom_u32_max_guards() {
    // vendor_len = 0xFFFFFFFF
    let mut v_oom = Vec::new();
    v_oom.extend_from_slice(b"OpusTags");
    v_oom.extend_from_slice(&u32::MAX.to_le_bytes());
    v_oom.extend_from_slice(b"abc");
    assert!(matches!(
        parse_tags_raw(&v_oom),
        Err(OggOpusError::BadHeader)
    ));

    // comment_count = 0xFFFFFFFF
    let mut c_oom = Vec::new();
    c_oom.extend_from_slice(b"OpusTags");
    c_oom.extend_from_slice(&3u32.to_le_bytes());
    c_oom.extend_from_slice(b"abc");
    c_oom.extend_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(
        parse_tags_raw(&c_oom),
        Err(OggOpusError::BadHeader)
    ));

    // comment_len = 999_999
    let mut cl_oom = Vec::new();
    cl_oom.extend_from_slice(b"OpusTags");
    cl_oom.extend_from_slice(&3u32.to_le_bytes());
    cl_oom.extend_from_slice(b"abc");
    cl_oom.extend_from_slice(&1u32.to_le_bytes());
    cl_oom.extend_from_slice(&999_999u32.to_le_bytes());
    cl_oom.extend_from_slice(b"TITLE=x");
    assert!(matches!(
        parse_tags_raw(&cl_oom),
        Err(OggOpusError::BadHeader)
    ));

    // Wrong magic & truncated < 16 B
    assert!(matches!(
        parse_tags_raw(b"OpusTag!00000000"),
        Err(OggOpusError::NotFormat)
    ));
    assert!(matches!(
        parse_tags_raw(b"OpusTags\x00\x00\x00\x00"),
        Err(OggOpusError::BadHeader)
    ));
}

#[test]
fn test_opus_tags_utf8_and_diagnostics() {
    assert!(is_valid_utf8(b""));
    assert!(is_valid_utf8("Hello 世界 🎵".as_bytes()));
    assert!(!is_valid_utf8(b"\xc0\xaf")); // overlong '/'
    assert!(!is_valid_utf8(b"\xed\xa0\x80")); // UTF-16 surrogate
    assert!(!is_valid_utf8(b"\xe2\x82")); // truncated 3-byte
    assert!(!is_valid_utf8(b"\x80")); // bare continuation
    assert!(!is_valid_utf8(b"\xf4\x90\x80\x80")); // > U+10FFFF

    // Build raw OpusTags packet with invalid UTF-8, missing '=', bad tag name, and non-zero padding
    let raw = RawOpusTags {
        vendor: b"v\xc0\xaf".to_vec(),
        comments: vec![
            b"TITLE=\xed\xa0\x80".to_vec(),
            b"NO_EQUALS_HERE".to_vec(),
            b"BAD\x01NAME=val".to_vec(),
            b"~TILDE=1".to_vec(),
        ],
        binary_suffix: None,
        padding_len: 0,
    };
    let mut bytes = serialize_tags_raw(&raw, 0).expect("ser raw");
    bytes.extend_from_slice(&[0x00, 0xFF]); // LSB==0 so treated as padding, non-zero byte at offset 1

    assert!(matches!(OpusTags::parse(&bytes), Err(OggOpusError::BadHeader)));
    let parsed = OpusTags::parse_with_diagnostics(&bytes).expect("diag parse");
    assert!(parsed
        .diagnostics
        .iter()
        .any(|d| matches!(d.kind, TagDiagnosticKind::InvalidVendorUtf8)));
    assert!(parsed.diagnostics.iter().any(|d| {
        matches!(d.kind, TagDiagnosticKind::InvalidCommentUtf8 { index: 0 })
            && d.message.to_lowercase().contains("utf-8")
    }));
    assert!(parsed
        .diagnostics
        .iter()
        .any(|d| matches!(d.kind, TagDiagnosticKind::MissingEquals { index: 1 })));
    assert!(parsed
        .diagnostics
        .iter()
        .any(|d| matches!(d.kind, TagDiagnosticKind::InvalidTagName { index: 2, .. })));
    assert!(parsed
        .diagnostics
        .iter()
        .any(|d| matches!(d.kind, TagDiagnosticKind::InvalidTagName { index: 3, .. })));
    assert!(parsed.diagnostics.iter().any(|d| matches!(
        d.kind,
        TagDiagnosticKind::NonZeroPadding {
            offset: 1,
            byte: 0xFF
        }
    )));
}

#[test]
fn test_r128_gain_strict_parsing_and_fallback() {
    assert_eq!(parse_r128_gain("0"), Some(0));
    assert_eq!(parse_r128_gain("-0"), Some(0));
    assert_eq!(parse_r128_gain("32767"), Some(32767));
    assert_eq!(parse_r128_gain("-32768"), Some(-32768));
    assert_eq!(parse_r128_gain("+256"), None);
    assert_eq!(parse_r128_gain("32768"), None);
    assert_eq!(parse_r128_gain("-32769"), None);
    assert_eq!(parse_r128_gain("999999999999999999999"), None);
    assert_eq!(parse_r128_gain("abc"), None);
    assert_eq!(parse_r128_gain("256 dB"), None);
    assert_eq!(parse_r128_gain(" 256"), None);
    assert_eq!(parse_r128_gain("-"), None);
    assert_eq!(parse_r128_gain(""), None);

    // Malformed only -> Ok(None)
    let mut t1 = OpusTags::new("v");
    t1.add_comment("R128_TRACK_GAIN", "+256").expect("add");
    t1.add_comment("R128_TRACK_GAIN", "99999").expect("add");
    t1.add_comment("R128_TRACK_GAIN", "abc").expect("add");
    assert_eq!(t1.r128_track_gain().expect("ok"), None);

    // Malformed followed by valid -> skips malformed and returns valid (-1536)
    t1.add_comment("r128_track_gain", "-1536").expect("add");
    assert_eq!(t1.r128_track_gain().expect("ok"), Some(-1536));

    // Same for album gain
    let mut t2 = OpusTags::new("v");
    t2.add_comment("R128_ALBUM_GAIN", "-40000").expect("add");
    t2.add_comment("R128_ALBUM_GAIN", "512").expect("add");
    assert_eq!(t2.r128_album_gain().expect("ok"), Some(512));
}

// =========================================================================
// F19: Picture (Base64, FLAC block, PNG/JPEG/GIF, Icon & Duplicate Checks)
// =========================================================================

#[test]
fn test_base64_and_picture_roundtrip_and_strict_rejections() {
    for sample in [
        b"".as_slice(),
        b"f",
        b"fo",
        b"foo",
        b"foob",
        b"fooba",
        b"foobar",
        &[0x00, 0xFF, 0x80, 0x7F, 0x55, 0xAA, 0x01],
    ] {
        let enc = encode_base64(sample);
        let dec = decode_base64(&enc).expect("decode valid");
        assert_eq!(dec, sample);
    }

    // RFC 4648 KATs
    assert_eq!(encode_base64(b"foobar"), b"Zm9vYmFy");
    assert_eq!(encode_base64(b"fooba"), b"Zm9vYmE=");
    assert_eq!(encode_base64(b"foob"), b"Zm9vYg==");

    // Strict Base64 rejections
    assert!(decode_base64(b"Zm9").is_err()); // length % 4 != 0
    assert!(decode_base64(b"Zm9v\n").is_err()); // whitespace
    assert!(decode_base64(b"Zm=vYmFy").is_err()); // mid-stream '='
    assert!(decode_base64(b"Zm9vYh==").is_err()); // non-canonical low 4 bits
    assert!(decode_base64(b"Zm9vYmF=").is_err()); // non-canonical low 2 bits

    let png = make_png_rgb(32, 32, false);
    let pic = OpusPictureTag {
        picture_type: 1,
        mime_type: "image/png".to_string(),
        description: "icon".to_string(),
        width: 32,
        height: 32,
        depth: 24,
        colors: 0,
        data: png,
    };
    let b64 = pic.to_base64().expect("to_base64");
    let decoded = OpusPictureTag::parse_base64(&b64).expect("parse_base64");
    assert_eq!(decoded, pic);
    assert!(validate_picture(&decoded).is_empty());

    // Verified raw picture round-trip
    let raw = RawPictureTag {
        picture_type: 3,
        mime_type: b"image/jpeg".to_vec(),
        description: "cover 🎵".as_bytes().to_vec(),
        width: 64,
        height: 48,
        depth: 24,
        colors: 0,
        data: make_jpeg_sof0(64, 48),
    };
    assert_eq!(verified_picture_roundtrip(&raw).expect("raw rt"), raw);

    // Picture type 21 rejected; BE u32::MAX mime_len rejected without OOM
    let mut bad_type = pic.to_bytes().expect("bytes");
    bad_type[0..4].copy_from_slice(&21u32.to_be_bytes());
    assert!(matches!(
        OpusPictureTag::parse_bytes(&bad_type),
        Err(OggOpusError::InvalidPicture)
    ));
    let mut oom_pic = vec![0u8; 32];
    oom_pic[4..8].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(matches!(
        parse_picture_raw(&oom_pic),
        Err(OggOpusError::InvalidPicture)
    ));
}

#[test]
fn test_image_header_detection_and_picture_validation_rules() {
    let png_ok = make_png_rgb(100, 50, false);
    let info_png = parse_image_info(&png_ok).expect("png ok");
    assert_eq!(info_png.format, ImageFormat::Png);
    assert_eq!((info_png.width, info_png.height, info_png.depth), (100, 50, 24));
    assert_eq!(parse_image_dimensions(&png_ok), Some((100, 50)));

    // Corrupt IHDR CRC rejected
    assert!(parse_png_info(&make_png_rgb(100, 50, true)).is_none());

    // Indexed PNG with PLTE
    let png_idx = make_png_indexed(16, 16, 12);
    let info_idx = parse_png_info(&png_idx).expect("png indexed");
    assert_eq!((info_idx.depth, info_idx.colors), (24, 12));

    // JPEG SOF0
    let jpg = make_jpeg_sof0(640, 480);
    let info_jpg = parse_image_info(&jpg).expect("jpeg");
    assert_eq!(info_jpg.format, ImageFormat::Jpeg);
    assert_eq!((info_jpg.width, info_jpg.height, info_jpg.depth), (640, 480, 24));

    // GIF89a & GIF87a
    let gif = make_gif(b"GIF89a", 320, 240, true);
    let info_gif = parse_image_info(&gif).expect("gif");
    assert_eq!(info_gif.format, ImageFormat::Gif);
    assert_eq!((info_gif.width, info_gif.height, info_gif.colors), (320, 240, 16));
    assert!(parse_gif_info(&make_gif(b"GIF87a", 10, 20, false)).is_some());

    // Dimension mismatch & invalid type-1 icon (non-32x32 + wrong MIME)
    let bad_icon = OpusPictureTag {
        picture_type: 1,
        mime_type: "image/jpeg".to_string(),
        description: String::new(),
        width: 99,
        height: 99,
        depth: 24,
        colors: 0,
        data: make_jpeg_sof0(64, 64),
    };
    let diags = validate_picture(&bad_icon);
    assert!(diags
        .iter()
        .any(|d| matches!(d, PictureDiagnostic::InvalidIconMime(_))));
    assert!(diags.iter().any(|d| matches!(
        d,
        PictureDiagnostic::DimensionMismatch {
            declared: (99, 99),
            actual: (64, 64)
        }
    )));
    assert!(diags.iter().any(|d| matches!(
        d,
        PictureDiagnostic::InvalidIconDimensions {
            width: 64,
            height: 64
        }
    )));

    // Duplicate type 1 and type 2 detection
    let icon_ok = OpusPictureTag {
        picture_type: 1,
        mime_type: "image/png".to_string(),
        description: String::new(),
        width: 32,
        height: 32,
        depth: 24,
        colors: 0,
        data: make_png_rgb(32, 32, false),
    };
    let other_icon = OpusPictureTag {
        picture_type: 2,
        ..icon_ok.clone()
    };
    let multi = validate_pictures(&[
        icon_ok.clone(),
        icon_ok,
        other_icon.clone(),
        other_icon,
    ]);
    assert!(multi
        .iter()
        .any(|d| matches!(d, PictureDiagnostic::DuplicateSingletonType(1))));
    assert!(multi
        .iter()
        .any(|d| matches!(d, PictureDiagnostic::DuplicateSingletonType(2))));
}

// =========================================================================
// F20 Verified Core: Granule Arithmetic, Gapless Windowing & Diagnostics
// =========================================================================

#[test]
fn test_granule_overflow_and_basic_duration() {
    assert_eq!(granule_diff(i64::MAX, i64::MIN), None);
    assert_eq!(granule_diff(i64::MIN, i64::MAX), None);
    assert_eq!(granule_diff(100, 40), Some(60));
    assert_eq!(granule_add(i64::MAX, 1), None);
    assert_eq!(granule_add(i64::MIN, -1), None);
    assert_eq!(granule_add(100, -40), Some(60));

    // F20-T1-01: 50,000-sample stream, pre_skip=312, 53*960=50880, eos_gp=50312
    assert_eq!(stream_pcm_duration(0, 50_312, 312).expect("dur"), 50_000);
    let pages = vec![960u64; 53];
    let (windows, summary) = plan_stream_windows(&pages, 312, 568);
    assert_eq!(windows.len(), 53);
    assert_eq!(summary.total_decoded, 50_880);
    assert_eq!(summary.total_skipped, 312);
    assert_eq!(summary.total_trimmed, 568);
    assert_eq!(summary.total_emitted, 50_000);
    assert_eq!(summary.remaining_pre_skip, 0);

    // Multi-page pre_skip spanning small 120-sample packets
    let (_ws2, sum2) = plan_stream_windows(&[120, 120, 120, 960], 312, 100);
    assert_eq!(sum2.total_emitted, 1320 - 312 - 100);
}

#[test]
fn test_granule_tracker_live_single_eos_negative_and_diagnostics() {
    // F20-T1-02: Live stream initial granule offset 48000, 10x960, pre_skip=312
    let mut live = GranuleTracker::new(312);
    assert!(live.check_header_diagnostics().is_none());
    for i in 1..=10i64 {
        let rep = live
            .observe_audio_page(48_000 + i * 960, 960, 1, 960, i == 10, false)
            .expect("live page");
        assert!(rep.diagnostics.is_empty());
    }
    assert_eq!(live.pcm_start(), Some(48_000));
    assert_eq!(live.summary().total_emitted, 9_288);
    assert_eq!(live.pcm_duration().expect("dur"), 9_288);

    // F20-T2-01: Legal RFC 7845 §4.5 single-page EOS short trim
    let mut short_eos = GranuleTracker::new(312);
    let rep = short_eos
        .observe_audio_page(600, 960, 1, 960, true, false)
        .expect("short eos");
    assert!(rep.diagnostics.is_empty());
    assert_eq!(short_eos.pcm_start(), Some(0));
    assert_eq!(rep.end_trim, 360);
    assert_eq!(rep.window.emit_len, 288);
    assert_eq!(short_eos.pcm_duration().expect("dur"), 288);

    // F20-T2-02: Negative duration (eos_gp=200 < pre_skip=312) — zero underflow!
    assert!(matches!(
        stream_pcm_duration(0, 200, 312),
        Err(OggOpusError::BadTimestamp)
    ));
    let mut neg = GranuleTracker::new(312);
    let rep_neg = neg
        .observe_audio_page(200, 960, 1, 960, true, false)
        .expect("neg eos");
    assert_eq!(rep_neg.window.emit_len, 0);
    assert!(rep_neg.diagnostics.iter().any(|d| {
        matches!(d, GranuleDiagnostic::NegativeDuration { .. })
            && d.severity() == DiagnosticSeverity::Error
    }));
    assert!(matches!(
        neg.pcm_duration(),
        Err(OggOpusError::BadTimestamp)
    ));

    // F20-T2-03(a): High muxing delay >= 240_000
    let mut mux = GranuleTracker::new(312);
    let rep_mux = mux
        .observe_audio_page(240_000, 240_000, 250, 960, true, false)
        .expect("mux");
    assert!(rep_mux.diagnostics.iter().any(|d| {
        matches!(
            d,
            GranuleDiagnostic::HighMuxingDelay {
                page_samples: 240_000
            }
        ) && d.message().to_lowercase().contains("muxing delay")
    }));

    // F20-T2-03(b1): End-trim > 1 packet (1500 > 960, <= 2880) -> Warning
    let mut trim_w = GranuleTracker::new(312);
    trim_w
        .observe_audio_page(2_880, 2_880, 3, 960, false, false)
        .expect("p1");
    let rep_tw = trim_w
        .observe_audio_page(4_260, 2_880, 3, 960, true, false)
        .expect("p2");
    assert_eq!(rep_tw.end_trim, 1_500);
    assert!(rep_tw.diagnostics.iter().any(|d| {
        matches!(
            d,
            GranuleDiagnostic::ExcessiveEndTrimPacket {
                trimmed: 1_500,
                last_packet_samples: 960
            }
        ) && d.severity() == DiagnosticSeverity::Warning
    }));

    // F20-T2-03(b2) & F20-T2-04: End-trim > 1 page (5000 > 2880) -> Error + GranuleRegression Warning
    let mut trim_e = GranuleTracker::new(312);
    trim_e
        .observe_audio_page(2_880, 2_880, 3, 960, false, false)
        .expect("p1");
    let rep_te = trim_e
        .observe_audio_page(760, 2_880, 3, 960, true, false)
        .expect("p2");
    assert!(rep_te.diagnostics.iter().any(|d| {
        matches!(d, GranuleDiagnostic::ExcessiveEndTrimPage { .. })
            && d.severity() == DiagnosticSeverity::Error
    }));
    assert!(rep_te.diagnostics.iter().any(|d| {
        matches!(d, GranuleDiagnostic::GranuleRegression { .. })
            && d.severity() == DiagnosticSeverity::Warning
    }));

    // T2-F25-04(b,c,d), interior -1, low pre_skip, 0-audio-packet EOS
    let low = GranuleTracker::new(80);
    assert_eq!(
        low.check_header_diagnostics(),
        Some(GranuleDiagnostic::LowPreSkip { pre_skip: 80 })
    );
    assert_eq!(low.pcm_duration().expect("0-audio EOS"), 0);

    let mut diag_t = GranuleTracker::new(120);
    // Interior -1 on 0-packet page -> 0 diagnostics
    let rep_cont = diag_t
        .observe_audio_page(-1, 0, 0, 0, false, false)
        .expect("cont");
    assert!(rep_cont.diagnostics.is_empty());
    // Non-(-1) on 0-packet page -> warning
    let rep_bad0 = diag_t
        .observe_audio_page(960, 0, 0, 0, false, false)
        .expect("bad0");
    assert!(rep_bad0
        .diagnostics
        .iter()
        .any(|d| matches!(d, GranuleDiagnostic::NonNegativeGranuleWithNoPackets { page_gp: 960 })));
    // Non-EOS negative start
    let rep_neg_start = diag_t
        .observe_audio_page(500, 1_920, 2, 960, false, false)
        .expect("neg start");
    assert!(rep_neg_start
        .diagnostics
        .iter()
        .any(|d| matches!(d, GranuleDiagnostic::NegativeStartGranule { .. })));
    // Jump ahead without seq gap vs with seq gap
    let rep_jump = diag_t
        .observe_audio_page(9_600, 960, 1, 960, false, false)
        .expect("jump");
    assert!(rep_jump
        .diagnostics
        .iter()
        .any(|d| matches!(d, GranuleDiagnostic::GranuleJumpAhead { .. })));
    let rep_gap = diag_t
        .observe_audio_page(20_000, 960, 1, 960, true, true)
        .expect("gap");
    assert!(rep_gap.diagnostics.is_empty());
}

// =========================================================================
// F20 Verified Core: Bisection Termination & 80 ms Pre-Roll Seek Core
// =========================================================================

#[test]
fn test_seek_preroll_bisection_and_chained_links() {
    assert_eq!(PREROLL_SAMPLES, 3_840);
    assert_eq!(compute_preroll_target(0, 10_000), 6_160);
    assert_eq!(compute_preroll_target(0, 2_000), 0);
    assert_eq!(compute_preroll_target(48_000, 50_000), 48_000);
    assert_eq!(compute_preroll_target(i64::MIN, i64::MIN), i64::MIN);
    assert_eq!(compute_preroll_target(i64::MIN, i64::MAX), i64::MAX - 3_840);
    assert!(matches!(
        compute_preroll_target_checked(100, 50),
        Err(OggOpusError::InvalidArgument)
    ));

    // Extreme u64::MAX bisection without overflow
    let hi = u64::MAX;
    let lo = hi - 5;
    let mid = bisect_midpoint(lo, hi);
    assert!(lo < mid && mid < hi);
    let (nlo, nhi) = bisect_step(lo, hi, 100, 200);
    assert!((nhi - nlo) < (hi - lo));
    assert_eq!(bisect_step(10, 11, 0, 0), (10, 10));

    // BisectState::step_with_page_offset
    let st = BisectState::new(100, 1_000).expect("state");
    let st_none = st.step_with_page_offset(None, 0, 500);
    assert!(st_none.span() < st.span());
    let st_low = st.step_with_page_offset(Some(600), 400, 500);
    assert_eq!(st_low.lo, 600);
    assert!(st_low.span() < st.span());
    let st_high = st.step_with_page_offset(Some(600), 700, 500);
    assert_eq!(st_high.hi, st.midpoint());
    assert!(st_high.span() < st.span());

    // bisect_search edge cases
    assert_eq!(bisect_search(&[], 100), 0);
    assert_eq!(bisect_search(&[500], 100), 0);
    assert_eq!(bisect_search(&[100, 200, 200, 500, 900], 50), 0);
    assert_eq!(bisect_search(&[100, 200, 200, 500, 900], 200), 2);
    assert_eq!(bisect_search(&[100, 200, 200, 500, 900], 499), 2);
    assert_eq!(bisect_search(&[100, 200, 200, 500, 900], 1000), 4);

    // F20-T2-05 Debug substring checks
    let err_neg = validate_seek_target(-1, 96_000).unwrap_err();
    assert!(format!("{err_neg:?}").to_lowercase().contains("inval"));
    let err_eof = validate_seek_target(101_000, 96_000).unwrap_err();
    assert!(format!("{err_eof:?}").to_lowercase().contains("inval"));
    assert!(format!("{:?}", OggOpusError::NotSeekable)
        .to_lowercase()
        .contains("notseek"));
    assert_eq!(validate_seek_target(0, 96_000).expect("0"), 0);
    assert_eq!(validate_seek_target(96_000, 96_000).expect("eof"), 96_000);

    // Chained 2-link resolution (with an empty 0-duration intermediate link)
    let links = [
        LinkSpan {
            pcm_offset_start: 0,
            pcm_duration: 96_000,
            pcm_start: 0,
            pre_skip: 312,
            data_offset: 100,
            end_offset: 10_000,
        },
        LinkSpan {
            pcm_offset_start: 96_000,
            pcm_duration: 0,
            pcm_start: 0,
            pre_skip: 312,
            data_offset: 10_100,
            end_offset: 10_200,
        },
        LinkSpan {
            pcm_offset_start: 96_000,
            pcm_duration: 96_000,
            pcm_start: 48_000,
            pre_skip: 312,
            data_offset: 10_300,
            end_offset: 20_000,
        },
    ];
    let t0 = find_link_for_pcm_offset(&links, 36_000).expect("link 0");
    assert_eq!(t0.link_index, 0);
    assert_eq!(t0.local_pcm_offset, 36_000);
    assert_eq!(t0.target_gp, 36_312);
    assert_eq!(t0.preroll_gp, 36_312 - 3_840);

    // Exact link boundary skips 0-duration link 1 -> lands on link 2 local_pcm=0
    let tb = find_link_for_pcm_offset(&links, 96_000).expect("boundary");
    assert_eq!(tb.link_index, 2);
    assert_eq!(tb.local_pcm_offset, 0);
    assert_eq!(tb.target_gp, 48_312);
    assert_eq!(tb.preroll_gp, 48_000);

    // Interior of link 2
    let t2 = find_link_for_pcm_offset(&links, 132_000).expect("link 2");
    assert_eq!(t2.link_index, 2);
    assert_eq!(t2.local_pcm_offset, 36_000);
    assert_eq!(t2.target_gp, 48_000 + 312 + 36_000);
    assert_eq!(t2.preroll_gp, t2.target_gp - 3_840);

    // Exact EOF
    let teof = find_link_for_pcm_offset(&links, 192_000).expect("eof");
    assert_eq!(teof.link_index, 2);
    assert_eq!(teof.local_pcm_offset, 96_000);

    // Out-of-range
    assert!(matches!(
        find_link_for_pcm_offset(&links, 192_001),
        Err(OggOpusError::InvalidArgument)
    ));
    assert!(matches!(
        find_link_for_pcm_offset(&links, -1),
        Err(OggOpusError::InvalidArgument)
    ));
}

#[test]
fn test_m5c_stubs_preserved() {
    let tags = OpusTags::new("stub");
    assert!(matches!(
        OggOpusEncoder::new(Vec::<u8>::new(), 48_000, 2, 0, tags),
        Err(OggOpusError::Unimplemented)
    ));
    assert!(matches!(
        OggOpusFile::open(&[0u8; 0][..]),
        Err(OggOpusError::Unimplemented)
    ));
    assert_eq!(OpeCtl::GetNbStreams, OpeCtl::GetNbStreams);
    assert_eq!(GainType::Track, GainType::Track);
}

fn make_png_indexed_with_depth(
    width: u32,
    height: u32,
    bit_depth: u8,
    palette_colors: usize,
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    out.extend_from_slice(&13u32.to_be_bytes());
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(b"IHDR");
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(bit_depth);
    ihdr.push(3); // indexed
    ihdr.push(0);
    ihdr.push(0);
    ihdr.push(0);
    out.extend_from_slice(&ihdr);
    out.extend_from_slice(&ieee_crc32(&ihdr).to_be_bytes());

    let plte_len = (palette_colors * 3) as u32;
    out.extend_from_slice(&plte_len.to_be_bytes());
    let mut plte = Vec::new();
    plte.extend_from_slice(b"PLTE");
    plte.resize(4 + palette_colors * 3, 0x42);
    out.extend_from_slice(&plte);
    out.extend_from_slice(&ieee_crc32(&plte).to_be_bytes());
    out
}

#[test]
fn test_duplicate_singleton_picture_exact_comment_index_attribution() {
    let icon1 = OpusPictureTag {
        picture_type: 1,
        mime_type: "image/png".to_string(),
        description: String::new(),
        width: 32,
        height: 32,
        depth: 24,
        colors: 0,
        data: make_png_rgb(32, 32, false),
    };
    let icon2 = OpusPictureTag {
        picture_type: 2,
        ..icon1.clone()
    };
    let cover3 = OpusPictureTag {
        picture_type: 3,
        ..icon1.clone()
    };

    // Layout:
    //   idx 0: TITLE (non-picture)
    //   idx 1: type 1 (first)
    //   idx 2: type 1 (duplicate -> must report index 2)
    //   idx 3: type 2 (first)
    //   idx 4: type 2 (duplicate -> must report index 4)
    //   idx 5: type 3 (trailing cover -> must NOT hijack duplicate index)
    let mut tags = OpusTags::new("opus-rs");
    tags.add_comment("TITLE", "track").expect("title");
    tags.add_comment("METADATA_BLOCK_PICTURE", icon1.to_base64().expect("b64"))
        .expect("pic1a");
    tags.add_comment("METADATA_BLOCK_PICTURE", icon1.to_base64().expect("b64"))
        .expect("pic1b");
    tags.add_comment("METADATA_BLOCK_PICTURE", icon2.to_base64().expect("b64"))
        .expect("pic2a");
    tags.add_comment("METADATA_BLOCK_PICTURE", icon2.to_base64().expect("b64"))
        .expect("pic2b");
    tags.add_comment("METADATA_BLOCK_PICTURE", cover3.to_base64().expect("b64"))
        .expect("pic3");

    let serialized = tags.serialize(0).expect("serialize");
    let parsed = OpusTags::parse_with_diagnostics(&serialized).expect("parse_with_diagnostics");

    let dup_diags: Vec<(usize, String)> = parsed
        .diagnostics
        .iter()
        .filter_map(|d| match &d.kind {
            TagDiagnosticKind::PictureError { index, message } => Some((*index, message.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        dup_diags,
        vec![
            (2, PictureDiagnostic::DuplicateSingletonType(1).message()),
            (4, PictureDiagnostic::DuplicateSingletonType(2).message()),
        ]
    );
}

#[test]
fn test_jpeg_rejects_byte_stuffing_and_repeated_soi_before_sof() {
    let valid_sof0 = [
        0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x10, 0x00, 0x20, 0x03, 0x01, 0x11, 0x00, 0xFF, 0xD9,
    ];

    // 0xFF 0x00 byte stuffing before SOF0 must be rejected
    let mut stuffed = vec![0xFF, 0xD8, 0xFF, 0x00];
    stuffed.extend_from_slice(&valid_sof0);
    assert!(parse_jpeg_info(&stuffed).is_none());

    // Repeated 0xFF 0xD8 SOI before SOF0 must be rejected
    let mut dup_soi = vec![0xFF, 0xD8, 0xFF, 0xD8];
    dup_soi.extend_from_slice(&valid_sof0);
    assert!(parse_jpeg_info(&dup_soi).is_none());

    // Standalone TEM (0x01) and RST0..RST7 (0xD0..=0xD7) remain allowed
    let mut with_tem_rst = vec![0xFF, 0xD8, 0xFF, 0x01, 0xFF, 0xD0, 0xFF, 0xD7];
    with_tem_rst.extend_from_slice(&valid_sof0);
    let info = parse_jpeg_info(&with_tem_rst).expect("TEM/RST standalone markers valid");
    assert_eq!((info.width, info.height, info.depth), (32, 16, 24));
}

#[test]
fn test_png_indexed_plte_enforces_bit_depth_max_entries() {
    // 4-bit indexed PNG: max 16 palette entries (48 bytes)
    let ok_4bit = make_png_indexed_with_depth(16, 16, 4, 16);
    let info = parse_png_info(&ok_4bit).expect("4-bit PNG with 16 PLTE entries valid");
    assert_eq!((info.width, info.height, info.depth, info.colors), (16, 16, 24, 16));

    // 4-bit indexed PNG with 17 entries (51 bytes) exceeds 2^4 = 16 -> must reject
    let bad_4bit = make_png_indexed_with_depth(16, 16, 4, 17);
    assert!(parse_png_info(&bad_4bit).is_none());

    // 1-bit indexed PNG: 2 entries accepted, 3 entries rejected
    assert_eq!(
        parse_png_info(&make_png_indexed_with_depth(8, 8, 1, 2)).map(|i| i.colors),
        Some(2)
    );
    assert!(parse_png_info(&make_png_indexed_with_depth(8, 8, 1, 3)).is_none());
}

