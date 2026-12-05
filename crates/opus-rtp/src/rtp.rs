//! RFC 7587 / RFC 3550 Opus RTP header parser, serializer, and modular sequence arithmetic
//! with Verus Q1 formal proofs (zero external dependencies).
//!
//! Verified Q1 theorems:
//! - **Theorem 1**: `parse_rtp(&serialize_rtp(h, payload)) == Ok(RtpPacket { header: h, payload })`
//!   round-trip bijection for all canonical RTP headers (`V == 2`, `!P`, `!X`, `PT <= 127`,
//!   `CC <= 15`) and arbitrary payloads (witnessed by `verified_rtp_roundtrip`).
//! - **Theorem 2**: Total panic/overflow/underflow-free `parse_rtp_bounds` and `parse_rtp` over
//!   arbitrary untrusted `&[u8]` (including `< 12B`, `V != 2`, `CC = 15`, `X = 1` with
//!   `ext_words = u16::MAX`, and `P = 1` with `pad_len = 0` or `pad_len > rem`).
//! - **Theorem 3**: RFC 1982 modular 16-bit sequence ordering (`seq_is_newer`) irreflexivity,
//!   asymmetry, and wraparound successor (`65535 -> 0`) proved with `by (bit_vector)`.

use crate::RtpError;

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Required RTP protocol version (RFC 3550 §5.1).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const RTP_VERSION: u8 = 2;
/// Fixed RTP header length in bytes (without CSRCs or header extension).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const RTP_FIXED_HEADER_LEN: usize = 12;
/// Maximum CSRC count representable in the 4-bit `CC` field.
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const RTP_MAX_CSRC_COUNT: usize = 15;
/// Maximum 7-bit RTP payload type value.
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const RTP_MAX_PAYLOAD_TYPE: u8 = 127;
/// Lowest dynamic RTP payload type (RFC 3551 / RFC 7587).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const RTP_DYNAMIC_PT_MIN: u8 = 96;
/// Highest dynamic RTP payload type (RFC 3551 / RFC 7587).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const RTP_DYNAMIC_PT_MAX: u8 = 127;

/// Parsed RFC 3550 / RFC 7587 RTP packet header.
#[cfg_attr(verus_keep_ghost, verus_verify)]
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

/// Parsed RFC 3550 / RFC 7587 RTP packet with CSRC list, header extension, and padding stripped.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtpPacket {
    pub header: RtpHeader,
    pub payload: Vec<u8>,
}

/// Zero-copy payload slice bounds produced by [`parse_rtp_bounds`].
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtpPayloadRange {
    pub header: RtpHeader,
    pub payload_start: usize,
    pub payload_end: usize,
}

#[cfg(verus_keep_ghost)]
verus! {

pub open spec fn spec_u16_be(b0: u8, b1: u8) -> u16 {
    ((b0 as u16) << 8u16) | (b1 as u16)
}

pub open spec fn spec_u32_be(b0: u8, b1: u8, b2: u8, b3: u8) -> u32 {
    ((b0 as u32) << 24u32) | ((b1 as u32) << 16u32) | ((b2 as u32) << 8u32) | (b3 as u32)
}

pub open spec fn spec_u16_b0(v: u16) -> u8 {
    ((v >> 8u16) & 0xFFu16) as u8
}

pub open spec fn spec_u16_b1(v: u16) -> u8 {
    (v & 0xFFu16) as u8
}

pub open spec fn spec_u32_b0(v: u32) -> u8 {
    ((v >> 24u32) & 0xFFu32) as u8
}

pub open spec fn spec_u32_b1(v: u32) -> u8 {
    ((v >> 16u32) & 0xFFu32) as u8
}

pub open spec fn spec_u32_b2(v: u32) -> u8 {
    ((v >> 8u32) & 0xFFu32) as u8
}

pub open spec fn spec_u32_b3(v: u32) -> u8 {
    (v & 0xFFu32) as u8
}

pub open spec fn spec_pack_b0(version: u8, padding: bool, extension: bool, cc: u8) -> u8 {
    let v = (version & 0x03u8) << 6u8;
    let p = if padding { 0x20u8 } else { 0u8 };
    let x = if extension { 0x10u8 } else { 0u8 };
    let c = cc & 0x0Fu8;
    v | p | x | c
}

pub open spec fn spec_pack_b1(marker: bool, payload_type: u8) -> u8 {
    let m = if marker { 0x80u8 } else { 0u8 };
    let pt = payload_type & 0x7Fu8;
    m | pt
}

pub open spec fn spec_valid_serializable_header(h: &RtpHeader) -> bool {
    h.version == 2u8
        && !h.padding
        && !h.extension
        && h.payload_type <= 127u8
        && h.csrcs@.len() <= 15
}

pub open spec fn spec_seq_diff(seq: u16, last: u16) -> i16 {
    seq.wrapping_sub(last) as i16
}

pub open spec fn spec_seq_is_newer(seq: u16, last: u16) -> bool {
    spec_seq_diff(seq, last) > 0i16
}

pub open spec fn spec_ts_diff(ts: u32, prev: u32) -> i32 {
    ts.wrapping_sub(prev) as i32
}

pub open spec fn spec_is_dynamic_pt(pt: u8) -> bool {
    pt >= 96u8 && pt <= 127u8
}

pub proof fn lemma_u16_be_roundtrip(v: u16)
    ensures
        spec_u16_be(spec_u16_b0(v), spec_u16_b1(v)) == v,
{
    assert(
        ((((((v >> 8u16) & 0xFFu16) as u8) as u16) << 8u16)
            | (((v & 0xFFu16) as u8) as u16)) == v
    ) by (bit_vector);
}

pub proof fn lemma_u32_be_roundtrip(v: u32)
    ensures
        spec_u32_be(spec_u32_b0(v), spec_u32_b1(v), spec_u32_b2(v), spec_u32_b3(v)) == v,
{
    assert(
        ((((((v >> 24u32) & 0xFFu32) as u8) as u32) << 24u32)
            | (((((v >> 16u32) & 0xFFu32) as u8) as u32) << 16u32)
            | (((((v >> 8u32) & 0xFFu32) as u8) as u32) << 8u32)
            | (((v & 0xFFu32) as u8) as u32)) == v
    ) by (bit_vector);
}

pub proof fn lemma_b0_unpack(version: u8, padding: bool, extension: bool, cc: u8)
    requires
        version <= 3u8,
        cc <= 15u8,
    ensures
        ((spec_pack_b0(version, padding, extension, cc) >> 6u8) & 0x03u8) == version,
        (((spec_pack_b0(version, padding, extension, cc) >> 5u8) & 0x01u8) != 0u8) == padding,
        (((spec_pack_b0(version, padding, extension, cc) >> 4u8) & 0x01u8) != 0u8) == extension,
        (spec_pack_b0(version, padding, extension, cc) & 0x0Fu8) == cc,
{
    let p: u8 = if padding { 0x20u8 } else { 0u8 };
    let x: u8 = if extension { 0x10u8 } else { 0u8 };
    let b0: u8 = ((version & 0x03u8) << 6u8) | p | x | (cc & 0x0Fu8);
    assert(
        (((b0 >> 6u8) & 0x03u8) == version)
            && (((b0 >> 5u8) & 0x01u8) == (if p == 0x20u8 { 1u8 } else { 0u8 }))
            && (((b0 >> 4u8) & 0x01u8) == (if x == 0x10u8 { 1u8 } else { 0u8 }))
            && ((b0 & 0x0Fu8) == cc)
    ) by (bit_vector)
        requires
            version <= 3u8,
            cc <= 15u8,
            p == 0u8 || p == 0x20u8,
            x == 0u8 || x == 0x10u8,
            b0 == (((version & 0x03u8) << 6u8) | p | x | (cc & 0x0Fu8));
}

pub proof fn lemma_b1_unpack(marker: bool, payload_type: u8)
    requires
        payload_type <= 127u8,
    ensures
        (((spec_pack_b1(marker, payload_type) >> 7u8) & 0x01u8) != 0u8) == marker,
        (spec_pack_b1(marker, payload_type) & 0x7Fu8) == payload_type,
{
    let m: u8 = if marker { 0x80u8 } else { 0u8 };
    let b1: u8 = m | (payload_type & 0x7Fu8);
    assert(
        (((b1 >> 7u8) & 0x01u8) == (if m == 0x80u8 { 1u8 } else { 0u8 }))
            && ((b1 & 0x7Fu8) == payload_type)
    ) by (bit_vector)
        requires
            payload_type <= 127u8,
            m == 0u8 || m == 0x80u8,
            b1 == (m | (payload_type & 0x7Fu8));
}

pub proof fn lemma_seq_is_newer_irreflexive(a: u16)
    ensures
        !spec_seq_is_newer(a, a),
{
    assert((a.wrapping_sub(a) as i16) == 0i16) by (bit_vector);
}

pub proof fn lemma_seq_is_newer_asymmetric(a: u16, b: u16)
    requires
        spec_seq_is_newer(a, b),
    ensures
        !spec_seq_is_newer(b, a),
{
    assert(
        (a.wrapping_sub(b) as i16) > 0i16 ==> !((b.wrapping_sub(a) as i16) > 0i16)
    ) by (bit_vector);
}

pub proof fn lemma_seq_is_newer_successor(a: u16)
    ensures
        spec_seq_is_newer(a.wrapping_add(1u16), a),
{
    assert((a.wrapping_add(1u16).wrapping_sub(a) as i16) == 1i16) by (bit_vector);
}

pub proof fn lemma_seq_is_newer_wraparound_examples()
    ensures
        spec_seq_is_newer(0u16, 65535u16),
        !spec_seq_is_newer(65535u16, 0u16),
        spec_seq_is_newer(32767u16, 0u16),
        !spec_seq_is_newer(32768u16, 0u16),
{
    assert((0u16.wrapping_sub(65535u16) as i16) == 1i16) by (bit_vector);
    assert((65535u16.wrapping_sub(0u16) as i16) == -1i16) by (bit_vector);
    assert((32767u16.wrapping_sub(0u16) as i16) == 32767i16) by (bit_vector);
    assert((32768u16.wrapping_sub(0u16) as i16) == -32768i16) by (bit_vector);
}

} // verus!

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        offset + 2 <= data@.len(),
    ensures
        ret == spec_u16_be(data@[offset as int], data@[offset as int + 1]),
))]
pub(crate) fn read_u16_be(data: &[u8], offset: usize) -> u16 {
    let b0 = data[offset] as u16;
    let b1 = data[offset + 1] as u16;
    (b0 << 8u16) | b1
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        offset + 4 <= data@.len(),
    ensures
        ret == spec_u32_be(
            data@[offset as int],
            data@[offset as int + 1],
            data@[offset as int + 2],
            data@[offset as int + 3],
        ),
))]
pub(crate) fn read_u32_be(data: &[u8], offset: usize) -> u32 {
    let b0 = data[offset] as u32;
    let b1 = data[offset + 1] as u32;
    let b2 = data[offset + 2] as u32;
    let b3 = data[offset + 3] as u32;
    (b0 << 24u32) | (b1 << 16u32) | (b2 << 8u32) | b3
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        start <= end <= data@.len(),
    ensures
        ret@ =~= data@.subrange(start as int, end as int),
))]
pub(crate) fn copy_range_to_vec(data: &[u8], start: usize, end: usize) -> Vec<u8> {
    let bound = if end <= data.len() { end } else { data.len() };
    let mut i: usize = if start <= bound { start } else { bound };
    let mut out: Vec<u8> = Vec::with_capacity(bound - i);
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            bound == end,
            start <= i <= bound,
            bound <= data@.len(),
            out@ =~= data@.subrange(start as int, i as int),
        decreases bound - i,
    ))]
    while i < bound {
        out.push(data[i]);
        i += 1;
    }
    out
}

/// Returns `true` if `pt` lies in the RFC 3551 / RFC 7587 dynamic payload type range (`96..=127`).
#[allow(clippy::manual_range_contains)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_is_dynamic_pt(pt),
))]
pub fn is_dynamic_payload_type(pt: u8) -> bool {
    pt >= RTP_DYNAMIC_PT_MIN && pt <= RTP_DYNAMIC_PT_MAX
}

/// Signed RFC 1982 modular difference `(seq - last) mod 2^16` mapped to `i16`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_seq_diff(seq, last),
))]
pub fn seq_diff(seq: u16, last: u16) -> i16 {
    seq.wrapping_sub(last) as i16
}

/// Returns `true` iff `seq` is strictly newer than `last` in 16-bit RFC 1982 serial number
/// arithmetic (`(seq.wrapping_sub(last) as i16) > 0`), handling `65535 -> 0` wraparound and
/// rejecting duplicates and out-of-order packets.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_seq_is_newer(seq, last),
        seq == last ==> !ret,
        ret ==> !spec_seq_is_newer(last, seq),
        seq == last.wrapping_add(1u16) ==> ret,
))]
pub fn seq_is_newer(seq: u16, last: u16) -> bool {
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_seq_is_newer_irreflexive(last);
        if spec_seq_is_newer(seq, last) {
            lemma_seq_is_newer_asymmetric(seq, last);
        }
        lemma_seq_is_newer_successor(last);
    }
    seq_diff(seq, last) > 0
}

/// Signed 32-bit modular RTP timestamp difference `(ts - prev) mod 2^32` mapped to `i32`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_ts_diff(ts, prev),
))]
pub fn ts_diff(ts: u32, prev: u32) -> i32 {
    ts.wrapping_sub(prev) as i32
}

/// Parses an RFC 3550 / RFC 7587 RTP packet header and returns the verified payload byte range
/// `[payload_start, payload_end)` inside `bytes`.
///
/// Validation order:
/// 1. Fixed 12-byte header length (`Truncated`).
/// 2. Strict `version == 2` (`InvalidVersion(v)`).
/// 3. CSRC list `12 + 4 * cc <= bytes.len()` (`Truncated`).
/// 4. Optional header extension (`X == 1`): `4 + 4 * ext_words` (`InvalidExtension`).
/// 5. Optional trailing padding (`P == 1`): `1 <= pad_len <= rem` (`InvalidPadding`).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        bytes@.len() < 12 ==> (ret matches Err(RtpError::Truncated)),
        bytes@.len() >= 12 && ((bytes@[0] >> 6u8) & 0x03u8) != 2u8 ==> (
            ret matches Err(RtpError::InvalidVersion(v))
                && v == ((bytes@[0] >> 6u8) & 0x03u8)
        ),
        match ret {
            Ok(range) => {
                bytes@.len() >= 12
                && 12 <= range.payload_start
                && range.payload_start <= range.payload_end
                && range.payload_end <= bytes@.len()
                && range.header.version == 2u8
                && range.header.padding == (((bytes@[0] >> 5u8) & 0x01u8) != 0u8)
                && range.header.extension == (((bytes@[0] >> 4u8) & 0x01u8) != 0u8)
                && range.header.marker == (((bytes@[1] >> 7u8) & 0x01u8) != 0u8)
                && range.header.payload_type == (bytes@[1] & 0x7Fu8)
                && range.header.payload_type <= 127u8
                && range.header.sequence_number == spec_u16_be(bytes@[2], bytes@[3])
                && range.header.timestamp == spec_u32_be(bytes@[4], bytes@[5], bytes@[6], bytes@[7])
                && range.header.ssrc == spec_u32_be(bytes@[8], bytes@[9], bytes@[10], bytes@[11])
                && range.header.csrcs@.len() == (bytes@[0] & 0x0Fu8) as int
                && range.header.csrcs@.len() <= 15
                && (forall|k: int| 0 <= k < range.header.csrcs@.len() ==>
                    #[trigger] range.header.csrcs@[k] == spec_u32_be(
                        bytes@[12 + 4 * k],
                        bytes@[12 + 4 * k + 1],
                        bytes@[12 + 4 * k + 2],
                        bytes@[12 + 4 * k + 3],
                    ))
                && ((!range.header.extension && !range.header.padding) ==> (
                    range.payload_start == 12 + 4 * range.header.csrcs@.len()
                    && range.payload_end == bytes@.len()
                ))
            },
            Err(_) => {
                !(bytes@.len() >= 12
                    && ((bytes@[0] >> 6u8) & 0x03u8) == 2u8
                    && (((bytes@[0] >> 5u8) & 0x01u8) == 0u8)
                    && (((bytes@[0] >> 4u8) & 0x01u8) == 0u8)
                    && 12 + 4 * ((bytes@[0] & 0x0Fu8) as int) <= bytes@.len())
            },
        },
))]
pub fn parse_rtp_bounds(bytes: &[u8]) -> Result<RtpPayloadRange, RtpError> {
    if bytes.len() < RTP_FIXED_HEADER_LEN {
        return Err(RtpError::Truncated);
    }
    let b0 = bytes[0];
    let b1 = bytes[1];
    let version = (b0 >> 6u8) & 0x03u8;
    if version != RTP_VERSION {
        return Err(RtpError::InvalidVersion(version));
    }
    let padding = ((b0 >> 5u8) & 0x01u8) != 0u8;
    let extension = ((b0 >> 4u8) & 0x01u8) != 0u8;
    let cc_u8 = b0 & 0x0Fu8;
    let cc = cc_u8 as usize;
    let marker = ((b1 >> 7u8) & 0x01u8) != 0u8;
    let payload_type = b1 & 0x7Fu8;

    #[cfg(verus_keep_ghost)]
    proof! {
        assert((b0 & 0x0Fu8) <= 15u8) by (bit_vector);
        assert((b1 & 0x7Fu8) <= 127u8) by (bit_vector);
    }

    let sequence_number = read_u16_be(bytes, 2);
    let timestamp = read_u32_be(bytes, 4);
    let ssrc = read_u32_be(bytes, 8);

    let csrc_bytes = cc * 4;
    let csrc_end = RTP_FIXED_HEADER_LEN + csrc_bytes;
    if csrc_end > bytes.len() {
        return Err(RtpError::Truncated);
    }

    let mut csrcs: Vec<u32> = Vec::with_capacity(cc);
    let mut idx: usize = 0;
    let mut pos: usize = RTP_FIXED_HEADER_LEN;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            cc <= 15,
            csrc_end == 12 + 4 * cc,
            csrc_end <= bytes@.len(),
            idx <= cc,
            pos == 12 + 4 * idx,
            pos <= csrc_end,
            csrcs@.len() == idx,
            forall|k: int| 0 <= k < idx ==>
                #[trigger] csrcs@[k] == spec_u32_be(
                    bytes@[12 + 4 * k],
                    bytes@[12 + 4 * k + 1],
                    bytes@[12 + 4 * k + 2],
                    bytes@[12 + 4 * k + 3],
                ),
        decreases cc - idx,
    ))]
    while idx < cc && pos <= bytes.len() - 4 {
        let csrc = read_u32_be(bytes, pos);
        csrcs.push(csrc);
        pos += 4;
        idx += 1;
    }

    if extension {
        if pos > bytes.len() - 4 {
            return Err(RtpError::InvalidExtension);
        }
        let ext_words = read_u16_be(bytes, pos + 2) as usize;
        pos += 4;
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(ext_words <= 65535usize);
        }
        let ext_bytes = ext_words * 4;
        if bytes.len() - pos < ext_bytes {
            return Err(RtpError::InvalidExtension);
        }
        pos += ext_bytes;
    }

    let mut end = bytes.len();
    if padding {
        let rem = end - pos;
        if rem == 0 {
            return Err(RtpError::InvalidPadding);
        }
        let pad_len = bytes[end - 1] as usize;
        if pad_len == 0 || pad_len > rem {
            return Err(RtpError::InvalidPadding);
        }
        end -= pad_len;
    }

    let header = RtpHeader {
        version,
        padding,
        extension,
        marker,
        payload_type,
        sequence_number,
        timestamp,
        ssrc,
        csrcs,
    };

    Ok(RtpPayloadRange {
        header,
        payload_start: pos,
        payload_end: end,
    })
}

/// Parses an RFC 3550 / RFC 7587 RTP packet, stripping CSRCs, header extension, and trailing
/// padding to yield the exact Opus payload bytes.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        bytes@.len() < 12 ==> (ret matches Err(RtpError::Truncated)),
        bytes@.len() >= 12 && ((bytes@[0] >> 6u8) & 0x03u8) != 2u8 ==> (
            ret matches Err(RtpError::InvalidVersion(v))
                && v == ((bytes@[0] >> 6u8) & 0x03u8)
        ),
        match ret {
            Ok(pkt) => {
                bytes@.len() >= 12
                && pkt.header.version == 2u8
                && pkt.header.padding == (((bytes@[0] >> 5u8) & 0x01u8) != 0u8)
                && pkt.header.extension == (((bytes@[0] >> 4u8) & 0x01u8) != 0u8)
                && pkt.header.marker == (((bytes@[1] >> 7u8) & 0x01u8) != 0u8)
                && pkt.header.payload_type == (bytes@[1] & 0x7Fu8)
                && pkt.header.payload_type <= 127u8
                && pkt.header.sequence_number == spec_u16_be(bytes@[2], bytes@[3])
                && pkt.header.timestamp == spec_u32_be(bytes@[4], bytes@[5], bytes@[6], bytes@[7])
                && pkt.header.ssrc == spec_u32_be(bytes@[8], bytes@[9], bytes@[10], bytes@[11])
                && pkt.header.csrcs@.len() == (bytes@[0] & 0x0Fu8) as int
                && pkt.header.csrcs@.len() <= 15
                && (forall|k: int| 0 <= k < pkt.header.csrcs@.len() ==>
                    #[trigger] pkt.header.csrcs@[k] == spec_u32_be(
                        bytes@[12 + 4 * k],
                        bytes@[12 + 4 * k + 1],
                        bytes@[12 + 4 * k + 2],
                        bytes@[12 + 4 * k + 3],
                    ))
                && pkt.payload@.len() <= bytes@.len() - 12
                && ((!pkt.header.extension && !pkt.header.padding) ==> (
                    pkt.payload@ =~= bytes@.subrange(
                        12 + 4 * (pkt.header.csrcs@.len() as int),
                        bytes@.len() as int,
                    )
                ))
            },
            Err(_) => {
                !(bytes@.len() >= 12
                    && ((bytes@[0] >> 6u8) & 0x03u8) == 2u8
                    && (((bytes@[0] >> 5u8) & 0x01u8) == 0u8)
                    && (((bytes@[0] >> 4u8) & 0x01u8) == 0u8)
                    && 12 + 4 * ((bytes@[0] & 0x0Fu8) as int) <= bytes@.len())
            },
        },
))]
pub fn parse_rtp(bytes: &[u8]) -> Result<RtpPacket, RtpError> {
    let range = parse_rtp_bounds(bytes)?;
    let payload = copy_range_to_vec(bytes, range.payload_start, range.payload_end);
    Ok(RtpPacket {
        header: range.header,
        payload,
    })
}

/// Infallibly serializes an RTP header and payload into RFC 3550 network byte order.
///
/// Clamps `csrcs` to at most 15 entries and masks bit-fields so this function never panics.
/// For strict validation returning `Result`, see [`serialize_rtp_checked`].
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret@.len() == 12 + 4 * (if header.csrcs@.len() > 15 { 15int } else { header.csrcs@.len() as int }) + payload@.len(),
        ret@[0] == spec_pack_b0(
            header.version,
            header.padding,
            header.extension,
            (if header.csrcs@.len() > 15 { 15nat } else { header.csrcs@.len() }) as u8,
        ),
        ret@[1] == spec_pack_b1(header.marker, header.payload_type),
        ret@[2] == spec_u16_b0(header.sequence_number),
        ret@[3] == spec_u16_b1(header.sequence_number),
        ret@[4] == spec_u32_b0(header.timestamp),
        ret@[5] == spec_u32_b1(header.timestamp),
        ret@[6] == spec_u32_b2(header.timestamp),
        ret@[7] == spec_u32_b3(header.timestamp),
        ret@[8] == spec_u32_b0(header.ssrc),
        ret@[9] == spec_u32_b1(header.ssrc),
        ret@[10] == spec_u32_b2(header.ssrc),
        ret@[11] == spec_u32_b3(header.ssrc),
        forall|k: int| 0 <= k < (if header.csrcs@.len() > 15 { 15int } else { header.csrcs@.len() as int }) ==> (
            ret@[12 + 4 * k] == spec_u32_b0(#[trigger] header.csrcs@[k])
            && ret@[12 + 4 * k + 1] == spec_u32_b1(header.csrcs@[k])
            && ret@[12 + 4 * k + 2] == spec_u32_b2(header.csrcs@[k])
            && ret@[12 + 4 * k + 3] == spec_u32_b3(header.csrcs@[k])
        ),
        ret@.subrange(
            12 + 4 * (if header.csrcs@.len() > 15 { 15int } else { header.csrcs@.len() as int }),
            ret@.len() as int,
        ) =~= payload@,
))]
pub fn serialize_rtp(header: &RtpHeader, payload: &[u8]) -> Vec<u8> {
    let cc = if header.csrcs.len() > RTP_MAX_CSRC_COUNT {
        RTP_MAX_CSRC_COUNT
    } else {
        header.csrcs.len()
    };
    let header_len = RTP_FIXED_HEADER_LEN + 4 * cc;
    let cap = if payload.len() <= usize::MAX - header_len {
        header_len + payload.len()
    } else {
        usize::MAX
    };
    let mut out: Vec<u8> = Vec::with_capacity(cap);

    let v_bits = (header.version & 0x03u8) << 6u8;
    let p_bit = if header.padding { 0x20u8 } else { 0u8 };
    let x_bit = if header.extension { 0x10u8 } else { 0u8 };
    let cc_bits = (cc as u8) & 0x0Fu8;
    let b0 = v_bits | p_bit | x_bit | cc_bits;

    let m_bit = if header.marker { 0x80u8 } else { 0u8 };
    let pt_bits = header.payload_type & 0x7Fu8;
    let b1 = m_bit | pt_bits;

    let seq = header.sequence_number;
    let ts = header.timestamp;
    let ssrc = header.ssrc;

    let fixed: [u8; 12] = [
        b0,
        b1,
        ((seq >> 8u16) & 0xFFu16) as u8,
        (seq & 0xFFu16) as u8,
        ((ts >> 24u32) & 0xFFu32) as u8,
        ((ts >> 16u32) & 0xFFu32) as u8,
        ((ts >> 8u32) & 0xFFu32) as u8,
        (ts & 0xFFu32) as u8,
        ((ssrc >> 24u32) & 0xFFu32) as u8,
        ((ssrc >> 16u32) & 0xFFu32) as u8,
        ((ssrc >> 8u32) & 0xFFu32) as u8,
        (ssrc & 0xFFu32) as u8,
    ];
    out.extend_from_slice(&fixed);

    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            cc <= 15,
            cc <= header.csrcs@.len(),
            i <= cc,
            out@.len() == 12 + 4 * i,
            out@[0] == spec_pack_b0(header.version, header.padding, header.extension, cc as u8),
            out@[1] == spec_pack_b1(header.marker, header.payload_type),
            out@[2] == spec_u16_b0(header.sequence_number),
            out@[3] == spec_u16_b1(header.sequence_number),
            out@[4] == spec_u32_b0(header.timestamp),
            out@[5] == spec_u32_b1(header.timestamp),
            out@[6] == spec_u32_b2(header.timestamp),
            out@[7] == spec_u32_b3(header.timestamp),
            out@[8] == spec_u32_b0(header.ssrc),
            out@[9] == spec_u32_b1(header.ssrc),
            out@[10] == spec_u32_b2(header.ssrc),
            out@[11] == spec_u32_b3(header.ssrc),
            forall|k: int| 0 <= k < i ==> (
                out@[12 + 4 * k] == spec_u32_b0(#[trigger] header.csrcs@[k])
                && out@[12 + 4 * k + 1] == spec_u32_b1(header.csrcs@[k])
                && out@[12 + 4 * k + 2] == spec_u32_b2(header.csrcs@[k])
                && out@[12 + 4 * k + 3] == spec_u32_b3(header.csrcs@[k])
            ),
        decreases cc - i,
    ))]
    while i < cc && i < header.csrcs.len() {
        let c = header.csrcs[i];
        out.push(((c >> 24u32) & 0xFFu32) as u8);
        out.push(((c >> 16u32) & 0xFFu32) as u8);
        out.push(((c >> 8u32) & 0xFFu32) as u8);
        out.push((c & 0xFFu32) as u8);
        i += 1;
    }

    let mut j: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            cc <= 15,
            cc <= header.csrcs@.len(),
            header_len == 12 + 4 * cc,
            j <= payload@.len(),
            out@.len() == header_len + j,
            out@[0] == spec_pack_b0(header.version, header.padding, header.extension, cc as u8),
            out@[1] == spec_pack_b1(header.marker, header.payload_type),
            out@[2] == spec_u16_b0(header.sequence_number),
            out@[3] == spec_u16_b1(header.sequence_number),
            out@[4] == spec_u32_b0(header.timestamp),
            out@[5] == spec_u32_b1(header.timestamp),
            out@[6] == spec_u32_b2(header.timestamp),
            out@[7] == spec_u32_b3(header.timestamp),
            out@[8] == spec_u32_b0(header.ssrc),
            out@[9] == spec_u32_b1(header.ssrc),
            out@[10] == spec_u32_b2(header.ssrc),
            out@[11] == spec_u32_b3(header.ssrc),
            forall|k: int| 0 <= k < cc ==> (
                out@[12 + 4 * k] == spec_u32_b0(#[trigger] header.csrcs@[k])
                && out@[12 + 4 * k + 1] == spec_u32_b1(header.csrcs@[k])
                && out@[12 + 4 * k + 2] == spec_u32_b2(header.csrcs@[k])
                && out@[12 + 4 * k + 3] == spec_u32_b3(header.csrcs@[k])
            ),
            out@.subrange(header_len as int, out@.len() as int) =~= payload@.subrange(0, j as int),
        decreases payload@.len() - j,
    ))]
    while j < payload.len() {
        out.push(payload[j]);
        j += 1;
    }

    out
}

/// Strictly validates an [`RtpHeader`] before serializing into RFC 3550 wire bytes.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        spec_valid_serializable_header(header) ==> (ret matches Ok(_)),
        !spec_valid_serializable_header(header) ==> (ret matches Err(_)),
))]
pub fn serialize_rtp_checked(header: &RtpHeader, payload: &[u8]) -> Result<Vec<u8>, RtpError> {
    if header.version != RTP_VERSION {
        return Err(RtpError::InvalidVersion(header.version));
    }
    if header.payload_type > RTP_MAX_PAYLOAD_TYPE {
        return Err(RtpError::InvalidPayloadType(header.payload_type));
    }
    if header.csrcs.len() > RTP_MAX_CSRC_COUNT {
        return Err(RtpError::TooManyCsrcs(header.csrcs.len()));
    }
    if header.padding {
        return Err(RtpError::InvalidPadding);
    }
    if header.extension {
        return Err(RtpError::InvalidExtension);
    }
    Ok(serialize_rtp(header, payload))
}

/// Executable Verus Q1 witness proving Theorem 1:
/// `parse_rtp(&serialize_rtp(header, payload)) == Ok(RtpPacket { header, payload })`
/// for every valid canonical RTP header (`V == 2`, `!P`, `!X`, `PT <= 127`, `CC <= 15`)
/// and arbitrary payload slice.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        spec_valid_serializable_header(header),
    ensures
        ret matches Ok(pkt)
            && pkt.header.version == header.version
            && pkt.header.padding == header.padding
            && pkt.header.extension == header.extension
            && pkt.header.marker == header.marker
            && pkt.header.payload_type == header.payload_type
            && pkt.header.sequence_number == header.sequence_number
            && pkt.header.timestamp == header.timestamp
            && pkt.header.ssrc == header.ssrc
            && pkt.header.csrcs@ =~= header.csrcs@
            && pkt.payload@ =~= payload@,
))]
pub fn verified_rtp_roundtrip(header: &RtpHeader, payload: &[u8]) -> Result<RtpPacket, RtpError> {
    let wire = serialize_rtp(header, payload);
    #[cfg(verus_keep_ghost)]
    proof! {
        let cc_u8 = header.csrcs@.len() as u8;
        lemma_b0_unpack(header.version, header.padding, header.extension, cc_u8);
        lemma_b1_unpack(header.marker, header.payload_type);
        lemma_u16_be_roundtrip(header.sequence_number);
        lemma_u32_be_roundtrip(header.timestamp);
        lemma_u32_be_roundtrip(header.ssrc);
    }
    let parsed = parse_rtp(&wire)?;
    #[cfg(verus_keep_ghost)]
    proof! {
        assert forall|k: int| 0 <= k < header.csrcs@.len() implies
            parsed.header.csrcs@[k] == #[trigger] header.csrcs@[k]
        by {
            let v = header.csrcs@[k];
            lemma_u32_be_roundtrip(v);
            assert(wire@[12 + 4 * k] == spec_u32_b0(v));
            assert(wire@[12 + 4 * k + 1] == spec_u32_b1(v));
            assert(wire@[12 + 4 * k + 2] == spec_u32_b2(v));
            assert(wire@[12 + 4 * k + 3] == spec_u32_b3(v));
            assert(parsed.header.csrcs@[k] == spec_u32_be(
                wire@[12 + 4 * k],
                wire@[12 + 4 * k + 1],
                wire@[12 + 4 * k + 2],
                wire@[12 + 4 * k + 3],
            ));
        }
        assert(parsed.header.csrcs@ =~= header.csrcs@);
        assert(parsed.payload@ =~= payload@);
    }
    Ok(parsed)
}
