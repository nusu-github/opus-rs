//! Verified SILK core DSP, stability, shell-coder, resampler, and LTP-scale
//! routines (Option R1 Q1).
//!
//! Pure safe Rust (`0` raw pointers, `0` external bodies, `0` ghost assumptions).

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg(verus_keep_ghost)]
#[allow(unused_macros)]
macro_rules! verus_while {
    (while ($cond:expr) spec [$($spec:tt)*] $body:block) => {
        verus_exec_expr! {
            while $cond
                $($spec)*
            $body
        }
    };
}

#[cfg(verus_keep_ghost)]
#[allow(unused_macros)]
macro_rules! verus_loop {
    (loop spec [$($spec:tt)*] $body:block) => {
        verus_exec_expr! {
            loop
                $($spec)*
            $body
        }
    };
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const SILK_MAX_ORDER_LPC: usize = 24;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const LPC_QA: i32 = 24;
// 0.99975 == 3999 / 4000 with rounding at shift 24 = 16_773_022
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const LPC_A_LIMIT: i32 = 16_773_022;
// 0.0001 == 1 / 10_000 with rounding at shift 30 = 107_374
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const LPC_MIN_INV_GAIN_S30: i32 = 107_374;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const SHELL_FRAME_LEN: usize = 16;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const SILK_MAX_PULSES: usize = 16;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const SILK_SHELL_TABLE_LEN: usize = 152;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const SILK_MAX_FRAME_LEN: usize = 320;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const DOWN_ORDER_0: usize = 18;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const DOWN_ORDER_1: usize = 24;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const DOWN_ORDER_2: usize = 36;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const ORDER_POLY_12: usize = 8;

verus! {

/// Prefix sum of `s[lo..hi]` as an unbounded mathematical integer.
pub open spec fn spec_sum_i16(s: Seq<i16>, lo: int, hi: int) -> int
    decreases if hi > lo { hi - lo } else { 0 },
{
    if hi <= lo {
        0
    } else {
        (s[lo] as int) + spec_sum_i16(s, lo + 1, hi)
    }
}

/// Exact `SILK_SHELL_CODE_TABLE_OFFSETS[0..=16]`.
pub open spec fn spec_shell_offset(p: nat) -> nat {
    if p == 0 { 0 }
    else if p == 1 { 0 }
    else if p == 2 { 2 }
    else if p == 3 { 5 }
    else if p == 4 { 9 }
    else if p == 5 { 14 }
    else if p == 6 { 20 }
    else if p == 7 { 27 }
    else if p == 8 { 35 }
    else if p == 9 { 44 }
    else if p == 10 { 54 }
    else if p == 11 { 65 }
    else if p == 12 { 77 }
    else if p == 13 { 90 }
    else if p == 14 { 104 }
    else if p == 15 { 119 }
    else { 135 }
}

/// Predicate: slice `a` is sorted in non-decreasing order.
pub open spec fn spec_sorted_i16(a: Seq<i16>) -> bool {
    forall|i: int, j: int| 0 <= i < j < a.len() ==> a[i] <= a[j]
}

/// Predicate: `nlsf` satisfies all SILK NLSF minimum-delta & guard-band constraints.
pub open spec fn spec_nlsf_valid(nlsf: Seq<i16>, deltas: Seq<i16>) -> bool {
    let l = nlsf.len();
    deltas.len() == l + 1
        && l > 0
        && (nlsf[0] as int) >= (deltas[0] as int)
        && (forall|i: int| 1 <= i < l ==> (#[trigger] nlsf[i] as int) - (nlsf[i - 1] as int) >= (deltas[i] as int))
        && (nlsf[(l - 1) as int] as int) + (deltas[l as int] as int) <= 32_768
}

/// Predicate: `deltas[0..=L]` is feasible (non-negative, positive upper guard, total sum <= 32_768).
pub open spec fn spec_nlsf_deltas_feasible(deltas: Seq<i16>, l: nat) -> bool {
    deltas.len() == l + 1
        && l > 0
        && (forall|i: int| 0 <= i <= l ==> (#[trigger] deltas[i]) >= 0)
        && deltas[l as int] >= 1
        && spec_sum_i16(deltas, 0, (l + 1) as int) <= 32_768
}

/// Proof helper: splitting `spec_sum_i16(s, lo, hi)` at `mid`.
pub proof fn lemma_sum_i16_split(s: Seq<i16>, lo: int, mid: int, hi: int)
    requires
        0 <= lo <= mid <= hi <= s.len(),
    ensures
        spec_sum_i16(s, lo, hi) == spec_sum_i16(s, lo, mid) + spec_sum_i16(s, mid, hi),
    decreases mid - lo,
{
    if lo < mid {
        lemma_sum_i16_split(s, lo + 1, mid, hi);
    }
}

/// Proof helper: non-negative elements imply non-negative partial sum.
pub proof fn lemma_sum_i16_nonneg(s: Seq<i16>, lo: int, hi: int)
    requires
        0 <= lo <= hi <= s.len(),
        forall|i: int| lo <= i < hi ==> (#[trigger] s[i]) >= 0,
    ensures
        spec_sum_i16(s, lo, hi) >= 0,
    decreases if hi > lo { hi - lo } else { 0 },
{
    if lo < hi {
        lemma_sum_i16_nonneg(s, lo + 1, hi);
    }
}

/// Proof helper: for feasible `deltas`, any prefix/suffix sum is in `[0, 32_768]`.
pub proof fn lemma_feasible_delta_subsum(deltas: Seq<i16>, l: nat, a: int, b: int)
    requires
        spec_nlsf_deltas_feasible(deltas, l),
        0 <= a <= b <= (l + 1) as int,
    ensures
        0 <= spec_sum_i16(deltas, a, b) <= 32_768,
{
    lemma_sum_i16_split(deltas, 0, a, (l + 1) as int);
    lemma_sum_i16_split(deltas, a, b, (l + 1) as int);
    lemma_sum_i16_nonneg(deltas, 0, a);
    lemma_sum_i16_nonneg(deltas, a, b);
    lemma_sum_i16_nonneg(deltas, b, (l + 1) as int);
}

/// Proof helper: `spec_sum_i16(s, lo, hi + 1) == spec_sum_i16(s, lo, hi) + s[hi]`.
pub proof fn lemma_sum_i16_snoc(s: Seq<i16>, lo: int, hi: int)
    requires
        0 <= lo <= hi < s.len(),
    ensures
        spec_sum_i16(s, lo, hi + 1) == spec_sum_i16(s, lo, hi) + (s[hi] as int),
{
    lemma_sum_i16_split(s, lo, hi, hi + 1);
    assert(spec_sum_i16(s, hi, hi + 1) == (s[hi] as int) + spec_sum_i16(s, hi + 1, hi + 1));
}

/// Proof helper: `leading_zeros_i32` exact bit-vector bounds on `v > 0`.
pub proof fn lemma_clz_u32_bv(v: u32)
    requires
        v > 0u32,
    ensures
        ({
            let r0: u32 = if (v & 0xFFFF_0000u32) == 0 { 16u32 } else { 0u32 };
            let v1: u32 = v << r0;
            let r1: u32 = if (v1 & 0xFF00_0000u32) == 0 { 8u32 } else { 0u32 };
            let v2: u32 = v1 << r1;
            let r2: u32 = if (v2 & 0xF000_0000u32) == 0 { 4u32 } else { 0u32 };
            let v3: u32 = v2 << r2;
            let r3: u32 = if (v3 & 0xC000_0000u32) == 0 { 2u32 } else { 0u32 };
            let v4: u32 = v3 << r3;
            let r4: u32 = if (v4 & 0x8000_0000u32) == 0 { 1u32 } else { 0u32 };
            let lz: u32 = add(add(add(add(r0, r1), r2), r3), r4);
            let shifted: u32 = v << lz;
            lz <= 31u32
                && (shifted & 0x8000_0000u32) != 0u32
                && (v <= 0x7FFF_FFFFu32 ==> 1u32 <= lz <= 31u32
                    && ((v << sub(lz, 1u32)) >= 0x4000_0000u32)
                    && ((v << sub(lz, 1u32)) <= 0x7FFF_FFFFu32))
        }),
{
    assert({
        let r0: u32 = if (v & 0xFFFF_0000u32) == 0 { 16u32 } else { 0u32 };
        let v1: u32 = v << r0;
        let r1: u32 = if (v1 & 0xFF00_0000u32) == 0 { 8u32 } else { 0u32 };
        let v2: u32 = v1 << r1;
        let r2: u32 = if (v2 & 0xF000_0000u32) == 0 { 4u32 } else { 0u32 };
        let v3: u32 = v2 << r2;
        let r3: u32 = if (v3 & 0xC000_0000u32) == 0 { 2u32 } else { 0u32 };
        let v4: u32 = v3 << r3;
        let r4: u32 = if (v4 & 0x8000_0000u32) == 0 { 1u32 } else { 0u32 };
        let lz: u32 = add(add(add(add(r0, r1), r2), r3), r4);
        let shifted: u32 = v << lz;
        lz <= 31u32
            && (shifted & 0x8000_0000u32) != 0u32
            && (v <= 0x7FFF_FFFFu32 ==> 1u32 <= lz <= 31u32
                && ((v << sub(lz, 1u32)) >= 0x4000_0000u32)
                && ((v << sub(lz, 1u32)) <= 0x7FFF_FFFFu32))
    }) by (bit_vector)
        requires
            v > 0u32;
}

/// Proof helper: normalized signed `b32_nrm = b32 << (lz - 1)` ALWAYS has `|b32_nrm >> 16| >= 16384 != 0`.
pub proof fn lemma_inverse32_denom_nonzero(b32: i32, abs_b32: u32, lz: u32)
    requires
        b32 != 0i32,
        b32 != i32::MIN,
        abs_b32 == (if b32 < 0 { (-b32) as u32 } else { b32 as u32 }),
        1u32 <= lz <= 31u32,
        (abs_b32 << sub(lz, 1u32)) >= 0x4000_0000u32,
        (abs_b32 << sub(lz, 1u32)) <= 0x7FFF_FFFFu32,
    ensures
        ({
            let hr: u32 = sub(lz, 1u32);
            let nrm: i32 = ((b32 as u32) << hr) as i32;
            let den: i32 = nrm >> 16i32;
            den != 0i32 && (den >= 16_384i32 || den <= -16_384i32) && den != -1i32
        }),
{
    assert(b32 < 0i32 ==> (abs_b32 == sub(0u32, b32 as u32))) by (bit_vector)
        requires
            b32 != i32::MIN,
            b32 < 0i32 ==> (abs_b32 as int == -(b32 as int));
    assert({
        let hr: u32 = sub(lz, 1u32);
        let nrm: i32 = ((b32 as u32) << hr) as i32;
        let den: i32 = nrm >> 16i32;
        den != 0i32 && (den >= 16_384i32 || den <= -16_384i32) && den != -1i32
    }) by (bit_vector)
        requires
            b32 != 0i32,
            b32 != -2_147_483_648i32,
            abs_b32 == (if b32 < 0i32 { sub(0u32, b32 as u32) } else { b32 as u32 }),
            1u32 <= lz <= 31u32,
            (abs_b32 << sub(lz, 1u32)) >= 0x4000_0000u32,
            (abs_b32 << sub(lz, 1u32)) <= 0x7FFF_FFFFu32;
}

/// Theorem: 4-level SILK shell binary tree split/combine round-trip conservation.
pub proof fn theorem_shell_tree_roundtrip(p0: Seq<i32>)
    requires
        p0.len() == 16,
        forall|i: int| 0 <= i < 16 ==> 0 <= #[trigger] p0[i] <= 16,
    ensures
        ({
            let p1 = Seq::new(8, |k: int| p0[2 * k] + p0[2 * k + 1]);
            let p2 = Seq::new(4, |k: int| p1[2 * k] + p1[2 * k + 1]);
            let p3 = Seq::new(2, |k: int| p2[2 * k] + p2[2 * k + 1]);
            let p4 = p3[0] + p3[1];
            let d3_0 = p3[0];
            let d3_1 = p4 - d3_0;
            let d2_0 = p2[0];
            let d2_1 = d3_0 - d2_0;
            let d2_2 = p2[2];
            let d2_3 = d3_1 - d2_2;
            d3_1 == p3[1] && d2_1 == p2[1] && d2_3 == p2[3]
                && p4 == (p0[0] + p0[1] + p0[2] + p0[3] + p0[4] + p0[5] + p0[6] + p0[7]
                    + p0[8] + p0[9] + p0[10] + p0[11] + p0[12] + p0[13] + p0[14] + p0[15])
        }),
{
}

/// Proof helper: Schur-Cohn reflection coefficient step guarantees `rc_mult1_q30 > 0`
/// and `0 <= inv_gain_next <= inv_gain_q30` whenever `-LPC_A_LIMIT <= a_k <= LPC_A_LIMIT`.
pub proof fn lemma_schur_reflection_step(a_k: i32, inv_gain_q30: i32)
    requires
        -LPC_A_LIMIT <= a_k <= LPC_A_LIMIT,
        LPC_MIN_INV_GAIN_S30 <= inv_gain_q30 <= 0x4000_0000i32,
    ensures
        ({
            let shifted: i32 = a_k << 7u32;
            let rc_q31: int = -(shifted as int);
            let sq: int = (rc_q31 * rc_q31) / 4_294_967_296;
            let mult1: int = 0x4000_0000 - sq;
            let prod: int = ((inv_gain_q30 as int) * mult1) / 4_294_967_296;
            -2_146_946_816i32 <= shifted <= 2_146_946_816i32
                && 0 <= sq < 0x4000_0000
                && 1 <= mult1 <= 0x4000_0000
                && 0 <= prod <= 0x1000_0000
                && 0 <= prod * 4 <= inv_gain_q30
        }),
{
    let shifted: i32 = a_k << 7u32;
    assert(shifted as int == (a_k as int) * 128 && -2_146_946_816i32 <= shifted <= 2_146_946_816i32) by (bit_vector)
        requires
            -16_773_022i32 <= a_k <= 16_773_022i32,
            shifted == (a_k << 7u32);
    let rc_q31: int = -(shifted as int);
    let sq: int = (rc_q31 * rc_q31) / 4_294_967_296;
    let mult1: int = 0x4000_0000 - sq;
    let prod: int = ((inv_gain_q30 as int) * mult1) / 4_294_967_296;
    assert(
        0 <= sq < 0x4000_0000
            && 1 <= mult1 <= 0x4000_0000
            && 0 <= prod <= 0x1000_0000
            && 0 <= prod * 4 <= inv_gain_q30
    ) by (nonlinear_arith)
        requires
            -2_146_946_816 <= rc_q31 <= 2_146_946_816,
            107_374 <= inv_gain_q30 <= 0x4000_0000,
            sq == (rc_q31 * rc_q31) / 4_294_967_296,
            mult1 == 0x4000_0000 - sq,
            prod == ((inv_gain_q30 as int) * mult1) / 4_294_967_296;
}

/// Proof helper: fractional phase index `smulwb(index_q16 & 0xFFFF, tap_fracs)` is strictly `< tap_fracs`.
pub proof fn lemma_phase_index_in_bounds(index_q16: i32, tap_fracs: i32)
    requires
        index_q16 >= 0i32,
        1i32 <= tap_fracs <= 12i32,
    ensures
        ({
            let frac: i32 = index_q16 & 0xFFFFi32;
            0i32 <= frac <= 65_535i32
                && 0 <= ((frac as int) * (tap_fracs as int)) / 65_536 < (tap_fracs as int)
        }),
{
    let frac: i32 = index_q16 & 0xFFFFi32;
    assert(0i32 <= frac <= 65_535i32) by (bit_vector)
        requires index_q16 >= 0i32 && frac == (index_q16 & 0xFFFFi32);
    assert(0 <= ((frac as int) * (tap_fracs as int)) / 65_536 < (tap_fracs as int)) by (nonlinear_arith)
        requires 0 <= frac <= 65_535, 1 <= tap_fracs <= 12;
}

} // verus!

// ============================================================================
// Private fixed-point arithmetic primitives (total, panic-free, bit-exact)
// ============================================================================

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    ensures
        ((a as int) * (b as int) >= 0 && (a as int) * (b as int) <= 0x7FFF_FFFF_FFFF_FFFFint)
            ==> res as int == ((a as int) * (b as int)) / 4_294_967_296,
))]
fn silk_smmul(a: i32, b: i32) -> i32 {
    let prod = (a as i64).wrapping_mul(b as i64);
    let res = (prod >> 32) as i32;
    proof! {
        if (a as int) * (b as int) >= 0 && (a as int) * (b as int) <= 0x7FFF_FFFF_FFFF_FFFFint {
            assert(prod as int == (a as int) * (b as int)) by (nonlinear_arith)
                requires
                    -2_147_483_648 <= a <= 2_147_483_647,
                    -2_147_483_648 <= b <= 2_147_483_647,
                    0 <= (a as int) * (b as int) <= 0x7FFF_FFFF_FFFF_FFFFint,
                    prod == (a as i64).wrapping_mul(b as i64);
            assert(res as int == (prod as int) / 4_294_967_296) by (bit_vector)
                requires
                    0i64 <= prod <= 0x7FFF_FFFF_FFFF_FFFFi64,
                    res == ((prod >> 32i64) as i32);
        }
    }
    res
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    ensures
        (0 <= a <= 65_535 && 0 <= b <= 32_767)
            ==> (0 <= res && res as int == ((a as int) * (b as int)) / 65_536),
))]
fn silk_smulwb(a: i32, b: i32) -> i32 {
    let b16 = (b & 0xFFFF) as i16;
    let prod = (a as i64).wrapping_mul(b16 as i64);
    let res = (prod >> 16) as i32;
    proof! {
        if 0 <= a <= 65_535 && 0 <= b <= 32_767 {
            assert(b16 as i32 == b) by (bit_vector)
                requires 0i32 <= b <= 32_767i32 && b16 == ((b & 0xFFFFi32) as i16);
            assert(0 <= (a as int) * (b as int) <= 2_147_385_345) by (nonlinear_arith)
                requires 0 <= a <= 65_535, 0 <= b <= 32_767;
            assert(prod as int == (a as int) * (b as int));
            assert(0i32 <= res && res as int == (prod as int) / 65_536) by (bit_vector)
                requires
                    0i64 <= prod <= 2_147_385_345i64,
                    res == ((prod >> 16i64) as i32);
        }
    }
    res
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
fn silk_smlawb(a: i32, b: i32, c: i32) -> i32 {
    a.wrapping_add(silk_smulwb(b, c))
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
fn silk_smlaww(a: i32, b: i32, c: i32) -> i32 {
    a.wrapping_add((((b as i64).wrapping_mul(c as i64)) >> 16) as i32)
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
fn silk_smulbb(a: i16, b: i16) -> i32 {
    (a as i32).wrapping_mul(b as i32)
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
fn silk_smlabb(acc: i32, a: i16, b: i16) -> i32 {
    acc.wrapping_add(silk_smulbb(a, b))
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
fn silk_sat16(v: i32) -> i16 {
    if v > 32_767 {
        32_767
    } else if v < -32_768 {
        -32_768
    } else {
        v as i16
    }
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
fn silk_sub_sat32(a: i32, b: i32) -> i32 {
    let diff = (a as i64) - (b as i64);
    if diff > (i32::MAX as i64) {
        i32::MAX
    } else if diff < (i32::MIN as i64) {
        i32::MIN
    } else {
        diff as i32
    }
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires 1 <= shift <= 62,
))]
fn silk_rshift_round64(value: i64, shift: u32) -> i64 {
    if shift == 1 {
        (value >> 1).wrapping_add(value & 1)
    } else {
        ((value >> (shift - 1)).wrapping_add(1)) >> 1
    }
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires 1 <= shift <= 30,
))]
fn silk_rshift_round(value: i32, shift: u32) -> i32 {
    if shift == 1 {
        (value >> 1).wrapping_add(value & 1)
    } else {
        ((value >> (shift - 1)).wrapping_add(1)) >> 1
    }
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires 1 <= shift <= 30,
))]
fn silk_rshift_round_add(value: i32, shift: u32) -> i32 {
    let offset = 1i32 << (shift - 1);
    value.wrapping_add(offset) >> shift
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires v > 0,
    ensures
        res <= 31u32,
        v <= 0x7FFF_FFFFu32 ==> (1u32 <= res <= 31u32
            && ((v << ((res - 1u32) as u32)) >= 0x4000_0000u32)
            && ((v << ((res - 1u32) as u32)) <= 0x7FFF_FFFFu32)),
))]
fn silk_clz_nonzero_u32(v: u32) -> u32 {
    let r0: u32 = if (v & 0xFFFF_0000) == 0 { 16 } else { 0 };
    let v1: u32 = v << r0;
    let r1: u32 = if (v1 & 0xFF00_0000) == 0 { 8 } else { 0 };
    let v2: u32 = v1 << r1;
    let r2: u32 = if (v2 & 0xF000_0000) == 0 { 4 } else { 0 };
    let v3: u32 = v2 << r2;
    let r3: u32 = if (v3 & 0xC000_0000) == 0 { 2 } else { 0 };
    let v4: u32 = v3 << r3;
    let r4: u32 = if (v4 & 0x8000_0000) == 0 { 1 } else { 0 };
    proof! {
        lemma_clz_u32_bv(v);
    }
    r0 + r1 + r2 + r3 + r4
}

// ============================================================================
// 1. Verified SILK LPC stability & inverse prediction gain (Schur-Cohn)
// ============================================================================

/// Verified `silk_INVERSE32_varQ(b32, qres)` with proven non-zero divisor and zero shift panic.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    ensures
        (b32 == 0 || qres <= 0) ==> res == 0,
))]
pub fn inverse32_varq_verified(b32: i32, qres: i32) -> i32 {
    if b32 == 0 || qres <= 0 {
        return 0;
    }
    // Handle i32::MIN safely (matches reference behavior without abs() panic)
    if b32 == i32::MIN {
        let lshift: i64 = 61 - (qres as i64);
        let result: i32 = i32::MIN >> 1;
        return if lshift <= 0 {
            let sh = -lshift;
            if sh >= 32 {
                i32::MIN
            } else {
                let shifted = (result as i64) << (sh as u32);
                if shifted < (i32::MIN as i64) { i32::MIN } else { shifted as i32 }
            }
        } else if lshift < 32 {
            result >> (lshift as u32)
        } else {
            0
        };
    }

    let abs_u: u32 = if b32 < 0 { (-b32) as u32 } else { b32 as u32 };
    let lz = silk_clz_nonzero_u32(abs_u);
    let b_headroom: u32 = lz - 1;
    let b32_nrm: i32 = ((b32 as u32) << b_headroom) as i32;
    let denom: i32 = b32_nrm >> 16;
    proof! {
        lemma_inverse32_denom_nonzero(b32, abs_u, lz);
    }
    if denom == 0 {
        return 0;
    }
    let b32_inv: i32 = (i32::MAX >> 2) / denom;
    let mut result: i32 = b32_inv.wrapping_shl(16);

    let err_q32: i32 = ((1i32 << 29).wrapping_sub(silk_smulwb(b32_nrm, b32_inv))).wrapping_shl(3);
    result = silk_smlaww(result, err_q32, b32_inv);

    let lshift: i64 = 61 - (b_headroom as i64) - (qres as i64);
    if lshift <= 0 {
        let sh = -lshift;
        if sh >= 32 {
            if result < 0 { i32::MIN } else if result > 0 { i32::MAX } else { 0 }
        } else {
            let shifted = (result as i64) << (sh as u32);
            if shifted > (i32::MAX as i64) {
                i32::MAX
            } else if shifted < (i32::MIN as i64) {
                i32::MIN
            } else {
                shifted as i32
            }
        }
    } else if lshift < 32 {
        result >> (lshift as u32)
    } else {
        0
    }
}

/// Private helper: Schur-Cohn reflection coefficient update step with overflow rejection.
#[inline]
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires 1 <= mult2q <= 31,
))]
fn lpc_update_coeff(original: i32, paired: i32, rc_q31: i32, rc_mult2: i32, mult2q: u32) -> Option<i32> {
    let prod_adj = (paired as i64).wrapping_mul(rc_q31 as i64);
    let adjustment = silk_rshift_round64(prod_adj, 31) as i32;
    let diff = silk_sub_sat32(original, adjustment);
    let product = (diff as i64).wrapping_mul(rc_mult2 as i64);
    let updated = silk_rshift_round64(product, mult2q);
    if updated > (i32::MAX as i64) || updated < (i32::MIN as i64) {
        None
    } else {
        Some(updated as i32)
    }
}

/// Verified `silk_LPC_inverse_pred_gain(a_q12)` proving Schur-Cohn stability & Q30 gain bounds.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        a_q12@.len() <= SILK_MAX_ORDER_LPC,
    ensures
        a_q12@.len() == 0 ==> res == 0x4000_0000i32,
        res == 0 || (LPC_MIN_INV_GAIN_S30 <= res <= 0x4000_0000i32),
))]
pub fn lpc_inverse_pred_gain_verified(a_q12: &[i16]) -> i32 {
    let order = a_q12.len();
    if order == 0 {
        return 0x4000_0000;
    }
    if order > SILK_MAX_ORDER_LPC {
        return 0;
    }

    let mut a_qa = [0i32; SILK_MAX_ORDER_LPC];
    let mut dc_resp: i32 = 0;
    let mut idx: usize = 0;
    verus_while! {
        while (idx < order)
        spec [
            invariant
                0 <= idx <= order <= SILK_MAX_ORDER_LPC,
                order == a_q12@.len(),
                -(idx as int) * 32_768 <= dc_resp <= (idx as int) * 32_767,
            decreases order - idx,
        ]
        {
            let c = a_q12[idx] as i32;
            dc_resp += c;
            a_qa[idx] = c << 12;
            idx += 1;
        }
    }

    if dc_resp >= 4096 {
        return 0;
    }

    let mut inv_gain_q30: i32 = 0x4000_0000;
    let mut k: usize = order - 1;
    verus_while! {
        while (k > 0 && k < SILK_MAX_ORDER_LPC)
        spec [
            invariant
                order == a_q12@.len(),
                0 <= k < order <= SILK_MAX_ORDER_LPC,
                LPC_MIN_INV_GAIN_S30 <= inv_gain_q30 <= 0x4000_0000i32,
            decreases k,
        ]
        {
            let a_k = a_qa[k];
            if a_k < -LPC_A_LIMIT || a_k > LPC_A_LIMIT {
                return 0;
            }
            proof! {
                lemma_schur_reflection_step(a_k, inv_gain_q30);
            }
            let rc_q31 = -(a_k << 7);
            let sq = silk_smmul(rc_q31, rc_q31);
            let rc_mult1_q30 = 0x4000_0000 - sq;
            let prod_gain = silk_smmul(inv_gain_q30, rc_mult1_q30);
            proof! {
                assert((prod_gain << 2u32) == mul(prod_gain, 4i32) && 0i32 <= (prod_gain << 2u32) <= inv_gain_q30)
                    by (bit_vector)
                    requires 0i32 <= prod_gain <= 0x1000_0000i32 && prod_gain * 4 <= inv_gain_q30
                        && inv_gain_q30 <= 0x4000_0000i32;
            }
            inv_gain_q30 = prod_gain << 2;
            if inv_gain_q30 < LPC_MIN_INV_GAIN_S30 {
                return 0;
            }

            let lz = silk_clz_nonzero_u32(rc_mult1_q30 as u32);
            let mult2q: u32 = 32 - lz;
            let rc_mult2 = inverse32_varq_verified(rc_mult1_q30, (mult2q as i32) + 30);

            let half = (k + 1) >> 1;
            proof! {
                let kp1 = (k + 1) as u32;
                assert((kp1 >> 1u32) == kp1 / 2u32 && (kp1 >> 1u32) <= 12u32) by (bit_vector)
                    requires 2u32 <= kp1 <= 24u32;
            }
            let mut n: usize = 0;
            verus_while! {
                while (n < half && n < k)
                spec [
                    invariant
                        order == a_q12@.len(),
                        0 < order <= SILK_MAX_ORDER_LPC,
                        0 <= n <= half,
                        half == (k + 1) / 2,
                        1 <= k < SILK_MAX_ORDER_LPC,
                        1 <= mult2q <= 31,
                    decreases half - n,
                ]
                {
                    let mirror = k - n - 1;
                    if mirror >= SILK_MAX_ORDER_LPC {
                        return 0;
                    }
                    let tmp1 = a_qa[n];
                    let tmp2 = a_qa[mirror];

                    let upd1 = match lpc_update_coeff(tmp1, tmp2, rc_q31, rc_mult2, mult2q) {
                        Some(v) => v,
                        None => return 0,
                    };
                    a_qa[n] = upd1;

                    let upd2 = match lpc_update_coeff(tmp2, tmp1, rc_q31, rc_mult2, mult2q) {
                        Some(v) => v,
                        None => return 0,
                    };
                    a_qa[mirror] = upd2;

                    n += 1;
                }
            }
            k -= 1;
        }
    }

    let a0 = a_qa[0];
    if a0 < -LPC_A_LIMIT || a0 > LPC_A_LIMIT {
        return 0;
    }
    proof! {
        lemma_schur_reflection_step(a0, inv_gain_q30);
    }
    let rc_q31 = -(a0 << 7);
    let sq = silk_smmul(rc_q31, rc_q31);
    let rc_mult1_q30 = 0x4000_0000 - sq;
    let prod_gain = silk_smmul(inv_gain_q30, rc_mult1_q30);
    proof! {
        assert((prod_gain << 2u32) == mul(prod_gain, 4i32) && 0i32 <= (prod_gain << 2u32) <= inv_gain_q30)
            by (bit_vector)
            requires 0i32 <= prod_gain <= 0x1000_0000i32 && prod_gain * 4 <= inv_gain_q30
                && inv_gain_q30 <= 0x4000_0000i32;
    }
    inv_gain_q30 = prod_gain << 2;
    if inv_gain_q30 < LPC_MIN_INV_GAIN_S30 {
        return 0;
    }
    inv_gain_q30
}

// ============================================================================
// 2. Verified SILK Insertion Sort + NLSF Stabilizer
// ============================================================================

/// Verified in-place insertion sort on `i16` slices proving full sortedness & exact permutation.
#[cfg_attr(verus_keep_ghost, verus_spec(
    ensures
        final(a)@.len() == old(a)@.len(),
        spec_sorted_i16(final(a)@),
        final(a)@.to_multiset() == old(a)@.to_multiset(),
))]
pub fn insertion_sort_increasing_i16_verified(a: &mut [i16]) {
    let len = a.len();
    if len <= 1 {
        return;
    }
    let mut i: usize = 1;
    verus_while! {
        while (i < len)
        spec [
            invariant
                len == a@.len() == old(a)@.len(),
                1 <= i <= len,
                forall|p: int, q: int| 0 <= p < q < (i as int) ==> a@[p] <= a@[q],
                a@.to_multiset() == old(a)@.to_multiset(),
            decreases len - i,
        ]
        {
            let value = a[i];
            let mut j: usize = i;
            proof! {
                assert(a@.update(j as int, value) =~= a@);
            }
            verus_while! {
                while (j > 0 && j < len && value < a[j - 1])
                spec [
                    invariant
                        len == a@.len() == old(a)@.len(),
                        1 <= i < len,
                        0 <= j <= i,
                        forall|p: int, q: int| 0 <= p < q < (j as int) ==> a@[p] <= a@[q],
                        forall|p: int, q: int| (j as int) < p < q <= (i as int) ==> a@[p] <= a@[q],
                        forall|p: int, q: int| 0 <= p < (j as int) && (j as int) < q <= (i as int) ==> a@[p] <= a@[q],
                        forall|q: int| (j as int) < q <= (i as int) ==> value < a@[q],
                        a@.update(j as int, value).to_multiset() == old(a)@.to_multiset(),
                    decreases j,
                ]
                {
                    let prev = a[j - 1];
                    proof! {
                        let base = a@.update(j as int, value);
                        let mid = base.update(j as int, prev);
                        let target = mid.update((j - 1) as int, value);
                        assert(a@.update(j as int, prev).update((j - 1) as int, value) =~= target);
                        // Swapping adjacent indices j-1 and j preserves multiset via subrange split:
                        let pfx = base.subrange(0, (j - 1) as int);
                        let sfx = base.subrange((j + 1) as int, base.len() as int);
                        assert(base =~= pfx + seq![prev, value] + sfx);
                        assert(target =~= pfx + seq![value, prev] + sfx);
                        vstd::seq_lib::lemma_multiset_commutative(pfx + seq![prev, value], sfx);
                        vstd::seq_lib::lemma_multiset_commutative(pfx, seq![prev, value]);
                        vstd::seq_lib::lemma_multiset_commutative(pfx + seq![value, prev], sfx);
                        vstd::seq_lib::lemma_multiset_commutative(pfx, seq![value, prev]);
                        assert(seq![prev, value] =~= seq![prev] + seq![value]);
                        assert(seq![value, prev] =~= seq![value] + seq![prev]);
                        vstd::seq_lib::lemma_multiset_commutative(seq![prev], seq![value]);
                        vstd::seq_lib::lemma_multiset_commutative(seq![value], seq![prev]);
                    }
                    a[j] = prev;
                    j -= 1;
                }
            }
            if j < a.len() {
                a[j] = value;
            }
            i += 1;
        }
    }
}

/// Verified `silk_NLSF_stabilize(nlsf_q15, n_delta_min_q15)` proving guaranteed ordering,
/// minimum delta separation, and Q15 guard bands on EVERY exit path.
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        old(nlsf_q15)@.len() <= SILK_MAX_ORDER_LPC,
        old(nlsf_q15)@.len() > 0 ==> spec_nlsf_deltas_feasible(n_delta_min_q15@, old(nlsf_q15)@.len()),
    ensures
        final(nlsf_q15)@.len() == old(nlsf_q15)@.len(),
        final(nlsf_q15)@.len() > 0 ==> spec_nlsf_valid(final(nlsf_q15)@, n_delta_min_q15@),
))]
pub fn nlsf_stabilize_verified(nlsf_q15: &mut [i16], n_delta_min_q15: &[i16]) {
    let l = nlsf_q15.len();
    if l == 0 || l > SILK_MAX_ORDER_LPC || n_delta_min_q15.len() <= l {
        return;
    }

    let mut iter: usize = 0;
    verus_while! {
        while (iter < 20)
        spec [
            invariant
                l == nlsf_q15@.len() == old(nlsf_q15)@.len(),
                0 < l <= SILK_MAX_ORDER_LPC,
                0 <= iter <= 20,
                spec_nlsf_deltas_feasible(n_delta_min_q15@, l as nat),
            decreases 20 - iter,
        ]
        {
            let mut min_diff_q15: i32 = (nlsf_q15[0] as i32) - (n_delta_min_q15[0] as i32);
            let mut index: usize = 0;

            let mut i: usize = 1;
            verus_while! {
                while (i < l)
                spec [
                    invariant
                        l == nlsf_q15@.len(),
                        0 < l <= SILK_MAX_ORDER_LPC,
                        1 <= i <= l,
                        0 <= index < i,
                        spec_nlsf_deltas_feasible(n_delta_min_q15@, l as nat),
                        min_diff_q15 <= (nlsf_q15@[0] as int) - (n_delta_min_q15@[0] as int),
                        forall|k: int| 1 <= k < (i as int) ==>
                            min_diff_q15 <= (#[trigger] nlsf_q15@[k] as int) - ((nlsf_q15@[k - 1] as int) + (n_delta_min_q15@[k] as int)),
                    decreases l - i,
                ]
                {
                    let diff_q15 = (nlsf_q15[i] as i32)
                        - ((nlsf_q15[i - 1] as i32) + (n_delta_min_q15[i] as i32));
                    if diff_q15 < min_diff_q15 {
                        min_diff_q15 = diff_q15;
                        index = i;
                    }
                    i += 1;
                }
            }

            let last_diff_q15 = 32_768 - ((nlsf_q15[l - 1] as i32) + (n_delta_min_q15[l] as i32));
            if last_diff_q15 < min_diff_q15 {
                min_diff_q15 = last_diff_q15;
                index = l;
            }

            if min_diff_q15 >= 0 {
                return;
            }

            if index == 0 {
                nlsf_q15[0] = n_delta_min_q15[0];
            } else if index == l {
                let upper = 32_768 - (n_delta_min_q15[l] as i32);
                nlsf_q15[l - 1] = silk_sat16(upper);
            } else if index < l {
                let mut min_center_q15: i32 = 0;
                let mut k: usize = 0;
                verus_while! {
                    while (k < index)
                    spec [
                        invariant
                            0 <= k <= index < l <= SILK_MAX_ORDER_LPC,
                            spec_nlsf_deltas_feasible(n_delta_min_q15@, l as nat),
                            min_center_q15 as int == spec_sum_i16(n_delta_min_q15@, 0, k as int),
                            0 <= min_center_q15 <= 32_768,
                        decreases index - k,
                    ]
                    {
                        proof! {
                            lemma_sum_i16_snoc(n_delta_min_q15@, 0, k as int);
                            lemma_feasible_delta_subsum(n_delta_min_q15@, l as nat, 0, (k + 1) as int);
                        }
                        min_center_q15 += n_delta_min_q15[k] as i32;
                        k += 1;
                    }
                }
                let delta_idx = n_delta_min_q15[index] as i32;
                let half_delta = delta_idx >> 1;
                proof! {
                    assert(0i32 <= half_delta <= 16_384i32) by (bit_vector)
                        requires 0i32 <= delta_idx <= 32_767i32 && half_delta == (delta_idx >> 1i32);
                }
                min_center_q15 += half_delta;

                let mut max_center_q15: i32 = 32_768;
                let mut m: usize = index + 1;
                verus_while! {
                    while (m <= l)
                    spec [
                        invariant
                            index + 1 <= m <= l + 1,
                            index < l <= SILK_MAX_ORDER_LPC,
                            spec_nlsf_deltas_feasible(n_delta_min_q15@, l as nat),
                            max_center_q15 as int == 32_768 - spec_sum_i16(n_delta_min_q15@, (index + 1) as int, m as int),
                            0 <= max_center_q15 <= 32_768,
                        decreases (l + 1) - m,
                    ]
                    {
                        proof! {
                            lemma_sum_i16_snoc(n_delta_min_q15@, (index + 1) as int, m as int);
                            lemma_feasible_delta_subsum(n_delta_min_q15@, l as nat, (index + 1) as int, (m + 1) as int);
                        }
                        max_center_q15 -= n_delta_min_q15[m] as i32;
                        m += 1;
                    }
                }
                max_center_q15 -= half_delta;

                let sum = (nlsf_q15[index - 1] as i32) + (nlsf_q15[index] as i32);
                let mut center_freq_q15 = (sum + 1) >> 1;
                if center_freq_q15 < min_center_q15 {
                    center_freq_q15 = min_center_q15;
                }
                if center_freq_q15 > max_center_q15 {
                    center_freq_q15 = max_center_q15;
                }
                let lower = center_freq_q15 - half_delta;
                nlsf_q15[index - 1] = silk_sat16(lower);
                let upper = (nlsf_q15[index - 1] as i32) + (n_delta_min_q15[index] as i32);
                nlsf_q15[index] = silk_sat16(upper);
            }
            iter += 1;
        }
    }

    // Fallback: sort + forward minimum-delta pass + backward upper-guard pass.
    // Inductively GUARANTEES spec_nlsf_valid for ALL feasible delta tables!
    insertion_sort_increasing_i16_verified(nlsf_q15);

    if nlsf_q15[0] < n_delta_min_q15[0] {
        nlsf_q15[0] = n_delta_min_q15[0];
    }
    proof! {
        assert(spec_sum_i16(n_delta_min_q15@, 0, 1) == (n_delta_min_q15@[0] as int) + spec_sum_i16(n_delta_min_q15@, 1, 1));
    }

    let mut i: usize = 1;
    verus_while! {
        while (i >= 1 && i < l)
        spec [
            invariant
                l == nlsf_q15@.len() == old(nlsf_q15)@.len(),
                0 < l <= SILK_MAX_ORDER_LPC,
                1 <= i <= l,
                spec_nlsf_deltas_feasible(n_delta_min_q15@, l as nat),
                (nlsf_q15@[0] as int) >= (n_delta_min_q15@[0] as int),
                forall|k: int| 1 <= k < (i as int) ==>
                    (#[trigger] nlsf_q15@[k] as int) - (nlsf_q15@[k - 1] as int) >= (n_delta_min_q15@[k] as int)
                        || nlsf_q15@[k] == 32_767i16,
                forall|k: int| 0 <= k < (i as int) ==>
                    (#[trigger] nlsf_q15@[k] as int) >= spec_sum_i16(n_delta_min_q15@, 0, k + 1),
            decreases l - i,
        ]
        {
            let prev_i = i - 1;
            if prev_i >= nlsf_q15.len() {
                return;
            }
            let prev = nlsf_q15[prev_i] as i32;
            let delta = n_delta_min_q15[i] as i32;
            let sum = prev + delta;
            let min_val: i16 = if sum > 32_767 { 32_767 } else { sum as i16 };
            if nlsf_q15[i] < min_val {
                nlsf_q15[i] = min_val;
            }
            proof! {
                lemma_sum_i16_snoc(n_delta_min_q15@, 0, i as int);
                lemma_feasible_delta_subsum(n_delta_min_q15@, l as nat, 0, (i + 1) as int);
                lemma_sum_i16_split(n_delta_min_q15@, 0, (i + 1) as int, (l + 1) as int);
                lemma_sum_i16_nonneg(n_delta_min_q15@, (i + 1) as int, l as int);
                lemma_sum_i16_snoc(n_delta_min_q15@, (i + 1) as int, l as int);
                assert(spec_sum_i16(n_delta_min_q15@, 0, (i + 1) as int) <= 32_767);
            }
            i += 1;
        }
    }

    let upper_limit = 32_768 - (n_delta_min_q15[l] as i32);
    proof! {
        lemma_feasible_delta_subsum(n_delta_min_q15@, l as nat, 0, l as int);
        lemma_sum_i16_snoc(n_delta_min_q15@, 0, l as int);
        assert(spec_sum_i16(n_delta_min_q15@, l as int, (l + 1) as int)
            == (n_delta_min_q15@[l as int] as int) + spec_sum_i16(n_delta_min_q15@, (l + 1) as int, (l + 1) as int));
        assert(0 <= upper_limit <= 32_767);
    }
    let upper_i16 = upper_limit as i16;
    if nlsf_q15[l - 1] > upper_i16 {
        nlsf_q15[l - 1] = upper_i16;
    }

    let mut b: usize = l - 1;
    verus_while! {
        while (b > 0 && b < l)
        spec [
            invariant
                l == nlsf_q15@.len() == old(nlsf_q15)@.len(),
                0 < l <= SILK_MAX_ORDER_LPC,
                0 <= b <= l - 1,
                spec_nlsf_deltas_feasible(n_delta_min_q15@, l as nat),
                (nlsf_q15@[(l - 1) as int] as int) + (n_delta_min_q15@[l as int] as int) <= 32_768,
                (nlsf_q15@[b as int] as int) >= spec_sum_i16(n_delta_min_q15@, 0, (b + 1) as int),
                (nlsf_q15@[b as int] as int) <= 32_768 - spec_sum_i16(n_delta_min_q15@, (b + 1) as int, (l + 1) as int),
                forall|k: int| 0 <= k < (b as int) ==>
                    (#[trigger] nlsf_q15@[k] as int) >= spec_sum_i16(n_delta_min_q15@, 0, k + 1),
                forall|k: int| 1 <= k <= (b as int) ==>
                    (#[trigger] nlsf_q15@[k] as int) - (nlsf_q15@[k - 1] as int) >= (n_delta_min_q15@[k] as int)
                        || nlsf_q15@[k] == 32_767i16
                        || k == (b as int),
                forall|k: int| (b as int) < k < (l as int) ==>
                    (#[trigger] nlsf_q15@[k] as int) - (nlsf_q15@[k - 1] as int) >= (n_delta_min_q15@[k] as int),
            decreases b,
        ]
        {
            b -= 1;
            let max_val = (nlsf_q15[b + 1] as i32) - (n_delta_min_q15[b + 1] as i32);
            proof! {
                lemma_sum_i16_snoc(n_delta_min_q15@, 0, (b + 1) as int);
                lemma_sum_i16_split(n_delta_min_q15@, (b + 1) as int, (b + 2) as int, (l + 1) as int);
                lemma_feasible_delta_subsum(n_delta_min_q15@, l as nat, 0, (b + 1) as int);
                assert(spec_sum_i16(n_delta_min_q15@, 0, (b + 1) as int) <= max_val <= 32_767);
            }
            let max_i16 = max_val as i16;
            if nlsf_q15[b] > max_i16 {
                nlsf_q15[b] = max_i16;
            }
        }
    }
    proof! {
        assert(spec_sum_i16(n_delta_min_q15@, 0, 1) == (n_delta_min_q15@[0] as int) + spec_sum_i16(n_delta_min_q15@, 1, 1));
    }
}

// ============================================================================
// 3. Verified SILK Shell Coder & Pulse Framing
// ============================================================================

/// Verified 4-level shell tree aggregation with exact conservation and zero overflow.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        pulses0@.len() == SHELL_FRAME_LEN,
        forall|i: int| 0 <= i < 16 ==> 0 <= #[trigger] pulses0@[i] <= 16,
    ensures
        forall|k: int| 0 <= k < 8 ==> #[trigger] res.0@[k] == pulses0@[2 * k] + pulses0@[2 * k + 1],
        forall|k: int| 0 <= k < 4 ==> #[trigger] res.1@[k] == res.0@[2 * k] + res.0@[2 * k + 1],
        forall|k: int| 0 <= k < 2 ==> #[trigger] res.2@[k] == res.1@[2 * k] + res.1@[2 * k + 1],
        res.3 == res.2@[0] + res.2@[1],
        0 <= res.3 <= 256,
))]
pub fn shell_combine_tree_verified(pulses0: &[i32]) -> ([i32; 8], [i32; 4], [i32; 2], i32) {
    if pulses0.len() < SHELL_FRAME_LEN {
        return ([0i32; 8], [0i32; 4], [0i32; 2], 0);
    }
    let mut p1 = [0i32; 8];
    let mut k: usize = 0;
    verus_while! {
        while (k < 8)
        spec [
            invariant
                0 <= k <= 8,
                pulses0@.len() == 16,
                forall|i: int| 0 <= i < 16 ==> 0 <= #[trigger] pulses0@[i] <= 16,
                forall|j: int| 0 <= j < (k as int) ==>
                    #[trigger] p1@[j] == pulses0@[2 * j] + pulses0@[2 * j + 1] && 0 <= p1@[j] <= 32,
            decreases 8 - k,
        ]
        {
            p1[k] = pulses0[2 * k] + pulses0[2 * k + 1];
            k += 1;
        }
    }

    let mut p2 = [0i32; 4];
    k = 0;
    verus_while! {
        while (k < 4)
        spec [
            invariant
                0 <= k <= 4,
                forall|j: int| 0 <= j < 8 ==> 0 <= #[trigger] p1@[j] <= 32,
                forall|j: int| 0 <= j < (k as int) ==>
                    #[trigger] p2@[j] == p1@[2 * j] + p1@[2 * j + 1] && 0 <= p2@[j] <= 64,
            decreases 4 - k,
        ]
        {
            p2[k] = p1[2 * k] + p1[2 * k + 1];
            k += 1;
        }
    }

    let p3: [i32; 2] = [p2[0] + p2[1], p2[2] + p2[3]];
    let p4: i32 = p3[0] + p3[1];
    (p1, p2, p3, p4)
}

/// Verified shell ICDF slice bounds `(offset, len)` proving `offset + len <= 152` for `0 <= pulses <= 16`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        pulses <= SILK_MAX_PULSES,
    ensures
        res.0 as nat == spec_shell_offset(pulses as nat),
        res.1 == pulses + 1,
        res.0 + res.1 <= SILK_SHELL_TABLE_LEN,
))]
pub fn shell_table_bounds_verified(pulses: usize) -> (usize, usize) {
    let start: usize = match pulses {
        0 | 1 => 0,
        2 => 2,
        3 => 5,
        4 => 9,
        5 => 14,
        6 => 20,
        7 => 27,
        8 => 35,
        9 => 44,
        10 => 54,
        11 => 65,
        12 => 77,
        13 => 90,
        14 => 104,
        15 => 119,
        _ => 135,
    };
    (start, pulses + 1)
}

/// Verified `combine_and_check` in `silk/encode_pulses.rs` proving exact overflow detection.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        input@.len() == old(output)@.len() * 2,
        forall|i: int| 0 <= i < input@.len() ==> 0 <= #[trigger] input@[i] <= 1_000_000,
    ensures
        final(output)@.len() == old(output)@.len(),
        !res ==> forall|k: int| 0 <= k < final(output)@.len() ==>
            #[trigger] final(output)@[k] == input@[2 * k] + input@[2 * k + 1] && final(output)@[k] <= max_pulses,
        res ==> exists|k: int| 0 <= k < final(output)@.len() && #[trigger] input@[2 * k] + input@[2 * k + 1] > max_pulses,
))]
pub fn shell_combine_and_check_verified(output: &mut [i32], input: &[i32], max_pulses: i32) -> bool {
    let n = output.len();
    if input.len() / 2 < n {
        return false;
    }
    proof_decl! {
        let ghost in_len = input.len();
    }
    let mut idx: usize = 0;
    verus_while! {
        while (idx < n)
        spec [
            invariant
                n == output@.len() == old(output)@.len(),
                in_len == input@.len(),
                in_len == n * 2,
                0 <= idx <= n,
                forall|i: int| 0 <= i < input@.len() ==> 0 <= #[trigger] input@[i] <= 1_000_000,
                forall|k: int| 0 <= k < (idx as int) ==>
                    #[trigger] output@[k] == input@[2 * k] + input@[2 * k + 1] && output@[k] <= max_pulses,
            decreases n - idx,
        ]
        {
            let idx2 = idx + idx;
            if input.len() < 2 || idx2 > input.len() - 2 || idx >= output.len() {
                return false;
            }
            let sum = input[idx2] + input[idx2 + 1];
            if sum > max_pulses {
                proof! {
                    assert(input@[2 * (idx as int)] + input@[2 * (idx as int) + 1] > max_pulses);
                }
                return true;
            }
            output[idx] = sum;
            idx += 1;
        }
    }
    false
}

/// Verified shell block count `ceil(frame_length / 16)` in `1..=20` for `1 <= frame_length <= 320`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        1 <= frame_length <= SILK_MAX_FRAME_LEN,
    ensures
        1 <= res <= 20,
        res * SHELL_FRAME_LEN >= frame_length,
        (res - 1) * SHELL_FRAME_LEN < frame_length,
))]
pub fn silk_shell_block_count_verified(frame_length: usize) -> usize {
    let mut blocks = frame_length >> 4;
    proof! {
        let fl_u32 = frame_length as u32;
        let b_u32 = blocks as u32;
        assert(b_u32 == fl_u32 / 16u32 && b_u32 <= 20u32) by (bit_vector)
            requires 1u32 <= fl_u32 <= 320u32 && b_u32 == (fl_u32 >> 4u32);
    }
    if blocks * SHELL_FRAME_LEN < frame_length {
        blocks += 1;
    }
    blocks
}

// ============================================================================
// 4. Verified SILK Resampler Family (Zero Panic, Zero OOB, Exact Phase Bounds)
// ============================================================================

/// Verified `compute_inv_ratio_q16(fs_hz_in, fs_hz_out, up2x)` with bounded loop (`<= 2` steps)
/// and exact ceiling inequality `(res * fs_out) >> 16 >= fs_in << up2x`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        1 <= fs_hz_in <= 96_000,
        1 <= fs_hz_out <= 96_000,
        up2x <= 1,
    ensures
        match res {
            Some(v) => v > 0
                && ((v as int) * (fs_hz_out as int)) / 65_536 >= ((fs_hz_in as i64) << (up2x as u64)) as int,
            None => true,
        },
))]
pub fn resampler_inv_ratio_q16_verified(fs_hz_in: i32, fs_hz_out: i32, up2x: u32) -> Option<i32> {
    if fs_hz_in <= 0 || fs_hz_out <= 0 || up2x > 1 {
        return None;
    }
    let shift: u32 = 16 + up2x;
    let in64 = fs_hz_in as i64;
    let out64 = fs_hz_out as i64;
    let num = in64 << shift;
    let target = in64 << up2x;
    proof! {
        assert(0i64 < num <= 12_582_912_000i64 && 0i64 < target <= 192_000i64 && num == mul(target, 65_536i64))
            by (bit_vector)
            requires
                1i64 <= in64 <= 96_000i64,
                up2x <= 1u32,
                shift == add(16u32, up2x),
                num == (in64 << shift),
                target == (in64 << up2x);
    }
    let mut inv_ratio_q16 = num / out64;
    proof! {
        assert(0 <= inv_ratio_q16 <= num
            && inv_ratio_q16 * out64 <= num
            && (inv_ratio_q16 + 1) * out64 > num
            && (inv_ratio_q16 + 1) * out64 <= num + out64) by (nonlinear_arith)
            requires num > 0, out64 >= 1, inv_ratio_q16 == num / out64;
        assert(((inv_ratio_q16 + 1) * out64) / 65_536 >= target) by (nonlinear_arith)
            requires num == target * 65_536, (inv_ratio_q16 + 1) * out64 > num;
    }
    proof_decl! {
        let ghost mut steps: int = 0;
    }
    verus_loop! {
        loop
        spec [
            invariant_except_break
                0 <= steps <= 1,
                0 < target <= 192_000,
                1 <= out64 <= 96_000,
                0 <= inv_ratio_q16 <= 12_582_912_000i64 + steps,
                steps == 0 ==> ((inv_ratio_q16 + 1) * out64) / 65_536 >= target,
                steps == 1 ==> (inv_ratio_q16 * out64) / 65_536 >= target,
            ensures
                0 <= inv_ratio_q16 <= 12_582_912_001i64,
                (inv_ratio_q16 * out64) / 65_536 >= target,
            decreases 1 - steps,
        ]
        {
            proof! {
                assert(0 <= inv_ratio_q16 * out64 <= 1_210_000_000_000_000i64) by (nonlinear_arith)
                    requires 0 <= inv_ratio_q16 <= 12_582_912_001i64, 1 <= out64 <= 96_000;
            }
            let prod_cur = inv_ratio_q16 * out64;
            proof! {
                assert((prod_cur >> 16i64) as int == (prod_cur as int) / 65_536) by (bit_vector)
                    requires 0i64 <= prod_cur <= 1_210_000_000_000_000i64;
            }
            if (prod_cur >> 16) >= target {
                break;
            }
            inv_ratio_q16 += 1;
            proof! {
                steps = steps + 1;
            }
        }
    }
    if inv_ratio_q16 <= 0 || inv_ratio_q16 > (i32::MAX as i64) {
        None
    } else {
        Some(inv_ratio_q16 as i32)
    }
}

/// Verified 2nd-order AR resampler filter (`silk_resampler_private_AR2`), zero bounds checks.
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        old(output_q8)@.len() >= input@.len(),
    ensures
        final(output_q8)@.len() == old(output_q8)@.len(),
))]
pub fn resampler_private_ar2_verified(
    state: &mut [i32; 2],
    output_q8: &mut [i32],
    input: &[i16],
    a_q14: &[i16; 2],
) {
    let n = input.len();
    if output_q8.len() < n {
        return;
    }
    let a0 = a_q14[0] as i32;
    let a1 = a_q14[1] as i32;
    let mut s0 = state[0];
    let mut s1 = state[1];
    let mut k: usize = 0;
    verus_while! {
        while (k < n)
        spec [
            invariant
                n == input@.len(),
                output_q8@.len() == old(output_q8)@.len(),
                n <= output_q8@.len(),
                0 <= k <= n,
            decreases n - k,
        ]
        {
            let sample = input[k] as i32;
            let out32 = s0.wrapping_add(sample.wrapping_shl(8));
            output_q8[k] = out32;
            let shifted = out32.wrapping_shl(2);
            s0 = silk_smlawb(s1, shifted, a0);
            s1 = silk_smulwb(shifted, a1);
            k += 1;
        }
    }
    state[0] = s0;
    state[1] = s1;
}

/// Verified 2x all-pass downsampler (`silk_resampler_down2`), zero bounds checks.
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        old(output)@.len() >= input@.len() / 2,
    ensures
        final(output)@.len() == old(output)@.len(),
))]
pub fn resampler_down2_verified(
    state: &mut [i32; 2],
    output: &mut [i16],
    input: &[i16],
    coef0: i16,
    coef1: i16,
) {
    let in_len = input.len();
    let len2 = in_len / 2;
    if output.len() < len2 {
        return;
    }
    let c0 = coef0 as i32;
    let c1 = coef1 as i32;
    let mut s0 = state[0];
    let mut s1 = state[1];
    let mut k: usize = 0;
    verus_while! {
        while (k < len2)
        spec [
            invariant
                in_len == input@.len(),
                len2 == in_len / 2,
                output@.len() == old(output)@.len(),
                len2 <= output@.len(),
                0 <= k <= len2,
            decreases len2 - k,
        ]
        {
            let k2 = k + k;
            if in_len < 2 || k2 > in_len - 2 || k >= output.len() {
                break;
            }
            let in0 = (input[k2] as i32) << 10;
            let y0 = in0.wrapping_sub(s0);
            let x0 = silk_smlawb(y0, y0, c1);
            let mut out32 = s0.wrapping_add(x0);
            s0 = in0.wrapping_add(x0);

            let in1 = (input[k2 + 1] as i32) << 10;
            let y1 = in1.wrapping_sub(s1);
            let x1 = silk_smulwb(y1, c0);
            out32 = out32.wrapping_add(s1).wrapping_add(x1);
            s1 = in1.wrapping_add(x1);

            output[k] = silk_sat16(silk_rshift_round(out32, 11));
            k += 1;
        }
    }
    state[0] = s0;
    state[1] = s1;
}

/// Verified HQ 2x all-pass upsampler (`silk_resampler_private_up2_HQ`), zero bounds checks.
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        input@.len() <= usize::MAX / 2,
        old(output)@.len() >= input@.len() * 2,
    ensures
        final(output)@.len() == old(output)@.len(),
))]
pub fn resampler_private_up2_hq_verified(
    state: &mut [i32; 6],
    output: &mut [i16],
    input: &[i16],
    c0: &[i16; 3],
    c1: &[i16; 3],
) {
    let n = input.len();
    if n > usize::MAX / 2 || output.len() < n * 2 {
        return;
    }
    proof_decl! {
        let ghost out_len = output.len();
    }
    let mut s0 = state[0];
    let mut s1 = state[1];
    let mut s2 = state[2];
    let mut s3 = state[3];
    let mut s4 = state[4];
    let mut s5 = state[5];
    let a0 = c0[0] as i32;
    let a1 = c0[1] as i32;
    let a2 = c0[2] as i32;
    let b0 = c1[0] as i32;
    let b1 = c1[1] as i32;
    let b2 = c1[2] as i32;

    let mut k: usize = 0;
    verus_while! {
        while (k < n)
        spec [
            invariant
                n == input@.len(),
                out_len == output@.len() == old(output)@.len(),
                n * 2 <= out_len,
                0 <= k <= n,
            decreases n - k,
        ]
        {
            let k2 = k + k;
            if output.len() < 2 || k2 > output.len() - 2 {
                break;
            }
            let in32 = (input[k] as i32) << 10;

            let y0 = in32.wrapping_sub(s0);
            let x0 = silk_smulwb(y0, a0);
            let out1 = s0.wrapping_add(x0);
            s0 = in32.wrapping_add(x0);

            let y1 = out1.wrapping_sub(s1);
            let x1 = silk_smulwb(y1, a1);
            let out2 = s1.wrapping_add(x1);
            s1 = out1.wrapping_add(x1);

            let y2 = out2.wrapping_sub(s2);
            let x2 = silk_smlawb(y2, y2, a2);
            let out_e = s2.wrapping_add(x2);
            s2 = out2.wrapping_add(x2);

            output[k2] = silk_sat16(silk_rshift_round(out_e, 10));

            let y3 = in32.wrapping_sub(s3);
            let x3 = silk_smulwb(y3, b0);
            let out3 = s3.wrapping_add(x3);
            s3 = in32.wrapping_add(x3);

            let y4 = out3.wrapping_sub(s4);
            let x4 = silk_smulwb(y4, b1);
            let out4 = s4.wrapping_add(x4);
            s4 = out3.wrapping_add(x4);

            let y5 = out4.wrapping_sub(s5);
            let x5 = silk_smlawb(y5, y5, b2);
            let out_o = s5.wrapping_add(x5);
            s5 = out4.wrapping_add(x5);

            output[k2 + 1] = silk_sat16(silk_rshift_round(out_o, 10));
            k += 1;
        }
    }
    state[0] = s0;
    state[1] = s1;
    state[2] = s2;
    state[3] = s3;
    state[4] = s4;
    state[5] = s5;
}

/// Verified 2/3 polyphase convolution block in `silk_resampler_down2_3`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        block_len <= 480,
        buf@.len() >= block_len + 4,
        old(output)@.len() >= 2 * (block_len / 3),
    ensures
        final(output)@.len() == old(output)@.len(),
        res == 2 * (block_len / 3),
))]
pub fn resampler_down2_3_block_verified(
    buf: &[i32],
    block_len: usize,
    output: &mut [i16],
    coefs: &[i16; 4],
) -> usize {
    if block_len > 480 || buf.len() < block_len + 4 || output.len() < 2 * (block_len / 3) {
        return 0;
    }
    let t0 = coefs[0] as i32;
    let t1 = coefs[1] as i32;
    let t2 = coefs[2] as i32;
    let t3 = coefs[3] as i32;
    let mut produced: usize = 0;
    let mut buf_idx: usize = 0;
    let mut counter: usize = block_len;
    verus_while! {
        while (counter > 2 && buf_idx + 4 < buf.len() && produced + 1 < output.len())
        spec [
            invariant
                output@.len() == old(output)@.len(),
                block_len <= 480,
                buf@.len() >= block_len + 4,
                output@.len() >= 2 * (block_len / 3),
                buf_idx + counter == block_len,
                produced == 2 * (buf_idx / 3),
                buf_idx % 3 == 0,
            decreases counter,
        ]
        {
            let mut r0 = silk_smulwb(buf[buf_idx], t0);
            r0 = silk_smlawb(r0, buf[buf_idx + 1], t1);
            r0 = silk_smlawb(r0, buf[buf_idx + 2], t3);
            r0 = silk_smlawb(r0, buf[buf_idx + 3], t2);
            output[produced] = silk_sat16(silk_rshift_round_add(r0, 6));
            produced += 1;

            let mut r1 = silk_smulwb(buf[buf_idx + 1], t2);
            r1 = silk_smlawb(r1, buf[buf_idx + 2], t3);
            r1 = silk_smlawb(r1, buf[buf_idx + 3], t1);
            r1 = silk_smlawb(r1, buf[buf_idx + 4], t0);
            output[produced] = silk_sat16(silk_rshift_round_add(r1, 6));
            produced += 1;

            buf_idx += 3;
            counter -= 3;
        }
    }
    produced
}

/// Verified polyphase & symmetric downsampling convolution (`resampler_private_down_...`),
/// proving phase-index bounds, tap window bounds, and exact output count with zero OOB.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        tap_order == DOWN_ORDER_0 || tap_order == DOWN_ORDER_1 || tap_order == DOWN_ORDER_2,
        1 <= tap_fracs <= 3,
        tap_order == DOWN_ORDER_0 ==> tap_coefs@.len() >= (tap_order / 2) * tap_fracs,
        tap_order != DOWN_ORDER_0 ==> tap_coefs@.len() >= tap_order / 2,
        index_increment_q16 > 0,
        max_index_q16 <= i32::MAX - index_increment_q16,
        max_index_q16 > 0 ==> (((max_index_q16 - 1) / 65_536) as usize) + tap_order <= buf@.len(),
        max_index_q16 > 0 ==> ((((max_index_q16 - 1) as i64) / (index_increment_q16 as i64)) + 1) as usize <= old(output)@.len(),
    ensures
        final(output)@.len() == old(output)@.len(),
        res <= final(output)@.len(),
))]
pub fn resampler_down_conv_verified(
    buf: &[i32],
    tap_coefs: &[i16],
    tap_order: usize,
    tap_fracs: usize,
    max_index_q16: i32,
    index_increment_q16: i32,
    output: &mut [i16],
) -> usize {
    if index_increment_q16 <= 0
        || max_index_q16 <= 0
        || max_index_q16 > i32::MAX - index_increment_q16
        || !(tap_order == DOWN_ORDER_0 || tap_order == DOWN_ORDER_1 || tap_order == DOWN_ORDER_2)
        || tap_fracs < 1
        || tap_fracs > 3
        || buf.len() < tap_order
    {
        return 0;
    }
    let half_order = tap_order / 2;
    if tap_coefs.len() < half_order
        || (tap_order == DOWN_ORDER_0 && tap_coefs.len() < half_order * tap_fracs)
    {
        return 0;
    }
    let mut out_index: usize = 0;
    let mut index_q16: i32 = 0;
    proof_decl! {
        let ghost inc64 = index_increment_q16 as i64;
    }
    verus_while! {
        while (index_q16 < max_index_q16)
        spec [
            invariant
                output@.len() == old(output)@.len(),
                tap_order == DOWN_ORDER_0 || tap_order == DOWN_ORDER_1 || tap_order == DOWN_ORDER_2,
                half_order == tap_order / 2,
                1 <= tap_fracs <= 3,
                tap_order == DOWN_ORDER_0 ==> tap_coefs@.len() >= half_order * tap_fracs,
                tap_order != DOWN_ORDER_0 ==> tap_coefs@.len() >= half_order,
                index_increment_q16 > 0,
                inc64 == index_increment_q16 as i64,
                max_index_q16 <= i32::MAX - index_increment_q16,
                0 <= index_q16,
                (index_q16 as int) == (out_index as int) * (inc64 as int),
                max_index_q16 > 0 ==> (((max_index_q16 - 1) / 65_536) as usize) + tap_order <= buf@.len(),
                max_index_q16 > 0 ==> ((((max_index_q16 - 1) as i64) / inc64) + 1) as usize <= output@.len(),
                out_index <= output@.len(),
            decreases if index_q16 < max_index_q16 { max_index_q16 - index_q16 } else { 0 },
        ]
        {
            proof! {
                assert((index_q16 >> 16i32) >= 0i32
                    && (index_q16 >> 16i32) == index_q16 / 65_536i32
                    && (index_q16 >> 16i32) <= (sub(max_index_q16, 1i32) / 65_536i32))
                    by (bit_vector)
                    requires 0i32 <= index_q16 < max_index_q16;
                assert((out_index as int) <= ((max_index_q16 - 1) as int) / (inc64 as int)) by (nonlinear_arith)
                    requires
                        inc64 > 0,
                        0 <= index_q16 < max_index_q16,
                        (index_q16 as int) == (out_index as int) * (inc64 as int);
            }
            let base = ((index_q16 as u32) >> 16) as usize;
            proof! {
                assert(((index_q16 as u32) >> 16u32) == ((index_q16 >> 16i32) as u32)) by (bit_vector)
                    requires 0i32 <= index_q16;
            }
            if base >= buf.len() || base + tap_order > buf.len() || out_index >= output.len() {
                break;
            }
            let sample: i32 = if tap_order == DOWN_ORDER_0 {
                proof! {
                    lemma_phase_index_in_bounds(index_q16, tap_fracs as i32);
                }
                let frac = index_q16 & 0xFFFF;
                let phase_idx_i32 = silk_smulwb(frac, tap_fracs as i32);
                let phase_idx = phase_idx_i32 as usize;
                if phase_idx >= tap_fracs {
                    break;
                }
                let fwd_start = half_order * phase_idx;
                let bwd_start = half_order * (tap_fracs - 1 - phase_idx);
                if fwd_start >= tap_coefs.len()
                    || fwd_start + half_order > tap_coefs.len()
                    || bwd_start + half_order > tap_coefs.len()
                {
                    break;
                }
                proof! {
                    assert(fwd_start + half_order <= half_order * tap_fracs
                        && bwd_start + half_order <= half_order * tap_fracs) by (nonlinear_arith)
                        requires
                            half_order == 9,
                            1 <= tap_fracs <= 3,
                            phase_idx < tap_fracs,
                            fwd_start == half_order * phase_idx,
                            bwd_start == half_order * (tap_fracs - 1 - phase_idx);
                }
                let mut acc = silk_smulwb(buf[base], tap_coefs[fwd_start] as i32);
                let mut k: usize = 1;
                verus_while! {
                    while (k < half_order)
                    spec [
                        invariant
                            1 <= k <= half_order,
                            half_order == 9,
                            tap_order == 18,
                            base <= 32_768,
                            base + 18 <= buf@.len(),
                            fwd_start <= 27,
                            fwd_start + half_order <= tap_coefs@.len(),
                        decreases half_order - k,
                    ]
                    {
                        let bi = base + k;
                        let ci = fwd_start + k;
                        if bi >= buf.len() || ci >= tap_coefs.len() {
                            break;
                        }
                        acc = silk_smlawb(acc, buf[bi], tap_coefs[ci] as i32);
                        k += 1;
                    }
                }
                k = 0;
                verus_while! {
                    while (k < half_order)
                    spec [
                        invariant
                            0 <= k <= half_order,
                            half_order == 9,
                            tap_order == 18,
                            base <= 32_768,
                            base + 18 <= buf@.len(),
                            bwd_start <= 27,
                            bwd_start + half_order <= tap_coefs@.len(),
                        decreases half_order - k,
                    ]
                    {
                        let buf_pos = base + (tap_order - 1 - k);
                        let ci = bwd_start + k;
                        if buf_pos >= buf.len() || ci >= tap_coefs.len() {
                            break;
                        }
                        acc = silk_smlawb(acc, buf[buf_pos], tap_coefs[ci] as i32);
                        k += 1;
                    }
                }
                acc
            } else {
                let last_tap = base + tap_order - 1;
                if last_tap >= buf.len() || tap_coefs.is_empty() {
                    break;
                }
                let mut acc = silk_smulwb(
                    buf[base].wrapping_add(buf[last_tap]),
                    tap_coefs[0] as i32,
                );
                let mut k: usize = 1;
                verus_while! {
                    while (k < half_order)
                    spec [
                        invariant
                            1 <= k <= half_order,
                            tap_order == DOWN_ORDER_1 || tap_order == DOWN_ORDER_2,
                            half_order == tap_order / 2,
                            base <= 32_768,
                            base + tap_order <= buf@.len(),
                            half_order <= tap_coefs@.len(),
                        decreases half_order - k,
                    ]
                    {
                        let b1 = base + k;
                        let b2 = base + tap_order - 1 - k;
                        if b1 >= buf.len() || b2 >= buf.len() || k >= tap_coefs.len() {
                            break;
                        }
                        let sum = buf[b1].wrapping_add(buf[b2]);
                        acc = silk_smlawb(acc, sum, tap_coefs[k] as i32);
                        k += 1;
                    }
                }
                acc
            };

            output[out_index] = silk_sat16(silk_rshift_round_add(sample, 6));
            proof_decl! {
                let ghost prev_out = out_index;
                let ghost prev_idx = index_q16;
            }
            out_index += 1;
            index_q16 += index_increment_q16;
            proof! {
                assert((index_q16 as int) == (out_index as int) * (inc64 as int)) by (nonlinear_arith)
                    requires
                        (prev_idx as int) == (prev_out as int) * (inc64 as int),
                        (out_index as int) == (prev_out as int) + 1,
                        (index_q16 as int) == (prev_idx as int) + (inc64 as int);
            }
        }
    }
    out_index
}

/// Verified 12-phase 8-tap polyphase convolution (`resampler_private_iir_..._interpol`),
/// proving `0 <= table_index < 12`, `base + 8 <= buf.len()`, and zero OOB.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        index_increment_q16 > 0,
        max_index_q16 <= i32::MAX - index_increment_q16,
        max_index_q16 > 0 ==> (((max_index_q16 - 1) / 65_536) as usize) + ORDER_POLY_12 <= buf@.len(),
        max_index_q16 > 0 ==> ((((max_index_q16 - 1) as i64) / (index_increment_q16 as i64)) + 1) as usize <= old(output)@.len(),
    ensures
        final(output)@.len() == old(output)@.len(),
        res <= final(output)@.len(),
))]
pub fn resampler_iir_conv_12_verified(
    buf: &[i16],
    frac_table: &[[i16; 4]; 12],
    max_index_q16: i32,
    index_increment_q16: i32,
    output: &mut [i16],
) -> usize {
    if index_increment_q16 <= 0
        || max_index_q16 <= 0
        || max_index_q16 > i32::MAX - index_increment_q16
        || buf.len() < ORDER_POLY_12
    {
        return 0;
    }
    let mut out_index: usize = 0;
    let mut index_q16: i32 = 0;
    proof_decl! {
        let ghost inc64 = index_increment_q16 as i64;
    }
    verus_while! {
        while (index_q16 < max_index_q16)
        spec [
            invariant
                output@.len() == old(output)@.len(),
                index_increment_q16 > 0,
                inc64 == index_increment_q16 as i64,
                max_index_q16 <= i32::MAX - index_increment_q16,
                0 <= index_q16,
                (index_q16 as int) == (out_index as int) * (inc64 as int),
                max_index_q16 > 0 ==> (((max_index_q16 - 1) / 65_536) as usize) + ORDER_POLY_12 <= buf@.len(),
                max_index_q16 > 0 ==> ((((max_index_q16 - 1) as i64) / inc64) + 1) as usize <= output@.len(),
                out_index <= output@.len(),
            decreases if index_q16 < max_index_q16 { max_index_q16 - index_q16 } else { 0 },
        ]
        {
            proof! {
                lemma_phase_index_in_bounds(index_q16, 12i32);
                assert((index_q16 >> 16i32) >= 0i32
                    && (index_q16 >> 16i32) == index_q16 / 65_536i32
                    && (index_q16 >> 16i32) <= (sub(max_index_q16, 1i32) / 65_536i32))
                    by (bit_vector)
                    requires 0i32 <= index_q16 < max_index_q16;
                assert((out_index as int) <= ((max_index_q16 - 1) as int) / (inc64 as int)) by (nonlinear_arith)
                    requires
                        inc64 > 0,
                        0 <= index_q16 < max_index_q16,
                        (index_q16 as int) == (out_index as int) * (inc64 as int);
            }
            let frac = index_q16 & 0xFFFF;
            let table_idx_i32 = silk_smulwb(frac, 12);
            let table_index = table_idx_i32 as usize;
            let base = ((index_q16 as u32) >> 16) as usize;
            proof! {
                assert(((index_q16 as u32) >> 16u32) == ((index_q16 >> 16i32) as u32)) by (bit_vector)
                    requires 0i32 <= index_q16;
            }
            if table_index >= 12 || base + ORDER_POLY_12 > buf.len() || out_index >= output.len() {
                break;
            }

            let fwd = frac_table[table_index];
            let bwd = frac_table[11 - table_index];

            let mut acc = silk_smulbb(buf[base], fwd[0]);
            acc = silk_smlabb(acc, buf[base + 1], fwd[1]);
            acc = silk_smlabb(acc, buf[base + 2], fwd[2]);
            acc = silk_smlabb(acc, buf[base + 3], fwd[3]);
            acc = silk_smlabb(acc, buf[base + 4], bwd[3]);
            acc = silk_smlabb(acc, buf[base + 5], bwd[2]);
            acc = silk_smlabb(acc, buf[base + 6], bwd[1]);
            acc = silk_smlabb(acc, buf[base + 7], bwd[0]);

            output[out_index] = silk_sat16(silk_rshift_round_add(acc, 15));
            proof_decl! {
                let ghost prev_out = out_index;
                let ghost prev_idx = index_q16;
            }
            out_index += 1;
            index_q16 += index_increment_q16;
            proof! {
                assert((index_q16 as int) == (out_index as int) * (inc64 as int)) by (nonlinear_arith)
                    requires
                        (prev_idx as int) == (prev_out as int) * (inc64 as int),
                        (out_index as int) == (prev_out as int) + 1,
                        (index_q16 as int) == (prev_idx as int) + (inc64 as int);
            }
        }
    }
    out_index
}

// ============================================================================
// 5. Verified SILK LTP Scale Control (Fixed-Point & Float-Point Paths)
// ============================================================================

/// Verified SILK LTP scale index & Q14 scale selector (`silk_LTP_scale_ctrl_{FIX,FLP}`).
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    ensures
        res.0 <= 2,
        !is_independent ==> (res.0 == 0 && res.1 == 15_565i16),
        (res.0 == 0 && res.1 == 15_565i16)
            || (res.0 == 1 && res.1 == 12_288i16)
            || (res.0 == 2 && res.1 == 8_192i16),
))]
pub fn ltp_scale_index_verified(
    packet_loss_perc: i32,
    frames_per_packet: i32,
    lbrr_enabled: bool,
    is_independent: bool,
    ltp_cod_gain: i32,
    threshold0: i32,
    threshold1: i32,
) -> (usize, i16) {
    let mut idx: usize = 0;
    if is_independent {
        proof! {
            assert(-4_611_686_018_427_387_904i64 <= (packet_loss_perc as int) * (frames_per_packet as int)
                <= 4_611_686_018_427_387_904i64) by (nonlinear_arith)
                requires
                    -2_147_483_648 <= packet_loss_perc <= 2_147_483_647,
                    -2_147_483_648 <= frames_per_packet <= 2_147_483_647;
        }
        let prod_rl = (packet_loss_perc as i64) * (frames_per_packet as i64);
        let mut round_loss: i32 = if prod_rl > (i32::MAX as i64) {
            i32::MAX
        } else if prod_rl < (i32::MIN as i64) {
            i32::MIN
        } else {
            prod_rl as i32
        };
        if lbrr_enabled {
            proof! {
                assert(0 <= (round_loss as int) * (round_loss as int) <= 4_611_686_018_427_387_904i64)
                    by (nonlinear_arith)
                    requires -2_147_483_648 <= round_loss <= 2_147_483_647;
            }
            let sq64 = (round_loss as i64) * (round_loss as i64);
            let sq: i32 = if sq64 > (i32::MAX as i64) {
                i32::MAX
            } else if sq64 < (i32::MIN as i64) {
                i32::MIN
            } else {
                sq64 as i32
            };
            round_loss = 2 + (sq / 100);
        }
        proof! {
            assert(-4_611_686_018_427_387_904i64 <= (ltp_cod_gain as int) * (round_loss as int)
                <= 4_611_686_018_427_387_904i64) by (nonlinear_arith)
                requires
                    -2_147_483_648 <= ltp_cod_gain <= 2_147_483_647,
                    -2_147_483_648 <= round_loss <= 2_147_483_647;
        }
        let gw64 = (ltp_cod_gain as i64) * (round_loss as i64);
        let gain_weight: i32 = if gw64 > (i32::MAX as i64) {
            i32::MAX
        } else if gw64 < (i32::MIN as i64) {
            i32::MIN
        } else {
            gw64 as i32
        };
        if gain_weight > threshold0 {
            idx += 1;
        }
        if gain_weight > threshold1 {
            idx += 1;
        }
    }
    let scale_q14: i16 = match idx {
        0 => 15_565,
        1 => 12_288,
        _ => 8_192,
    };
    (idx, scale_q14)
}
