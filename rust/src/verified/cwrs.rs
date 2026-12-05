//! Verified CELT CWRS / PVQ combinatorics (`U(N, K)`, `V(N, K)`), lossless
//! `cwrs_encode`/`cwrs_decode` bijection, `fits_in32` no-overflow bounds,
//! O(N) static PVQ fast path & O(N*K) fallback, and `log2_frac` (Option R1 Q1).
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
pub const PVQ_MAX_ROW: usize = 14;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const PVQ_TABLE_LEN: usize = 1488;

verus! {

/// Combinatorial quantity `U(n, k)`: number of `n`-vectors of L1 norm `< k` (symmetric for `n, k >= 1`).
pub open spec fn spec_cwrs_u(n: nat, k: nat) -> nat
    decreases n + k,
{
    if n == 0 {
        if k == 0 { 1 } else { 0 }
    } else if k == 0 {
        0
    } else if n == 1 || k == 1 {
        1
    } else {
        spec_cwrs_u((n - 1) as nat, k)
            + spec_cwrs_u(n, (k - 1) as nat)
            + spec_cwrs_u((n - 1) as nat, (k - 1) as nat)
    }
}

/// Cardinality `V(n, k) = U(n, k) + U(n, k + 1)`: number of integer `n`-vectors with L1 norm `k`.
pub open spec fn spec_cwrs_v(n: nat, k: nat) -> nat {
    spec_cwrs_u(n, k) + spec_cwrs_u(n, k + 1)
}

/// Absolute value of an `i32` as a `nat`.
pub open spec fn spec_abs_i32(x: i32) -> nat {
    if x < 0 { (-(x as int)) as nat } else { x as nat }
}

/// L1 norm `sum(|y[i]|)` of a sequence of pulse coordinates.
pub open spec fn spec_l1_norm(y: Seq<i32>) -> nat
    decreases y.len(),
{
    if y.len() == 0 {
        0
    } else {
        spec_abs_i32(y[0]) + spec_l1_norm(y.subrange(1, y.len() as int))
    }
}

/// Exact CWRS recursive encoder mapping a non-empty pulse vector `y` to its index in `[0, V(y.len(), L1(y)))`.
pub open spec fn spec_cwrs_encode(y: Seq<i32>) -> nat
    decreases y.len(),
{
    if y.len() == 0 {
        0
    } else if y.len() == 1 {
        if y[0] < 0 { 1 } else { 0 }
    } else {
        let tail = y.subrange(1, y.len() as int);
        let tail_k = spec_l1_norm(tail);
        let total_k = tail_k + spec_abs_i32(y[0]);
        let base = spec_cwrs_encode(tail) + spec_cwrs_u(y.len(), tail_k);
        if y[0] < 0 {
            base + spec_cwrs_u(y.len(), total_k + 1)
        } else {
            base
        }
    }
}

/// Helper: largest `rem_k <= k` such that `spec_cwrs_u(n, rem_k) <= idx`.
pub open spec fn spec_find_rem_k(n: nat, k: nat, idx: nat) -> nat
    decreases k,
{
    if k == 0 || spec_cwrs_u(n, k) <= idx {
        k
    } else {
        spec_find_rem_k(n, (k - 1) as nat, idx)
    }
}

/// Exact CWRS recursive decoder inverting `spec_cwrs_encode` for `n >= 1`, `idx < V(n, k)`.
pub open spec fn spec_cwrs_decode(n: nat, k: nat, idx: nat) -> Seq<i32>
    decreases n,
{
    if n == 0 {
        Seq::empty()
    } else if n == 1 {
        if k == 0 {
            seq![0i32]
        } else if idx == 0 {
            seq![k as i32]
        } else {
            seq![-(k as int) as i32]
        }
    } else {
        let sign_thresh = spec_cwrs_u(n, k + 1);
        let neg = idx >= sign_thresh;
        let idx1 = if neg { (idx - sign_thresh) as nat } else { idx };
        let rem_k = spec_find_rem_k(n, k, idx1);
        let mag = (k - rem_k) as int;
        let head: i32 = if neg { (-mag) as i32 } else { mag as i32 };
        let next_idx = (idx1 - spec_cwrs_u(n, rem_k)) as nat;
        seq![head].add(spec_cwrs_decode((n - 1) as nat, rem_k, next_idx))
    }
}

/// Biased row offset table matching `CELT_PVQ_U_ROW_OFFSETS`.
pub open spec fn spec_pvq_row_offset(row: nat) -> nat {
    if row == 0 { 0 }
    else if row == 1 { 208 }
    else if row == 2 { 415 }
    else if row == 3 { 621 }
    else if row == 4 { 826 }
    else if row == 5 { 1030 }
    else if row == 6 { 1233 }
    else if row == 7 { 1336 }
    else if row == 8 { 1389 }
    else if row == 9 { 1421 }
    else if row == 10 { 1441 }
    else if row == 11 { 1455 }
    else if row == 12 { 1464 }
    else if row == 13 { 1470 }
    else { 1473 }
}

/// Row length table matching `CELT_PVQ_U_ROW_LENGTHS`.
pub open spec fn spec_pvq_row_len(row: nat) -> nat {
    if row == 0 { 209 }
    else if row == 1 { 208 }
    else if row == 2 { 207 }
    else if row == 3 { 206 }
    else if row == 4 { 205 }
    else if row == 5 { 204 }
    else if row == 6 { 104 }
    else if row == 7 { 54 }
    else if row == 8 { 33 }
    else if row == 9 { 21 }
    else if row == 10 { 15 }
    else if row == 11 { 10 }
    else if row == 12 { 7 }
    else if row == 13 { 4 }
    else { 1 }
}

/// Predicate asserting that a 1,488-entry static table stores exact `spec_cwrs_u(r, c)` values.
pub open spec fn spec_valid_pvq_table(table: Seq<u32>) -> bool {
    table.len() == PVQ_TABLE_LEN
        && forall|r: nat, c: nat|
            r <= PVQ_MAX_ROW && r <= c && c < r + spec_pvq_row_len(r)
                ==> (#[trigger] table[(spec_pvq_row_offset(r) + c) as int]) as nat == spec_cwrs_u(r, c)
}

/// Exact `MAX_N[0..=14]` from `celt/rate.c::fits_in32`.
pub open spec fn spec_max_n(k: int) -> int {
    if k <= 2 { 32767 }
    else if k == 3 { 1476 }
    else if k == 4 { 283 }
    else if k == 5 { 109 }
    else if k == 6 { 60 }
    else if k == 7 { 40 }
    else if k == 8 { 29 }
    else if k == 9 { 24 }
    else if k == 10 { 20 }
    else if k == 11 { 18 }
    else if k == 12 { 16 }
    else if k == 13 { 14 }
    else { 13 }
}

/// Exact `MAX_K[0..=14]` from `celt/rate.c::fits_in32`.
pub open spec fn spec_max_k(n: int) -> int {
    if n <= 3 { 32767 }
    else if n == 4 { 1172 }
    else if n == 5 { 238 }
    else if n == 6 { 95 }
    else if n == 7 { 53 }
    else if n == 8 { 36 }
    else if n == 9 { 27 }
    else if n == 10 { 22 }
    else if n == 11 { 18 }
    else if n == 12 { 16 }
    else if n == 13 { 15 }
    else { 13 }
}

/// Exact specification of `fits_in32(n, k)`.
pub open spec fn spec_fits_in32(n: int, k: int) -> bool {
    if n >= 14 {
        if k >= 14 {
            false
        } else {
            n <= spec_max_n(k)
        }
    } else {
        k <= spec_max_k(n)
    }
}

/// Linear DP row evaluator `spec_u_row(n, len)[k] == spec_cwrs_u(n, k)` for `0 <= k < len`,
/// avoiding exponential recursion unfolding for `n in 8..=14`.
pub open spec fn spec_unext_step(prev: Seq<nat>, ui0: nat, len: nat) -> Seq<nat>
    decreases len,
{
    if len == 0 {
        Seq::empty()
    } else if len == 1 {
        seq![ui0]
    } else {
        let prefix = spec_unext_step(prev, ui0, (len - 1) as nat);
        let j = (len - 1) as int;
        let last_new = prefix[(len - 2) as int];
        prefix.push(prev[j] + prev[j - 1] + last_new)
    }
}

pub open spec fn spec_u_row(n: nat, len: nat) -> Seq<nat>
    decreases n,
{
    if n == 0 {
        Seq::new(len, |k: int| if k == 0 { 1nat } else { 0nat })
    } else if n == 1 {
        Seq::new(len, |k: int| if k == 0 { 0nat } else { 1nat })
    } else {
        spec_unext_step(spec_u_row((n - 1) as nat, len), 0nat, len)
    }
}

/// Proof: `U(n, k) == U(k, n)` for all `n, k`.
pub proof fn lemma_u_symmetry(n: nat, k: nat)
    ensures
        spec_cwrs_u(n, k) == spec_cwrs_u(k, n),
    decreases n + k,
{
    if n > 1 && k > 1 {
        lemma_u_symmetry((n - 1) as nat, k);
        lemma_u_symmetry(n, (k - 1) as nat);
        lemma_u_symmetry((n - 1) as nat, (k - 1) as nat);
    }
}

/// Proof: `U(1, k) == 1` for `k >= 1` and `V(1, k) == 2` for `k >= 1`.
pub proof fn lemma_u_base_n1(k: nat)
    requires
        k >= 1,
    ensures
        spec_cwrs_u(1, k) == 1,
        spec_cwrs_v(1, k) == 2,
{
}

/// Proof: `U(2, k) == 2*k - 1` for `k >= 1`.
pub proof fn lemma_u_base_n2_u(k: nat)
    requires
        k >= 1,
    ensures
        spec_cwrs_u(2, k) == (2 * k - 1) as nat,
    decreases k,
{
    if k == 1 {
        assert(spec_cwrs_u(2, 1) == 1);
    } else {
        lemma_u_base_n2_u((k - 1) as nat);
        assert(spec_cwrs_u(1, k) == 1);
        assert(spec_cwrs_u(1, (k - 1) as nat) == 1);
        assert(spec_cwrs_u(2, k) == spec_cwrs_u(1, k) + spec_cwrs_u(2, (k - 1) as nat) + spec_cwrs_u(1, (k - 1) as nat));
    }
}

/// Proof: `U(2, k) == 2*k - 1` and `V(2, k) == 4*k` for `k >= 1`.
pub proof fn lemma_u_base_n2(k: nat)
    requires
        k >= 1,
    ensures
        spec_cwrs_u(2, k) == (2 * k - 1) as nat,
        spec_cwrs_v(2, k) == 4 * k,
{
    lemma_u_base_n2_u(k);
    lemma_u_base_n2_u(k + 1);
}

/// Proof: `U(n, k) >= 1` whenever `n >= 1 && k >= 1`.
pub proof fn lemma_u_pos(n: nat, k: nat)
    requires
        n >= 1,
        k >= 1,
    ensures
        spec_cwrs_u(n, k) >= 1,
    decreases n + k,
{
    if n > 1 && k > 1 {
        lemma_u_pos((n - 1) as nat, k);
    }
}

/// Proof: `U(n, k + 1) == U(n, k) + V(n - 1, k)` for `n >= 2`.
pub proof fn lemma_u_sum_v(n: nat, k: nat)
    requires
        n >= 2,
    ensures
        spec_cwrs_u(n, k + 1) == spec_cwrs_u(n, k) + spec_cwrs_v((n - 1) as nat, k),
{
    if k == 0 {
        assert(spec_cwrs_u(n, 0) == 0);
        assert(spec_cwrs_u(n, 1) == 1);
        assert(spec_cwrs_u((n - 1) as nat, 0) == 0);
        assert(spec_cwrs_u((n - 1) as nat, 1) == 1);
    }
}

/// Proof: `U(n, k)` is strictly increasing in `k` for `n >= 2`.
pub proof fn lemma_u_strictly_increasing_k(n: nat, k1: nat, k2: nat)
    requires
        n >= 2,
        k1 < k2,
    ensures
        spec_cwrs_u(n, k1) < spec_cwrs_u(n, k2),
    decreases k2 - k1,
{
    lemma_u_sum_v(n, k1);
    lemma_u_pos((n - 1) as nat, k1 + 1);
    if k1 + 1 < k2 {
        lemma_u_strictly_increasing_k(n, k1 + 1, k2);
    }
}

/// Proof: `U(n, k)` is non-decreasing in `n` (and `V(n, k)` non-decreasing in both `n` and `k`).
pub proof fn lemma_u_monotone_n(n1: nat, n2: nat, k: nat)
    requires
        1 <= n1 <= n2,
        k >= 1,
    ensures
        spec_cwrs_u(n1, k) <= spec_cwrs_u(n2, k),
    decreases n2 - n1,
{
    if n1 < n2 {
        lemma_u_monotone_n(n1, (n2 - 1) as nat, k);
    }
}

/// Proof: `V(n, k)` is monotonically non-decreasing in both `n >= 1` and `k >= 1`.
pub proof fn lemma_v_monotone(n1: nat, k1: nat, n2: nat, k2: nat)
    requires
        1 <= n1 <= n2,
        1 <= k1 <= k2,
    ensures
        spec_cwrs_v(n1, k1) <= spec_cwrs_v(n2, k2),
{
    lemma_u_monotone_n(n1, n2, k1);
    lemma_u_monotone_n(n1, n2, k1 + 1);
    if k1 < k2 {
        if n2 == 1 {
            lemma_u_base_n1(k1);
            lemma_u_base_n1(k2);
        } else {
            lemma_u_strictly_increasing_k(n2, k1, k2);
            lemma_u_strictly_increasing_k(n2, k1 + 1, k2 + 1);
        }
    }
}

/// Closed-form polynomials for `n = 3, 4` (handles large `k <= 32767` / `n <= 1476` instantaneously).
pub proof fn lemma_u_poly_n3(k: nat)
    requires k >= 1,
    ensures spec_cwrs_u(3, k) == (2 * k * k - 2 * k + 1) as nat,
    decreases k,
{
    if k == 1 {
        assert(spec_cwrs_u(3, 1) == 1);
    } else {
        lemma_u_poly_n3((k - 1) as nat);
        lemma_u_base_n2_u(k);
        lemma_u_base_n2_u((k - 1) as nat);
        assert(spec_cwrs_u(3, k) == spec_cwrs_u(2, k) + spec_cwrs_u(3, (k - 1) as nat) + spec_cwrs_u(2, (k - 1) as nat));
        let km = (k - 1) as int;
        assert(
            2 * k * k - 2 * k + 1 >= 1
                && 2 * km * km - 2 * km + 1 >= 1
                && (2 * k - 1) + (2 * km * km - 2 * km + 1) + (2 * km - 1) == 2 * k * k - 2 * k + 1
        ) by (nonlinear_arith) requires k > 1, km == k - 1;
    }
}

pub proof fn lemma_u_poly_n4(k: nat)
    requires k >= 1,
    ensures 3 * spec_cwrs_u(4, k) == (4 * k * k * k - 6 * k * k + 8 * k - 3) as nat,
    decreases k,
{
    if k == 1 {
        assert(spec_cwrs_u(4, 1) == 1);
    } else {
        lemma_u_poly_n4((k - 1) as nat);
        lemma_u_poly_n3(k);
        lemma_u_poly_n3((k - 1) as nat);
        assert(spec_cwrs_u(4, k) == spec_cwrs_u(3, k) + spec_cwrs_u(4, (k - 1) as nat) + spec_cwrs_u(3, (k - 1) as nat));
        let km = (k - 1) as int;
        assert(
            4 * k * k * k - 6 * k * k + 8 * k - 3 >= 3
                && 4 * km * km * km - 6 * km * km + 8 * km - 3 >= 3
                && 2 * k * k - 2 * k + 1 >= 1
                && 2 * km * km - 2 * km + 1 >= 1
                && 3 * (2 * k * k - 2 * k + 1)
                    + (4 * km * km * km - 6 * km * km + 8 * km - 3)
                    + 3 * (2 * km * km - 2 * km + 1)
                    == 4 * k * k * k - 6 * k * k + 8 * k - 3
        ) by (nonlinear_arith) requires k > 1, km == k - 1;
    }
}

/// Proof: `spec_unext_step` matches `spec_cwrs_u(n, k)` for every element in `0..len`.
pub proof fn lemma_unext_step_matches(n: nat, prev: Seq<nat>, len: nat)
    requires
        n >= 2,
        len <= prev.len(),
        forall|k: int| 0 <= k < len ==> prev[k] == spec_cwrs_u((n - 1) as nat, k as nat),
    ensures
        spec_unext_step(prev, 0nat, len).len() == len,
        forall|k: int| 0 <= k < len ==> spec_unext_step(prev, 0nat, len)[k] == spec_cwrs_u(n, k as nat),
    decreases len,
{
    if len == 0 {
    } else if len == 1 {
        assert(spec_cwrs_u(n, 0) == 0);
    } else {
        lemma_unext_step_matches(n, prev, (len - 1) as nat);
        let prefix = spec_unext_step(prev, 0nat, (len - 1) as nat);
        let j = (len - 1) as int;
        assert(prefix[j - 1] == spec_cwrs_u(n, (j - 1) as nat));
        assert(prev[j] == spec_cwrs_u((n - 1) as nat, j as nat));
        assert(prev[j - 1] == spec_cwrs_u((n - 1) as nat, (j - 1) as nat));
        if j == 1 {
            assert(spec_cwrs_u((n - 1) as nat, 1) == 1);
            assert(spec_cwrs_u((n - 1) as nat, 0) == 0);
            assert(spec_cwrs_u(n, 0) == 0);
            assert(spec_cwrs_u(n, 1) == 1);
        }
    }
}

/// Proof: `spec_u_row(n, len)[k] == spec_cwrs_u(n, k)` for all `0 <= k < len`.
pub proof fn lemma_u_row_matches_spec(n: nat, len: nat)
    ensures
        spec_u_row(n, len).len() == len,
        forall|k: int| 0 <= k < len ==> spec_u_row(n, len)[k] == spec_cwrs_u(n, k as nat),
    decreases n,
{
    if n >= 2 {
        lemma_u_row_matches_spec((n - 1) as nat, len);
        lemma_unext_step_matches(n, spec_u_row((n - 1) as nat, len), len);
    }
}

/// Concrete DP witnesses for `n = 5..=14` and `k = 4..=13` boundary points of `fits_in32` & `CELT_PVQ_U_DATA`.
pub proof fn lemma_fits_in32_dp_witnesses()
    ensures
        spec_cwrs_v(5, 238) <= u32::MAX as nat,
        spec_cwrs_v(6, 95) <= u32::MAX as nat,
        spec_cwrs_v(7, 53) <= u32::MAX as nat,
        spec_cwrs_v(8, 36) <= u32::MAX as nat,
        spec_cwrs_v(9, 27) <= u32::MAX as nat,
        spec_cwrs_v(10, 22) <= u32::MAX as nat,
        spec_cwrs_v(11, 18) <= u32::MAX as nat,
        spec_cwrs_v(12, 16) <= u32::MAX as nat,
        spec_cwrs_v(13, 15) <= u32::MAX as nat,
        spec_cwrs_v(14, 13) <= u32::MAX as nat,
        spec_cwrs_v(283, 4) <= u32::MAX as nat,
        spec_cwrs_v(109, 5) <= u32::MAX as nat,
        spec_cwrs_v(60, 6) <= u32::MAX as nat,
        spec_cwrs_v(40, 7) <= u32::MAX as nat,
        spec_cwrs_v(29, 8) <= u32::MAX as nat,
        spec_cwrs_v(24, 9) <= u32::MAX as nat,
        spec_cwrs_v(20, 10) <= u32::MAX as nat,
        spec_cwrs_v(18, 11) <= u32::MAX as nat,
        spec_cwrs_v(16, 12) <= u32::MAX as nat,
        spec_cwrs_u(5, 208) <= u32::MAX as nat,
        spec_cwrs_u(6, 109) <= u32::MAX as nat,
        spec_cwrs_u(7, 60) <= u32::MAX as nat,
        spec_cwrs_u(8, 40) <= u32::MAX as nat,
        spec_cwrs_u(9, 29) <= u32::MAX as nat,
        spec_cwrs_u(10, 24) <= u32::MAX as nat,
        spec_cwrs_u(11, 20) <= u32::MAX as nat,
        spec_cwrs_u(12, 18) <= u32::MAX as nat,
        spec_cwrs_u(13, 16) <= u32::MAX as nat,
        spec_cwrs_u(14, 14) <= u32::MAX as nat,
{
    lemma_u_row_matches_spec(4, 284);
    lemma_u_row_matches_spec(5, 284);
    lemma_u_row_matches_spec(6, 110);
    lemma_u_row_matches_spec(7, 61);
    lemma_u_row_matches_spec(8, 41);
    lemma_u_row_matches_spec(9, 30);
    lemma_u_row_matches_spec(10, 25);
    lemma_u_row_matches_spec(11, 21);
    lemma_u_row_matches_spec(12, 19);
    lemma_u_row_matches_spec(13, 17);
    lemma_u_row_matches_spec(14, 15);
    assert(spec_u_row(4, 284)[283] + spec_u_row(5, 284)[283] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(5, 284)[238] + spec_u_row(5, 284)[239] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(5, 284)[208] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(5, 284)[109] + spec_u_row(6, 110)[109] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(6, 110)[95] + spec_u_row(6, 110)[96] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(6, 110)[109] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(6, 110)[60] + spec_u_row(7, 61)[60] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(7, 61)[53] + spec_u_row(7, 61)[54] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(7, 61)[60] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(7, 61)[40] + spec_u_row(8, 41)[40] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(8, 41)[36] + spec_u_row(8, 41)[37] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(8, 41)[40] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(8, 41)[29] + spec_u_row(9, 30)[29] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(9, 30)[27] + spec_u_row(9, 30)[28] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(9, 30)[29] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(9, 30)[24] + spec_u_row(10, 25)[24] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(10, 25)[22] + spec_u_row(10, 25)[23] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(10, 25)[24] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(10, 25)[20] + spec_u_row(11, 21)[20] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(11, 21)[18] + spec_u_row(11, 21)[19] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(11, 21)[20] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(11, 21)[18] + spec_u_row(12, 19)[18] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(12, 19)[16] + spec_u_row(12, 19)[17] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(12, 19)[18] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(12, 19)[16] + spec_u_row(13, 17)[16] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(13, 17)[15] + spec_u_row(13, 17)[16] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(13, 17)[16] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(14, 15)[13] + spec_u_row(14, 15)[14] <= 4_294_967_295nat) by (compute_only);
    assert(spec_u_row(14, 15)[14] <= 4_294_967_295nat) by (compute_only);
    lemma_u_symmetry(283, 4);
    lemma_u_symmetry(283, 5);
    lemma_u_symmetry(109, 5);
    lemma_u_symmetry(109, 6);
    lemma_u_symmetry(60, 6);
    lemma_u_symmetry(60, 7);
    lemma_u_symmetry(40, 7);
    lemma_u_symmetry(40, 8);
    lemma_u_symmetry(29, 8);
    lemma_u_symmetry(29, 9);
    lemma_u_symmetry(24, 9);
    lemma_u_symmetry(24, 10);
    lemma_u_symmetry(20, 10);
    lemma_u_symmetry(20, 11);
    lemma_u_symmetry(18, 11);
    lemma_u_symmetry(18, 12);
    lemma_u_symmetry(16, 12);
    lemma_u_symmetry(16, 13);
}

/// Theorem: `fits_in32(n, k)` guarantees `V(n, k) <= u32::MAX` for ALL non-negative `(n, k)`.
pub proof fn theorem_fits_in32_sound(n: nat, k: nat)
    requires
        n >= 1,
        k >= 1,
        spec_fits_in32(n as int, k as int),
    ensures
        spec_cwrs_v(n, k) <= u32::MAX as nat,
{
    if n == 1 {
        lemma_u_base_n1(k);
    } else if n == 2 {
        lemma_u_base_n2(k);
    } else if n == 3 {
        lemma_v_monotone(3, k, 3, 32767);
        lemma_u_poly_n3(32767);
        lemma_u_poly_n3(32768);
    } else if n == 4 {
        lemma_v_monotone(4, k, 4, 1172);
        lemma_u_poly_n4(1172);
        lemma_u_poly_n4(1173);
    } else if n <= 13 {
        lemma_fits_in32_dp_witnesses();
        if n == 5 { lemma_v_monotone(5, k, 5, 238); }
        else if n == 6 { lemma_v_monotone(6, k, 6, 95); }
        else if n == 7 { lemma_v_monotone(7, k, 7, 53); }
        else if n == 8 { lemma_v_monotone(8, k, 8, 36); }
        else if n == 9 { lemma_v_monotone(9, k, 9, 27); }
        else if n == 10 { lemma_v_monotone(10, k, 10, 22); }
        else if n == 11 { lemma_v_monotone(11, k, 11, 18); }
        else if n == 12 { lemma_v_monotone(12, k, 12, 16); }
        else { lemma_v_monotone(13, k, 13, 15); }
    } else {
        // n >= 14 and k <= 13
        if k == 1 {
            lemma_u_symmetry(n, 1);
            lemma_u_symmetry(n, 2);
            lemma_u_base_n1(n);
            lemma_u_base_n2_u(n);
        } else if k == 2 {
            lemma_v_monotone(n, 2, 32767, 2);
            lemma_u_symmetry(32767, 2);
            lemma_u_symmetry(32767, 3);
            lemma_u_base_n2_u(32767);
            lemma_u_poly_n3(32767);
        } else if k == 3 {
            lemma_v_monotone(n, 3, 1476, 3);
            lemma_u_symmetry(1476, 3);
            lemma_u_symmetry(1476, 4);
            lemma_u_poly_n3(1476);
            lemma_u_poly_n4(1476);
        } else {
            lemma_fits_in32_dp_witnesses();
            if k == 4 { lemma_v_monotone(n, 4, 283, 4); }
            else if k == 5 { lemma_v_monotone(n, 5, 109, 5); }
            else if k == 6 { lemma_v_monotone(n, 6, 60, 6); }
            else if k == 7 { lemma_v_monotone(n, 7, 40, 7); }
            else if k == 8 { lemma_v_monotone(n, 8, 29, 8); }
            else if k == 9 { lemma_v_monotone(n, 9, 24, 9); }
            else if k == 10 { lemma_v_monotone(n, 10, 20, 10); }
            else if k == 11 { lemma_v_monotone(n, 11, 18, 11); }
            else if k == 12 { lemma_v_monotone(n, 12, 16, 12); }
            else { lemma_v_monotone(n, 13, 14, 13); }
        }
    }
}

/// Theorem: all 1,488 entries of `CELT_PVQ_U_DATA` (`0 <= r <= 14`, `r <= c < r + row_len(r)`) fit in `u32`.
pub proof fn theorem_pvq_table_entries_fit_u32(r: nat, c: nat)
    requires
        r <= PVQ_MAX_ROW,
        r <= c < r + spec_pvq_row_len(r),
    ensures
        spec_cwrs_u(r, c) <= u32::MAX as nat,
{
    if r == 0 || r == 1 {
    } else if r == 2 {
        lemma_u_base_n2_u(c);
    } else if r == 3 {
        if c < 208 { lemma_u_strictly_increasing_k(3, c, 208); }
        lemma_u_poly_n3(208);
    } else if r == 4 {
        if c < 208 { lemma_u_strictly_increasing_k(4, c, 208); }
        lemma_u_poly_n4(208);
    } else {
        lemma_fits_in32_dp_witnesses();
        let max_c = (r + spec_pvq_row_len(r) - 1) as nat;
        if c < max_c {
            lemma_u_strictly_increasing_k(r, c, max_c);
        }
    }
}

/// Proof: `spec_cwrs_encode(y) < V(y.len(), L1(y))` for any non-empty vector `y`.
pub proof fn lemma_cwrs_encode_in_range(y: Seq<i32>)
    requires
        y.len() >= 1,
    ensures
        spec_cwrs_encode(y) < spec_cwrs_v(y.len(), spec_l1_norm(y)),
    decreases y.len(),
{
    let n = y.len();
    let k = spec_l1_norm(y);
    if n == 1 {
        assert(y.subrange(1, 1) =~= Seq::<i32>::empty());
        assert(k == spec_abs_i32(y[0]));
        if k == 0 {
            assert(y[0] == 0);
            assert(spec_cwrs_v(1, 0) == 1);
        } else {
            lemma_u_base_n1(k);
        }
    } else {
        let tail = y.subrange(1, n as int);
        let tail_k = spec_l1_norm(tail);
        lemma_cwrs_encode_in_range(tail);
        lemma_u_sum_v(n, tail_k);
        let base = spec_cwrs_encode(tail) + spec_cwrs_u(n, tail_k);
        assert(base < spec_cwrs_u(n, tail_k + 1));
        if y[0] == 0 {
            assert(k == tail_k);
            assert(spec_cwrs_u(n, k + 1) <= spec_cwrs_v(n, k));
        } else if y[0] > 0 {
            assert(tail_k + 1 <= k);
            if tail_k + 1 < k {
                lemma_u_strictly_increasing_k(n, tail_k + 1, k);
            }
            lemma_u_strictly_increasing_k(n, k, k + 1);
            assert(base < spec_cwrs_u(n, k));
        } else {
            assert(tail_k + 1 <= k);
            if tail_k + 1 < k {
                lemma_u_strictly_increasing_k(n, tail_k + 1, k);
            }
            assert(base < spec_cwrs_u(n, k));
        }
    }
}

/// Proof: `spec_find_rem_k(n, k, idx)` returns the unique `rem_k <= k` with `U(n, rem_k) <= idx < U(n, rem_k + 1)`.
pub proof fn lemma_find_rem_k_spec(n: nat, k: nat, idx: nat)
    requires
        n >= 2,
        idx < spec_cwrs_u(n, k + 1),
    ensures
        ({
            let r = spec_find_rem_k(n, k, idx);
            r <= k
                && spec_cwrs_u(n, r) <= idx
                && idx < spec_cwrs_u(n, r + 1)
                && (idx - spec_cwrs_u(n, r)) < spec_cwrs_v((n - 1) as nat, r)
        }),
    decreases k,
{
    if k == 0 {
        assert(spec_cwrs_u(n, 0) == 0);
        lemma_u_sum_v(n, 0);
    } else if spec_cwrs_u(n, k) <= idx {
        lemma_u_sum_v(n, k);
    } else {
        lemma_find_rem_k_spec(n, (k - 1) as nat, idx);
    }
}

/// Proof: uniqueness of `spec_find_rem_k`: if `r <= k` satisfies `U(n, r) <= idx < U(n, r + 1)`, then `spec_find_rem_k(n, k, idx) == r`.
pub proof fn lemma_find_rem_k_unique(n: nat, k: nat, idx: nat, r: nat)
    requires
        n >= 2,
        r <= k,
        spec_cwrs_u(n, r) <= idx,
        idx < spec_cwrs_u(n, r + 1),
    ensures
        spec_find_rem_k(n, k, idx) == r,
    decreases k,
{
    if r == k {
    } else {
        assert(r + 1 <= k);
        if r + 1 < k {
            lemma_u_strictly_increasing_k(n, r + 1, k);
        }
        assert(idx < spec_cwrs_u(n, k));
        lemma_find_rem_k_unique(n, (k - 1) as nat, idx, r);
    }
}

/// Proof: `spec_cwrs_decode(n, k, idx)` produces a length-`n` vector of exact L1 norm `k`.
pub proof fn lemma_cwrs_decode_l1_norm(n: nat, k: nat, idx: nat)
    requires
        n >= 1,
        k <= i32::MAX as nat,
        idx < spec_cwrs_v(n, k),
    ensures
        spec_cwrs_decode(n, k, idx).len() == n,
        spec_l1_norm(spec_cwrs_decode(n, k, idx)) == k,
    decreases n,
{
    if n == 1 {
        let out = spec_cwrs_decode(1, k, idx);
        assert(out.len() == 1);
        assert(out.subrange(1, 1) =~= Seq::<i32>::empty());
        assert(spec_l1_norm(out.subrange(1, 1)) == 0);
        if k == 0 {
            assert(out[0] == 0i32 && spec_abs_i32(out[0]) == 0);
        } else if idx == 0 {
            assert(out[0] == k as i32 && spec_abs_i32(out[0]) == k);
        } else {
            let neg_k: i32 = (-(k as int)) as i32;
            assert(out[0] == neg_k && spec_abs_i32(neg_k) == k);
        }
    } else {
        let sign_thresh = spec_cwrs_u(n, k + 1);
        let neg = idx >= sign_thresh;
        let idx1 = if neg { (idx - sign_thresh) as nat } else { idx };
        if neg {
            assert(idx1 < spec_cwrs_u(n, k));
            lemma_u_strictly_increasing_k(n, k, k + 1);
        }
        lemma_find_rem_k_spec(n, k, idx1);
        let rem_k = spec_find_rem_k(n, k, idx1);
        let next_idx = (idx1 - spec_cwrs_u(n, rem_k)) as nat;
        lemma_cwrs_decode_l1_norm((n - 1) as nat, rem_k, next_idx);
        let out = spec_cwrs_decode(n, k, idx);
        let mag = (k - rem_k) as int;
        let head: i32 = if neg { (-mag) as i32 } else { mag as i32 };
        assert(out.len() == n && out[0] == head && spec_abs_i32(head) == (k - rem_k) as nat);
        assert(out.subrange(1, out.len() as int) =~= spec_cwrs_decode((n - 1) as nat, rem_k, next_idx));
    }
}

/// Bijection Theorem 1: `encode(decode(n, k, idx)) == idx` for all `n >= 1`, `k <= i32::MAX`, `idx < V(n, k)`.
pub proof fn theorem_cwrs_encode_decode_inverse(n: nat, k: nat, idx: nat)
    requires
        n >= 1,
        k <= i32::MAX as nat,
        idx < spec_cwrs_v(n, k),
    ensures
        spec_cwrs_encode(spec_cwrs_decode(n, k, idx)) == idx,
    decreases n,
{
    if n == 1 {
        if k == 0 {
            assert(spec_cwrs_v(1, 0) == 1);
        } else {
            lemma_u_base_n1(k);
        }
    } else {
        let sign_thresh = spec_cwrs_u(n, k + 1);
        let neg = idx >= sign_thresh;
        let idx1 = if neg { (idx - sign_thresh) as nat } else { idx };
        if neg {
            assert(idx1 < spec_cwrs_u(n, k));
            lemma_u_strictly_increasing_k(n, k, k + 1);
        }
        lemma_find_rem_k_spec(n, k, idx1);
        let rem_k = spec_find_rem_k(n, k, idx1);
        let next_idx = (idx1 - spec_cwrs_u(n, rem_k)) as nat;
        if neg {
            // Note: when neg, idx1 < U(n, k), so rem_k < k, hence mag = k - rem_k >= 1, so head < 0!
            assert(rem_k < k);
        }
        lemma_cwrs_decode_l1_norm((n - 1) as nat, rem_k, next_idx);
        theorem_cwrs_encode_decode_inverse((n - 1) as nat, rem_k, next_idx);
        let out = spec_cwrs_decode(n, k, idx);
        assert(out.subrange(1, out.len() as int) =~= spec_cwrs_decode((n - 1) as nat, rem_k, next_idx));
    }
}

/// Bijection Theorem 2: `decode(y.len(), L1(y), encode(y)) =~= y` for any non-empty `y` with `L1(y) <= i32::MAX`.
pub proof fn theorem_cwrs_decode_encode_inverse(y: Seq<i32>)
    requires
        y.len() >= 1,
        spec_l1_norm(y) <= i32::MAX as nat,
    ensures
        spec_cwrs_decode(y.len(), spec_l1_norm(y), spec_cwrs_encode(y)) =~= y,
    decreases y.len(),
{
    let n = y.len();
    let k = spec_l1_norm(y);
    let idx = spec_cwrs_encode(y);
    if n == 1 {
        assert(y.subrange(1, 1) =~= Seq::<i32>::empty());
        assert(k == spec_abs_i32(y[0]));
        assert(spec_cwrs_decode(1, k, idx) =~= y);
    } else {
        let tail = y.subrange(1, n as int);
        let tail_k = spec_l1_norm(tail);
        let tail_idx = spec_cwrs_encode(tail);
        lemma_cwrs_encode_in_range(tail);
        lemma_u_sum_v(n, tail_k);
        let base = tail_idx + spec_cwrs_u(n, tail_k);
        assert(base < spec_cwrs_u(n, tail_k + 1));
        if y[0] == 0 {
            assert(k == tail_k);
            assert(idx == base < spec_cwrs_u(n, k + 1));
            lemma_find_rem_k_unique(n, k, idx, tail_k);
        } else if y[0] > 0 {
            assert(tail_k + 1 <= k);
            if tail_k + 1 < k {
                lemma_u_strictly_increasing_k(n, tail_k + 1, k);
            }
            lemma_u_strictly_increasing_k(n, k, k + 1);
            assert(idx == base < spec_cwrs_u(n, k + 1));
            lemma_find_rem_k_unique(n, k, idx, tail_k);
        } else {
            assert(tail_k + 1 <= k);
            if tail_k + 1 < k {
                lemma_u_strictly_increasing_k(n, tail_k + 1, k);
            }
            assert(idx == base + spec_cwrs_u(n, k + 1));
            lemma_find_rem_k_unique(n, k, base, tail_k);
        }
        theorem_cwrs_decode_encode_inverse(tail);
        assert(seq![y[0]].add(tail) =~= y);
    }
}

/// Helper: exact `ec_ilog` spec for standalone `log2_frac_verified`.
pub open spec fn spec_ilog32(v: nat) -> nat
    decreases v,
{
    if v == 0 { 0 } else { 1 + spec_ilog32(v / 2) }
}

pub proof fn lemma_ilog32_bv(v: u32)
    ensures
        ({
            let r0: u32 = if v != 0 { 1 } else { 0 };
            let m1: u32 = if (v & 0xFFFF_0000u32) != 0 { 16 } else { 0 };
            let v1: u32 = v >> m1;
            let r1: u32 = r0 | m1;
            let m2: u32 = if (v1 & 0xFF00u32) != 0 { 8 } else { 0 };
            let v2: u32 = v1 >> m2;
            let r2: u32 = r1 | m2;
            let m3: u32 = if (v2 & 0xF0u32) != 0 { 4 } else { 0 };
            let v3: u32 = v2 >> m3;
            let r3: u32 = r2 | m3;
            let m4: u32 = if (v3 & 0xCu32) != 0 { 2 } else { 0 };
            let v4: u32 = v3 >> m4;
            let r4: u32 = r3 | m4;
            let ret: u32 = add(r4, if (v4 & 0x2u32) != 0 { 1u32 } else { 0u32 });
            (v == 0 <==> ret == 0)
                && r4 <= 31u32
                && ret <= 32u32
                && (v > 0 ==> (1u32 <= ret && v >= (1u32 << sub(ret, 1u32))
                    && (ret < 32u32 ==> v < (1u32 << ret))))
        }),
{
    assert({
        let r0: u32 = if v != 0 { 1 } else { 0 };
        let m1: u32 = if (v & 0xFFFF_0000u32) != 0 { 16 } else { 0 };
        let v1: u32 = v >> m1;
        let r1: u32 = r0 | m1;
        let m2: u32 = if (v1 & 0xFF00u32) != 0 { 8 } else { 0 };
        let v2: u32 = v1 >> m2;
        let r2: u32 = r1 | m2;
        let m3: u32 = if (v2 & 0xF0u32) != 0 { 4 } else { 0 };
        let v3: u32 = v2 >> m3;
        let r3: u32 = r2 | m3;
        let m4: u32 = if (v3 & 0xCu32) != 0 { 2 } else { 0 };
        let v4: u32 = v3 >> m4;
        let r4: u32 = r3 | m4;
        let ret: u32 = add(r4, if (v4 & 0x2u32) != 0 { 1u32 } else { 0u32 });
        (v == 0 <==> ret == 0)
            && r4 <= 31u32
            && ret <= 32u32
            && (v > 0 ==> (1u32 <= ret && v >= (1u32 << sub(ret, 1u32))
                && (ret < 32u32 ==> v < (1u32 << ret))))
    }) by (bit_vector);
}

/// Bit-vector proof for `log2_frac` initial scaling into `0x8000 <= val <= 0x1_0000`.
pub proof fn lemma_log2_frac_init(val: u32, l: u32)
    requires
        val > 0u32,
        1u32 <= l <= 32u32,
        val >= (1u32 << sub(l, 1u32)),
        l < 32u32 ==> val < (1u32 << l),
    ensures
        l > 16u32 ==> (0x8000u32 <= add(sub(val, 1u32) >> sub(l, 16u32), 1u32) <= 0x1_0000u32),
        l <= 16u32 ==> (0x8000u32 <= (val << sub(16u32, l)) <= 0xFFFFu32),
{
    assert(
        (l > 16u32 ==> (0x8000u32 <= add(sub(val, 1u32) >> sub(l, 16u32), 1u32) <= 0x1_0000u32))
            && (l <= 16u32 ==> (0x8000u32 <= (val << sub(16u32, l)) <= 0xFFFFu32))
    ) by (bit_vector)
        requires
            val > 0u32,
            1u32 <= l <= 32u32,
            val >= (1u32 << sub(l, 1u32)),
            l < 32u32 ==> val < (1u32 << l);
}

/// Bit-vector proof for `log2_frac` loop invariant `0x8000 <= val <= 0x1_FFFD`.
pub proof fn lemma_log2_frac_step(val: u32)
    requires
        0x8000u32 <= val <= 0x1_FFFDu32,
    ensures
        ({
            let b: u32 = val >> 16u32;
            let v1: u32 = add(val, b) >> b;
            let v2: u32 = add(mul(v1, v1), 0x7FFFu32) >> 15u32;
            (b == 0u32 || b == 1u32)
                && 0x8000u32 <= v1 <= 0xFFFFu32
                && 0x8000u32 <= v2 <= 0x1_FFFDu32
        }),
{
    assert({
        let b: u32 = val >> 16u32;
        let v1: u32 = add(val, b) >> b;
        let v2: u32 = add(mul(v1, v1), 0x7FFFu32) >> 15u32;
        (b == 0u32 || b == 1u32)
            && 0x8000u32 <= v1 <= 0xFFFFu32
            && 0x8000u32 <= v2 <= 0x1_FFFDu32
    }) by (bit_vector)
        requires
            0x8000u32 <= val <= 0x1_FFFDu32;
}

} // verus!

/// Private standalone 32-bit `ilog` used by `log2_frac_verified`.
#[inline]
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    ensures
        0 <= res <= 32,
        (v == 0) <==> (res == 0),
        v > 0 ==> (1 <= res && v >= (1u32 << ((res - 1) as u32))
            && (res < 32 ==> v < (1u32 << (res as u32)))),
))]
fn cwrs_ilog(v: u32) -> i32 {
    let mut cur = v;
    let mut ret: u32 = if cur != 0 { 1 } else { 0 };
    let mut m: u32 = if (cur & 0xFFFF_0000) != 0 { 16 } else { 0 };
    cur >>= m;
    ret |= m;

    m = if (cur & 0xFF00) != 0 { 8 } else { 0 };
    cur >>= m;
    ret |= m;

    m = if (cur & 0xF0) != 0 { 4 } else { 0 };
    cur >>= m;
    ret |= m;

    m = if (cur & 0xC) != 0 { 2 } else { 0 };
    cur >>= m;
    ret |= m;

    proof! {
        lemma_ilog32_bv(v);
    }
    let res = ret + (if (cur & 0x2) != 0 { 1 } else { 0 });
    res as i32
}

/// Private helper: lookup `CELT_PVQ_U_ROW_OFFSETS[row]` with zero bounds check.
#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires row <= PVQ_MAX_ROW,
    ensures res as nat == spec_pvq_row_offset(row as nat),
))]
fn pvq_row_offset(row: usize) -> usize {
    match row {
        0 => 0,
        1 => 208,
        2 => 415,
        3 => 621,
        4 => 826,
        5 => 1030,
        6 => 1233,
        7 => 1336,
        8 => 1389,
        9 => 1421,
        10 => 1441,
        11 => 1455,
        12 => 1464,
        13 => 1470,
        _ => 1473,
    }
}

/// Private helper: lookup `CELT_PVQ_U_ROW_LENGTHS[row]` with zero bounds check.
#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires row <= PVQ_MAX_ROW,
    ensures res as nat == spec_pvq_row_len(row as nat),
))]
fn pvq_row_len(row: usize) -> usize {
    match row {
        0 => 209,
        1 => 208,
        2 => 207,
        3 => 206,
        4 => 205,
        5 => 204,
        6 => 104,
        7 => 54,
        8 => 33,
        9 => 21,
        10 => 15,
        11 => 10,
        12 => 7,
        13 => 4,
        _ => 1,
    }
}

/// Private helper: lookup `MAX_N[k]` for `0 <= k < 14`.
#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires 0 <= k < 14,
    ensures res as int == spec_max_n(k as int),
))]
fn max_n_entry(k: i32) -> i32 {
    match k {
        0 | 1 | 2 => 32767,
        3 => 1476,
        4 => 283,
        5 => 109,
        6 => 60,
        7 => 40,
        8 => 29,
        9 => 24,
        10 => 20,
        11 => 18,
        12 => 16,
        _ => 14,
    }
}

/// Private helper: lookup `MAX_K[n]` for `0 <= n < 14`.
#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires 0 <= n < 14,
    ensures res as int == spec_max_k(n as int),
))]
fn max_k_entry(n: i32) -> i32 {
    match n {
        0 | 1 | 2 | 3 => 32767,
        4 => 1172,
        5 => 238,
        6 => 95,
        7 => 53,
        8 => 36,
        9 => 27,
        10 => 22,
        11 => 18,
        12 => 16,
        _ => 15,
    }
}

/// Verified `fits_in32(n, k)` proving `V(n, k) <= u32::MAX` whenever `res == true` for `n >= 1, k >= 1`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        n >= 0,
        k >= 0,
    ensures
        res == spec_fits_in32(n as int, k as int),
        (n >= 1 && k >= 1 && res) ==> spec_cwrs_v(n as nat, k as nat) <= u32::MAX as nat,
))]
pub fn fits_in32_verified(n: i32, k: i32) -> bool {
    let ok = if n >= 14 {
        if k >= 14 {
            false
        } else {
            n <= max_n_entry(k)
        }
    } else {
        k <= max_k_entry(n)
    };
    proof! {
        if n >= 1 && k >= 1 && ok {
            theorem_fits_in32_sound(n as nat, k as nat);
        }
    }
    ok
}

/// Verified `log2_frac(val, frac)` with inductive invariant `0x8000 <= val <= 0x1_FFFD` and zero overflow.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        val > 0,
        0 <= frac <= 15,
    ensures
        0 <= res <= (33i32 << (frac as u32)),
))]
pub fn log2_frac_verified(val: u32, frac: i32) -> i32 {
    let l = cwrs_ilog(val);
    let frac_u = frac as u32;
    proof! {
        assert((1i32 << frac_u) >= 1i32 && (33i32 << frac_u) <= 1_081_344i32) by (bit_vector)
            requires frac_u <= 15u32;
    }
    if (val & (val - 1)) != 0 {
        let mut cur = val;
        proof! {
            lemma_log2_frac_init(val, l as u32);
        }
        if l > 16 {
            let l_m16 = (l - 16) as u32;
            let sh_v = (cur - 1) >> l_m16;
            proof! {
                assert(sh_v <= 0xFFFFu32) by (bit_vector)
                    requires
                        val > 0u32,
                        17i32 <= l <= 32i32,
                        l_m16 == ((l - 16i32) as u32),
                        val >= (1u32 << sub(l as u32, 1u32)),
                        l < 32i32 ==> val < (1u32 << (l as u32)),
                        sh_v == (sub(val, 1u32) >> l_m16);
            }
            cur = sh_v + 1;
        } else {
            cur <<= (16 - l) as u32;
        }
        let lm1 = l - 1;
        let mut acc: i32 = lm1 << frac_u;
        let mut current_frac: i32 = frac;
        proof! {
            assert(0 <= acc && acc + (2i32 << frac_u) <= (33i32 << frac_u)
                && (33i32 << frac_u) <= 1_081_344i32)
                by (bit_vector)
                requires
                    0i32 <= lm1 <= 31i32,
                    frac_u <= 15u32,
                    acc == (lm1 << frac_u);
        }
        verus_loop! {
            loop
            spec [
                invariant_except_break
                    0 <= current_frac <= frac <= 15,
                    frac_u == frac as u32,
                    (33i32 << frac_u) <= 1_081_344i32,
                    0x8000u32 <= cur <= 0x1_FFFDu32,
                    0 <= acc,
                    acc + (2i32 << (current_frac as u32)) <= (33i32 << frac_u),
                ensures
                    0 <= acc,
                    acc + 1 <= (33i32 << frac_u),
                    (33i32 << frac_u) <= 1_081_344i32,
                decreases current_frac,
            ]
            {
                proof! {
                    lemma_log2_frac_step(cur);
                }
                let b_u32 = cur >> 16;
                let b = b_u32 as i32;
                let shift = current_frac as u32;
                proof! {
                    assert(0i32 <= (b << shift) <= (1i32 << shift)
                        && (1i32 << shift) <= 32_768i32
                        && (2i32 << shift) == (1i32 << shift) + (1i32 << shift)) by (bit_vector)
                        requires (b == 0i32 || b == 1i32) && shift <= 15u32;
                    if current_frac > 0 {
                        let prev_s = (current_frac - 1) as u32;
                        assert((1i32 << shift) == (2i32 << prev_s)) by (bit_vector)
                            requires 1u32 <= shift <= 15u32 && prev_s == sub(shift, 1u32);
                    }
                }
                acc += b << shift;
                cur = (cur + b_u32) >> b_u32;
                proof! {
                    assert(cur <= 0xFFFFu32);
                    assert((cur as int) * (cur as int) + 0x7FFF <= u32::MAX as int) by (nonlinear_arith)
                        requires cur <= 0xFFFFu32;
                }
                cur = ((cur * cur) + 0x7FFF) >> 15;

                if current_frac <= 0 {
                    proof! {
                        assert((1i32 << 0u32) == 1i32) by (bit_vector);
                    }
                    break;
                }
                current_frac -= 1;
            }
        }
        let extra: i32 = if cur > 0x8000 { 1 } else { 0 };
        acc + extra
    } else {
        let lm1 = l - 1;
        proof! {
            assert(0 <= (lm1 << frac_u) <= (33i32 << frac_u)) by (bit_vector)
                requires 0i32 <= lm1 <= 31i32 && frac_u <= 15u32;
        }
        lm1 << frac_u
    }
}

verus! {
/// Trigger predicate: `u[0..u.len()]` holds `spec_cwrs_u(n, off + k)`.
pub open spec fn spec_is_u_row_slice(u: Seq<u32>, n: nat, off: nat) -> bool {
    forall|k: int| 0 <= k < u.len() ==> (#[trigger] u[k]) as nat == spec_cwrs_u(n, (off + k) as nat)
}
} // verus!

/// Verified `unext(ui, ui0)` advancing a combinatorial row `U(n, ·) -> U(n + 1, ·)` in place.
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        old(ui)@.len() >= 2,
        exists|n: nat, off: nat|
            n >= 1
                && #[trigger] spec_is_u_row_slice(old(ui)@, n, off)
                && ui0 as nat == spec_cwrs_u(n + 1, off)
                && spec_cwrs_u(n + 1, (off + old(ui)@.len() - 1) as nat) <= u32::MAX as nat,
    ensures
        final(ui)@.len() == old(ui)@.len(),
        forall|n: nat, off: nat|
            (n >= 1
                && #[trigger] spec_is_u_row_slice(old(ui)@, n, off)
                && ui0 as nat == spec_cwrs_u(n + 1, off))
            ==> spec_is_u_row_slice(final(ui)@, n + 1, off),
))]
pub fn unext_verified(ui: &mut [u32], ui0: u32) {
    proof_decl! {
        let ghost (gn, goff) = choose|n: nat, off: nat|
            n >= 1
                && #[trigger] spec_is_u_row_slice(old(ui)@, n, off)
                && ui0 as nat == spec_cwrs_u(n + 1, off)
                && spec_cwrs_u(n + 1, (off + old(ui)@.len() - 1) as nat) <= u32::MAX as nat;
    }
    let len = ui.len();
    if len < 2 {
        return;
    }
    let mut prev_new = ui0;
    let mut j: usize = 1;
    verus_while! {
        while (j >= 1 && j < len && j < ui.len())
        spec [
            invariant
                len == ui@.len() == old(ui)@.len(),
                2 <= len,
                1 <= j <= len,
                gn >= 1,
                spec_is_u_row_slice(old(ui)@, gn, goff),
                spec_cwrs_u(gn + 1, (goff + len - 1) as nat) <= u32::MAX as nat,
                prev_new as nat == spec_cwrs_u(gn + 1, (goff + j - 1) as nat),
                forall|k: int| 0 <= k < (j - 1) ==> ui@[k] as nat == spec_cwrs_u(gn + 1, (goff + k) as nat),
                forall|k: int| (j - 1) <= k < len ==> ui@[k] == old(ui)@[k],
            decreases len - j,
        ]
        {
            proof! {
                let target_k = (goff + j) as nat;
                let max_k = (goff + len - 1) as nat;
                if target_k < max_k {
                    lemma_u_strictly_increasing_k(gn + 1, target_k, max_k);
                }
                if target_k == 1 {
                    assert(goff == 0 && j == 1);
                    assert(spec_cwrs_u(gn, 1) == 1);
                    assert(spec_cwrs_u(gn, 0) == 0);
                    assert(spec_cwrs_u(gn + 1, 0) == 0);
                    assert(spec_cwrs_u(gn + 1, 1) == 1);
                }
                assert((ui@[j as int] as nat) + (ui@[(j - 1) as int] as nat) + (prev_new as nat)
                    == spec_cwrs_u(gn + 1, target_k));
            }
            let prev_j = j - 1;
            if prev_j >= ui.len() {
                return;
            }
            let ui1 = ui[j] + ui[prev_j] + prev_new;
            ui[prev_j] = prev_new;
            prev_new = ui1;
            j += 1;
        }
    }
    let last_j = len - 1;
    if last_j < ui.len() {
        ui[last_j] = prev_new;
    }
    proof! {
        assert forall|n: nat, off: nat|
            (n >= 1
                && #[trigger] spec_is_u_row_slice(old(ui)@, n, off)
                && ui0 as nat == spec_cwrs_u(n + 1, off))
            implies spec_is_u_row_slice(ui@, n + 1, off) by {
            lemma_unext_unique(n, off, gn, goff, old(ui)@, ui@, ui0);
        }
    }
}

verus! {

/// Proof helper: `unext` output depends solely on `old(ui)` and `ui0`.
proof fn lemma_unext_unique(
    n: nat,
    off: nat,
    gn: nat,
    goff: nat,
    old_u: Seq<u32>,
    new_u: Seq<u32>,
    ui0: u32,
)
    requires
        n >= 1,
        gn >= 1,
        old_u.len() == new_u.len(),
        old_u.len() >= 2,
        forall|k: int| 0 <= k < old_u.len() ==> old_u[k] as nat == spec_cwrs_u(n, (off + k) as nat),
        forall|k: int| 0 <= k < old_u.len() ==> old_u[k] as nat == spec_cwrs_u(gn, (goff + k) as nat),
        ui0 as nat == spec_cwrs_u(n + 1, off),
        ui0 as nat == spec_cwrs_u(gn + 1, goff),
        forall|k: int| 0 <= k < new_u.len() ==> new_u[k] as nat == spec_cwrs_u(gn + 1, (goff + k) as nat),
    ensures
        forall|k: int| 0 <= k < new_u.len() ==> new_u[k] as nat == spec_cwrs_u(n + 1, (off + k) as nat),
{
    lemma_unext_unique_prefix(n, off, gn, goff, old_u, new_u, ui0, new_u.len());
}

proof fn lemma_unext_unique_prefix(
    n: nat,
    off: nat,
    gn: nat,
    goff: nat,
    old_u: Seq<u32>,
    new_u: Seq<u32>,
    ui0: u32,
    m: nat,
)
    requires
        n >= 1,
        gn >= 1,
        old_u.len() == new_u.len(),
        1 <= m <= old_u.len(),
        forall|k: int| 0 <= k < old_u.len() ==> old_u[k] as nat == spec_cwrs_u(n, (off + k) as nat),
        forall|k: int| 0 <= k < old_u.len() ==> old_u[k] as nat == spec_cwrs_u(gn, (goff + k) as nat),
        ui0 as nat == spec_cwrs_u(n + 1, off),
        ui0 as nat == spec_cwrs_u(gn + 1, goff),
        forall|k: int| 0 <= k < new_u.len() ==> new_u[k] as nat == spec_cwrs_u(gn + 1, (goff + k) as nat),
    ensures
        forall|k: int| 0 <= k < m ==> new_u[k] as nat == spec_cwrs_u(n + 1, (off + k) as nat),
    decreases m,
{
    if m > 1 {
        lemma_unext_unique_prefix(n, off, gn, goff, old_u, new_u, ui0, (m - 1) as nat);
        let j = (m - 1) as int;
        let tk1 = (off + j) as nat;
        let tk2 = (goff + j) as nat;
        assert(spec_cwrs_u(n + 1, tk1) == (old_u[j] as nat) + (old_u[j - 1] as nat) + (new_u[j - 1] as nat)) by {
            if tk1 == 1 {
                assert(off == 0 && j == 1);
            }
        }
        assert(spec_cwrs_u(gn + 1, tk2) == (old_u[j] as nat) + (old_u[j - 1] as nat) + (new_u[j - 1] as nat)) by {
            if tk2 == 1 {
                assert(goff == 0 && j == 1);
            }
        }
    }
}

proof fn lemma_uprev_unique_prefix(
    n: nat,
    gn: nat,
    old_u: Seq<u32>,
    new_u: Seq<u32>,
    m: nat,
)
    requires
        n >= 2,
        gn >= 2,
        old_u.len() == new_u.len(),
        1 <= m <= old_u.len(),
        forall|k: int| 0 <= k < old_u.len() ==> old_u[k] as nat == spec_cwrs_u(n, k as nat),
        forall|k: int| 0 <= k < old_u.len() ==> old_u[k] as nat == spec_cwrs_u(gn, k as nat),
        forall|k: int| 0 <= k < new_u.len() ==> new_u[k] as nat == spec_cwrs_u((gn - 1) as nat, k as nat),
    ensures
        forall|k: int| 0 <= k < m ==> new_u[k] as nat == spec_cwrs_u((n - 1) as nat, k as nat),
    decreases m,
{
    if m == 1 {
        assert(spec_cwrs_u((n - 1) as nat, 0) == 0);
        assert(spec_cwrs_u((gn - 1) as nat, 0) == 0);
        assert(new_u[0] as nat == spec_cwrs_u((gn - 1) as nat, 0));
    } else {
        lemma_uprev_unique_prefix(n, gn, old_u, new_u, (m - 1) as nat);
        let j = (m - 1) as int;
        assert(old_u[j] as nat == spec_cwrs_u(n, j as nat));
        assert(old_u[j] as nat == spec_cwrs_u(gn, j as nat));
        assert(old_u[j - 1] as nat == spec_cwrs_u(n, (j - 1) as nat));
        assert(old_u[j - 1] as nat == spec_cwrs_u(gn, (j - 1) as nat));
        assert(new_u[j - 1] as nat == spec_cwrs_u((n - 1) as nat, (j - 1) as nat));
        assert(new_u[j - 1] as nat == spec_cwrs_u((gn - 1) as nat, (j - 1) as nat));
        assert(new_u[j] as nat == spec_cwrs_u((gn - 1) as nat, j as nat));
        assert(spec_cwrs_u(n, j as nat) == spec_cwrs_u((n - 1) as nat, j as nat)
            + spec_cwrs_u(n, (j - 1) as nat) + spec_cwrs_u((n - 1) as nat, (j - 1) as nat)) by {
            if j == 1 {
                assert(spec_cwrs_u(n, 1) == 1);
                assert(spec_cwrs_u((n - 1) as nat, 1) == 1);
                assert(spec_cwrs_u(n, 0) == 0);
                assert(spec_cwrs_u((n - 1) as nat, 0) == 0);
            }
        }
        assert(spec_cwrs_u(gn, j as nat) == spec_cwrs_u((gn - 1) as nat, j as nat)
            + spec_cwrs_u(gn, (j - 1) as nat) + spec_cwrs_u((gn - 1) as nat, (j - 1) as nat)) by {
            if j == 1 {
                assert(spec_cwrs_u(gn, 1) == 1);
                assert(spec_cwrs_u((gn - 1) as nat, 1) == 1);
                assert(spec_cwrs_u(gn, 0) == 0);
                assert(spec_cwrs_u((gn - 1) as nat, 0) == 0);
            }
        }
    }
}

} // verus!

/// Verified `uprev(ui, ui0)` rewinding `U(n, ·) -> U(n - 1, ·)` in place with zero underflow.
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        old(ui)@.len() >= 2,
        ui0 == 0u32,
        exists|n: nat|
            n >= 2
                && #[trigger] spec_is_u_row_slice(old(ui)@, n, 0),
    ensures
        final(ui)@.len() == old(ui)@.len(),
        forall|n: nat|
            (n >= 2 && #[trigger] spec_is_u_row_slice(old(ui)@, n, 0))
            ==> spec_is_u_row_slice(final(ui)@, (n - 1) as nat, 0),
))]
pub fn uprev_verified(ui: &mut [u32], ui0: u32) {
    proof_decl! {
        let ghost gn = choose|n: nat|
            n >= 2 && #[trigger] spec_is_u_row_slice(old(ui)@, n, 0);
    }
    let len = ui.len();
    if len < 2 {
        return;
    }
    let mut prev_new = ui0;
    let mut j: usize = 1;
    verus_while! {
        while (j >= 1 && j < len && j < ui.len())
        spec [
            invariant
                len == ui@.len() == old(ui)@.len(),
                2 <= len,
                1 <= j <= len,
                gn >= 2,
                spec_is_u_row_slice(old(ui)@, gn, 0),
                prev_new as nat == spec_cwrs_u((gn - 1) as nat, (j - 1) as nat),
                forall|k: int| 0 <= k < (j - 1) ==> ui@[k] as nat == spec_cwrs_u((gn - 1) as nat, k as nat),
                forall|k: int| (j - 1) <= k < len ==> ui@[k] == old(ui)@[k],
            decreases len - j,
        ]
        {
            proof! {
                if j == 1 {
                    assert(spec_cwrs_u(gn, 1) == 1);
                    assert(spec_cwrs_u(gn, 0) == 0);
                    assert(spec_cwrs_u((gn - 1) as nat, 1) == 1);
                    assert(spec_cwrs_u((gn - 1) as nat, 0) == 0);
                }
                assert((ui@[j as int] as nat) == spec_cwrs_u((gn - 1) as nat, j as nat)
                    + (ui@[(j - 1) as int] as nat) + (prev_new as nat));
            }
            let prev_j = j - 1;
            if prev_j >= ui.len() {
                return;
            }
            let ui1 = (ui[j] - ui[prev_j]) - prev_new;
            ui[prev_j] = prev_new;
            prev_new = ui1;
            j += 1;
        }
    }
    let last_j = len - 1;
    if last_j < ui.len() {
        ui[last_j] = prev_new;
    }
    proof! {
        assert forall|n: nat|
            (n >= 2 && #[trigger] spec_is_u_row_slice(old(ui)@, n, 0))
            implies spec_is_u_row_slice(ui@, (n - 1) as nat, 0) by {
            lemma_uprev_unique_prefix(n, gn, old(ui)@, ui@, ui@.len());
        }
    }
}

/// Private helper: advances `u[0..len]` in place from row `n` to `n + 1` (avoids `&mut u[..len]` sub-slicing).
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        2 <= len <= old(u)@.len(),
        n >= 1,
        forall|k: int| 0 <= k < len ==> old(u)@[k] as nat == spec_cwrs_u(n as nat, k as nat),
        spec_cwrs_u((n + 1) as nat, (len - 1) as nat) <= u32::MAX as nat,
    ensures
        final(u)@.len() == old(u)@.len(),
        forall|k: int| 0 <= k < len ==> final(u)@[k] as nat == spec_cwrs_u((n + 1) as nat, k as nat),
))]
#[allow(unused_variables)]
fn unext_prefix_zero(u: &mut [u32], len: usize, n: usize) {
    if len < 2 || len > u.len() {
        return;
    }
    let mut prev_new: u32 = 0;
    let mut j: usize = 1;
    verus_while! {
        while (j >= 1 && j < len && j < u.len())
        spec [
            invariant
                u@.len() == old(u)@.len(),
                2 <= len <= u@.len(),
                1 <= j <= len,
                n >= 1,
                forall|k: int| 0 <= k < len ==> old(u)@[k] as nat == spec_cwrs_u(n as nat, k as nat),
                spec_cwrs_u((n + 1) as nat, (len - 1) as nat) <= u32::MAX as nat,
                prev_new as nat == spec_cwrs_u((n + 1) as nat, (j - 1) as nat),
                forall|k: int| 0 <= k < (j - 1) ==> u@[k] as nat == spec_cwrs_u((n + 1) as nat, k as nat),
                forall|k: int| (j - 1) <= k < len ==> u@[k] == old(u)@[k],
            decreases len - j,
        ]
        {
            proof! {
                if (j as nat) < (len - 1) as nat {
                    lemma_u_strictly_increasing_k((n + 1) as nat, j as nat, (len - 1) as nat);
                }
                if j == 1 {
                    assert(spec_cwrs_u(n as nat, 1) == 1);
                    assert(spec_cwrs_u(n as nat, 0) == 0);
                    assert(spec_cwrs_u((n + 1) as nat, 0) == 0);
                    assert(spec_cwrs_u((n + 1) as nat, 1) == 1);
                }
            }
            let prev_j = j - 1;
            if prev_j >= u.len() {
                return;
            }
            let ui1 = u[j] + u[prev_j] + prev_new;
            u[prev_j] = prev_new;
            prev_new = ui1;
            j += 1;
        }
    }
    let last_j = len - 1;
    if last_j < u.len() {
        u[last_j] = prev_new;
    }
}

/// Private helper: rewinds `u[0..len]` in place from row `n` to `n - 1` (avoids `&mut u[..len]` sub-slicing).
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        2 <= len <= old(u)@.len(),
        n >= 2,
        forall|k: int| 0 <= k < len ==> old(u)@[k] as nat == spec_cwrs_u(n as nat, k as nat),
    ensures
        final(u)@.len() == old(u)@.len(),
        forall|k: int| 0 <= k < len ==> final(u)@[k] as nat == spec_cwrs_u((n - 1) as nat, k as nat),
))]
#[allow(unused_variables)]
fn uprev_prefix_zero(u: &mut [u32], len: usize, n: usize) {
    if len < 2 || len > u.len() {
        return;
    }
    let mut prev_new: u32 = 0;
    let mut j: usize = 1;
    verus_while! {
        while (j >= 1 && j < len && j < u.len())
        spec [
            invariant
                u@.len() == old(u)@.len(),
                2 <= len <= u@.len(),
                1 <= j <= len,
                n >= 2,
                forall|k: int| 0 <= k < len ==> old(u)@[k] as nat == spec_cwrs_u(n as nat, k as nat),
                prev_new as nat == spec_cwrs_u((n - 1) as nat, (j - 1) as nat),
                forall|k: int| 0 <= k < (j - 1) ==> u@[k] as nat == spec_cwrs_u((n - 1) as nat, k as nat),
                forall|k: int| (j - 1) <= k < len ==> u@[k] == old(u)@[k],
            decreases len - j,
        ]
        {
            proof! {
                if j == 1 {
                    assert(spec_cwrs_u(n as nat, 1) == 1);
                    assert(spec_cwrs_u(n as nat, 0) == 0);
                    assert(spec_cwrs_u((n - 1) as nat, 1) == 1);
                    assert(spec_cwrs_u((n - 1) as nat, 0) == 0);
                }
            }
            let prev_j = j - 1;
            if prev_j >= u.len() {
                return;
            }
            let ui1 = (u[j] - u[prev_j]) - prev_new;
            u[prev_j] = prev_new;
            prev_new = ui1;
            j += 1;
        }
    }
    let last_j = len - 1;
    if last_j < u.len() {
        u[last_j] = prev_new;
    }
}

/// Verified `ncwrs_urow(n, k, u)` populating `u[0..=k+1] = U(n, 0..=k+1)` and returning `V(n, k)`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        n >= 2,
        k >= 1,
        k <= usize::MAX - 2,
        old(u)@.len() >= k + 2,
        spec_cwrs_v(n as nat, k as nat) <= u32::MAX as nat,
    ensures
        final(u)@.len() == old(u)@.len(),
        forall|j: int| 0 <= j <= (k + 1) as int ==> final(u)@[j] as nat == spec_cwrs_u(n as nat, j as nat),
        res as nat == spec_cwrs_v(n as nat, k as nat),
))]
pub fn ncwrs_urow_verified(n: usize, k: usize, u: &mut [u32]) -> u32 {
    if k > usize::MAX - 2 {
        return 0;
    }
    let len = k + 2;
    if u.len() < len {
        return 0;
    }
    proof! {
        lemma_v_monotone(2, k as nat, n as nat, k as nat);
        lemma_u_base_n2(k as nat);
    }
    u[0] = 0;
    u[1] = 1;
    let mut idx: usize = 2;
    verus_while! {
        while (idx < len)
        spec [
            invariant
                u@.len() == old(u)@.len(),
                len == k + 2 <= u@.len(),
                2 <= idx <= len,
                k <= 0x3FFF_FFFFusize,
                forall|j: int| 0 <= j < idx ==> u@[j] as nat == spec_cwrs_u(2, j as nat),
            decreases len - idx,
        ]
        {
            let idx_u32 = idx as u32;
            proof! {
                lemma_u_base_n2_u(idx as nat);
                assert(1u32 <= idx_u32 <= 0x4000_0000u32);
                assert((idx_u32 << 1u32) == mul(idx_u32, 2u32) && (idx_u32 << 1u32) >= 2u32) by (bit_vector)
                    requires 1u32 <= idx_u32 <= 0x4000_0000u32;
            }
            u[idx] = (idx_u32 << 1) - 1;
            idx += 1;
        }
    }
    let mut row: usize = 2;
    verus_while! {
        while (row < n)
        spec [
            invariant
                u@.len() == old(u)@.len(),
                len == k + 2 <= u@.len(),
                2 <= row <= n,
                spec_cwrs_v(n as nat, k as nat) <= u32::MAX as nat,
                forall|j: int| 0 <= j < len ==> u@[j] as nat == spec_cwrs_u(row as nat, j as nat),
            decreases n - row,
        ]
        {
            proof! {
                lemma_u_monotone_n((row + 1) as nat, n as nat, (k + 1) as nat);
            }
            unext_prefix_zero(u, len, row);
            row += 1;
        }
    }
    u[k] + u[k + 1]
}

/// Verified O(N*K) CWRS encoder returning `(index, V(n, total_pulses))` matching `spec_cwrs_encode`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        n >= 2,
        total_pulses >= 1,
        total_pulses <= usize::MAX - 2,
        y@.len() >= n,
        old(u)@.len() >= total_pulses + 2,
        spec_l1_norm(y@.subrange(0, n as int)) == total_pulses as nat,
        spec_cwrs_v(n as nat, total_pulses as nat) <= u32::MAX as nat,
    ensures
        final(u)@.len() == old(u)@.len(),
        res.0 as nat == spec_cwrs_encode(y@.subrange(0, n as int)),
        res.1 as nat == spec_cwrs_v(n as nat, total_pulses as nat),
        res.0 < res.1,
))]
pub fn icwrs_verified(y: &[i32], n: usize, total_pulses: usize, u: &mut [u32]) -> (u32, u32) {
    if n < 2 || y.len() < n || total_pulses > usize::MAX - 2 {
        return (0, 0);
    }
    let len = total_pulses + 2;
    if u.len() < len {
        return (0, 0);
    }
    proof! {
        lemma_v_monotone(2, total_pulses as nat, n as nat, total_pulses as nat);
        lemma_u_base_n2(total_pulses as nat);
    }
    u[0] = 0;
    let mut idx: usize = 1;
    verus_while! {
        while (idx < len)
        spec [
            invariant
                u@.len() == old(u)@.len(),
                len == total_pulses + 2 <= u@.len(),
                1 <= idx <= len,
                total_pulses <= 0x3FFF_FFFFusize,
                forall|m: int| 0 <= m < idx ==> u@[m] as nat == spec_cwrs_u(2, m as nat),
            decreases len - idx,
        ]
        {
            let idx_u32 = idx as u32;
            proof! {
                lemma_u_base_n2_u(idx as nat);
                assert(1u32 <= idx_u32 <= 0x4000_0000u32);
                assert((idx_u32 << 1u32) == mul(idx_u32, 2u32) && (idx_u32 << 1u32) >= 2u32) by (bit_vector)
                    requires 1u32 <= idx_u32 <= 0x4000_0000u32;
            }
            u[idx] = (idx_u32 << 1) - 1;
            idx += 1;
        }
    }

    let last = y[n - 1];
    let mut index: u32 = if last < 0 { 1 } else { 0 };
    let pulses_used: usize = if last < 0 { (-(last as i64)) as usize } else { last as usize };

    let mut j: usize = n - 2;
    let yj = y[j];
    let abs_yj: usize = if yj < 0 { (-(yj as i64)) as usize } else { yj as usize };
    proof! {
        let s_all = y@.subrange(0, n as int);
        let s1 = y@.subrange((n - 1) as int, n as int);
        let s2 = y@.subrange((n - 2) as int, n as int);
        assert(s1.len() == 1 && s1[0] == last && s1.subrange(1, 1) =~= Seq::<i32>::empty());
        assert(spec_l1_norm(s1.subrange(1, 1)) == 0);
        assert(spec_cwrs_encode(s1) == (if last < 0 { 1nat } else { 0nat }));
        assert(s2.len() == 2 && s2[0] == yj && s2.subrange(1, 2) =~= s1);
        assert(s_all.subrange((n - 1) as int, n as int) =~= s1);
        assert(s_all.subrange((n - 2) as int, n as int) =~= s2);
        assert(pulses_used as nat == spec_abs_i32(last) && spec_l1_norm(s1) == pulses_used as nat);
        assert(abs_yj as nat == spec_abs_i32(yj) && spec_l1_norm(s2) == (pulses_used as nat) + (abs_yj as nat));
        lemma_l1_suffix_bound(s_all, (n - 1) as nat);
        lemma_l1_suffix_bound(s_all, (n - 2) as nat);
        lemma_cwrs_encode_in_range(s2);
        if spec_l1_norm(s2) == 0 {
            assert(spec_cwrs_v(2, 0) == 1);
        } else {
            lemma_v_monotone(2, spec_l1_norm(s2), n as nat, total_pulses as nat);
        }
    }
    if pulses_used > total_pulses || abs_yj > total_pulses - pulses_used {
        return (0, 0);
    }
    index += u[pulses_used];
    let mut pulses_acc: usize = pulses_used + abs_yj;
    if yj < 0 {
        index += u[pulses_acc + 1];
    }

    verus_while! {
        while (j > 0 && j < n)
        spec [
            invariant
                u@.len() == old(u)@.len(),
                len == total_pulses + 2 <= u@.len(),
                n >= 2,
                0 <= j <= n - 2,
                y@.len() >= n,
                spec_l1_norm(y@.subrange(0, n as int)) == total_pulses as nat,
                spec_cwrs_v(n as nat, total_pulses as nat) <= u32::MAX as nat,
                pulses_acc as nat == spec_l1_norm(y@.subrange(j as int, n as int)),
                pulses_acc <= total_pulses,
                index as nat == spec_cwrs_encode(y@.subrange(j as int, n as int)),
                forall|m: int| 0 <= m < len ==> u@[m] as nat == spec_cwrs_u((n - j) as nat, m as nat),
            decreases j,
        ]
        {
            proof! {
                lemma_u_monotone_n((n - j + 1) as nat, n as nat, (total_pulses + 1) as nat);
            }
            unext_prefix_zero(u, len, n - j);
            j -= 1;
            let cur = y[j];
            let abs_cur: usize = if cur < 0 { (-(cur as i64)) as usize } else { cur as usize };
            proof! {
                let s_all = y@.subrange(0, n as int);
                let sj = y@.subrange(j as int, n as int);
                let sj1 = y@.subrange((j + 1) as int, n as int);
                assert(sj[0] == cur && sj.subrange(1, sj.len() as int) =~= sj1);
                assert(s_all.subrange(j as int, n as int) =~= sj);
                assert(abs_cur as nat == spec_abs_i32(cur));
                assert((pulses_acc as nat) + (abs_cur as nat) == spec_l1_norm(sj));
                lemma_l1_suffix_bound(s_all, j as nat);
                lemma_cwrs_encode_in_range(sj);
                if spec_l1_norm(sj) == 0 {
                    assert(spec_cwrs_v((n - j) as nat, 0) == 1);
                } else {
                    lemma_v_monotone((n - j) as nat, spec_l1_norm(sj), n as nat, total_pulses as nat);
                }
            }
            if pulses_acc > total_pulses || abs_cur > total_pulses - pulses_acc {
                return (0, 0);
            }
            index += u[pulses_acc];
            pulses_acc += abs_cur;
            if cur < 0 {
                index += u[pulses_acc + 1];
            }
        }
    }
    proof! {
        assert(y@.subrange(0, n as int) =~= y@.subrange(j as int, n as int));
        lemma_cwrs_encode_in_range(y@.subrange(0, n as int));
    }
    if pulses_acc >= u.len() || pulses_acc + 1 >= u.len() {
        return (0, 0);
    }
    let nc = u[pulses_acc] + u[pulses_acc + 1];
    (index, nc)
}

verus! {

/// Proof helper: L1 norm of any suffix `y[j..]` is `<= L1(y)`.
proof fn lemma_l1_suffix_bound(y: Seq<i32>, j: nat)
    requires
        j <= y.len(),
    ensures
        spec_l1_norm(y.subrange(j as int, y.len() as int)) <= spec_l1_norm(y),
    decreases j,
{
    if j == 0 {
        assert(y.subrange(0, y.len() as int) =~= y);
    } else {
        let tail = y.subrange(1, y.len() as int);
        lemma_l1_suffix_bound(tail, (j - 1) as nat);
        assert(tail.subrange((j - 1) as int, tail.len() as int) =~= y.subrange(j as int, y.len() as int));
    }
}

} // verus!

/// Verified O(N*K) CWRS decoder writing `y[0..n] =~= spec_cwrs_decode(n, k, index)` with `L1 == k` and exact bijection.
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        n >= 1,
        k <= i32::MAX as usize,
        k <= usize::MAX - 2,
        old(y)@.len() >= n,
        old(u)@.len() >= k + 2,
        forall|j: int| 0 <= j <= (k + 1) as int ==> old(u)@[j] as nat == spec_cwrs_u(n as nat, j as nat),
        (index as nat) < spec_cwrs_v(n as nat, k as nat),
    ensures
        final(y)@.len() == old(y)@.len(),
        final(u)@.len() == old(u)@.len(),
        final(y)@.subrange(0, n as int) =~= spec_cwrs_decode(n as nat, k as nat, index as nat),
        spec_l1_norm(final(y)@.subrange(0, n as int)) == k as nat,
        spec_cwrs_encode(final(y)@.subrange(0, n as int)) == index as nat,
))]
pub fn cwrsi_verified(n: usize, k: usize, index: u32, y: &mut [i32], u: &mut [u32]) {
    if n == 0 || y.len() < n || k > usize::MAX - 2 || u.len() < k + 2 {
        return;
    }
    let mut cur_k = k;
    let mut cur_idx = index;
    let mut pos: usize = 0;
    let last_pos = n - 1;
    verus_while! {
        while (pos < last_pos && pos < y.len())
        spec [
            invariant
                y@.len() == old(y)@.len(),
                u@.len() == old(u)@.len(),
                0 <= pos <= last_pos,
                last_pos == n - 1,
                n <= y@.len(),
                cur_k <= k <= i32::MAX as usize,
                k + 2 <= u@.len(),
                forall|j: int| 0 <= j <= (cur_k + 1) as int ==> u@[j] as nat == spec_cwrs_u((n - pos) as nat, j as nat),
                (cur_idx as nat) < spec_cwrs_v((n - pos) as nat, cur_k as nat),
                y@.subrange(0, pos as int).add(spec_cwrs_decode((n - pos) as nat, cur_k as nat, cur_idx as nat))
                    =~= spec_cwrs_decode(n as nat, k as nat, index as nat),
            decreases last_pos - pos,
        ]
        {
            let rem_n = n - pos;
            if cur_k > k || cur_k + 1 >= u.len() {
                return;
            }
            let sign_threshold = u[cur_k + 1];
            let neg = cur_idx >= sign_threshold;
            if neg {
                cur_idx -= sign_threshold;
            }

            let orig_k = cur_k;
            proof! {
                if neg {
                    lemma_u_strictly_increasing_k(rem_n as nat, orig_k as nat, (orig_k + 1) as nat);
                }
                lemma_find_rem_k_spec(rem_n as nat, orig_k as nat, cur_idx as nat);
            }
            let mut entry = u[cur_k];
            verus_while! {
                while (entry > cur_idx && cur_k > 0 && cur_k < u.len())
                spec [
                    invariant
                        u@.len() == old(u)@.len(),
                        rem_n >= 2,
                        cur_k <= orig_k <= k,
                        k + 2 <= u@.len(),
                        forall|j: int| 0 <= j <= (orig_k + 1) as int ==> u@[j] as nat == spec_cwrs_u(rem_n as nat, j as nat),
                        entry == u@[cur_k as int],
                        (cur_idx as nat) < spec_cwrs_u(rem_n as nat, (cur_k + 1) as nat),
                        spec_find_rem_k(rem_n as nat, cur_k as nat, cur_idx as nat)
                            == spec_find_rem_k(rem_n as nat, orig_k as nat, cur_idx as nat),
                    decreases cur_k,
                ]
                {
                    let next_k = cur_k - 1;
                    if next_k >= u.len() {
                        return;
                    }
                    cur_k = next_k;
                    entry = u[next_k];
                }
            }
            proof! {
                assert(u@[0] as nat == spec_cwrs_u(rem_n as nat, 0));
                assert(cur_k as nat == spec_find_rem_k(rem_n as nat, orig_k as nat, cur_idx as nat));
                lemma_u_sum_v(rem_n as nat, cur_k as nat);
            }
            cur_idx -= entry;
            let mag = (orig_k - cur_k) as i32;
            let value = if neg { -mag } else { mag };
            proof_decl! {
                let ghost pre_y = y@;
            }
            y[pos] = value;
            uprev_prefix_zero(u, cur_k + 2, rem_n);
            proof! {
                assert(y@.subrange(0, pos as int) =~= pre_y.subrange(0, pos as int));
                assert(y@.subrange(0, (pos + 1) as int) =~= y@.subrange(0, pos as int).push(value));
                let next_dec = spec_cwrs_decode((rem_n - 1) as nat, cur_k as nat, cur_idx as nat);
                assert(y@.subrange(0, (pos + 1) as int).add(next_dec)
                    =~= pre_y.subrange(0, pos as int).add(seq![value].add(next_dec)));
            }
            pos += 1;
        }
    }
    // Final coordinate (rem_n == 1)
    proof_decl! {
        let ghost pre_y = y@;
        let ghost saved_idx = cur_idx;
    }
    if cur_k + 1 >= u.len() {
        return;
    }
    let sign_threshold = u[cur_k + 1];
    let neg = cur_idx >= sign_threshold;
    proof! {
        if cur_k == 0 {
            assert(spec_cwrs_u(1, 0) == 0 && spec_cwrs_u(1, 1) == 1 && spec_cwrs_v(1, 0) == 1);
            assert(saved_idx == 0 && !neg);
        } else {
            lemma_u_base_n1(cur_k as nat);
            assert(sign_threshold == 1 && (saved_idx == 0 || saved_idx == 1));
        }
    }
    let final_mag = cur_k as i32;
    let final_val = if neg { -final_mag } else { final_mag };
    y[last_pos] = final_val;
    proof! {
        assert(y@.subrange(0, last_pos as int) =~= pre_y.subrange(0, last_pos as int));
        assert(spec_cwrs_decode(1, cur_k as nat, saved_idx as nat) =~= seq![final_val]);
        assert(y@.subrange(0, n as int) =~= pre_y.subrange(0, last_pos as int).add(seq![final_val]));
        lemma_cwrs_decode_l1_norm(n as nat, k as nat, index as nat);
        theorem_cwrs_encode_decode_inverse(n as nat, k as nat, index as nat);
    }
}

/// Verified O(1) static PVQ table lookup `U(n, k)` matching `spec_cwrs_u(n, k)`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        spec_valid_pvq_table(table@),
    ensures
        match res {
            Some(v) => v as nat == spec_cwrs_u(n as nat, k as nat),
            None => true,
        },
))]
pub fn pvq_u_verified(n: usize, k: usize, table: &[u32]) -> Option<u32> {
    let (row, col) = if n <= k { (n, k) } else { (k, n) };
    if row > PVQ_MAX_ROW {
        return None;
    }
    let offset = pvq_row_offset(row);
    let len = pvq_row_len(row);
    let max_col = row + len - 1;
    if col > max_col {
        return None;
    }
    let idx = offset + col;
    if idx >= table.len() {
        return None;
    }
    let val = table[idx];
    proof! {
        assert(row as nat <= col as nat && (col as nat) < (row as nat) + spec_pvq_row_len(row as nat));
        assert(table@[(spec_pvq_row_offset(row as nat) + (col as nat)) as int] as nat
            == spec_cwrs_u(row as nat, col as nat));
        assert(val as nat == spec_cwrs_u(row as nat, col as nat));
        if n > k {
            lemma_u_symmetry(k as nat, n as nat);
        }
    }
    Some(val)
}

/// Verified O(1) static PVQ cardinality lookup `V(n, k) = U(n, k) + U(n, k + 1)` with zero overflow.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        spec_valid_pvq_table(table@),
        k < usize::MAX,
    ensures
        match res {
            Some(v) => v as nat == spec_cwrs_v(n as nat, k as nat) && v as nat <= u32::MAX as nat,
            None => true,
        },
))]
pub fn pvq_v_verified(n: usize, k: usize, table: &[u32]) -> Option<u32> {
    let u0 = match pvq_u_verified(n, k, table) {
        Some(v) => v,
        None => return None,
    };
    let u1 = match pvq_u_verified(n, k + 1, table) {
        Some(v) => v,
        None => return None,
    };
    u0.checked_add(u1)
}

/// Verified O(N) fast-path CWRS encoder using the static PVQ table (returns exact `spec_cwrs_encode`).
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        n >= 2,
        y@.len() >= n,
        spec_valid_pvq_table(table@),
        spec_l1_norm(y@.subrange(0, n as int)) <= i32::MAX as nat,
    ensures
        match res {
            Some(idx) => idx as nat == spec_cwrs_encode(y@.subrange(0, n as int)),
            None => true,
        },
))]
pub fn icwrs_pvq_verified(y: &[i32], n: usize, table: &[u32]) -> Option<u32> {
    if n < 2 || y.len() < n {
        return None;
    }
    let last = y[n - 1];
    let mut index: u32 = if last < 0 { 1 } else { 0 };
    let mut pulses: usize = if last < 0 { (-(last as i64)) as usize } else { last as usize };
    let mut j: usize = n - 1;
    proof! {
        let s_all = y@.subrange(0, n as int);
        let s_last = y@.subrange((n - 1) as int, n as int);
        assert(s_last.len() == 1 && s_last[0] == last && s_last.subrange(1, 1) =~= Seq::<i32>::empty());
        assert(spec_l1_norm(s_last.subrange(1, 1)) == 0);
        assert(s_all.subrange((n - 1) as int, n as int) =~= s_last);
        assert(pulses as nat == spec_abs_i32(last) && spec_l1_norm(s_last) == spec_abs_i32(last));
        lemma_l1_suffix_bound(s_all, (n - 1) as nat);
    }
    verus_while! {
        while (j > 0)
        spec [
            invariant
                n >= 2,
                0 <= j <= n - 1,
                y@.len() >= n,
                spec_valid_pvq_table(table@),
                spec_l1_norm(y@.subrange(0, n as int)) <= i32::MAX as nat,
                pulses as nat == spec_l1_norm(y@.subrange(j as int, n as int)),
                pulses <= i32::MAX as usize,
                index as nat == spec_cwrs_encode(y@.subrange(j as int, n as int)),
            decreases j,
        ]
        {
            j -= 1;
            let u_tail = match pvq_u_verified(n - j, pulses, table) {
                Some(v) => v,
                None => return None,
            };
            index = match index.checked_add(u_tail) {
                Some(v) => v,
                None => return None,
            };
            let cur = y[j];
            let abs_cur: usize = if cur < 0 { (-(cur as i64)) as usize } else { cur as usize };
            proof! {
                let s_all = y@.subrange(0, n as int);
                let sj = y@.subrange(j as int, n as int);
                let sj1 = y@.subrange((j + 1) as int, n as int);
                assert(sj[0] == cur && sj.subrange(1, sj.len() as int) =~= sj1);
                assert(s_all.subrange(j as int, n as int) =~= sj);
                assert(abs_cur as nat == spec_abs_i32(cur));
                assert((pulses as nat) + (abs_cur as nat) == spec_l1_norm(sj));
                lemma_l1_suffix_bound(s_all, j as nat);
            }
            pulses += abs_cur;
            if cur < 0 {
                let u_sign = match pvq_u_verified(n - j, pulses + 1, table) {
                    Some(v) => v,
                    None => return None,
                };
                index = match index.checked_add(u_sign) {
                    Some(v) => v,
                    None => return None,
                };
            }
        }
    }
    proof! {
        assert(y@.subrange(0, n as int) =~= y@.subrange(j as int, n as int));
    }
    Some(index)
}

/// Verified O(N) fast-path CWRS decoder using the static PVQ table + closed-form `n == 2` base case.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        n >= 2,
        k >= 1,
        k <= i32::MAX as usize,
        k <= 0x3FFF_FFFFusize,
        old(y)@.len() >= n,
        spec_valid_pvq_table(table@),
        (index as nat) < spec_cwrs_v(n as nat, k as nat),
    ensures
        final(y)@.len() == old(y)@.len(),
        res.is_some() ==> (
            final(y)@.subrange(0, n as int) =~= spec_cwrs_decode(n as nat, k as nat, index as nat)
                && spec_l1_norm(final(y)@.subrange(0, n as int)) == k as nat
                && spec_cwrs_encode(final(y)@.subrange(0, n as int)) == index as nat
        ),
))]
pub fn cwrsi_pvq_verified(
    n: usize,
    k: usize,
    index: u32,
    y: &mut [i32],
    table: &[u32],
) -> Option<()> {
    if n < 2 || y.len() < n {
        return None;
    }
    let mut rem_n = n;
    let mut cur_k = k;
    let mut cur_idx = index;
    let mut out_index: usize = 0;

    verus_while! {
        while (rem_n > 2 && out_index + 2 < y.len())
        spec [
            invariant
                y@.len() == old(y)@.len(),
                2 <= rem_n <= n <= y@.len(),
                out_index + rem_n == n,
                cur_k <= k <= 0x3FFF_FFFFusize,
                spec_valid_pvq_table(table@),
                (cur_idx as nat) < spec_cwrs_v(rem_n as nat, cur_k as nat),
                y@.subrange(0, out_index as int).add(spec_cwrs_decode(rem_n as nat, cur_k as nat, cur_idx as nat))
                    =~= spec_cwrs_decode(n as nat, k as nat, index as nat),
            decreases rem_n,
        ]
        {
            let sign_threshold = match pvq_u_verified(rem_n, cur_k + 1, table) {
                Some(v) => v,
                None => return None,
            };
            let negative = cur_idx >= sign_threshold;
            if negative {
                cur_idx -= sign_threshold;
            }

            let orig_k = cur_k;
            proof! {
                if negative {
                    lemma_u_strictly_increasing_k(rem_n as nat, orig_k as nat, (orig_k + 1) as nat);
                }
                lemma_find_rem_k_spec(rem_n as nat, orig_k as nat, cur_idx as nat);
            }
            let mut p = match pvq_u_verified(rem_n, cur_k, table) {
                Some(v) => v,
                None => return None,
            };
            verus_while! {
                while (p > cur_idx && cur_k > 0)
                spec [
                    invariant
                        y@.len() == old(y)@.len(),
                        rem_n > 2,
                        cur_k <= orig_k <= k <= 0x3FFF_FFFFusize,
                        spec_valid_pvq_table(table@),
                        p as nat == spec_cwrs_u(rem_n as nat, cur_k as nat),
                        (cur_idx as nat) < spec_cwrs_u(rem_n as nat, (cur_k + 1) as nat),
                        spec_find_rem_k(rem_n as nat, cur_k as nat, cur_idx as nat)
                            == spec_find_rem_k(rem_n as nat, orig_k as nat, cur_idx as nat),
                    decreases cur_k,
                ]
                {
                    cur_k -= 1;
                    p = match pvq_u_verified(rem_n, cur_k, table) {
                        Some(v) => v,
                        None => return None,
                    };
                }
            }
            proof! {
                assert(spec_cwrs_u(rem_n as nat, 0) == 0);
                assert(cur_k as nat == spec_find_rem_k(rem_n as nat, orig_k as nat, cur_idx as nat));
                lemma_u_sum_v(rem_n as nat, cur_k as nat);
            }
            cur_idx -= p;
            let mag = (orig_k - cur_k) as i32;
            let value = if negative { -mag } else { mag };
            y[out_index] = value;
            proof! {
                assert(y@.subrange(0, (out_index + 1) as int) =~= y@.subrange(0, out_index as int).push(value));
                let next_dec = spec_cwrs_decode((rem_n - 1) as nat, cur_k as nat, cur_idx as nat);
                assert(y@.subrange(0, (out_index + 1) as int).add(next_dec)
                    =~= y@.subrange(0, out_index as int).add(seq![value].add(next_dec)));
            }
            out_index += 1;
            rem_n -= 1;
        }
    }

    // Closed-form n == 2 base case matching `celt/cwrs.c::cwrsi_pvq`.
    proof_decl! {
        let ghost pre_y = y@;
        let ghost saved_idx = cur_idx;
    }
    proof! {
        assert(rem_n == 2);
        lemma_u_base_n2_u((cur_k + 1) as nat);
        if cur_k > 0 {
            lemma_u_base_n2(cur_k as nat);
        } else {
            assert(spec_cwrs_u(2, 0) == 0);
            assert(spec_cwrs_u(2, 1) == 1);
            assert(spec_cwrs_v(2, 0) == 1);
        }
    }
    let sign_threshold = (2 * cur_k + 1) as u32;
    let negative = cur_idx >= sign_threshold;
    if negative {
        cur_idx -= sign_threshold;
    }
    proof_decl! {
        let ghost idx1_n2 = cur_idx;
    }
    let orig_k = cur_k;
    let next_k_u32 = (cur_idx + 1) >> 1;
    let next_k = next_k_u32 as usize;
    proof! {
        assert((cur_idx as nat) < spec_cwrs_u(2, (orig_k + 1) as nat));
        if cur_idx == 0 {
            assert(next_k_u32 == 0u32) by (bit_vector)
                requires cur_idx == 0u32 && next_k_u32 == (add(cur_idx, 1u32) >> 1u32);
            assert(next_k == 0);
            assert(spec_cwrs_u(2, 0) == 0 && 0 < spec_cwrs_u(2, 1));
            lemma_find_rem_k_unique(2, orig_k as nat, 0, 0);
        } else {
            let orig_k_u32 = orig_k as u32;
            assert(1u32 <= next_k_u32 <= orig_k_u32
                && (2u32 * next_k_u32 - 1u32) <= cur_idx && cur_idx < (2u32 * next_k_u32 + 1u32))
                by (bit_vector)
                requires
                    1u32 <= cur_idx < add(mul(2u32, orig_k_u32), 1u32),
                    orig_k_u32 <= 0x3FFF_FFFFu32,
                    next_k_u32 == (add(cur_idx, 1u32) >> 1u32);
            lemma_u_base_n2_u(next_k as nat);
            lemma_u_base_n2_u((next_k + 1) as nat);
            lemma_find_rem_k_unique(2, orig_k as nat, cur_idx as nat, next_k as nat);
        }
    }
    cur_k = next_k;
    if cur_k != 0 {
        cur_idx -= (2 * cur_k - 1) as u32;
    }
    let mag = (orig_k - cur_k) as i32;
    let elem0 = if negative { -mag } else { mag };
    if out_index + 1 >= y.len() {
        return None;
    }
    y[out_index] = elem0;

    let elem1 = if cur_idx == 0 {
        cur_k as i32
    } else {
        -(cur_k as i32)
    };
    y[out_index + 1] = elem1;

    proof! {
        assert(cur_idx == 0 || (cur_idx == 1 && cur_k > 0));
        assert(spec_find_rem_k(2, orig_k as nat, idx1_n2 as nat) == cur_k as nat);
        assert(cur_idx as nat == (idx1_n2 as nat) - spec_cwrs_u(2, cur_k as nat));
        assert(spec_cwrs_decode(1, cur_k as nat, cur_idx as nat) =~= seq![elem1]);
        assert(spec_cwrs_decode(2, orig_k as nat, saved_idx as nat) =~= seq![elem0, elem1]);
        assert(y@.subrange(0, out_index as int) =~= pre_y.subrange(0, out_index as int));
        assert(y@.subrange(0, n as int) =~= pre_y.subrange(0, out_index as int).add(seq![elem0, elem1]));
        lemma_cwrs_decode_l1_norm(n as nat, k as nat, index as nat);
        theorem_cwrs_encode_decode_inverse(n as nat, k as nat, index as nat);
    }
    Some(())
}
