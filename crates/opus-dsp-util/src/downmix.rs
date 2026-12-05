//! Surround (Vorbis Family 1), Ambix (RFC 8486 §4), and discrete multichannel downmixers,
//! matching `xiph/opus-tools/src/audio-in.c` L1-normalized matrices and auto-downmix threshold.

use crate::DspUtilError;

/// Downmix topology mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownmixMode {
    SurroundToStereo,
    SurroundToMono,
    AmbixToStereo,
    AmbixToMono,
    DiscreteToMono,
}

/// Raw unnormalized surround downmix weights in Vorbis/Opus Family 1 channel order
/// (`xiph/opus-tools/src/audio-in.c:948-956`).
#[allow(clippy::approx_constant)]
const SURROUND_RAW: [&[(f32, f32)]; 7] = [
    // 2ch: FL, FR
    &[(1.0, 0.0), (0.0, 1.0)],
    // 3ch: FL, FC, FR
    &[(1.0, 0.0), (0.7071, 0.7071), (0.0, 1.0)],
    // 4ch: FL, FR, RL, RR
    &[(1.0, 0.0), (0.0, 1.0), (0.866, 0.5), (0.5, 0.866)],
    // 5ch: FL, FC, FR, RL, RR
    &[
        (1.0, 0.0),
        (0.7071, 0.7071),
        (0.0, 1.0),
        (0.866, 0.5),
        (0.5, 0.866),
    ],
    // 6ch (5.1): FL, FC, FR, RL, RR, LFE
    &[
        (1.0, 0.0),
        (0.7071, 0.7071),
        (0.0, 1.0),
        (0.866, 0.5),
        (0.5, 0.866),
        (0.7071, 0.7071),
    ],
    // 7ch (6.1): FL, FC, FR, SL, SR, BC, LFE
    &[
        (1.0, 0.0),
        (0.7071, 0.7071),
        (0.0, 1.0),
        (0.866, 0.5),
        (0.5, 0.866),
        (0.6123, 0.6123),
        (0.7071, 0.7071),
    ],
    // 8ch (7.1): FL, FC, FR, SL, SR, RL, RR, LFE
    &[
        (1.0, 0.0),
        (0.7071, 0.7071),
        (0.0, 1.0),
        (0.866, 0.5),
        (0.5, 0.866),
        (0.866, 0.5),
        (0.5, 0.866),
        (0.7071, 0.7071),
    ],
];

/// Validates whether `channels` is a legal RFC 8486 Ambix channel count:
/// `1 <= channels <= 227` and `channels = (order + 1)^2 + 2 * j` with `j in {0, 1}`.
///
/// Returns `Some((order, non_diegetic_channels))` if valid.
pub fn parse_ambix_channel_count(channels: usize) -> Option<(usize, usize)> {
    if channels == 0 || channels > 227 {
        return None;
    }
    let mut order_plus_one = 1usize;
    while (order_plus_one + 1) * (order_plus_one + 1) <= channels {
        order_plus_one += 1;
    }
    let rem = channels - order_plus_one * order_plus_one;
    if rem == 0 || rem == 2 {
        Some((order_plus_one - 1, rem))
    } else {
        None
    }
}

/// Low-bitrate surround auto-downmix policy matching `xiph/opus-tools/src/opusenc.c:922-926`.
///
/// Returns `Some(target_channels)` (`2` for `3..=8` channels, `1` for `> 8` channels)
/// when `channels > 2`, `bitrate_bps > 0`, and `bitrate_bps < 16_000 * channels`.
pub fn should_auto_downmix(channels: usize, bitrate_bps: u32) -> Option<usize> {
    if channels > 2 && bitrate_bps > 0 && u64::from(bitrate_bps) < 16_000u64 * (channels as u64) {
        Some(if channels > 8 { 1 } else { 2 })
    } else {
        None
    }
}

/// Stateless matrix downmixer for surround, Ambix, and discrete multichannel audio.
#[derive(Debug, Clone)]
pub struct Downmixer {
    in_channels: usize,
    out_channels: usize,
    mode: DownmixMode,
    /// Row-major matrix of shape `[out_channels][in_channels]`.
    matrix: Vec<f32>,
}

impl Downmixer {
    /// Constructs a validated downmix matrix for `in_channels` and `mode`.
    pub fn new(in_channels: usize, mode: DownmixMode) -> Result<Self, DspUtilError> {
        if in_channels == 0 || in_channels > 255 {
            return Err(DspUtilError::InvalidChannels(in_channels));
        }

        let (out_channels, matrix) = match mode {
            DownmixMode::SurroundToStereo => {
                if in_channels > 8 {
                    return Err(DspUtilError::InvalidChannels(in_channels));
                }
                if in_channels == 1 {
                    (2, vec![1.0f32, 1.0f32])
                } else {
                    let raw = SURROUND_RAW[in_channels - 2];
                    let mut m = vec![0.0f32; 2 * in_channels];
                    let mut sum = 0.0f32;
                    for (i, &(l, r)) in raw.iter().enumerate() {
                        m[i] = l;
                        m[in_channels + i] = r;
                        sum += l + r;
                    }
                    let scale = 2.0f32 / sum;
                    for v in &mut m {
                        *v *= scale;
                    }
                    (2, m)
                }
            }
            DownmixMode::SurroundToMono => {
                if in_channels > 8 {
                    return Err(DspUtilError::InvalidChannels(in_channels));
                }
                if in_channels == 1 {
                    (1, vec![1.0f32])
                } else {
                    let raw = SURROUND_RAW[in_channels - 2];
                    let mut m = vec![0.0f32; in_channels];
                    let mut sum = 0.0f32;
                    for (i, &(l, r)) in raw.iter().enumerate() {
                        let w = l + r;
                        m[i] = w;
                        sum += w;
                    }
                    let scale = 1.0f32 / sum;
                    for v in &mut m {
                        *v *= scale;
                    }
                    (1, m)
                }
            }
            DownmixMode::AmbixToStereo => {
                let (_order, nd) = parse_ambix_channel_count(in_channels)
                    .ok_or(DspUtilError::InvalidChannels(in_channels))?;
                let mut m = vec![0.0f32; 2 * in_channels];
                if in_channels == 1 {
                    // Single omnidirectional W -> dual-mono stereo
                    m[0] = 1.0;
                    m[1] = 1.0;
                } else {
                    let use_y = usize::from(in_channels >= 4);
                    let w = 1.0f32 / ((1 + use_y + nd) as f32);
                    // W channel (ACN 0) goes equally to L and R
                    m[0] = w;
                    m[in_channels] = w;
                    // Y channel (ACN 1) adds to L and subtracts from R (RFC 8486 §4)
                    if use_y == 1 {
                        m[1] = w;
                        m[in_channels + 1] = -w;
                    }
                    // Non-diegetic stereo pair at [C - 2, C - 1]
                    if nd == 2 {
                        let nd_gain = 2.0f32 * w;
                        m[in_channels - 2] = nd_gain;
                        m[in_channels + (in_channels - 1)] = nd_gain;
                    }
                }
                (2, m)
            }
            DownmixMode::AmbixToMono => {
                let (_order, nd) = parse_ambix_channel_count(in_channels)
                    .ok_or(DspUtilError::InvalidChannels(in_channels))?;
                let mut m = vec![0.0f32; in_channels];
                let w = 1.0f32 / ((1 + nd) as f32);
                m[0] = w;
                if nd == 2 {
                    m[in_channels - 2] = w;
                    m[in_channels - 1] = w;
                }
                (1, m)
            }
            DownmixMode::DiscreteToMono => {
                let w = 1.0f32 / (in_channels as f32);
                (1, vec![w; in_channels])
            }
        };

        Ok(Self {
            in_channels,
            out_channels,
            mode,
            matrix,
        })
    }

    /// Number of input channels expected by this downmixer.
    #[inline]
    pub fn in_channels(&self) -> usize {
        self.in_channels
    }

    /// Number of output channels produced by this downmixer (`1` or `2`).
    #[inline]
    pub fn out_channels(&self) -> usize {
        self.out_channels
    }

    /// Configured downmix mode.
    #[inline]
    pub fn mode(&self) -> DownmixMode {
        self.mode
    }

    /// Row-major matrix slice of length `out_channels * in_channels`.
    #[inline]
    pub fn matrix(&self) -> &[f32] {
        &self.matrix
    }

    /// Downmixes interleaved `input` frames into interleaved `output` frames.
    ///
    /// Returns the number of output frames written.
    pub fn process(&self, input: &[f32], output: &mut [f32]) -> Result<usize, DspUtilError> {
        if !input.len().is_multiple_of(self.in_channels) {
            return Err(DspUtilError::MalformedHeader);
        }
        let frames = input.len() / self.in_channels;
        let needed_out = frames * self.out_channels;
        if output.len() < needed_out {
            return Err(DspUtilError::MalformedHeader);
        }

        let in_ch = self.in_channels;
        let out_ch = self.out_channels;
        for f in 0..frames {
            let in_frame = &input[f * in_ch..(f + 1) * in_ch];
            let out_frame = &mut output[f * out_ch..(f + 1) * out_ch];
            for (o, out_slot) in out_frame.iter_mut().enumerate().take(out_ch) {
                let row = &self.matrix[o * in_ch..(o + 1) * in_ch];
                let mut acc = 0.0f32;
                for i in 0..in_ch {
                    acc += row[i] * in_frame[i];
                }
                *out_slot = acc;
            }
        }
        Ok(frames)
    }
}

/// Exact mono-to-stereo upmix (`L == R`) for `opusdec --force-stereo` and chained mono->stereo streams.
///
/// Returns the number of frames written (`input.len()`).
pub fn upmix_mono_to_stereo(input: &[f32], output: &mut [f32]) -> Result<usize, DspUtilError> {
    let frames = input.len();
    if output.len() < frames * 2 {
        return Err(DspUtilError::MalformedHeader);
    }
    for (i, &s) in input.iter().enumerate() {
        output[i * 2] = s;
        output[i * 2 + 1] = s;
    }
    Ok(frames)
}
