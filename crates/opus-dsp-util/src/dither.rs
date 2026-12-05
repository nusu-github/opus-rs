//! 4th-order F-weighted IIR noise-shaped TPDF dither (`f32 -> i16`) with digital silence muting,
//! matching `xiph/opus-tools/src/opusdec.c:shape_dither_toshort`.

use crate::DspUtilError;

const MIN_SAMPLE_RATE: u32 = 100;
const MAX_SAMPLE_RATE: u32 = 768_000;
const MAX_CHANNELS: usize = 255;

/// Headroom gains indexed by rate profile (`48000`, `44100`, other).
const GAINS: [f32; 3] = [32768.0 - 15.0, 32768.0 - 15.0, 32768.0 - 3.0];

/// 4th-order IIR noise-shaping coefficients `[b0, b1, b2, b3, a0, a1, a2, a3]`
/// from `xiph/opus-tools/src/opusdec.c:182-191`.
const FCOEF: [[f32; 8]; 3] = [
    // 48000 Hz
    [
        2.2374, -0.7339, -0.1251, -0.6033, 0.9030, 0.0116, -0.5853, -0.2571,
    ],
    // 44100 Hz
    [
        2.2061, -0.4706, -0.2534, -0.6214, 1.0587, 0.0676, -0.6054, -0.2738,
    ],
    // Lowpass / other rates
    [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
];

const INITIAL_RNG_SEED: u32 = 22222;
const INITIAL_MUTE: i32 = 960;

/// 4th-order noise-shaped TPDF dither quantizer (`f32 -> i16`) with exact digital silence muting.
#[derive(Debug, Clone)]
pub struct NoiseShapedDither {
    channels: usize,
    sample_rate: u32,
    rate_idx: usize,
    b_buf: Vec<f32>,
    a_buf: Vec<f32>,
    mute: i32,
    rng_seed: u32,
}

impl NoiseShapedDither {
    /// Creates a new `NoiseShapedDither` for `channels` (`1..=255`) at `sample_rate` Hz.
    pub fn new(channels: usize, sample_rate: u32) -> Result<Self, DspUtilError> {
        if channels == 0 || channels > MAX_CHANNELS {
            return Err(DspUtilError::InvalidChannels(channels));
        }
        if !(MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&sample_rate) {
            return Err(DspUtilError::InvalidSampleRate(sample_rate));
        }
        let rate_idx = match sample_rate {
            48_000 => 0,
            44_100 => 1,
            _ => 2,
        };
        Ok(Self {
            channels,
            sample_rate,
            rate_idx,
            b_buf: vec![0.0f32; channels * 4],
            a_buf: vec![0.0f32; channels * 4],
            mute: INITIAL_MUTE,
            rng_seed: INITIAL_RNG_SEED,
        })
    }

    /// Number of interleaved channels configured.
    #[inline]
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Sample rate in Hz.
    #[inline]
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Resets filter delay lines and silence mute state (e.g. across chained streams).
    pub fn reset(&mut self) {
        self.b_buf.fill(0.0);
        self.a_buf.fill(0.0);
        self.mute = INITIAL_MUTE;
    }

    #[inline]
    fn fast_rand(&mut self) -> u32 {
        self.rng_seed = self
            .rng_seed
            .wrapping_mul(96_314_165)
            .wrapping_add(907_633_515);
        self.rng_seed
    }

    /// Applies 4th-order noise-shaped TPDF dithering and saturating `i16` quantization.
    ///
    /// Both `input.len()` and `output.len()` must be equal and a multiple of `channels`.
    pub fn dither_to_i16(&mut self, input: &[f32], output: &mut [i16]) -> Result<(), DspUtilError> {
        let ch = self.channels;
        if input.len() != output.len() || !input.len().is_multiple_of(ch) {
            return Err(DspUtilError::MalformedHeader);
        }
        let n_frames = input.len() / ch;
        let gain = GAINS[self.rate_idx];
        let coef = &FCOEF[self.rate_idx];
        let inv_u32_max: f32 = 1.0f32 / (u32::MAX as f32);

        let mut mute = self.mute;
        if mute > 64 {
            self.a_buf.fill(0.0);
        }

        for i in 0..n_frames {
            let mut silent = true;
            for c in 0..ch {
                let idx = i * ch + c;
                let raw_x = input[idx];
                let x = if raw_x.is_nan() {
                    0.0f32
                } else {
                    raw_x.clamp(-4.0f32, 4.0f32)
                };
                silent &= x == 0.0f32;

                let mut s = x * gain;
                let base = c * 4;

                let mut err = 0.0f32;
                for j in 0..4 {
                    err += coef[j] * self.b_buf[base + j] - coef[j + 4] * self.a_buf[base + j];
                }

                self.a_buf[base + 3] = self.a_buf[base + 2];
                self.a_buf[base + 2] = self.a_buf[base + 1];
                self.a_buf[base + 1] = self.a_buf[base];
                self.a_buf[base] = err;

                self.b_buf[base + 3] = self.b_buf[base + 2];
                self.b_buf[base + 2] = self.b_buf[base + 1];
                self.b_buf[base + 1] = self.b_buf[base];

                s -= err;

                let r1 = (self.fast_rand() as f32) * inv_u32_max;
                let r2 = (self.fast_rand() as f32) * inv_u32_max;
                let r = if mute > 16 { 0.0f32 } else { r1 - r2 };

                let sr = s + r;
                let clamped = if sr.is_finite() {
                    sr.clamp(-32768.0f32, 32767.0f32)
                } else {
                    0.0f32
                };
                let si = clamped.round_ties_even() as i32;
                output[idx] = si as i16;

                self.b_buf[base] = if mute > 16 {
                    0.0f32
                } else {
                    ((si as f32) - s).clamp(-1.5f32, 1.5f32)
                };
            }
            mute = mute.saturating_add(1);
            if !silent {
                mute = 0;
            }
        }
        self.mute = mute.min(INITIAL_MUTE);
        Ok(())
    }
}

/// Clean `--no-dither` float-to-`i16` quantizer with NaN-safe strict saturation to `[-32768, 32767]`
/// (matching `xiph/opus-tools/src/opusdec.c:510`).
pub fn quantize_i16_no_dither(input: &[f32], output: &mut [i16]) -> Result<(), DspUtilError> {
    if input.len() != output.len() {
        return Err(DspUtilError::MalformedHeader);
    }
    for (&x, dst) in input.iter().zip(output.iter_mut()) {
        let v = if x.is_nan() {
            0.0f32
        } else {
            (x * 32768.0f32).clamp(-32768.0f32, 32767.0f32)
        };
        *dst = v.round_ties_even() as i16;
    }
    Ok(())
}
