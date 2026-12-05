#![forbid(unsafe_code)]

//! Pure-Rust RFC 7587 / RFC 3550 Opus RTP encapsulation, pure-Rust `.pcap` reader,
//! and UDP sender/receiver.
//!
//! M1b skeleton locking Interface Contract 3. Full implementation and Verus Q1
//! RTP header round-trip/safety proofs land in M5 (`F21`).

use core::fmt;
use std::marker::PhantomData;

pub use ogg_opus::OggOpusError;
pub use opus_rs::OpusError;

#[derive(Debug)]
pub enum RtpError {
    InvalidVersion(u8),
    Truncated,
    InvalidPadding,
    InvalidExtension,
    InvalidPayloadType(u8),
    TooManyCsrcs(usize),
    InvalidPcap,
    OggOpus(OggOpusError),
    Opus(OpusError),
    Io(std::io::Error),
    Unimplemented,
}

impl fmt::Display for RtpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidVersion(v) => write!(f, "unsupported RTP version {v} (expected 2)"),
            Self::Truncated => f.write_str("truncated RTP packet"),
            Self::InvalidPadding => f.write_str("invalid RTP padding length"),
            Self::InvalidExtension => f.write_str("truncated RTP header extension"),
            Self::InvalidPayloadType(pt) => write!(f, "invalid RTP payload type {pt}"),
            Self::TooManyCsrcs(n) => write!(f, "too many RTP CSRCs ({n} > 15)"),
            Self::InvalidPcap => f.write_str("malformed pcap file"),
            Self::OggOpus(e) => write!(f, "Ogg Opus error: {e}"),
            Self::Opus(e) => write!(f, "Opus error: {e}"),
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::Unimplemented => {
                f.write_str("opus-rtp operation unimplemented (scheduled for M5)")
            }
        }
    }
}

impl std::error::Error for RtpError {}

impl From<OggOpusError> for RtpError {
    fn from(err: OggOpusError) -> Self {
        Self::OggOpus(err)
    }
}

impl From<OpusError> for RtpError {
    fn from(err: OpusError) -> Self {
        Self::Opus(err)
    }
}

impl From<std::io::Error> for RtpError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtpHeader {
    pub version: u8,
    pub padding: bool,
    pub extension: bool,
    pub marker: bool,
    pub payload_type: u8,
    pub sequence_number: u16,
    pub timestamp: u32,
    pub ssrc: u32,
    pub csrcs: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtpPacket {
    pub header: RtpHeader,
    pub payload: Vec<u8>,
}

pub fn parse_rtp(_bytes: &[u8]) -> Result<RtpPacket, RtpError> {
    Err(RtpError::Unimplemented)
}

pub fn serialize_rtp(_header: &RtpHeader, _payload: &[u8]) -> Vec<u8> {
    todo!("Implemented in M5")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PcapLinkType {
    Null,
    Ethernet,
    LinuxSll,
}

#[derive(Debug)]
pub struct PcapReader<R> {
    _reader: PhantomData<R>,
}

impl<R> PcapReader<R> {
    pub fn open(_reader: R) -> Result<Self, RtpError> {
        Err(RtpError::Unimplemented)
    }

    pub fn link_type(&self) -> Result<PcapLinkType, RtpError> {
        Err(RtpError::Unimplemented)
    }

    pub fn next_udp_payload(&mut self) -> Result<Option<(u16, u16, Vec<u8>)>, RtpError> {
        Err(RtpError::Unimplemented)
    }
}

#[derive(Debug)]
pub struct RtpSender {
    _private: (),
}

impl RtpSender {
    pub fn bind(_destination: &str, _port: u16, _payload_type: u8) -> Result<Self, RtpError> {
        Err(RtpError::Unimplemented)
    }

    pub fn send_opus_packet(
        &mut self,
        _opus_packet: &[u8],
        _samples_48k: u32,
    ) -> Result<(), RtpError> {
        Err(RtpError::Unimplemented)
    }
}

#[derive(Debug)]
pub struct RtpReceiver {
    _private: (),
}

impl RtpReceiver {
    pub fn bind(_port: u16, _payload_type: Option<u8>) -> Result<Self, RtpError> {
        Err(RtpError::Unimplemented)
    }

    pub fn recv_rtp(&mut self) -> Result<RtpPacket, RtpError> {
        Err(RtpError::Unimplemented)
    }
}
