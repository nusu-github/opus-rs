#![cfg_attr(verus_keep_ghost, feature(proc_macro_hygiene))]
#![forbid(unsafe_code)]

//! Pure-Rust RFC 7587 / RFC 3550 Opus RTP encapsulation, pure-Rust `.pcap` reader,
//! real-time UDP sender/receiver, and PCAP-to-Ogg-Opus extraction pipeline with Verus Q1
//! formal proofs.
//!
//! Verified Q1 theorems (zero-gap single-source compilation via `verus --compile`):
//! - **Theorem 1 (`rtp`)**: `parse_rtp(&serialize_rtp(h, payload)) == Ok(RtpPacket { header: h, payload })`
//!   round-trip bijection for all canonical RTP headers (`V == 2`, `!P`, `!X`, `PT <= 127`,
//!   `CC <= 15`).
//! - **Theorem 2 (`rtp`)**: Total panic/overflow/underflow-free `parse_rtp_bounds` and `parse_rtp`
//!   over arbitrary untrusted `&[u8]`.
//! - **Theorem 3 (`rtp`)**: RFC 1982 modular 16-bit sequence ordering (`seq_is_newer`)
//!   irreflexivity, asymmetry, and wraparound successor (`65535 -> 0`).
//! - **Theorem 4 (`frame`)**: Total panic/overflow-free PCAP global/record header and
//!   Ethernet/VLAN/Loopback/SLL + IPv4/IPv6 (RFC 8200 extensions) + UDP offset extraction with
//!   proven termination and in-bounds payload slice guarantees.

#[cfg(not(verus_keep_ghost))]
use core::fmt;

#[cfg(verus_keep_ghost)]
#[allow(unused_imports)]
use vstd::prelude::*;

#[cfg(not(verus_keep_ghost))]
pub use ogg_opus::OggOpusError;
#[cfg(not(verus_keep_ghost))]
pub use opus_rs::OpusError;

pub mod frame;
pub mod rtp;

#[cfg(not(verus_keep_ghost))]
pub mod extract;
#[cfg(not(verus_keep_ghost))]
pub mod pcap;
#[cfg(not(verus_keep_ghost))]
pub mod transport;

#[cfg(all(test, not(verus_keep_ghost)))]
mod tests;

/// Errors returned by RTP parsing, PCAP decoding, UDP transport, and Ogg Opus extraction.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug)]
pub enum RtpError {
    InvalidVersion(u8),
    Truncated,
    InvalidPadding,
    InvalidExtension,
    InvalidPayloadType(u8),
    TooManyCsrcs(usize),
    InvalidPcap,
    #[cfg(not(verus_keep_ghost))]
    OggOpus(OggOpusError),
    #[cfg(not(verus_keep_ghost))]
    Opus(OpusError),
    #[cfg(not(verus_keep_ghost))]
    Io(std::io::Error),
    Unimplemented,
}

#[cfg(not(verus_keep_ghost))]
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
            Self::Unimplemented => f.write_str("opus-rtp operation unimplemented"),
        }
    }
}

#[cfg(not(verus_keep_ghost))]
impl std::error::Error for RtpError {}

#[cfg(not(verus_keep_ghost))]
impl From<ogg_core::OggError> for RtpError {
    fn from(err: ogg_core::OggError) -> Self {
        Self::OggOpus(OggOpusError::Ogg(err))
    }
}

#[cfg(not(verus_keep_ghost))]
impl From<OggOpusError> for RtpError {
    fn from(err: OggOpusError) -> Self {
        Self::OggOpus(err)
    }
}

#[cfg(not(verus_keep_ghost))]
impl From<OpusError> for RtpError {
    fn from(err: OpusError) -> Self {
        Self::Opus(err)
    }
}

#[cfg(not(verus_keep_ghost))]
impl From<std::io::Error> for RtpError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

pub use crate::frame::{
    extract_udp_from_frame, parse_pcap_global_header, parse_pcap_record_header, PcapGlobalHeader,
    PcapLinkType, PcapRecordHeader, UdpFrameSlice, DLT_EN10MB, DLT_LINUX_SLL, DLT_NULL,
    PCAP_GLOBAL_HEADER_LEN, PCAP_RECORD_HEADER_LEN,
};
pub use crate::rtp::{
    is_dynamic_payload_type, parse_rtp, parse_rtp_bounds, seq_diff, seq_is_newer, serialize_rtp,
    serialize_rtp_checked, ts_diff, verified_rtp_roundtrip, RtpHeader, RtpPacket, RtpPayloadRange,
    RTP_DYNAMIC_PT_MAX, RTP_DYNAMIC_PT_MIN, RTP_FIXED_HEADER_LEN, RTP_MAX_CSRC_COUNT,
    RTP_MAX_PAYLOAD_TYPE, RTP_VERSION,
};

#[cfg(not(verus_keep_ghost))]
pub use crate::extract::{
    extract_pcap_to_ogg_opus, opus_packet_samples_48k, PcapExtractConfig, PcapExtractStats,
    DEFAULT_EXTRACT_PRE_SKIP, MAX_PAGE_SAMPLES_48K, MIN_EXTRACT_PRE_SKIP,
};
#[cfg(not(verus_keep_ghost))]
pub use crate::pcap::{PcapReader, MAX_PCAP_PACKET_LEN};
#[cfg(not(verus_keep_ghost))]
pub use crate::transport::{RtpReceiver, RtpSender};
