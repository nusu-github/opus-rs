//! Port of the SILK NLSF stabiliser from `silk/NLSF_stabilize.c`.
//!
//! The routine enforces the minimum delta constraints on an in-place
//! normalised line spectral frequency (NLSF) vector, ensuring that it stays
//! ordered, respects the guard bands, and remains within the representable
//! Q15 domain. The algorithm mirrors the reference implementation's
//! iterative adjustment strategy and fall-back insertion sort.

use crate::verified::silk as verified_silk;

/// Stabilises an NLSF vector in-place.
///
/// * `nlsf_q15` - Mutable slice containing the NLSF values in Q15 format.
/// * `n_delta_min_q15` - Slice of length `nlsf_q15.len() + 1` that describes the
///   minimum deltas to the boundaries and neighbouring coefficients.
pub fn nlsf_stabilize(nlsf_q15: &mut [i16], n_delta_min_q15: &[i16]) {
    if nlsf_q15.is_empty() {
        return;
    }
    debug_assert_eq!(n_delta_min_q15.len(), nlsf_q15.len() + 1);
    debug_assert!(*n_delta_min_q15.last().unwrap() >= 1);
    verified_silk::nlsf_stabilize_verified(nlsf_q15, n_delta_min_q15);
}

#[cfg(test)]
mod tests {
    use super::nlsf_stabilize;

    #[test]
    fn enforces_minimum_deltas() {
        let mut nlsf = [200, 205, 210, 215];
        let deltas = [10, 20, 20, 20, 10];

        nlsf_stabilize(&mut nlsf, &deltas);

        for (pair, &delta) in nlsf.windows(2).zip(deltas.iter().skip(1)) {
            let diff = i32::from(pair[1]) - i32::from(pair[0]);
            assert!(diff >= i32::from(delta));
        }
        assert!(i32::from(nlsf[0]) >= i32::from(deltas[0]));
        let upper_guard = (1 << 15) - i32::from(deltas[deltas.len() - 1]);
        assert!(i32::from(nlsf[nlsf.len() - 1]) <= upper_guard);
    }

    #[test]
    fn fallback_sort_produces_sorted_output() {
        let mut nlsf = [30000, -2000, 15000, 16000, 17000];
        let deltas = [5, 50, 50, 50, 50, 5];

        nlsf_stabilize(&mut nlsf, &deltas);

        for (pair, &delta) in nlsf.windows(2).zip(deltas.iter().skip(1)) {
            let diff = i32::from(pair[1]) - i32::from(pair[0]);
            assert!(diff >= i32::from(delta));
        }
        assert!(i32::from(nlsf[0]) >= i32::from(deltas[0]));
        let upper_guard = (1 << 15) - i32::from(deltas[deltas.len() - 1]);
        assert!(i32::from(nlsf[nlsf.len() - 1]) <= upper_guard);
    }
}
