//! Pure-Rust Speex-compatible Kaiser-windowed sinc resampler (`100..=768_000` Hz, `1..=255` ch).
//!
//! Supports quality levels `0..=10`, exact integer latency accounting, streaming slice-based
//! `process_interleaved`, `skip_zeros`, `flush_interleaved`, and dynamic `set_rate`.

use crate::DspUtilError;

const MIN_SAMPLE_RATE: u32 = 100;
const MAX_SAMPLE_RATE: u32 = 768_000;
const MAX_CHANNELS: usize = 255;
const MAX_EXACT_PHASES: u64 = 512;
const MAX_EXACT_TABLE_ELEMS: usize = 131_072;
const OVERSAMPLE_PHASES: usize = 256;

#[derive(Debug, Clone, Copy)]
struct QualityProfile {
    base_half_len: usize,
    kaiser_beta: f64,
    base_cutoff: f64,
}

const QUALITY_PROFILES: [QualityProfile; 11] = [
    QualityProfile { base_half_len: 4, kaiser_beta: 4.0, base_cutoff: 0.83 },
    QualityProfile { base_half_len: 8, kaiser_beta: 5.0, base_cutoff: 0.85 },
    QualityProfile { base_half_len: 16, kaiser_beta: 5.5, base_cutoff: 0.88 },
    QualityProfile { base_half_len: 24, kaiser_beta: 6.0, base_cutoff: 0.90 },
    QualityProfile { base_half_len: 32, kaiser_beta: 6.5, base_cutoff: 0.92 },
    QualityProfile { base_half_len: 40, kaiser_beta: 7.0, base_cutoff: 0.94 },
    QualityProfile { base_half_len: 48, kaiser_beta: 7.5, base_cutoff: 0.945 },
    QualityProfile { base_half_len: 64, kaiser_beta: 8.0, base_cutoff: 0.95 },
    QualityProfile { base_half_len: 80, kaiser_beta: 8.5, base_cutoff: 0.96 },
    QualityProfile { base_half_len: 96, kaiser_beta: 9.0, base_cutoff: 0.97 },
    QualityProfile { base_half_len: 128, kaiser_beta: 9.5, base_cutoff: 0.975 },
];

#[derive(Debug, Clone)]
enum FilterBank {
    /// Unity passthrough (`in_rate == out_rate`).
    Identity,
    /// Exact polyphase table for rational ratios with small denominator.
    Exact {
        filt_len: usize,
        table: Vec<f32>,
    },
    /// Oversampled 256-phase linearly interpolated table for large denominators.
    Oversampled {
        filt_len: usize,
        oversample: usize,
        table: Vec<f32>,
    },
}

/// Streaming Kaiser-windowed sinc resampler supporting arbitrary integer sample rates in `100..=768_000` Hz.
#[derive(Debug, Clone)]
pub struct SincResampler {
    channels: usize,
    in_rate: u32,
    out_rate: u32,
    quality: u8,
    num_rate: u64,
    den_rate: u64,
    half_len: usize,
    output_latency: usize,
    bank: FilterBank,
    in_buf: Vec<f32>,
    in_base: i64,
    out_index: u64,
    skip_remaining: usize,
    total_in_frames: u64,
    flush_target_out_index: Option<u64>,
}

impl SincResampler {
    /// Creates a new `SincResampler` converting `in_rate` Hz interleaved audio to `out_rate` Hz.
    ///
    /// - `channels`: `1..=255`
    /// - `in_rate`, `out_rate`: `100..=768_000` Hz
    /// - `quality`: Speex-style quality `0..=10` (values `> 10` return `Err`; default recommended is `5`)
    pub fn new(
        channels: usize,
        in_rate: u32,
        out_rate: u32,
        quality: u8,
    ) -> Result<Self, DspUtilError> {
        if channels == 0 || channels > MAX_CHANNELS {
            return Err(DspUtilError::InvalidChannels(channels));
        }
        if !(MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&in_rate) {
            return Err(DspUtilError::InvalidSampleRate(in_rate));
        }
        if !(MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&out_rate) {
            return Err(DspUtilError::InvalidSampleRate(out_rate));
        }
        if quality > 10 {
            return Err(DspUtilError::MalformedHeader);
        }

        let mut resampler = Self {
            channels,
            in_rate,
            out_rate,
            quality,
            num_rate: 1,
            den_rate: 1,
            half_len: 0,
            output_latency: 0,
            bank: FilterBank::Identity,
            in_buf: Vec::new(),
            in_base: 0,
            out_index: 0,
            skip_remaining: 0,
            total_in_frames: 0,
            flush_target_out_index: None,
        };
        resampler.rebuild_filter(in_rate, out_rate);
        Ok(resampler)
    }

    fn rebuild_filter(&mut self, in_rate: u32, out_rate: u32) {
        self.in_rate = in_rate;
        self.out_rate = out_rate;
        self.out_index = 0;
        self.skip_remaining = 0;
        self.total_in_frames = 0;
        self.flush_target_out_index = None;

        if in_rate == out_rate {
            self.num_rate = 1;
            self.den_rate = 1;
            self.half_len = 0;
            self.output_latency = 0;
            self.bank = FilterBank::Identity;
            self.in_buf.clear();
            self.in_base = 0;
            return;
        }

        let g = gcd_u32(in_rate, out_rate);
        let num_rate = u64::from(in_rate / g);
        let den_rate = u64::from(out_rate / g);
        let profile = QUALITY_PROFILES[usize::from(self.quality)];

        let half_len = if out_rate > in_rate {
            let up_ratio = out_rate / in_rate;
            if up_ratio >= 16 {
                profile.base_half_len.clamp(4, 16)
            } else {
                profile.base_half_len.clamp(4, 64)
            }
        } else {
            let scale = u64::from(in_rate).div_ceil(u64::from(out_rate)) as usize;
            profile.base_half_len.saturating_mul(scale).clamp(4, 512)
        };
        let filt_len = half_len * 2;
        let fc = profile.base_cutoff * (f64::from(out_rate) / f64::from(in_rate)).min(1.0);

        let output_latency =
            ((half_len as u64 - 1) * den_rate).div_ceil(num_rate) as usize;

        let use_exact = den_rate <= MAX_EXACT_PHASES
            && (den_rate as usize).saturating_mul(filt_len) <= MAX_EXACT_TABLE_ELEMS;

        let bank = if use_exact {
            let num_phases = den_rate as usize;
            let mut table = Vec::with_capacity(num_phases * filt_len);
            for p in 0..num_phases {
                let frac = (p as f64) / (den_rate as f64);
                build_phase_taps(half_len, fc, profile.kaiser_beta, frac, &mut table);
            }
            FilterBank::Exact { filt_len, table }
        } else {
            let mut table = Vec::with_capacity((OVERSAMPLE_PHASES + 1) * filt_len);
            for p in 0..=OVERSAMPLE_PHASES {
                let frac = (p as f64) / (OVERSAMPLE_PHASES as f64);
                build_phase_taps(half_len, fc, profile.kaiser_beta, frac, &mut table);
            }
            FilterBank::Oversampled {
                filt_len,
                oversample: OVERSAMPLE_PHASES,
                table,
            }
        };

        let init_num = -(output_latency as i128) * i128::from(num_rate);
        let init_int_pos = init_num.div_euclid(i128::from(den_rate)) as i64;
        let min_tap_idx = init_int_pos - (half_len as i64 - 1);
        let init_pad = (-min_tap_idx).max(0) as usize;

        self.num_rate = num_rate;
        self.den_rate = den_rate;
        self.half_len = half_len;
        self.output_latency = output_latency;
        self.bank = bank;
        self.in_buf.clear();
        self.in_buf.resize(init_pad * self.channels, 0.0f32);
        self.in_base = -(init_pad as i64);
    }

    /// Number of interleaved audio channels.
    #[inline]
    pub fn channels(&self) -> usize {
        self.channels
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

    /// Quality level (`0..=10`).
    #[inline]
    pub fn quality(&self) -> u8 {
        self.quality
    }

    /// Filter latency expressed in input-rate frames.
    #[inline]
    pub fn input_latency(&self) -> usize {
        self.half_len.saturating_sub(1)
    }

    /// Exact integer output latency in output-rate frames so that output frame `m == output_latency`
    /// aligns with continuous input time `0.0`.
    #[inline]
    pub fn output_latency(&self) -> usize {
        self.output_latency
    }

    /// Schedules skipping the initial `output_latency` leading zero-padded output frames
    /// (equivalent to Speex `speex_resampler_skip_zeros`).
    pub fn skip_zeros(&mut self) {
        self.skip_remaining = self.output_latency;
    }

    /// Resets internal history and counters while keeping the configured rates and filter bank.
    pub fn reset(&mut self) {
        let in_rate = self.in_rate;
        let out_rate = self.out_rate;
        self.rebuild_filter(in_rate, out_rate);
    }

    /// Changes input and output sample rates dynamically (e.g. across chained Ogg links).
    pub fn set_rate(&mut self, in_rate: u32, out_rate: u32) -> Result<(), DspUtilError> {
        if !(MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&in_rate) {
            return Err(DspUtilError::InvalidSampleRate(in_rate));
        }
        if !(MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&out_rate) {
            return Err(DspUtilError::InvalidSampleRate(out_rate));
        }
        self.rebuild_filter(in_rate, out_rate);
        Ok(())
    }

    /// Processes interleaved `f32` audio from `input` into `output`.
    ///
    /// Both `input.len()` and `output.len()` must be multiples of `channels`.
    /// Non-finite (`NaN`/`±Inf`) input samples are sanitized to `0.0` so outputs are always finite.
    ///
    /// Returns `Ok((in_frames_consumed, out_frames_written))`.
    pub fn process_interleaved(
        &mut self,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<(usize, usize), DspUtilError> {
        let ch = self.channels;
        if !input.len().is_multiple_of(ch) || !output.len().is_multiple_of(ch) {
            return Err(DspUtilError::MalformedHeader);
        }
        let in_frames = input.len() / ch;
        let max_out_frames = output.len() / ch;

        if matches!(self.bank, FilterBank::Identity) {
            let take = in_frames.min(max_out_frames);
            let n = take * ch;
            for i in 0..n {
                let s = input[i];
                output[i] = if s.is_finite() { s } else { 0.0 };
            }
            self.total_in_frames += take as u64;
            self.out_index += take as u64;
            return Ok((take, take));
        }

        // Clear any prior flush target if caller resumes feeding input.
        if in_frames > 0 {
            self.flush_target_out_index = None;
        }

        let half_i64 = self.half_len as i64;
        let den_i128 = i128::from(self.den_rate);
        let num_i128 = i128::from(self.num_rate);
        let lat_i128 = self.output_latency as i128;

        let mut in_consumed = 0usize;
        let mut out_written = 0usize;
        let mut last_start_idx = self.in_base;

        loop {
            let num_t = (i128::from(self.out_index) - lat_i128) * num_i128;
            let int_pos = num_t.div_euclid(den_i128) as i64;
            let phase_rem = num_t.rem_euclid(den_i128) as u64;

            let need_end = int_pos + half_i64 + 1;
            let cur_end = self.in_base + (self.in_buf.len() / ch) as i64;

            if need_end > cur_end {
                let missing = (need_end - cur_end) as usize;
                let avail = in_frames - in_consumed;
                let take = missing.min(avail);
                if take > 0 {
                    let src = &input[in_consumed * ch..(in_consumed + take) * ch];
                    if src.iter().all(|s| s.is_finite()) {
                        self.in_buf.extend_from_slice(src);
                    } else {
                        self.in_buf
                            .extend(src.iter().map(|&s| if s.is_finite() { s } else { 0.0 }));
                    }
                    in_consumed += take;
                    self.total_in_frames += take as u64;
                }
                if take < missing {
                    break;
                }
            }

            let start_idx = int_pos - (half_i64 - 1);
            last_start_idx = start_idx;

            if self.skip_remaining > 0 {
                self.skip_remaining -= 1;
                self.out_index += 1;
                continue;
            }

            if out_written >= max_out_frames {
                break;
            }

            let buf_frame = (start_idx - self.in_base) as usize;
            let out_base = out_written * ch;
            self.eval_frame(buf_frame, phase_rem, &mut output[out_base..out_base + ch]);

            self.out_index += 1;
            out_written += 1;
        }

        self.compact_history(last_start_idx);
        Ok((in_consumed, out_written))
    }

    /// Drains remaining output frames at end-of-stream by feeding zero-padded tail samples
    /// up to the exact resampled duration corresponding to all input frames consumed so far.
    ///
    /// Call repeatedly until `Ok(0)` is returned.
    pub fn flush_interleaved(&mut self, output: &mut [f32]) -> Result<usize, DspUtilError> {
        let ch = self.channels;
        if !output.len().is_multiple_of(ch) {
            return Err(DspUtilError::MalformedHeader);
        }
        if matches!(self.bank, FilterBank::Identity) {
            return Ok(0);
        }
        let max_out_frames = output.len() / ch;
        if max_out_frames == 0 {
            return Ok(0);
        }

        let target_out_index = match self.flush_target_out_index {
            Some(t) => t,
            None => {
                let target_frames = ((u128::from(self.total_in_frames)
                    * u128::from(self.out_rate)
                    + u128::from(self.in_rate) / 2)
                    / u128::from(self.in_rate)) as u64;
                let t = (self.output_latency as u64).saturating_add(target_frames);
                self.flush_target_out_index = Some(t);
                t
            }
        };

        let half_i64 = self.half_len as i64;
        let den_i128 = i128::from(self.den_rate);
        let num_i128 = i128::from(self.num_rate);
        let lat_i128 = self.output_latency as i128;

        let mut out_written = 0usize;
        let mut last_start_idx = self.in_base;

        while self.out_index < target_out_index {
            let num_t = (i128::from(self.out_index) - lat_i128) * num_i128;
            let int_pos = num_t.div_euclid(den_i128) as i64;
            let phase_rem = num_t.rem_euclid(den_i128) as u64;

            let need_end = int_pos + half_i64 + 1;
            let cur_end = self.in_base + (self.in_buf.len() / ch) as i64;
            if need_end > cur_end {
                let missing = (need_end - cur_end) as usize;
                self.in_buf.resize(self.in_buf.len() + missing * ch, 0.0f32);
            }

            let start_idx = int_pos - (half_i64 - 1);
            last_start_idx = start_idx;

            if self.skip_remaining > 0 {
                self.skip_remaining -= 1;
                self.out_index += 1;
                continue;
            }

            if out_written >= max_out_frames {
                break;
            }

            let buf_frame = (start_idx - self.in_base) as usize;
            let out_base = out_written * ch;
            self.eval_frame(buf_frame, phase_rem, &mut output[out_base..out_base + ch]);

            self.out_index += 1;
            out_written += 1;
        }

        self.compact_history(last_start_idx);
        Ok(out_written)
    }

    fn eval_frame(&self, buf_frame: usize, phase_rem: u64, dst: &mut [f32]) {
        let ch = self.channels;
        match &self.bank {
            FilterBank::Identity => {}
            FilterBank::Exact { filt_len, table } => {
                let taps = &table[(phase_rem as usize) * filt_len..][..*filt_len];
                for (c, out_slot) in dst.iter_mut().enumerate().take(ch) {
                    let mut acc = 0.0f64;
                    let mut sample_idx = buf_frame * ch + c;
                    for &h in taps {
                        acc += f64::from(self.in_buf[sample_idx]) * f64::from(h);
                        sample_idx += ch;
                    }
                    let y = acc as f32;
                    *out_slot = if y.is_finite() { y } else { 0.0 };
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
                for (c, out_slot) in dst.iter_mut().enumerate().take(ch) {
                    let mut acc = 0.0f64;
                    let mut sample_idx = buf_frame * ch + c;
                    for k in 0..*filt_len {
                        let h =
                            one_minus_alpha * f64::from(taps0[k]) + alpha * f64::from(taps1[k]);
                        acc += f64::from(self.in_buf[sample_idx]) * h;
                        sample_idx += ch;
                    }
                    let y = acc as f32;
                    *out_slot = if y.is_finite() { y } else { 0.0 };
                }
            }
        }
    }

    fn compact_history(&mut self, last_start_idx: i64) {
        let consumed = (last_start_idx - self.in_base).max(0) as usize;
        if consumed > 2048 {
            let drop_frames = consumed - 64;
            self.in_buf.drain(..drop_frames * self.channels);
            self.in_base += drop_frames as i64;
        }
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

fn build_phase_taps(half_len: usize, fc: f64, beta: f64, frac: f64, out: &mut Vec<f32>) {
    let filt_len = half_len * 2;
    let half_f = half_len as f64;
    let center = (half_len - 1) as f64 + frac;

    let mut taps_f64 = Vec::with_capacity(filt_len);
    let mut sum = 0.0f64;
    for k in 0..filt_len {
        let x = (k as f64) - center;
        let w = kaiser_window(x, half_f, beta);
        let h = fc * sinc(fc * x) * w;
        taps_f64.push(h);
        sum += h;
    }

    let inv_sum = if sum.abs() > 1e-12 { 1.0 / sum } else { 1.0 };
    for h in taps_f64 {
        out.push((h * inv_sum) as f32);
    }
}
