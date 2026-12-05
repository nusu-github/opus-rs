#![forbid(unsafe_code)]

//! Pure-Rust RFC 7845 / RFC 8486 Ogg Opus container, muxer, and demuxer.
//!
//! M1b skeleton locking Interface Contract 3. Full implementation and Verus Q1
//! proofs (`OpusHead`/`OpusTags` bijection, granule/pre-skip/bisection termination)
//! land in M5 (`F19`, `F20`).

use core::fmt;
use std::marker::PhantomData;

pub use ogg_core::OggError;
pub use opus_rs::OpusError;

#[derive(Debug)]
pub enum OggOpusError {
    Ogg(OggError),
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
    Io(std::io::Error),
    Unimplemented,
}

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
            Self::InvalidMappingFamily(fam) => write!(f, "unsupported channel mapping family {fam}"),
            Self::NotSeekable => f.write_str("stream is not seekable"),
            Self::TooLate => f.write_str("operation too late after header emission"),
            Self::BadArg => f.write_str("invalid argument"),
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::Unimplemented => {
                f.write_str("ogg-opus operation unimplemented (scheduled for M5)")
            }
        }
    }
}

impl std::error::Error for OggOpusError {}

impl From<OggError> for OggOpusError {
    fn from(err: OggError) -> Self {
        Self::Ogg(err)
    }
}

impl From<OpusError> for OggOpusError {
    fn from(err: OpusError) -> Self {
        Self::Opus(err)
    }
}

impl From<std::io::Error> for OggOpusError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelMapping {
    /// RFC 7845 Family 0 (mono/stereo, no mapping table).
    Family0,
    /// RFC 7845 Family 1 (Vorbis surround, 1..=8 channels).
    Family1 {
        stream_count: u8,
        coupled_count: u8,
        mapping: Vec<u8>,
    },
    /// RFC 8486 Family 2 (Ambisonics ACN/SN3D).
    Family2 {
        stream_count: u8,
        coupled_count: u8,
        mapping: Vec<u8>,
    },
    /// RFC 8486 Family 3 (Ambisonics projection, column-major Q15 i16 demixing matrix).
    Family3 {
        stream_count: u8,
        coupled_count: u8,
        demixing_matrix: Vec<i16>,
    },
    /// RFC 7845 Family 255 (discrete unidentified channels, 1..=255).
    Family255 {
        stream_count: u8,
        coupled_count: u8,
        mapping: Vec<u8>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpusHead {
    pub version: u8,
    pub channels: u8,
    pub pre_skip: u16,
    pub input_sample_rate: u32,
    pub output_gain: i16,
    pub mapping_family: u8,
    pub mapping: ChannelMapping,
}

impl OpusHead {
    pub fn parse(_data: &[u8]) -> Result<Self, OggOpusError> {
        Err(OggOpusError::Unimplemented)
    }

    pub fn serialize(&self) -> Result<Vec<u8>, OggOpusError> {
        Err(OggOpusError::Unimplemented)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpusPictureTag {
    pub picture_type: u32,
    pub mime_type: String,
    pub description: String,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub colors: u32,
    pub data: Vec<u8>,
}

impl OpusPictureTag {
    pub fn parse_base64(_value: &str) -> Result<Self, OggOpusError> {
        Err(OggOpusError::Unimplemented)
    }

    pub fn to_base64(&self) -> Result<String, OggOpusError> {
        Err(OggOpusError::Unimplemented)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OpusTags {
    pub vendor: String,
    pub comments: Vec<(String, String)>,
    pub binary_suffix: Option<Vec<u8>>,
}

impl OpusTags {
    pub fn new(vendor: impl Into<String>) -> Self {
        Self {
            vendor: vendor.into(),
            comments: Vec::new(),
            binary_suffix: None,
        }
    }

    pub fn add_comment(
        &mut self,
        _key: impl Into<String>,
        _value: impl Into<String>,
    ) -> Result<(), OggOpusError> {
        Err(OggOpusError::Unimplemented)
    }

    pub fn r128_track_gain(&self) -> Result<Option<i16>, OggOpusError> {
        Err(OggOpusError::Unimplemented)
    }

    pub fn r128_album_gain(&self) -> Result<Option<i16>, OggOpusError> {
        Err(OggOpusError::Unimplemented)
    }

    pub fn pictures(&self) -> Result<Vec<OpusPictureTag>, OggOpusError> {
        Err(OggOpusError::Unimplemented)
    }

    pub fn parse(_data: &[u8]) -> Result<Self, OggOpusError> {
        Err(OggOpusError::Unimplemented)
    }

    pub fn serialize(&self, _padding: usize) -> Result<Vec<u8>, OggOpusError> {
        Err(OggOpusError::Unimplemented)
    }
}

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
