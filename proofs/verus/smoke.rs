#![deny(unsafe_code)]

use vstd::prelude::*;

verus! {

pub open spec fn spec_prefix_sum(s: Seq<i16>, n: int) -> int
    decreases n,
{
    if n <= 0 {
        0
    } else {
        spec_prefix_sum(s, n - 1) + s[n - 1] as int
    }
}

/// Opus-style bounded frame accumulator: proves slice bounds safety,
/// signed-integer overflow freedom, and exact equivalence to `spec_prefix_sum`.
pub fn bounded_i16_sum(samples: &[i16]) -> (acc: i64)
    requires
        samples@.len() <= 960,
    ensures
        acc as int == spec_prefix_sum(samples@, samples@.len() as int),
        -32768 * (samples@.len() as int) <= acc as int <= 32767 * (samples@.len() as int),
{
    let mut acc: i64 = 0;
    let mut i: usize = 0;
    while i < samples.len()
        invariant
            0 <= i <= samples@.len(),
            samples@.len() <= 960,
            acc as int == spec_prefix_sum(samples@, i as int),
            -32768 * (i as int) <= acc as int <= 32767 * (i as int),
        decreases samples@.len() - i,
    {
        let x: i64 = samples[i] as i64;
        acc = acc + x;
        i = i + 1;
    }
    acc
}

/// RFC 6716 Section 3.1 Opus TOC header bit-field bounds via Z3 bit-vector solver.
pub fn parse_toc_fields(toc: u8) -> (fields: (u8, u8, u8))
    ensures
        fields.0 < 32,
        fields.1 == 1 || fields.1 == 2,
        fields.2 < 4,
{
    let config: u8 = toc >> 3u8;
    let channels: u8 = if (toc & 0x04u8) != 0u8 { 2u8 } else { 1u8 };
    let code: u8 = toc & 0x03u8;
    proof {
        assert((toc >> 3u8) < 32u8) by (bit_vector);
        assert((toc & 0x03u8) < 4u8) by (bit_vector);
    }
    (config, channels, code)
}

} // verus!

fn main() {
    let frame: [i16; 4] = [100, -200, 300, -50];
    let sum = bounded_i16_sum(&frame);
    assert_eq!(sum, 150);

    let (config, channels, code) = parse_toc_fields(0b1111_1111);
    assert_eq!((config, channels, code), (31, 2, 3));

    println!("verus smoke ok: sum={}, toc=({}, {}, {})", sum, config, channels, code);
}
