//! Port of the `silk_LPC_inverse_pred_gain` helper from the SILK reference
//! implementation.
//!
//! The routines in this module verify the stability of an LPC predictor and
//! compute the inverse prediction gain using fixed-point arithmetic. They mirror
//! the logic found in `silk/LPC_inv_pred_gain.c` and are used by both encoder
//! and decoder paths when validating LPC coefficient sets.

use crate::verified::silk as verified_silk;

#[cfg(test)]
const QA: i32 = 24;

/// Maximum LPC order handled by the fixed-point helpers.
pub const SILK_MAX_ORDER_LPC: usize = 24;

/// Computes the inverse prediction gain of LPC coefficients in Q12 precision.
///
/// The function returns the gain in Q30 format. A return value of zero indicates
/// that the coefficient set is unstable or violates the power-gain constraint
/// from the reference implementation.
#[allow(clippy::cast_possible_wrap, clippy::cast_possible_truncation)]
pub fn lpc_inverse_pred_gain(a_q12: &[i16]) -> i32 {
    let order = a_q12.len();
    assert!(
        order <= SILK_MAX_ORDER_LPC,
        "order {} exceeds {}",
        order,
        SILK_MAX_ORDER_LPC
    );
    verified_silk::lpc_inverse_pred_gain_verified(a_q12)
}

pub(crate) fn inverse32_varq(b32: i32, qres: i32) -> i32 {
    debug_assert!(b32 != 0);
    debug_assert!(qres > 0);
    verified_silk::inverse32_varq_verified(b32, qres)
}

#[cfg(test)]
fn smmul(a: i32, b: i32) -> i32 {
    ((i64::from(a) * i64::from(b)) >> 32) as i32
}

#[cfg(test)]
fn smulwb(a: i32, b: i32) -> i32 {
    ((i64::from(a) * i64::from(b)) >> 16) as i32
}

#[cfg(test)]
fn sub_sat32(a: i32, b: i32) -> i32 {
    let diff = i64::from(a) - i64::from(b);
    if diff > i64::from(i32::MAX) {
        i32::MAX
    } else if diff < i64::from(i32::MIN) {
        i32::MIN
    } else {
        diff as i32
    }
}

#[cfg(test)]
fn mul32_frac_q(a: i32, b: i32, q: i32) -> i32 {
    debug_assert!(q > 0);
    rshift_round64(i64::from(a) * i64::from(b), q) as i32
}

#[cfg(test)]
fn rshift_round64(value: i64, shift: i32) -> i64 {
    debug_assert!(shift > 0);
    if shift == 1 {
        (value >> 1) + (value & 1)
    } else {
        ((value >> (shift - 1)) + 1) >> 1
    }
}

#[cfg(test)]
mod tests {
    use super::{
        QA, SILK_MAX_ORDER_LPC, inverse32_varq, lpc_inverse_pred_gain, mul32_frac_q, smmul, smulwb,
        sub_sat32,
    };

    #[test]
    fn computes_gain_for_simple_predictor() {
        let coeffs = [2048i16];
        assert_eq!(lpc_inverse_pred_gain(&coeffs), 805_306_368);
    }

    #[test]
    fn computes_gain_for_four_tap_predictor() {
        let coeffs = [1024, -512, 256, -128];
        assert_eq!(lpc_inverse_pred_gain(&coeffs), 1_006_430_076);
    }

    #[test]
    fn detects_unstable_dc_response() {
        let coeffs = [4096i16];
        assert_eq!(lpc_inverse_pred_gain(&coeffs), 0);
    }

    #[test]
    fn zero_tap_predictor_returns_unity_gain() {
        let coeffs: [i16; 0] = [];
        assert_eq!(lpc_inverse_pred_gain(&coeffs), 1 << 30);
    }

    #[test]
    fn matches_reference_for_asymmetric_predictor() {
        let coeffs = [3000, -2000, 1000, -500];
        assert_eq!(lpc_inverse_pred_gain(&coeffs), 691_862_120);
    }

    #[test]
    fn handles_max_order_predictor() {
        let coeffs = [0i16; SILK_MAX_ORDER_LPC];
        assert_eq!(lpc_inverse_pred_gain(&coeffs), 1 << 30);
    }

    #[test]
    fn helper_macros_match_reference_behaviour() {
        assert_eq!(smmul(1 << 30, 1 << 30), 1 << 28);
        assert_eq!(sub_sat32(i32::MAX, -1), i32::MAX);
        assert_eq!(mul32_frac_q(1 << QA, 1 << (31 - QA), 31), 1);
        assert_eq!(inverse32_varq(1 << 30, 31), 1);
    }

    #[test]
    fn smulwb_uses_full_word_of_b() {
        let a = 1 << 20;

        let positive_high_bits = 0x1234_8000;
        let expected_positive = ((i64::from(a) * i64::from(positive_high_bits)) >> 16) as i32;
        assert_eq!(smulwb(a, positive_high_bits), expected_positive);

        let negative_high_bits = 0x8765_8000u32 as i32;
        let expected_negative = ((i64::from(a) * i64::from(negative_high_bits)) >> 16) as i32;
        assert_eq!(smulwb(a, negative_high_bits), expected_negative);

        let top_bit_set = i32::MIN >> 1; // 0xC000_0000
        let expected_top_bit = ((i64::from(a) * i64::from(top_bit_set)) >> 16) as i32;
        assert_eq!(smulwb(a, top_bit_set), expected_top_bit);
    }
}
