//! RFC 3533 non-reflected MSB-first CRC32 (`0x04c1_1db7`, init `0`, xorout `0`)
//! with Verus Q1 GF(2)[x] algebraic equivalence proofs (Theorem 1).

use crate::OGG_CRC_POLY;

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg(verus_keep_ghost)]
verus! {

/// Single-bit GF(2)[x] polynomial division step for generator `0x04c1_1db7`.
pub open spec fn spec_crc_bit(crc: u32) -> u32 {
    if (crc & 0x8000_0000u32) != 0u32 {
        (crc << 1u32) ^ 0x04c1_1db7u32
    } else {
        crc << 1u32
    }
}

/// Apply `n` single-bit GF(2)[x] CRC steps.
pub open spec fn spec_crc_bits(crc: u32, n: nat) -> u32
    decreases n,
{
    if n == 0 {
        crc
    } else {
        spec_crc_bit(spec_crc_bits(crc, (n - 1) as nat))
    }
}

/// Bit-by-bit byte update specification for MSB-first CRC32.
pub open spec fn spec_crc_byte(crc: u32, b: u8) -> u32 {
    spec_crc_bits(crc ^ ((b as u32) << 24u32), 8nat)
}

/// Right-recursive CRC32 specification over an arbitrary byte sequence starting from `init`.
pub open spec fn spec_crc_seq_from(init: u32, s: Seq<u8>) -> u32
    decreases s.len(),
{
    if s.len() == 0 {
        init
    } else {
        spec_crc_byte(spec_crc_seq_from(init, s.drop_last()), s.last())
    }
}

/// RFC 3533 Ogg CRC32 specification over an arbitrary byte sequence (init `0`, xorout `0`).
pub open spec fn spec_crc_seq(s: Seq<u8>) -> u32 {
    spec_crc_seq_from(0u32, s)
}

proof fn lemma_crc_bit_xor_linear(x: u32, y: u32)
    ensures
        spec_crc_bit(x ^ y) == (spec_crc_bit(x) ^ spec_crc_bit(y)),
{
    assert(spec_crc_bit(x ^ y) == (spec_crc_bit(x) ^ spec_crc_bit(y))) by (bit_vector);
}

proof fn lemma_crc_bits_xor_linear(x: u32, y: u32, n: nat)
    ensures
        spec_crc_bits(x ^ y, n) == (spec_crc_bits(x, n) ^ spec_crc_bits(y, n)),
    decreases n,
{
    if n > 0 {
        lemma_crc_bits_xor_linear(x, y, (n - 1) as nat);
        lemma_crc_bit_xor_linear(
            spec_crc_bits(x, (n - 1) as nat),
            spec_crc_bits(y, (n - 1) as nat),
        );
    }
}

proof fn lemma_crc_bits_low24_shift8(lo: u32)
    requires
        (lo & 0xFF00_0000u32) == 0u32,
    ensures
        spec_crc_bits(lo, 8nat) == (lo << 8u32),
{
    reveal_with_fuel(spec_crc_bits, 9);
    assert(((lo & 0xFF00_0000u32) == 0u32) ==> (
        spec_crc_bit(spec_crc_bit(spec_crc_bit(spec_crc_bit(
        spec_crc_bit(spec_crc_bit(spec_crc_bit(spec_crc_bit(lo))))))))
            == (lo << 8u32)
    )) by (bit_vector);
}

proof fn lemma_crc_byte_decompose(crc: u32, b: u8)
    ensures
        (crc ^ ((b as u32) << 24u32))
            == ((crc & 0x00FF_FFFFu32) ^ (((((crc >> 24u32) as u8) ^ b) as u32) << 24u32)),
        ((crc & 0x00FF_FFFFu32) & 0xFF00_0000u32) == 0u32,
        ((crc & 0x00FF_FFFFu32) << 8u32) == (crc << 8u32),
        (0u32 ^ (((((crc >> 24u32) as u8) ^ b) as u32) << 24u32))
            == (((((crc >> 24u32) as u8) ^ b) as u32) << 24u32),
{
    assert(
        (crc ^ ((b as u32) << 24u32))
            == ((crc & 0x00FF_FFFFu32) ^ (((((crc >> 24u32) as u8) ^ b) as u32) << 24u32))
    ) by (bit_vector);
    assert(((crc & 0x00FF_FFFFu32) & 0xFF00_0000u32) == 0u32) by (bit_vector);
    assert(((crc & 0x00FF_FFFFu32) << 8u32) == (crc << 8u32)) by (bit_vector);
    assert(
        (0u32 ^ (((((crc >> 24u32) as u8) ^ b) as u32) << 24u32))
            == (((((crc >> 24u32) as u8) ^ b) as u32) << 24u32)
    ) by (bit_vector);
}

/// Core table-step equivalence: table-driven update equals 8-bit GF(2)[x] division.
pub proof fn lemma_crc_byte_step(crc: u32, b: u8)
    ensures
        ((crc << 8u32) ^ spec_crc_byte(0u32, ((crc >> 24u32) as u8) ^ b))
            == spec_crc_byte(crc, b),
{
    let lo = crc & 0x00FF_FFFFu32;
    let idx = ((crc >> 24u32) as u8) ^ b;
    let hi = (idx as u32) << 24u32;
    lemma_crc_byte_decompose(crc, b);
    lemma_crc_bits_xor_linear(lo, hi, 8nat);
    lemma_crc_bits_low24_shift8(lo);
}

/// Streaming concatenation homomorphism for CRC32.
pub proof fn lemma_crc_seq_concat(init: u32, a: Seq<u8>, b: Seq<u8>)
    ensures
        spec_crc_seq_from(init, a + b) == spec_crc_seq_from(spec_crc_seq_from(init, a), b),
    decreases b.len(),
{
    if b.len() == 0 {
        assert(a + b =~= a);
    } else {
        assert((a + b).drop_last() =~= a + b.drop_last());
        assert((a + b).last() == b.last());
        lemma_crc_seq_concat(init, a, b.drop_last());
    }
}

} // verus!

#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_crc_byte(0u32, idx),
))]
const fn crc32_table_entry(idx: u8) -> u32 {
    let mut r: u32 = (idx as u32) << 24u32;
    let mut bit: u8 = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            0 <= bit <= 8,
            r == spec_crc_bits((idx as u32) << 24u32, bit as nat),
        decreases 8 - bit,
    ))]
    while bit < 8 {
        if (r & 0x8000_0000u32) != 0u32 {
            r = (r << 1u32) ^ OGG_CRC_POLY;
        } else {
            r <<= 1u32;
        }
        bit += 1;
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        assert((0u32 ^ ((idx as u32) << 24u32)) == ((idx as u32) << 24u32)) by (bit_vector);
    }
    r
}

#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        forall|i: int| 0 <= i < 256 ==> ret[i] == spec_crc_byte(0u32, i as u8),
))]
const fn make_crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            0 <= i <= 256,
            forall|j: int| 0 <= j < i ==> table[j] == spec_crc_byte(0u32, j as u8),
        decreases 256 - i,
    ))]
    while i < 256 {
        table[i] = crc32_table_entry(i as u8);
        i += 1;
    }
    table
}

#[cfg_attr(verus_keep_ghost, verus_spec(
    ensures
        forall|i: int| 0 <= i < 256 ==> CRC32_TABLE[i] == spec_crc_byte(0u32, i as u8),
))]
const CRC32_TABLE: [u32; 256] = make_crc32_table();

/// Update a running RFC 3533 Ogg CRC32 over `data[start..end]`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        start <= end <= data@.len(),
    ensures
        ret == spec_crc_seq_from(init, data@.subrange(start as int, end as int)),
))]
pub(crate) fn ogg_crc32_range(init: u32, data: &[u8], start: usize, end: usize) -> u32 {
    let bound = if end <= data.len() { end } else { data.len() };
    let mut i: usize = if start <= bound { start } else { bound };
    let mut crc: u32 = init;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            bound == end,
            start <= i <= bound,
            bound <= data@.len(),
            crc == spec_crc_seq_from(init, data@.subrange(start as int, i as int)),
        decreases bound - i,
    ))]
    while i < bound {
        let b = data[i];
        let top = ((crc >> 24u32) & 0xFFu32) as u8;
        let idx = top ^ b;
        let entry = CRC32_TABLE[idx as usize];
        #[cfg(verus_keep_ghost)]
        proof! {
            assert((((crc >> 24u32) & 0xFFu32) as u8) == ((crc >> 24u32) as u8)) by (bit_vector);
            let prefix = data@.subrange(start as int, (i + 1) as int);
            assert(prefix.drop_last() =~= data@.subrange(start as int, i as int));
            assert(prefix.last() == b);
            lemma_crc_byte_step(crc, b);
        }
        crc = (crc << 8u32) ^ entry;
        i += 1;
    }
    crc
}

/// Update a running RFC 3533 Ogg CRC32 with `data`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_crc_seq_from(init, data@),
))]
pub fn ogg_crc32_update(init: u32, data: &[u8]) -> u32 {
    let r = ogg_crc32_range(init, data, 0, data.len());
    #[cfg(verus_keep_ghost)]
    proof! {
        assert(data@.subrange(0, data@.len() as int) =~= data@);
    }
    r
}

/// Compute the RFC 3533 Ogg CRC32 (`0x04c1_1db7`, MSB-first, init `0`, xorout `0`).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_crc_seq(data@),
))]
pub fn ogg_crc32(data: &[u8]) -> u32 {
    ogg_crc32_update(0u32, data)
}
