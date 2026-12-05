//! Tests ported from `tests/test_opus_projection.c` (updated through upstream
//! commits `423b2ec805` and `9bac46c899`).
//!
//! Covers:
//! - Creation argument validation for all channel counts (0..255) & mapping families
//! - Exact `BadArgument` vs `Unimplemented` vs `Ok` for `get_size`, `create`, and `init`
//! - Matrix transpose & Q15 orthogonality round-trip SNR (>= 35 dB) for orders 1..=max
//! - Synthetic ambisonic encode/decode round-trip SNR (>= 12 dB) for orders 1..=max
//! - Arbitrary-order decoder independence (6th/12th order decoding in default max-order-5 build)
//! - Oversized demixing matrix rejection without panicking

use opus_rs::c_style_api::mapping_matrix::{
    MAPPING_MATRIX_MAX_AMBISONIC_ORDER, mapping_matrix_get_ambisonic, mapping_matrix_init,
    mapping_matrix_init_transposed, mapping_matrix_multiply_channel_in_short,
    mapping_matrix_multiply_channel_out_short,
};
use opus_rs::c_style_api::opus_multistream::OpusMultistreamEncoderCtlRequest;
use opus_rs::c_style_api::projection::{
    OpusProjectionDecoderError, OpusProjectionEncoderCtlRequest, OpusProjectionEncoderError,
    opus_projection_ambisonics_encoder_create, opus_projection_ambisonics_encoder_get_size,
    opus_projection_ambisonics_encoder_init, opus_projection_decode,
    opus_projection_decoder_create, opus_projection_decoder_get_size, opus_projection_encode,
    opus_projection_encoder_ctl,
};

const BUFFER_SIZE: usize = 960;
const MAX_DATA_BYTES: usize = 32768;
const OPUS_APPLICATION_AUDIO: i32 = 2049;
const MATRIX_ROUNDTRIP_MIN_SNR_DB: f64 = 35.0;
const CODEC_ROUNDTRIP_MIN_SNR_DB: f64 = 12.0;

/// Simple LCG for deterministic pseudo-random numbers.
struct FastRand {
    seed: u32,
}

impl FastRand {
    fn new(seed: u32) -> Self {
        Self { seed }
    }

    fn next(&mut self) -> u32 {
        self.seed = self.seed.wrapping_mul(1664525).wrapping_add(1013904223);
        self.seed
    }
}

fn expected_creation_result(
    channels: usize,
    mapping_family: u8,
) -> Result<(), OpusProjectionEncoderError> {
    let order_plus_one = (channels as f64).sqrt().floor() as usize;
    let acn_channels = order_plus_one * order_plus_one;
    let nondiegetic_channels = channels.saturating_sub(acn_channels);

    // Matches upstream C `tests/test_opus_projection.c:218-224` (`9bac46c899`).
    if mapping_family != 3
        || !(1..=15).contains(&order_plus_one)
        || (nondiegetic_channels != 0 && nondiegetic_channels != 2)
    {
        Err(OpusProjectionEncoderError::BadArgument)
    } else if !(2..=MAPPING_MATRIX_MAX_AMBISONIC_ORDER + 1).contains(&order_plus_one) {
        Err(OpusProjectionEncoderError::Unimplemented)
    } else {
        Ok(())
    }
}

/// Tests that the projection encoder/decoder creation and init validate channel
/// counts and mapping families identically to upstream `9bac46c899`.
#[test]
fn creation_arguments_validate_channel_counts() {
    let (mut reusable_enc, _, _) =
        opus_projection_ambisonics_encoder_create(48_000, 4, 3, OPUS_APPLICATION_AUDIO)
            .expect("reusable encoder");

    for mapping_family in [0u8, 1, 2, 3, 4, 255] {
        for channels in 0..255 {
            let expected = expected_creation_result(channels, mapping_family);

            let size = opus_projection_ambisonics_encoder_get_size(channels, mapping_family);
            assert_eq!(
                size.is_some(),
                expected.is_ok(),
                "get_size mismatch for channels={channels}, family={mapping_family}"
            );

            let create_res = opus_projection_ambisonics_encoder_create(
                48_000,
                channels,
                mapping_family,
                OPUS_APPLICATION_AUDIO,
            );

            let init_res = opus_projection_ambisonics_encoder_init(
                &mut reusable_enc,
                48_000,
                channels,
                mapping_family,
                OPUS_APPLICATION_AUDIO,
            );

            match expected {
                Ok(()) => {
                    let (mut encoder, streams, coupled_streams) = create_res.unwrap_or_else(|e| {
                        panic!("create failed for valid channels={channels}: {e:?}")
                    });
                    let (init_streams, init_coupled) = init_res.unwrap_or_else(|e| {
                        panic!("init failed for valid channels={channels}: {e:?}")
                    });
                    assert_eq!((streams, coupled_streams), (init_streams, init_coupled));

                    let mut matrix_size = 0usize;
                    opus_projection_encoder_ctl(
                        &mut encoder,
                        OpusProjectionEncoderCtlRequest::GetDemixingMatrixSize(&mut matrix_size),
                    )
                    .expect("GetDemixingMatrixSize");
                    assert!(matrix_size > 0);

                    let mut gain = -1i32;
                    opus_projection_encoder_ctl(
                        &mut encoder,
                        OpusProjectionEncoderCtlRequest::GetDemixingMatrixGain(&mut gain),
                    )
                    .expect("GetDemixingMatrixGain");
                    assert_eq!(gain, 0);

                    let mut matrix = vec![0u8; matrix_size];
                    opus_projection_encoder_ctl(
                        &mut encoder,
                        OpusProjectionEncoderCtlRequest::GetDemixingMatrix(&mut matrix),
                    )
                    .expect("GetDemixingMatrix");

                    let decoder_result = opus_projection_decoder_create(
                        48_000,
                        channels,
                        streams,
                        coupled_streams,
                        &matrix,
                    );
                    assert!(
                        decoder_result.is_ok(),
                        "Decoder creation failed for valid channels: {channels}"
                    );
                }
                Err(expected_err) => {
                    assert_eq!(
                        create_res.unwrap_err(),
                        expected_err,
                        "create error mismatch for channels={channels}, family={mapping_family}"
                    );
                    assert_eq!(
                        init_res.unwrap_err(),
                        expected_err,
                        "init error mismatch for channels={channels}, family={mapping_family}"
                    );
                }
            }
        }
    }

    // Explicitly verify build-time max-order boundary (`9bac46c899`).
    #[cfg(not(feature = "hoa_order_6"))]
    {
        assert_eq!(MAPPING_MATRIX_MAX_AMBISONIC_ORDER, 5);
        for order in 6..=12 {
            for extra in [0usize, 2] {
                let channels = (order + 1) * (order + 1) + extra;
                assert!(opus_projection_ambisonics_encoder_get_size(channels, 3).is_none());
                assert_eq!(
                    opus_projection_ambisonics_encoder_create(
                        48_000,
                        channels,
                        3,
                        OPUS_APPLICATION_AUDIO
                    )
                    .unwrap_err(),
                    OpusProjectionEncoderError::Unimplemented
                );
            }
        }
    }

    #[cfg(feature = "hoa_order_12")]
    {
        assert_eq!(MAPPING_MATRIX_MAX_AMBISONIC_ORDER, 12);
        for order in 1..=12 {
            let channels = (order + 1) * (order + 1);
            assert!(opus_projection_ambisonics_encoder_get_size(channels, 3).is_some());
        }
        for channels in [1usize, 3, 196, 198, 225, 227] {
            assert!(opus_projection_ambisonics_encoder_get_size(channels, 3).is_none());
            assert_eq!(
                opus_projection_ambisonics_encoder_create(
                    48_000,
                    channels,
                    3,
                    OPUS_APPLICATION_AUDIO
                )
                .unwrap_err(),
                OpusProjectionEncoderError::Unimplemented
            );
        }
    }
}

/// Generates deterministic pseudo-random music for testing.
fn generate_music(buf: &mut [i16], channels: usize, rng: &mut FastRand) {
    let frame_count = buf.len() / channels;
    let mut a = vec![0i32; channels];
    let mut b = vec![0i32; channels];
    let mut c = vec![0i32; channels];
    let mut d = vec![0i32; channels];
    let mut j: u32 = 0;

    for i in 0..frame_count {
        for k in 0..channels {
            let v_base = (((j.wrapping_mul((j >> 12) ^ ((j >> 10 | j >> 12) & 26 & j >> 7))) & 128)
                .wrapping_add(128) as i32)
                << 15;
            let r = rng.next();
            let mut v = v_base.wrapping_add((r & 65535) as i32);
            v = v.wrapping_sub((r >> 16) as i32);

            b[k] = v
                .wrapping_sub(a[k])
                .wrapping_add((b[k].wrapping_mul(61).wrapping_add(32)) >> 6);
            a[k] = v;
            c[k] = (30i32
                .wrapping_mul(c[k].wrapping_add(b[k]).wrapping_add(d[k]))
                .wrapping_add(32))
                >> 6;
            d[k] = b[k];
            let sample = (c[k].wrapping_add(128)) >> 8;
            buf[i * channels + k] = sample.clamp(-32768, 32767) as i16;

            if i % 6 == 0 {
                j = j.wrapping_add(1);
            }
        }
    }
}

fn generate_tone(buf: &mut [f64], f0: f64, amplitude: f64) {
    const PARTIAL_GAIN: [f64; 4] = [1.0, 0.5, 0.33, 0.2];
    let mut norm = 0.0;
    let mut nb_partials = 0usize;
    for (p, &g) in PARTIAL_GAIN.iter().enumerate() {
        if f0 * (p + 1) as f64 > 18_000.0 {
            break;
        }
        norm += g;
        nb_partials += 1;
    }
    buf.fill(0.0);
    for (p, &partial) in PARTIAL_GAIN.iter().take(nb_partials).enumerate() {
        let w = 2.0 * std::f64::consts::PI * f0 * (p + 1) as f64 / 48_000.0;
        let g = amplitude * 32_767.0 * partial / norm;
        for (i, sample) in buf.iter_mut().enumerate() {
            *sample += g * (w * i as f64).sin();
        }
    }
}

fn quantize_to_short(acc: &[f64], buf: &mut [i16]) {
    for (out, &val) in buf.iter_mut().zip(acc.iter()) {
        let v = (val + 0.5).floor().clamp(-32_768.0, 32_767.0);
        *out = v as i16;
    }
}

fn sh_acn_sn3d(order: usize, az: f64, el: f64, y: &mut [f64]) {
    let ct = el.sin();
    let st = el.cos();
    for m in 0..=order {
        let cos_maz = (m as f64 * az).cos();
        let sin_maz = (m as f64 * az).sin();
        let mut pmm = 1.0;
        for k in 1..=m {
            pmm *= (2 * k - 1) as f64 * st;
        }
        let mut p_prev1 = 0.0;
        let mut p_prev2 = 0.0;
        for n in m..=order {
            let p = if n == m {
                pmm
            } else if n == m + 1 {
                ct * (2 * m + 1) as f64 * pmm
            } else {
                ((2 * n - 1) as f64 * ct * p_prev1 - (n + m - 1) as f64 * p_prev2)
                    / (n - m) as f64
            };
            let mut norm = if m == 0 { 1.0 } else { 2.0f64.sqrt() };
            for k in (n - m + 1)..=(n + m) {
                norm /= (k as f64).sqrt();
            }
            y[n * n + n + m] = norm * p * cos_maz;
            if m > 0 {
                y[n * n + n - m] = norm * p * sin_maz;
            }
            p_prev2 = p_prev1;
            p_prev1 = p;
        }
    }
}

fn generate_ambisonic(buf: &mut [i16], frame_size: usize, channels: usize, order: usize) {
    const AZIMUTH: [f64; 4] = [0.35, 2.20, -1.40, -2.85];
    const ELEVATION: [f64; 4] = [0.20, -0.55, 0.95, -0.15];
    let nb_acn = (order + 1) * (order + 1);
    let mut y = vec![0.0; nb_acn];
    let mut src = vec![0.0; frame_size];
    let mut acc = vec![0.0; frame_size * channels];

    for s in 0..4 {
        generate_tone(&mut src, 220.0 * 2.0f64.powf(0.5 * s as f64), 0.25 / 4.0);
        sh_acn_sn3d(order, AZIMUTH[s], ELEVATION[s], &mut y);
        for i in 0..frame_size {
            for c in 0..nb_acn {
                acc[i * channels + c] += y[c] * src[i];
            }
            if nb_acn + s < channels {
                acc[i * channels + nb_acn + s] += src[i];
            }
        }
    }
    quantize_to_short(&acc, buf);
}

fn generate_ambisonic_diffuse(buf: &mut [i16], frame_size: usize, channels: usize) {
    let mut src = vec![0.0; frame_size];
    let mut acc = vec![0.0; frame_size * channels];
    for c in 0..channels {
        generate_tone(&mut src, 150.0 + 31.0 * c as f64, 1.0 / 16.0);
        for i in 0..frame_size {
            acc[i * channels + c] = src[i];
        }
    }
    quantize_to_short(&acc, buf);
}

fn compute_snr(reference: &[i16], test: &[i16]) -> f64 {
    assert_eq!(reference.len(), test.len());
    let mut signal = 0.0;
    let mut noise = 0.0;
    for (&r, &t) in reference.iter().zip(test.iter()) {
        let rf = f64::from(r);
        let d = f64::from(t) - rf;
        signal += rf * rf;
        noise += d * d;
    }
    assert!(signal > 0.0, "reference signal energy must be positive");
    if noise == 0.0 {
        return 999.0;
    }
    10.0 * (signal / noise).log10()
}

/// Checks that every compiled-in ambisonic mixing matrix and its transposed
/// demixing matrix invert each other to within Q15 (>= 35 dB SNR).
#[test]
fn ambisonic_matrix_transpose_and_orthogonality_roundtrip() {
    for order in 1..=MAPPING_MATRIX_MAX_AMBISONIC_ORDER {
        let table = mapping_matrix_get_ambisonic(order).expect("compiled order");
        let channels = (order + 1) * (order + 1) + 2;
        assert_eq!(table.rows, channels);
        assert_eq!(table.cols, channels);
        assert_eq!(table.gain_db, 0);

        let data_bytes = table.data.len() * core::mem::size_of::<i16>();
        let mixing = mapping_matrix_init(table.rows, table.cols, table.gain_db, table.data, data_bytes);
        let demixing = mapping_matrix_init_transposed(
            table.cols,
            table.rows,
            table.gain_db,
            table.data,
            data_bytes,
        );
        let mix_view = mixing.as_view();
        let demix_view = demixing.as_view();
        for row in 0..channels {
            for col in 0..channels {
                assert_eq!(
                    demix_view.cell(row, col),
                    mix_view.cell(col, row),
                    "order {order}: demixing({row}, {col}) != mixing({col}, {row})"
                );
            }
        }

        let frame_size = 240usize;
        let mut input = vec![0i16; frame_size * channels];
        let mut sectors = vec![0.0f32; frame_size * channels];
        let mut output = vec![0i16; frame_size * channels];
        generate_ambisonic_diffuse(&mut input, frame_size, channels);

        for i in 0..channels {
            mapping_matrix_multiply_channel_in_short(
                mix_view,
                &input,
                channels,
                &mut sectors[i..],
                i,
                channels,
                frame_size,
            );
        }
        for i in 0..channels {
            mapping_matrix_multiply_channel_out_short(
                demix_view,
                &sectors[i..],
                i,
                channels,
                &mut output,
                channels,
                frame_size,
            );
        }

        let snr = compute_snr(&input, &output);
        assert!(
            snr >= MATRIX_ROUNDTRIP_MIN_SNR_DB,
            "order {order} matrix roundtrip SNR {snr:.2} dB < {MATRIX_ROUNDTRIP_MIN_SNR_DB} dB"
        );
    }
}

/// Tests synthetic ambisonic encode/decode round-trip SNR across all compiled-in
/// orders (1..=5 in default builds, 1..=12 under `--features hoa_order_12`).
#[test]
fn ambisonic_encode_decode_roundtrip_snr() {
    const NB_TEST_FRAMES: usize = 4;
    let total_samples = NB_TEST_FRAMES * BUFFER_SIZE;

    for order in 1..=MAPPING_MATRIX_MAX_AMBISONIC_ORDER {
        for nondiegetic in [false, true] {
            let channels = (order + 1) * (order + 1) + if nondiegetic { 2 } else { 0 };
            let (mut encoder, streams, coupled) = opus_projection_ambisonics_encoder_create(
                48_000,
                channels,
                3,
                OPUS_APPLICATION_AUDIO,
            )
            .unwrap_or_else(|e| panic!("order {order} ({channels}ch) create failed: {e:?}"));

            let bitrate_per_channel = 64_000i32;
            opus_projection_encoder_ctl(
                &mut encoder,
                OpusProjectionEncoderCtlRequest::Multistream(
                    OpusMultistreamEncoderCtlRequest::SetBitrate(
                        bitrate_per_channel * channels as i32,
                    ),
                ),
            )
            .expect("SetBitrate");

            let mut lookahead = 0i32;
            opus_projection_encoder_ctl(
                &mut encoder,
                OpusProjectionEncoderCtlRequest::Multistream(
                    OpusMultistreamEncoderCtlRequest::GetLookahead(&mut lookahead),
                ),
            )
            .expect("GetLookahead");
            let lookahead = lookahead as usize;

            let mut gain = -1i32;
            opus_projection_encoder_ctl(
                &mut encoder,
                OpusProjectionEncoderCtlRequest::GetDemixingMatrixGain(&mut gain),
            )
            .expect("GetDemixingMatrixGain");
            assert_eq!(gain, 0);

            let mut matrix_size = 0usize;
            opus_projection_encoder_ctl(
                &mut encoder,
                OpusProjectionEncoderCtlRequest::GetDemixingMatrixSize(&mut matrix_size),
            )
            .expect("GetDemixingMatrixSize");

            let mut matrix = vec![0u8; matrix_size];
            opus_projection_encoder_ctl(
                &mut encoder,
                OpusProjectionEncoderCtlRequest::GetDemixingMatrix(&mut matrix),
            )
            .expect("GetDemixingMatrix");

            let mut decoder =
                opus_projection_decoder_create(48_000, channels, streams, coupled, &matrix)
                    .expect("decoder create");

            let max_data_bytes = (streams + coupled) * 1500 + 1024;
            let mut input = vec![0i16; total_samples * channels];
            let mut output = vec![0i16; total_samples * channels];
            let mut packet = vec![0u8; max_data_bytes];
            generate_ambisonic(&mut input, total_samples, channels, order);

            for frame in 0..NB_TEST_FRAMES {
                let in_slice = &input[frame * BUFFER_SIZE * channels..(frame + 1) * BUFFER_SIZE * channels];
                let out_slice =
                    &mut output[frame * BUFFER_SIZE * channels..(frame + 1) * BUFFER_SIZE * channels];
                let len = opus_projection_encode(&mut encoder, in_slice, BUFFER_SIZE, &mut packet)
                    .expect("encode");
                assert!(len > 0 && len <= max_data_bytes);
                let decoded =
                    opus_projection_decode(&mut decoder, &packet, len, out_slice, BUFFER_SIZE, false)
                        .expect("decode");
                assert_eq!(decoded, BUFFER_SIZE);
            }

            let start = BUFFER_SIZE;
            let count = total_samples - lookahead - start;
            let snr = compute_snr(
                &input[start * channels..(start + count) * channels],
                &output[(start + lookahead) * channels..(start + lookahead + count) * channels],
            );
            assert!(
                snr >= CODEC_ROUNDTRIP_MIN_SNR_DB,
                "order {order} ({channels}ch, nondiegetic={nondiegetic}) SNR {snr:.2} dB < {CODEC_ROUNDTRIP_MIN_SNR_DB} dB"
            );
        }
    }
}

/// Verifies that `OpusProjectionDecoder` supports arbitrary stream-supplied
/// demixing matrices (including 6th and 12th order) even in default max-order-5
/// builds, and rejects oversized matrices (`> 65_004` bytes) with `BadArgument`.
#[test]
fn decoder_supports_arbitrary_orders_independently_of_encoder_max_order() {
    for (channels, streams, coupled) in [
        (49usize, 25usize, 24usize), // 6th order ACN
        (51, 26, 25),                // 6th order + stereo
        (171, 86, 85),               // 12th order + stereo (max RFC 8486 order)
    ] {
        let nb_input_streams = streams + coupled;
        assert_eq!(nb_input_streams, channels);
        assert!(opus_projection_decoder_get_size(channels, streams, coupled).is_some());

        // Identity Q15 demixing matrix (column-major: channels x nb_input_streams)
        let mut matrix = vec![0u8; channels * nb_input_streams * 2];
        for i in 0..channels {
            let offset = (channels * i + i) * 2;
            let bytes = 32_767i16.to_le_bytes();
            matrix[offset] = bytes[0];
            matrix[offset + 1] = bytes[1];
        }

        let mut decoder =
            opus_projection_decoder_create(48_000, channels, streams, coupled, &matrix)
                .unwrap_or_else(|e| panic!("decoder create failed for {channels}ch: {e:?}"));

        // Decode PLC frame (empty packet) to exercise full demixing pipeline without needing encoder
        let mut pcm_out = vec![0i16; BUFFER_SIZE * channels];
        let decoded = opus_projection_decode(&mut decoder, &[], 0, &mut pcm_out, BUFFER_SIZE, false)
            .unwrap_or_else(|e| panic!("decoder decode failed for {channels}ch: {e:?}"));
        assert_eq!(decoded, BUFFER_SIZE);
    }

    // 13th order (196x196x2 = 76_832 > 65_004) must fail cleanly with BadArgument (no panic)
    assert!(opus_projection_decoder_get_size(196, 98, 98).is_none());
    let oversized = vec![0u8; 196 * 196 * 2];
    assert_eq!(
        opus_projection_decoder_create(48_000, 196, 98, 98, &oversized).unwrap_err(),
        OpusProjectionDecoderError::BadArgument
    );
}

/// Tests the full encode/decode pipeline with generated audio.
#[test]
fn encode_decode_pipeline() {
    let channels = 18; // 3rd order + 2 non-diegetic
    let bitrate_per_stream = 64 * 1000;

    let (mut encoder, streams, coupled) =
        opus_projection_ambisonics_encoder_create(48000, channels, 3, OPUS_APPLICATION_AUDIO)
            .expect("encoder creation");

    let total_bitrate = bitrate_per_stream * (streams + coupled) as i32;
    opus_projection_encoder_ctl(
        &mut encoder,
        OpusProjectionEncoderCtlRequest::Multistream(OpusMultistreamEncoderCtlRequest::SetBitrate(
            total_bitrate,
        )),
    )
    .expect("set bitrate");

    let mut matrix_size = 0usize;
    opus_projection_encoder_ctl(
        &mut encoder,
        OpusProjectionEncoderCtlRequest::GetDemixingMatrixSize(&mut matrix_size),
    )
    .expect("GetDemixingMatrixSize");

    let mut matrix = vec![0u8; matrix_size];
    opus_projection_encoder_ctl(
        &mut encoder,
        OpusProjectionEncoderCtlRequest::GetDemixingMatrix(&mut matrix),
    )
    .expect("GetDemixingMatrix");

    let mut decoder = opus_projection_decoder_create(48000, channels, streams, coupled, &matrix)
        .expect("decoder creation");

    let mut buffer_in = vec![0i16; BUFFER_SIZE * channels];
    let mut rng = FastRand::new(12345);
    generate_music(&mut buffer_in, channels, &mut rng);

    let mut data = vec![0u8; MAX_DATA_BYTES];
    let len =
        opus_projection_encode(&mut encoder, &buffer_in, BUFFER_SIZE, &mut data).expect("encode");
    assert!(len > 0 && len <= MAX_DATA_BYTES);

    let mut buffer_out = vec![0i16; BUFFER_SIZE * channels];
    let out_samples = opus_projection_decode(
        &mut decoder,
        &data,
        len,
        &mut buffer_out,
        BUFFER_SIZE,
        false,
    )
    .expect("decode");
    assert_eq!(out_samples, BUFFER_SIZE);
}

#[test]
fn projection_multistream_ctl_exposes_encoder_getters() {
    let channels = 18;
    let (mut encoder, _, _) =
        opus_projection_ambisonics_encoder_create(48_000, channels, 3, OPUS_APPLICATION_AUDIO)
            .expect("encoder creation");

    let mut application = 0;
    opus_projection_encoder_ctl(
        &mut encoder,
        OpusProjectionEncoderCtlRequest::Multistream(
            OpusMultistreamEncoderCtlRequest::GetApplication(&mut application),
        ),
    )
    .expect("get application via projection");
    assert_eq!(application, OPUS_APPLICATION_AUDIO);
}
