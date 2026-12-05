#![cfg_attr(verus_keep_ghost, feature(proc_macro_hygiene))]
#![forbid(unsafe_code)]

//! Pure-Rust DSP utilities and audio container I/O for `opus-tools`.
//!
//! ## Architecture
//! - **Verus Q1 verified core** (compiled identically by both `cargo` and `verus --compile`):
//!   - [`permute`]: WAV/FLAC/AIFF <-> Vorbis/Opus Family 1 channel permutation bijections.
//!   - [`container`]: RIFF/AIFF even-padding, WAV plausible-length predicate, `WAVEFORMATEXTENSIBLE`
//!     GUIDs & speaker masks, RF64 `ds64` header parser, and header format probing.
//!   - [`r128`]: Overflow-free EBU R128 Q7.8 clamping and ReplayGain -> R128 conversion.
//!   - [`flac_framing`]: GF(2)\[x\]-verified FLAC CRC-8 / CRC-16, RFC 9639 UTF-8 coded numbers,
//!     and `STREAMINFO` parser.
//! - **Pure-Rust DSP & Streaming Audio I/O** (`#[cfg(not(verus_keep_ghost))]`):
//!   - [`resampler`]: Speex-compatible Kaiser-windowed [`SincResampler`].
//!   - [`downmix`]: Surround, RFC 8486 Ambix, and discrete [`Downmixer`].
//!   - [`dither`]: 4th-order noise-shaped TPDF [`NoiseShapedDither`] with silence muting.
//!   - [`wav`], [`aiff`], [`flac`], [`raw`], [`diag_range`]: Streaming readers, writers, and
//!     `--save-range` diagnostics.

#[cfg(not(verus_keep_ghost))]
use core::fmt;

#[cfg(verus_keep_ghost)]
#[allow(unused_imports)]
use vstd::prelude::*;

pub mod container;
pub mod flac_framing;
pub mod permute;
pub mod r128;

#[cfg(not(verus_keep_ghost))]
pub mod aiff;
#[cfg(not(verus_keep_ghost))]
pub mod diag_range;
#[cfg(not(verus_keep_ghost))]
pub mod dither;
#[cfg(not(verus_keep_ghost))]
pub mod downmix;
#[cfg(not(verus_keep_ghost))]
pub mod flac;
#[cfg(not(verus_keep_ghost))]
pub mod raw;
#[cfg(not(verus_keep_ghost))]
pub mod resampler;
#[cfg(not(verus_keep_ghost))]
pub mod wav;

#[cfg(all(test, not(verus_keep_ghost)))]
mod tests;

/// Error type returned by `opus-dsp-util` operations.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug)]
pub enum DspUtilError {
    InvalidChannels(usize),
    InvalidSampleRate(u32),
    UnsupportedFormat,
    MalformedHeader,
    #[cfg(not(verus_keep_ghost))]
    Io(std::io::Error),
    Unimplemented,
}

#[cfg(not(verus_keep_ghost))]
impl fmt::Display for DspUtilError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidChannels(c) => write!(f, "invalid channel count {c}"),
            Self::InvalidSampleRate(r) => write!(f, "invalid sample rate {r} Hz"),
            Self::UnsupportedFormat => f.write_str("unsupported audio format"),
            Self::MalformedHeader => f.write_str("malformed audio container header"),
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::Unimplemented => f.write_str("opus-dsp-util operation unimplemented"),
        }
    }
}

#[cfg(not(verus_keep_ghost))]
impl std::error::Error for DspUtilError {}

#[cfg(not(verus_keep_ghost))]
impl From<std::io::Error> for DspUtilError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

/// Canonical PCM audio stream descriptor.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioFormat {
    pub sample_rate: u32,
    pub channels: usize,
    pub bits_per_sample: u16,
    pub total_samples: Option<u64>,
}

/// Streaming audio source yielding interleaved `f32` frames.
#[cfg(not(verus_keep_ghost))]
pub trait AudioInput {
    /// Returns the stream's audio format metadata.
    fn format(&self) -> AudioFormat;

    /// Reads up to `buf.len() / format().channels` interleaved frames into `buf`.
    ///
    /// Returns the number of frames read (`0` on EOF).
    fn read_f32(&mut self, buf: &mut [f32]) -> Result<usize, DspUtilError>;
}

/// Streaming audio sink accepting interleaved `f32` or `i16` samples.
#[cfg(not(verus_keep_ghost))]
pub trait AudioOutput {
    fn write_f32(&mut self, buf: &[f32]) -> Result<(), DspUtilError>;
    fn write_i16(&mut self, buf: &[i16]) -> Result<(), DspUtilError>;
    fn finalize(self) -> Result<(), DspUtilError>;
}

// ---------------------------------------------------------------------------
// Top-level Re-exports (preserving Interface Contract 4 + additive helpers)
// ---------------------------------------------------------------------------

pub use container::{
    detect_format, parse_ds64_header, riff_padded_chunk_size, wav_channel_mask,
    wav_data_length_plausible, DetectedFormat, Ds64Header, WAV_CHANNEL_MASKS, WAV_IEEE_GUID,
    WAV_PCM_GUID,
};
pub use flac_framing::{
    decode_flac_utf8, flac_crc16, flac_crc16_update, flac_crc8, flac_crc8_update,
    parse_flac_streaminfo, FlacStreamInfo, FLAC_CRC16_POLY, FLAC_CRC8_POLY,
};
pub use permute::{
    adjust_wav_mapping, aiff_permute_matrix, wav_permute_index, wav_permute_inv_index,
    wav_permute_inverse, wav_permute_matrix,
};
pub use r128::{clamp_q78_i64, replaygain_q8_to_r128_q78};

#[cfg(not(verus_keep_ghost))]
pub use aiff::{decode_ieee80, AiffReader, AiffReaderOptions};
#[cfg(not(verus_keep_ghost))]
pub use diag_range::RangeDiagWriter;
#[cfg(not(verus_keep_ghost))]
pub use dither::{quantize_i16_no_dither, NoiseShapedDither};
#[cfg(not(verus_keep_ghost))]
pub use downmix::{
    parse_ambix_channel_count, should_auto_downmix, upmix_mono_to_stereo, DownmixMode, Downmixer,
};
#[cfg(not(verus_keep_ghost))]
pub use flac::{FlacPicture, FlacReader, FlacReaderOptions};
#[cfg(not(verus_keep_ghost))]
pub use permute::{
    permute_aiff_to_vorbis_interleaved, permute_vorbis_to_wav_interleaved,
    permute_wav_to_vorbis_interleaved,
};
#[cfg(not(verus_keep_ghost))]
pub use r128::{
    convert_replaygain_tags, db_to_q78_clamped, is_replaygain_tag_key, parse_replaygain_db,
    ReplayGainConversion,
};
#[cfg(not(verus_keep_ghost))]
pub use raw::{RawOptions, RawReader, RawWriter};
#[cfg(not(verus_keep_ghost))]
pub use resampler::SincResampler;
#[cfg(not(verus_keep_ghost))]
pub use wav::{WavReader, WavReaderOptions, WavWriter, WavWriterOptions};
