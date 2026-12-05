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

#[cfg(not(verus_keep_ghost))]
pub mod downmix;
#[cfg(not(verus_keep_ghost))]
pub mod encoder;
#[cfg(not(verus_keep_ghost))]
pub mod file;
#[cfg(not(verus_keep_ghost))]
pub mod resampler;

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
                f.write_str("unsupported or unimplemented Ogg Opus feature")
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

#[cfg(not(verus_keep_ghost))]
pub use crate::downmix::downmix_to_stereo;
#[cfg(not(verus_keep_ghost))]
pub use crate::encoder::{
    CallbackSink, OggOpusEncoder, PullSink, OPUS_APPLICATION_AUDIO,
    OPUS_APPLICATION_RESTRICTED_LOWDELAY, OPUS_APPLICATION_VOIP, OPUS_AUTO,
    OPUS_BANDWIDTH_FULLBAND, OPUS_BANDWIDTH_MEDIUMBAND, OPUS_BANDWIDTH_NARROWBAND,
    OPUS_BANDWIDTH_SUPERWIDEBAND, OPUS_BANDWIDTH_WIDEBAND, OPUS_BITRATE_MAX,
    OPUS_FRAMESIZE_100_MS, OPUS_FRAMESIZE_10_MS, OPUS_FRAMESIZE_120_MS, OPUS_FRAMESIZE_20_MS,
    OPUS_FRAMESIZE_2_5_MS, OPUS_FRAMESIZE_40_MS, OPUS_FRAMESIZE_5_MS, OPUS_FRAMESIZE_60_MS,
    OPUS_FRAMESIZE_80_MS, OPUS_FRAMESIZE_ARG, OPUS_SIGNAL_MUSIC, OPUS_SIGNAL_VOICE,
};
#[cfg(not(verus_keep_ghost))]
pub use crate::file::OggOpusFile;
#[cfg(not(verus_keep_ghost))]
pub use crate::resampler::SincResampler;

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
    GetSerialno,
    GetHeaderGain,
    SetApplication(i32),
    GetApplication,
    SetBitrate(i32),
    GetBitrate,
    SetMaxBandwidth(i32),
    GetMaxBandwidth,
    SetBandwidth(i32),
    GetBandwidth,
    SetVbr(i32),
    GetVbr,
    SetVbrConstraint(i32),
    GetVbrConstraint,
    SetComplexity(i32),
    GetComplexity,
    SetSignal(i32),
    GetSignal,
    SetForceChannels(i32),
    GetForceChannels,
    SetInbandFec(i32),
    GetInbandFec,
    SetPacketLossPerc(i32),
    GetPacketLossPerc,
    SetDtx(i32),
    GetDtx,
    SetLsbDepth(i32),
    GetLsbDepth,
    SetExpertFrameDuration(i32),
    GetExpertFrameDuration,
    SetPredictionDisabled(i32),
    GetPredictionDisabled,
    SetPhaseInversionDisabled(i32),
    GetPhaseInversionDisabled,
    GetFinalRange,
    GetLookahead,
    SetRawCtl(i32, i32),
    GetRawCtl(i32),
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GainType {
    Header,
    Album,
    Track,
    Absolute,
}
