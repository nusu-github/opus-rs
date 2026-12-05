//! Comprehensive regression test suite for the 34 upstream `xiph/opus@503d81b1..de57d49`
//! commits ported in Batch 1 (`M1c-1`).

#[cfg(not(feature = "fixed_point"))]
use opus_rs::bitdepth::convert_float32_to_signed24;
#[cfg(any(not(feature = "fixed_point"), feature = "enable_res24"))]
use opus_rs::c_style_api::opus_decoder::opus_decode24;
use opus_rs::c_style_api::opus_decoder::{
    OpusDecoderCtlRequest, opus_decode, opus_decode_float, opus_decoder_create, opus_decoder_ctl,
};
#[cfg(feature = "fixed_point")]
use opus_rs::c_style_api::opus_encoder::opus_encode24;
use opus_rs::c_style_api::opus_encoder::{
    OpusEncoderCtlRequest, opus_encode, opus_encode_float, opus_encoder_create, opus_encoder_ctl,
};
#[cfg(feature = "fixed_point")]
use opus_rs::c_style_api::opus_multistream::{
    opus_multistream_encode24, opus_multistream_encoder_create,
};
#[cfg(feature = "enable_qext")]
use opus_rs::opus_packet_get_bandwidth;

const OPUS_APPLICATION_VOIP: i32 = 2048;
const OPUS_APPLICATION_AUDIO: i32 = 2049;

const OPUS_BANDWIDTH_NARROWBAND: i32 = 1101;
const OPUS_BANDWIDTH_WIDEBAND: i32 = 1103;
const OPUS_BANDWIDTH_SUPERWIDEBAND: i32 = 1104;
const OPUS_BANDWIDTH_FULLBAND: i32 = 1105;

const MODE_SILK_ONLY: i32 = 1000;
const MODE_HYBRID: i32 = 1001;
const MODE_CELT_ONLY: i32 = 1002;

fn make_sine_i16(samples: usize, channels: usize, freq_hz: f32, fs: f32, amp: f32) -> Vec<i16> {
    let mut out = vec![0i16; samples * channels];
    for i in 0..samples {
        let phase = 2.0 * std::f32::consts::PI * freq_hz * (i as f32) / fs;
        let v = (phase.sin() * amp * 32767.0).round() as i16;
        for c in 0..channels {
            out[i * channels + c] = v;
        }
    }
    out
}

fn make_sine_f32(samples: usize, channels: usize, freq_hz: f32, fs: f32, amp: f32) -> Vec<f32> {
    let mut out = vec![0.0f32; samples * channels];
    for i in 0..samples {
        let phase = 2.0 * std::f32::consts::PI * freq_hz * (i as f32) / fs;
        let v = phase.sin() * amp;
        for c in 0..channels {
            out[i * channels + c] = v;
        }
    }
    out
}

fn make_noise_i16(samples: usize, channels: usize, seed: u32, amp: i32) -> Vec<i16> {
    let mut s = seed;
    let mut out = vec![0i16; samples * channels];
    for slot in &mut out {
        s = s.wrapping_mul(1664525).wrapping_add(1013904223);
        let centered = ((s >> 16) as i32) - 32768;
        *slot = ((centered * amp) >> 15).clamp(-32768, 32767) as i16;
    }
    out
}

/// Commit #1 (`2f0c23c5b9`): Fall back to SILK-only when hybrid mode would starve CELT.
#[test]
fn hybrid_low_bitrate_falls_back_to_silk_only() {
    for &bw in &[OPUS_BANDWIDTH_SUPERWIDEBAND, OPUS_BANDWIDTH_FULLBAND] {
        let mut enc = opus_encoder_create(48_000, 1, OPUS_APPLICATION_VOIP).expect("encoder");
        let mut dec = opus_decoder_create(48_000, 1).expect("decoder");
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBitrate(1_200)).unwrap();
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBandwidth(bw)).unwrap();
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetForceMode(MODE_HYBRID)).unwrap();

        let pcm = make_sine_i16(960, 1, 440.0, 48_000.0, 0.5);
        let mut pkt = [0u8; 4000];
        let mut out = [0i16; 960];

        for _ in 0..5 {
            let len = opus_encode(&mut enc, &pcm, 960, &mut pkt)
                .expect("hybrid low-bitrate encode must not fail");
            assert!(len > 0 && len <= 100, "unexpected huge packet len={len}");
            let mut reported_bw = 0i32;
            opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::GetBandwidth(&mut reported_bw))
                .unwrap();
            assert_eq!(
                reported_bw, OPUS_BANDWIDTH_WIDEBAND,
                "hybrid starvation must fall back to wideband SILK-only"
            );
            let decoded = opus_decode(&mut dec, Some(&pkt[..len]), len, &mut out, 960, false)
                .expect("decode");
            assert_eq!(decoded, 960);
        }
    }
}

/// Commit #2 (`a8193003fc`): `OPUS_SET_GAIN` saturation for fixed-point RES24 builds.
#[cfg(all(feature = "fixed_point", feature = "enable_res24"))]
#[test]
fn res24_decode_gain_uses_res24_saturation_limit() {
    let mut enc = opus_encoder_create(48_000, 1, OPUS_APPLICATION_AUDIO).expect("encoder");
    let mut dec = opus_decoder_create(48_000, 1).expect("decoder");
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBitrate(128_000)).unwrap();

    let pcm = make_sine_i16(960, 1, 440.0, 48_000.0, 0.7);
    let mut pkt = [0u8; 4000];
    let mut out24 = [0i32; 960];

    let mut last_len = 0;
    for _ in 0..4 {
        last_len = opus_encode(&mut enc, &pcm, 960, &mut pkt).unwrap();
        opus_decode24(&mut dec, Some(&pkt[..last_len]), last_len, &mut out24, 960, false).unwrap();
    }

    // +1 dB gain (256 in Q8 dB): previously crushed to ±32767 in RES24!
    opus_decoder_ctl(&mut dec, OpusDecoderCtlRequest::SetGain(256)).unwrap();
    opus_decode24(&mut dec, Some(&pkt[..last_len]), last_len, &mut out24, 960, false).unwrap();
    let peak = out24.iter().map(|&s| s.abs()).max().unwrap_or(0);
    assert!(
        peak > 3_000_000,
        "RES24 output with +1 dB gain must not be crushed to ±32767 (peak={peak})"
    );

    // Huge gain: must saturate cleanly at ±33_554_431 (SIG_SAT >> (SIG_SHIFT - RES_SHIFT)).
    opus_decoder_ctl(&mut dec, OpusDecoderCtlRequest::SetGain(32_767)).unwrap();
    opus_decode24(&mut dec, Some(&pkt[..last_len]), last_len, &mut out24, 960, false).unwrap();
    for &sample in &out24 {
        assert!(
            (-33_554_431..=33_554_431).contains(&sample),
            "RES24 sample out of headroom saturation range: {sample}"
        );
    }
}

/// Commit #3 (`43be5cce39`): Saturate `RES2INT24()` in the float build.
#[cfg(not(feature = "fixed_point"))]
#[test]
fn float_decode24_saturates_without_wrapping() {
    let mut enc = opus_encoder_create(48_000, 1, OPUS_APPLICATION_AUDIO).expect("encoder");
    let mut dec = opus_decoder_create(48_000, 1).expect("decoder");
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBitrate(128_000)).unwrap();

    let pcm = make_sine_f32(960, 1, 440.0, 48_000.0, 0.9);
    let mut pkt = [0u8; 4000];
    let mut out24 = [0i32; 960];

    let mut len = 0;
    for _ in 0..3 {
        len = opus_encode_float(&mut enc, &pcm, 960, &mut pkt).unwrap();
    }

    // Apply extreme gain (+128 dB) so decoded floats exceed ±256.0.
    opus_decoder_ctl(&mut dec, OpusDecoderCtlRequest::SetGain(32_767)).unwrap();
    opus_decode24(&mut dec, Some(&pkt[..len]), len, &mut out24, 960, false).unwrap();
    for &sample in &out24 {
        assert!(
            (-16_777_216..=16_777_216).contains(&sample),
            "float decode24 must saturate to ±16_777_216 (got {sample})"
        );
    }

    // Also verify bitdepth helper matches RES2INT24 saturation.
    let mut bd_out = [0i32; 4];
    convert_float32_to_signed24(&[500.0, -500.0, f32::INFINITY, f32::NEG_INFINITY], &mut bd_out, 1)
        .unwrap();
    assert_eq!(bd_out, [16_777_216, -16_777_216, 16_777_216, -16_777_216]);
}

/// Commit #4 (`70a4886cd8`): Saturate 24-bit encoder input in fixed-point builds.
#[cfg(feature = "fixed_point")]
#[test]
fn fixed_point_encode24_saturates_extreme_inputs() {
    let mut enc = opus_encoder_create(48_000, 1, OPUS_APPLICATION_AUDIO).expect("encoder");
    let mut dec = opus_decoder_create(48_000, 1).expect("decoder");
    let mut pkt = [0u8; 4000];
    let mut out = [0.0f32; 960];

    let extreme_inputs = [
        vec![1i32 << 28; 960],
        vec![-(1i32 << 28); 960],
        vec![i32::MAX; 960],
        vec![i32::MIN; 960],
    ];
    for pcm in &extreme_inputs {
        let len = opus_encode24(&mut enc, pcm, 960, &mut pkt).expect("encode24");
        assert!(len > 0);
        opus_decode_float(&mut dec, Some(&pkt[..len]), len, &mut out, 960, false).expect("decode");
        assert!(out.iter().all(|s| s.is_finite()));
    }

    // Multistream encode24 path as well.
    let mapping = [0u8];
    let mut ms_enc = opus_multistream_encoder_create(48_000, 1, 1, 0, &mapping, OPUS_APPLICATION_AUDIO)
        .expect("ms encoder");
    let len = opus_multistream_encode24(&mut ms_enc, &extreme_inputs[2], 960, &mut pkt)
        .expect("ms encode24");
    assert!(len > 0);
}

/// Commits #5 (`2fdc185da0`) & #6 (`51bd2e649f`): SILK PLC zero-fill & deterministic `final_range == 0`.
#[test]
fn silk_plc_produces_finite_audio_and_zero_final_range() {
    let mut enc = opus_encoder_create(48_000, 1, OPUS_APPLICATION_VOIP).expect("encoder");
    let mut dec = opus_decoder_create(48_000, 1).expect("decoder");
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetForceMode(MODE_SILK_ONLY)).unwrap();
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBitrate(16_000)).unwrap();
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetInbandFec(true)).unwrap();
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetPacketLossPerc(20)).unwrap();

    let pcm = make_sine_i16(960, 1, 300.0, 48_000.0, 0.5);
    let mut pkt = [0u8; 4000];
    let mut out = [0.0f32; 960];

    let mut last_len = 0;
    for _ in 0..8 {
        last_len = opus_encode(&mut enc, &pcm, 960, &mut pkt).unwrap();
        opus_decode_float(&mut dec, Some(&pkt[..last_len]), last_len, &mut out, 960, false)
            .unwrap();
        assert!(out.iter().all(|s| s.is_finite()));
    }

    // Conceal 5 consecutive lost SILK frames and verify final_range == 0 on each.
    for _ in 0..5 {
        let n = opus_decode_float(&mut dec, None, 0, &mut out, 960, false).unwrap();
        assert_eq!(n, 960);
        assert!(out.iter().all(|s| s.is_finite()));
        let mut rng = 0xDEAD_BEEFu32;
        opus_decoder_ctl(&mut dec, OpusDecoderCtlRequest::GetFinalRange(&mut rng)).unwrap();
        assert_eq!(rng, 0, "SILK PLC must report final_range == 0");
    }

    // Also exercise decode_fec = true on a SILK packet.
    let n = opus_decode_float(&mut dec, Some(&pkt[..last_len]), last_len, &mut out, 960, true)
        .unwrap();
    assert_eq!(n, 960);
    assert!(out.iter().all(|s| s.is_finite()));
}

/// Commits #9–#16 (`f09f9229c1..14622df8d1`): CELT PLC consecutive losses (mono + stereo,
/// periodic + noise, short + long frames, right-overlap unfolding, saved decay, pitch multiples).
#[test]
fn celt_plc_consecutive_losses_mono_and_stereo_decay_smoothly() {
    for &channels in &[1usize, 2] {
        for &frame_size in &[120usize, 480, 960] {
            let mut enc =
                opus_encoder_create(48_000, channels as i32, OPUS_APPLICATION_AUDIO).unwrap();
            let mut dec = opus_decoder_create(48_000, channels as i32).unwrap();
            opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetForceMode(MODE_CELT_ONLY)).unwrap();
            opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBitrate(96_000)).unwrap();

            let tone = make_sine_i16(frame_size, channels, 440.0, 48_000.0, 0.5);
            let noise = make_noise_i16(frame_size, channels, 0x1234_5678, 8_000);
            let mut pkt = [0u8; 4000];
            let mut out = vec![0.0f32; frame_size * channels];

            // Warm up on periodic tone (so FRAME_NORMAL -> FRAME_PLC_PERIODIC -> FRAME_PLC_NOISE).
            for _ in 0..10 {
                let len = opus_encode(&mut enc, &tone, frame_size, &mut pkt).unwrap();
                opus_decode_float(
                    &mut dec,
                    Some(&pkt[..len]),
                    len,
                    &mut out,
                    frame_size,
                    false,
                )
                .unwrap();
            }

            let mut energies = Vec::new();
            for loss_idx in 0..25 {
                let n = opus_decode_float(&mut dec, None, 0, &mut out, frame_size, false).unwrap();
                assert_eq!(n, frame_size);
                assert!(
                    out.iter().all(|s| s.is_finite() && s.abs() < 8.0),
                    "PLC exploded at ch={channels} fs={frame_size} loss={loss_idx}"
                );
                let energy: f32 = out.iter().map(|s| s * s).sum::<f32>() / out.len() as f32;
                energies.push(energy);
            }
            // Energy after 25 lost frames must be lower than initial PLC energy.
            assert!(
                energies[24] <= energies[0] + 1e-4,
                "PLC should decay across consecutive losses: first={} last={}",
                energies[0],
                energies[24]
            );

            // Recovery packet + noise PLC test.
            for _ in 0..4 {
                let len = opus_encode(&mut enc, &noise, frame_size, &mut pkt).unwrap();
                opus_decode_float(
                    &mut dec,
                    Some(&pkt[..len]),
                    len,
                    &mut out,
                    frame_size,
                    false,
                )
                .unwrap();
                assert!(out.iter().all(|s| s.is_finite()));
            }
            for _ in 0..6 {
                opus_decode_float(&mut dec, None, 0, &mut out, frame_size, false).unwrap();
                assert!(out.iter().all(|s| s.is_finite() && s.abs() < 8.0));
            }
        }
    }
}

/// Commits #17–#22 (`7ccc71640b..20d68ddd27`): DTX state flag, post-DTX intra energy,
/// SILK DTX gap CELT restart, mode/bandwidth hold in DTX, and immediate SILK->CELT switch.
#[test]
fn dtx_state_transitions_and_silk_dtx_restart() {
    let active = make_sine_i16(960, 1, 500.0, 48_000.0, 0.4);
    let silence = vec![0i16; 960];

    for &(name, mode) in &[
        ("auto", -1000),
        ("silk", MODE_SILK_ONLY),
        ("hybrid", MODE_HYBRID),
        ("celt", MODE_CELT_ONLY),
    ] {
        let mut enc = opus_encoder_create(48_000, 1, OPUS_APPLICATION_VOIP).unwrap();
        let mut dec = opus_decoder_create(48_000, 1).unwrap();
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetDtx(true)).unwrap();
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBitrate(32_000)).unwrap();
        if mode != -1000 {
            opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetForceMode(mode)).unwrap();
        }
        let mut pkt = [0u8; 4000];
        let mut out = [0.0f32; 960];

        // 1. Active speech frames.
        for _ in 0..8 {
            let len = opus_encode(&mut enc, &active, 960, &mut pkt).unwrap();
            assert!(len > 1, "{name}: active frame should not be DTX");
            opus_decode_float(&mut dec, Some(&pkt[..len]), len, &mut out, 960, false).unwrap();
        }

        // 2. Silence frames until DTX activates (1-byte TOC packets and GetInDtx == true).
        let mut saw_dtx = false;
        let mut dtx_mode_toc: Option<u8> = None;
        for _ in 0..35 {
            let len = opus_encode(&mut enc, &silence, 960, &mut pkt).unwrap();
            let mut in_dtx = false;
            opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::GetInDtx(&mut in_dtx)).unwrap();
            if len == 1 {
                saw_dtx = true;
                let config = pkt[0] >> 3;
                if let Some(prev_cfg) = dtx_mode_toc {
                    if name == "auto" {
                        // Mode family (SILK/Hybrid < 16 vs CELT >= 16) must stay stable mid-DTX.
                        assert_eq!(
                            config >= 16,
                            prev_cfg >= 16,
                            "auto mode switched mid-DTX: prev_cfg={prev_cfg}, cfg={config}"
                        );
                    }
                } else {
                    dtx_mode_toc = Some(config);
                }
            }
            if in_dtx {
                saw_dtx = true;
            }
            opus_decode_float(&mut dec, Some(&pkt[..len]), len, &mut out, 960, false).unwrap();
            assert!(out.iter().all(|s| s.is_finite()));
        }
        assert!(saw_dtx, "{name}: expected DTX to activate on silence");

        // 3. Resume active audio: must exit DTX cleanly and decode without corruption.
        for _ in 0..6 {
            let len = opus_encode(&mut enc, &active, 960, &mut pkt).unwrap();
            assert!(len > 1, "{name}: should exit DTX on active audio");
            opus_decode_float(&mut dec, Some(&pkt[..len]), len, &mut out, 960, false).unwrap();
            assert!(out.iter().all(|s| s.is_finite() && s.abs() < 4.0));
        }
        let mut in_dtx_after = true;
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::GetInDtx(&mut in_dtx_after)).unwrap();
        assert!(!in_dtx_after, "{name}: GetInDtx must clear after active audio");
    }
}

/// Commit #22 (`20d68ddd27`): Switch to CELT right away when redundancy cannot fit.
#[test]
fn silk_to_celt_switches_immediately_when_redundancy_cannot_fit() {
    let mut enc = opus_encoder_create(48_000, 1, OPUS_APPLICATION_VOIP).unwrap();
    let pcm = make_sine_i16(960, 1, 440.0, 48_000.0, 0.5);
    let mut pkt = [0u8; 4000];

    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetForceMode(MODE_SILK_ONLY)).unwrap();
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBitrate(12_000)).unwrap();
    let len = opus_encode(&mut enc, &pcm, 960, &mut pkt).unwrap();
    assert!(len > 0);
    assert!((pkt[0] >> 3) < 12, "first frame must be SILK");

    // Now switch to CELT with a tiny packet budget (12 bytes) where redundancy cannot fit.
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetForceMode(MODE_CELT_ONLY)).unwrap();
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBitrate(6_000)).unwrap();
    let len = opus_encode(&mut enc, &pcm, 960, &mut pkt[..12]).unwrap();
    assert!(len > 0);
    assert!(
        (pkt[0] >> 3) >= 16,
        "must switch directly to CELT when redundancy cannot fit (config={})",
        pkt[0] >> 3
    );
}

/// Commit #23 (`bafd40dcbd`): Fix incorrect saturation in SILK stereo-to-mono downmix.
#[test]
fn silk_stereo_downmix_to_mono_does_not_clip_at_half_scale() {
    let mut enc = opus_encoder_create(48_000, 2, OPUS_APPLICATION_VOIP).unwrap();
    let mut dec = opus_decoder_create(48_000, 1).unwrap();
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetForceMode(MODE_SILK_ONLY)).unwrap();
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetForceChannels(1)).unwrap();
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBitrate(24_000)).unwrap();

    // Full-scale in-phase stereo sine: L + R = 1.70 > 1.0.
    // Before bafd40dcbd, (L + R) was clipped to 1.0 BEFORE dividing by 2 -> peak capped at 0.5!
    let pcm_f32 = make_sine_f32(960, 2, 400.0, 48_000.0, 0.85);
    let mut pkt = [0u8; 4000];
    let mut out = [0.0f32; 960];

    let mut peak = 0.0f32;
    for _ in 0..10 {
        let len = opus_encode_float(&mut enc, &pcm_f32, 960, &mut pkt).unwrap();
        opus_decode_float(&mut dec, Some(&pkt[..len]), len, &mut out, 960, false).unwrap();
        for &s in &out {
            peak = peak.max(s.abs());
        }
    }
    assert!(
        peak > 0.65,
        "in-phase stereo-to-mono SILK peak should preserve ~0.85 amplitude, not clip to 0.5 (got {peak})"
    );
}

/// Commit #24 (`0145a6248c`): Only blend SILK stereo resamplers when they run at the same rate.
#[test]
fn silk_stereo_to_mono_rate_change_does_not_mismatch_resamplers() {
    let mut enc = opus_encoder_create(48_000, 2, OPUS_APPLICATION_VOIP).unwrap();
    let mut dec = opus_decoder_create(48_000, 2).unwrap();
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetForceMode(MODE_SILK_ONLY)).unwrap();
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBandwidth(OPUS_BANDWIDTH_WIDEBAND))
        .unwrap();
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBitrate(32_000)).unwrap();

    let pcm = make_sine_i16(960, 2, 350.0, 48_000.0, 0.5);
    let mut pkt = [0u8; 4000];
    let mut out = [0i16; 960 * 2];

    for _ in 0..5 {
        let len = opus_encode(&mut enc, &pcm, 960, &mut pkt).unwrap();
        opus_decode(&mut dec, Some(&pkt[..len]), len, &mut out, 960, false).unwrap();
    }

    // Simultaneously switch internal sample rate (WB -> NB) and downmix to mono.
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBandwidth(OPUS_BANDWIDTH_NARROWBAND))
        .unwrap();
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetForceChannels(1)).unwrap();
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBitrate(10_000)).unwrap();

    for _ in 0..5 {
        let len = opus_encode(&mut enc, &pcm, 960, &mut pkt).unwrap();
        let n = opus_decode(&mut dec, Some(&pkt[..len]), len, &mut out, 960, false).unwrap();
        assert_eq!(n, 960);
    }
}

/// Commit #29 (`93ac0e0651`): Ignore QEXT extension payloads exceeding `QEXT_PAYLOAD_SIZE_CAP` (12000 B).
#[cfg(feature = "enable_qext")]
#[test]
fn qext_payload_exceeding_12000_bytes_is_ignored() {
    let mut enc = opus_encoder_create(48_000, 1, OPUS_APPLICATION_AUDIO).unwrap();
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetForceMode(MODE_CELT_ONLY)).unwrap();
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBitrate(64_000)).unwrap();

    let pcm = make_sine_i16(960, 1, 440.0, 48_000.0, 0.5);
    let mut base_pkt = [0u8; 4000];
    let base_len = opus_encode(&mut enc, &pcm, 960, &mut base_pkt).unwrap();
    assert!(base_len > 2);

    // Build a valid Code-3 single-frame Opus packet wrapping the exact same CELT frame
    // plus an oversized QEXT extension (ID 124, L=0 -> header byte 248) of 12,001 payload bytes.
    let qext_payload_len = 12_001usize;
    let ext_total_len = 1 + qext_payload_len; // 0xF8 header + 12,001 payload bytes
    let mut padded_pkt = Vec::with_capacity(base_len + ext_total_len + 128);
    padded_pkt.push((base_pkt[0] & 0xFC) | 0x03); // Code 3
    padded_pkt.push(0x41); // padded=1, M=1
    let mut rem = ext_total_len;
    while rem >= 254 {
        padded_pkt.push(255);
        rem -= 254;
    }
    padded_pkt.push(rem as u8);
    padded_pkt.extend_from_slice(&base_pkt[1..base_len]);
    padded_pkt.push(248); // QEXT_EXTENSION_ID << 1 (124 << 1 = 248, L=0 spans remainder)
    padded_pkt.resize(padded_pkt.len() + qext_payload_len, 0xA5);

    let mut dec_base = opus_decoder_create(48_000, 1).unwrap();
    let mut dec_oversized = opus_decoder_create(48_000, 1).unwrap();
    let mut out_base = [0i16; 960];
    let mut out_oversized = [0i16; 960];

    let n1 = opus_decode(&mut dec_base, Some(&base_pkt[..base_len]), base_len, &mut out_base, 960, false)
        .expect("base decode");
    let n2 = opus_decode(
        &mut dec_oversized,
        Some(&padded_pkt),
        padded_pkt.len(),
        &mut out_oversized,
        960,
        false,
    )
    .expect("oversized QEXT must be ignored without error");
    assert_eq!(n1, 960);
    assert_eq!(n2, 960);
    assert_eq!(
        out_base, out_oversized,
        "oversized (>12000 B) QEXT extension must be ignored identically to no QEXT"
    );
}

/// Commits #30 (`387b169fc3`) & #31 (`5f74436ddd`): Explicit `qext_scale` comb filter selection
/// and QEXT custom mode frame-size validation (`88200/960`, `96000/1920`, `96000/1440`, reject >1024).
#[cfg(all(feature = "enable_qext", feature = "custom_modes"))]
#[test]
fn qext_custom_modes_and_96k_comb_filter_selection() {
    use opus_rs::custom::Mode;

    // #31: Reject >1024 except 96000/1920 and 96000/1440.
    assert!(Mode::new(96_000, 2048).is_err());
    assert!(Mode::new(48_000, 1280).is_err());
    assert!(Mode::new(88_200, 1920).is_err());

    // #30:
    // - 88200/960 has overlap == 240 but qext_scale == 1 (must NOT take the 96k mirrored path!)
    // - 96000/1440 has overlap == 180 and qext_scale == 2 (MUST take the 96k mirrored path!)
    // - 96000/1920 has overlap == 240 and qext_scale == 2.
    for &(fs, frame_size) in &[(88_200u32, 960usize), (96_000, 1440), (96_000, 1920)] {
        let mode = Mode::new(fs, frame_size).unwrap_or_else(|e| {
            panic!("mode {fs}/{frame_size} should succeed: {e}");
        });
        let view = mode.view();
        let mut enc = view.encoder(1).expect("custom encoder");
        let mut dec = view.decoder(1).expect("custom decoder");
        let pcm = make_sine_i16(frame_size, 1, 440.0, fs as f32, 0.5);
        let mut pkt = vec![0u8; 400];
        let mut out = vec![0.0f32; frame_size];

        for _ in 0..4 {
            let len = enc.encode(&pcm, &mut pkt).expect("custom encode");
            assert!(len > 0);
            dec.decode_float(Some(&pkt[..len]), &mut out)
                .expect("custom decode");
            assert!(out.iter().all(|s| s.is_finite()));
        }
        // Exercise PLC (including comb_filter with overlap=0 and right-overlap unfolding!)
        for _ in 0..3 {
            dec.decode_float(None, &mut out).expect("custom PLC");
            assert!(out.iter().all(|s| s.is_finite() && s.abs() < 8.0));
        }
    }
}

/// Commits #33 (`94c78ac2c0`) & #34 (`de57d4903d`): 96 kHz LPC `min_error` during PLC and
/// `smooth_fade` window step at `fs = 96_000`.
#[cfg(feature = "enable_qext")]
#[test]
fn qext_96khz_plc_and_mode_transition_fade() {
    let mut enc = opus_encoder_create(96_000, 1, OPUS_APPLICATION_AUDIO).expect("96k encoder");
    let mut dec = opus_decoder_create(96_000, 1).expect("96k decoder");
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBitrate(192_000)).unwrap();

    let pcm = make_sine_i16(1920, 1, 440.0, 96_000.0, 0.5);
    let mut pkt = [0u8; 4000];
    let mut out = [0.0f32; 1920];

    // CELT at 96 kHz + PLC (exercises 96 kHz _celt_lpc with min_error = 3e-5 and mirrored comb filter).
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetForceMode(MODE_CELT_ONLY)).unwrap();
    for _ in 0..4 {
        let len = opus_encode(&mut enc, &pcm, 1920, &mut pkt).unwrap();
        let bw = opus_packet_get_bandwidth(&pkt[..len]).unwrap();
        assert_eq!(bw, opus_rs::c_style_api::packet::Bandwidth::Full);
        opus_decode_float(&mut dec, Some(&pkt[..len]), len, &mut out, 1920, false).unwrap();
        assert!(out.iter().all(|s| s.is_finite()));
    }
    for _ in 0..4 {
        opus_decode_float(&mut dec, None, 0, &mut out, 1920, false).unwrap();
        assert!(out.iter().all(|s| s.is_finite() && s.abs() < 8.0));
    }

    // Mode transition CELT -> SILK -> CELT at 96 kHz (exercises smooth_fade at fs=96000).
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetForceMode(MODE_SILK_ONLY)).unwrap();
    for _ in 0..3 {
        let len = opus_encode(&mut enc, &pcm, 1920, &mut pkt).unwrap();
        opus_decode_float(&mut dec, Some(&pkt[..len]), len, &mut out, 1920, false).unwrap();
        assert!(out.iter().all(|s| s.is_finite()));
    }
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetForceMode(MODE_CELT_ONLY)).unwrap();
    for _ in 0..3 {
        let len = opus_encode(&mut enc, &pcm, 1920, &mut pkt).unwrap();
        opus_decode_float(&mut dec, Some(&pkt[..len]), len, &mut out, 1920, false).unwrap();
        assert!(out.iter().all(|s| s.is_finite()));
    }
}

/// Commit #32 (`28ff2502ff`): `osce` + `pfa` decode runs cleanly (320-pt KissFFT fallback).
#[cfg(all(feature = "osce", feature = "pfa"))]
#[test]
fn osce_and_pfa_silk_decode_runs_cleanly() {
    let mut enc = opus_encoder_create(48_000, 1, OPUS_APPLICATION_VOIP).unwrap();
    let mut dec = opus_decoder_create(48_000, 1).unwrap();
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetForceMode(MODE_SILK_ONLY)).unwrap();
    opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBitrate(16_000)).unwrap();

    let pcm = make_sine_i16(960, 1, 300.0, 48_000.0, 0.4);
    let mut pkt = [0u8; 4000];
    let mut out = [0.0f32; 960];

    for _ in 0..5 {
        let len = opus_encode(&mut enc, &pcm, 960, &mut pkt).unwrap();
        let decoded = opus_decode_float(&mut dec, Some(&pkt[..len]), len, &mut out, 960, false)
            .expect("osce+pfa decode");
        assert_eq!(decoded, 960);
        assert!(out.iter().all(|s| s.is_finite()));
    }
}

/// Commit #21 (`b587a66dc0`) + SILK bandwidth-switch handshake & `OPUS_GET_BANDWIDTH` parity:
/// verifies upward (`NB -> MB -> WB`) and downward (`WB -> MB -> NB`) SILK switches complete
/// cleanly with `DTX=0`, `OPUS_GET_BANDWIDTH` reports the requested bandwidth immediately,
/// and mid-DTX bandwidth requests hold without switching during DTX and recover afterward.
#[test]
fn silk_bandwidth_switch_completes_without_dtx_and_holds_during_dtx() {
    let mut tone_mono = vec![0i16; 960];
    for (i, slot) in tone_mono.iter_mut().enumerate() {
        let phase = (i % 109) as i32;
        let tri = if phase < 55 { phase - 27 } else { 82 - phase };
        *slot = (tri * 300) as i16;
    }
    let silence_mono = vec![0i16; 960];
    let mut pkt = [0u8; 4000];
    let mut out = [0.0f32; 960];

    // 1. Upward SILK bandwidth switch (NB -> MB -> WB) with DTX=0.
    {
        let mut enc = opus_encoder_create(48_000, 1, OPUS_APPLICATION_VOIP).unwrap();
        let mut dec = opus_decoder_create(48_000, 1).unwrap();
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetForceMode(MODE_SILK_ONLY)).unwrap();
        opus_encoder_ctl(
            &mut enc,
            OpusEncoderCtlRequest::SetBandwidth(OPUS_BANDWIDTH_NARROWBAND),
        )
        .unwrap();
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBitrate(16_000)).unwrap();
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetVbr(true)).unwrap();
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetDtx(false)).unwrap();

        for _ in 0..18 {
            let len = opus_encode(&mut enc, &tone_mono, 960, &mut pkt).unwrap();
            assert_eq!(pkt[0] & 0xF8, 0x08, "initial frames must be NB SILK 20ms");
            opus_decode_float(&mut dec, Some(&pkt[..len]), len, &mut out, 960, false).unwrap();
        }

        // Request WB: OPUS_GET_BANDWIDTH must immediately reflect WB while TOC ramps NB -> MB -> WB.
        opus_encoder_ctl(
            &mut enc,
            OpusEncoderCtlRequest::SetBandwidth(OPUS_BANDWIDTH_WIDEBAND),
        )
        .unwrap();
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBitrate(24_000)).unwrap();

        let mut saw_mb = false;
        let mut saw_wb = false;
        for f in 18..400 {
            let input = if (19..=21).contains(&f) {
                &silence_mono
            } else {
                &tone_mono
            };
            let len = opus_encode(&mut enc, input, 960, &mut pkt).unwrap();
            let mut reported_bw = 0i32;
            opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::GetBandwidth(&mut reported_bw))
                .unwrap();
            assert_eq!(
                reported_bw, OPUS_BANDWIDTH_WIDEBAND,
                "OPUS_GET_BANDWIDTH must report requested WB during upward switch (f={f})"
            );
            let toc_cfg = pkt[0] & 0xF8;
            if toc_cfg == 0x28 {
                saw_mb = true;
            } else if toc_cfg == 0x48 {
                saw_wb = true;
            }
            opus_decode_float(&mut dec, Some(&pkt[..len]), len, &mut out, 960, false).unwrap();
            assert!(out.iter().all(|s| s.is_finite()));
            if saw_mb && saw_wb {
                break;
            }
        }
        assert!(saw_mb, "upward SILK switch must transition through MB (0x28)");
        assert!(saw_wb, "upward SILK switch must reach WB (0x48)");
    }

    // 2. Downward SILK bandwidth switch (WB -> MB -> NB) with DTX=0.
    {
        let mut enc = opus_encoder_create(48_000, 1, OPUS_APPLICATION_VOIP).unwrap();
        let mut dec = opus_decoder_create(48_000, 1).unwrap();
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetForceMode(MODE_SILK_ONLY)).unwrap();
        opus_encoder_ctl(
            &mut enc,
            OpusEncoderCtlRequest::SetBandwidth(OPUS_BANDWIDTH_WIDEBAND),
        )
        .unwrap();
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBitrate(24_000)).unwrap();
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetVbr(true)).unwrap();
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetDtx(false)).unwrap();

        for _ in 0..10 {
            let len = opus_encode(&mut enc, &tone_mono, 960, &mut pkt).unwrap();
            assert_eq!(pkt[0] & 0xF8, 0x48, "initial frames must be WB SILK 20ms");
            opus_decode_float(&mut dec, Some(&pkt[..len]), len, &mut out, 960, false).unwrap();
        }

        // Request NB: first frame must stay WB (LP ramp-down starts) while OPUS_GET_BANDWIDTH == NB.
        opus_encoder_ctl(
            &mut enc,
            OpusEncoderCtlRequest::SetBandwidth(OPUS_BANDWIDTH_NARROWBAND),
        )
        .unwrap();
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBitrate(12_000)).unwrap();

        let mut saw_mb = false;
        let mut saw_nb = false;
        for f in 0..400 {
            let len = opus_encode(&mut enc, &tone_mono, 960, &mut pkt).unwrap();
            let mut reported_bw = 0i32;
            opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::GetBandwidth(&mut reported_bw))
                .unwrap();
            assert_eq!(
                reported_bw, OPUS_BANDWIDTH_NARROWBAND,
                "OPUS_GET_BANDWIDTH must report requested NB during downward switch (f={f})"
            );
            let toc_cfg = pkt[0] & 0xF8;
            if f == 0 {
                assert_eq!(
                    toc_cfg, 0x48,
                    "downward switch must ramp LP before switching away from WB on frame 0"
                );
            }
            if toc_cfg == 0x28 {
                saw_mb = true;
            } else if toc_cfg == 0x08 {
                saw_nb = true;
            }
            opus_decode_float(&mut dec, Some(&pkt[..len]), len, &mut out, 960, false).unwrap();
            assert!(out.iter().all(|s| s.is_finite()));
            if saw_mb && saw_nb {
                break;
            }
        }
        assert!(saw_mb, "downward SILK switch must transition through MB (0x28)");
        assert!(saw_nb, "downward SILK switch must reach NB (0x08)");
    }

    // 3. Mid-DTX bandwidth change request (DTX=1): must hold without switching during DTX
    //    and recover cleanly when speech resumes.
    {
        let mut enc = opus_encoder_create(48_000, 1, OPUS_APPLICATION_VOIP).unwrap();
        let mut dec = opus_decoder_create(48_000, 1).unwrap();
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetForceMode(MODE_SILK_ONLY)).unwrap();
        opus_encoder_ctl(
            &mut enc,
            OpusEncoderCtlRequest::SetBandwidth(OPUS_BANDWIDTH_NARROWBAND),
        )
        .unwrap();
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBitrate(16_000)).unwrap();
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetVbr(true)).unwrap();
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetComplexity(10)).unwrap();
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetDtx(true)).unwrap();

        for _ in 0..8 {
            let len = opus_encode(&mut enc, &tone_mono, 960, &mut pkt).unwrap();
            assert_eq!(pkt[0] & 0xF8, 0x08);
            opus_decode_float(&mut dec, Some(&pkt[..len]), len, &mut out, 960, false).unwrap();
        }

        // Feed silence until DTX activates.
        let mut entered_dtx = false;
        for _ in 0..35 {
            let len = opus_encode(&mut enc, &silence_mono, 960, &mut pkt).unwrap();
            let mut in_dtx = false;
            opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::GetInDtx(&mut in_dtx)).unwrap();
            opus_decode_float(&mut dec, Some(&pkt[..len]), len, &mut out, 960, false).unwrap();
            if in_dtx {
                entered_dtx = true;
                break;
            }
        }
        assert!(entered_dtx, "SILK encoder must enter DTX on silence");

        // Request WB mid-DTX: TOC must stay NB while in_dtx remains true.
        opus_encoder_ctl(
            &mut enc,
            OpusEncoderCtlRequest::SetBandwidth(OPUS_BANDWIDTH_WIDEBAND),
        )
        .unwrap();
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBitrate(24_000)).unwrap();
        for _ in 0..10 {
            let len = opus_encode(&mut enc, &silence_mono, 960, &mut pkt).unwrap();
            let mut in_dtx = false;
            opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::GetInDtx(&mut in_dtx)).unwrap();
            if in_dtx {
                assert_eq!(
                    pkt[0] & 0xF8,
                    0x08,
                    "SILK bandwidth must not switch while encoder is in DTX"
                );
            }
            opus_decode_float(&mut dec, Some(&pkt[..len]), len, &mut out, 960, false).unwrap();
            assert!(out.iter().all(|s| s.is_finite()));
        }

        // Resume active speech (with brief 3-frame non-DTX pauses where SILK allows switching):
        // must exit DTX cleanly and complete the upward bandwidth switch out of NB.
        let mut switched_after_dtx = false;
        let mut exited_dtx = false;
        for f in 0..120 {
            let input = if (10..=12).contains(&f) || (50..=52).contains(&f) {
                &silence_mono
            } else {
                &tone_mono
            };
            let len = opus_encode(&mut enc, input, 960, &mut pkt).unwrap();
            let mut in_dtx = true;
            opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::GetInDtx(&mut in_dtx)).unwrap();
            if f >= 2 && !in_dtx {
                exited_dtx = true;
            }
            if (pkt[0] & 0xF8) != 0x08 {
                switched_after_dtx = true;
            }
            opus_decode_float(&mut dec, Some(&pkt[..len]), len, &mut out, 960, false).unwrap();
            assert!(out.iter().all(|s| s.is_finite() && s.abs() < 4.0));
        }
        assert!(exited_dtx, "SILK encoder must exit DTX when speech resumes");
        assert!(
            switched_after_dtx,
            "SILK encoder must complete bandwidth switch after exiting DTX"
        );
    }
}

/// Commit #29 (`93ac0e0651`): A malformed custom-signalling padded packet with `id == 248`
/// that fails validation (`base_len > 1275`) must not leak stale QEXT payload bytes into
/// the next valid non-padded custom frame (float and fixed-point/RES24).
#[cfg(all(feature = "enable_qext", feature = "custom_modes"))]
#[test]
fn custom_qext_rejected_padded_packet_does_not_poison_next_frame() {
    use opus_rs::custom::Mode;

    let mode = Mode::new(96_000, 1920).expect("96000/1920 custom mode");
    let view = mode.view();
    let mut enc = view.encoder(1).expect("custom encoder");
    let mut d0 = view.decoder(1).expect("baseline decoder");
    let mut d1 = view.decoder(1).expect("adversarial decoder");

    let pcm = make_sine_i16(1920, 1, 440.0, 96_000.0, 0.5);
    let mut cbase = vec![0u8; 200];
    let cbase_len = enc.encode(&pcm, &mut cbase).expect("custom encode");
    cbase.truncate(cbase_len);
    assert_eq!(
        cbase[0] & 0x03,
        0,
        "baseline custom packet must be non-padded code-0"
    );

    // Baseline 24-bit decode on clean decoder d0.
    let mut out_base = vec![0i32; 1920];
    let n0 = d0
        .decode_24(Some(&cbase), &mut out_base)
        .expect("baseline custom decode_24");
    assert_eq!(n0, 1920);

    // Construct malformed code-3 padded custom packet:
    // header = (cbase[0] & 0xFC) | 0x03, frame_count/pad = 0x41, pad_len = 101 (1 + 100),
    // base_payload = 1276 bytes (> 1275 -> BadArgument!), id = 248, qext_data = 100 bytes.
    let mut bad_pkt = Vec::with_capacity(3 + 1276 + 1 + 100);
    bad_pkt.push((cbase[0] & 0xFC) | 0x03);
    bad_pkt.push(0x41);
    bad_pkt.push(101u8);
    bad_pkt.resize(bad_pkt.len() + 1276, 0x55);
    bad_pkt.push(248u8);
    bad_pkt.push(0x00);
    for i in 1..100usize {
        bad_pkt.push(((i * 37 + 11) & 0xFF) as u8);
    }

    let mut out_after = vec![0i32; 1920];
    assert!(
        d1.decode_24(Some(&bad_pkt), &mut out_after).is_err(),
        "custom packet with base_len=1276 > 1275 must be rejected"
    );

    // Immediately decode valid non-padded cbase on d1: must match d0 bit-for-bit!
    let n_after = d1
        .decode_24(Some(&cbase), &mut out_after)
        .expect("valid custom packet after rejected padded packet");
    assert_eq!(n_after, 1920);
    assert_eq!(
        out_after, out_base,
        "rejected custom padded packet must not leak stale QEXT payload into the next frame"
    );

    // Also verify valid padded custom packets with id != 248 or padding > 12000 decode identically
    // to unpadded base packets (matching C celt/celt_decoder.c:1344-1349).
    for &(ext_id, ext_payload_len) in &[(247u8, 64usize), (248u8, 12_001usize)] {
        let mut d_clean = view.decoder(1).expect("clean decoder");
        let ext_total = 1 + ext_payload_len;
        let mut pkt = Vec::with_capacity(cbase.len() + ext_total + 128);
        pkt.push((cbase[0] & 0xFC) | 0x03);
        pkt.push(0x41);
        let mut rem = ext_total;
        while rem >= 254 {
            pkt.push(255);
            rem -= 254;
        }
        pkt.push(rem as u8);
        pkt.extend_from_slice(&cbase[1..]);
        pkt.push(ext_id);
        pkt.resize(pkt.len() + ext_payload_len, 0xA5);

        let mut out_clean = vec![0i32; 1920];
        let n = d_clean
            .decode_24(Some(&pkt), &mut out_clean)
            .expect("custom packet with ignored padding must decode cleanly");
        assert_eq!(n, 1920);
        assert_eq!(
            out_clean, out_base,
            "custom padding with id={ext_id} len={ext_payload_len} must be ignored identically to no QEXT"
        );
    }
}

/// Batch 2 (`7c798a7ad6`, `0b3a9fd06c`, `a186a194b9`, `316c675fa1`):
/// Standalone `osce` (without `deep_plc`/`dred` or weight tarballs) returns `OPUS_BAD_ARG` (-1)
/// on malformed DNN blobs in both single-stream and multistream decoders, and falls back
/// bit-identically to plain resampling when `SetOsceBwe(true)` is enabled without loaded models.
#[cfg(feature = "osce")]
#[test]
fn osce_standalone_bad_blob_and_no_model_bwe_fallback() {
    use opus_rs::c_style_api::opus_decoder::OpusDecoderCtlError;
    use opus_rs::c_style_api::opus_multistream::{
        OpusMultistreamDecoderCtlRequest, OpusMultistreamDecoderError,
        opus_multistream_decoder_create, opus_multistream_decoder_ctl,
    };

    // 1. Single-stream & multistream SetDnnBlob return BadArgument (-1) on invalid blob.
    let mut dec = opus_decoder_create(48_000, 1).unwrap();
    assert_eq!(
        opus_decoder_ctl(&mut dec, OpusDecoderCtlRequest::SetDnnBlob(&[1, 2, 3, 4])),
        Err(OpusDecoderCtlError::BadArgument)
    );
    let mut ms_dec = opus_multistream_decoder_create(48_000, 1, 1, 0, &[0]).unwrap();
    let ms_err = opus_multistream_decoder_ctl(
        &mut ms_dec,
        OpusMultistreamDecoderCtlRequest::SetDnnBlob(&[1, 2, 3, 4]),
    )
    .unwrap_err();
    assert_eq!(
        ms_err,
        OpusMultistreamDecoderError::DecoderCtl(OpusDecoderCtlError::BadArgument)
    );
    assert_eq!(ms_err.code(), -1);

    // 2. Without loaded models, SetOsceBwe(true) matches SetOsceBwe(false) bit-for-bit on WB SILK
    //    and Hybrid PLC, including across ResetState.
    for &(mode, bw, bitrate) in &[
        (MODE_SILK_ONLY, OPUS_BANDWIDTH_WIDEBAND, 24_000),
        (MODE_HYBRID, OPUS_BANDWIDTH_FULLBAND, 48_000),
    ] {
        let mut enc = opus_encoder_create(48_000, 1, OPUS_APPLICATION_VOIP).unwrap();
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetForceMode(mode)).unwrap();
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBandwidth(bw)).unwrap();
        opus_encoder_ctl(&mut enc, OpusEncoderCtlRequest::SetBitrate(bitrate)).unwrap();

        let pcm = make_sine_i16(960, 1, 700.0, 48_000.0, 0.4);
        let mut pkt = [0u8; 4000];
        let mut packets = Vec::new();
        for _ in 0..3 {
            let len = opus_encode(&mut enc, &pcm, 960, &mut pkt).unwrap();
            packets.push(pkt[..len].to_vec());
        }

        let mut d_bwe = opus_decoder_create(48_000, 1).unwrap();
        opus_decoder_ctl(&mut d_bwe, OpusDecoderCtlRequest::SetOsceBwe(true)).unwrap();
        opus_decoder_ctl(&mut d_bwe, OpusDecoderCtlRequest::SetComplexity(7)).unwrap();
        opus_decoder_ctl(&mut d_bwe, OpusDecoderCtlRequest::ResetState).unwrap();

        let mut d_plain = opus_decoder_create(48_000, 1).unwrap();
        opus_decoder_ctl(&mut d_plain, OpusDecoderCtlRequest::SetOsceBwe(false)).unwrap();
        opus_decoder_ctl(&mut d_plain, OpusDecoderCtlRequest::SetComplexity(7)).unwrap();
        opus_decoder_ctl(&mut d_plain, OpusDecoderCtlRequest::ResetState).unwrap();

        let mut out_bwe = [0.0f32; 960];
        let mut out_plain = [0.0f32; 960];
        for p in &packets {
            opus_decode_float(&mut d_bwe, Some(p), p.len(), &mut out_bwe, 960, false).unwrap();
            opus_decode_float(&mut d_plain, Some(p), p.len(), &mut out_plain, 960, false).unwrap();
            assert_eq!(
                out_bwe.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                out_plain.iter().map(|v| v.to_bits()).collect::<Vec<_>>()
            );
        }
        // Conceal lost frame: must remain bit-identical without loaded models.
        opus_decode_float(&mut d_bwe, None, 0, &mut out_bwe, 960, false).unwrap();
        opus_decode_float(&mut d_plain, None, 0, &mut out_plain, 960, false).unwrap();
        assert_eq!(
            out_bwe.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            out_plain.iter().map(|v| v.to_bits()).collect::<Vec<_>>()
        );
    }
}

/// Batch 2 (`423b2ec805`, `9bac46c899`): Verify build-time max ambisonic order gating and
/// exact `BadArgument` vs `Unimplemented` error codes.
#[test]
fn hoa_projection_max_order_gating_and_error_codes() {
    use opus_rs::c_style_api::mapping_matrix::MAPPING_MATRIX_MAX_AMBISONIC_ORDER;
    use opus_rs::c_style_api::projection::{
        OpusProjectionEncoderError, opus_projection_ambisonics_encoder_create,
        opus_projection_ambisonics_encoder_get_size,
    };

    // Non-family-3 must return BadArgument (not Unimplemented).
    assert_eq!(
        opus_projection_ambisonics_encoder_create(48_000, 4, 0, OPUS_APPLICATION_AUDIO)
            .unwrap_err(),
        OpusProjectionEncoderError::BadArgument
    );
    // Order 0 (1ch, 3ch) and order 13 (196ch) must return Unimplemented and get_size() == None.
    for ch in [1usize, 3, 196, 198] {
        assert!(opus_projection_ambisonics_encoder_get_size(ch, 3).is_none());
        assert_eq!(
            opus_projection_ambisonics_encoder_create(48_000, ch, 3, OPUS_APPLICATION_AUDIO)
                .unwrap_err(),
            OpusProjectionEncoderError::Unimplemented
        );
    }

    // Highest compiled-in order must succeed; next order must return Unimplemented.
    let max_ch = (MAPPING_MATRIX_MAX_AMBISONIC_ORDER + 1).pow(2);
    assert!(opus_projection_ambisonics_encoder_get_size(max_ch, 3).is_some());
    assert!(
        opus_projection_ambisonics_encoder_create(48_000, max_ch, 3, OPUS_APPLICATION_AUDIO)
            .is_ok()
    );
    let next_ch = (MAPPING_MATRIX_MAX_AMBISONIC_ORDER + 2).pow(2);
    assert!(opus_projection_ambisonics_encoder_get_size(next_ch, 3).is_none());
    assert_eq!(
        opus_projection_ambisonics_encoder_create(48_000, next_ch, 3, OPUS_APPLICATION_AUDIO)
            .unwrap_err(),
        OpusProjectionEncoderError::Unimplemented
    );
}


