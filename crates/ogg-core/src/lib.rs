#![cfg_attr(not(verus_keep_ghost), no_std)]
#![forbid(unsafe_code)]

//! Pure-Rust RFC 3533 Ogg framing layer (`no_std` + `alloc`).
//!
//! M1b skeleton locking Interface Contract 3. Full implementation and Verus Q1
//! proofs (`ogg_crc32` GF(2) equivalence, lacing bijection, page bounds) land in M5 (`F18`).

extern crate alloc;

use alloc::vec::Vec;
use core::fmt;

#[cfg(verus_keep_ghost)]
#[allow(unused_imports)]
use vstd::prelude::*;

pub const OGG_CAPTURE_PATTERN: [u8; 4] = *b"OggS";
pub const OGG_CRC_POLY: u32 = 0x04c1_1db7;
pub const MAX_HEADER_SIZE: usize = 27 + 255;
pub const MAX_BODY_SIZE: usize = 255 * 255;
pub const MAX_PAGE_SIZE: usize = MAX_HEADER_SIZE + MAX_BODY_SIZE;
pub const FLAG_CONTINUED: u8 = 0x01;
pub const FLAG_BOS: u8 = 0x02;
pub const FLAG_EOS: u8 = 0x04;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OggError {
    InvalidCapturePattern,
    InvalidVersion(u8),
    CrcMismatch { expected: u32, actual: u32 },
    InvalidLacing,
    Truncated,
    PageTooLarge,
    SerialMismatch,
    Discontinuity,
    Unimplemented,
}

impl fmt::Display for OggError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCapturePattern => f.write_str("invalid Ogg capture pattern"),
            Self::InvalidVersion(v) => write!(f, "unsupported Ogg stream version {v}"),
            Self::CrcMismatch { expected, actual } => {
                write!(
                    f,
                    "Ogg CRC32 mismatch: expected 0x{expected:08x}, got 0x{actual:08x}"
                )
            }
            Self::InvalidLacing => f.write_str("invalid Ogg lacing table"),
            Self::Truncated => f.write_str("truncated Ogg page"),
            Self::PageTooLarge => f.write_str("Ogg page exceeds RFC 3533 maximum size"),
            Self::SerialMismatch => f.write_str("Ogg bitstream serial mismatch"),
            Self::Discontinuity => f.write_str("Ogg stream discontinuity"),
            Self::Unimplemented => f.write_str("ogg-core operation unimplemented (scheduled for M5)"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OggPage {
    pub version: u8,
    pub header_type: u8,
    pub granule_position: i64,
    pub bitstream_serial_number: u32,
    pub page_sequence_number: u32,
    pub checksum: u32,
    pub segment_table: Vec<u8>,
    pub body: Vec<u8>,
}

impl OggPage {
    pub const fn is_continued(&self) -> bool {
        (self.header_type & FLAG_CONTINUED) != 0
    }

    pub const fn is_bos(&self) -> bool {
        (self.header_type & FLAG_BOS) != 0
    }

    pub const fn is_eos(&self) -> bool {
        (self.header_type & FLAG_EOS) != 0
    }

    pub fn parse(_bytes: &[u8]) -> Result<(Self, usize), OggError> {
        Err(OggError::Unimplemented)
    }

    pub fn serialize(&self) -> Result<Vec<u8>, OggError> {
        Err(OggError::Unimplemented)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OggPacket {
    pub data: Vec<u8>,
    pub bos: bool,
    pub eos: bool,
    pub granule_position: i64,
    pub packet_no: i64,
}

#[derive(Debug, Default)]
pub struct OggSyncState {
    buffer: Vec<u8>,
}

impl OggSyncState {
    pub const fn new() -> Self {
        Self { buffer: Vec::new() }
    }

    pub fn write(&mut self, data: &[u8]) {
        self.buffer.extend_from_slice(data);
    }

    pub fn page_out(&mut self) -> Result<Option<OggPage>, OggError> {
        Err(OggError::Unimplemented)
    }

    pub fn reset(&mut self) {
        self.buffer.clear();
    }
}

#[derive(Debug)]
pub struct OggStreamState {
    serial_no: u32,
}

impl OggStreamState {
    pub const fn new(serial_no: u32) -> Self {
        Self { serial_no }
    }

    pub const fn serial_no(&self) -> u32 {
        self.serial_no
    }

    pub fn page_in(&mut self, _page: &OggPage) -> Result<(), OggError> {
        Err(OggError::Unimplemented)
    }

    pub fn packet_out(&mut self) -> Result<Option<OggPacket>, OggError> {
        Err(OggError::Unimplemented)
    }

    pub fn packet_in(&mut self, _packet: &OggPacket) -> Result<(), OggError> {
        Err(OggError::Unimplemented)
    }

    pub fn page_out(&mut self) -> Result<Option<OggPage>, OggError> {
        Err(OggError::Unimplemented)
    }

    pub fn flush(&mut self) -> Result<Option<OggPage>, OggError> {
        Err(OggError::Unimplemented)
    }
}

pub fn ogg_crc32(_data: &[u8]) -> u32 {
    todo!("Implemented in M5")
}

pub fn encode_lacing(_len: usize) -> Vec<u8> {
    todo!("Implemented in M5")
}

pub fn decode_lacing(_segments: &[u8]) -> Result<Vec<usize>, OggError> {
    Err(OggError::Unimplemented)
}
