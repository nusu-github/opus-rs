//! Verus Q1 verified RFC 9639 FLAC framing primitives:
//! - Non-reflected MSB-first CRC-8 (`0x07`, init `0`) with GF(2)[x] bit-level equivalence proof
//! - Non-reflected MSB-first CRC-16 (`0x8005`, init `0`) with GF(2)[x] bit-level equivalence proof
//! - Total panic-free RFC 9639 §9.1.5 UTF-8 coded frame/sample number decoder
//! - Total panic-free 34-byte `STREAMINFO` parser with validated field bounds

use crate::DspUtilError;

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// FLAC frame header CRC-8 generator polynomial (`x^8 + x^2 + x + 1`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const FLAC_CRC8_POLY: u8 = 0x07;

/// FLAC frame footer CRC-16 generator polynomial (`x^16 + x^15 + x^2 + 1`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const FLAC_CRC16_POLY: u16 = 0x8005;

/// Validated RFC 9639 `STREAMINFO` metadata block.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlacStreamInfo {
    pub min_blocksize: u16,
    pub max_blocksize: u16,
    pub min_framesize: u32,
    pub max_framesize: u32,
    pub sample_rate: u32,
    pub channels: u8,
    pub bits_per_sample: u8,
    pub total_samples: u64,
    pub md5_signature: [u8; 16],
}

#[cfg(verus_keep_ghost)]
verus! {

// ---------------------------------------------------------------------------
// CRC-8 GF(2)[x] Specification & Algebraic Equivalence Proof (poly 0x07)
// ---------------------------------------------------------------------------

pub open spec fn spec_crc8_bit(crc: u8) -> u8 {
    if (crc & 0x80u8) != 0u8 {
        (crc << 1u8) ^ 0x07u8
    } else {
        crc << 1u8
    }
}

pub open spec fn spec_crc8_bits(crc: u8, n: nat) -> u8
    decreases n,
{
    if n == 0 {
        crc
    } else {
        spec_crc8_bit(spec_crc8_bits(crc, (n - 1) as nat))
    }
}

pub open spec fn spec_crc8_byte(crc: u8, b: u8) -> u8 {
    spec_crc8_bits(crc ^ b, 8nat)
}

pub open spec fn spec_crc8_seq_from(init: u8, s: Seq<u8>) -> u8
    decreases s.len(),
{
    if s.len() == 0 {
        init
    } else {
        spec_crc8_byte(spec_crc8_seq_from(init, s.drop_last()), s.last())
    }
}

pub open spec fn spec_crc8_seq(s: Seq<u8>) -> u8 {
    spec_crc8_seq_from(0u8, s)
}

pub proof fn lemma_crc8_byte_step(crc: u8, b: u8)
    ensures
        spec_crc8_byte(0u8, crc ^ b) == spec_crc8_byte(crc, b),
{
    assert((0u8 ^ (crc ^ b)) == (crc ^ b)) by (bit_vector);
}

// ---------------------------------------------------------------------------
// CRC-16 GF(2)[x] Specification & Algebraic Equivalence Proof (poly 0x8005)
// ---------------------------------------------------------------------------

pub open spec fn spec_crc16_bit(crc: u16) -> u16 {
    if (crc & 0x8000u16) != 0u16 {
        (crc << 1u16) ^ 0x8005u16
    } else {
        crc << 1u16
    }
}

pub open spec fn spec_crc16_bits(crc: u16, n: nat) -> u16
    decreases n,
{
    if n == 0 {
        crc
    } else {
        spec_crc16_bit(spec_crc16_bits(crc, (n - 1) as nat))
    }
}

pub open spec fn spec_crc16_byte(crc: u16, b: u8) -> u16 {
    spec_crc16_bits(crc ^ ((b as u16) << 8u16), 8nat)
}

pub open spec fn spec_crc16_seq_from(init: u16, s: Seq<u8>) -> u16
    decreases s.len(),
{
    if s.len() == 0 {
        init
    } else {
        spec_crc16_byte(spec_crc16_seq_from(init, s.drop_last()), s.last())
    }
}

pub open spec fn spec_crc16_seq(s: Seq<u8>) -> u16 {
    spec_crc16_seq_from(0u16, s)
}

proof fn lemma_crc16_bit_xor_linear(x: u16, y: u16)
    ensures
        spec_crc16_bit(x ^ y) == (spec_crc16_bit(x) ^ spec_crc16_bit(y)),
{
    assert(spec_crc16_bit(x ^ y) == (spec_crc16_bit(x) ^ spec_crc16_bit(y))) by (bit_vector);
}

proof fn lemma_crc16_bits_xor_linear(x: u16, y: u16, n: nat)
    ensures
        spec_crc16_bits(x ^ y, n) == (spec_crc16_bits(x, n) ^ spec_crc16_bits(y, n)),
    decreases n,
{
    if n > 0 {
        lemma_crc16_bits_xor_linear(x, y, (n - 1) as nat);
        lemma_crc16_bit_xor_linear(
            spec_crc16_bits(x, (n - 1) as nat),
            spec_crc16_bits(y, (n - 1) as nat),
        );
    }
}

proof fn lemma_crc16_bits_low8_shift8(lo: u16)
    requires
        (lo & 0xFF00u16) == 0u16,
    ensures
        spec_crc16_bits(lo, 8nat) == (lo << 8u16),
{
    reveal_with_fuel(spec_crc16_bits, 9);
    assert(((lo & 0xFF00u16) == 0u16) ==> (
        spec_crc16_bit(spec_crc16_bit(spec_crc16_bit(spec_crc16_bit(
        spec_crc16_bit(spec_crc16_bit(spec_crc16_bit(spec_crc16_bit(lo))))))))
            == (lo << 8u16)
    )) by (bit_vector);
}

proof fn lemma_crc16_byte_decompose(crc: u16, b: u8)
    ensures
        (crc ^ ((b as u16) << 8u16))
            == ((crc & 0x00FFu16) ^ (((((crc >> 8u16) as u8) ^ b) as u16) << 8u16)),
        ((crc & 0x00FFu16) & 0xFF00u16) == 0u16,
        ((crc & 0x00FFu16) << 8u16) == (crc << 8u16),
        (0u16 ^ (((((crc >> 8u16) as u8) ^ b) as u16) << 8u16))
            == (((((crc >> 8u16) as u8) ^ b) as u16) << 8u16),
{
    assert(
        (crc ^ ((b as u16) << 8u16))
            == ((crc & 0x00FFu16) ^ (((((crc >> 8u16) as u8) ^ b) as u16) << 8u16))
    ) by (bit_vector);
    assert(((crc & 0x00FFu16) & 0xFF00u16) == 0u16) by (bit_vector);
    assert(((crc & 0x00FFu16) << 8u16) == (crc << 8u16)) by (bit_vector);
    assert(
        (0u16 ^ (((((crc >> 8u16) as u8) ^ b) as u16) << 8u16))
            == (((((crc >> 8u16) as u8) ^ b) as u16) << 8u16)
    ) by (bit_vector);
}

pub proof fn lemma_crc16_byte_step(crc: u16, b: u8)
    ensures
        ((crc << 8u16) ^ spec_crc16_byte(0u16, ((crc >> 8u16) as u8) ^ b))
            == spec_crc16_byte(crc, b),
{
    let lo = crc & 0x00FFu16;
    let idx = ((crc >> 8u16) as u8) ^ b;
    let hi = (idx as u16) << 8u16;
    lemma_crc16_byte_decompose(crc, b);
    lemma_crc16_bits_xor_linear(lo, hi, 8nat);
    lemma_crc16_bits_low8_shift8(lo);
}

} // verus!

#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_crc8_byte(0u8, idx),
))]
const fn crc8_table_entry(idx: u8) -> u8 {
    let mut r: u8 = idx;
    let mut bit: u8 = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            0 <= bit <= 8,
            r == spec_crc8_bits(idx, bit as nat),
        decreases 8 - bit,
    ))]
    while bit < 8 {
        if (r & 0x80u8) != 0u8 {
            r = (r << 1u8) ^ FLAC_CRC8_POLY;
        } else {
            r <<= 1u8;
        }
        bit += 1;
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        assert((0u8 ^ idx) == idx) by (bit_vector);
    }
    r
}

#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        forall|i: int| 0 <= i < 256 ==> ret[i] == spec_crc8_byte(0u8, i as u8),
))]
const fn make_crc8_table() -> [u8; 256] {
    let mut table = [0u8; 256];
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            0 <= i <= 256,
            forall|j: int| 0 <= j < i ==> table[j] == spec_crc8_byte(0u8, j as u8),
        decreases 256 - i,
    ))]
    while i < 256 {
        table[i] = crc8_table_entry(i as u8);
        i += 1;
    }
    table
}

#[cfg_attr(verus_keep_ghost, verus_spec(
    ensures
        forall|i: int| 0 <= i < 256 ==> CRC8_TABLE[i] == spec_crc8_byte(0u8, i as u8),
))]
const CRC8_TABLE: [u8; 256] = make_crc8_table();

#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_crc16_byte(0u16, idx),
))]
const fn crc16_table_entry(idx: u8) -> u16 {
    let mut r: u16 = (idx as u16) << 8u16;
    let mut bit: u8 = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            0 <= bit <= 8,
            r == spec_crc16_bits((idx as u16) << 8u16, bit as nat),
        decreases 8 - bit,
    ))]
    while bit < 8 {
        if (r & 0x8000u16) != 0u16 {
            r = (r << 1u16) ^ FLAC_CRC16_POLY;
        } else {
            r <<= 1u16;
        }
        bit += 1;
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        assert((0u16 ^ ((idx as u16) << 8u16)) == ((idx as u16) << 8u16)) by (bit_vector);
    }
    r
}

#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        forall|i: int| 0 <= i < 256 ==> ret[i] == spec_crc16_byte(0u16, i as u8),
))]
const fn make_crc16_table() -> [u16; 256] {
    let mut table = [0u16; 256];
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            0 <= i <= 256,
            forall|j: int| 0 <= j < i ==> table[j] == spec_crc16_byte(0u16, j as u8),
        decreases 256 - i,
    ))]
    while i < 256 {
        table[i] = crc16_table_entry(i as u8);
        i += 1;
    }
    table
}

#[cfg_attr(verus_keep_ghost, verus_spec(
    ensures
        forall|i: int| 0 <= i < 256 ==> CRC16_TABLE[i] == spec_crc16_byte(0u16, i as u8),
))]
const CRC16_TABLE: [u16; 256] = make_crc16_table();

/// Updates a running FLAC CRC-8 (`0x07`, MSB-first) over `data`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_crc8_seq_from(init, data@),
))]
pub fn flac_crc8_update(init: u8, data: &[u8]) -> u8 {
    let bound = data.len();
    let mut i: usize = 0;
    let mut crc: u8 = init;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            bound == data@.len(),
            0 <= i <= bound,
            crc == spec_crc8_seq_from(init, data@.subrange(0, i as int)),
        decreases bound - i,
    ))]
    while i < bound {
        let b = data[i];
        let idx = crc ^ b;
        let next = CRC8_TABLE[idx as usize];
        #[cfg(verus_keep_ghost)]
        proof! {
            let prefix = data@.subrange(0, (i + 1) as int);
            assert(prefix.drop_last() =~= data@.subrange(0, i as int));
            assert(prefix.last() == b);
            lemma_crc8_byte_step(crc, b);
        }
        crc = next;
        i += 1;
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        assert(data@.subrange(0, data@.len() as int) =~= data@);
    }
    crc
}

/// Computes the RFC 9639 FLAC frame header CRC-8 (`0x07`, init `0`).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_crc8_seq(data@),
))]
pub fn flac_crc8(data: &[u8]) -> u8 {
    flac_crc8_update(0u8, data)
}

/// Updates a running FLAC CRC-16 (`0x8005`, MSB-first) over `data`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_crc16_seq_from(init, data@),
))]
pub fn flac_crc16_update(init: u16, data: &[u8]) -> u16 {
    let bound = data.len();
    let mut i: usize = 0;
    let mut crc: u16 = init;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            bound == data@.len(),
            0 <= i <= bound,
            crc == spec_crc16_seq_from(init, data@.subrange(0, i as int)),
        decreases bound - i,
    ))]
    while i < bound {
        let b = data[i];
        let top = ((crc >> 8u16) & 0xFFu16) as u8;
        let idx = top ^ b;
        let entry = CRC16_TABLE[idx as usize];
        #[cfg(verus_keep_ghost)]
        proof! {
            assert((((crc >> 8u16) & 0xFFu16) as u8) == ((crc >> 8u16) as u8)) by (bit_vector);
            let prefix = data@.subrange(0, (i + 1) as int);
            assert(prefix.drop_last() =~= data@.subrange(0, i as int));
            assert(prefix.last() == b);
            lemma_crc16_byte_step(crc, b);
        }
        crc = (crc << 8u16) ^ entry;
        i += 1;
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        assert(data@.subrange(0, data@.len() as int) =~= data@);
    }
    crc
}

/// Computes the RFC 9639 FLAC frame footer CRC-16 (`0x8005`, init `0`).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_crc16_seq(data@),
))]
pub fn flac_crc16(data: &[u8]) -> u16 {
    flac_crc16_update(0u16, data)
}

/// Decodes an RFC 9639 §9.1.5 UTF-8 coded FLAC frame number (1..=6 bytes, `allow_7_bytes == false`)
/// or sample number (1..=7 bytes, `allow_7_bytes == true`) without panicking.
///
/// Returns `Ok((decoded_value, bytes_consumed))`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (bytes@.len() == 0) ==> (ret matches Err(DspUtilError::MalformedHeader)),
        ret matches Ok((val, consumed)) ==> (
            1 <= consumed <= bytes@.len()
            && consumed <= (if allow_7_bytes { 7usize } else { 6usize })
            && val < (1u64 << 36u64)
        ),
))]
pub fn decode_flac_utf8(bytes: &[u8], allow_7_bytes: bool) -> Result<(u64, usize), DspUtilError> {
    if bytes.is_empty() {
        return Err(DspUtilError::MalformedHeader);
    }
    let b0 = bytes[0];
    if (b0 & 0x80u8) == 0u8 {
        #[cfg(verus_keep_ghost)]
        proof! {
            assert((b0 as u64) < (1u64 << 36u64)) by (bit_vector);
        }
        return Ok((b0 as u64, 1usize));
    }

    let (needed, mut val): (usize, u64) = if (b0 & 0xE0u8) == 0xC0u8 {
        (2usize, (b0 & 0x1Fu8) as u64)
    } else if (b0 & 0xF0u8) == 0xE0u8 {
        (3usize, (b0 & 0x0Fu8) as u64)
    } else if (b0 & 0xF8u8) == 0xF0u8 {
        (4usize, (b0 & 0x07u8) as u64)
    } else if (b0 & 0xFCu8) == 0xF8u8 {
        (5usize, (b0 & 0x03u8) as u64)
    } else if (b0 & 0xFEu8) == 0xFCu8 {
        (6usize, (b0 & 0x01u8) as u64)
    } else if b0 == 0xFEu8 && allow_7_bytes {
        (7usize, 0u64)
    } else {
        return Err(DspUtilError::MalformedHeader);
    };

    if bytes.len() < needed {
        return Err(DspUtilError::MalformedHeader);
    }

    let bound = if needed <= bytes.len() {
        needed
    } else {
        bytes.len()
    };
    let mut i: usize = 1;
    #[cfg(verus_keep_ghost)]
    proof! {
        assert(
            (needed == 2usize ==> val < (1u64 << 5u64))
            && (needed == 3usize ==> val < (1u64 << 4u64))
            && (needed == 4usize ==> val < (1u64 << 3u64))
            && (needed == 5usize ==> val < (1u64 << 2u64))
            && (needed == 6usize ==> val < (1u64 << 1u64))
            && (needed == 7usize ==> val == 0u64)
        ) by (bit_vector)
            requires
                (needed == 2usize && val == ((b0 & 0x1Fu8) as u64))
                || (needed == 3usize && val == ((b0 & 0x0Fu8) as u64))
                || (needed == 4usize && val == ((b0 & 0x07u8) as u64))
                || (needed == 5usize && val == ((b0 & 0x03u8) as u64))
                || (needed == 6usize && val == ((b0 & 0x01u8) as u64))
                || (needed == 7usize && val == 0u64);
    }

    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            bound == needed,
            2 <= bound <= bytes@.len(),
            bound <= (if allow_7_bytes { 7usize } else { 6usize }),
            1 <= i <= bound,
            (bound == 2usize && i == 1usize ==> val < (1u64 << 5u64)),
            (bound == 2usize && i == 2usize ==> val < (1u64 << 11u64)),
            (bound == 3usize && i == 1usize ==> val < (1u64 << 4u64)),
            (bound == 3usize && i == 2usize ==> val < (1u64 << 10u64)),
            (bound == 3usize && i == 3usize ==> val < (1u64 << 16u64)),
            (bound == 4usize && i == 1usize ==> val < (1u64 << 3u64)),
            (bound == 4usize && i == 2usize ==> val < (1u64 << 9u64)),
            (bound == 4usize && i == 3usize ==> val < (1u64 << 15u64)),
            (bound == 4usize && i == 4usize ==> val < (1u64 << 21u64)),
            (bound == 5usize && i == 1usize ==> val < (1u64 << 2u64)),
            (bound == 5usize && i == 2usize ==> val < (1u64 << 8u64)),
            (bound == 5usize && i == 3usize ==> val < (1u64 << 14u64)),
            (bound == 5usize && i == 4usize ==> val < (1u64 << 20u64)),
            (bound == 5usize && i == 5usize ==> val < (1u64 << 26u64)),
            (bound == 6usize && i == 1usize ==> val < (1u64 << 1u64)),
            (bound == 6usize && i == 2usize ==> val < (1u64 << 7u64)),
            (bound == 6usize && i == 3usize ==> val < (1u64 << 13u64)),
            (bound == 6usize && i == 4usize ==> val < (1u64 << 19u64)),
            (bound == 6usize && i == 5usize ==> val < (1u64 << 25u64)),
            (bound == 6usize && i == 6usize ==> val < (1u64 << 31u64)),
            (bound == 7usize && i == 1usize ==> val == 0u64),
            (bound == 7usize && i == 2usize ==> val < (1u64 << 6u64)),
            (bound == 7usize && i == 3usize ==> val < (1u64 << 12u64)),
            (bound == 7usize && i == 4usize ==> val < (1u64 << 18u64)),
            (bound == 7usize && i == 5usize ==> val < (1u64 << 24u64)),
            (bound == 7usize && i == 6usize ==> val < (1u64 << 30u64)),
            (bound == 7usize && i == 7usize ==> val < (1u64 << 36u64)),
        decreases bound - i,
    ))]
    while i < bound {
        let c = bytes[i];
        if (c & 0xC0u8) != 0x80u8 {
            return Err(DspUtilError::MalformedHeader);
        }
        let low6 = (c & 0x3Fu8) as u64;
        let next = (val << 6u64) | low6;
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(
                (val == 0u64 ==> next < (1u64 << 6u64))
                && (val < (1u64 << 1u64) ==> next < (1u64 << 7u64))
                && (val < (1u64 << 2u64) ==> next < (1u64 << 8u64))
                && (val < (1u64 << 3u64) ==> next < (1u64 << 9u64))
                && (val < (1u64 << 4u64) ==> next < (1u64 << 10u64))
                && (val < (1u64 << 5u64) ==> next < (1u64 << 11u64))
                && (val < (1u64 << 6u64) ==> next < (1u64 << 12u64))
                && (val < (1u64 << 7u64) ==> next < (1u64 << 13u64))
                && (val < (1u64 << 8u64) ==> next < (1u64 << 14u64))
                && (val < (1u64 << 9u64) ==> next < (1u64 << 15u64))
                && (val < (1u64 << 10u64) ==> next < (1u64 << 16u64))
                && (val < (1u64 << 12u64) ==> next < (1u64 << 18u64))
                && (val < (1u64 << 13u64) ==> next < (1u64 << 19u64))
                && (val < (1u64 << 14u64) ==> next < (1u64 << 20u64))
                && (val < (1u64 << 15u64) ==> next < (1u64 << 21u64))
                && (val < (1u64 << 18u64) ==> next < (1u64 << 24u64))
                && (val < (1u64 << 19u64) ==> next < (1u64 << 25u64))
                && (val < (1u64 << 20u64) ==> next < (1u64 << 26u64))
                && (val < (1u64 << 24u64) ==> next < (1u64 << 30u64))
                && (val < (1u64 << 25u64) ==> next < (1u64 << 31u64))
                && (val < (1u64 << 30u64) ==> next < (1u64 << 36u64))
            ) by (bit_vector)
                requires
                    low6 == ((c & 0x3Fu8) as u64),
                    next == ((val << 6u64) | low6);
        }
        val = next;
        i += 1;
    }

    #[cfg(verus_keep_ghost)]
    proof! {
        assert(val < (1u64 << 36u64)) by (bit_vector)
            requires
                val < (1u64 << 11u64)
                || val < (1u64 << 16u64)
                || val < (1u64 << 21u64)
                || val < (1u64 << 26u64)
                || val < (1u64 << 31u64)
                || val < (1u64 << 36u64);
    }
    Ok((val, bound))
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        off + 2 <= bytes@.len(),
))]
fn read_u16_be(bytes: &[u8], off: usize) -> u16 {
    ((bytes[off] as u16) << 8u16) | (bytes[off + 1] as u16)
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        off + 3 <= bytes@.len(),
    ensures
        ret < (1u32 << 24u32),
))]
fn read_u24_be(bytes: &[u8], off: usize) -> u32 {
    let raw0: u8 = bytes[off];
    let raw1: u8 = bytes[off + 1];
    let raw2: u8 = bytes[off + 2];
    let b0 = raw0 as u32;
    let b1 = raw1 as u32;
    let b2 = raw2 as u32;
    let v = (b0 << 16u32) | (b1 << 8u32) | b2;
    #[cfg(verus_keep_ghost)]
    proof! {
        assert(v < (1u32 << 24u32)) by (bit_vector)
            requires
                b0 == (raw0 as u32),
                b1 == (raw1 as u32),
                b2 == (raw2 as u32),
                v == ((b0 << 16u32) | (b1 << 8u32) | b2);
    }
    v
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        off + 8 <= bytes@.len(),
))]
fn read_u64_be(bytes: &[u8], off: usize) -> u64 {
    ((bytes[off] as u64) << 56u64)
        | ((bytes[off + 1] as u64) << 48u64)
        | ((bytes[off + 2] as u64) << 40u64)
        | ((bytes[off + 3] as u64) << 32u64)
        | ((bytes[off + 4] as u64) << 24u64)
        | ((bytes[off + 5] as u64) << 16u64)
        | ((bytes[off + 6] as u64) << 8u64)
        | (bytes[off + 7] as u64)
}

/// Parses and validates a 34-byte RFC 9639 `STREAMINFO` metadata block without panicking.
///
/// Proves that any `Ok(info)` satisfies:
/// - `16 <= info.min_blocksize <= info.max_blocksize`
/// - `1 <= info.channels <= 8`
/// - `4 <= info.bits_per_sample <= 32`
/// - `0 < info.sample_rate <= 655_350`
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (bytes@.len() != 34) ==> (ret matches Err(DspUtilError::MalformedHeader)),
        ret matches Ok(info) ==> (
            16 <= info.min_blocksize <= info.max_blocksize
            && 1 <= info.channels <= 8
            && 4 <= info.bits_per_sample <= 32
            && 0 < info.sample_rate <= 655_350
        ),
))]
pub fn parse_flac_streaminfo(bytes: &[u8]) -> Result<FlacStreamInfo, DspUtilError> {
    if bytes.len() != 34 {
        return Err(DspUtilError::MalformedHeader);
    }
    let min_blocksize = read_u16_be(bytes, 0);
    let max_blocksize = read_u16_be(bytes, 2);
    if min_blocksize < 16 || max_blocksize < min_blocksize {
        return Err(DspUtilError::MalformedHeader);
    }
    let min_framesize = read_u24_be(bytes, 4);
    let max_framesize = read_u24_be(bytes, 7);
    let packed = read_u64_be(bytes, 10);

    let sample_rate = ((packed >> 44u64) & 0xF_FFFFu64) as u32;
    let channels_minus_1 = ((packed >> 41u64) & 0x7u64) as u8;
    let bps_minus_1 = ((packed >> 36u64) & 0x1Fu64) as u8;
    let total_samples = packed & 0xF_FFFF_FFFFu64;

    #[cfg(verus_keep_ghost)]
    proof! {
        assert(channels_minus_1 <= 7u8) by (bit_vector)
            requires channels_minus_1 == (((packed >> 41u64) & 0x7u64) as u8);
        assert(bps_minus_1 <= 31u8) by (bit_vector)
            requires bps_minus_1 == (((packed >> 36u64) & 0x1Fu64) as u8);
    }

    let channels = channels_minus_1 + 1u8;
    let bits_per_sample = bps_minus_1 + 1u8;

    if sample_rate == 0 || sample_rate > 655_350 {
        return Err(DspUtilError::InvalidSampleRate(sample_rate));
    }
    if bits_per_sample < 4 {
        return Err(DspUtilError::UnsupportedFormat);
    }

    let mut md5_signature = [0u8; 16];
    let mut k: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            bytes@.len() == 34,
            0 <= k <= 16,
        decreases 16 - k,
    ))]
    while k < 16 {
        md5_signature[k] = bytes[18 + k];
        k += 1;
    }

    Ok(FlacStreamInfo {
        min_blocksize,
        max_blocksize,
        min_framesize,
        max_framesize,
        sample_rate,
        channels,
        bits_per_sample,
        total_samples,
        md5_signature,
    })
}
