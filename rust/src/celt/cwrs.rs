#![allow(dead_code)]

//! Pulse vector combinatorics helpers from the reference CELT implementation.
//!
//! The routines in this module have minimal dependencies on the rest of the
//! encoder/decoder pipeline and can therefore be ported in isolation.  They
//! primarily operate on integer combinatorics used by the codeword
//! enumeration logic in `cwrs.c`.

use alloc::vec;

use crate::celt::entdec::EcDec;
use crate::celt::entenc::EcEnc;
use crate::celt::types::{OpusInt16, OpusInt32, OpusUint32, OpusVal32};
use crate::verified::cwrs as verified_cwrs;

#[path = "cwrs_pvq.rs"]
mod pvq_data;

use pvq_data::CELT_PVQ_U_DATA;

/// Returns a conservatively large estimate of `log2(val)` with `frac` fractional bits.
#[must_use]
pub(crate) fn log2_frac(val: OpusUint32, frac: OpusInt32) -> OpusInt32 {
    debug_assert!(val > 0);
    debug_assert!(frac >= 0);
    verified_cwrs::log2_frac_verified(val, frac)
}

/// Advances a combinatorial row following the `unext()` recurrence from `celt/cwrs.c`.
pub(crate) fn unext(ui: &mut [OpusUint32], ui0: OpusUint32) {
    debug_assert!(ui.len() >= 2);
    verified_cwrs::unext_verified(ui, ui0);
}

/// Rewinds a combinatorial row following the `uprev()` recurrence from `celt/cwrs.c`.
pub(crate) fn uprev(ui: &mut [OpusUint32], ui0: OpusUint32) {
    debug_assert!(ui.len() >= 2);
    verified_cwrs::uprev_verified(ui, ui0);
}

/// Computes the `U(n, k)` row used by the PVQ codeword enumeration logic.
#[must_use]
pub(crate) fn ncwrs_urow(n: usize, k: usize, u: &mut [OpusUint32]) -> OpusUint32 {
    debug_assert!(n >= 2);
    debug_assert!(k > 0);
    debug_assert!(u.len() >= k + 2);
    verified_cwrs::ncwrs_urow_verified(n, k, u)
}

fn icwrs(
    y: &[OpusInt32],
    n: usize,
    total_pulses: usize,
    u: &mut [OpusUint32],
) -> (OpusUint32, OpusUint32) {
    debug_assert!(n >= 2);
    debug_assert!(total_pulses > 0);
    debug_assert!(y.len() >= n);
    debug_assert!(u.len() >= total_pulses + 2);
    verified_cwrs::icwrs_verified(y, n, total_pulses, u)
}

fn cwrsi(
    n: usize,
    k: usize,
    index: OpusUint32,
    y: &mut [OpusInt32],
    u: &mut [OpusUint32],
) -> OpusVal32 {
    debug_assert!(n > 0);
    debug_assert!(y.len() >= n);
    debug_assert!(u.len() >= k + 2);

    verified_cwrs::cwrsi_verified(n, k, index, y, u);
    let mut energy: OpusVal32 = 0.0;
    for &value in y.iter().take(n) {
        let val = value as OpusVal32;
        energy += val * val;
    }
    energy
}

#[inline]
fn pvq_u(n: usize, k: usize) -> Option<OpusUint32> {
    verified_cwrs::pvq_u_verified(n, k, &CELT_PVQ_U_DATA)
}

#[inline]
fn pvq_v(n: usize, k: usize) -> Option<OpusUint32> {
    verified_cwrs::pvq_v_verified(n, k, &CELT_PVQ_U_DATA)
}

fn cwrsi_pvq(
    n: usize,
    k: usize,
    index: OpusUint32,
    y: &mut [OpusInt32],
) -> Option<OpusVal32> {
    debug_assert!(k > 0);
    debug_assert!(n > 1);
    debug_assert!(y.len() >= n);

    verified_cwrs::cwrsi_pvq_verified(n, k, index, y, &CELT_PVQ_U_DATA)?;
    let mut energy: OpusVal32 = 0.0;
    for &value in y.iter().take(n) {
        let sample = value as OpusVal32;
        energy += sample * sample;
    }
    Some(energy)
}

fn icwrs_pvq(y: &[OpusInt32], n: usize) -> Option<OpusUint32> {
    verified_cwrs::icwrs_pvq_verified(y, n, &CELT_PVQ_U_DATA)
}

pub(crate) fn encode_pulses(y: &[OpusInt32], n: usize, k: usize, enc: &mut EcEnc<'_>) {
    debug_assert!(k > 0);
    debug_assert!(n >= 2);
    debug_assert!(y.len() >= n);

    // Use the same O(N) static-table path as the normal C build. Rebuilding
    // combinatorial rows costs O(N*K) and allocates once for every PVQ band.
    if let Some(total) = pvq_v(n, k) {
        if let Some(index) = icwrs_pvq(y, n) {
            enc.enc_uint(index, total);
            return;
        }
    }
    let mut workspace = vec![0u32; k + 2];
    let (index, total) = icwrs(y, n, k, &mut workspace);
    enc.enc_uint(index, total);
}

pub(crate) fn decode_pulses(
    y: &mut [OpusInt32],
    n: usize,
    k: usize,
    dec: &mut EcDec<'_>,
) -> OpusVal32 {
    debug_assert!(k > 0);
    debug_assert!(n >= 2);
    debug_assert!(y.len() >= n);

    if let Some(total) = pvq_v(n, k) {
        let index = dec.dec_uint(total);
        if let Some(energy) = cwrsi_pvq(n, k, index, y) {
            return energy;
        }
    }

    let mut workspace = vec![0u32; k + 2];
    let total = ncwrs_urow(n, k, &mut workspace);
    let index = dec.dec_uint(total);
    cwrsi(n, k, index, y, &mut workspace)
}

#[cfg(test)]
pub(crate) fn decode_pulses_debug(
    y: &mut [OpusInt32],
    n: usize,
    k: usize,
    dec: &mut EcDec<'_>,
) -> (OpusUint32, OpusUint32, OpusVal32) {
    debug_assert!(k > 0);
    debug_assert!(n >= 2);
    debug_assert!(y.len() >= n);

    if let Some(total) = pvq_v(n, k) {
        let index = dec.dec_uint(total);
        if let Some(energy) = cwrsi_pvq(n, k, index, y) {
            return (index, total, energy);
        }
    }

    let mut workspace = vec![0u32; k + 2];
    let total = ncwrs_urow(n, k, &mut workspace);
    let index = dec.dec_uint(total);
    let energy = cwrsi(n, k, index, y, &mut workspace);
    (index, total, energy)
}

/// Computes the number of fractional bits required to represent each pulse count.
///
/// Mirrors `get_required_bits()` from `celt/cwrs.c` in the reference
/// implementation. The output slice must have capacity for `max_k + 1` entries,
/// matching the C routine which fills indices `0..=max_k`. The first element is
/// always set to zero. For `n == 1` the bit requirement is constant across all
/// pulse counts; otherwise the helper evaluates the `U(n, k)` recurrence and
/// applies [`log2_frac`] to the resulting `V(n, k)` table entries.
pub(crate) fn get_required_bits(bits: &mut [OpusInt16], n: usize, max_k: usize, frac: OpusInt32) {
    debug_assert!(max_k > 0);
    debug_assert!(bits.len() > max_k);
    debug_assert!(frac >= 0);

    bits[0] = 0;
    if n == 1 {
        let value = 1i32 << frac;
        debug_assert!(value <= i32::from(OpusInt16::MAX));
        for slot in bits.iter_mut().take(max_k + 1).skip(1) {
            *slot = value as OpusInt16;
        }
        return;
    }

    let mut u = vec![0u32; max_k + 2];
    let _ = ncwrs_urow(n, max_k, &mut u);

    for (k, slot) in bits.iter_mut().enumerate().take(max_k + 1).skip(1) {
        let total = u[k]
            .checked_add(u[k + 1])
            .expect("V(n, k) exceeded 32 bits");
        let required = log2_frac(total, frac);
        debug_assert!(required >= 0);
        debug_assert!(required <= OpusInt32::from(OpusInt16::MAX));
        *slot = required as OpusInt16;
    }
}

#[cfg(test)]
mod tests {
    use super::{
        cwrsi, cwrsi_pvq, decode_pulses, encode_pulses, get_required_bits, log2_frac, ncwrs_urow,
        pvq_u, pvq_v, unext, uprev,
    };
    use crate::celt::entdec::EcDec;
    use crate::celt::entenc::EcEnc;
    use crate::celt::types::{OpusInt16, OpusInt32, OpusUint32, OpusVal32};
    use alloc::vec;
    use alloc::vec::Vec;

    fn reference_log2_frac(val: u32, frac: i32) -> i32 {
        let scale = 1 << frac;
        (f64::from(val).log2() * f64::from(scale)).ceil() as i32
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "float reference comparisons rely on libm operations unsupported by Miri"
    )]
    fn matches_reference_estimate_for_small_values() {
        for val in 1..=256u32 {
            for frac in 0..=6 {
                let exact = reference_log2_frac(val, frac);
                let estimate = log2_frac(val, frac);
                assert!(
                    estimate >= exact,
                    "estimate {} < exact {} for val={}, frac={}",
                    estimate,
                    exact,
                    val,
                    frac
                );
                assert!(
                    estimate - exact <= 1,
                    "estimate {} too far from exact {} for val={}, frac={}",
                    estimate,
                    exact,
                    val,
                    frac
                );
            }
        }
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "float reference comparisons rely on libm operations unsupported by Miri"
    )]
    fn matches_reference_estimate_for_large_values() {
        let samples = [
            0x0001_FFEE,
            0x00FF_FFFF,
            0x0F00_0001,
            0x8000_0000,
            0xFFFF_FFFE,
        ];
        for &val in &samples {
            for frac in 0..=6 {
                let exact = reference_log2_frac(val, frac);
                let estimate = log2_frac(val, frac);
                assert!(estimate >= exact);
                assert!(estimate - exact <= 2);
            }
        }
    }

    fn reference_u_table(n_max: usize, k_max: usize) -> Vec<Vec<u128>> {
        let mut table = vec![vec![0u128; k_max + 2]; n_max + 1];
        table[0][0] = 1;

        if n_max >= 1 {
            for k in 1..=k_max + 1 {
                table[1][k] = 1;
            }
        }

        for n in 2..=n_max {
            for k in 1..=k_max + 1 {
                table[n][k] = table[n - 1][k] + table[n][k - 1] + table[n - 1][k - 1];
            }
        }

        table
    }

    #[test]
    fn ncwrs_urow_matches_reference_values() {
        let n_max = 5;
        let k_max = 5;
        let reference = reference_u_table(n_max, k_max);

        for (n, _) in reference.iter().enumerate().take(n_max + 1).skip(2) {
            for k in 1..=k_max {
                let mut u = vec![0u32; k + 2];
                let v = ncwrs_urow(n, k, &mut u);
                for (idx, _) in u.iter().enumerate().take(k + 1 + 1) {
                    assert_eq!(
                        u128::from(u[idx]),
                        reference[n][idx],
                        "U({n}, {idx}) mismatch"
                    );
                }
                let expected_v = reference[n][k] + reference[n][k + 1];
                assert_eq!(u128::from(v), expected_v, "V({n}, {k}) mismatch");
            }
        }
    }

    #[test]
    fn unext_and_uprev_are_inverses_for_small_rows() {
        let n = 4usize;
        let k = 3usize;
        let mut row = vec![0u32; k + 2];
        let mut expected = row.clone();
        // Fill `row` with the values produced by `ncwrs_urow` and keep the
        // initial configuration in `expected` for later comparison.
        let _ = ncwrs_urow(n, k, &mut row);
        expected.copy_from_slice(&row);

        let slice_len = k + 1;
        let (head, tail) = expected.split_at_mut(1);
        let mut working: Vec<OpusUint32> = tail[..slice_len].to_vec();
        unext(&mut working, 1);
        uprev(&mut working, 1);
        head[0] = 0;
        expected[1..1 + slice_len].copy_from_slice(&working);

        assert_eq!(row, expected);
    }

    fn enumerate_pulses(n: usize, k: usize) -> Vec<Vec<OpusInt32>> {
        let mut current = vec![0; n];
        let mut out = Vec::new();

        fn search(
            idx: usize,
            n: usize,
            k: usize,
            current: &mut [OpusInt32],
            out: &mut Vec<Vec<OpusInt32>>,
        ) {
            if idx == n {
                let total: usize = current.iter().map(|&v| v.unsigned_abs() as usize).sum();
                if total == k {
                    out.push(current.to_vec());
                }
                return;
            }

            let limit = k as OpusInt32;
            for value in -limit..=limit {
                current[idx] = value;
                search(idx + 1, n, k, current, out);
            }
        }

        search(0, n, k, &mut current, &mut out);
        out
    }

    #[test]
    fn encode_and_decode_round_trip_small_vectors() {
        let configs = &[(2usize, 1usize), (2, 2), (3, 2)];

        for &(n, k) in configs {
            for pulses in enumerate_pulses(n, k) {
                if pulses.iter().all(|&v| v == 0) {
                    continue;
                }

                let mut buffer = vec![0u8; 128];
                let mut encoder = EcEnc::new(buffer.as_mut_slice());
                encode_pulses(&pulses, n, k, &mut encoder);
                encoder.enc_done();

                let mut decode_buf = buffer.clone();
                let mut decoder = EcDec::new(decode_buf.as_mut_slice());
                let mut decoded = vec![0; n];
                let energy = decode_pulses(&mut decoded, n, k, &mut decoder);

                assert_eq!(decoded, pulses);

                let expected: OpusVal32 = pulses
                    .iter()
                    .map(|&v| {
                        let val = v as OpusVal32;
                        val * val
                    })
                    .sum();
                assert!((energy - expected).abs() < 1e-6);
            }
        }
    }

    /// Port of `test_unit_cwrs32.c` from opus-c.
    ///
    /// Tests the CWRS (Combinations With Replacement Sum) encode/decode
    /// roundtrip by iterating through all combinations for various (n, k)
    /// configurations. For each combination index, verifies that:
    /// 1. cwrsi produces a pulse vector with sum equal to k
    /// 2. icwrs converts the pulse vector back to the original index
    /// 3. The total combination count matches the expected value
    #[test]
    #[cfg_attr(miri, ignore = "comprehensive CWRS roundtrip is too slow under Miri")]
    fn cwrs_roundtrip_comprehensive() {
        use super::{icwrs, ncwrs_urow};

        // Test dimensions matching the C test's pn[] table (non-CUSTOM_MODES variant)
        // Reduced set for reasonable test time
        const PN: &[usize] = &[2, 3, 4, 6, 8, 9, 11, 12, 16, 18, 22, 24, 32, 36, 44, 48];

        // Maximum k values for each n (from C test's pkmax[])
        const PKMAX: &[usize] = &[128, 128, 128, 88, 36, 26, 18, 16, 12, 11, 9, 9, 7, 7, 6, 6];

        for (t, &n) in PN.iter().enumerate() {
            // Test up to the maximum k value for this n
            let max_k = PKMAX[t].min(32); // Cap at 32 for reasonable test time

            for k in 1..=max_k {
                // Compute the total number of combinations V(n, k)
                let mut u_ref = vec![0u32; k + 2];
                let nc = ncwrs_urow(n, k, &mut u_ref);

                // Only test a subset of combinations for large nc to keep test time reasonable
                let inc = (nc / 20_000).max(1);

                let mut i = 0u32;
                while i < nc {
                    // Decode: convert index to pulse vector
                    let mut u = vec![0u32; k + 2];
                    let _ = ncwrs_urow(n, k, &mut u);
                    let mut y = vec![0i32; n];
                    cwrsi(n, k, i, &mut y, &mut u);

                    // Verify pulse sum equals k
                    let sy: usize = y.iter().map(|&v| v.unsigned_abs() as usize).sum();
                    assert_eq!(
                        sy, k,
                        "N={} pulse count mismatch in cwrsi ({} != {})",
                        n, sy, k
                    );

                    // Encode: convert pulse vector back to index
                    let mut u2 = vec![0u32; k + 2];
                    let (ii, v) = icwrs(&y, n, k, &mut u2);

                    // Verify index roundtrip
                    assert_eq!(
                        ii, i,
                        "Combination-index mismatch ({} != {}) for N={}, K={}",
                        ii, i, n, k
                    );

                    // Verify combination count
                    assert_eq!(
                        v, nc,
                        "Combination count mismatch ({} != {}) for N={}, K={}",
                        v, nc, n, k
                    );

                    i += inc;
                }
            }
        }
    }

    fn reference_required_bits(n: usize, max_k: usize, frac: OpusInt32) -> Vec<OpusInt16> {
        let mut bits = vec![0i16; max_k + 1];
        if n == 1 {
            let value = 1i32 << frac;
            for slot in bits.iter_mut().skip(1) {
                *slot = value as i16;
            }
            return bits;
        }

        let table = reference_u_table(n, max_k);
        for (k, slot) in bits.iter_mut().enumerate().take(max_k + 1).skip(1) {
            let total = table[n][k] + table[n][k + 1];
            let required = reference_log2_frac(total as u32, frac);
            *slot = required as i16;
        }

        bits
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "float reference comparisons rely on libm operations unsupported by Miri"
    )]
    fn get_required_bits_matches_reference() {
        let max_n = 5;
        let max_k = 5;

        for n in 1..=max_n {
            for frac in 0..=6 {
                let mut bits = vec![0i16; max_k + 1];
                get_required_bits(&mut bits, n, max_k, frac);
                let expected = reference_required_bits(n, max_k, frac);
                assert_eq!(bits, expected, "Mismatch for n={n}, frac={frac}");
            }
        }
    }

    #[test]
    fn static_pvq_table_matches_reference_rows() {
        let reference = reference_u_table(14, 208);

        for n in 0..=14usize {
            for k in 0..=208usize {
                let expected = if n == 0 && k == 0 {
                    Some(1u32)
                } else if n == 0 || k == 0 {
                    Some(0u32)
                } else {
                    Some(reference[n][k] as u32)
                };

                match pvq_u(n, k) {
                    Some(actual) => assert_eq!(Some(actual), expected, "U({n}, {k}) mismatch"),
                    None => {}
                }
            }
        }

        for n in 2..=14usize {
            for k in 1..=208usize {
                if let Some(total) = pvq_v(n, k) {
                    let expected = (reference[n][k] + reference[n][k + 1]) as u32;
                    assert_eq!(total, expected, "V({n}, {k}) mismatch");
                }
            }
        }
    }

    #[test]
    fn static_cwrsi_matches_generic_decode() {
        const PN: &[usize] = &[2, 3, 4, 6, 8, 9, 11, 12];

        for &n in PN {
            for k in 1..=32usize {
                let Some(total) = pvq_v(n, k) else {
                    continue;
                };

                let mut indices = vec![0u32];
                if total > 1 {
                    indices.push(total / 2);
                    indices.push(total - 1);
                }
                indices.sort_unstable();
                indices.dedup();

                for index in indices {
                    let mut generic_u = vec![0u32; k + 2];
                    let _ = ncwrs_urow(n, k, &mut generic_u);
                    let mut generic = vec![0i32; n];
                    let generic_energy = cwrsi(n, k, index, &mut generic, &mut generic_u);

                    let mut cached = vec![0i32; n];
                    let cached_energy = cwrsi_pvq(n, k, index, &mut cached)
                        .expect("supported PVQ case should decode from static table");

                    assert_eq!(
                        cached, generic,
                        "pulse vector mismatch for N={n}, K={k}, index={index}"
                    );
                    assert!((cached_energy - generic_energy).abs() < 1e-6);
                }
            }
        }
    }
}
