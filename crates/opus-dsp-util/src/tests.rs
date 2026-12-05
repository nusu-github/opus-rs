//! Comprehensive unit tests for all verified and runtime modules of `opus-dsp-util`.

use std::io::Cursor;

use crate::*;

// ---------------------------------------------------------------------------
// 1. Permutation Matrices & Bijection Tests
// ---------------------------------------------------------------------------

#[test]
fn test_wav_permute_bijection_all_channels() {
    for ch in 1..=8 {
        let fwd = wav_permute_matrix(ch).expect("valid channel count");
        let inv = wav_permute_inverse(ch).expect("valid channel count");
        assert_eq!(fwd.len(), ch);
        assert_eq!(inv.len(), ch);
        for i in 0..ch {
            assert_eq!(wav_permute_index(ch, i).unwrap(), fwd[i]);
            assert_eq!(wav_permute_inv_index(ch, i).unwrap(), inv[i]);
            assert_eq!(inv[fwd[i]], i);
            assert_eq!(fwd[inv[i]], i);
        }
    }
    // 6, 7, 8 channels are non-involutions (fwd != inv)
    assert_ne!(wav_permute_matrix(6).unwrap(), wav_permute_inverse(6).unwrap());
    assert_ne!(wav_permute_matrix(7).unwrap(), wav_permute_inverse(7).unwrap());
    assert_ne!(wav_permute_matrix(8).unwrap(), wav_permute_inverse(8).unwrap());
    assert!(wav_permute_matrix(0).is_err());
    assert!(wav_permute_matrix(9).is_err());
}

#[test]
fn test_wav_permute_interleaved_roundtrip_and_adjust_mapping() {
    for ch in 1..=8 {
        let wav_in: Vec<f32> = (0..(ch * 4)).map(|i| (i + 1) as f32).collect();
        let mut vorbis = vec![0.0f32; wav_in.len()];
        let mut wav_out = vec![0.0f32; wav_in.len()];
        let n1 = permute_wav_to_vorbis_interleaved(ch, &wav_in, &mut vorbis).unwrap();
        let n2 = permute_vorbis_to_wav_interleaved(ch, &vorbis, &mut wav_out).unwrap();
        assert_eq!(n1, 4);
        assert_eq!(n2, 4);
        assert_eq!(wav_in, wav_out);

        let mut map: Vec<u8> = (0..ch as u8).collect();
        adjust_wav_mapping(1, ch, &mut map);
        let inv = wav_permute_inverse(ch).unwrap();
        for i in 0..ch {
            assert_eq!(map[i] as usize, inv[i]);
        }
    }
    // AIFF matrix
    for ch in 1..=6 {
        let m = aiff_permute_matrix(ch).unwrap();
        assert_eq!(m.len(), ch);
        for i in 0..ch {
            assert_eq!(m[m[i]], i);
        }
    }
    assert!(aiff_permute_matrix(7).is_err());
}

// ---------------------------------------------------------------------------
// 2. Container Helpers & Format Detection
// ---------------------------------------------------------------------------

#[test]
fn test_container_helpers_and_detect_format() {
    assert_eq!(riff_padded_chunk_size(0), Some(0));
    assert_eq!(riff_padded_chunk_size(5), Some(6));
    assert_eq!(riff_padded_chunk_size(6), Some(6));
    assert_eq!(riff_padded_chunk_size(u64::MAX), None);

    assert!(!wav_data_length_plausible(0xFFFF_FFFF, 2, 2));
    assert!(!wav_data_length_plausible(0x7FFF_FFFF, 2, 2));
    assert!(!wav_data_length_plausible(16, 2, 2));
    assert!(wav_data_length_plausible(48_000 * 4, 2, 2));
    assert!(!wav_data_length_plausible(1000, 0, 2));

    assert_eq!(wav_channel_mask(1, 6), 0x003F);
    assert_eq!(wav_channel_mask(1, 8), 0x063F);
    assert_eq!(wav_channel_mask(1, 9), 0);
    assert_eq!(wav_channel_mask(255, 6), 0);

    let mut ds64_bytes = Vec::new();
    ds64_bytes.extend_from_slice(&1_000_000u64.to_le_bytes());
    ds64_bytes.extend_from_slice(&999_000u64.to_le_bytes());
    ds64_bytes.extend_from_slice(&249_750u64.to_le_bytes());
    ds64_bytes.extend_from_slice(&0u32.to_le_bytes());
    let ds64 = parse_ds64_header(&ds64_bytes).unwrap();
    assert_eq!(ds64.riff_size, 1_000_000);
    assert_eq!(ds64.data_size, 999_000);
    assert_eq!(ds64.sample_count, 249_750);
    assert_eq!(ds64.table_length, 0);
    assert!(parse_ds64_header(&ds64_bytes[..27]).is_err());

    assert_eq!(detect_format(b"RIFF\x24\x00\x00\x00WAVE"), DetectedFormat::Wav);
    assert_eq!(detect_format(b"RF64\xff\xff\xff\xffWAVE"), DetectedFormat::Rf64);
    assert_eq!(detect_format(b"FORM\x00\x00\x00\x10AIFF"), DetectedFormat::Aiff);
    assert_eq!(detect_format(b"FORM\x00\x00\x00\x10AIFC"), DetectedFormat::Aifc);
    assert_eq!(detect_format(b"fLaC"), DetectedFormat::Flac);
    let mut ogg_flac = vec![0u8; 33];
    ogg_flac[0..4].copy_from_slice(b"OggS");
    ogg_flac[26] = 1;
    ogg_flac[28..33].copy_from_slice(b"\x7fFLAC");
    assert_eq!(detect_format(&ogg_flac), DetectedFormat::OggFlac);
    assert_eq!(detect_format(b"ab"), DetectedFormat::Unknown);
}

// ---------------------------------------------------------------------------
// 3. ReplayGain -> EBU R128 Q7.8 Conversion
// ---------------------------------------------------------------------------

#[test]
fn test_r128_conversion_all_e2e_contracts() {
    assert_eq!(clamp_q78_i64(-100_000), i16::MIN);
    assert_eq!(clamp_q78_i64(100_000), i16::MAX);
    assert_eq!(clamp_q78_i64(-2816), -2816);
    assert_eq!(replaygain_q8_to_r128_q78(-6 * 256, -18 * 256), -11 * 256);
    assert_eq!(replaygain_q8_to_r128_q78(200 * 256, -18 * 256), i16::MAX);

    // T1-F22-07: both album & track present
    let t1 = convert_replaygain_tags(&[
        ("REPLAYGAIN_TRACK_GAIN", "-6.00 dB"),
        ("REPLAYGAIN_ALBUM_GAIN", "-3.50 dB"),
    ]);
    assert_eq!(t1.header_gain, -2176);
    assert_eq!(t1.r128_track_gain, Some(-640));
    assert_eq!(t1.header_gain + t1.r128_track_gain.unwrap(), -2816);
    assert_eq!(ReplayGainConversion::format_r128_value(384), "384");
    assert_eq!(ReplayGainConversion::format_r128_value(-640), "-640");

    // T2-F22-07: +200 dB overflow clamping + malformed album ignored
    let t2 = convert_replaygain_tags(&[
        ("REPLAYGAIN_TRACK_GAIN", "+200.0 dB"),
        ("REPLAYGAIN_ALBUM_GAIN", "not_a_number"),
    ]);
    assert_eq!(t2.header_gain, i16::MAX);
    assert_eq!(t2.r128_track_gain, None);

    // T3-05: track gain only -> -6 dB - 5 dB = -11 dB = -2816
    let t3 = convert_replaygain_tags(&[("REPLAYGAIN_TRACK_GAIN", "-6.00 dB")]);
    assert_eq!(t3.header_gain, -2816);
    assert_eq!(t3.r128_track_gain, None);

    // T4-10: track gain -2.00 dB -> -7.00 dB = -1792
    let t4 = convert_replaygain_tags(&[("REPLAYGAIN_TRACK_GAIN", "-2.00 dB")]);
    assert_eq!(t4.header_gain, -1792);
    assert_eq!(t4.r128_track_gain, None);

    assert!(parse_replaygain_db("not_a_number").is_none());
    assert!(parse_replaygain_db("NaN").is_none());
    assert!(parse_replaygain_db("inf").is_none());
    assert!(parse_replaygain_db("").is_none());
    assert!(is_replaygain_tag_key("replaygain_track_gain"));
    assert!(!is_replaygain_tag_key("TITLE"));
}

// ---------------------------------------------------------------------------
// 4. FLAC Framing Primitives (CRC-8, CRC-16, UTF-8, STREAMINFO)
// ---------------------------------------------------------------------------

#[test]
fn test_flac_crc_utf8_streaminfo() {
    assert_eq!(flac_crc8(b"123456789"), 0xF4);
    assert_eq!(flac_crc16(b"123456789"), 0xFEE8);

    // UTF-8 coded numbers (1..7 bytes)
    assert_eq!(decode_flac_utf8(&[0x00], false).unwrap(), (0, 1));
    assert_eq!(decode_flac_utf8(&[0x7F], false).unwrap(), (127, 1));
    assert_eq!(decode_flac_utf8(&[0xC2, 0x80], false).unwrap(), (128, 2));
    assert_eq!(
        decode_flac_utf8(&[0xFE, 0xBF, 0xBF, 0xBF, 0xBF, 0xBF, 0xBF], true).unwrap(),
        ((1u64 << 36) - 1, 7)
    );
    assert!(decode_flac_utf8(&[0xFE, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80], false).is_err());
    assert!(decode_flac_utf8(&[], true).is_err());
    assert!(decode_flac_utf8(&[0x80], true).is_err());
    assert!(decode_flac_utf8(&[0xC2, 0x00], true).is_err());

    let mut si = [0u8; 34];
    si[0..2].copy_from_slice(&1152u16.to_be_bytes());
    si[2..4].copy_from_slice(&4096u16.to_be_bytes());
    let packed: u64 = (48_000u64 << 44) | (1u64 << 41) | (15u64 << 36) | 96_000u64;
    si[10..18].copy_from_slice(&packed.to_be_bytes());
    let parsed = parse_flac_streaminfo(&si).unwrap();
    assert_eq!(parsed.min_blocksize, 1152);
    assert_eq!(parsed.max_blocksize, 4096);
    assert_eq!(parsed.sample_rate, 48_000);
    assert_eq!(parsed.channels, 2);
    assert_eq!(parsed.bits_per_sample, 16);
    assert_eq!(parsed.total_samples, 96_000);
    assert!(parse_flac_streaminfo(&si[..33]).is_err());
}

// ---------------------------------------------------------------------------
// 5. SincResampler Tests (Multi-rate SNR, Latency, Extreme Ratios, Sanitization)
// ---------------------------------------------------------------------------

#[test]
fn test_resampler_multi_rate_roundtrip_snr_and_duration() {
    for &rate in &[8000u32, 16000, 22050, 44100, 96000] {
        let frames = (rate / 2) as usize; // 0.5 s
        let mut src = Vec::with_capacity(frames);
        for i in 0..frames {
            let t = i as f64 / f64::from(rate);
            src.push((0.5 * (2.0 * core::f64::consts::PI * 1000.0 * t).sin()) as f32);
        }

        // rate -> 48000
        let mut up = SincResampler::new(1, rate, 48_000, 5).unwrap();
        up.skip_zeros();
        let mut mid = Vec::new();
        let mut out_chunk = vec![0.0f32; 512];
        let mut off = 0usize;
        while off < src.len() {
            let (consumed, written) = up.process_interleaved(&src[off..], &mut out_chunk).unwrap();
            mid.extend_from_slice(&out_chunk[..written]);
            off += consumed;
            if consumed == 0 && written == 0 {
                break;
            }
        }
        loop {
            let written = up.flush_interleaved(&mut out_chunk).unwrap();
            if written == 0 {
                break;
            }
            mid.extend_from_slice(&out_chunk[..written]);
        }

        // 48000 -> rate
        let mut down = SincResampler::new(1, 48_000, rate, 5).unwrap();
        down.skip_zeros();
        let mut dst = Vec::new();
        off = 0;
        while off < mid.len() {
            let (consumed, written) = down.process_interleaved(&mid[off..], &mut out_chunk).unwrap();
            dst.extend_from_slice(&out_chunk[..written]);
            off += consumed;
            if consumed == 0 && written == 0 {
                break;
            }
        }
        loop {
            let written = down.flush_interleaved(&mut out_chunk).unwrap();
            if written == 0 {
                break;
            }
            dst.extend_from_slice(&out_chunk[..written]);
        }

        let drift_s = (dst.len() as f64 - frames as f64).abs() / f64::from(rate);
        assert!(
            drift_s <= 0.005,
            "rate {rate}: duration drift {drift_s:.6}s > 5ms (got {} vs {})",
            dst.len(),
            frames
        );

        let edge = (rate / 20) as usize;
        let cmp_len = frames.min(dst.len());
        let mut sig_pow = 0.0f64;
        let mut err_pow = 0.0f64;
        for i in edge..(cmp_len - edge) {
            let s = f64::from(src[i]);
            let d = f64::from(dst[i]);
            sig_pow += s * s;
            err_pow += (s - d) * (s - d);
        }
        let snr_db = 10.0 * (sig_pow / err_pow.max(1e-20)).log10();
        assert!(
            snr_db >= 40.0,
            "rate {rate}: round-trip SNR too low: {snr_db:.2} dB"
        );
    }
}

#[test]
fn test_resampler_extreme_rates_and_sanitization() {
    // 100 Hz -> 48000 Hz (480x upsample)
    let mut r1 = SincResampler::new(1, 100, 48_000, 5).unwrap();
    r1.skip_zeros();
    let input_100 = [0.25f32; 20];
    let mut out = vec![0.0f32; 2048];
    let mut total_out = 0usize;
    let mut pos = 0usize;
    while pos < input_100.len() {
        let (c, w) = r1.process_interleaved(&input_100[pos..], &mut out).unwrap();
        assert!(out[..w].iter().all(|x| x.is_finite()));
        total_out += w;
        pos += c;
    }
    loop {
        let w = r1.flush_interleaved(&mut out).unwrap();
        if w == 0 {
            break;
        }
        assert!(out[..w].iter().all(|x| x.is_finite()));
        total_out += w;
    }
    assert_eq!(total_out, 9600);

    // 768000 Hz -> 48000 Hz (16x downsample)
    let mut r2 = SincResampler::new(1, 768_000, 48_000, 5).unwrap();
    r2.skip_zeros();
    let input_768k = vec![0.5f32; 15_360];
    let mut total_out2 = 0usize;
    let mut pos2 = 0usize;
    while pos2 < input_768k.len() {
        let (c, w) = r2.process_interleaved(&input_768k[pos2..], &mut out).unwrap();
        total_out2 += w;
        pos2 += c;
    }
    loop {
        let w = r2.flush_interleaved(&mut out).unwrap();
        if w == 0 {
            break;
        }
        total_out2 += w;
    }
    assert_eq!(total_out2, 960);

    // Non-finite sanitization & set_rate
    let mut r3 = SincResampler::new(2, 44_100, 48_000, 3).unwrap();
    let bad = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.5f32, 0.1, -0.1];
    let mut dst = vec![0.0f32; 64];
    let (_, w) = r3.process_interleaved(&bad, &mut dst).unwrap();
    assert!(dst[..w * 2].iter().all(|x| x.is_finite()));
    r3.set_rate(24_000, 48_000).unwrap();
    assert_eq!(r3.in_rate(), 24_000);
    assert_eq!(r3.out_rate(), 48_000);

    assert!(SincResampler::new(0, 48_000, 48_000, 5).is_err());
    assert!(SincResampler::new(1, 99, 48_000, 5).is_err());
    assert!(SincResampler::new(1, 768_001, 48_000, 5).is_err());
}

// ---------------------------------------------------------------------------
// 6. Downmixer Tests
// ---------------------------------------------------------------------------

#[test]
fn test_downmixer_surround_ambix_discrete_and_auto() {
    // Surround 2..=8ch -> stereo & mono L1-normalization
    for ch in 2..=8 {
        let dm_st = Downmixer::new(ch, DownmixMode::SurroundToStereo).unwrap();
        assert_eq!(dm_st.out_channels(), 2);
        let ones = vec![1.0f32; ch];
        let mut out = [0.0f32; 2];
        dm_st.process(&ones, &mut out).unwrap();
        assert!((out[0] - 1.0).abs() < 1e-5, "ch={ch} L sum={}", out[0]);
        assert!((out[1] - 1.0).abs() < 1e-5, "ch={ch} R sum={}", out[1]);

        let dm_mo = Downmixer::new(ch, DownmixMode::SurroundToMono).unwrap();
        let mut out_m = [0.0f32; 1];
        dm_mo.process(&ones, &mut out_m).unwrap();
        assert!((out_m[0] - 1.0).abs() < 1e-5, "ch={ch} M sum={}", out_m[0]);
    }

    // Ambix FOA (4ch) Y-only anti-correlation: L = +0.5*Y, R = -0.5*Y
    let ambix4 = Downmixer::new(4, DownmixMode::AmbixToStereo).unwrap();
    let y_only = [0.0f32, 0.8, 0.0, 0.0];
    let mut lr = [0.0f32; 2];
    ambix4.process(&y_only, &mut lr).unwrap();
    assert!((lr[0] - 0.4).abs() < 1e-6);
    assert!((lr[1] + 0.4).abs() < 1e-6);

    // Ambix C=3: W*(1/3) + L_nd*(2/3), W*(1/3) + R_nd*(2/3)
    let ambix3 = Downmixer::new(3, DownmixMode::AmbixToStereo).unwrap();
    ambix3.process(&[0.3, 0.6, -0.3], &mut lr).unwrap();
    assert!((lr[0] - (0.1 + 0.4)).abs() < 1e-6);
    assert!((lr[1] - (0.1 - 0.2)).abs() < 1e-6);

    // Invalid Ambix counts rejected
    for bad in [0usize, 2, 5, 7, 8, 10, 228] {
        assert!(Downmixer::new(bad, DownmixMode::AmbixToStereo).is_err());
    }

    // Discrete 4ch equal average
    let disc4 = Downmixer::new(4, DownmixMode::DiscreteToMono).unwrap();
    let mut mono = [0.0f32; 1];
    disc4.process(&[0.4, 0.8, 0.0, -0.4], &mut mono).unwrap();
    assert!((mono[0] - 0.2).abs() < 1e-6);

    // Auto-downmix policy
    assert_eq!(should_auto_downmix(6, 64_000), Some(2));
    assert_eq!(should_auto_downmix(6, 96_000), None);
    assert_eq!(should_auto_downmix(10, 80_000), Some(1));
    assert_eq!(should_auto_downmix(2, 16_000), None);

    // Mono -> stereo exact upmix
    let mut st = [0.0f32; 4];
    upmix_mono_to_stereo(&[0.25, -0.75], &mut st).unwrap();
    assert_eq!(st, [0.25, 0.25, -0.75, -0.75]);
}

// ---------------------------------------------------------------------------
// 7. NoiseShapedDither Tests (Active Dither, Silence Muting, Saturation)
// ---------------------------------------------------------------------------

#[test]
fn test_dither_active_silence_muting_and_saturation() {
    let mut dither = NoiseShapedDither::new(1, 48_000).unwrap();
    // Segment 1: -60 dBFS sine (4096 samples)
    let n = 4096usize;
    let mut tone = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f64 / 48_000.0;
        tone.push((0.001 * (2.0 * core::f64::consts::PI * 1000.0 * t).sin()) as f32);
    }
    let mut out_d = vec![0i16; n];
    let mut out_nd = vec![0i16; n];
    dither.dither_to_i16(&tone, &mut out_d).unwrap();
    quantize_i16_no_dither(&tone, &mut out_nd).unwrap();
    let diffs = out_d.iter().zip(&out_nd).filter(|(a, b)| a != b).count();
    assert!(diffs > 100, "dither should actively differ from no-dither, got {diffs}");

    // Segment 2: 2048 samples of exact silence -> tail must be exact 0!
    let silence = vec![0.0f32; 2048];
    let mut sil_out = vec![0i16; 2048];
    dither.dither_to_i16(&silence, &mut sil_out).unwrap();
    assert!(
        sil_out[256..].iter().all(|&s| s == 0),
        "tail of silence must be strictly zero"
    );

    // Segment 3: +6 dBFS overdrive + NaN/Inf -> strict saturation, zero wrap-around
    let hot = [1.9f32, -1.9, 100.0, -100.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.0];
    let mut hot_d = [0i16; 8];
    let mut hot_nd = [0i16; 8];
    dither.dither_to_i16(&hot, &mut hot_d).unwrap();
    quantize_i16_no_dither(&hot, &mut hot_nd).unwrap();
    assert_eq!(hot_d[0], i16::MAX);
    assert_eq!(hot_d[1], i16::MIN);
    assert_eq!(hot_nd[0], i16::MAX);
    assert_eq!(hot_nd[1], i16::MIN);
    assert_eq!(hot_nd[4], 0);
    assert_eq!(hot_nd[5], i16::MAX);
    assert_eq!(hot_nd[6], i16::MIN);
}

// ---------------------------------------------------------------------------
// 8. WAV / RF64 / WAVEFORMATEXTENSIBLE Reader & Writer Tests
// ---------------------------------------------------------------------------

#[test]
fn test_wav_writer_and_reader_all_modes() {
    // 1. Standard 2ch 16-bit PCM seekable backpatch
    let fmt2 = AudioFormat {
        sample_rate: 48_000,
        channels: 2,
        bits_per_sample: 16,
        total_samples: None,
    };
    let mut w = WavWriter::new(Cursor::new(Vec::new()), fmt2).unwrap();
    let pcm_i16 = [16384i16, -16384, 8192, -8192, 0, 0, 1000, -1000, 2000, -2000];
    w.write_i16(&pcm_i16).unwrap();
    let bytes = w.finalize_seekable().unwrap().into_inner();
    assert_eq!(&bytes[0..4], b"RIFF");
    assert_eq!(u32::from_le_bytes(bytes[16..20].try_into().unwrap()), 16);
    assert_eq!(u16::from_le_bytes(bytes[20..22].try_into().unwrap()), 1);
    assert_eq!(u32::from_le_bytes(bytes[40..44].try_into().unwrap()), 20);

    let mut r = WavReader::open(Cursor::new(bytes)).unwrap();
    assert!(!r.is_extensible());
    assert!(!r.is_float());
    let mut out = vec![0.0f32; 16];
    let frames = r.read_f32(&mut out).unwrap();
    assert_eq!(frames, 5);
    assert!((out[0] - 0.5).abs() < 1e-4);
    assert!((out[1] + 0.5).abs() < 1e-4);

    // 2. 6ch 5.1 WAVEFORMATEXTENSIBLE with Vorbis <-> WAV permutation
    let fmt6 = AudioFormat {
        sample_rate: 48_000,
        channels: 6,
        bits_per_sample: 16,
        total_samples: None,
    };
    let mut w6 = WavWriter::with_options(
        Cursor::new(Vec::new()),
        fmt6,
        WavWriterOptions {
            permute_from_vorbis: true,
            ..WavWriterOptions::default()
        },
    )
    .unwrap();
    // 5 frames in Vorbis order: [FL=0.1, FC=0.2, FR=0.3, RL=0.4, RR=0.5, LFE=0.6]
    let mut vorbis_frames = Vec::new();
    for _ in 0..5 {
        vorbis_frames.extend_from_slice(&[0.1f32, 0.2, 0.3, 0.4, 0.5, 0.6]);
    }
    w6.write_f32(&vorbis_frames).unwrap();
    let wav6_bytes = w6.finalize_seekable().unwrap().into_inner();
    assert_eq!(u32::from_le_bytes(wav6_bytes[16..20].try_into().unwrap()), 40);
    assert_eq!(u16::from_le_bytes(wav6_bytes[20..22].try_into().unwrap()), 0xFFFE);

    // Read back in WAV order: should be [FL, FR, FC, LFE, RL, RR]
    let mut r6_wav = WavReader::open(Cursor::new(&wav6_bytes)).unwrap();
    assert!(r6_wav.is_extensible());
    assert_eq!(r6_wav.channel_mask(), Some(0x003F));
    let mut f6 = vec![0.0f32; 6];
    assert_eq!(r6_wav.read_f32(&mut f6).unwrap(), 1);
    let expected_wav = [0.1f32, 0.3, 0.2, 0.6, 0.4, 0.5];
    for i in 0..6 {
        assert!((f6[i] - expected_wav[i]).abs() < 1e-3);
    }

    // Read back with permute_to_vorbis=true: matches original Vorbis order
    let mut r6_vorb = WavReader::open_with_options(
        Cursor::new(&wav6_bytes),
        WavReaderOptions {
            ignore_length: false,
            permute_to_vorbis: true,
        },
    )
    .unwrap();
    assert_eq!(r6_vorb.read_f32(&mut f6).unwrap(), 1);
    for i in 0..6 {
        assert!((f6[i] - vorbis_frames[i]).abs() < 1e-3);
    }

    // 3. Streaming non-seekable float WAV (0xFFFFFFFF sizes, WAVEFORMATEXTENSIBLE + IEEE GUID)
    let fmt_f = AudioFormat {
        sample_rate: 48_000,
        channels: 2,
        bits_per_sample: 32,
        total_samples: None,
    };
    let mut wf = WavWriter::new(Vec::new(), fmt_f).unwrap();
    wf.write_f32(&[0.25f32, -0.75, 1.5, -1.5]).unwrap();
    let stream_bytes = wf.into_inner().unwrap();
    assert_eq!(&stream_bytes[0..12], b"RIFF\xff\xff\xff\xffWAVE");
    assert_eq!(&stream_bytes[60..68], b"data\xff\xff\xff\xff");

    // Auto-implausible length fallback WITHOUT ignore_length!
    let mut rf = WavReader::open(Cursor::new(&stream_bytes)).unwrap();
    assert!(rf.is_float());
    assert!(rf.is_extensible());
    assert_eq!(rf.format().total_samples, None);
    let mut fout = vec![0.0f32; 8];
    assert_eq!(rf.read_f32(&mut fout).unwrap(), 2);
    assert_eq!(&fout[..4], &[0.25, -0.75, 1.5, -1.5]);
}

#[test]
fn test_wav_rf64_odd_chunk_and_malformed_rejections() {
    // RF64 + ds64 + odd-length JUNK chunk + fmt + data
    let mut rf64 = Vec::new();
    rf64.extend_from_slice(b"RF64");
    rf64.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    rf64.extend_from_slice(b"WAVE");
    rf64.extend_from_slice(b"ds64");
    rf64.extend_from_slice(&28u32.to_le_bytes());
    rf64.extend_from_slice(&1000u64.to_le_bytes()); // riff_size
    rf64.extend_from_slice(&8u64.to_le_bytes()); // data_size (2 stereo 16-bit frames)
    rf64.extend_from_slice(&2u64.to_le_bytes()); // sample_count
    rf64.extend_from_slice(&0u32.to_le_bytes());
    // Odd-length JUNK chunk (5 bytes + 1 pad byte)
    rf64.extend_from_slice(b"JUNK");
    rf64.extend_from_slice(&5u32.to_le_bytes());
    rf64.extend_from_slice(b"12345\x00");
    // fmt chunk (16-bit stereo 48kHz)
    rf64.extend_from_slice(b"fmt ");
    rf64.extend_from_slice(&16u32.to_le_bytes());
    rf64.extend_from_slice(&1u16.to_le_bytes());
    rf64.extend_from_slice(&2u16.to_le_bytes());
    rf64.extend_from_slice(&48_000u32.to_le_bytes());
    rf64.extend_from_slice(&(48_000u32 * 4).to_le_bytes());
    rf64.extend_from_slice(&4u16.to_le_bytes());
    rf64.extend_from_slice(&16u16.to_le_bytes());
    // data chunk with 0xFFFFFFFF -> resolved via ds64.data_size = 8
    rf64.extend_from_slice(b"data");
    rf64.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    rf64.extend_from_slice(&16384i16.to_le_bytes());
    rf64.extend_from_slice(&(-16384i16).to_le_bytes());
    rf64.extend_from_slice(&8192i16.to_le_bytes());
    rf64.extend_from_slice(&(-8192i16).to_le_bytes());
    rf64.extend_from_slice(b"TRAILING_GARBAGE_IGNORED");

    let mut r = WavReader::open(Cursor::new(rf64)).unwrap();
    assert_eq!(r.format().total_samples, Some(2));
    let mut buf = [0.0f32; 8];
    assert_eq!(r.read_f32(&mut buf).unwrap(), 2);
    assert_eq!(r.read_f32(&mut buf).unwrap(), 0); // stopped cleanly at ds64.data_size!

    // Reject malformed inputs
    assert!(WavReader::open(Cursor::new(b"RIFF\x24\x00\x00\x00WAVE")).is_err());
    assert!(WavReader::open(Cursor::new(b"RIFF\x24\x00\x00\x00WAVEfmt \x10\x00\x00\x00\x01\x00")).is_err());
    // Unsupported tag 0x0055
    let mut mp3_wav = Vec::new();
    mp3_wav.extend_from_slice(b"RIFF\x24\x00\x00\x00WAVEfmt ");
    mp3_wav.extend_from_slice(&16u32.to_le_bytes());
    mp3_wav.extend_from_slice(&0x0055u16.to_le_bytes());
    mp3_wav.extend_from_slice(&2u16.to_le_bytes());
    mp3_wav.extend_from_slice(&48_000u32.to_le_bytes());
    mp3_wav.extend_from_slice(&192_000u32.to_le_bytes());
    mp3_wav.extend_from_slice(&4u16.to_le_bytes());
    mp3_wav.extend_from_slice(&16u16.to_le_bytes());
    mp3_wav.extend_from_slice(b"data\x00\x00\x00\x00");
    assert!(WavReader::open(Cursor::new(mp3_wav)).is_err());
}

// ---------------------------------------------------------------------------
// 9. AIFF / AIFC Reader & IEEE-80 Tests
// ---------------------------------------------------------------------------

fn encode_ieee80_48k() -> [u8; 10] {
    [0x40, 0x0E, 0xBB, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]
}

fn build_aiff_bytes(
    is_aifc: bool,
    compression: &[u8; 4],
    bits: u16,
    samples_bytes: &[u8],
    frames: u32,
    ssnd_first: bool,
) -> Vec<u8> {
    let mut comm = Vec::new();
    comm.extend_from_slice(&2u16.to_be_bytes());
    comm.extend_from_slice(&frames.to_be_bytes());
    comm.extend_from_slice(&bits.to_be_bytes());
    comm.extend_from_slice(&encode_ieee80_48k());
    if is_aifc {
        comm.extend_from_slice(compression);
        comm.push(0); // Pascal empty name + pad
        comm.push(0);
    }

    let mut ssnd = Vec::new();
    ssnd.extend_from_slice(&2u32.to_be_bytes()); // offset = 2
    ssnd.extend_from_slice(&0u32.to_be_bytes()); // blockSize = 0
    ssnd.extend_from_slice(&[0xAA, 0xBB]); // 2 offset bytes
    ssnd.extend_from_slice(samples_bytes);

    let mut body = Vec::new();
    body.extend_from_slice(if is_aifc { b"AIFC" } else { b"AIFF" });
    let mut push_chunk = |id: &[u8; 4], data: &[u8]| {
        body.extend_from_slice(id);
        body.extend_from_slice(&(data.len() as u32).to_be_bytes());
        body.extend_from_slice(data);
        if (data.len() & 1) != 0 {
            body.push(0);
        }
    };
    if ssnd_first {
        push_chunk(b"SSND", &ssnd);
        push_chunk(b"COMM", &comm);
    } else {
        push_chunk(b"COMM", &comm);
        push_chunk(b"SSND", &ssnd);
    }

    let mut out = Vec::new();
    out.extend_from_slice(b"FORM");
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    out
}

#[test]
fn test_aiff_aifc_and_ieee80() {
    assert_eq!(
        decode_ieee80(&[0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]),
        44_100.0
    );
    assert_eq!(decode_ieee80(&encode_ieee80_48k()), 48_000.0);
    assert!(decode_ieee80(&[0x7F, 0xFF, 0x80, 0, 0, 0, 0, 0, 0, 0]).is_infinite());

    // AIFF BE 16-bit + SSND-before-COMM
    let mut pcm_be = Vec::new();
    pcm_be.extend_from_slice(&16384i16.to_be_bytes());
    pcm_be.extend_from_slice(&(-16384i16).to_be_bytes());
    let aiff = build_aiff_bytes(false, b"NONE", 16, &pcm_be, 1, true);
    let mut r1 = AiffReader::open(Cursor::new(&aiff)).unwrap();
    assert_eq!(r1.format().sample_rate, 48_000);
    let mut buf = [0.0f32; 2];
    assert_eq!(r1.read_f32(&mut buf).unwrap(), 1);
    assert!((buf[0] - 0.5).abs() < 1e-5);
    assert!((buf[1] + 0.5).abs() < 1e-5);

    let mut r1_seek = AiffReader::open_seekable(Cursor::new(&aiff)).unwrap();
    assert_eq!(r1_seek.read_f32(&mut buf).unwrap(), 1);
    assert!((buf[0] - 0.5).abs() < 1e-5);

    // AIFC sowt (LE) 16-bit
    let mut pcm_le = Vec::new();
    pcm_le.extend_from_slice(&8192i16.to_le_bytes());
    pcm_le.extend_from_slice(&(-8192i16).to_le_bytes());
    let aifc_sowt = build_aiff_bytes(true, b"sowt", 16, &pcm_le, 1, false);
    let mut r2 = AiffReader::open(Cursor::new(aifc_sowt)).unwrap();
    assert!(!r2.is_big_endian());
    assert_eq!(r2.read_f32(&mut buf).unwrap(), 1);
    assert!((buf[0] - 0.25).abs() < 1e-5);
    assert!((buf[1] + 0.25).abs() < 1e-5);

    // AIFF 8-bit signed PCM (-64 -> -0.5, +64 -> +0.5)
    let aiff8 = build_aiff_bytes(false, b"NONE", 8, &[(-64i8) as u8, 64u8], 1, false);
    let mut r8 = AiffReader::open(Cursor::new(aiff8)).unwrap();
    assert_eq!(r8.read_f32(&mut buf).unwrap(), 1);
    assert!((buf[0] + 0.5).abs() < 1e-5);
    assert!((buf[1] - 0.5).abs() < 1e-5);

    // Compressed ulaw AIFC MUST fail
    let aifc_ulaw = build_aiff_bytes(true, b"ulaw", 16, &pcm_be, 1, false);
    assert!(AiffReader::open(Cursor::new(aifc_ulaw)).is_err());
}

// ---------------------------------------------------------------------------
// 10. Pure-Rust FLAC & Ogg-FLAC Decoder Tests (All Subframe Types + Ogg + CRC)
// ---------------------------------------------------------------------------

struct BitWriter {
    bytes: Vec<u8>,
    cur: u8,
    bits: u8,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            cur: 0,
            bits: 0,
        }
    }

    fn write_bits(&mut self, val: u64, n: u32) {
        for i in (0..n).rev() {
            let bit = ((val >> i) & 1) as u8;
            self.cur = (self.cur << 1) | bit;
            self.bits += 1;
            if self.bits == 8 {
                self.bytes.push(self.cur);
                self.cur = 0;
                self.bits = 0;
            }
        }
    }

    fn write_signed(&mut self, val: i64, n: u32) {
        let mask = if n == 64 { u64::MAX } else { (1u64 << n) - 1 };
        self.write_bits((val as u64) & mask, n);
    }

    fn write_unary(&mut self, q: u64) {
        for _ in 0..q {
            self.write_bits(0, 1);
        }
        self.write_bits(1, 1);
    }

    fn align_zero(&mut self) {
        if self.bits > 0 {
            self.cur <<= 8 - self.bits;
            self.bytes.push(self.cur);
            self.cur = 0;
            self.bits = 0;
        }
    }
}

fn build_flac_streaminfo(rate: u32, ch: u8, bps: u8, bs: u16, total: u64) -> [u8; 34] {
    let mut si = [0u8; 34];
    si[0..2].copy_from_slice(&bs.to_be_bytes());
    si[2..4].copy_from_slice(&bs.to_be_bytes());
    let packed: u64 = (u64::from(rate) << 44)
        | (u64::from(ch - 1) << 41)
        | (u64::from(bps - 1) << 36)
        | (total & 0xF_FFFF_FFFF);
    si[10..18].copy_from_slice(&packed.to_be_bytes());
    si
}

fn wrap_ogg_page(packets: &[&[u8]], header_type: u8, granule: u64, serial: u32, seq: u32) -> Vec<u8> {
    let mut lacing = Vec::new();
    let mut body = Vec::new();
    for pkt in packets {
        let mut rem = pkt.len();
        while rem >= 255 {
            lacing.push(255u8);
            rem -= 255;
        }
        lacing.push(rem as u8);
        body.extend_from_slice(pkt);
    }
    let mut page = Vec::with_capacity(27 + lacing.len() + body.len());
    page.extend_from_slice(b"OggS");
    page.push(0); // version
    page.push(header_type);
    page.extend_from_slice(&granule.to_le_bytes());
    page.extend_from_slice(&serial.to_le_bytes());
    page.extend_from_slice(&seq.to_le_bytes());
    page.extend_from_slice(&0u32.to_le_bytes()); // crc placeholder
    page.push(lacing.len() as u8);
    page.extend_from_slice(&lacing);
    page.extend_from_slice(&body);

    // Compute Ogg CRC32
    let mut crc = 0u32;
    for &b in &page {
        crc ^= u32::from(b) << 24;
        for _ in 0..8 {
            if (crc & 0x8000_0000) != 0 {
                crc = (crc << 1) ^ 0x04c1_1db7;
            } else {
                crc <<= 1;
            }
        }
    }
    page[22..26].copy_from_slice(&crc.to_le_bytes());
    page
}

#[test]
fn test_flac_all_subframes_and_stereo_decorrelation_and_ogg() {
    // Build a 16-sample stereo 16-bit FLAC frame using:
    // - Frame 0: MID_SIDE with FIXED order 1 (ch0 = mid) + LPC order 1 with Rice2 (ch1 = side)
    // - Frame 1: CONSTANT (ch0, wasted=1) + VERBATIM (ch1) with INDEPENDENT assignment
    let blocksize: usize = 16;

    // Frame 0: L = [100, 102, 104, ...], R = [96, 98, 100, ...] => side = 4, mid = 98 + 2*i
    let mut f0 = BitWriter::new();
    f0.write_bits(0xFFF8, 16); // fixed blocksize
    f0.write_bits(0x6A, 8); // bs_code=6 (8-bit bs-1), sr_code=10 (48kHz)
    f0.write_bits(0xA8, 8); // ch_code=10 (MID_SIDE), bps_code=4 (16-bit), res=0
    f0.write_bits(0x00, 8); // frame_num=0
    f0.write_bits((blocksize - 1) as u64, 8); // uncommon blocksize = 16
    let crc8 = flac_crc8(&f0.bytes);
    f0.write_bits(u64::from(crc8), 8);

    // Subframe 0 (mid, 16-bit): FIXED order 1 (sf_type=9 => hdr = 9<<1 = 0x12)
    f0.write_bits(9 << 1, 8);
    f0.write_signed(98, 16); // warm-up s[0] = 98
    f0.write_bits(0, 2); // Rice (4-bit param)
    f0.write_bits(0, 4); // partition_order = 0
    f0.write_bits(2, 4); // param = 2
    // 15 residuals all equal to +2 (folded = 4 => q = 1, rem = 0)
    for _ in 0..15 {
        f0.write_unary(1);
        f0.write_bits(0, 2);
    }

    // Subframe 1 (side, 17-bit!): LPC order 1 (sf_type=32 => hdr = 32<<1 = 0x40)
    // side[i] = 4 for all i => coef=1, shift=0, residual=0 using Rice2 escape raw_bits=0
    f0.write_bits(32 << 1, 8);
    f0.write_signed(4, 17); // warm-up s[0] = 4 (17-bit signed!)
    f0.write_bits(3, 4); // qlp_prec = 4 bits
    f0.write_signed(0, 5); // qlp_shift = 0
    f0.write_signed(1, 4); // qlp[0] = 1
    f0.write_bits(1, 2); // Rice2 (5-bit param)
    f0.write_bits(0, 4); // partition_order = 0
    f0.write_bits(31, 5); // Rice2 escape code = 31
    f0.write_bits(0, 5); // raw_bits = 0 => all 15 residuals are 0

    f0.align_zero();
    let crc16_0 = flac_crc16(&f0.bytes);
    f0.write_bits(u64::from(crc16_0), 16);

    // Frame 1: INDEPENDENT stereo, CONSTANT with wasted=1 (val=500 -> 1000) + VERBATIM (-2000)
    let mut f1 = BitWriter::new();
    f1.write_bits(0xFFF8, 16);
    f1.write_bits(0x6A, 8);
    f1.write_bits(0x18, 8); // ch_code=1 (2ch independent), bps=16
    f1.write_bits(0x01, 8); // frame_num=1
    f1.write_bits((blocksize - 1) as u64, 8);
    let crc8_1 = flac_crc8(&f1.bytes);
    f1.write_bits(u64::from(crc8_1), 8);

    // Subframe 0: CONSTANT (0) with wasted=1 (hdr = 0x01, unary 0 -> '1', eff_bps=15)
    f1.write_bits(0x01, 8);
    f1.write_unary(0); // wasted = 1
    f1.write_signed(500, 15); // 500 << 1 = 1000

    // Subframe 1: VERBATIM (1 -> hdr = 0x02)
    f1.write_bits(0x02, 8);
    for _ in 0..blocksize {
        f1.write_signed(-2000, 16);
    }
    f1.align_zero();
    let crc16_1 = flac_crc16(&f1.bytes);
    f1.write_bits(u64::from(crc16_1), 16);

    // Metadata: STREAMINFO + VORBIS_COMMENT + PICTURE
    let si = build_flac_streaminfo(48_000, 2, 16, blocksize as u16, (blocksize * 2) as u64);
    let mut vc = Vec::new();
    vc.extend_from_slice(&4u32.to_le_bytes());
    vc.extend_from_slice(b"test");
    vc.extend_from_slice(&2u32.to_le_bytes());
    let c1 = b"TITLE=FlacUnit";
    vc.extend_from_slice(&(c1.len() as u32).to_le_bytes());
    vc.extend_from_slice(c1);
    let c2 = b"REPLAYGAIN_TRACK_GAIN=-6.00 dB";
    vc.extend_from_slice(&(c2.len() as u32).to_le_bytes());
    vc.extend_from_slice(c2);

    let mut pic = Vec::new();
    pic.extend_from_slice(&3u32.to_be_bytes()); // front cover
    pic.extend_from_slice(&9u32.to_be_bytes());
    pic.extend_from_slice(b"image/png");
    pic.extend_from_slice(&4u32.to_be_bytes());
    pic.extend_from_slice(b"Icon");
    pic.extend_from_slice(&32u32.to_be_bytes());
    pic.extend_from_slice(&32u32.to_be_bytes());
    pic.extend_from_slice(&24u32.to_be_bytes());
    pic.extend_from_slice(&0u32.to_be_bytes());
    pic.extend_from_slice(&4u32.to_be_bytes());
    pic.extend_from_slice(b"\x89PNG");

    // 1. Native FLAC (with leading ID3v2 tag!)
    let mut native = Vec::new();
    native.extend_from_slice(b"ID3\x03\x00\x00\x00\x00\x00\x04ABCD"); // 10 + 4 = 14 bytes
    native.extend_from_slice(b"fLaC");
    native.extend_from_slice(&[0x00, 0x00, 0x00, 34]);
    native.extend_from_slice(&si);
    native.extend_from_slice(&[0x04, 0x00, 0x00, vc.len() as u8]);
    native.extend_from_slice(&vc);
    native.extend_from_slice(&[0x86, 0x00, 0x00, pic.len() as u8]);
    native.extend_from_slice(&pic);
    native.extend_from_slice(&f0.bytes);
    native.extend_from_slice(&f1.bytes);

    assert_eq!(detect_format(&native), DetectedFormat::Flac);

    let mut fr = FlacReader::open(Cursor::new(&native)).unwrap();
    assert!(!fr.is_ogg_flac());
    assert_eq!(fr.vendor(), Some("test"));
    assert_eq!(fr.comments().len(), 2);
    assert_eq!(fr.pictures().len(), 1);
    assert_eq!(fr.pictures()[0].data, b"\x89PNG");
    assert_eq!(fr.replaygain_to_r128().header_gain, -2816);

    let mut pcm = vec![0.0f32; 64];
    let n = fr.read_f32(&mut pcm).unwrap();
    assert_eq!(n, 32);
    assert_eq!(fr.read_f32(&mut pcm).unwrap(), 0);
    // Verify frame 0 decoded MID_SIDE values: L[0]=100, R[0]=96, L[15]=130, R[15]=126
    assert!((pcm[0] * 32768.0 - 100.0).abs() < 1e-3);
    assert!((pcm[1] * 32768.0 - 96.0).abs() < 1e-3);
    assert!((pcm[30] * 32768.0 - 130.0).abs() < 1e-3);
    assert!((pcm[31] * 32768.0 - 126.0).abs() < 1e-3);
    // Verify frame 1 CONSTANT+wasted=1 (1000) and VERBATIM (-2000)
    assert!((pcm[32] * 32768.0 - 1000.0).abs() < 1e-3);
    assert!((pcm[33] * 32768.0 + 2000.0).abs() < 1e-3);

    // Corrupted CRC-16 MUST fail!
    let mut bad_crc16 = native.clone();
    let last_idx = bad_crc16.len() - 1;
    bad_crc16[last_idx] ^= 0x01;
    let mut bad_r = FlacReader::open(Cursor::new(&bad_crc16)).unwrap();
    assert!(bad_r.read_f32(&mut pcm).is_err());

    // 2. Ogg-FLAC packaging
    let mut bos = Vec::new();
    bos.extend_from_slice(b"\x7fFLAC\x01\x00");
    bos.extend_from_slice(&1u16.to_be_bytes());
    bos.extend_from_slice(b"fLaC");
    bos.extend_from_slice(&[0x00, 0x00, 0x00, 34]);
    bos.extend_from_slice(&si);

    let mut vc_pkt = vec![0x84, 0x00, 0x00, vc.len() as u8];
    vc_pkt.extend_from_slice(&vc);

    let mut ogg = Vec::new();
    ogg.extend_from_slice(&wrap_ogg_page(&[&bos], 0x02, 0, 1234, 0));
    ogg.extend_from_slice(&wrap_ogg_page(&[&vc_pkt], 0x00, 0, 1234, 1));
    ogg.extend_from_slice(&wrap_ogg_page(&[&f0.bytes, &f1.bytes], 0x04, 32, 1234, 2));

    assert_eq!(detect_format(&ogg), DetectedFormat::OggFlac);
    let mut ofr = FlacReader::open(Cursor::new(&ogg)).unwrap();
    assert!(ofr.is_ogg_flac());
    let mut opcm = vec![0.0f32; 64];
    assert_eq!(ofr.read_f32(&mut opcm).unwrap(), 32);
    assert_eq!(pcm, opcm);

    // Corrupted Ogg page CRC32 MUST fail!
    let mut bad_ogg = ogg.clone();
    bad_ogg[22] ^= 0xFF;
    assert!(FlacReader::open(Cursor::new(&bad_ogg)).is_err());
}

// ---------------------------------------------------------------------------
// 11. Raw PCM Reader & Writer Tests
// ---------------------------------------------------------------------------

#[test]
fn test_raw_reader_and_writer_validation() {
    // 8u, 16 LE/BE, 24 LE/BE, 32f LE/BE
    let mut r8 = RawReader::open(
        Cursor::new(vec![0u8, 128, 255]),
        AudioFormat {
            sample_rate: 100,
            channels: 1,
            bits_per_sample: 8,
            total_samples: None,
        },
    )
    .unwrap();
    let mut buf = [0.0f32; 3];
    assert_eq!(r8.read_f32(&mut buf).unwrap(), 3);
    assert!((buf[0] + 1.0).abs() < 1e-5);
    assert!(buf[1].abs() < 1e-5);

    // 24-bit BE signed
    let raw24_be = [0x40u8, 0x00, 0x00, 0xC0, 0x00, 0x00]; // +0.5, -0.5
    let mut r24 = RawReader::open_with_options(
        Cursor::new(&raw24_be),
        AudioFormat {
            sample_rate: 768_000,
            channels: 2,
            bits_per_sample: 24,
            total_samples: None,
        },
        RawOptions {
            is_float: false,
            big_endian: true,
        },
    )
    .unwrap();
    let mut b2 = [0.0f32; 2];
    assert_eq!(r24.read_f32(&mut b2).unwrap(), 1);
    assert!((b2[0] - 0.5).abs() < 1e-5);
    assert!((b2[1] + 0.5).abs() < 1e-5);

    // Invalid combinations rejected
    let mk_fmt = |sr, ch, bits| AudioFormat {
        sample_rate: sr,
        channels: ch,
        bits_per_sample: bits,
        total_samples: None,
    };
    assert!(RawReader::open(Cursor::new(b""), mk_fmt(99, 1, 16)).is_err());
    assert!(RawReader::open(Cursor::new(b""), mk_fmt(768_001, 1, 16)).is_err());
    assert!(RawReader::open(Cursor::new(b""), mk_fmt(48_000, 1, 12)).is_err());
    assert!(RawReader::open(Cursor::new(b""), mk_fmt(48_000, 1, 32)).is_err());
    assert!(RawReader::open_with_options(
        Cursor::new(b""),
        mk_fmt(48_000, 1, 16),
        RawOptions {
            is_float: true,
            big_endian: false,
        }
    )
    .is_err());

    // RawWriter round-trip
    let mut rw = RawWriter::new(Vec::new()).unwrap();
    rw.write_f32(&[0.5f32, -0.25]).unwrap();
    let raw_bytes = rw.into_inner().unwrap();
    let mut rf = RawReader::open_with_options(
        Cursor::new(raw_bytes),
        mk_fmt(48_000, 2, 32),
        RawOptions {
            is_float: true,
            big_endian: false,
        },
    )
    .unwrap();
    assert_eq!(rf.read_f32(&mut b2).unwrap(), 1);
    assert_eq!(b2, [0.5, -0.25]);
}

// ---------------------------------------------------------------------------
// 12. RangeDiagWriter Tests (`diag_range.c` exact parity)
// ---------------------------------------------------------------------------

#[test]
fn test_diag_range_single_and_multistream() {
    let mut dw = RangeDiagWriter::new(Vec::new()).unwrap();
    // Single CELT FB stereo 20ms frame: TOC = (31 << 3) | 4 | 0 = 0xFC
    let mut pkt1 = vec![0xFCu8];
    pkt1.resize(80, 0xAA);
    dw.save_range(960, &pkt1, &[123_456_789]).unwrap();

    // Multistream (2 streams): stream 0 self-delimiting (TOC=0xFC, len=10, 10 payload bytes),
    // stream 1 non-self-delimiting (TOC=(9<<3)|0 = 0x48 SILK WB mono 20ms, 8 payload bytes)
    let mut ms_pkt = Vec::new();
    ms_pkt.push(0xFC); // stream 0 TOC (MDCT, FB, S, 960, code 0)
    ms_pkt.push(10); // self-delimiting length = 10
    ms_pkt.extend_from_slice(&[0x11; 10]);
    ms_pkt.push(0x48); // stream 1 TOC (LP, WB, M, 960, code 0)
    ms_pkt.extend_from_slice(&[0x22; 8]);
    dw.save_range(960, &ms_pkt, &[111, 222]).unwrap();

    dw.write_frame(80, 999, 0xFC).unwrap();

    let text = String::from_utf8(dw.into_inner().unwrap()).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "960, 80, [[1, 79], MDCT, FB, S, 960, 123456789]");
    assert_eq!(
        lines[1],
        "960, 21, [[2, 10], MDCT, FB, S, 960, 111], [[1, 8], LP, WB, M, 960, 222]"
    );
    assert_eq!(lines[2], "960, 80, [[1, 79], MDCT, FB, S, 960, 999]");
}

// ---------------------------------------------------------------------------
// 13. Iteration 2 Regression Tests (Quality, AIFF Framing, Atomic Diag, Bounds)
// ---------------------------------------------------------------------------

#[test]
fn test_resampler_quality_bounds_regression() {
    for q in 0..=10 {
        let r = SincResampler::new(1, 44_100, 48_000, q).expect("quality 0..=10 must succeed");
        assert_eq!(r.quality(), q);
    }
    assert!(SincResampler::new(1, 44_100, 48_000, 11).is_err());
    assert!(SincResampler::new(2, 48_000, 48_000, 12).is_err());
    assert!(SincResampler::new(1, 44_100, 48_000, u8::MAX).is_err());
}

#[test]
fn test_aiff_ssnd_frame_cap_and_no_trailing_chunk_leak() {
    // Helper: 1ch, 16-bit, 48kHz COMM claiming `claimed_frames`
    let build_comm = |claimed_frames: u32| {
        let mut comm = Vec::new();
        comm.extend_from_slice(&1u16.to_be_bytes());
        comm.extend_from_slice(&claimed_frames.to_be_bytes());
        comm.extend_from_slice(&16u16.to_be_bytes());
        comm.extend_from_slice(&encode_ieee80_48k());
        comm
    };
    let build_ssnd_1frame = || {
        let mut ssnd = Vec::new();
        ssnd.extend_from_slice(&0u32.to_be_bytes()); // offset = 0
        ssnd.extend_from_slice(&0u32.to_be_bytes()); // blockSize = 0
        ssnd.extend_from_slice(&16384i16.to_be_bytes()); // 1 frame (+0.5)
        ssnd
    };
    let wrap_form = |chunks: &[(&[u8; 4], &[u8])]| {
        let mut body = Vec::new();
        body.extend_from_slice(b"AIFF");
        for &(id, data) in chunks {
            body.extend_from_slice(id);
            body.extend_from_slice(&(data.len() as u32).to_be_bytes());
            body.extend_from_slice(data);
            if (data.len() & 1) != 0 {
                body.push(0);
            }
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"FORM");
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(&body);
        out
    };

    // Case 1: COMM(50 frames) + SSND(1 frame) + ANNO("SECRET_METADATA!")
    let comm50 = build_comm(50);
    let ssnd1 = build_ssnd_1frame();
    let file_comm_first = wrap_form(&[
        (b"COMM", &comm50),
        (b"SSND", &ssnd1),
        (b"ANNO", b"SECRET_METADATA!"),
    ]);

    for seekable in [false, true] {
        let mut r = if seekable {
            AiffReader::open_seekable(Cursor::new(&file_comm_first)).unwrap()
        } else {
            AiffReader::open(Cursor::new(&file_comm_first)).unwrap()
        };
        assert_eq!(r.format().total_samples, Some(1));
        let mut out = vec![0.0f32; 50];
        assert_eq!(r.read_f32(&mut out).unwrap(), 1);
        assert!((out[0] - 0.5).abs() < 1e-5);
        assert_eq!(r.read_f32(&mut out).unwrap(), 0);
    }

    // Case 2: SSND(1 frame) + COMM(100 frames) -> open & open_seekable must both stop at 1 frame
    let comm100 = build_comm(100);
    let file_ssnd_first = wrap_form(&[(b"SSND", &ssnd1), (b"COMM", &comm100)]);

    for seekable in [false, true] {
        let mut r = if seekable {
            AiffReader::open_seekable(Cursor::new(&file_ssnd_first)).unwrap()
        } else {
            AiffReader::open(Cursor::new(&file_ssnd_first)).unwrap()
        };
        assert_eq!(r.format().total_samples, Some(1));
        let mut out = vec![0.0f32; 100];
        assert_eq!(r.read_f32(&mut out).unwrap(), 1);
        assert!((out[0] - 0.5).abs() < 1e-5);
        assert_eq!(r.read_f32(&mut out).unwrap(), 0);
    }
}

#[test]
fn test_diag_range_save_range_atomic_on_error() {
    let mut dw = RangeDiagWriter::new(Vec::new()).unwrap();

    // Malformed single-stream packet must fail and write 0 bytes
    assert!(dw.save_range(960, &[0xFB, 0x00], &[42]).is_err());

    // Multistream where stream 0 is valid self-delimiting and stream 1 is malformed
    let bad_ms = [0xFC, 2, 0xAA, 0xBB, 0xFB, 0x00];
    assert!(dw.save_range(960, &bad_ms, &[11, 22]).is_err());

    // Subsequent valid packet must produce a completely clean first line
    let valid = [0xFC, 0x11, 0x22, 0x33];
    dw.save_range(960, &valid, &[777]).unwrap();

    let text = String::from_utf8(dw.into_inner().unwrap()).unwrap();
    assert_eq!(text, "960, 4, [[1, 3], MDCT, FB, S, 960, 777]\n");
}

#[test]
fn test_truncated_large_headers_no_preallocation() {
    // 1. Truncated FLAC VORBIS_COMMENT claiming 0xFFFFFF (16 MiB)
    let si = build_flac_streaminfo(48_000, 1, 16, 16, 16);
    let mut flac_vc = Vec::new();
    flac_vc.extend_from_slice(b"fLaC");
    flac_vc.extend_from_slice(&[0x00, 0x00, 0x00, 34]);
    flac_vc.extend_from_slice(&si);
    flac_vc.extend_from_slice(&[0x84, 0xFF, 0xFF, 0xFF]); // VORBIS_COMMENT, len = 16 MiB - 1
    assert!(FlacReader::open(Cursor::new(&flac_vc)).is_err());

    // 2. Truncated FLAC PICTURE claiming 0xFFFFFF (16 MiB)
    let mut flac_pic = Vec::new();
    flac_pic.extend_from_slice(b"fLaC");
    flac_pic.extend_from_slice(&[0x00, 0x00, 0x00, 34]);
    flac_pic.extend_from_slice(&si);
    flac_pic.extend_from_slice(&[0x86, 0xFF, 0xFF, 0xFF]); // PICTURE, len = 16 MiB - 1
    flac_pic.extend_from_slice(&[0x00, 0x00, 0x00, 0x03]);
    assert!(FlacReader::open(Cursor::new(&flac_pic)).is_err());

    // 3. Truncated AIFF SSND-before-COMM claiming 64 MiB payload in a 28-byte input
    let mut aiff_trunc = Vec::new();
    aiff_trunc.extend_from_slice(b"FORM");
    aiff_trunc.extend_from_slice(&(64u32 * 1024 * 1024 + 20).to_be_bytes());
    aiff_trunc.extend_from_slice(b"AIFF");
    aiff_trunc.extend_from_slice(b"SSND");
    aiff_trunc.extend_from_slice(&(64u32 * 1024 * 1024 + 8).to_be_bytes());
    aiff_trunc.extend_from_slice(&0u32.to_be_bytes()); // offset = 0
    aiff_trunc.extend_from_slice(&0u32.to_be_bytes()); // blockSize = 0
    assert_eq!(aiff_trunc.len(), 28);
    assert!(AiffReader::open(Cursor::new(&aiff_trunc)).is_err());
}

#[test]
fn test_dither_extreme_finite_and_infinite_saturation() {
    for &rate in &[48_000u32, 44_100, 24_000] {
        // Fresh NaN produces exact 0
        let mut d_nan = NoiseShapedDither::new(1, rate).unwrap();
        let mut out_nan = [0i16; 1];
        d_nan.dither_to_i16(&[f32::NAN], &mut out_nan).unwrap();
        assert_eq!(out_nan[0], 0);

        // Extreme finite & infinite values saturate consistently without filter poisoning
        let mut d = NoiseShapedDither::new(1, rate).unwrap();
        let extreme = [f32::MAX, f32::MIN, f32::INFINITY, f32::NEG_INFINITY, f32::NAN];
        let mut out = [0i16; 5];
        d.dither_to_i16(&extreme, &mut out).unwrap();
        assert_eq!(out[0], i16::MAX);
        assert_eq!(out[1], i16::MIN);
        assert_eq!(out[2], i16::MAX);
        assert_eq!(out[3], i16::MIN);
        assert!(out[4].abs() <= 16, "NaN sample should stay bounded near 0, got {}", out[4]);

        // Subsequent silence must decay cleanly to exact 0 (zero filter poisoning)
        let silence = vec![0.0f32; 256];
        let mut sil_out = vec![0i16; 256];
        d.dither_to_i16(&silence, &mut sil_out).unwrap();
        assert!(
            sil_out[128..].iter().all(|&s| s == 0),
            "rate {rate}: filter failed to recover to exact 0 after extreme/NaN inputs"
        );
    }
}

