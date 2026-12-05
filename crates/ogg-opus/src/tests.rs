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
    let tags = OpusTags::new("ogg-opus-m5c");
    let enc = OggOpusEncoder::new(Vec::<u8>::new(), 48_000, 2, 0, tags)
        .expect("OggOpusEncoder::new succeeds");
    let bytes = enc.drain().expect("0-sample drain succeeds");
    let mut of = OggOpusFile::open(std::io::Cursor::new(bytes)).expect("open 0-sample stream");
    assert_eq!(of.pcm_total(None).expect("pcm_total"), 0);
    let mut buf = [0.0f32; 64];
    assert_eq!(of.read_float(&mut buf).expect("read_float"), 0);
    assert!(matches!(
        OggOpusFile::open_unseekable(&[0u8; 0][..]),
        Err(OggOpusError::NotFormat)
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


// ================================================================================================
// M5c Full OggOpusEncoder, OggOpusFile, Resampler, Downmix & Bidirectional C-Interop Tests
// ================================================================================================

mod m5c_tests {
    use std::fs;
    use std::io::{Cursor, Read};
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use ogg_core::{OggPacket, OggPage, OggStreamState, OggSyncState};
    use opus_rs::c_style_api::opus_multistream::{
        opus_multistream_encode_float, opus_multistream_encoder_create,
    };
    use opus_rs::opus_packet_get_nb_samples;

    use crate::{
        downmix_to_stereo, ChannelMapping, GainType, OggOpusEncoder, OggOpusError, OggOpusFile,
        OpeCtl, OpusHead, OpusTags, SincResampler, OPUS_APPLICATION_AUDIO, OPUS_FRAMESIZE_100_MS,
        OPUS_FRAMESIZE_10_MS, OPUS_FRAMESIZE_120_MS, OPUS_FRAMESIZE_20_MS, OPUS_FRAMESIZE_2_5_MS,
        OPUS_FRAMESIZE_40_MS, OPUS_FRAMESIZE_5_MS, OPUS_FRAMESIZE_60_MS, OPUS_FRAMESIZE_80_MS,
    };

    static TEMP_SEQ: AtomicUsize = AtomicUsize::new(0);

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(tag: &str) -> Self {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "ogg_opus_m5c_test_{}_{}_{}",
                std::process::id(),
                seq,
                tag
            ));
            fs::create_dir_all(&dir).expect("create test temp dir");
            Self { path: dir }
        }

        fn join(&self, name: &str) -> PathBuf {
            self.path.join(name)
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    struct UnseekableReader<R: Read>(R);

    impl<R: Read> Read for UnseekableReader<R> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.0.read(buf)
        }
    }

    fn gen_sine_interleaved(
        frames: usize,
        channels: usize,
        rate: u32,
        freq_hz: f64,
        amp: f32,
        start_frame: usize,
    ) -> Vec<f32> {
        let mut out = Vec::with_capacity(frames * channels);
        for i in 0..frames {
            let t = ((start_frame + i) as f64) / f64::from(rate);
            let s = (2.0 * core::f64::consts::PI * freq_hz * t).sin() as f32 * amp;
            for c in 0..channels {
                let phase_shift = if c % 2 == 1 { 0.35 } else { 0.0 };
                let sc = if c == 0 {
                    s
                } else {
                    (2.0 * core::f64::consts::PI * freq_hz * t + phase_shift).sin() as f32 * amp
                };
                out.push(sc);
            }
        }
        out
    }

    fn write_wav_f32(path: &Path, sample_rate: u32, channels: u16, pcm: &[f32]) {
        let data_bytes = (pcm.len() * 4) as u32;
        let riff_size = 36u32 + data_bytes;
        let byte_rate = sample_rate * u32::from(channels) * 4;
        let block_align = channels * 4;

        let mut buf = Vec::with_capacity(44 + data_bytes as usize);
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&riff_size.to_le_bytes());
        buf.extend_from_slice(b"WAVE");
        buf.extend_from_slice(b"fmt ");
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&3u16.to_le_bytes()); // IEEE float
        buf.extend_from_slice(&channels.to_le_bytes());
        buf.extend_from_slice(&sample_rate.to_le_bytes());
        buf.extend_from_slice(&byte_rate.to_le_bytes());
        buf.extend_from_slice(&block_align.to_le_bytes());
        buf.extend_from_slice(&32u16.to_le_bytes());
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_bytes.to_le_bytes());
        for &s in pcm {
            buf.extend_from_slice(&s.to_le_bytes());
        }
        fs::write(path, &buf).expect("write wav");
    }

    fn read_wav_f32(path: &Path) -> (u32, u16, Vec<f32>) {
        let data = fs::read(path).expect("read wav");
        assert!(data.len() >= 44 && &data[0..4] == b"RIFF" && &data[8..12] == b"WAVE");
        let mut pos = 12usize;
        let mut rate = 0u32;
        let mut ch = 0u16;
        let mut fmt_tag = 0u16;
        let mut bits = 0u16;
        let mut samples = Vec::new();

        while pos + 8 <= data.len() {
            let id = &data[pos..pos + 4];
            let sz = u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]])
                as usize;
            let body_start = pos + 8;
            let body_end = (body_start + sz).min(data.len());
            if id == b"fmt " && body_end >= body_start + 16 {
                fmt_tag = u16::from_le_bytes([data[body_start], data[body_start + 1]]);
                ch = u16::from_le_bytes([data[body_start + 2], data[body_start + 3]]);
                rate = u32::from_le_bytes([
                    data[body_start + 4],
                    data[body_start + 5],
                    data[body_start + 6],
                    data[body_start + 7],
                ]);
                bits = u16::from_le_bytes([data[body_start + 14], data[body_start + 15]]);
            } else if id == b"data" {
                let body = &data[body_start..body_end];
                if fmt_tag == 3 || (fmt_tag == 0xFFFE && bits == 32) {
                    for &c in body.as_chunks::<4>().0 {
                        samples.push(f32::from_le_bytes(c));
                    }
                } else if bits == 16 {
                    for &c in body.as_chunks::<2>().0 {
                        let s = i16::from_le_bytes(c);
                        samples.push(f32::from(s) / 32768.0);
                    }
                }
            }
            pos = body_start + sz + (sz & 1);
        }
        (rate, ch, samples)
    }

    fn run_opusinfo(path: &Path) -> String {
        let out = Command::new("/usr/bin/opusinfo")
            .arg(path)
            .output()
            .expect("run /usr/bin/opusinfo");
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        let stderr = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(
            out.status.success(),
            "opusinfo failed (status={:?}):\nstdout:\n{stdout}\nstderr:\n{stderr}",
            out.status
        );
        assert!(
            !stdout.contains("WARNING:") && !stderr.contains("WARNING:"),
            "opusinfo emitted warning:\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        stdout
    }

    fn run_opusdec_f32(opus_path: &Path, wav_path: &Path) -> (u32, u16, Vec<f32>) {
        let out = Command::new("/usr/bin/opusdec")
            .args(["--quiet", "--float", "--rate", "48000"])
            .arg(opus_path)
            .arg(wav_path)
            .output()
            .expect("run /usr/bin/opusdec");
        assert!(
            out.status.success(),
            "opusdec failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        read_wav_f32(wav_path)
    }

    fn decode_all_float<R: Read>(of: &mut OggOpusFile<R>) -> Vec<f32> {
        let mut all = Vec::new();
        let mut buf = vec![0.0f32; 4096];
        loop {
            let ch = usize::from(of.channel_count(None).expect("ch"));
            let n = of.read_float(&mut buf).expect("read_float");
            if n == 0 {
                break;
            }
            all.extend_from_slice(&buf[..n * ch]);
        }
        all
    }

    fn decode_all_stereo<R: Read>(of: &mut OggOpusFile<R>) -> Vec<f32> {
        let mut all = Vec::new();
        let mut buf = vec![0.0f32; 4096];
        loop {
            let n = of.read_float_stereo(&mut buf).expect("read_float_stereo");
            if n == 0 {
                break;
            }
            all.extend_from_slice(&buf[..n * 2]);
        }
        all
    }

    fn compute_snr_db(reference: &[f32], test: &[f32]) -> f64 {
        assert_eq!(reference.len(), test.len());
        let mut sig = 0.0f64;
        let mut noise = 0.0f64;
        for (&r, &t) in reference.iter().zip(test.iter()) {
            let rf = f64::from(r);
            let df = rf - f64::from(t);
            sig += rf * rf;
            noise += df * df;
        }
        if noise <= 1e-18 {
            return 120.0;
        }
        10.0 * (sig / noise).log10()
    }

    fn compute_corr_and_rms(a: &[f32], b: &[f32]) -> (f64, f64) {
        assert_eq!(a.len(), b.len());
        let mut dot = 0.0f64;
        let mut na = 0.0f64;
        let mut nb = 0.0f64;
        let mut err_sq = 0.0f64;
        for (&x, &y) in a.iter().zip(b.iter()) {
            let xf = f64::from(x);
            let yf = f64::from(y);
            dot += xf * yf;
            na += xf * xf;
            nb += yf * yf;
            let d = xf - yf;
            err_sq += d * d;
        }
        let corr = if na > 0.0 && nb > 0.0 {
            dot / (na.sqrt() * nb.sqrt())
        } else {
            0.0
        };
        let rms = (err_sq / (a.len().max(1) as f64)).sqrt();
        (corr, rms)
    }

    fn rms_of(samples: &[f32]) -> f64 {
        let sum: f64 = samples.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
        (sum / (samples.len().max(1) as f64)).sqrt()
    }

    fn extract_all_pages(bytes: &[u8]) -> Vec<OggPage> {
        let mut sync = OggSyncState::new();
        sync.write(bytes);
        let mut pages = Vec::new();
        loop {
            let (p_opt, _) = sync.page_out_with_skipped_eof();
            match p_opt {
                Some(p) => pages.push(p),
                None => break,
            }
        }
        pages
    }

    fn encode_single_raw_opus_packet(pcm: &[f32], channels: usize) -> Vec<u8> {
        let mapping: &[u8] = if channels == 1 { &[0] } else { &[0, 1] };
        let mut enc = opus_multistream_encoder_create(
            48_000,
            channels,
            1,
            channels.saturating_sub(1),
            mapping,
            OPUS_APPLICATION_AUDIO,
        )
        .expect("ms enc");
        let mut out = vec![0u8; 4000];
        let n = opus_multistream_encode_float(&mut enc, pcm, pcm.len() / channels, &mut out)
            .expect("ms encode");
        out.truncate(n);
        out
    }

    fn build_synthetic_ogg_opus(
        serial: u32,
        head: &OpusHead,
        tags: &OpusTags,
        audio_pages: &[(Vec<Vec<u8>>, i64, bool)],
        tags_is_eos: bool,
    ) -> Vec<u8> {
        let mut stream = OggStreamState::new(serial);
        let mut out = Vec::new();

        let head_pkt = OggPacket {
            data: head.serialize().expect("head ser"),
            bos: true,
            eos: false,
            granule_position: 0,
            packet_no: 0,
        };
        stream.packet_in(&head_pkt).expect("head pkt");
        while let Some(p) = stream.flush().expect("head flush") {
            out.extend_from_slice(&p.serialize().expect("page ser"));
        }

        let tags_pkt = OggPacket {
            data: tags.serialize(0).expect("tags ser"),
            bos: false,
            eos: tags_is_eos,
            granule_position: 0,
            packet_no: 1,
        };
        stream.packet_in(&tags_pkt).expect("tags pkt");
        while let Some(p) = stream.flush().expect("tags flush") {
            out.extend_from_slice(&p.serialize().expect("page ser"));
        }

        let mut pno = 2i64;
        for (pkts, gp, is_eos) in audio_pages {
            for (idx, data) in pkts.iter().enumerate() {
                let last = idx + 1 == pkts.len();
                let pkt = OggPacket {
                    data: data.clone(),
                    bos: false,
                    eos: last && *is_eos,
                    granule_position: if last { *gp } else { -1 },
                    packet_no: pno,
                };
                pno += 1;
                stream.packet_in(&pkt).expect("audio pkt");
            }
            while let Some(p) = stream.flush().expect("audio flush") {
                out.extend_from_slice(&p.serialize().expect("page ser"));
            }
        }
        out
    }

    #[test]
    fn test_f20_t1_01_exact_50000_eos_granule_and_c_interop() {
        let tmp = TempDirGuard::new("f20_t1_01");
        let opus_path = tmp.join("exact50k.opus");
        let wav_path = tmp.join("exact50k.wav");

        let pcm = gen_sine_interleaved(50_000, 2, 48_000, 440.0, 0.5, 0);
        let mut tags = OpusTags::new("ogg-opus-rs");
        tags.add_comment("TITLE", "Exact50k").expect("tag");

        let mut enc =
            OggOpusEncoder::new_writer(Vec::<u8>::new(), &tags, 48_000, 2, 0).expect("new_writer");
        enc.write_float(&pcm, 50_000).expect("write_float");
        let ogg_bytes = enc.drain().expect("drain");

        // Verify exact EOS granule - pre_skip == 50_000.
        let pages = extract_all_pages(&ogg_bytes);
        assert!(pages.len() >= 3);
        let head = OpusHead::parse(&pages[0].body).expect("head parse");
        let eos_page = pages.last().expect("eos page");
        assert!(eos_page.is_eos());
        assert_eq!(eos_page.granule_position - i64::from(head.pre_skip), 50_000);

        // Verify C opusinfo (exit 0, zero warnings) and C opusdec exact 50,000 frames.
        fs::write(&opus_path, &ogg_bytes).expect("write opus");
        let info = run_opusinfo(&opus_path);
        assert!(info.contains("Exact50k"));
        let (rate, ch, c_decoded) = run_opusdec_f32(&opus_path, &wav_path);
        assert_eq!((rate, ch), (48_000, 2));
        assert_eq!(c_decoded.len() / 2, 50_000);

        // Verify Rust OggOpusFile decodes exact 50,000 frames matching C opusdec.
        let mut of = OggOpusFile::open_reader(Cursor::new(ogg_bytes)).expect("open_reader");
        assert_eq!(of.pcm_total(None).expect("pcm_total"), 50_000);
        let rust_decoded = decode_all_float(&mut of);
        assert_eq!(rust_decoded.len() / 2, 50_000);
        assert_eq!(of.pcm_tell(), 50_000);
        let snr = compute_snr_db(&c_decoded, &rust_decoded);
        assert!(snr > 35.0, "Rust vs C opusdec SNR too low: {snr:.2} dB");
    }

    #[test]
    fn test_f20_t1_02_live_stream_initial_granule_offset() {
        let head = OpusHead {
            version: 1,
            channels: 2,
            pre_skip: 312,
            input_sample_rate: 48_000,
            output_gain: 0,
            mapping_family: 0,
            mapping: ChannelMapping::Family0,
        };
        let tags = OpusTags::new("live-offset");
        let mut pages = Vec::new();
        for i in 0..10usize {
            let pcm = gen_sine_interleaved(960, 2, 48_000, 440.0, 0.3, i * 960);
            let pkt = encode_single_raw_opus_packet(&pcm, 2);
            let gp = 48_000 + ((i + 1) as i64) * 960;
            pages.push((vec![pkt], gp, i == 9));
        }
        let ogg = build_synthetic_ogg_opus(42, &head, &tags, &pages, false);

        // Seekable mode
        let mut sf = OggOpusFile::open_reader(Cursor::new(ogg.clone())).expect("seekable open");
        assert_eq!(sf.pcm_total(None).expect("pcm_total"), 9_288);
        let s_pcm = decode_all_float(&mut sf);
        assert_eq!(s_pcm.len() / 2, 9_288);

        // Unseekable mode (T4-11 live relay)
        let mut uf = OggOpusFile::open_unseekable(UnseekableReader(Cursor::new(ogg)))
            .expect("unseekable open");
        let u_pcm = decode_all_float(&mut uf);
        assert_eq!(u_pcm.len() / 2, 9_288);
    }

    #[test]
    fn test_f20_t1_03_and_f19_t2_08_gain_and_r128_fallback() {
        let pcm = gen_sine_interleaved(24_000, 2, 48_000, 440.0, 0.12, 0);

        let mut tags = OpusTags::new("gain-test");
        // Malformed tags followed by a valid R128_TRACK_GAIN = -1536 (-6 dB) and ALBUM = +512 (+2 dB)
        tags.add_comment("R128_TRACK_GAIN", "+256").expect("t");
        tags.add_comment("R128_TRACK_GAIN", "99999").expect("t");
        tags.add_comment("R128_TRACK_GAIN", "-40000").expect("t");
        tags.add_comment("R128_TRACK_GAIN", "abc").expect("t");
        tags.add_comment("R128_TRACK_GAIN", "256 dB").expect("t");
        tags.add_comment("R128_TRACK_GAIN", "-1536").expect("t");
        tags.add_comment("R128_ALBUM_GAIN", "512").expect("t");

        let mut enc =
            OggOpusEncoder::new_writer(Vec::<u8>::new(), &tags, 48_000, 2, 0).expect("enc");
        enc.ctl(OpeCtl::SetHeaderGain(1536)).expect("+6 dB header");
        enc.write_float(&pcm, 24_000).expect("write");
        let ogg = enc.drain().expect("drain");

        // Absolute 0 dB baseline
        let mut f_abs = OggOpusFile::open_reader(Cursor::new(ogg.clone())).expect("open");
        f_abs.set_gain_offset(GainType::Absolute, 0).expect("abs");
        let pcm_abs = decode_all_float(&mut f_abs);
        let rms_abs = rms_of(&pcm_abs[4800..]);

        // Header gain (+6 dB -> ~2x)
        let mut f_hdr = OggOpusFile::open_reader(Cursor::new(ogg.clone())).expect("open");
        f_hdr.set_gain_offset(GainType::Header, 0).expect("hdr");
        let pcm_hdr = decode_all_float(&mut f_hdr);
        let rms_hdr = rms_of(&pcm_hdr[4800..]);
        let hdr_db = 20.0 * (rms_hdr / rms_abs).log10();
        assert!(
            (hdr_db - 6.0).abs() <= 0.35,
            "Header gain mismatch: got {hdr_db:.3} dB, expected +6.0 dB"
        );

        // Track gain (header +6 dB + valid fallback R128_TRACK_GAIN -6 dB = 0 dB)
        let mut f_trk = OggOpusFile::open_reader(Cursor::new(ogg.clone())).expect("open");
        f_trk.set_gain_offset(GainType::Track, 0).expect("trk");
        let pcm_trk = decode_all_float(&mut f_trk);
        let rms_trk = rms_of(&pcm_trk[4800..]);
        let trk_db = 20.0 * (rms_trk / rms_abs).log10();
        assert!(
            trk_db.abs() <= 0.35,
            "Track gain mismatch: got {trk_db:.3} dB, expected 0.0 dB"
        );

        // Malformed-only R128 tag is ignored (falls back to 0 dB offset over header)
        let mut bad_tags = OpusTags::new("bad-r128");
        bad_tags.add_comment("R128_TRACK_GAIN", "+256").expect("t");
        bad_tags.add_comment("R128_TRACK_GAIN", "99999").expect("t");
        let mut enc2 =
            OggOpusEncoder::new_writer(Vec::<u8>::new(), &bad_tags, 48_000, 2, 0).expect("enc");
        enc2.write_float(&pcm, 24_000).expect("write");
        let ogg2 = enc2.drain().expect("drain");
        let mut f_bad = OggOpusFile::open_reader(Cursor::new(ogg2)).expect("open");
        f_bad.set_gain_offset(GainType::Track, 0).expect("trk");
        let pcm_bad = decode_all_float(&mut f_bad);
        let bad_db = 20.0 * (rms_of(&pcm_bad[4800..]) / rms_abs).log10();
        assert!(bad_db.abs() <= 0.5, "Malformed R128 should be ignored: {bad_db:.3} dB");
    }

    #[test]
    fn test_f20_t1_04_soft_clip_overshoot_protection() {
        let pcm = gen_sine_interleaved(24_000, 2, 48_000, 440.0, 2.0, 0);
        let tags = OpusTags::new("softclip-test");
        let mut enc =
            OggOpusEncoder::new_writer(Vec::<u8>::new(), &tags, 48_000, 2, 0).expect("enc");
        enc.ctl(OpeCtl::SetHeaderGain(1536)).expect("+6 dB");
        enc.write_float(&pcm, 24_000).expect("write");
        let ogg = enc.drain().expect("drain");

        let mut of = OggOpusFile::open_reader(Cursor::new(ogg)).expect("open");
        let decoded = decode_all_float(&mut of);
        assert_eq!(decoded.len() / 2, 24_000);
        let mut peak = 0.0f32;
        for &s in &decoded {
            assert!(s.is_finite(), "non-finite sample after soft-clip");
            peak = peak.max(s.abs());
        }
        assert!(
            peak <= 1.0005,
            "soft-clip overshoot exceeded threshold: peak = {peak}"
        );
        assert!(peak > 0.8, "signal should remain loud after soft-clip: peak = {peak}");
    }

    #[test]
    fn test_f20_t1_05_surround_ambix_and_mono_stereo_downmix() {
        // 1) Mono -> stereo exact L == R
        let mono = gen_sine_interleaved(9_600, 1, 48_000, 440.0, 0.4, 0);
        let tags = OpusTags::new("mono-stereo");
        let mut enc_m =
            OggOpusEncoder::new_writer(Vec::<u8>::new(), &tags, 48_000, 1, 0).expect("enc");
        enc_m.write_float(&mono, 9_600).expect("write");
        let ogg_m = enc_m.drain().expect("drain");
        let mut of_m = OggOpusFile::open_reader(Cursor::new(ogg_m)).expect("open");
        let st_m = decode_all_stereo(&mut of_m);
        assert_eq!(st_m.len() / 2, 9_600);
        for frame in st_m.as_chunks::<2>().0 {
            assert_eq!(frame[0].to_bits(), frame[1].to_bits(), "mono upmix must have exact L == R");
        }

        // 2) 5.1 Surround (Family 1, Vorbis order: [FL, FC, FR, RL, RR, LFE])
        // Segment 0: FL only; Segment 1: FR only; Segment 2: FC only
        let seg = 14_400usize;
        let mut pcm51 = vec![0.0f32; seg * 3 * 6];
        for i in 0..seg {
            let s = (2.0 * core::f64::consts::PI * 440.0 * (i as f64) / 48_000.0).sin() as f32
                * 0.35;
            pcm51[i * 6] = s; // FL
            pcm51[(seg + i) * 6 + 2] = s; // FR
            pcm51[(2 * seg + i) * 6 + 1] = s; // FC
        }
        let mut enc51 =
            OggOpusEncoder::new_writer(Vec::<u8>::new(), &tags, 48_000, 6, 1).expect("5.1 enc");
        enc51.write_float(&pcm51, seg * 3).expect("write 5.1");
        let ogg51 = enc51.drain().expect("drain 5.1");
        let mut of51 = OggOpusFile::open_reader(Cursor::new(ogg51)).expect("open 5.1");
        let st51 = decode_all_stereo(&mut of51);
        assert_eq!(st51.len() / 2, seg * 3);

        let split_rms = |start: usize, end: usize| -> (f64, f64) {
            let mut l = Vec::new();
            let mut r = Vec::new();
            for f in start..end {
                l.push(st51[f * 2]);
                r.push(st51[f * 2 + 1]);
            }
            (rms_of(&l), rms_of(&r))
        };
        let (fl_l, fl_r) = split_rms(2400, seg - 2400);
        let (fr_l, fr_r) = split_rms(seg + 2400, 2 * seg - 2400);
        let (fc_l, fc_r) = split_rms(2 * seg + 2400, 3 * seg - 2400);
        assert!(fl_l > fl_r * 3.0, "FL must pan left: L={fl_l}, R={fl_r}");
        assert!(fr_r > fr_l * 3.0, "FR must pan right: L={fr_l}, R={fr_r}");
        assert!(fc_l > 0.05 && fc_r > 0.05, "FC must feed both L/R: L={fc_l}, R={fc_r}");

        // 3) Family 3 RFC 8486 §4 Ambisonics (4ch ACN: W, Y, Z, X) — Y-only anti-phase downmix
        let frames_a = 14_400usize;
        let mut ambix_y = vec![0.0f32; frames_a * 4];
        for i in 0..frames_a {
            let s = (2.0 * core::f64::consts::PI * 440.0 * (i as f64) / 48_000.0).sin() as f32
                * 0.5;
            ambix_y[i * 4 + 1] = s; // Y only
        }
        let mut enc_a =
            OggOpusEncoder::new_writer(Vec::<u8>::new(), &tags, 48_000, 4, 3).expect("ambix enc");
        enc_a.write_float(&ambix_y, frames_a).expect("write ambix");
        let ogg_a = enc_a.drain().expect("drain ambix");
        let mut of_a = OggOpusFile::open_reader(Cursor::new(ogg_a)).expect("open ambix");
        let st_a = decode_all_stereo(&mut of_a);
        assert_eq!(st_a.len() / 2, frames_a);
        let mut la = Vec::new();
        let mut ra = Vec::new();
        for f in 2400..(frames_a - 2400) {
            la.push(st_a[f * 2]);
            ra.push(st_a[f * 2 + 1]);
        }
        let (corr_lr, _) = compute_corr_and_rms(&la, &ra);
        assert!(
            corr_lr < -0.5,
            "Ambix Y-only stereo downmix must be anti-phase: corr={corr_lr}"
        );

        // 4) Direct unit check: Family 2 with non-diegetic stereo pair (j == 1, 6ch) & Family 255 reject
        let src6 = [0.4f32, 0.2, 0.0, 0.0, 0.8, -0.6];
        let mut dst2 = [0.0f32; 2];
        downmix_to_stereo(&src6, &mut dst2, 1, 6, 2).expect("fam2 6ch");
        assert!((dst2[0] - (0.25 * 0.6 + 0.5 * 0.8)).abs() < 1e-6);
        assert!((dst2[1] - (0.25 * 0.2 + 0.5 * (-0.6))).abs() < 1e-6);
        assert!(matches!(
            downmix_to_stereo(&src6, &mut dst2, 1, 6, 255),
            Err(OggOpusError::Unimplemented)
        ));
    }

    #[test]
    fn test_f20_t1_06_single_link_pcm_seek_snr_and_c_opusenc_interop() {
        let tmp = TempDirGuard::new("f20_t1_06");
        let wav_path = tmp.join("in3s.wav");
        let opus_path = tmp.join("c_in3s.opus");
        let c_dec_path = tmp.join("c_dec3s.wav");

        // Generate 3 s rich stereo signal, encode with C /usr/bin/opusenc.
        let total = 144_000usize;
        let mut pcm = Vec::with_capacity(total * 2);
        for i in 0..total {
            let t = (i as f64) / 48_000.0;
            let l = (0.35 * (2.0 * core::f64::consts::PI * (300.0 + 120.0 * t) * t).sin()
                + 0.2 * (2.0 * core::f64::consts::PI * 880.0 * t).sin()) as f32;
            let r = (0.35 * (2.0 * core::f64::consts::PI * 550.0 * t).sin()
                + 0.2 * (2.0 * core::f64::consts::PI * 1100.0 * t).cos()) as f32;
            pcm.push(l);
            pcm.push(r);
        }
        write_wav_f32(&wav_path, 48_000, 2, &pcm);

        let status = Command::new("/usr/bin/opusenc")
            .args(["--quiet", "--bitrate", "128", "--title", "C-Seek-Test"])
            .arg(&wav_path)
            .arg(&opus_path)
            .status()
            .expect("run /usr/bin/opusenc");
        assert!(status.success(), "C opusenc failed");

        let (_, _, c_dec) = run_opusdec_f32(&opus_path, &c_dec_path);
        assert_eq!(c_dec.len() / 2, total);

        // Sequential decode with Rust OggOpusFile
        let mut seq_f =
            OggOpusFile::open_reader(fs::File::open(&opus_path).expect("open")).expect("open_reader");
        assert_eq!(seq_f.pcm_total(None).expect("pcm_total"), total as u64);
        assert_eq!(seq_f.tags(None).expect("tags").get_first_comment("TITLE"), Some("C-Seek-Test"));
        let full = decode_all_float(&mut seq_f);
        assert_eq!(full.len() / 2, total);
        let snr_c = compute_snr_db(&c_dec, &full);
        assert!(snr_c > 35.0, "Rust vs C opusdec SNR too low: {snr_c:.2} dB");

        // Seek accuracy at all 5 F20-T1-06 targets with partial buffer reads!
        let mut seek_f =
            OggOpusFile::open_reader(fs::File::open(&opus_path).expect("open")).expect("open_reader");
        let targets = [0i64, 4_800, 48_000, 96_000, 130_000];
        let win = 4_800usize;
        let mut buf = vec![0.0f32; 512]; // deliberately partial buffer!
        for &t in &targets {
            seek_f.pcm_seek(t).expect("pcm_seek");
            assert_eq!(seek_f.pcm_tell(), t as u64);
            let mut got = Vec::with_capacity(win * 2);
            while got.len() < win * 2 {
                let want = (win * 2 - got.len()).min(buf.len());
                let n = seek_f.read_float(&mut buf[..want]).expect("read_float");
                assert!(n > 0, "unexpected EOF at target {t}");
                got.extend_from_slice(&buf[..n * 2]);
            }
            let start = (t as usize) * 2;
            let snr = compute_snr_db(&full[start..start + win * 2], &got);
            assert!(
                snr >= 35.0,
                "F20-T1-06 seek SNR at {t} too low: {snr:.2} dB (< 35.0 dB)"
            );
        }

        // Exact EOF seek returns 0 frames cleanly
        seek_f.pcm_seek(total as i64).expect("seek to exact EOF");
        assert_eq!(seek_f.read_float(&mut buf).expect("read at EOF"), 0);

        // raw_seek test
        let raw_tot = seek_f.raw_total(None).expect("raw_total");
        seek_f.raw_seek(raw_tot / 2).expect("raw_seek mid");
        let n_raw = seek_f.read_float(&mut buf).expect("read after raw_seek");
        assert!(n_raw > 0);
    }

    #[test]
    fn test_f20_t1_07_gapless_chaining_exact_probe_and_c_interop() {
        let tmp = TempDirGuard::new("f20_t1_07");
        let opus_path = tmp.join("chained.opus");
        let wav_path = tmp.join("chained.wav");

        let pcm1 = gen_sine_interleaved(24_000, 2, 48_000, 440.0, 0.5, 0);
        let pcm2 = gen_sine_interleaved(24_000, 2, 48_000, 440.0, 0.5, 24_000);

        let file = fs::File::create(&opus_path).expect("create");
        let mut tags1 = OpusTags::new("opus-rs-chain-probe");
        tags1.add_comment("TITLE", "Link1").expect("tag1");
        let mut enc =
            OggOpusEncoder::new_writer(file, &tags1, 48_000, 2, 0).expect("new_writer");
        enc.write_float(&pcm1, 24_000).expect("write link 1");

        let mut tags2 = OpusTags::new("opus-rs-chain-probe");
        tags2.add_comment("TITLE", "Link2").expect("tag2");
        enc.continue_new_comments(&tags2)
            .expect("continue_new_comments");
        enc.write_float(&pcm2, 24_000).expect("write link 2");
        enc.drain().expect("drain");

        // Verify 2 streams, distinct serials, EOS on Link 1, BOS on Link 2.
        let bytes = fs::read(&opus_path).expect("read chained");
        let pages = extract_all_pages(&bytes);
        let mut stream_pages: Vec<(u32, Vec<OggPage>)> = Vec::new();
        for p in pages {
            if let Some(last) = stream_pages.last_mut() {
                if last.0 == p.bitstream_serial_number {
                    last.1.push(p);
                    continue;
                }
            }
            stream_pages.push((p.bitstream_serial_number, vec![p]));
        }
        assert_eq!(stream_pages.len(), 2, "must have 2 logical streams");
        assert_ne!(stream_pages[0].0, stream_pages[1].0, "serials must differ");
        assert!(stream_pages[0].1.last().expect("l1").is_eos());
        assert!(stream_pages[1].1.first().expect("l2").is_bos());

        // C opusinfo & opusdec exact 48,000 frames + seam continuity max_abs_delta <= 0.12
        let info = run_opusinfo(&opus_path);
        assert!(info.contains("Link1") && info.contains("Link2"));

        let (rate, ch, decoded) = run_opusdec_f32(&opus_path, &wav_path);
        assert_eq!((rate, ch), (48_000, 2));
        assert_eq!(decoded.len() / 2, 48_000);

        let mut max_delta = 0.0f32;
        for f in 23_950..24_050 {
            for c in 0..2 {
                let d = (decoded[(f + 1) * 2 + c] - decoded[f * 2 + c]).abs();
                if d > max_delta {
                    max_delta = d;
                }
            }
        }
        assert!(
            max_delta <= 0.12,
            "Chained seam click exceeded threshold: max_abs_delta={max_delta:.4}"
        );

        // Also test 3-link chain with decision_delay == 0 via chain_current alias
        let mut enc0 =
            OggOpusEncoder::new_writer(Vec::<u8>::new(), &tags1, 48_000, 2, 0).expect("enc0");
        enc0.ctl(OpeCtl::SetDecisionDelay(0)).expect("delay 0");
        enc0.write_float(&pcm1, 24_000).expect("w1");
        enc0.chain_current(tags2.clone()).expect("chain2");
        enc0.write_float(&pcm2, 24_000).expect("w2");
        let mut tags3 = OpusTags::new("opus-rs-chain-probe");
        tags3.add_comment("TITLE", "Link3").expect("tag3");
        enc0.continue_new_comments(&tags3).expect("chain3");
        enc0.write_float(&pcm1, 24_000).expect("w3");
        let ogg3 = enc0.drain().expect("drain3");
        let mut of3 = OggOpusFile::open_reader(Cursor::new(ogg3)).expect("open3");
        assert_eq!(of3.link_count(), 3);
        assert_eq!(of3.pcm_total(None).expect("tot3"), 72_000);
        let dec3 = decode_all_float(&mut of3);
        assert_eq!(dec3.len() / 2, 72_000);
    }

    #[test]
    fn test_t3_30_two_link_chained_pcm_seek() {
        // 2-link 4s chained stream (96,000 + 96,000 = 192,000 frames)
        let pcm1 = gen_sine_interleaved(96_000, 2, 48_000, 440.0, 0.45, 0);
        let pcm2 = gen_sine_interleaved(96_000, 2, 48_000, 660.0, 0.45, 0);

        let mut t1 = OpusTags::new("t3-30");
        t1.add_comment("TITLE", "L1").expect("t1");
        let mut t2 = OpusTags::new("t3-30");
        t2.add_comment("TITLE", "L2").expect("t2");

        let mut enc = OggOpusEncoder::new_writer(Vec::<u8>::new(), &t1, 48_000, 2, 0).expect("enc");
        enc.ctl(OpeCtl::SetSerialno(701)).expect("s701");
        enc.write_float(&pcm1, 96_000).expect("w1");
        enc.continue_new_comments(&t2).expect("chain");
        enc.ctl(OpeCtl::SetSerialno(702)).expect("s702");
        enc.write_float(&pcm2, 96_000).expect("w2");
        let ogg = enc.drain().expect("drain");

        let mut of = OggOpusFile::open_reader(Cursor::new(ogg)).expect("open");
        assert_eq!(of.link_count(), 2);
        assert_eq!(of.serialno(Some(0)).expect("s0"), 701);
        assert_eq!(of.serialno(Some(1)).expect("s1"), 702);
        assert_eq!(of.pcm_total(None).expect("tot"), 192_000);
        assert_eq!(of.pcm_total(Some(0)).expect("tot0"), 96_000);
        assert_eq!(of.pcm_total(Some(1)).expect("tot1"), 96_000);

        let full = decode_all_float(&mut of);
        assert_eq!(full.len() / 2, 192_000);

        for &target in &[36_000i64, 132_000i64] {
            of.pcm_seek(target).expect("pcm_seek");
            assert_eq!(of.pcm_tell(), target as u64);
            let mut got = Vec::new();
            let mut buf = vec![0.0f32; 512];
            while got.len() < 960 * 2 {
                let want = (960 * 2 - got.len()).min(buf.len());
                let n = of.read_float(&mut buf[..want]).expect("read");
                assert!(n > 0);
                got.extend_from_slice(&buf[..n * 2]);
            }
            let start = (target as usize) * 2;
            let (corr, rms) = compute_corr_and_rms(&full[start..start + 960 * 2], &got);
            assert!(
                corr > 0.99 && rms < 1e-2,
                "T3-30 seek mismatch at {target}: corr={corr:.6}, rms={rms:.6}"
            );
        }
    }

    #[test]
    fn test_f20_t2_edge_cases_short_eos_negative_regression_unseekable_zero_audio_fam255() {
        let head = OpusHead {
            version: 1,
            channels: 2,
            pre_skip: 312,
            input_sample_rate: 48_000,
            output_gain: 0,
            mapping_family: 0,
            mapping: ChannelMapping::Family0,
        };
        let tags = OpusTags::new("edge");
        let pcm960 = gen_sine_interleaved(960, 2, 48_000, 440.0, 0.4, 0);
        let pkt = encode_single_raw_opus_packet(&pcm960, 2);

        // F20-T2-01: Single-page EOS short trim (600 - 312 = 288)
        let ogg_short =
            build_synthetic_ogg_opus(100, &head, &tags, &[(vec![pkt.clone()], 600, true)], false);
        let mut f_short = OggOpusFile::open_reader(Cursor::new(ogg_short)).expect("open short");
        assert_eq!(f_short.pcm_total(None).expect("tot"), 288);
        assert_eq!(decode_all_float(&mut f_short).len() / 2, 288);

        // F20-T2-02: Negative duration (eos_gp = 200 < pre_skip = 312) -> 0 frames, no underflow
        let ogg_neg =
            build_synthetic_ogg_opus(101, &head, &tags, &[(vec![pkt.clone()], 200, true)], false);
        let mut f_neg = OggOpusFile::open_reader(Cursor::new(ogg_neg)).expect("open neg");
        assert_eq!(f_neg.pcm_total(None).expect("tot"), 0);
        assert_eq!(decode_all_float(&mut f_neg).len(), 0);

        // F20-T2-04: Granule regression (960 -> 2880 -> EOS 1920) -> no crash/underflow
        let ogg_reg = build_synthetic_ogg_opus(
            102,
            &head,
            &tags,
            &[
                (vec![pkt.clone()], 960, false),
                (vec![pkt.clone(), pkt.clone()], 2880, false),
                (vec![pkt.clone()], 1920, true),
            ],
            false,
        );
        let mut f_reg = OggOpusFile::open_reader(Cursor::new(ogg_reg)).expect("open reg");
        let _ = decode_all_float(&mut f_reg);

        // F20-T2-08: 0-audio-packet EOS link (OpusTags has EOS)
        let ogg_zero = build_synthetic_ogg_opus(103, &head, &tags, &[], true);
        let mut f_zero = OggOpusFile::open_reader(Cursor::new(ogg_zero)).expect("open zero");
        assert_eq!(f_zero.pcm_total(None).expect("tot"), 0);
        assert_eq!(decode_all_float(&mut f_zero).len(), 0);

        // F20-T2-05: Unseekable NotSeekable + negative/past-EOF InvalidArgument
        let pcm14k = gen_sine_interleaved(14_400, 2, 48_000, 440.0, 0.3, 0);
        let mut enc = OggOpusEncoder::new_writer(Vec::<u8>::new(), &tags, 48_000, 2, 0).expect("e");
        enc.write_float(&pcm14k, 14_400).expect("w");
        let ogg14k = enc.drain().expect("d");

        let mut uf = OggOpusFile::open_unseekable(UnseekableReader(Cursor::new(ogg14k.clone())))
            .expect("open_unseekable");
        assert!(!uf.seekable());
        let err_unseek = uf.pcm_seek(0).expect_err("unseekable must error");
        let s_unseek = format!("{err_unseek:?}").to_lowercase();
        assert!(
            s_unseek.contains("notseek"),
            "NotSeekable debug mismatch: {s_unseek}"
        );
        assert!(matches!(uf.pcm_total(None), Err(OggOpusError::NotSeekable)));

        let mut sf = OggOpusFile::open_reader(Cursor::new(ogg14k)).expect("open_reader");
        assert!(sf.seekable());
        let err_neg = sf.pcm_seek(-1).expect_err("negative seek must error");
        assert!(format!("{err_neg:?}").to_lowercase().contains("inval"));
        let err_eof = sf
            .pcm_seek(14_400 + 5_000)
            .expect_err("past-EOF seek must error");
        assert!(format!("{err_eof:?}").to_lowercase().contains("inval"));

        // T3-10: Family 255 decode rejected with Unimplemented
        let pcm4 = gen_sine_interleaved(4_800, 4, 48_000, 440.0, 0.25, 0);
        let mut enc255 =
            OggOpusEncoder::new_writer(Vec::<u8>::new(), &tags, 48_000, 4, 255).expect("enc255");
        enc255.write_float(&pcm4, 4_800).expect("w255");
        let ogg255 = enc255.drain().expect("d255");
        assert!(matches!(
            OggOpusFile::open_reader(Cursor::new(ogg255)),
            Err(OggOpusError::Unimplemented)
        ));
    }

    #[test]
    fn test_f19_t1_03_silent_channel_255_exact_zero() {
        let tags = OpusTags::new("silent255");
        // 4ch Family 1 with mapping [0, 1, 255, 255] (1 coupled stereo stream + 2 silent channels)
        let frames = 9_600usize;
        let mut pcm = vec![0.0f32; frames * 4];
        for i in 0..frames {
            let s = (2.0 * core::f64::consts::PI * 440.0 * (i as f64) / 48_000.0).sin() as f32
                * 0.5;
            pcm[i * 4] = s;
            pcm[i * 4 + 1] = -s;
            pcm[i * 4 + 2] = 0.9; // ignored by silent mapping 255
            pcm[i * 4 + 3] = -0.9;
        }
        let mut enc = OggOpusEncoder::new_with_mapping(
            Vec::<u8>::new(),
            &tags,
            48_000,
            4,
            1,
            1,
            1,
            &[0, 1, 255, 255],
        )
        .expect("enc silent");
        enc.write_float(&pcm, frames).expect("write");
        let ogg = enc.drain().expect("drain");

        let mut of = OggOpusFile::open_reader(Cursor::new(ogg)).expect("open");
        let dec = decode_all_float(&mut of);
        assert_eq!(dec.len() / 4, frames);

        let mut ch0 = Vec::new();
        let mut ch1 = Vec::new();
        let mut peak_silent = 0.0f32;
        for f in 0..frames {
            ch0.push(dec[f * 4]);
            ch1.push(dec[f * 4 + 1]);
            peak_silent = peak_silent.max(dec[f * 4 + 2].abs()).max(dec[f * 4 + 3].abs());
        }
        assert_eq!(peak_silent, 0.0, "silent channel 255 must be exact 0.0");
        assert!(rms_of(&ch0) > 0.1 && rms_of(&ch1) > 0.1);
    }

    #[test]
    fn test_op_hole_recovery_plc_and_unseekable_chaining_channel_change() {
        // 1) OP_HOLE recovery: corrupt CRC of a middle audio page
        let tags = OpusTags::new("hole-test");
        let pcm = gen_sine_interleaved(48_000, 2, 48_000, 440.0, 0.4, 0);
        let mut enc = OggOpusEncoder::new_writer(Vec::<u8>::new(), &tags, 48_000, 2, 0).expect("e");
        enc.ctl(OpeCtl::SetMuxingDelay(4_800)).expect("delay 100ms");
        enc.write_float(&pcm, 48_000).expect("w");
        let mut ogg = enc.drain().expect("d");

        let pages = extract_all_pages(&ogg);
        assert!(pages.len() >= 6);
        let mut offset = 0usize;
        for (idx, p) in pages.iter().enumerate() {
            if idx == 4 {
                // Corrupt payload byte to break CRC of page 4
                let target_byte = offset + p.total_size() - 1;
                ogg[target_byte] ^= 0xFF;
                break;
            }
            offset += p.total_size();
        }
        let mut of_hole = OggOpusFile::open_unseekable(UnseekableReader(Cursor::new(ogg)))
            .expect("open hole");
        let dec_hole = decode_all_float(&mut of_hole);
        assert!(of_hole.holes_seen() > 0, "must record OP_HOLE");
        assert!(dec_hole.len() / 2 > 20_000, "must recover and decode subsequent pages");

        // 2) PLC (`set_packet_loss_perc(20)`) preserves exact frame count
        let mut enc_plc =
            OggOpusEncoder::new_writer(Vec::<u8>::new(), &tags, 48_000, 2, 0).expect("e");
        enc_plc.write_float(&pcm, 48_000).expect("w");
        let ogg_plc = enc_plc.drain().expect("d");
        let mut of_plc = OggOpusFile::open_reader(Cursor::new(ogg_plc)).expect("open plc");
        of_plc.set_packet_loss_seed(12345);
        of_plc.set_packet_loss_perc(20);
        let dec_plc = decode_all_float(&mut of_plc);
        assert_eq!(dec_plc.len() / 2, 48_000, "PLC must preserve exact gapless frame count");

        // 3) Unseekable chaining with channel-count change (1ch -> 2ch, F20-T2-06)
        let pcm_m = gen_sine_interleaved(9_600, 1, 48_000, 440.0, 0.3, 0);
        let pcm_s = gen_sine_interleaved(9_600, 2, 48_000, 660.0, 0.3, 0);
        let mut em = OggOpusEncoder::new_writer(Vec::<u8>::new(), &tags, 48_000, 1, 0).expect("em");
        em.ctl(OpeCtl::SetSerialno(501)).expect("s501");
        em.write_float(&pcm_m, 9_600).expect("wm");
        let mut cat = em.drain().expect("dm");
        let mut es = OggOpusEncoder::new_writer(Vec::<u8>::new(), &tags, 48_000, 2, 0).expect("es");
        es.ctl(OpeCtl::SetSerialno(502)).expect("s502");
        es.write_float(&pcm_s, 9_600).expect("ws");
        cat.extend_from_slice(&es.drain().expect("ds"));

        let mut of_cat = OggOpusFile::open_unseekable(UnseekableReader(Cursor::new(cat)))
            .expect("open cat");
        let st_cat = decode_all_stereo(&mut of_cat);
        assert_eq!(st_cat.len() / 2, 19_200);
        assert_eq!(of_cat.current_link(), 1);
    }

    #[test]
    fn test_pull_callback_packet_ranges_and_i16_modes() {
        let tags = OpusTags::new("modes-test");
        let pcm_f = gen_sine_interleaved(19_200, 2, 48_000, 440.0, 0.4, 0);
        let pcm_i16: Vec<i16> = pcm_f.iter().map(|&x| (x * 32767.0) as i16).collect();

        // 1) Pull mode + packet callback recording (final_range parity with decoder!)
        let enc_ranges: Arc<Mutex<Vec<(usize, u32)>>> = Arc::new(Mutex::new(Vec::new()));
        let enc_ranges_cb = Arc::clone(&enc_ranges);
        let mut pull = OggOpusEncoder::new_pull(&tags, 48_000, 2, 0).expect("new_pull");
        pull.set_packet_callback(move |pkt, rng, is_hdr| {
            if !is_hdr {
                enc_ranges_cb.lock().expect("lock").push((pkt.len(), rng));
            }
        });
        pull.write_i16(&pcm_i16, 19_200).expect("write_i16");
        pull.finish().expect("finish");

        let mut pulled_bytes = Vec::new();
        while let Some(page) = pull.get_page(false).expect("get_page") {
            pulled_bytes.extend_from_slice(&page);
        }
        assert!(!pulled_bytes.is_empty());

        let mut of = OggOpusFile::open_reader(Cursor::new(pulled_bytes)).expect("open pull");
        of.set_record_packet_ranges(true);
        let dec = decode_all_float(&mut of);
        assert_eq!(dec.len() / 2, 19_200);
        let dec_ranges = of.take_packet_ranges();
        let recorded_enc = enc_ranges.lock().expect("lock").clone();
        assert!(!recorded_enc.is_empty());
        assert_eq!(
            recorded_enc, dec_ranges,
            "encoder and decoder (packet_len, final_range) must match bit-for-bit"
        );
        assert_eq!(of.last_final_range(), dec_ranges.last().expect("last").1);

        // 2) Callback mode
        let out_cb: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let closed_flag: Arc<Mutex<bool>> = Arc::new(Mutex::new(false));
        let out_cb_w = Arc::clone(&out_cb);
        let closed_cb = Arc::clone(&closed_flag);
        let mut cb_enc = OggOpusEncoder::new_callbacks(
            move |chunk| {
                out_cb_w.lock().expect("lock").extend_from_slice(chunk);
                Ok(())
            },
            move || {
                *closed_cb.lock().expect("lock") = true;
                Ok(())
            },
            &tags,
            48_000,
            2,
            0,
        )
        .expect("new_callbacks");
        cb_enc.write_float(&pcm_f, 19_200).expect("write");
        cb_enc.drain_callbacks().expect("drain_callbacks");
        assert!(*closed_flag.lock().expect("lock"));
        let of_cb =
            OggOpusFile::open_reader(Cursor::new(out_cb.lock().expect("lock").clone())).expect("open");
        assert_eq!(of_cb.pcm_total(None).expect("tot"), 19_200);
    }

    #[test]
    fn test_multirate_resampling_and_all_5_families_c_interop() {
        let tmp = TempDirGuard::new("rates_and_families");
        let tags = OpusTags::new("multirate-test");

        // Direct resampler sanity (oversampled path den_rate > 1024 at 48001 Hz)
        let mut r_odd = SincResampler::new(1, 48_001, 48_000).expect("48001 resampler");
        let odd_in = gen_sine_interleaved(4_800, 1, 48_001, 1000.0, 0.5, 0);
        let mut odd_out = Vec::new();
        r_odd.process_interleaved(&odd_in, &mut odd_out).expect("proc");
        r_odd.flush_with_tail(&[], &mut odd_out).expect("flush");
        assert!(odd_out.len() >= 4_790);

        // Multi-rate encoding -> C opusinfo exit 0 + exact duration + SNR
        for &rate in &[8_000u32, 16_000, 44_100, 96_000] {
            let in_frames = (rate / 2) as usize; // exact 0.5 s -> 24,000 frames @ 48 kHz
            let pcm = gen_sine_interleaved(in_frames, 2, rate, 1000.0, 0.45, 0);
            let mut enc =
                OggOpusEncoder::new_writer(Vec::<u8>::new(), &tags, rate, 2, 0).expect("enc rate");
            enc.write_float(&pcm, in_frames).expect("write");
            let ogg = enc.drain().expect("drain");

            let opus_p = tmp.join(&format!("rate_{rate}.opus"));
            fs::write(&opus_p, &ogg).expect("write file");
            let _ = run_opusinfo(&opus_p);

            let mut of = OggOpusFile::open_reader(Cursor::new(ogg)).expect("open");
            assert_eq!(of.head(None).expect("head").input_sample_rate, rate);
            assert_eq!(of.pcm_total(None).expect("tot"), 24_000);
            let dec = decode_all_float(&mut of);
            assert_eq!(dec.len() / 2, 24_000);
            let reference = gen_sine_interleaved(24_000, 2, 48_000, 1000.0, 0.45, 0);
            let snr = compute_snr_db(&reference[4800..19_200], &dec[4800..19_200]);
            let min_snr = if rate == 8_000 { 14.0 } else { 20.0 };
            assert!(
                snr >= min_snr,
                "Resampled {rate} Hz SNR too low: {snr:.2} dB (< {min_snr:.1} dB)"
            );
        }

        // All 5 mapping families (0, 1, 2, 3, 255) -> C opusinfo exit 0
        // System opusdec (opus-tools 0.2 / libopusfile 0.12) decodes Families 0 and 1;
        // Rust OggOpusFile decodes Families 0, 1, 2, and 3 (RFC 8486 Ambisonics + Projection).
        let family_cases: &[(u8, u8, &str)] = &[
            (0, 1, "fam0_mono"),
            (0, 2, "fam0_stereo"),
            (1, 6, "fam1_51"),
            (1, 8, "fam1_71"),
            (2, 4, "fam2_ambix4"),
            (3, 4, "fam3_proj4"),
            (3, 9, "fam3_proj9"),
            (255, 6, "fam255_disc6"),
        ];
        for &(fam, ch, name) in family_cases {
            let pcm = gen_sine_interleaved(9_600, usize::from(ch), 48_000, 440.0, 0.25, 0);
            let mut enc =
                OggOpusEncoder::new_writer(Vec::<u8>::new(), &tags, 48_000, ch, fam).expect(name);
            enc.write_float(&pcm, 9_600).expect("write");
            let ogg = enc.drain().expect("drain");

            let opus_p = tmp.join(&format!("{name}.opus"));
            fs::write(&opus_p, &ogg).expect("write");
            let _ = run_opusinfo(&opus_p);

            if fam <= 1 {
                let wav_p = tmp.join(&format!("{name}.wav"));
                let (_, dec_ch, dec_c) = run_opusdec_f32(&opus_p, &wav_p);
                assert_eq!(dec_ch, u16::from(ch));
                assert_eq!(dec_c.len() / usize::from(ch), 9_600);
            }

            if fam != 255 {
                let mut of = OggOpusFile::open_reader(Cursor::new(ogg)).expect("rust open");
                let dec = decode_all_float(&mut of);
                assert_eq!(dec.len() / usize::from(ch), 9_600);
                // Verify W / channel 0 waveform fidelity (correlation >= 0.85)
                let stride = usize::from(ch);
                let ref_ch0: Vec<f32> = pcm[2400 * stride..7200 * stride]
                    .iter()
                    .step_by(stride)
                    .copied()
                    .collect();
                let dec_ch0: Vec<f32> = dec[2400 * stride..7200 * stride]
                    .iter()
                    .step_by(stride)
                    .copied()
                    .collect();
                let (corr, _) = compute_corr_and_rms(&ref_ch0, &dec_ch0);
                assert!(
                    corr >= 0.85,
                    "{name}: channel 0 correlation too low: {corr:.4}"
                );
            }
        }
    }

    #[test]
    fn test_hard_cbr_all_9_framesizes_max_delay_padding_ctls_and_toolate() {
        let tmp = TempDirGuard::new("ctls");
        let tags = OpusTags::new("ctl-test");
        let pcm = gen_sine_interleaved(28_800, 2, 48_000, 440.0, 0.35, 0);

        // 1) Hard-CBR constant packet sizes + opusinfo `(hard-CBR)` + comment padding 2048
        let mut enc_cbr =
            OggOpusEncoder::new_writer(Vec::<u8>::new(), &tags, 48_000, 2, 0).expect("cbr");
        enc_cbr.ctl(OpeCtl::SetBitrate(64_000)).expect("br");
        enc_cbr.ctl(OpeCtl::SetVbr(0)).expect("hard-cbr");
        enc_cbr.ctl(OpeCtl::SetCommentPadding(2048)).expect("pad");
        enc_cbr.ctl(OpeCtl::SetSerialno(9999)).expect("serial");
        assert_eq!(enc_cbr.ctl(OpeCtl::GetSerialno).expect("get s"), 9999);
        assert_eq!(enc_cbr.ctl(OpeCtl::GetCommentPadding).expect("get p"), 2048);
        assert_eq!(enc_cbr.ctl(OpeCtl::GetNbStreams).expect("ns"), 1);
        assert_eq!(enc_cbr.ctl(OpeCtl::GetNbCoupledStreams).expect("nc"), 1);

        // TooLate after flush_header()
        enc_cbr.flush_header().expect("flush_header");
        assert!(matches!(
            enc_cbr.ctl(OpeCtl::SetSerialno(1234)),
            Err(OggOpusError::TooLate)
        ));
        assert!(matches!(
            enc_cbr.ctl(OpeCtl::SetCommentPadding(64)),
            Err(OggOpusError::TooLate)
        ));
        assert!(matches!(
            enc_cbr.ctl(OpeCtl::SetHeaderGain(100)),
            Err(OggOpusError::TooLate)
        ));
        assert!(matches!(
            enc_cbr.ctl(OpeCtl::SetApplication(OPUS_APPLICATION_AUDIO)),
            Err(OggOpusError::TooLate)
        ));

        let pkt_lens: Arc<Mutex<Vec<usize>>> = Arc::new(Mutex::new(Vec::new()));
        let pkt_lens_cb = Arc::clone(&pkt_lens);
        enc_cbr.set_packet_callback(move |pkt, _, is_hdr| {
            if !is_hdr {
                pkt_lens_cb.lock().expect("lock").push(pkt.len());
            }
        });
        enc_cbr.write_float(&pcm, 28_800).expect("w");
        let ogg_cbr = enc_cbr.drain().expect("d");
        let lens = pkt_lens.lock().expect("lock").clone();
        assert!(lens.len() >= 10);
        let first_len = lens[0];
        for &l in &lens[..lens.len() - 1] {
            assert_eq!(l, first_len, "hard-CBR non-final packets must have equal size");
        }
        let cbr_path = tmp.join("cbr.opus");
        fs::write(&cbr_path, &ogg_cbr).expect("write cbr");
        let info_cbr = run_opusinfo(&cbr_path);
        assert!(
            info_cbr.contains("hard-CBR"),
            "opusinfo should detect hard-CBR:\n{info_cbr}"
        );

        // 2) All 9 Opus frame durations (2.5..=120 ms)
        let frame_cases = [
            (OPUS_FRAMESIZE_2_5_MS, 120usize),
            (OPUS_FRAMESIZE_5_MS, 240),
            (OPUS_FRAMESIZE_10_MS, 480),
            (OPUS_FRAMESIZE_20_MS, 960),
            (OPUS_FRAMESIZE_40_MS, 1920),
            (OPUS_FRAMESIZE_60_MS, 2880),
            (OPUS_FRAMESIZE_80_MS, 3840),
            (OPUS_FRAMESIZE_100_MS, 4800),
            (OPUS_FRAMESIZE_120_MS, 5760),
        ];
        for (ctl_val, expected_samples) in frame_cases {
            let mut enc =
                OggOpusEncoder::new_writer(Vec::<u8>::new(), &tags, 48_000, 2, 0).expect("enc");
            enc.ctl(OpeCtl::SetExpertFrameDuration(ctl_val))
                .expect("set framesize");
            assert_eq!(
                enc.ctl(OpeCtl::GetExpertFrameDuration).expect("get fs"),
                ctl_val
            );
            let saw_samples: Arc<Mutex<Vec<usize>>> = Arc::new(Mutex::new(Vec::new()));
            let saw_cb = Arc::clone(&saw_samples);
            enc.set_packet_callback(move |pkt, _, is_hdr| {
                if !is_hdr {
                    let n = opus_packet_get_nb_samples(pkt, pkt.len(), 48_000).expect("nb_samples");
                    saw_cb.lock().expect("lock").push(n);
                }
            });
            enc.write_float(&pcm, 28_800).expect("w");
            let ogg = enc.drain().expect("d");
            let durations = saw_samples.lock().expect("lock").clone();
            assert!(!durations.is_empty());
            for &d in &durations {
                assert_eq!(d, expected_samples, "packet duration mismatch for ctl {ctl_val}");
            }
            let of = OggOpusFile::open_reader(Cursor::new(ogg)).expect("open");
            assert_eq!(of.pcm_total(None).expect("tot"), 28_800);
        }

        // 3) max_ogg_delay = 4800 (100 ms) & max_ogg_delay = 0 (1 packet/page) + ctl_int per-stream
        let mut enc_md =
            OggOpusEncoder::new_writer(Vec::<u8>::new(), &tags, 48_000, 6, 1).expect("5.1");
        enc_md.ctl_int(None, 14002, 4_800).expect("max delay 4800");
        enc_md.ctl_int(None, 4016, 1).expect("dtx");
        enc_md.ctl_int(Some(0), 4010, 5).expect("stream 0 complexity 5");
        enc_md.ctl_int(Some(3), 4002, 16_000).expect("stream 3 bitrate 16k");
        let pcm51 = gen_sine_interleaved(28_800, 6, 48_000, 440.0, 0.25, 0);
        enc_md.write_float(&pcm51, 28_800).expect("w51");
        let ogg_md = enc_md.drain().expect("d51");
        let pages_md = extract_all_pages(&ogg_md);
        let mut prev_gp = 0i64;
        for p in pages_md.iter().skip(2) {
            if p.granule_position >= 0 {
                assert!(
                    p.granule_position - prev_gp <= 6_720,
                    "max_ogg_delay exceeded: delta={}",
                    p.granule_position - prev_gp
                );
                prev_gp = p.granule_position;
            }
        }
    }

    #[test]
    fn test_m5c_raw_seek_extreme_granule_no_underflow() {
        let head = OpusHead {
            version: 1,
            channels: 2,
            pre_skip: 2_000,
            input_sample_rate: 48_000,
            output_gain: 0,
            mapping_family: 0,
            mapping: ChannelMapping::Family0,
        };
        let tags = OpusTags::new("raw-seek-repro");
        let pkt20ms = vec![0xFC, 0xFF, 0xFE];

        // Reproducer 1 (Bug 1): pre_skip=2000, Page 2 gp=i64::MAX, Page 3 (EOS) gp=0.
        // Previously `0i64 - (i64::MAX - 960) - 2000` panicked in debug / wrapped in release.
        let stream = build_synthetic_ogg_opus(
            42,
            &head,
            &tags,
            &[
                (vec![pkt20ms.clone()], i64::MAX, false),
                (vec![pkt20ms.clone()], 0, true),
            ],
            false,
        );
        let pages = extract_all_pages(&stream);
        assert_eq!(pages.len(), 4);
        let p3_offset = (pages[0].total_size() + pages[1].total_size() + pages[2].total_size()) as u64;

        let mut of = OggOpusFile::open_reader(Cursor::new(&stream)).expect("open crafted stream");
        of.raw_seek(p3_offset).expect("raw_seek must not panic or underflow");
        assert_eq!(of.pcm_tell(), 0);

        // Extreme pcm_seek boundary check on the same extreme-granule stream:
        // `pcm_start + pre_skip > i64::MAX` returns `Err(BadTimestamp)` without panicking,
        // and out-of-range targets (`i64::MIN`, `i64::MAX`, `-1`) return `Err(InvalidArgument)`.
        assert!(matches!(of.pcm_seek(-1), Err(OggOpusError::InvalidArgument)));
        assert!(matches!(
            of.pcm_seek(i64::MIN),
            Err(OggOpusError::InvalidArgument)
        ));
        assert!(matches!(
            of.pcm_seek(i64::MAX),
            Err(OggOpusError::InvalidArgument)
        ));
        assert!(matches!(
            of.pcm_seek(0),
            Err(OggOpusError::BadTimestamp)
        ));

        // Reproducer 2: raw_seek landing on an early audio page with gp < pcm_start + pre_skip
        // must preserve the remaining pre-skip rather than resetting it to 0.
        let pkt_real = encode_single_raw_opus_packet(&vec![0.0f32; 960 * 2], 2);
        let stream_early = build_synthetic_ogg_opus(
            43,
            &head,
            &tags,
            &[
                (vec![pkt_real.clone()], 960, false),
                (vec![pkt_real.clone(), pkt_real.clone()], 2_880, false),
                (vec![pkt_real], 3_840, true),
            ],
            false,
        );
        let pages_early = extract_all_pages(&stream_early);
        assert_eq!(pages_early.len(), 5);
        let p1_mid = (pages_early[0].total_size() + 1) as u64;
        let mut of_early = OggOpusFile::open_reader(Cursor::new(&stream_early)).expect("open early");
        assert_eq!(of_early.pcm_total(None).expect("tot"), 3_840 - 2_000);
        // raw_seek(data_offset + 1) skips Page 2 (gp=960) and syncs onto Page 3 (gp=2880) -> local_pcm = 880.
        let p2_start = (pages_early[0].total_size() + pages_early[1].total_size()) as u64;
        of_early.raw_seek(p2_start + 1).expect("raw_seek p2+1");
        assert_eq!(of_early.pcm_tell(), 2_880 - 2_000);
        let rem = decode_all_float(&mut of_early);
        assert_eq!(rem.len() / 2, 3_840 - 2_880);
        // Seeking before data_offset clamps to data_offset with full pre_skip intact.
        of_early.raw_seek(p1_mid).expect("raw_seek p1_mid");
        assert_eq!(of_early.pcm_tell(), 0);
        let full = decode_all_float(&mut of_early);
        assert_eq!(full.len() / 2, 3_840 - 2_000);

        // Land directly on Page 3 (gp = 1920 < pre_skip = 2000): remaining_pre_skip must be 80.
        let stream_early2 = build_synthetic_ogg_opus(
            44,
            &head,
            &tags,
            &[
                (vec![pkt20ms.clone()], 960, false),
                (vec![pkt20ms.clone()], 1_920, false),
                (vec![pkt20ms.clone(), pkt20ms], 3_840, true),
            ],
            false,
        );
        let pages_early2 = extract_all_pages(&stream_early2);
        let p2_start2 = (pages_early2[0].total_size() + pages_early2[1].total_size()) as u64;
        let mut of_early2 =
            OggOpusFile::open_reader(Cursor::new(&stream_early2)).expect("open early2");
        of_early2.raw_seek(p2_start2 + 1).expect("raw_seek p3");
        assert_eq!(of_early2.pcm_tell(), 0);
        let emitted = decode_all_float(&mut of_early2);
        assert_eq!(emitted.len() / 2, 3_840 - 2_000);
    }

    #[test]
    fn test_m5c_fill_pcm_buf_oom_amplification_guard() {
        // Test both 16-channel (order 3) and 227-channel (order 14 + non-diegetic stereo)
        // Family 2 streams with a tiny single audio page holding 255 bogus [0xFB, 0x06] packets
        // whose TOC claims 120 ms (5,760 samples) each (~1.33 GB naive allocation for 227ch).
        for ch in [16u8, 227u8] {
            let head = OpusHead {
                version: 1,
                channels: ch,
                pre_skip: 0,
                input_sample_rate: 48_000,
                output_gain: 0,
                mapping_family: 2,
                mapping: ChannelMapping::Family2 {
                    stream_count: ch,
                    coupled_count: 0,
                    mapping: (0..ch).collect(),
                },
            };
            let tags = OpusTags::new("anti-oom-repro");
            let bogus_pkts = vec![vec![0xFB, 0x06]; 255];
            let stream = build_synthetic_ogg_opus(
                99 + u32::from(ch),
                &head,
                &tags,
                &[(bogus_pkts, 255 * 5_760, true)],
                false,
            );
            assert!(
                stream.len() < 2_048,
                "crafted amplification stream should stay compact: {} bytes",
                stream.len()
            );

            let mut of =
                OggOpusFile::open_reader(Cursor::new(&stream)).expect("open crafted family2");
            let mut out = vec![0.0f32; usize::from(ch) * 960];
            let res = of.read_float(&mut out);
            assert!(
                matches!(res, Err(OggOpusError::Opus(_))),
                "crafted bogus 255-packet {ch}ch page must fail cleanly on packet 0, got {res:?}"
            );
        }
    }

    #[test]
    fn test_m5c_encoder_write_float_non_finite_sanitized() {
        for sample_rate in [48_000u32, 44_100u32] {
            let frames = (sample_rate as usize) / 2; // 0.5 s
            let mut pcm = gen_sine_interleaved(frames, 2, sample_rate, 440.0, 0.3, 0);
            // Inject NaN, +Inf, -Inf, and extreme finite f32::MAX / f32::MIN at start, middle, and end.
            pcm[0] = f32::NAN;
            pcm[1] = f32::INFINITY;
            pcm[2] = f32::MAX;
            pcm[3] = f32::MIN;
            let mid = (frames / 2) * 2;
            pcm[mid] = f32::NEG_INFINITY;
            pcm[mid + 1] = f32::NAN;
            let last = pcm.len() - 2;
            pcm[last] = f32::INFINITY;
            pcm[last + 1] = f32::NEG_INFINITY;

            let tags = OpusTags::new("non-finite-repro");
            let mut enc = OggOpusEncoder::new_writer(Vec::<u8>::new(), &tags, sample_rate, 2, 0)
                .expect("enc");
            enc.write_float(&pcm, frames)
                .expect("write_float must sanitize non-finite samples without panic");
            let ogg = enc.drain().expect("drain");

            let mut of = OggOpusFile::open_reader(Cursor::new(ogg)).expect("open");
            let expected_frames = of.pcm_total(None).expect("pcm_total") as usize;
            assert!(expected_frames > 0);
            let decoded = decode_all_float(&mut of);
            assert_eq!(decoded.len(), expected_frames * 2);
            assert!(
                decoded.iter().all(|s| s.is_finite()),
                "all decoded samples at {sample_rate} Hz must be finite"
            );
        }
    }

    #[test]
    fn test_m5c_seek_preroll_ignores_packet_loss_and_ranges() {
        let frames = 96_000usize; // 2.0 s stereo
        let pcm = gen_sine_interleaved(frames, 2, 48_000, 440.0, 0.35, 0);
        let tags = OpusTags::new("seek-preroll-isolation");
        let mut enc = OggOpusEncoder::new_writer(Vec::<u8>::new(), &tags, 48_000, 2, 0).expect("e");
        enc.ctl(OpeCtl::SetBitrate(96_000)).expect("br");
        // Use 100 ms Ogg pages so pcm_seek exercises multi-page pre-roll and subsequent pages
        // are decoded immediately during post-seek reads.
        enc.ctl(OpeCtl::SetMuxingDelay(4_800)).expect("delay");
        enc.write_float(&pcm, frames).expect("w");
        let ogg = enc.drain().expect("d");

        // Reference sequential decode without packet loss.
        let mut of_ref = OggOpusFile::open_reader(Cursor::new(&ogg)).expect("open ref");
        let ref_pcm = decode_all_float(&mut of_ref);
        assert_eq!(ref_pcm.len(), frames * 2);

        // Seekable decoder with 100% simulated packet loss AND packet range recording enabled.
        // Because loss is 100%, any failure to isolate pre-roll would drop every pre-roll packet.
        let mut of = OggOpusFile::open_reader(Cursor::new(&ogg)).expect("open seek");
        of.set_packet_loss_perc(100);
        of.set_packet_loss_seed(0x1234_5678_9ABC_DEF0);
        of.set_record_packet_ranges(true);

        let target = 48_000usize;
        of.pcm_seek(target as i64).expect("pcm_seek");
        assert!(
            of.take_packet_ranges().is_empty(),
            "pcm_seek pre-roll must not pollute packet_ranges"
        );

        // Disable packet loss after seeking to verify pre-roll itself converged cleanly
        // without dropping packets during pcm_seek, and read past the buffered page so
        // normal post-seek decoding records packet_ranges.
        of.set_packet_loss_perc(0);
        let mut chunk = vec![0.0f32; 4_800 * 2];
        let mut got = Vec::new();
        while got.len() < 14_400 * 2 {
            let n = of.read_float(&mut chunk).expect("read after seek");
            assert!(n > 0);
            let need = (14_400 * 2 - got.len()).min(n * 2);
            got.extend_from_slice(&chunk[..need]);
        }
        let snr = compute_snr_db(&ref_pcm[target * 2..(target + 4_800) * 2], &got[..4_800 * 2]);
        assert!(
            snr >= 35.0,
            "seek pre-roll convergence degraded under packet_loss_perc=100: SNR={snr:.2} dB"
        );
        assert!(
            !of.take_packet_ranges().is_empty(),
            "normal post-seek decode must still record packet ranges"
        );

        // Also verify raw_seek does not pollute packet_ranges.
        of.set_packet_loss_perc(100);
        let mid_byte = (ogg.len() / 2) as u64;
        of.raw_seek(mid_byte).expect("raw_seek");
        assert!(
            of.take_packet_ranges().is_empty(),
            "raw_seek sync decode must not pollute packet_ranges"
        );
    }
}

