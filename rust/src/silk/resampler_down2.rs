//! Port of the fixed-point 2× downsampler from the SILK reference implementation.
//!
//! This mirrors the `silk_resampler_down2` helper from `silk/resampler_down2.c`, which
//! runs a pair of first-order all-pass filters in parallel to separate even/odd input
//! samples before combining them into a decimated output stream. The filters operate in
//! Q10 precision and keep a small `[i32; 2]` state that tracks their running sums between
//! calls.

use super::resampler_rom::{SILK_RESAMPLER_DOWN2_0, SILK_RESAMPLER_DOWN2_1};

/// Q15 coefficients lifted from `silk/resampler_rom.h`.
const RESAMPLER_DOWN2_COEF0: i16 = SILK_RESAMPLER_DOWN2_0;
const RESAMPLER_DOWN2_COEF1: i16 = SILK_RESAMPLER_DOWN2_1;

/// Downsamples `input` by a factor of two using first-order all-pass sections.
///
/// The function consumes pairs of input samples, updating `state` in-place and writing
/// `input.len() / 2` decimated samples into `output`. Any trailing odd input sample is
/// ignored, matching the behaviour of the C reference implementation.
///
/// # Panics
///
/// * If `output.len()` is smaller than `input.len() / 2`.
/// * If `state` does not hold exactly two elements.
#[allow(
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_possible_truncation
)]
pub fn resampler_down2(state: &mut [i32; 2], output: &mut [i16], input: &[i16]) {
    let len2 = input.len() / 2;
    assert!(
        output.len() >= len2,
        "output buffer too small: need {} samples",
        len2
    );

    crate::verified::silk::resampler_down2_verified(
        state,
        output,
        input,
        RESAMPLER_DOWN2_COEF0,
        RESAMPLER_DOWN2_COEF1,
    );
}

#[cfg(test)]
mod tests {
    use super::resampler_down2;

    #[test]
    fn handles_zero_input() {
        let mut state = [0i32; 2];
        let input = [0i16; 8];
        let mut output = [0i16; 4];
        resampler_down2(&mut state, &mut output, &input);
        assert_eq!(output, [0, 0, 0, 0]);
        assert_eq!(state, [0, 0]);
    }

    #[test]
    fn matches_reference_sequence() {
        let mut state = [0i32; 2];
        let input = [1000, -1000, 2000, -2000];
        let mut output = [0i16; 2];
        resampler_down2(&mut state, &mut output, &input);
        assert_eq!(output, [228, 284]);
        assert_eq!(state, [2_292_180, -2_179_015]);
    }

    #[test]
    fn propagates_state_between_calls() {
        let mut state = [12_345, -54_321];
        let input = [
            25_340, -4_753, 19_673, 28_343, -2_438, -27_347, -13_032, 3_506, 1_845, -3_463, 21_367,
            24_385,
        ];
        let mut output = [0i16; 6];
        resampler_down2(&mut state, &mut output, &input);
        assert_eq!(output, [7_318, 13_784, 12_751, -20_786, 1_202, 8_517]);
        assert_eq!(state, [27_270_072, 29_567_755]);
    }

    #[test]
    fn allows_odd_length_input() {
        let mut state = [0i32; 2];
        let input = [1i16, 2, 3];
        let mut output = [0i16; 2];
        resampler_down2(&mut state, &mut output, &input);
        let produced = input.len() / 2;
        assert_eq!(&output[..produced], &[0]);
        assert_eq!(state, [1_646, 2_356]);
    }
}
