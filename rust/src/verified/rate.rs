//! Verified CELT bit allocation (`clt_compute_allocation` / `interp_bits2pulses`),
//! pulse-table search (`get_pulses`, `bits2pulses`, `pulses2bits`), and
//! `bitexact_cos` / `bitexact_log2tan` domain invariants (Option R1 Q1).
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
pub const BITRES: u32 = 3;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MAX_PSEUDO: i32 = 40;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const LOG_MAX_PSEUDO: usize = 6;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const CELT_MAX_PULSES: i32 = 128;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MAX_FINE_BITS: i32 = 8;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const FINE_OFFSET: i32 = 21;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MAX_ALLOC_BANDS: usize = 23;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const ALLOC_STEPS: u32 = 6;

/// Reserved bit budget computed at the start of `clt_compute_allocation`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReservedBudget {
    pub total: i32,
    pub skip_rsv: i32,
    pub intensity_rsv: i32,
    pub dual_stereo_rsv: i32,
}

/// Per-band remaining budget evaluation during the top-down skip loop.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BandSkipBudget {
    pub denom: i32,
    pub band_bits: i32,
    pub thresh_j: i32,
}

verus! {

/// Exact `LOG2_FRAC_TABLE[0..24]` from `celt/rate.c`.
pub open spec fn spec_log2_frac_table(idx: int) -> int {
    if idx <= 0 { 0 }
    else if idx == 1 { 8 }
    else if idx == 2 { 13 }
    else if idx == 3 { 16 }
    else if idx == 4 { 19 }
    else if idx == 5 { 21 }
    else if idx == 6 { 23 }
    else if idx == 7 { 24 }
    else if idx == 8 { 26 }
    else if idx == 9 { 27 }
    else if idx == 10 { 28 }
    else if idx == 11 { 29 }
    else if idx == 12 { 30 }
    else if idx == 13 { 31 }
    else if idx == 14 { 32 }
    else if idx == 15 { 32 }
    else if idx == 16 { 33 }
    else if idx == 17 { 34 }
    else if idx == 18 { 34 }
    else if idx == 19 { 35 }
    else if idx == 20 { 36 }
    else if idx == 21 { 36 }
    else if idx == 22 { 37 }
    else { 37 }
}

/// Sum of `s[lo..hi]` as an unbounded mathematical integer.
pub open spec fn spec_sum_i32(s: Seq<i32>, lo: int, hi: int) -> int
    decreases if hi > lo { hi - lo } else { 0 },
{
    if hi <= lo {
        0
    } else {
        (s[lo] as int) + spec_sum_i32(s, lo + 1, hi)
    }
}

/// Pure mathematical `frac_mul16(a, b) = (16384 + a * b) >> 15` (floor division by 32768).
pub open spec fn spec_frac_mul16(a: int, b: int) -> int {
    (16_384 + a * b) / 32_768
}

/// Exact polynomial core of `bitexact_cos` on `tmp = (4096 + x^2) >> 13`.
pub open spec fn spec_bitexact_cos_poly(t: int) -> int {
    let h1 = spec_frac_mul16(-626, t);
    let h2 = spec_frac_mul16(t, 8_277 + h1);
    let h3 = spec_frac_mul16(t, -7_651 + h2);
    (32_767 - t) + h3
}

/// Exact `bitexact_cos(x)` specification (including intentional `i16` wrap at `|x| <= 63`).
pub open spec fn spec_bitexact_cos(x: i16) -> i16 {
    let xi: int = x as int;
    let tmp: int = (4_096 + xi * xi) / 8_192;
    let x2: int = spec_bitexact_cos_poly(tmp);
    ((1 + x2) as i32) as i16
}

/// Exact integer binary logarithm for `1 <= v <= 32767` (`1..=15`).
pub open spec fn spec_ilog_u15(v: nat) -> nat
    decreases v,
{
    if v == 0 { 0 } else { 1 + spec_ilog_u15(v / 2) }
}

/// Exact `P(vn) = frac_mul16(vn, frac_mul16(vn, -2597) + 7932)` term of `bitexact_log2tan`.
pub open spec fn spec_log2tan_poly(vn: int) -> int {
    spec_frac_mul16(vn, spec_frac_mul16(vn, -2_597) + 7_932)
}

/// Exact `bitexact_log2tan(isin, icos)` specification on `1 <= isin, icos <= 32_767`.
pub open spec fn spec_bitexact_log2tan(isin: int, icos: int) -> int {
    let lc = spec_ilog_u15(icos as nat) as int;
    let ls = spec_ilog_u15(isin as nat) as int;
    let sc = (15 - lc) as nat;
    let ss = (15 - ls) as nat;
    let icos_n = icos * (spec_pow2_small(sc) as int);
    let isin_n = isin * (spec_pow2_small(ss) as int);
    (ls - lc) * 2048 + spec_log2tan_poly(isin_n) - spec_log2tan_poly(icos_n)
}

pub open spec fn spec_pow2_small(n: nat) -> nat
    decreases n,
{
    if n == 0 { 1 } else { 2 * spec_pow2_small((n - 1) as nat) }
}

/// Proof helper: `LOG2_FRAC_TABLE` is monotonically non-decreasing in `[0, 37]`.
pub proof fn lemma_log2_frac_table_mono(a: int, b: int)
    requires
        0 <= a <= b <= 23,
    ensures
        0 <= spec_log2_frac_table(a) <= spec_log2_frac_table(b) <= 37,
{
}

/// Proof helper: `spec_sum_i32` frame lemma on unchanged slices.
pub proof fn lemma_sum_i32_frame(s1: Seq<i32>, s2: Seq<i32>, lo: int, hi: int)
    requires
        0 <= lo <= hi <= s1.len(),
        hi <= s2.len(),
        forall|k: int| lo <= k < hi ==> s1[k] == s2[k],
    ensures
        spec_sum_i32(s1, lo, hi) == spec_sum_i32(s2, lo, hi),
    decreases if hi > lo { hi - lo } else { 0 },
{
    if lo < hi {
        lemma_sum_i32_frame(s1, s2, lo + 1, hi);
    }
}

/// Proof helper: `spec_sum_i32` split at `mid`.
pub proof fn lemma_sum_i32_split(s: Seq<i32>, lo: int, mid: int, hi: int)
    requires
        0 <= lo <= mid <= hi <= s.len(),
    ensures
        spec_sum_i32(s, lo, hi) == spec_sum_i32(s, lo, mid) + spec_sum_i32(s, mid, hi),
    decreases mid - lo,
{
    if lo < mid {
        lemma_sum_i32_split(s, lo + 1, mid, hi);
    }
}

/// Proof helper: `per_coeff * band_width + rem <= left` ALWAYS holds in the skip loop,
/// proving `band_bits <= bits_j + (total - psum)` and preserving `psum <= total` inductively!
pub proof fn lemma_skip_budget_allocation_bound(
    left: int,
    denom: int,
    band_width: int,
    prefix_width: int,
)
    requires
        left >= 0,
        denom >= 1,
        1 <= band_width <= denom,
        prefix_width == denom - band_width,
    ensures
        ({
            let per_coeff = left / denom;
            let left_rem = left - denom * per_coeff;
            let rem = if left_rem > prefix_width { left_rem - prefix_width } else { 0 };
            0 <= per_coeff
                && 0 <= left_rem < denom
                && 0 <= rem < band_width
                && per_coeff * band_width + rem <= left
        }),
{
    let per_coeff = left / denom;
    let left_rem = left - denom * per_coeff;
    assert(0 <= per_coeff && 0 <= left_rem < denom) by (nonlinear_arith)
        requires left >= 0, denom >= 1, per_coeff == left / denom, left_rem == left - denom * per_coeff;
    if left_rem > prefix_width {
        let rem = left_rem - prefix_width;
        assert(per_coeff * band_width + rem <= left) by (nonlinear_arith)
            requires
                per_coeff >= 0,
                1 <= band_width <= denom,
                prefix_width == denom - band_width,
                left_rem == left - denom * per_coeff,
                rem == left_rem - prefix_width;
    } else {
        assert(per_coeff * band_width <= left) by (nonlinear_arith)
            requires
                per_coeff >= 0,
                1 <= band_width <= denom,
                left_rem == left - denom * per_coeff,
                left_rem >= 0;
    }
}

/// Proof helper: exact `bitexact_cos` polynomial monotonicity `g(t + 1) <= g(t)` on `1 <= t <= 32_763`.
pub proof fn lemma_bitexact_cos_poly_step_monotone(t: int)
    requires
        1 <= t <= 32_763,
    ensures
        spec_bitexact_cos_poly(t + 1) <= spec_bitexact_cos_poly(t),
{
    let h1_a = spec_frac_mul16(-626, t);
    let h1_b = spec_frac_mul16(-626, t + 1);
    assert(
        -626 <= h1_b <= h1_a <= 0
            && 32_768 * h1_a <= 16_384 - 626 * t
            && 32_768 * h1_b <= 16_384 - 626 * (t + 1)
    ) by (nonlinear_arith)
        requires
            1 <= t <= 32_763,
            h1_a == (16_384 + (-626) * t) / 32_768,
            h1_b == (16_384 + (-626) * (t + 1)) / 32_768;

    let d1_a = 8_277 + h1_a;
    let d1_b = 8_277 + h1_b;
    let h2_a = spec_frac_mul16(t, d1_a);
    let h2_b = spec_frac_mul16(t + 1, d1_b);
    assert(0 <= h2_a <= 7_650 && 0 <= h2_b <= 7_650 && h2_b - h2_a <= 1) by (nonlinear_arith)
        requires
            1 <= t <= 32_763,
            -626 <= h1_b <= h1_a <= 0,
            32_768 * h1_a <= 16_384 - 626 * t,
            32_768 * h1_b <= 16_384 - 626 * (t + 1),
            d1_a == 8_277 + h1_a,
            d1_b == 8_277 + h1_b,
            h2_a == (16_384 + t * d1_a) / 32_768,
            h2_b == (16_384 + (t + 1) * d1_b) / 32_768;

    let c_a = -7_651 + h2_a;
    let c_b = -7_651 + h2_b;
    let h3_a = spec_frac_mul16(t, c_a);
    let h3_b = spec_frac_mul16(t + 1, c_b);
    assert(h3_b - h3_a <= 1) by (nonlinear_arith)
        requires
            1 <= t <= 32_763,
            -7_651 <= c_a <= -1,
            -7_651 <= c_b <= -1,
            c_b - c_a <= 1,
            h3_a == (16_384 + t * c_a) / 32_768,
            h3_b == (16_384 + (t + 1) * c_b) / 32_768;
}

/// Proof: `spec_bitexact_cos_poly` is monotonically non-increasing across `1 <= t1 <= t2 <= 32_764`.
pub proof fn lemma_bitexact_cos_poly_monotone(t1: int, t2: int)
    requires
        1 <= t1 <= t2 <= 32_764,
    ensures
        spec_bitexact_cos_poly(t2) <= spec_bitexact_cos_poly(t1),
    decreases t2 - t1,
{
    if t1 < t2 {
        lemma_bitexact_cos_poly_step_monotone(t1);
        lemma_bitexact_cos_poly_monotone(t1 + 1, t2);
    }
}

/// Exact anchor values of `spec_bitexact_cos_poly` & bounds on `[1, 32764]` and CELT `[1, 32513]`.
pub proof fn lemma_bitexact_cos_poly_bounds(t: int)
    requires
        1 <= t <= 32_764,
    ensures
        spec_bitexact_cos_poly(1) == 32_766,
        spec_bitexact_cos_poly(32_513) == 199,
        spec_bitexact_cos_poly(32_764) == 2,
        2 <= spec_bitexact_cos_poly(t) <= 32_766,
        t <= 32_513 ==> 199 <= spec_bitexact_cos_poly(t) <= 32_766,
{
    assert(spec_bitexact_cos_poly(1) == 32_766) by (compute_only);
    assert(spec_bitexact_cos_poly(32_513) == 199) by (compute_only);
    assert(spec_bitexact_cos_poly(32_764) == 2) by (compute_only);
    lemma_bitexact_cos_poly_monotone(1, t);
    lemma_bitexact_cos_poly_monotone(t, 32_764);
    if t <= 32_513 {
        lemma_bitexact_cos_poly_monotone(t, 32_513);
    }
}

/// Theorem: `bitexact_cos` even symmetry, monotonicity, exact anchors, and positive range bounds.
pub proof fn theorem_bitexact_cos_properties(x1: i16, x2: i16)
    requires
        64 <= x1 <= x2 <= 16_383,
    ensures
        spec_bitexact_cos((-x1) as i16) == spec_bitexact_cos(x1),
        spec_bitexact_cos(x1) >= spec_bitexact_cos(x2),
        3 <= spec_bitexact_cos(x1) <= 32_767,
        3 <= spec_bitexact_cos(x2) <= 32_767,
        x2 <= 16_320 ==> 200 <= spec_bitexact_cos(x2) <= 32_767,
        spec_bitexact_cos(0) == -32_768,
        spec_bitexact_cos(64) == 32_767,
        spec_bitexact_cos(8_192) == 23_171,
        spec_bitexact_cos(16_320) == 200,
        spec_bitexact_cos(16_383) == 3,
{
    let t1: int = (4_096 + (x1 as int) * (x1 as int)) / 8_192;
    let t2: int = (4_096 + (x2 as int) * (x2 as int)) / 8_192;
    assert(1 <= t1 <= t2 <= 32_764 && (x2 <= 16_320 ==> t2 <= 32_513)) by (nonlinear_arith)
        requires
            64 <= x1 <= x2 <= 16_383,
            t1 == (4_096 + (x1 as int) * (x1 as int)) / 8_192,
            t2 == (4_096 + (x2 as int) * (x2 as int)) / 8_192;
    lemma_bitexact_cos_poly_bounds(t1);
    lemma_bitexact_cos_poly_bounds(t2);
    lemma_bitexact_cos_poly_monotone(t1, t2);
    assert(((-x1) as int) * ((-x1) as int) == (x1 as int) * (x1 as int)) by (nonlinear_arith);
    assert(spec_bitexact_cos_poly(0) == 32_767) by (compute_only);
    assert((32_768i32 as i16) == -32_768i16) by (bit_vector);
    assert(spec_bitexact_cos(64) == 32_767) by (compute_only);
    assert(spec_bitexact_cos(8_192) == 23_171) by (compute_only);
    assert(spec_bitexact_cos(16_320) == 200) by (compute_only);
    assert(spec_bitexact_cos(16_383) == 3) by (compute_only);
}

/// Proof: tight bounds `3_317 <= P(vn) <= 5_335` on normalized `vn in 16_384..=32_767`.
pub proof fn lemma_log2tan_poly_bounds(vn: int)
    requires
        16_384 <= vn <= 32_767,
    ensures
        3_317 <= spec_log2tan_poly(vn) <= 5_335,
{
    let inner = spec_frac_mul16(vn, -2_597);
    let q = inner + 7_932;
    let p = spec_frac_mul16(vn, q);
    // Note: q(vn) = 7932 - floor((2597*vn - 16384)/32768) is linearly decreasing in vn;
    // quadratic vn * (7932 - 2597*vn/32768) has vertex around vn = 50000 > 32767,
    // so it is strictly increasing on [16384, 32767]: min at 16384 (~3317), max at 32767 (~5335)!
    assert(-2_597 <= inner <= -1_298 && 5_335 <= q <= 6_634) by (nonlinear_arith)
        requires
            16_384 <= vn <= 32_767,
            inner == (16_384 + vn * (-2_597)) / 32_768,
            q == inner + 7_932;
    assert(32_768 * inner <= 16_384 - 2_597 * vn && 16_384 - 2_597 * vn < 32_768 * (inner + 1))
        by (nonlinear_arith)
        requires inner == (16_384 + vn * (-2_597)) / 32_768;
    // Lower bound: vn * (7932 + inner) >= vn * (7932 - (2597*vn + 16384)/32768)
    // = (259_915_776*vn - 2597*vn^2 - 16384*vn) / 32768.
    // On [16384, 32767], f(vn) = 259_899_392*vn - 2597*vn^2 is concave, so min is at endpoints!
    assert(3_317 <= p <= 5_335) by (nonlinear_arith)
        requires
            16_384 <= vn <= 32_767,
            32_768 * inner <= 16_384 - 2_597 * vn,
            16_384 - 2_597 * vn < 32_768 * (inner + 1),
            q == inner + 7_932,
            p == (16_384 + vn * q) / 32_768;
}

/// Bit-vector proof for `ec_ilog_u15` on `1 <= v <= 32_767`.
pub proof fn lemma_ilog_u15_bv(v: i32)
    requires
        1i32 <= v <= 32_767i32,
    ensures
        ({
            let vu: u32 = v as u32;
            let r0: u32 = 1u32;
            let m2: u32 = if (vu & 0xFF00u32) != 0 { 8 } else { 0 };
            let v2: u32 = vu >> m2;
            let r2: u32 = r0 | m2;
            let m3: u32 = if (v2 & 0xF0u32) != 0 { 4 } else { 0 };
            let v3: u32 = v2 >> m3;
            let r3: u32 = r2 | m3;
            let m4: u32 = if (v3 & 0xCu32) != 0 { 2 } else { 0 };
            let v4: u32 = v3 >> m4;
            let r4: u32 = r3 | m4;
            let ret: u32 = add(r4, if (v4 & 0x2u32) != 0 { 1u32 } else { 0u32 });
            let shift: u32 = sub(15u32, ret);
            let shifted: i32 = v << shift;
            1u32 <= ret <= 15u32
                && vu >= (1u32 << sub(ret, 1u32))
                && vu < (1u32 << ret)
                && 16_384i32 <= shifted <= 32_767i32
                && 16_384u32 <= (vu << shift) <= 32_767u32
                && (v >= 200i32 ==> ret >= 8u32)
        }),
{
    assert({
        let vu: u32 = v as u32;
        let r0: u32 = 1u32;
        let m2: u32 = if (vu & 0xFF00u32) != 0 { 8 } else { 0 };
        let v2: u32 = vu >> m2;
        let r2: u32 = r0 | m2;
        let m3: u32 = if (v2 & 0xF0u32) != 0 { 4 } else { 0 };
        let v3: u32 = v2 >> m3;
        let r3: u32 = r2 | m3;
        let m4: u32 = if (v3 & 0xCu32) != 0 { 2 } else { 0 };
        let v4: u32 = v3 >> m4;
        let r4: u32 = r3 | m4;
        let ret: u32 = add(r4, if (v4 & 0x2u32) != 0 { 1u32 } else { 0u32 });
        let shift: u32 = sub(15u32, ret);
        let shifted: i32 = v << shift;
        1u32 <= ret <= 15u32
            && vu >= (1u32 << sub(ret, 1u32))
            && vu < (1u32 << ret)
            && 16_384i32 <= shifted <= 32_767i32
            && 16_384u32 <= (vu << shift) <= 32_767u32
            && (v >= 200i32 ==> ret >= 8u32)
    }) by (bit_vector)
        requires
            1i32 <= v <= 32_767i32;
}

/// Proof: `spec_ilog_u15` uniqueness against `2^(l-1) <= v < 2^l`.
pub proof fn lemma_ilog_u15_unique(v: u32, l: u32)
    requires
        1u32 <= l <= 15u32,
        v >= (1u32 << sub(l, 1u32)),
        v < (1u32 << l),
    ensures
        l as nat == spec_ilog_u15(v as nat),
        ((v << sub(15u32, l)) as int) == (v as int) * (spec_pow2_small((15u32 - l) as nat) as int),
    decreases l,
{
    assert(v <= 32_767u32 && 16_384u32 <= (v << sub(15u32, l)) <= 32_767u32) by (bit_vector)
        requires
            1u32 <= l <= 15u32,
            v >= (1u32 << sub(l, 1u32)),
            v < (1u32 << l);
    if l == 1 {
        assert(v == 1u32 && (v << 14u32) == 16_384u32) by (bit_vector)
            requires l == 1u32 && v >= (1u32 << 0u32) && v < (1u32 << 1u32);
        reveal_with_fuel(spec_ilog_u15, 2);
        assert(spec_pow2_small(14) == 16_384) by (compute_only);
    } else {
        let vh: u32 = v >> 1u32;
        assert(vh as nat == (v as nat) / 2 && vh >= (1u32 << sub(l, 2u32)) && vh < (1u32 << sub(l, 1u32)))
            by (bit_vector)
            requires 2u32 <= l <= 15u32 && vh == (v >> 1u32)
                && v >= (1u32 << sub(l, 1u32)) && v < (1u32 << l);
        lemma_ilog_u15_unique(vh, (l - 1u32) as u32);
        lemma_shift_eq_pow2(v, (15u32 - l) as u32);
    }
}

/// Helper: `v << s == v * spec_pow2_small(s)` for `v <= 32767` and `s <= 14`.
pub proof fn lemma_shift_eq_pow2(v: u32, s: u32)
    requires
        v <= 32_767u32,
        s <= 14u32,
        (v << s) <= 32_767u32,
    ensures
        (v << s) as int == (v as int) * (spec_pow2_small(s as nat) as int),
    decreases s,
{
    if s == 0 {
        assert((v << 0u32) == v) by (bit_vector);
        assert(spec_pow2_small(0) == 1);
    } else {
        let s1: u32 = (s - 1u32) as u32;
        assert(((v << s) as int) == 2 * ((v << s1) as int) && (v << s1) <= 32_767u32) by (bit_vector)
            requires v <= 32_767u32 && 1u32 <= s <= 14u32 && s1 == sub(s, 1u32) && (v << s) <= 32_767u32;
        lemma_shift_eq_pow2(v, s1);
        let p1 = spec_pow2_small(s1 as nat) as int;
        assert(spec_pow2_small(s as nat) as int == 2 * p1);
        assert(2 * ((v as int) * p1) == (v as int) * (2 * p1)) by (nonlinear_arith);
    }
}

/// Composition Theorem: `bitexact_cos` outputs on CELT domain `64 <= itheta <= 16_320`
/// strictly satisfy `bitexact_log2tan`'s preconditions with `|log2tan(iside, imid)| <= 16_354`.
pub proof fn theorem_cos_feeds_log2tan(itheta: i16)
    requires
        64 <= itheta <= 16_320,
    ensures
        ({
            let imid = spec_bitexact_cos(itheta) as i32;
            let iside = spec_bitexact_cos((16_384 - (itheta as i32)) as i16) as i32;
            200 <= imid <= 32_767
                && 200 <= iside <= 32_767
                && -16_354 <= spec_bitexact_log2tan(iside as int, imid as int) <= 16_354
        }),
{
    let comp = (16_384 - (itheta as i32)) as i16;
    theorem_bitexact_cos_properties(64, itheta);
    theorem_bitexact_cos_properties(64, comp);
    let imid = spec_bitexact_cos(itheta) as i32;
    let iside = spec_bitexact_cos(comp) as i32;
    lemma_ilog_u15_bv(imid);
    lemma_ilog_u15_bv(iside);
    let lc = spec_ilog_u15(imid as nat);
    let ls = spec_ilog_u15(iside as nat);
    let lc_u32 = (if ((imid as u32) & 0xFF00u32) != 0 { 8u32 } else { 0u32 }) | 1u32;
    // Use bit-vector bounds directly via helper lemma:
    lemma_log2tan_domain_bounds(iside, imid);
    assert(8 <= lc <= 15 && 8 <= ls <= 15) by {
        lemma_ilog_u15_ge8(imid as u32);
        lemma_ilog_u15_ge8(iside as u32);
    }
    let icos_n = (imid as int) * (spec_pow2_small((15 - lc) as nat) as int);
    let isin_n = (iside as int) * (spec_pow2_small((15 - ls) as nat) as int);
    lemma_log2tan_norm_range(imid as u32);
    lemma_log2tan_norm_range(iside as u32);
    lemma_log2tan_poly_bounds(icos_n);
    lemma_log2tan_poly_bounds(isin_n);
}

proof fn lemma_ilog_u15_ge8(v: u32)
    requires 200u32 <= v <= 32_767u32,
    ensures 8 <= spec_ilog_u15(v as nat) <= 15,
{
    lemma_ilog_u15_bv(v as i32);
    let vu = v;
    let m2: u32 = if (vu & 0xFF00u32) != 0 { 8 } else { 0 };
    let v2: u32 = vu >> m2;
    let r2: u32 = 1u32 | m2;
    let m3: u32 = if (v2 & 0xF0u32) != 0 { 4 } else { 0 };
    let v3: u32 = v2 >> m3;
    let r3: u32 = r2 | m3;
    let m4: u32 = if (v3 & 0xCu32) != 0 { 2 } else { 0 };
    let v4: u32 = v3 >> m4;
    let r4: u32 = r3 | m4;
    let ret: u32 = add(r4, if (v4 & 0x2u32) != 0 { 1u32 } else { 0u32 });
    lemma_ilog_u15_unique(v, ret);
}

proof fn lemma_log2tan_norm_range(v: u32)
    requires 1u32 <= v <= 32_767u32,
    ensures
        1 <= spec_ilog_u15(v as nat) <= 15,
        16_384 <= (v as int) * (spec_pow2_small((15 - spec_ilog_u15(v as nat)) as nat) as int) <= 32_767,
{
    lemma_ilog_u15_bv(v as i32);
    let vu = v;
    let m2: u32 = if (vu & 0xFF00u32) != 0 { 8 } else { 0 };
    let v2: u32 = vu >> m2;
    let r2: u32 = 1u32 | m2;
    let m3: u32 = if (v2 & 0xF0u32) != 0 { 4 } else { 0 };
    let v3: u32 = v2 >> m3;
    let r3: u32 = r2 | m3;
    let m4: u32 = if (v3 & 0xCu32) != 0 { 2 } else { 0 };
    let v4: u32 = v3 >> m4;
    let r4: u32 = r3 | m4;
    let ret: u32 = add(r4, if (v4 & 0x2u32) != 0 { 1u32 } else { 0u32 });
    lemma_ilog_u15_unique(v, ret);
}

/// Core `bitexact_log2tan` domain properties: antisymmetry, zero diagonal, tight range `[-30_690, 30_690]`,
/// and strict octave monotonicity.
pub proof fn lemma_log2tan_domain_bounds(isin: i32, icos: i32)
    requires
        1 <= isin <= 32_767,
        1 <= icos <= 32_767,
    ensures
        spec_bitexact_log2tan(isin as int, icos as int) == -spec_bitexact_log2tan(icos as int, isin as int),
        isin == icos ==> spec_bitexact_log2tan(isin as int, icos as int) == 0,
        -30_690 <= spec_bitexact_log2tan(isin as int, icos as int) <= 30_690,
        spec_ilog_u15(isin as nat) > spec_ilog_u15(icos as nat)
            ==> spec_bitexact_log2tan(isin as int, icos as int) >= 30,
        spec_ilog_u15(isin as nat) < spec_ilog_u15(icos as nat)
            ==> spec_bitexact_log2tan(isin as int, icos as int) <= -30,
{
    lemma_log2tan_norm_range(isin as u32);
    lemma_log2tan_norm_range(icos as u32);
    let lc = spec_ilog_u15(icos as nat) as int;
    let ls = spec_ilog_u15(isin as nat) as int;
    let icos_n = (icos as int) * (spec_pow2_small((15 - lc) as nat) as int);
    let isin_n = (isin as int) * (spec_pow2_small((15 - ls) as nat) as int);
    lemma_log2tan_poly_bounds(icos_n);
    lemma_log2tan_poly_bounds(isin_n);
}

} // verus!

/// Private lookup for `LOG2_FRAC_TABLE[idx]` (`0 <= idx < 24`) with zero bounds check.
#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires idx < 24,
    ensures
        res as int == spec_log2_frac_table(idx as int),
        0 <= res <= 37,
))]
fn log2_frac_entry(idx: usize) -> i32 {
    match idx {
        0 => 0,
        1 => 8,
        2 => 13,
        3 => 16,
        4 => 19,
        5 => 21,
        6 => 23,
        7 => 24,
        8 => 26,
        9 => 27,
        10 => 28,
        11 => 29,
        12 => 30,
        13 => 31,
        14 | 15 => 32,
        16 => 33,
        17 | 18 => 34,
        19 => 35,
        20 | 21 => 36,
        _ => 37,
    }
}

/// Private helper: `FRAC_MUL16(a, b) = (16_384 + (a as i16) * (b as i16)) >> 15`.
#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        i16::MIN as i32 <= a <= i16::MAX as i32,
        i16::MIN as i32 <= b <= i16::MAX as i32,
    ensures
        res as int == spec_frac_mul16(a as int, b as int),
        -32_768 <= res <= 32_768,
))]
fn frac_mul16_verified(a: i32, b: i32) -> i32 {
    let a16 = a as i16;
    let b16 = b as i16;
    let ai = a16 as i32;
    let bi = b16 as i32;
    proof! {
        assert(-1_073_741_824i32 <= ai * bi <= 1_073_741_824i32) by (nonlinear_arith)
            requires -32_768 <= ai <= 32_767, -32_768 <= bi <= 32_767;
    }
    let sum = 16_384 + ai * bi;
    let res = sum >> 15;
    proof! {
        assert(res as int == (sum as int) / 32_768 && -32_768i32 <= res <= 32_768i32) by (bit_vector)
            requires
                -1_073_725_440i32 <= sum <= 1_073_758_208i32,
                res == (sum >> 15i32);
    }
    res
}

/// Private standalone 15-bit integer binary log for `bitexact_log2tan_verified`.
#[inline]
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        1 <= v <= 32_767,
    ensures
        1 <= res <= 15,
        res as nat == spec_ilog_u15(v as nat),
        16_384 <= (v << ((15 - res) as u32)) <= 32_767,
        ((v << ((15 - res) as u32)) as int) == (v as int) * (spec_pow2_small((15 - res) as nat) as int),
))]
fn ec_ilog_u15_verified(v: i32) -> i32 {
    let mut cur = v as u32;
    let mut ret: u32 = 1;
    let mut m: u32 = if (cur & 0xFF00) != 0 { 8 } else { 0 };
    cur >>= m;
    ret |= m;

    m = if (cur & 0xF0) != 0 { 4 } else { 0 };
    cur >>= m;
    ret |= m;

    m = if (cur & 0xC) != 0 { 2 } else { 0 };
    cur >>= m;
    ret |= m;

    proof! {
        lemma_ilog_u15_bv(v);
        assert(ret <= 15u32) by (bit_vector)
            requires
                1i32 <= v <= 32_767i32,
                ({
                    let vu: u32 = v as u32;
                    let m2: u32 = if (vu & 0xFF00u32) != 0 { 8 } else { 0 };
                    let v2: u32 = vu >> m2;
                    let r2: u32 = 1u32 | m2;
                    let m3: u32 = if (v2 & 0xF0u32) != 0 { 4 } else { 0 };
                    let v3: u32 = v2 >> m3;
                    let r3: u32 = r2 | m3;
                    let m4: u32 = if (v3 & 0xCu32) != 0 { 2 } else { 0 };
                    ret == (r3 | m4)
                });
    }
    let res_u32 = ret + (if (cur & 0x2) != 0 { 1 } else { 0 });
    proof! {
        lemma_ilog_u15_unique(v as u32, res_u32);
        let sh = (15u32 - res_u32) as u32;
        assert((v << sh) as u32 == ((v as u32) << sh)) by (bit_vector)
            requires 1i32 <= v <= 32_767i32 && sh <= 14u32 && ((v as u32) << sh) <= 32_767u32;
    }
    res_u32 as i32
}

/// Verified `get_pulses(i)`: maps pseudo-pulse index `0..=40` strictly monotonically to `0..=128`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        0 <= i <= MAX_PSEUDO,
    ensures
        0 <= res <= CELT_MAX_PULSES,
        i == 0 ==> res == 0,
        i == MAX_PSEUDO ==> res == CELT_MAX_PULSES,
))]
pub fn get_pulses_verified(i: i32) -> i32 {
    if i < 8 {
        i
    } else {
        let low3 = i & 7;
        let hi_div = i >> 3;
        proof! {
            assert(0i32 <= low3 <= 7i32 && 1i32 <= hi_div <= 5i32) by (bit_vector)
                requires 8i32 <= i <= 40i32 && low3 == (i & 7i32) && hi_div == (i >> 3i32);
        }
        let base = 8 + low3;
        let shift = hi_div - 1;
        let shift_u = shift as u32;
        proof! {
            assert(0u32 <= shift_u <= 4u32 && 8i32 <= base <= 15i32
                && 8i32 <= (base << shift_u) <= 128i32
                && (i == 40i32 ==> (base << shift_u) == 128i32)) by (bit_vector)
                requires
                    8i32 <= i <= 40i32,
                    low3 == (i & 7i32),
                    hi_div == (i >> 3i32),
                    base == add(8i32, low3),
                    shift_u == (sub(hi_div, 1i32) as u32);
        }
        base << shift_u
    }
}

/// Verified 6-step binary search in `bits2pulses` (`0 <= res <= min(table[0], table.len() - 1)`).
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        table@.len() > 0,
        bits > 0,
    ensures
        0 <= res,
        (res as usize) < table@.len(),
        res <= (table@[0] as i32),
))]
pub fn bits2pulses_search_verified(table: &[u8], bits: i32) -> i32 {
    if table.is_empty() {
        return 0;
    }
    let mut lo: i32 = 0;
    let max_table = table[0] as i32;
    let max_idx = if table.len() - 1 < 255 { (table.len() - 1) as i32 } else { 255 };
    let mut hi: i32 = if max_table < max_idx { max_table } else { max_idx };
    let target = bits - 1;
    let mut step: usize = 0;
    verus_while! {
        while (step < LOG_MAX_PSEUDO)
        spec [
            invariant
                0 <= step <= LOG_MAX_PSEUDO,
                0 <= lo <= hi <= max_table,
                (hi as usize) < table@.len(),
                hi <= 255,
            decreases LOG_MAX_PSEUDO - step,
        ]
        {
            let sum = lo + hi + 1;
            let mid = sum >> 1;
            proof! {
                assert(lo <= mid <= hi) by (bit_vector)
                    requires 0i32 <= lo <= hi <= 255i32 && sum == add(add(lo, hi), 1i32) && mid == (sum >> 1i32);
            }
            let mid_u = mid as usize;
            if mid < 0 || mid_u >= table.len() {
                break;
            }
            let value = table[mid_u] as i32;
            if value >= target {
                hi = mid;
            } else {
                lo = mid;
            }
            step += 1;
        }
    }
    let lo_u = lo as usize;
    let hi_u = hi as usize;
    if lo < 0 || hi < 0 || lo_u >= table.len() || hi_u >= table.len() {
        return 0;
    }
    let lo_value: i32 = if lo == 0 { -1 } else { table[lo_u] as i32 };
    let hi_value: i32 = table[hi_u] as i32;
    let d_lo = (target as i64) - (lo_value as i64);
    let d_hi = (hi_value as i64) - (target as i64);
    if d_lo <= d_hi { lo } else { hi }
}

/// Verified `pulses2bits` lookup (`pulses == 0 ==> 0`, else `1..=256`, zero OOB).
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        pulses >= 0,
    ensures
        pulses == 0 ==> res == 0,
        pulses > 0 ==> 1 <= res <= 256,
))]
pub fn pulses2bits_lookup_verified(table: &[u8], pulses: i32) -> i32 {
    if pulses == 0 {
        return 0;
    }
    let index = pulses as usize;
    if index >= table.len() {
        if table.len() == 0 {
            1
        } else {
            (table[table.len() - 1] as i32) + 1
        }
    } else {
        (table[index] as i32) + 1
    }
}

/// Verified Stage-1 budget reservation in `clt_compute_allocation_impl`:
/// exact budget conservation `res.total + skip + intensity + dual == max(total, 0)`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        channels == 1 || channels == 2,
        start < end,
        end - start <= MAX_ALLOC_BANDS,
    ensures
        res.total >= 0,
        res.skip_rsv == 0 || res.skip_rsv == 8,
        0 <= res.intensity_rsv <= 37,
        res.dual_stereo_rsv == 0 || res.dual_stereo_rsv == 8,
        res.total + res.skip_rsv + res.intensity_rsv + res.dual_stereo_rsv
            == (if total > 0 { total } else { 0 }),
        channels == 1 ==> (res.intensity_rsv == 0 && res.dual_stereo_rsv == 0),
))]
pub fn reserve_allocation_budget_verified(
    total: i32,
    channels: i32,
    start: usize,
    end: usize,
) -> ReservedBudget {
    let one_bit: i32 = 1i32 << BITRES;
    proof! {
        assert(one_bit == 8i32) by (bit_vector)
            requires one_bit == (1i32 << 3u32);
    }
    let mut rem = if total > 0 { total } else { 0 };
    let mut skip_rsv: i32 = 0;
    if rem >= one_bit {
        skip_rsv = one_bit;
        rem -= skip_rsv;
    }
    let mut intensity_rsv: i32 = 0;
    let mut dual_stereo_rsv: i32 = 0;
    if channels == 2 {
        let candidate = log2_frac_entry(end - start);
        if candidate <= rem {
            intensity_rsv = candidate;
            rem -= intensity_rsv;
            if rem >= one_bit {
                dual_stereo_rsv = one_bit;
                rem -= dual_stereo_rsv;
            }
        }
    }
    ReservedBudget {
        total: rem,
        skip_rsv,
        intensity_rsv,
        dual_stereo_rsv,
    }
}

/// Verified threshold & trim offset computation (eliminates `.unwrap()` and proves zero `i32` overflow).
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        start < end,
        end - start <= MAX_ALLOC_BANDS,
        end < e_bands@.len(),
        end <= old(thresh)@.len(),
        end <= old(trim_offset)@.len(),
        channels == 1 || channels == 2,
        0 <= lm <= 3,
        0 <= alloc_trim <= 10,
        forall|j: int| (start as int) <= j < (end as int) ==>
            1 <= (e_bands@[j + 1] as int) - (#[trigger] e_bands@[j] as int) <= 208,
    ensures
        final(thresh)@.len() == old(thresh)@.len(),
        final(trim_offset)@.len() == old(trim_offset)@.len(),
        forall|j: int| (start as int) <= j < (end as int) ==>
            ((channels << BITRES) <= #[trigger] final(thresh)@[j] <= 32_768),
        forall|j: int| (start as int) <= j < (end as int) ==>
            (-200_000 <= #[trigger] final(trim_offset)@[j] <= 200_000),
))]
pub fn compute_band_thresholds_and_trim_verified(
    e_bands: &[i16],
    start: usize,
    end: usize,
    channels: i32,
    lm: i32,
    alloc_trim: i32,
    thresh: &mut [i32],
    trim_offset: &mut [i32],
) {
    if start >= end || end >= e_bands.len() || end > thresh.len() || end > trim_offset.len() {
        return;
    }
    let shift = (lm + (BITRES as i32)) as u32;
    let alloc_floor = channels << BITRES;
    let trim_factor = alloc_trim - 5 - lm;
    let scale_shift: i32 = 1i32 << shift;
    proof! {
        assert(alloc_floor == channels * 8 && (alloc_floor == 8 || alloc_floor == 16)) by (bit_vector)
            requires (channels == 1i32 || channels == 2i32) && alloc_floor == (channels << 3u32);
        assert(8i32 <= scale_shift <= 64i32) by (bit_vector)
            requires 3u32 <= shift <= 6u32 && scale_shift == (1i32 << shift);
    }
    let mut j = start;
    verus_while! {
        while (j < end)
        spec [
            invariant
                thresh@.len() == old(thresh)@.len(),
                trim_offset@.len() == old(trim_offset)@.len(),
                start <= j <= end,
                end - start <= MAX_ALLOC_BANDS,
                end < e_bands@.len(),
                end <= thresh@.len(),
                end <= trim_offset@.len(),
                channels == 1 || channels == 2,
                0 <= lm <= 3,
                shift == (lm + 3) as u32,
                8 <= scale_shift <= 64,
                alloc_floor == (channels << BITRES),
                alloc_floor == channels * 8,
                -8 <= trim_factor <= 5,
                forall|k: int| (start as int) <= k < (end as int) ==>
                    1 <= (e_bands@[k + 1] as int) - (#[trigger] e_bands@[k] as int) <= 208,
                forall|k: int| (start as int) <= k < (j as int) ==>
                    alloc_floor <= #[trigger] thresh@[k] <= 32_768,
                forall|k: int| (start as int) <= k < (j as int) ==>
                    -200_000 <= #[trigger] trim_offset@[k] <= 200_000,
            decreases end - j,
        ]
        {
            let n = (e_bands[j + 1] as i32) - (e_bands[j] as i32);
            let n3 = 3 * n;
            let raw_thresh = (n3 << shift) >> 4;
            proof! {
                assert(0i32 <= raw_thresh <= 2_496i32) by (bit_vector)
                    requires 3i32 <= n3 <= 624i32 && 3u32 <= shift <= 6u32 && raw_thresh == ((n3 << shift) >> 4i32);
            }
            thresh[j] = if alloc_floor > raw_thresh { alloc_floor } else { raw_thresh };

            let rem_bands = (end - j - 1) as i32;
            proof! {
                assert(1 <= channels * n <= 416) by (nonlinear_arith)
                    requires 1 <= channels <= 2, 1 <= n <= 208;
            }
            let t1 = channels * n;
            proof! {
                assert(-3_328 <= t1 * trim_factor <= 2_080) by (nonlinear_arith)
                    requires 1 <= t1 <= 416, -8 <= trim_factor <= 5;
            }
            let t2 = t1 * trim_factor;
            proof! {
                assert(-73_216 <= t2 * rem_bands <= 45_760) by (nonlinear_arith)
                    requires -3_328 <= t2 <= 2_080, 0 <= rem_bands <= 22;
            }
            let t3 = t2 * rem_bands;
            proof! {
                assert(-5_000_000 <= t3 * scale_shift <= 5_000_000) by (nonlinear_arith)
                    requires -73_216 <= t3 <= 45_760, 8 <= scale_shift <= 64;
            }
            let prod = t3 * scale_shift;
            let mut trim = prod >> 6;
            proof! {
                assert(-100_000i32 <= trim <= 100_000i32) by (bit_vector)
                    requires -5_000_000i32 <= prod <= 5_000_000i32 && trim == (prod >> 6i32);
            }
            let n_scaled = n << (lm as u32);
            if n_scaled == 1 {
                trim -= alloc_floor;
            }
            trim_offset[j] = trim;
            j += 1;
        }
    }
}

/// Verified allocation-vector binary search & `(bits1, bits2, skip_start)` materialization.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        start < end,
        end - start <= MAX_ALLOC_BANDS,
        end <= num_ebands,
        end < e_bands@.len(),
        num_alloc_vectors >= 2,
        num_alloc_vectors <= 64,
        num_ebands <= 64,
        alloc_vectors@.len() >= num_alloc_vectors * num_ebands,
        end <= offsets@.len(),
        end <= cap@.len(),
        end <= thresh@.len(),
        end <= trim_offset@.len(),
        end <= old(bits1)@.len(),
        end <= old(bits2)@.len(),
        channels == 1 || channels == 2,
        0 <= lm <= 3,
        0 <= total <= 10_000_000,
        forall|j: int| (start as int) <= j < (end as int) ==>
            1 <= (e_bands@[j + 1] as int) - (#[trigger] e_bands@[j] as int) <= 208,
        forall|j: int| (start as int) <= j < (end as int) ==>
            0 <= #[trigger] cap@[j] <= 1_000_000,
        forall|j: int| (start as int) <= j < (end as int) ==>
            0 <= #[trigger] offsets@[j] <= 1_000_000,
        forall|j: int| (start as int) <= j < (end as int) ==>
            -200_000 <= #[trigger] trim_offset@[j] <= 200_000,
        forall|j: int| (start as int) <= j < (end as int) ==>
            0 <= #[trigger] thresh@[j] <= 32_768,
    ensures
        final(bits1)@.len() == old(bits1)@.len(),
        final(bits2)@.len() == old(bits2)@.len(),
        start <= res < end,
        forall|j: int| (start as int) <= j < (end as int) ==>
            0 <= #[trigger] final(bits1)@[j] <= 2_500_000,
        forall|j: int| (start as int) <= j < (end as int) ==>
            0 <= #[trigger] final(bits2)@[j] <= 2_500_000,
))]
pub fn search_alloc_vectors_verified(
    e_bands: &[i16],
    alloc_vectors: &[u8],
    num_alloc_vectors: usize,
    num_ebands: usize,
    start: usize,
    end: usize,
    channels: i32,
    lm: i32,
    total: i32,
    offsets: &[i32],
    cap: &[i32],
    thresh: &[i32],
    trim_offset: &[i32],
    bits1: &mut [i32],
    bits2: &mut [i32],
) -> usize {
    if num_alloc_vectors < 2
        || num_alloc_vectors > 64
        || num_ebands > 64
        || start >= end
        || end > num_ebands
        || end >= e_bands.len()
        || alloc_vectors.len() < num_alloc_vectors * num_ebands
        || end > offsets.len()
        || end > cap.len()
        || end > thresh.len()
        || end > trim_offset.len()
        || end > bits1.len()
        || end > bits2.len()
    {
        return start;
    }
    let alloc_floor = channels << BITRES;
    let lm_u = lm as u32;
    let mut lo: i32 = 1;
    let mut hi: i32 = (num_alloc_vectors as i32) - 1;
    proof! {
        assert(alloc_floor == 8i32 || alloc_floor == 16i32) by (bit_vector)
            requires (channels == 1i32 || channels == 2i32) && alloc_floor == (channels << 3u32);
    }

    verus_while! {
        while (lo <= hi)
        spec [
            invariant
                1 <= lo <= (num_alloc_vectors as i32),
                0 <= hi < (num_alloc_vectors as i32),
                num_alloc_vectors >= 2,
                num_alloc_vectors <= 64,
                num_ebands <= 64,
                start < end <= num_ebands,
                end - start <= MAX_ALLOC_BANDS,
                end < e_bands@.len(),
                alloc_vectors@.len() >= num_alloc_vectors * num_ebands,
                end <= offsets@.len(),
                end <= cap@.len(),
                end <= thresh@.len(),
                end <= trim_offset@.len(),
                channels == 1 || channels == 2,
                0 <= lm <= 3,
                lm_u == lm as u32,
                alloc_floor == 8 || alloc_floor == 16,
                forall|k: int| (start as int) <= k < (end as int) ==>
                    1 <= (e_bands@[k + 1] as int) - (#[trigger] e_bands@[k] as int) <= 208,
                forall|k: int| (start as int) <= k < (end as int) ==> 0 <= #[trigger] cap@[k] <= 1_000_000,
                forall|k: int| (start as int) <= k < (end as int) ==> 0 <= #[trigger] offsets@[k] <= 1_000_000,
                forall|k: int| (start as int) <= k < (end as int) ==> -200_000 <= #[trigger] trim_offset@[k] <= 200_000,
                forall|k: int| (start as int) <= k < (end as int) ==> 0 <= #[trigger] thresh@[k] <= 32_768,
            decreases hi - lo + 1,
        ]
        {
            let mid = (lo + hi) >> 1;
            proof! {
                assert(lo <= mid <= hi) by (bit_vector)
                    requires 1i32 <= lo <= hi < 64i32 && mid == (add(lo, hi) >> 1i32);
                assert((mid as int) * (num_ebands as int) <= 64 * 64) by (nonlinear_arith)
                    requires 1 <= mid < 64, num_ebands <= 64;
            }
            let mid_row = (mid as usize) * num_ebands;
            proof! {
                assert(mid_row + end <= num_alloc_vectors * num_ebands) by (nonlinear_arith)
                    requires
                        (mid as usize) < num_alloc_vectors,
                        end <= num_ebands,
                        mid_row == (mid as usize) * num_ebands;
            }
            if alloc_vectors.len() < end || mid_row > alloc_vectors.len() - end {
                break;
            }
            let mut done = false;
            let mut psum: i32 = 0;
            let mut j = end;
            verus_while! {
                while (j > start && j <= end)
                spec [
                    invariant
                        start <= j <= end,
                        end - start <= MAX_ALLOC_BANDS,
                        end < e_bands@.len(),
                        end <= 64,
                        mid_row <= 4_096,
                        mid_row + end <= alloc_vectors@.len(),
                        end <= offsets@.len(),
                        end <= cap@.len(),
                        end <= thresh@.len(),
                        end <= trim_offset@.len(),
                        channels == 1 || channels == 2,
                        lm_u <= 3,
                        alloc_floor == 8 || alloc_floor == 16,
                        0 <= psum <= ((end - j) as int) * 1_000_000,
                        forall|k: int| (start as int) <= k < (end as int) ==>
                            1 <= (e_bands@[k + 1] as int) - (#[trigger] e_bands@[k] as int) <= 208,
                        forall|k: int| (start as int) <= k < (end as int) ==> 0 <= #[trigger] cap@[k] <= 1_000_000,
                        forall|k: int| (start as int) <= k < (end as int) ==> 0 <= #[trigger] offsets@[k] <= 1_000_000,
                        forall|k: int| (start as int) <= k < (end as int) ==> -200_000 <= #[trigger] trim_offset@[k] <= 200_000,
                    decreases j - start,
                ]
                {
                    j -= 1;
                    let n = (e_bands[j + 1] as i32) - (e_bands[j] as i32);
                    let av_idx = mid_row + j;
                    if av_idx >= alloc_vectors.len() {
                        break;
                    }
                    let av = alloc_vectors[av_idx] as i32;
                    proof! {
                        assert(1 <= channels * n <= 416) by (nonlinear_arith)
                            requires 1 <= channels <= 2, 1 <= n <= 208;
                    }
                    let cn = channels * n;
                    proof! {
                        assert(0 <= cn * av <= 106_080) by (nonlinear_arith)
                            requires 1 <= cn <= 416, 0 <= av <= 255;
                    }
                    let base = cn * av;
                    let mut bitsj = (base << lm_u) >> 2;
                    proof! {
                        assert(0i32 <= bitsj <= 212_160i32) by (bit_vector)
                            requires 0i32 <= base <= 106_080i32 && lm_u <= 3u32 && bitsj == ((base << lm_u) >> 2i32);
                    }
                    if bitsj > 0 {
                        let adj = bitsj + trim_offset[j];
                        bitsj = if adj > 0 { adj } else { 0 };
                    }
                    bitsj += offsets[j];
                    if bitsj >= thresh[j] || done {
                        done = true;
                        let capped = if bitsj < cap[j] { bitsj } else { cap[j] };
                        psum += capped;
                    } else if bitsj >= alloc_floor {
                        psum += alloc_floor;
                    }
                }
            }
            if psum > total {
                hi = mid - 1;
            } else {
                lo = mid + 1;
            }
        }
    }

    let hi_idx = lo as usize;
    let lo_idx = (lo - 1) as usize;
    proof! {
        assert((lo_idx as int) * (num_ebands as int) <= 64 * 64) by (nonlinear_arith)
            requires lo_idx < num_alloc_vectors <= 64, num_ebands <= 64;
        if hi_idx < num_alloc_vectors {
            assert((hi_idx as int) * (num_ebands as int) <= 64 * 64) by (nonlinear_arith)
                requires hi_idx < num_alloc_vectors <= 64, num_ebands <= 64;
        }
    }
    let lo_row = lo_idx * num_ebands;
    let hi_row = if hi_idx < num_alloc_vectors { hi_idx * num_ebands } else { 0 };
    proof! {
        assert(lo_row + end <= num_alloc_vectors * num_ebands) by (nonlinear_arith)
            requires lo_idx < num_alloc_vectors, end <= num_ebands, lo_row == lo_idx * num_ebands;
        if hi_idx < num_alloc_vectors {
            assert(hi_row + end <= num_alloc_vectors * num_ebands) by (nonlinear_arith)
                requires hi_idx < num_alloc_vectors, end <= num_ebands, hi_row == hi_idx * num_ebands;
        }
    }
    if alloc_vectors.len() < end
        || lo_row > alloc_vectors.len() - end
        || (hi_idx < num_alloc_vectors && hi_row > alloc_vectors.len() - end)
    {
        return start;
    }

    let mut skip_start = start;
    let mut j = start;
    verus_while! {
        while (j < end)
        spec [
            invariant
                bits1@.len() == old(bits1)@.len(),
                bits2@.len() == old(bits2)@.len(),
                start <= j <= end,
                start <= skip_start < end,
                end <= bits1@.len(),
                end <= bits2@.len(),
                end < e_bands@.len(),
                end <= offsets@.len(),
                end <= cap@.len(),
                end <= trim_offset@.len(),
                end <= 64,
                lo_row <= 4_096,
                hi_row <= 4_096,
                lo_row + end <= alloc_vectors@.len(),
                hi_idx < num_alloc_vectors ==> hi_row + end <= alloc_vectors@.len(),
                channels == 1 || channels == 2,
                lm_u <= 3,
                forall|k: int| (start as int) <= k < (end as int) ==>
                    1 <= (e_bands@[k + 1] as int) - (#[trigger] e_bands@[k] as int) <= 208,
                forall|k: int| (start as int) <= k < (end as int) ==> 0 <= #[trigger] cap@[k] <= 1_000_000,
                forall|k: int| (start as int) <= k < (end as int) ==> 0 <= #[trigger] offsets@[k] <= 1_000_000,
                forall|k: int| (start as int) <= k < (end as int) ==> -200_000 <= #[trigger] trim_offset@[k] <= 200_000,
                forall|k: int| (start as int) <= k < (j as int) ==>
                    0 <= #[trigger] bits1@[k] <= 2_500_000,
                forall|k: int| (start as int) <= k < (j as int) ==>
                    0 <= #[trigger] bits2@[k] <= 2_500_000,
            decreases end - j,
        ]
        {
            let n = (e_bands[j + 1] as i32) - (e_bands[j] as i32);
            let av1_idx = lo_row + j;
            if av1_idx >= alloc_vectors.len() {
                return start;
            }
            let av1 = alloc_vectors[av1_idx] as i32;
            proof! {
                assert(1 <= channels * n <= 416) by (nonlinear_arith)
                    requires 1 <= channels <= 2, 1 <= n <= 208;
            }
            let cn = channels * n;
            proof! {
                assert(0 <= cn * av1 <= 106_080) by (nonlinear_arith)
                    requires 1 <= cn <= 416, 0 <= av1 <= 255;
            }
            let base1 = cn * av1;
            let mut bits1j = (base1 << lm_u) >> 2;
            proof! {
                assert(0i32 <= bits1j <= 212_160i32) by (bit_vector)
                    requires 0i32 <= base1 <= 106_080i32 && lm_u <= 3u32 && bits1j == ((base1 << lm_u) >> 2i32);
            }
            let mut bits2j = if hi_idx >= num_alloc_vectors {
                cap[j]
            } else {
                let av2_idx = hi_row + j;
                if av2_idx >= alloc_vectors.len() {
                    return start;
                }
                let av2 = alloc_vectors[av2_idx] as i32;
                proof! {
                    assert(0 <= cn * av2 <= 106_080) by (nonlinear_arith)
                        requires 1 <= cn <= 416, 0 <= av2 <= 255;
                }
                let base2 = cn * av2;
                let v2 = (base2 << lm_u) >> 2;
                proof! {
                    assert(0i32 <= v2 <= 212_160i32) by (bit_vector)
                        requires 0i32 <= base2 <= 106_080i32 && lm_u <= 3u32 && v2 == ((base2 << lm_u) >> 2i32);
                }
                v2
            };
            if bits1j > 0 {
                let adj1 = bits1j + trim_offset[j];
                bits1j = if adj1 > 0 { adj1 } else { 0 };
            }
            if bits2j > 0 {
                let adj2 = bits2j + trim_offset[j];
                bits2j = if adj2 > 0 { adj2 } else { 0 };
            }
            if lo_idx > 0 {
                bits1j += offsets[j];
            }
            bits2j += offsets[j];
            if offsets[j] > 0 {
                skip_start = j;
            }
            let diff = bits2j - bits1j;
            bits2j = if diff > 0 { diff } else { 0 };
            bits1[j] = bits1j;
            bits2[j] = bits2j;
            j += 1;
        }
    }
    skip_start
}

/// Verified 6-step blend binary search in `interp_bits2pulses`, returning `(lo, psum)`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        start < end,
        end - start <= MAX_ALLOC_BANDS,
        end <= bits1@.len(),
        end <= bits2@.len(),
        end <= thresh@.len(),
        end <= cap@.len(),
        end <= old(bits)@.len(),
        alloc_floor == 8 || alloc_floor == 16,
        forall|j: int| (start as int) <= j < (end as int) ==> 0 <= #[trigger] bits1@[j] <= 2_500_000,
        forall|j: int| (start as int) <= j < (end as int) ==> 0 <= #[trigger] bits2@[j] <= 2_500_000,
        forall|j: int| (start as int) <= j < (end as int) ==> 0 <= #[trigger] cap@[j] <= 1_000_000,
        forall|j: int| (start as int) <= j < (end as int) ==> 0 <= #[trigger] thresh@[j] <= 32_768,
    ensures
        final(bits)@.len() == old(bits)@.len(),
        0 <= res.0 <= 64,
        0 <= res.1,
        res.1 as int == spec_sum_i32(final(bits)@, start as int, end as int),
        forall|j: int| (start as int) <= j < (end as int) ==>
            0 <= #[trigger] final(bits)@[j] <= cap@[j],
))]
pub fn interp_bits_binary_search_verified(
    start: usize,
    end: usize,
    bits1: &[i32],
    bits2: &[i32],
    thresh: &[i32],
    cap: &[i32],
    total: i32,
    alloc_floor: i32,
    bits: &mut [i32],
) -> (i32, i32) {
    if start >= end
        || end > bits1.len()
        || end > bits2.len()
        || end > thresh.len()
        || end > cap.len()
        || end > bits.len()
    {
        return (0, 0);
    }
    let mut lo: i32 = 0;
    let mut hi: i32 = 1 << ALLOC_STEPS;
    proof! {
        assert(hi == 64i32) by (bit_vector) requires hi == (1i32 << 6u32);
    }
    let mut step: u32 = 0;
    verus_while! {
        while (step < ALLOC_STEPS)
        spec [
            invariant
                0 <= step <= ALLOC_STEPS,
                0 <= lo <= hi <= 64,
                start < end,
                end - start <= MAX_ALLOC_BANDS,
                end <= bits1@.len(),
                end <= bits2@.len(),
                end <= thresh@.len(),
                end <= cap@.len(),
                alloc_floor == 8 || alloc_floor == 16,
                forall|k: int| (start as int) <= k < (end as int) ==> 0 <= #[trigger] bits1@[k] <= 2_500_000,
                forall|k: int| (start as int) <= k < (end as int) ==> 0 <= #[trigger] bits2@[k] <= 2_500_000,
                forall|k: int| (start as int) <= k < (end as int) ==> 0 <= #[trigger] cap@[k] <= 1_000_000,
                forall|k: int| (start as int) <= k < (end as int) ==> 0 <= #[trigger] thresh@[k] <= 32_768,
            decreases ALLOC_STEPS - step,
        ]
        {
            let mid = (lo + hi) >> 1;
            proof! {
                assert(lo <= mid <= hi) by (bit_vector)
                    requires 0i32 <= lo <= hi <= 64i32 && mid == (add(lo, hi) >> 1i32);
            }
            let mut psum: i32 = 0;
            let mut done = false;
            let mut j = end;
            verus_while! {
                while (j > start && j <= end)
                spec [
                    invariant
                        start <= j <= end,
                        end - start <= MAX_ALLOC_BANDS,
                        end <= bits1@.len(),
                        end <= bits2@.len(),
                        end <= thresh@.len(),
                        end <= cap@.len(),
                        0 <= mid <= 64,
                        alloc_floor == 8 || alloc_floor == 16,
                        0 <= psum <= ((end - j) as int) * 1_000_000,
                        forall|k: int| (start as int) <= k < (end as int) ==> 0 <= #[trigger] bits1@[k] <= 2_500_000,
                        forall|k: int| (start as int) <= k < (end as int) ==> 0 <= #[trigger] bits2@[k] <= 2_500_000,
                        forall|k: int| (start as int) <= k < (end as int) ==> 0 <= #[trigger] cap@[k] <= 1_000_000,
                        forall|k: int| (start as int) <= k < (end as int) ==> 0 <= #[trigger] thresh@[k] <= 32_768,
                    decreases j - start,
                ]
                {
                    j -= 1;
                    let b2 = bits2[j];
                    proof! {
                        assert(0 <= mid * b2 <= 160_000_000) by (nonlinear_arith)
                            requires 0 <= mid <= 64, 0 <= b2 <= 2_500_000;
                    }
                    let scaled = (mid * b2) >> ALLOC_STEPS;
                    proof! {
                        assert(0i32 <= scaled <= 2_500_000i32) by (bit_vector)
                            requires 0i32 <= mul(mid, b2) <= 160_000_000i32 && scaled == (mul(mid, b2) >> 6u32);
                    }
                    let tmp = bits1[j] + scaled;
                    if tmp >= thresh[j] || done {
                        done = true;
                        let capped = if tmp < cap[j] { tmp } else { cap[j] };
                        psum += capped;
                    } else if tmp >= alloc_floor {
                        psum += alloc_floor;
                    }
                }
            }
            if psum > total {
                hi = mid;
            } else {
                lo = mid;
            }
            step += 1;
        }
    }

    let mut psum: i32 = 0;
    let mut done = false;
    let mut j = end;
    verus_while! {
        while (j > start && j <= end)
        spec [
            invariant
                bits@.len() == old(bits)@.len(),
                start <= j <= end,
                end - start <= MAX_ALLOC_BANDS,
                end <= bits1@.len(),
                end <= bits2@.len(),
                end <= thresh@.len(),
                end <= cap@.len(),
                end <= bits@.len(),
                0 <= lo <= 64,
                alloc_floor == 8 || alloc_floor == 16,
                0 <= psum <= ((end - j) as int) * 1_000_000,
                psum as int == spec_sum_i32(bits@, j as int, end as int),
                forall|k: int| (start as int) <= k < (end as int) ==> 0 <= #[trigger] bits1@[k] <= 2_500_000,
                forall|k: int| (start as int) <= k < (end as int) ==> 0 <= #[trigger] bits2@[k] <= 2_500_000,
                forall|k: int| (start as int) <= k < (end as int) ==> 0 <= #[trigger] cap@[k] <= 1_000_000,
                forall|k: int| (start as int) <= k < (end as int) ==> 0 <= #[trigger] thresh@[k] <= 32_768,
                forall|k: int| (j as int) <= k < (end as int) ==> 0 <= #[trigger] bits@[k] <= cap@[k],
            decreases j - start,
        ]
        {
            j -= 1;
            let b2 = bits2[j];
            proof! {
                assert(0 <= lo * b2 <= 160_000_000) by (nonlinear_arith)
                    requires 0 <= lo <= 64, 0 <= b2 <= 2_500_000;
            }
            let scaled = (lo * b2) >> ALLOC_STEPS;
            proof! {
                assert(0i32 <= scaled <= 2_500_000i32) by (bit_vector)
                    requires 0i32 <= mul(lo, b2) <= 160_000_000i32 && scaled == (mul(lo, b2) >> 6u32);
            }
            let mut tmp = bits1[j] + scaled;
            if tmp < thresh[j] && !done {
                if tmp >= alloc_floor {
                    tmp = alloc_floor;
                } else {
                    tmp = 0;
                }
            } else {
                done = true;
            }
            if tmp > cap[j] {
                tmp = cap[j];
            }
            proof_decl! {
                let ghost prev_bits = bits@;
            }
            bits[j] = tmp;
            psum += tmp;
            proof! {
                lemma_sum_i32_frame(prev_bits, bits@, (j + 1) as int, end as int);
            }
        }
    }
    (lo, psum)
}

/// Verified per-band skip budget computation proving `band_bits <= bits_j + (total - psum)` when `psum <= total`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        0 <= bits_j <= 1_000_000,
        0 <= thresh_j <= 32_768,
        alloc_floor == 8 || alloc_floor == 16,
        band_start <= band_prev < band_end,
        band_end - band_start <= 1024,
        -25_000_000 <= total - psum <= 25_000_000,
    ensures
        res.denom >= 1,
        res.thresh_j >= alloc_floor + 8,
        psum <= total ==> res.band_bits <= bits_j + (total - psum),
        psum <= total ==> res.band_bits >= bits_j,
))]
pub fn compute_band_skip_budget_verified(
    total: i32,
    psum: i32,
    bits_j: i32,
    thresh_j: i32,
    alloc_floor: i32,
    band_start: i32,
    band_prev: i32,
    band_end: i32,
) -> BandSkipBudget {
    let one_bit: i32 = 1i32 << BITRES;
    proof! {
        assert(one_bit == 8i32) by (bit_vector) requires one_bit == (1i32 << 3u32);
    }
    let band_width = band_end - band_prev;
    let raw_denom = band_end - band_start;
    let denom = if raw_denom > 1 { raw_denom } else { 1 };
    let mut left = total - psum;
    let left_pos = if left > 0 { left } else { 0 };
    let per_coeff = ((left_pos as u32) / (denom as u32)) as i32;
    proof! {
        assert(0 <= per_coeff <= left_pos && (denom as int) * (per_coeff as int) <= (left_pos as int))
            by (nonlinear_arith)
            requires left_pos >= 0, denom >= 1, per_coeff == left_pos / denom;
        assert(0 <= (per_coeff as int) * (band_width as int) <= (left_pos as int)) by (nonlinear_arith)
            requires
                0 <= per_coeff,
                1 <= band_width <= denom,
                (denom as int) * (per_coeff as int) <= (left_pos as int);
    }
    left -= denom * per_coeff;
    let prefix = band_prev - band_start;
    let raw_rem = left - prefix;
    let rem = if raw_rem > 0 { raw_rem } else { 0 };
    proof! {
        if psum <= total {
            lemma_skip_budget_allocation_bound((total - psum) as int, denom as int, band_width as int, prefix as int);
        }
    }
    let band_bits = bits_j + per_coeff * band_width + rem;
    let floor_plus_bit = alloc_floor + one_bit;
    let out_thresh = if thresh_j > floor_plus_bit { thresh_j } else { floor_plus_bit };
    BandSkipBudget {
        denom,
        band_bits,
        thresh_j: out_thresh,
    }
}

/// Verified skipped-band bit reclamation step proving `psum <= total` preservation & `bits_j in {0, alloc_floor}`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        0 <= bits_j <= 1_000_000,
        bits_j <= psum <= 25_000_000,
        alloc_floor == 8 || alloc_floor == 16,
        0 <= intensity_rsv <= 37,
        j_minus_start <= MAX_ALLOC_BANDS,
        intensity_rsv > 0 ==> spec_log2_frac_table(j_minus_start as int) <= intensity_rsv,
        0 <= band_bits <= 26_000_000,
        spent_skip_bit ==> band_bits >= alloc_floor + 8,
    ensures
        res.2 == 0 || res.2 == alloc_floor,
        0 <= res.1 <= intensity_rsv,
        res.1 <= 37,
        (spent_skip_bit && band_bits - 8 >= alloc_floor) ==> res.0 <= psum - bits_j + alloc_floor + 8,
        (!spent_skip_bit && band_bits >= alloc_floor) ==> res.0 <= psum - bits_j + alloc_floor,
        res.0 - psum <= band_bits - bits_j,
))]
pub fn reclaim_skipped_band_verified(
    psum: i32,
    bits_j: i32,
    band_bits: i32,
    alloc_floor: i32,
    intensity_rsv: i32,
    j_minus_start: usize,
    spent_skip_bit: bool,
) -> (i32, i32, i32) {
    let one_bit: i32 = 1i32 << BITRES;
    proof! {
        assert(one_bit == 8i32) by (bit_vector) requires one_bit == (1i32 << 3u32);
    }
    let mut new_psum = psum;
    let mut cur_band_bits = band_bits;
    if spent_skip_bit {
        new_psum += one_bit;
        cur_band_bits -= one_bit;
    }
    let mut new_intensity_rsv = intensity_rsv;
    new_psum -= bits_j + new_intensity_rsv;
    if new_intensity_rsv > 0 {
        new_intensity_rsv = log2_frac_entry(j_minus_start);
    }
    new_psum += new_intensity_rsv;
    let new_bits_j = if cur_band_bits >= alloc_floor {
        new_psum += alloc_floor;
        alloc_floor
    } else {
        0
    };
    (new_psum, new_intensity_rsv, new_bits_j)
}

/// Private verified helper: per-band fine energy & balance split (isolated for fast Z3 verification).
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        1 <= n0 <= 208,
        0 <= lm <= 3,
        channels == 1 || channels == 2,
        stereo_shift == (if channels > 1 { 1u32 } else { 0u32 }),
        alloc_floor == channels * 8,
        0 <= log_n_band <= 256,
        0 <= log_m <= 24,
        0 <= cap_band <= 1_000_000,
        0 <= cur_band_bits <= 26_005_000,
        0 <= local_balance <= 600_000_000,
    ensures
        res.0 >= 0,
        0 <= res.1 <= MAX_FINE_BITS,
        res.2 == 0 || res.2 == 1,
        0 <= res.3 <= local_balance + cur_band_bits,
))]
fn compute_band_fine_bits(
    n0: i32,
    lm: i32,
    channels: i32,
    stereo_shift: u32,
    alloc_floor: i32,
    log_n_band: i32,
    log_m: i32,
    cap_band: i32,
    cur_band_bits: i32,
    local_balance: i32,
    dual_stereo: i32,
    band_lt_intensity: bool,
) -> (i32, i32, i32, i32) {
    let n = n0 << (lm as u32);
    proof! {
        assert(1i32 <= n <= 1_664i32) by (bit_vector)
            requires 1i32 <= n0 <= 208i32 && 0i32 <= lm <= 3i32 && n == (n0 << (lm as u32));
    }
    let bit = cur_band_bits + local_balance;
    let mut excess: i32;
    let out_bits: i32;
    let mut out_ebits: i32;
    let mut out_prio: i32;

    if n > 1 {
        let over = bit - cap_band;
        excess = if over > 0 { over } else { 0 };
        let cur_bits = bit - excess;

        proof! {
            assert(2 <= channels * n <= 3_328) by (nonlinear_arith)
                requires 1 <= channels <= 2, 2 <= n <= 1_664;
        }
        let mut den = channels * n;
        if channels == 2 && n > 2 && dual_stereo == 0 && band_lt_intensity {
            den += 1;
        }
        let log_sum = log_n_band + log_m;
        proof! {
            assert(2 <= den <= 3_329 && 0 <= den * log_sum <= 932_120) by (nonlinear_arith)
                requires 2 <= den <= 3_329, 0 <= log_sum <= 280;
        }
        let nclogn = den * log_sum;
        let half_nclogn = nclogn >> 1;
        let fine_pen = den * FINE_OFFSET;
        proof! {
            assert(0i32 <= half_nclogn <= 500_000i32
                && 0i32 <= (nclogn >> 2i32) <= 250_000i32
                && 0i32 <= (nclogn >> 3i32) <= 125_000i32
                && 0i32 <= (den << 1u32) <= 10_000i32
                && 0i32 <= (den << 2u32) <= 20_000i32
                && 0i32 <= (den << 3u32) <= 30_000i32
                && 0i32 <= (mul(den, 2i32) << 3u32) <= 60_000i32
                && 0i32 <= (mul(den, 3i32) << 3u32) <= 100_000i32) by (bit_vector)
                requires
                    2i32 <= den <= 3_329i32,
                    0i32 <= nclogn <= 932_120i32,
                    half_nclogn == (nclogn >> 1i32);
        }
        let mut offset = half_nclogn - fine_pen;
        if n == 2 {
            offset += den << (BITRES - 2);
        }
        if cur_bits + offset < ((den * 2) << BITRES) {
            offset += nclogn >> 2;
        } else if cur_bits + offset < ((den * 3) << BITRES) {
            offset += nclogn >> 3;
        }
        let half_bit = den << (BITRES - 1);
        let eb_num = cur_bits + offset + half_bit;
        let eb_pos = if eb_num > 0 { eb_num } else { 0 };
        if den <= 0 {
            return (0, 0, 0, 0);
        }
        let eb_q = ((eb_pos as u32) / (den as u32)) as i32;
        let mut eb = eb_q >> BITRES;
        let bits_shr = cur_bits >> BITRES;
        proof! {
            assert(0 <= eb_q <= eb_pos) by (nonlinear_arith)
                requires 0 <= eb_pos, den >= 2, eb_q == eb_pos / den;
            assert(0i32 <= eb <= 250_000i32 && 0i32 <= bits_shr <= 200_000i32) by (bit_vector)
                requires
                    0i32 <= eb_q <= 2_000_000i32,
                    0i32 <= cur_bits <= 1_000_000i32,
                    eb == (eb_q >> 3u32),
                    bits_shr == (cur_bits >> 3u32);
        }
        if channels * eb > bits_shr {
            eb = (cur_bits >> stereo_shift) >> BITRES;
            proof! {
                assert(0i32 <= eb <= 200_000i32 && mul(channels, eb) <= bits_shr) by (bit_vector)
                    requires
                        (channels == 1i32 || channels == 2i32),
                        stereo_shift == (if channels > 1i32 { 1u32 } else { 0u32 }),
                        0i32 <= cur_bits <= 1_000_000i32,
                        bits_shr == (cur_bits >> 3u32),
                        eb == ((cur_bits >> stereo_shift) >> 3u32);
                assert((channels as int) * (eb as int) <= (bits_shr as int));
            }
        }
        if eb > MAX_FINE_BITS {
            eb = MAX_FINE_BITS;
        }
        proof! {
            assert(0i32 <= (mul(channels, eb) << 3u32) <= cur_bits) by (bit_vector)
                requires
                    (channels == 1i32 || channels == 2i32),
                    0i32 <= cur_bits <= 1_000_000i32,
                    0i32 <= eb <= 8i32,
                    bits_shr == (cur_bits >> 3u32),
                    mul(channels, eb) <= bits_shr;
        }
        let den_shifted = den << BITRES;
        proof! {
            assert(0 <= eb * den_shifted <= 240_000) by (nonlinear_arith)
                requires 0 <= eb <= 8, 0 <= den_shifted <= 30_000;
        }
        out_prio = if eb * den_shifted >= cur_bits + offset { 1 } else { 0 };
        out_bits = cur_bits - ((channels * eb) << BITRES);
        out_ebits = eb;
    } else {
        let over = bit - alloc_floor;
        excess = if over > 0 { over } else { 0 };
        out_bits = bit - excess;
        out_ebits = 0;
        out_prio = 1;
    }

    if excess > 0 {
        let max_extra = MAX_FINE_BITS - out_ebits;
        let avail_extra = excess >> (stereo_shift + BITRES);
        proof! {
            assert(0i32 <= avail_extra) by (bit_vector)
                requires
                    (stereo_shift == 0u32 || stereo_shift == 1u32),
                    0i32 < excess <= 650_000_000i32,
                    avail_extra == (excess >> add(stereo_shift, 3u32));
        }
        let extra_fine = if avail_extra < max_extra { avail_extra } else { max_extra };
        let extra_bits = (extra_fine * channels) << BITRES;
        proof! {
            assert(0i32 <= extra_fine <= max_extra
                && 0i32 <= extra_bits <= excess) by (bit_vector)
                requires
                    (channels == 1i32 || channels == 2i32),
                    stereo_shift == (if channels > 1i32 { 1u32 } else { 0u32 }),
                    0i32 <= max_extra <= 8i32,
                    0i32 < excess <= 650_000_000i32,
                    avail_extra == (excess >> add(stereo_shift, 3u32)),
                    extra_fine == (if avail_extra < max_extra { avail_extra } else { max_extra }),
                    extra_bits == (mul(extra_fine, channels) << 3u32);
        }
        out_ebits += extra_fine;
        out_prio = if extra_bits >= excess - local_balance { 1 } else { 0 };
        excess -= extra_bits;
    }

    (out_bits, out_ebits, out_prio, excess)
}

/// Verified remaining bit distribution, fine-energy split, excess balance propagation,
/// and skipped-band finalization in `interp_bits2pulses`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        start < coded_bands <= end,
        end - start <= MAX_ALLOC_BANDS,
        end < e_bands@.len(),
        end <= log_n@.len(),
        end <= cap@.len(),
        end <= old(bits)@.len(),
        end <= old(ebits)@.len(),
        end <= old(fine_priority)@.len(),
        channels == 1 || channels == 2,
        0 <= lm <= 3,
        0 <= total <= 25_000_000,
        0 <= psum <= total,
        forall|j: int| (start as int) <= j < (end as int) ==>
            1 <= (e_bands@[j + 1] as int) - (#[trigger] e_bands@[j] as int) <= 208,
        forall|j: int| (start as int) <= j < (end as int) ==>
            0 <= #[trigger] log_n@[j] <= 256,
        forall|j: int| (start as int) <= j < (end as int) ==>
            0 <= #[trigger] cap@[j] <= 1_000_000,
        forall|j: int| (start as int) <= j < (coded_bands as int) ==>
            0 <= #[trigger] old(bits)@[j] <= 1_000_000,
        forall|j: int| (coded_bands as int) <= j < (end as int) ==>
            (#[trigger] old(bits)@[j] == 0 || old(bits)@[j] == (channels << BITRES)),
    ensures
        final(bits)@.len() == old(bits)@.len(),
        final(ebits)@.len() == old(ebits)@.len(),
        final(fine_priority)@.len() == old(fine_priority)@.len(),
        res >= 0,
        forall|j: int| (start as int) <= j < (end as int) ==>
            #[trigger] final(bits)@[j] >= 0
                && 0 <= #[trigger] final(ebits)@[j] <= MAX_FINE_BITS
                && (#[trigger] final(fine_priority)@[j] == 0 || final(fine_priority)@[j] == 1),
        forall|j: int| (coded_bands as int) <= j < (end as int) ==>
            #[trigger] final(bits)@[j] == 0 && (#[trigger] final(ebits)@[j] == 0 || final(ebits)@[j] == 1),
))]
pub fn distribute_remaining_and_fine_bits_verified(
    e_bands: &[i16],
    log_n: &[i16],
    cap: &[i32],
    start: usize,
    coded_bands: usize,
    end: usize,
    total: i32,
    psum: i32,
    channels: i32,
    lm: i32,
    intensity: i32,
    dual_stereo: i32,
    bits: &mut [i32],
    ebits: &mut [i32],
    fine_priority: &mut [i32],
) -> i32 {
    if start >= coded_bands
        || coded_bands > end
        || end >= e_bands.len()
        || end > log_n.len()
        || end > cap.len()
        || end > bits.len()
        || end > ebits.len()
        || end > fine_priority.len()
        || channels < 1
        || channels > 2
        || lm < 0
        || lm > 3
    {
        return 0;
    }
    let stereo_shift: u32 = if channels > 1 { 1 } else { 0 };
    let log_m = lm << BITRES;
    let alloc_floor = channels << BITRES;
    proof! {
        assert(alloc_floor == channels * 8 && (alloc_floor == 8 || alloc_floor == 16)) by (bit_vector)
            requires (channels == 1i32 || channels == 2i32) && alloc_floor == (channels << 3u32);
        assert(0i32 <= log_m <= 24i32) by (bit_vector)
            requires 0i32 <= lm <= 3i32 && log_m == (lm << 3u32);
    }

    let mut sum_w: i32 = 0;
    let mut w_idx = start;
    verus_while! {
        while (w_idx < coded_bands)
        spec [
            invariant
                start <= w_idx <= coded_bands <= end < e_bands@.len(),
                end - start <= MAX_ALLOC_BANDS,
                forall|k: int| (start as int) <= k < (end as int) ==>
                    1 <= (e_bands@[k + 1] as int) - (#[trigger] e_bands@[k] as int) <= 208,
                sum_w == (e_bands@[w_idx as int] as int) - (e_bands@[start as int] as int),
                (w_idx - start) as int <= sum_w <= ((w_idx - start) as int) * 208,
                forall|k: int| (start as int) <= k < (w_idx as int) ==>
                    (e_bands@[k + 1] as int) - (#[trigger] e_bands@[k] as int) <= sum_w,
            decreases coded_bands - w_idx,
        ]
        {
            sum_w += (e_bands[w_idx + 1] as i32) - (e_bands[w_idx] as i32);
            w_idx += 1;
        }
    }
    let denom = if sum_w > 1 { sum_w } else { 1 };
    let mut left = total - psum;
    let per_coeff = ((left as u32) / (denom as u32)) as i32;
    proof! {
        assert(0 <= per_coeff <= left
            && (denom as int) * (per_coeff as int) <= (left as int)
            && (left as int) - (denom as int) * (per_coeff as int) < (denom as int))
            by (nonlinear_arith)
            requires 0 <= left, denom >= 1, per_coeff == left / denom;
    }
    left -= denom * per_coeff;

    let mut band = start;
    verus_while! {
        while (band < coded_bands)
        spec [
            invariant
                bits@.len() == old(bits)@.len(),
                start <= band <= coded_bands <= end < e_bands@.len(),
                end <= bits@.len(),
                0 <= per_coeff <= 25_000_000,
                denom >= 1,
                (denom as int) * (per_coeff as int) <= 25_000_000,
                forall|k: int| (start as int) <= k < (end as int) ==>
                    1 <= (e_bands@[k + 1] as int) - (#[trigger] e_bands@[k] as int) <= 208,
                forall|k: int| (start as int) <= k < (coded_bands as int) ==>
                    (e_bands@[k + 1] as int) - (#[trigger] e_bands@[k] as int) <= denom,
                forall|k: int| (start as int) <= k < (band as int) ==>
                    0 <= #[trigger] bits@[k] <= 26_000_000,
                forall|k: int| (band as int) <= k < (coded_bands as int) ==>
                    #[trigger] bits@[k] == old(bits)@[k] && 0 <= bits@[k] <= 1_000_000,
                forall|k: int| (coded_bands as int) <= k < (end as int) ==>
                    #[trigger] bits@[k] == old(bits)@[k],
            decreases coded_bands - band,
        ]
        {
            let width = (e_bands[band + 1] as i32) - (e_bands[band] as i32);
            proof! {
                assert(0 <= (per_coeff as int) * (width as int) <= 25_000_000) by (nonlinear_arith)
                    requires
                        0 <= per_coeff,
                        1 <= width <= denom,
                        (denom as int) * (per_coeff as int) <= 25_000_000;
            }
            bits[band] += per_coeff * width;
            band += 1;
        }
    }

    band = start;
    verus_while! {
        while (band < coded_bands)
        spec [
            invariant
                bits@.len() == old(bits)@.len(),
                start <= band <= coded_bands <= end < e_bands@.len(),
                end <= bits@.len(),
                0 <= left <= 5_000,
                forall|k: int| (start as int) <= k < (end as int) ==>
                    1 <= (e_bands@[k + 1] as int) - (#[trigger] e_bands@[k] as int) <= 208,
                forall|k: int| (start as int) <= k < (band as int) ==>
                    0 <= #[trigger] bits@[k] <= 26_005_000,
                forall|k: int| (band as int) <= k < (coded_bands as int) ==>
                    0 <= #[trigger] bits@[k] <= 26_000_000,
                forall|k: int| (coded_bands as int) <= k < (end as int) ==>
                    #[trigger] bits@[k] == old(bits)@[k],
            decreases coded_bands - band,
        ]
        {
            let width = (e_bands[band + 1] as i32) - (e_bands[band] as i32);
            let add_bits = if width < left { width } else { left };
            bits[band] += add_bits;
            left -= add_bits;
            band += 1;
        }
    }

    let mut local_balance: i32 = 0;
    band = start;
    verus_while! {
        while (band < coded_bands)
        spec [
            invariant
                bits@.len() == old(bits)@.len(),
                ebits@.len() == old(ebits)@.len(),
                fine_priority@.len() == old(fine_priority)@.len(),
                start <= band <= coded_bands <= end < e_bands@.len(),
                end - start <= MAX_ALLOC_BANDS,
                end <= log_n@.len(),
                end <= cap@.len(),
                end <= bits@.len(),
                end <= ebits@.len(),
                end <= fine_priority@.len(),
                channels == 1 || channels == 2,
                0 <= lm <= 3,
                stereo_shift == (if channels > 1 { 1u32 } else { 0u32 }),
                alloc_floor == (channels << BITRES),
                alloc_floor == channels * 8,
                0 <= log_m <= 24,
                0 <= local_balance <= ((band - start) as int) * 26_005_000,
                forall|k: int| (start as int) <= k < (end as int) ==>
                    1 <= (e_bands@[k + 1] as int) - (#[trigger] e_bands@[k] as int) <= 208,
                forall|k: int| (start as int) <= k < (end as int) ==> 0 <= #[trigger] log_n@[k] <= 256,
                forall|k: int| (start as int) <= k < (end as int) ==> 0 <= #[trigger] cap@[k] <= 1_000_000,
                forall|k: int| (band as int) <= k < (coded_bands as int) ==> 0 <= #[trigger] bits@[k] <= 26_005_000,
                forall|k: int| (start as int) <= k < (band as int) ==> #[trigger] bits@[k] >= 0,
                forall|k: int| (start as int) <= k < (band as int) ==> 0 <= #[trigger] ebits@[k] <= MAX_FINE_BITS,
                forall|k: int| (start as int) <= k < (band as int) ==>
                    (#[trigger] fine_priority@[k] == 0 || fine_priority@[k] == 1),
                forall|k: int| (coded_bands as int) <= k < (end as int) ==>
                    #[trigger] bits@[k] == old(bits)@[k],
            decreases coded_bands - band,
        ]
        {
            let n0 = (e_bands[band + 1] as i32) - (e_bands[band] as i32);
            let (out_b, out_eb, out_p, next_bal) = compute_band_fine_bits(
                n0,
                lm,
                channels,
                stereo_shift,
                alloc_floor,
                log_n[band] as i32,
                log_m,
                cap[band],
                bits[band],
                local_balance,
                dual_stereo,
                (band as i32) < intensity,
            );
            bits[band] = out_b;
            ebits[band] = out_eb;
            fine_priority[band] = out_p;
            local_balance = next_bal;
            band += 1;
        }
    }

    band = coded_bands;
    verus_while! {
        while (band < end)
        spec [
            invariant
                bits@.len() == old(bits)@.len(),
                ebits@.len() == old(ebits)@.len(),
                fine_priority@.len() == old(fine_priority)@.len(),
                start < coded_bands <= band <= end,
                end <= bits@.len(),
                end <= ebits@.len(),
                end <= fine_priority@.len(),
                channels == 1 || channels == 2,
                stereo_shift == (if channels > 1 { 1u32 } else { 0u32 }),
                alloc_floor == (channels << BITRES),
                forall|k: int| (start as int) <= k < (coded_bands as int) ==> #[trigger] bits@[k] >= 0,
                forall|k: int| (start as int) <= k < (coded_bands as int) ==> 0 <= #[trigger] ebits@[k] <= MAX_FINE_BITS,
                forall|k: int| (start as int) <= k < (coded_bands as int) ==>
                    (#[trigger] fine_priority@[k] == 0 || fine_priority@[k] == 1),
                forall|k: int| (coded_bands as int) <= k < (band as int) ==> #[trigger] bits@[k] == 0,
                forall|k: int| (coded_bands as int) <= k < (band as int) ==>
                    (#[trigger] ebits@[k] == 0 || ebits@[k] == 1),
                forall|k: int| (coded_bands as int) <= k < (band as int) ==>
                    (#[trigger] fine_priority@[k] == 0 || fine_priority@[k] == 1),
                forall|k: int| (band as int) <= k < (end as int) ==>
                    (#[trigger] bits@[k] == 0 || bits@[k] == alloc_floor),
            decreases end - band,
        ]
        {
            let bit_value = bits[band];
            let eb = (bit_value >> stereo_shift) >> BITRES;
            proof! {
                assert(eb == 0i32 || eb == 1i32) by (bit_vector)
                    requires
                        (channels == 1i32 || channels == 2i32),
                        stereo_shift == (if channels > 1i32 { 1u32 } else { 0u32 }),
                        alloc_floor == (channels << 3u32),
                        (bit_value == 0i32 || bit_value == alloc_floor),
                        eb == ((bit_value >> stereo_shift) >> 3u32);
            }
            ebits[band] = eb;
            bits[band] = 0;
            fine_priority[band] = if eb < 1 { 1 } else { 0 };
            band += 1;
        }
    }

    local_balance
}

/// Verified `bitexact_cos(x)` matching `celt/bands.c:68` bit-for-bit on ALL `x: i16`.
///
/// Proves zero `i32` overflow, exact wrapping `-32768` on `|x| <= 63`, even symmetry,
/// monotonicity and strict positivity `[3, 32_767]` on `64 <= |x| <= 16_383`,
/// and `[200, 32_767]` on CELT domain `64 <= |x| <= 16_320`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    ensures
        (-16_383 <= x <= 16_383) ==> res == spec_bitexact_cos(x),
        (-16_383 <= x <= 16_383) ==> res == spec_bitexact_cos((-x) as i16),
        (-63 <= x <= 63) ==> res == -32_768i16,
        (64 <= x <= 16_383 || -16_383 <= x <= -64) ==> 3 <= res <= 32_767,
        (64 <= x <= 16_320 || -16_320 <= x <= -64) ==> 200 <= res <= 32_767,
))]
pub fn bitexact_cos_verified(x: i16) -> i16 {
    let xi = x as i32;
    proof! {
        assert(0 <= xi * xi <= 1_073_741_824) by (nonlinear_arith)
            requires -32_768 <= xi <= 32_767;
    }
    let tmp_num = 4_096 + xi * xi;
    let tmp = tmp_num >> 13;
    proof! {
        assert(0i32 <= tmp <= 131_072i32 && tmp as int == (tmp_num as int) / 8_192) by (bit_vector)
            requires 4_096i32 <= tmp_num <= 1_073_745_920i32 && tmp == (tmp_num >> 13i32);
    }
    let t16 = (tmp & 0xFFFF) as i16 as i32;
    let p1 = frac_mul16_verified(-626, t16);
    let p2 = frac_mul16_verified(t16, ((8_277 + p1) & 0xFFFF) as i16 as i32);
    let p3 = frac_mul16_verified(t16, ((-7_651 + p2) & 0xFFFF) as i16 as i32);
    let x2 = (32_767 - tmp) + p3;
    let res = ((1 + x2) & 0xFFFF) as i16;
    proof! {
        if -63 <= x <= 63 {
            assert(tmp == 0) by (nonlinear_arith)
                requires -63 <= xi <= 63, tmp == (4_096 + xi * xi) / 8_192;
            assert(t16 == 0
                && (((8_277i32 & 0xFFFFi32) as i16) as i32 == 8_277i32)
                && (((-7_651i32 & 0xFFFFi32) as i16) as i32 == -7_651i32)) by (bit_vector)
                requires tmp == 0 && t16 == (((tmp & 0xFFFFi32) as i16) as i32);
            assert(spec_frac_mul16(-626, 0) == 0 && spec_frac_mul16(0, 8_277) == 0 && spec_frac_mul16(0, -7_651) == 0)
                by (compute_only);
            assert(x2 == 32_767);
            assert((((32_768i32 & 0xFFFFi32) as i16) == -32_768i16) && ((32_768i32 as i16) == -32_768i16))
                by (bit_vector);
        } else if 64 <= x <= 16_383 || -16_383 <= x <= -64 {
            let xp: i16 = if x < 0 { (-x) as i16 } else { x };
            theorem_bitexact_cos_properties(64, xp);
            assert(1 <= tmp <= 32_764) by (nonlinear_arith)
                requires (64 <= xi <= 16_383 || -16_383 <= xi <= -64), tmp == (4_096 + xi * xi) / 8_192;
            assert(t16 == tmp) by (bit_vector)
                requires 1i32 <= tmp <= 32_764i32 && t16 == (((tmp & 0xFFFFi32) as i16) as i32);
            assert(-626 <= p1 <= 0 && 32_768 * p1 <= 16_384 - 626 * tmp) by (nonlinear_arith)
                requires 1 <= tmp <= 32_764, p1 == (16_384 + (-626) * tmp) / 32_768;
            let d1: i32 = add(8_277i32, p1);
            assert(((d1 & 0xFFFFi32) as i16) as i32 == d1) by (bit_vector)
                requires 7_651i32 <= d1 <= 8_277i32;
            assert(0 <= p2 <= 7_650) by (nonlinear_arith)
                requires
                    1 <= tmp <= 32_764,
                    -626 <= p1 <= 0,
                    32_768 * p1 <= 16_384 - 626 * tmp,
                    d1 == 8_277 + p1,
                    p2 == (16_384 + tmp * d1) / 32_768;
            let d2: i32 = add(-7_651i32, p2);
            assert(((d2 & 0xFFFFi32) as i16) as i32 == d2) by (bit_vector)
                requires -7_651i32 <= d2 <= -1i32;
            assert(x2 as int == spec_bitexact_cos_poly(tmp as int));
            lemma_bitexact_cos_poly_bounds(tmp as int);
            assert(res == ((1 + x2) as i16) && 3 <= res <= 32_767) by (bit_vector)
                requires 2i32 <= x2 <= 32_766i32 && res == (((add(1i32, x2) & 0xFFFFi32) as i16));
        }
        if -16_383 <= x <= 16_383 {
            assert(((-x) as int) * ((-x) as int) == (x as int) * (x as int)) by (nonlinear_arith);
        }
    }
    res
}

/// Verified `bitexact_log2tan(isin, icos)` matching `celt/bands.c:80` bit-for-bit on `1..=32_767`.
///
/// Proves zero overflow, exact antisymmetry, zero diagonal, tight range `[-30_690, 30_690]`,
/// and strict octave monotonicity.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        1 <= isin <= 32_767,
        1 <= icos <= 32_767,
    ensures
        res as int == spec_bitexact_log2tan(isin as int, icos as int),
        res as int == -spec_bitexact_log2tan(icos as int, isin as int),
        isin == icos ==> res == 0,
        -30_690 <= res <= 30_690,
        spec_ilog_u15(isin as nat) > spec_ilog_u15(icos as nat) ==> res >= 30,
        spec_ilog_u15(isin as nat) < spec_ilog_u15(icos as nat) ==> res <= -30,
))]
pub fn bitexact_log2tan_verified(isin: i32, icos: i32) -> i32 {
    let lc = ec_ilog_u15_verified(icos);
    let ls = ec_ilog_u15_verified(isin);

    let shift_cos = (15 - lc) as u32;
    let icos_n = icos << shift_cos;

    let shift_sin = (15 - ls) as u32;
    let isin_n = isin << shift_sin;

    let ps1 = frac_mul16_verified(isin_n, -2_597);
    let ps = frac_mul16_verified(isin_n, ps1 + 7_932);
    let pc1 = frac_mul16_verified(icos_n, -2_597);
    let pc = frac_mul16_verified(icos_n, pc1 + 7_932);
    let diff = ls - lc;
    let octave = diff << 11;
    proof! {
        assert(octave == diff * 2048) by (bit_vector)
            requires -14i32 <= diff <= 14i32 && octave == (diff << 11i32);
        lemma_log2tan_domain_bounds(isin, icos);
    }
    octave + ps - pc
}
