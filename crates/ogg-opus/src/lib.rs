#![cfg_attr(verus_keep_ghost, feature(proc_macro_hygiene))]
#![forbid(unsafe_code)]

//! Pure-Rust RFC 7845 / RFC 8486 Ogg Opus container, muxer, and demuxer with Verus Q1
//! formal proofs.
//!
//! Verified Q1 theorems (zero-gap single-source compilation via `verus --compile`):
//! - **Theorem 1 (`head`)**: `OpusHead` total panic-free parsing & 5-family (`0, 1, 2, 3, 255`)
//!   round-trip bijection.
//! - **Theorem 2 (`tags`)**: `OpusTags` overflow-free / anti-OOM parsing (`u32::MAX` guards) &
//!   binary framing round-trip bijection, plus RFC 3629 UTF-8 and R128 gain parsers.
//! - **Theorem 3 (`granule`)**: Overflow-free 48 kHz granule arithmetic and single-page /
//!   stream-wide gapless pre-skip & end-trim sample conservation.
//! - **Theorem 4 (`seek`)**: Overflow-free bisection strict termination (`decreases hi - lo`)
//!   and 80 ms (`3,840`-sample) pre-roll target bounds.
//! - **Bonus (`picture`)**: Verified Base64 codec & FLAC `METADATA_BLOCK_PICTURE` binary framing.

#[cfg(not(verus_keep_ghost))]
use core::fmt;
use std::marker::PhantomData;

#[cfg(verus_keep_ghost)]
#[allow(unused_imports)]
use vstd::prelude::*;

#[cfg(not(verus_keep_ghost))]
pub use ogg_core::OggError;
#[cfg(not(verus_keep_ghost))]
pub use opus_rs::OpusError;

pub mod granule;
pub mod head;
pub mod picture;
pub mod seek;
pub mod tags;

#[cfg(all(test, not(verus_keep_ghost)))]
mod tests;

/// Errors returned by Ogg Opus header parsing, seeking, muxing, and demuxing operations.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug)]
pub enum OggOpusError {
    #[cfg(not(verus_keep_ghost))]
    Ogg(OggError),
    #[cfg(not(verus_keep_ghost))]
    Opus(OpusError),
    NotFormat,
    BadHeader,
    BadVersion(u8),
    BadTimestamp,
    InvalidPicture,
    InvalidMappingFamily(u8),
    NotSeekable,
    TooLate,
    BadArg,
    InvalidArgument,
    #[cfg(not(verus_keep_ghost))]
    Io(std::io::Error),
    Unimplemented,
}

#[cfg(not(verus_keep_ghost))]
impl fmt::Display for OggOpusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ogg(e) => write!(f, "Ogg error: {e}"),
            Self::Opus(e) => write!(f, "Opus error: {e}"),
            Self::NotFormat => f.write_str("not an Ogg Opus stream"),
            Self::BadHeader => f.write_str("malformed OpusHead or OpusTags header"),
            Self::BadVersion(v) => write!(f, "unsupported OpusHead version {v}"),
            Self::BadTimestamp => f.write_str("invalid Ogg Opus granule position"),
            Self::InvalidPicture => f.write_str("invalid METADATA_BLOCK_PICTURE tag"),
            Self::InvalidMappingFamily(fam) => {
                write!(f, "unsupported channel mapping family {fam}")
            }
            Self::NotSeekable => f.write_str("stream is not seekable"),
            Self::TooLate => f.write_str("operation too late after header emission"),
            Self::BadArg => f.write_str("invalid argument"),
            Self::InvalidArgument => f.write_str("invalid argument"),
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::Unimplemented => {
                f.write_str("ogg-opus operation unimplemented (scheduled for M5c)")
            }
        }
    }
}

#[cfg(not(verus_keep_ghost))]
impl std::error::Error for OggOpusError {}

#[cfg(not(verus_keep_ghost))]
impl From<OggError> for OggOpusError {
    fn from(err: OggError) -> Self {
        Self::Ogg(err)
    }
}

#[cfg(not(verus_keep_ghost))]
impl From<OpusError> for OggOpusError {
    fn from(err: OpusError) -> Self {
        Self::Opus(err)
    }
}

#[cfg(not(verus_keep_ghost))]
impl From<std::io::Error> for OggOpusError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

pub use crate::granule::{
    check_preskip, compute_pcm_start, compute_pcm_window, granule_add, granule_diff,
    granule_to_pcm_pos, plan_stream_windows, stream_pcm_duration, DiagnosticSeverity,
    GranuleDiagnostic, GranuleTracker, InitialGranuleResult, PageGranuleReport, PcmWindow,
    StreamWindowSummary, GRANULE_UNSET, HIGH_MUXING_DELAY_SAMPLES, MAX_PACKET_SAMPLES_48K,
    MIN_RECOMMENDED_PRESKIP, OPUS_SAMPLE_RATE,
};
#[cfg(not(verus_keep_ghost))]
pub use crate::head::total_gain_linear;
pub use crate::head::{
    is_valid_ambisonics_channels, verified_head_roundtrip, ChannelMapping, OpusHead,
    OPUS_HEAD_MAGIC, OPUS_HEAD_MIN_LEN, OPUS_SILENT_CHANNEL,
};
#[cfg(not(verus_keep_ghost))]
pub use crate::picture::{validate_picture, validate_pictures, PictureDiagnostic};
pub use crate::picture::{
    decode_base64, encode_base64, parse_gif_info, parse_image_dimensions, parse_image_info,
    parse_jpeg_info, parse_picture_raw, parse_png_info, serialize_picture_raw,
    verified_picture_roundtrip, ImageFormat, ImageInfo, OpusPictureTag, RawPictureTag,
    MAX_PICTURE_TYPE,
};
pub use crate::seek::{
    bisect_midpoint, bisect_search, bisect_step, compute_preroll_target,
    compute_preroll_target_checked, find_link_for_pcm_offset, validate_seek_target, BisectState,
    LinkSeekTarget, LinkSpan, PREROLL_SAMPLES,
};
#[cfg(not(verus_keep_ghost))]
pub use crate::tags::{parse_r128_gain, ParsedOpusTags, TagDiagnostic, TagDiagnosticKind};
pub use crate::tags::{
    is_valid_tag_name_bytes, is_valid_utf8, parse_r128_gain_bytes, parse_tags_raw,
    serialize_tags_raw, verified_tags_roundtrip, OpusTags, RawOpusTags, OPUS_TAGS_MAGIC,
};

#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpeCtl {
    SetDecisionDelay(i32),
    GetDecisionDelay,
    SetMuxingDelay(i32),
    GetMuxingDelay,
    SetCommentPadding(i32),
    GetCommentPadding,
    SetSerialno(u32),
    SetHeaderGain(i16),
    GetNbStreams,
    GetNbCoupledStreams,
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GainType {
    Header,
    Album,
    Track,
    Absolute,
}

#[derive(Debug)]
pub struct OggOpusEncoder<W> {
    _writer: PhantomData<W>,
}

impl<W> OggOpusEncoder<W> {
    pub fn new(
        _writer: W,
        _sample_rate: u32,
        _channels: u8,
        _family: u8,
        _tags: OpusTags,
    ) -> Result<Self, OggOpusError> {
        Err(OggOpusError::Unimplemented)
    }

    pub fn write_float(&mut self, _pcm: &[f32]) -> Result<(), OggOpusError> {
        Err(OggOpusError::Unimplemented)
    }

    pub fn write_i16(&mut self, _pcm: &[i16]) -> Result<(), OggOpusError> {
        Err(OggOpusError::Unimplemented)
    }

    pub fn ctl(&mut self, _req: OpeCtl) -> Result<i32, OggOpusError> {
        Err(OggOpusError::Unimplemented)
    }

    pub fn chain_current(&mut self, _tags: OpusTags) -> Result<(), OggOpusError> {
        Err(OggOpusError::Unimplemented)
    }

    pub fn drain(self) -> Result<W, OggOpusError> {
        Err(OggOpusError::Unimplemented)
    }
}

#[derive(Debug)]
pub struct OggOpusFile<R> {
    _reader: PhantomData<R>,
}

impl<R> OggOpusFile<R> {
    pub fn open(_reader: R) -> Result<Self, OggOpusError> {
        Err(OggOpusError::Unimplemented)
    }

    pub fn head(&self, _link_index: Option<usize>) -> Result<&OpusHead, OggOpusError> {
        Err(OggOpusError::Unimplemented)
    }

    pub fn tags(&self, _link_index: Option<usize>) -> Result<&OpusTags, OggOpusError> {
        Err(OggOpusError::Unimplemented)
    }

    pub fn set_gain_offset(
        &mut self,
        _gain_type: GainType,
        _offset_q8: i32,
    ) -> Result<(), OggOpusError> {
        Err(OggOpusError::Unimplemented)
    }

    pub fn pcm_seek(&mut self, _pcm_offset: u64) -> Result<(), OggOpusError> {
        Err(OggOpusError::Unimplemented)
    }

    pub fn read_float(&mut self, _pcm: &mut [f32]) -> Result<usize, OggOpusError> {
        Err(OggOpusError::Unimplemented)
    }

    pub fn read_float_stereo(&mut self, _pcm: &mut [f32]) -> Result<usize, OggOpusError> {
        Err(OggOpusError::Unimplemented)
    }
}
