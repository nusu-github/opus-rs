#![cfg_attr(not(verus_keep_ghost), no_std)]
#![cfg_attr(verus_keep_ghost, feature(proc_macro_hygiene))]
#![forbid(unsafe_code)]

//! Pure-Rust RFC 3533 Ogg framing layer (`no_std` + `alloc`) with Verus Q1 formal proofs.
//!
//! Verified Q1 theorems (zero-gap single-source compilation via `verus --compile`):
//! - **Theorem 1 (`crc`)**: Table-driven `ogg_crc32` equals the bit-by-bit GF(2)\[x\]
//!   polynomial division specification (`0x04c1_1db7`, MSB-first, init `0`, xorout `0`).
//! - **Theorem 2 (`lacing`, `page`)**: RFC 3533 lacing encode/decode bijection for arbitrary
//!   packet lengths and `OggPage::serialize` / `OggPage::parse` round-trip bijection.
//! - **Theorem 3 (`page`, `sync`)**: RFC 3533 page size bounds (`<= 65307`), total panic-free
//!   parsing over untrusted byte slices, and `resync_step`/`scan_next_page` strict progress
//!   and termination guarantees.

extern crate alloc;

use core::fmt;

#[cfg(verus_keep_ghost)]
#[allow(unused_imports)]
use vstd::prelude::*;

pub mod crc;
pub mod lacing;
pub mod page;
pub mod stream;
pub mod sync;

#[cfg(all(test, not(verus_keep_ghost)))]
mod tests;

/// RFC 3533 Ogg capture pattern (`"OggS"`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const OGG_CAPTURE_PATTERN: [u8; 4] = *b"OggS";

/// RFC 3533 non-reflected CRC32 generator polynomial.
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const OGG_CRC_POLY: u32 = 0x04c1_1db7;

/// Maximum Ogg page header size (`27 + 255 = 282` bytes).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MAX_HEADER_SIZE: usize = 27 + 255;

/// Maximum Ogg page body size (`255 * 255 = 65025` bytes).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MAX_BODY_SIZE: usize = 255 * 255;

/// Maximum Ogg page total size (`282 + 65025 = 65307` bytes).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MAX_PAGE_SIZE: usize = MAX_HEADER_SIZE + MAX_BODY_SIZE;

/// Header type flag: first packet on page continues a packet from the previous page (`0x01`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const FLAG_CONTINUED: u8 = 0x01;

/// Header type flag: beginning of logical bitstream (`0x02`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const FLAG_BOS: u8 = 0x02;

/// Header type flag: end of logical bitstream (`0x04`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const FLAG_EOS: u8 = 0x04;

/// Errors returned by RFC 3533 Ogg framing, parsing, and stream operations.
#[cfg_attr(verus_keep_ghost, verus_verify)]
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
            Self::Unimplemented => f.write_str("ogg-core operation unimplemented"),
        }
    }
}

impl core::error::Error for OggError {}

pub use crate::crc::{ogg_crc32, ogg_crc32_update};
pub use crate::lacing::{
    decode_lacing, decode_lacing_ex, encode_lacing, verified_lacing_roundtrip,
};
pub use crate::page::{verified_page_roundtrip, OggPacket, OggPage};
pub use crate::stream::{
    OggMuxObservation, OggMuxTracker, OggPageDiagnostics, OggStreamState,
};
pub use crate::sync::{resync_step, scan_next_page, OggSyncState, ResyncAction, SyncScan};
