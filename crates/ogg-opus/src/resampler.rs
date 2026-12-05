//! Pure-Rust Kaiser-windowed polyphase / oversampled sinc resampler (`100..=768_000` Hz).
//!
//! Designed for zero-dependency, `#![forbid(unsafe_code)]` resampling to 48 kHz inside
//! [`crate::OggOpusEncoder`] with exact integer `output_latency` so encoder `pre_skip`
//! compensates resampler group delay with zero phase drift.

use crate::OggOpusError;

const MIN_SAMPLE_RATE: u32 = 100;
const MAX_SAMPLE_RATE: u32 = 768_000;
const MAX_EXACT_PHASES: u64 = 1024;
const OVERSAMPLE_PHASES: usize = 256;
const KAISER_BETA: f64 = 7.0;

#[derive(Debug, Clone)]
enum FilterBank {
    /// Exact polyphase bank when rational `den_rate <= 1024` (covers all standard audio rates).
    Exact {
        filt_len: usize,
        table: Vec<f32>,
    },
    /// Oversampled 256-phase linearly interpolated bank when `den_rate > 1024`.
    Oversampled {
        filt_len: usize,
        oversample: usize,
        table: Vec<f32>,
    },
}

/// Streaming Kaiser-windowed sinc resampler supporting arbitrary integer sample rates.
#[derive(Debug, Clone)]
pub struct SincResampler {
    channels: usize,
    in_rate: u32,
    out_rate: u32,
    num_rate: u64,
    den_rate: u64,
    half_len: usize,
    output_latency: usize,
    bank: FilterBank,
    in_buf: Vec<f32>,
    in_base: i64,
    out_index: u64,
}

impl SincResampler {
    /// Creates a new streaming resampler converting `in_rate` Hz interleaved audio to
    /// `out_rate` Hz interleaved audio.
    pub fn new(channels: usize, in_rate: u32, out_rate: u32) -> Result<Self, OggOpusError> {
        if channels == 0
            || channels > 255
            || !(MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&in_rate)
            || !(MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&out_rate)
        {
            return Err(OggOpusError::BadArg);
        }

        let g = gcd_u32(in_rate, out_rate);
        let num_rate = u64::from(in_rate / g);
        let den_rate = u64::from(out_rate / g);

        let half_len = if out_rate >= in_rate {
            ((4096u64 * num_rate) / den_rate).clamp(8, 32) as usize
        } else {
            let scale = u64::from(in_rate).div_ceil(u64::from(out_rate));
            (32usize.saturating_mul(scale as usize)).min(512)
        };
        let filt_len = half_len * 2;

        let base_fc = if half_len >= 32 { 0.94 } else { 0.92 };
        let fc = base_fc * (f64::from(out_rate) / f64::from(in_rate)).min(1.0);

        let output_latency =
            ((half_len as u64 - 1) * den_rate).div_ceil(num_rate) as usize;

        let bank = if den_rate <= MAX_EXACT_PHASES {
            let num_phases = den_rate as usize;
            let mut table = Vec::with_capacity(num_phases * filt_len);
            for p in 0..num_phases {
                let frac = (p as f64) / (den_rate as f64);
                build_phase_taps(half_len, fc, frac, &mut table);
            }
            FilterBank::Exact { filt_len, table }
        } else {
            let mut table = Vec::with_capacity((OVERSAMPLE_PHASES + 1) * filt_len);
            for p in 0..=OVERSAMPLE_PHASES {
                let frac = (p as f64) / (OVERSAMPLE_PHASES as f64);
                build_phase_taps(half_len, fc, frac, &mut table);
            }
            FilterBank::Oversampled {
                filt_len,
                oversample: OVERSAMPLE_PHASES,
                table,
            }
        };

        // Pre-pad history with enough leading zeros so tap 0 at `out_index == 0` is in-bounds.
        let init_num = -(output_latency as i128) * i128::from(num_rate);
        let init_int_pos = init_num.div_euclid(i128::from(den_rate)) as i64;
        let min_tap_idx = init_int_pos - (half_len as i64 - 1);
        let init_pad = (-min_tap_idx).max(0) as usize;

        Ok(Self {
            channels,
            in_rate,
            out_rate,
            num_rate,
            den_rate,
            half_len,
            output_latency,
            bank,
            in_buf: vec![0.0f32; init_pad * channels],
            in_base: -(init_pad as i64),
            out_index: 0,
        })
    }

    /// Input sample rate in Hz.
    #[inline]
    pub fn in_rate(&self) -> u32 {
        self.in_rate
    }

    /// Output sample rate in Hz.
    #[inline]
    pub fn out_rate(&self) -> u32 {
        self.out_rate
    }

    /// Number of interleaved channels.
    #[inline]
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Exact integer output latency (in output-rate samples) so that output sample
    /// `m == output_latency` corresponds to exact continuous input time `0.0`.
    #[inline]
    pub fn output_latency(&self) -> usize {
        self.output_latency
    }

    /// Half-length of the windowed-sinc filter in input-rate samples.
    #[inline]
    pub fn half_len(&self) -> usize {
        self.half_len
    }

    /// Total number of output frames emitted so far.
    #[inline]
    pub fn emitted_frames(&self) -> u64 {
        self.out_index
    }

    /// Feeds interleaved `input` frames (`input.len()` must be a multiple of `channels`)
    /// and appends resampled interleaved output frames to `out`.
    ///
    /// Returns the number of output frames appended to `out`.
    pub fn process_interleaved(
        &mut self,
        input: &[f32],
        out: &mut Vec<f32>,
    ) -> Result<usize, OggOpusError> {
        if !input.len().is_multiple_of(self.channels) {
            return Err(OggOpusError::BadArg);
        }
        if !input.is_empty() {
            if input.iter().all(|s| s.is_finite()) {
                self.in_buf.extend_from_slice(input);
            } else {
                self.in_buf
                    .extend(input.iter().map(|&s| if s.is_finite() { s } else { 0.0 }));
            }
        }

        let ch = self.channels;
        let in_end = self.in_base + (self.in_buf.len() / ch) as i64;
        let half_i64 = self.half_len as i64;
        let den_i128 = i128::from(self.den_rate);
        let num_i128 = i128::from(self.num_rate);
        let lat_i128 = self.output_latency as i128;

        let mut emitted = 0usize;
        let mut last_start_idx = self.in_base;

        loop {
            let num_t = (i128::from(self.out_index) - lat_i128) * num_i128;
            let int_pos = num_t.div_euclid(den_i128) as i64;
            let phase_rem = num_t.rem_euclid(den_i128) as u64;

            if int_pos + half_i64 >= in_end {
                break;
            }

            let start_idx = int_pos - (half_i64 - 1);
            let buf_frame = (start_idx - self.in_base) as usize;
            last_start_idx = start_idx;

            let out_base = out.len();
            out.resize(out_base + ch, 0.0f32);

            match &self.bank {
                FilterBank::Exact { filt_len, table } => {
                    let taps = &table[(phase_rem as usize) * filt_len..][..*filt_len];
                    for c in 0..ch {
                        let mut acc = 0.0f64;
                        let mut sample_idx = buf_frame * ch + c;
                        for &h in taps {
                            acc += f64::from(self.in_buf[sample_idx]) * f64::from(h);
                            sample_idx += ch;
                        }
                        let y = acc as f32;
                        out[out_base + c] = if y.is_finite() { y } else { 0.0 };
                    }
                }
                FilterBank::Oversampled {
                    filt_len,
                    oversample,
                    table,
                } => {
                    let pos = (phase_rem as f64 / self.den_rate as f64) * (*oversample as f64);
                    let idx0 = (pos.floor() as usize).min(*oversample - 1);
                    let alpha = pos - (idx0 as f64);
                    let one_minus_alpha = 1.0 - alpha;
                    let taps0 = &table[idx0 * filt_len..][..*filt_len];
                    let taps1 = &table[(idx0 + 1) * filt_len..][..*filt_len];
                    for c in 0..ch {
                        let mut acc = 0.0f64;
                        let mut sample_idx = buf_frame * ch + c;
                        for k in 0..*filt_len {
                            let h = one_minus_alpha * f64::from(taps0[k])
                                + alpha * f64::from(taps1[k]);
                            acc += f64::from(self.in_buf[sample_idx]) * h;
                            sample_idx += ch;
                        }
                        let y = acc as f32;
                        out[out_base + c] = if y.is_finite() { y } else { 0.0 };
                    }
                }
            }

            self.out_index += 1;
            emitted += 1;
        }

        // Compact already-consumed history to keep memory bounded during long streams.
        let consumed = (last_start_idx - self.in_base).max(0) as usize;
        if consumed > 2048 {
            let drop_frames = consumed - 64;
            self.in_buf.drain(..drop_frames * ch);
            self.in_base += drop_frames as i64;
        }

        Ok(emitted)
    }

    /// Flushes remaining resampler tail by feeding `tail_frames` (at least `half_len + 8`)
    /// zero-padded or caller-extrapolated input-rate frames.
    pub fn flush_with_tail(
        &mut self,
        tail_input: &[f32],
        out: &mut Vec<f32>,
    ) -> Result<usize, OggOpusError> {
        let min_tail_frames = self.half_len + 8;
        if !tail_input.len().is_multiple_of(self.channels) {
            return Err(OggOpusError::BadArg);
        }
        let given_frames = tail_input.len() / self.channels;
        let mut emitted = self.process_interleaved(tail_input, out)?;
        if given_frames < min_tail_frames {
            let extra = (min_tail_frames - given_frames) * self.channels;
            let zeros = vec![0.0f32; extra];
            emitted += self.process_interleaved(&zeros, out)?;
        }
        Ok(emitted)
    }
}

fn gcd_u32(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

fn bessel_i0(x: f64) -> f64 {
    let half_x = 0.5 * x;
    let half_x_sq = half_x * half_x;
    let mut sum = 1.0f64;
    let mut term = 1.0f64;
    for k in 1..=32u32 {
        let kf = f64::from(k);
        term *= half_x_sq / (kf * kf);
        sum += term;
        if term <= 1e-16 * sum {
            break;
        }
    }
    sum
}

fn kaiser_window(x: f64, half_len: f64, beta: f64) -> f64 {
    let ratio = x / half_len;
    let arg = 1.0 - ratio * ratio;
    if arg <= 0.0 {
        return 0.0;
    }
    bessel_i0(beta * arg.sqrt()) / bessel_i0(beta)
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-12 {
        1.0
    } else {
        let px = core::f64::consts::PI * x;
        px.sin() / px
    }
}

fn build_phase_taps(half_len: usize, fc: f64, frac: f64, out: &mut Vec<f32>) {
    let filt_len = half_len * 2;
    let half_f = half_len as f64;
    let center = (half_len - 1) as f64 + frac;

    let mut taps_f64 = Vec::with_capacity(filt_len);
    let mut sum = 0.0f64;
    for k in 0..filt_len {
        let x = (k as f64) - center;
        let w = kaiser_window(x, half_f, KAISER_BETA);
        let h = fc * sinc(fc * x) * w;
        taps_f64.push(h);
        sum += h;
    }

    let inv_sum = if sum.abs() > 1e-12 { 1.0 / sum } else { 1.0 };
    for h in taps_f64 {
        out.push((h * inv_sum) as f32);
    }
}
