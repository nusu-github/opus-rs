#![no_std]
#![deny(unsafe_code)]

#[cfg(all(
    feature = "fixed_point",
    any(feature = "dred", feature = "deep_plc", feature = "osce")
))]
compile_error!(
    "fixed_point cannot be combined with dred, deep_plc, or osce; the pinned C reference does not support these configurations"
);

extern crate alloc;

mod test_trace;

mod analysis;
pub mod bitdepth;
mod celt;
mod codec;
#[cfg(feature = "custom_modes")]
pub mod custom;
#[cfg(test)]
mod decoder;
#[cfg(any(feature = "dred", feature = "osce"))]
mod dnn_tables;
#[cfg(feature = "deep_plc")]
mod dnn_utils;
#[cfg(any(feature = "dred", feature = "osce"))]
mod dnn_weights;
mod dred;
mod dred_constants;
#[cfg(feature = "dred")]
mod dred_encoder;
#[cfg(feature = "dred")]
mod dred_rdovae_dec;
#[cfg(feature = "dred")]
mod dred_rdovae_dec_data;
#[cfg(feature = "dred")]
mod dred_rdovae_enc;
#[cfg(feature = "dred")]
mod dred_rdovae_enc_data;
mod dred_stats_data;
pub mod entropy;
mod extensions;
#[cfg(feature = "deep_plc")]
pub mod fargan;
#[cfg(feature = "dred")]
mod lpcnet_enc;
mod mapping_matrix;
#[cfg(feature = "hoa_order_6")]
mod mapping_matrix_hoa;
mod math;
mod mlp;
mod mlp_data;
#[cfg(any(feature = "dred", feature = "osce"))]
mod nnet;
pub mod oggreader;
mod opus;
mod opus_decoder;
mod opus_encoder;
mod opus_multistream;
#[cfg(feature = "osce")]
pub mod osce;
mod packet;
#[cfg(feature = "dred")]
mod pitchdnn;
#[cfg(feature = "dred")]
mod pitchdnn_data;
#[cfg(feature = "deep_plc")]
mod plc_model;
mod projection;
pub mod range;
mod repacketizer;
pub mod resample;
pub mod silk;

pub mod ffi;
pub mod simd_f32;
pub mod simd_i32;
pub mod verified;
pub mod verified_fp;

/// Standard libopus error codes mapped 1:1 to `include/opus_defines.h`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum OpusError {
    /// `OPUS_OK` (0)
    Ok = 0,
    /// `OPUS_BAD_ARG` (-1)
    BadArg = -1,
    /// `OPUS_BUFFER_TOO_SMALL` (-2)
    BufferTooSmall = -2,
    /// `OPUS_INTERNAL_ERROR` (-3)
    InternalError = -3,
    /// `OPUS_INVALID_PACKET` (-4)
    InvalidPacket = -4,
    /// `OPUS_UNIMPLEMENTED` (-5)
    Unimplemented = -5,
    /// `OPUS_INVALID_STATE` (-6)
    InvalidState = -6,
    /// `OPUS_ALLOC_FAIL` (-7)
    AllocFail = -7,
}

impl OpusError {
    #[must_use]
    pub const fn code(self) -> i32 {
        self as i32
    }

    #[must_use]
    pub const fn from_code(code: i32) -> Option<Self> {
        match code {
            0 => Some(Self::Ok),
            -1 => Some(Self::BadArg),
            -2 => Some(Self::BufferTooSmall),
            -3 => Some(Self::InternalError),
            -4 => Some(Self::InvalidPacket),
            -5 => Some(Self::Unimplemented),
            -6 => Some(Self::InvalidState),
            -7 => Some(Self::AllocFail),
            _ => None,
        }
    }
}

impl core::fmt::Display for OpusError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let msg = match self {
            Self::Ok => "success",
            Self::BadArg => "invalid argument",
            Self::BufferTooSmall => "buffer too small",
            Self::InternalError => "internal error",
            Self::InvalidPacket => "corrupted stream",
            Self::Unimplemented => "request not implemented",
            Self::InvalidState => "invalid state",
            Self::AllocFail => "memory allocation failed",
        };
        f.write_str(msg)
    }
}

impl core::error::Error for OpusError {}

impl From<PacketError> for OpusError {
    fn from(err: PacketError) -> Self {
        match err {
            PacketError::BadArgument => Self::BadArg,
            PacketError::InvalidPacket => Self::InvalidPacket,
        }
    }
}

impl From<OpusDecodeError> for OpusError {
    fn from(err: OpusDecodeError) -> Self {
        match err {
            OpusDecodeError::BadArgument => Self::BadArg,
            OpusDecodeError::BufferTooSmall => Self::BufferTooSmall,
            OpusDecodeError::InvalidPacket => Self::InvalidPacket,
            OpusDecodeError::InternalError => Self::InternalError,
            OpusDecodeError::Unimplemented => Self::Unimplemented,
        }
    }
}

impl From<OpusEncodeError> for OpusError {
    fn from(err: OpusEncodeError) -> Self {
        match err {
            OpusEncodeError::BadArgument => Self::BadArg,
            OpusEncodeError::BufferTooSmall => Self::BufferTooSmall,
            OpusEncodeError::InternalError | OpusEncodeError::Silk(_) => Self::InternalError,
            OpusEncodeError::Unimplemented => Self::Unimplemented,
        }
    }
}

pub use crate::codec::{
    Application, Bandwidth, Bitrate, Channels, Decoder, DecoderBuilder, DecoderBuilderError,
    Encoder, EncoderBuilder, EncoderBuilderError, FrameDuration, Signal,
};
pub use crate::opus::opus_pcm_soft_clip;
pub use crate::opus_decoder::{
    OpusDecodeError, OpusDecoder, OpusDecoderCtlError, OpusDecoderInitError,
};
pub use crate::opus_encoder::{
    OpusEncodeError, OpusEncoder, OpusEncoderCtlError, OpusEncoderInitError,
};
pub use crate::opus_multistream::{
    OpusMultistreamDecoder as OpusMSDecoder, OpusMultistreamEncoder as OpusMSEncoder,
};
pub use crate::packet::{
    PacketError, opus_packet_get_bandwidth, opus_packet_get_nb_channels, opus_packet_get_nb_frames,
    opus_packet_get_nb_samples, opus_packet_get_samples_per_frame, opus_packet_has_lbrr,
    opus_packet_parse,
};
pub use crate::projection::{OpusProjectionDecoder, OpusProjectionEncoder};
pub use crate::repacketizer::{OpusRepacketizer, opus_packet_pad, opus_packet_unpad};

/// Low-level APIs that intentionally mirror the original C-style libopus surface.
pub mod c_style_api {
    /// Low-level DRED helpers.
    pub mod dred {
        pub use crate::dred::*;
    }

    /// Low-level packet extension helpers.
    pub mod extensions {
        pub use crate::extensions::*;
    }

    /// Low-level mapping-matrix helpers.
    pub mod mapping_matrix {
        pub use crate::mapping_matrix::*;
    }

    /// Low-level helpers corresponding to `opus.h`.
    pub mod opus {
        pub use crate::opus::*;
    }

    /// Low-level decoder API mirroring libopus.
    pub mod opus_decoder {
        pub use crate::opus_decoder::*;
    }

    /// Low-level encoder API mirroring libopus.
    pub mod opus_encoder {
        pub use crate::opus_encoder::*;
    }

    /// Low-level multistream API mirroring libopus.
    pub mod opus_multistream {
        pub use crate::opus_multistream::*;
    }

    /// Low-level packet inspection helpers.
    pub mod packet {
        pub use crate::packet::*;
    }

    /// Low-level projection API mirroring libopus.
    pub mod projection {
        pub use crate::projection::*;
    }

    /// Low-level repacketizer API mirroring libopus.
    pub mod repacketizer {
        pub use crate::repacketizer::*;
    }
}

/// Returns the textual version identifier for the library, matching
/// `opus_get_version_string` from the reference implementation.
#[must_use]
pub fn opus_get_version_string() -> &'static str {
    crate::celt::opus_get_version_string()
}
