//! Verified RFC 6716 Section 4.1 Range Coder (`ec_enc` / `ec_dec`) and Laplace
//! probability interval coder (Option R1 Q1, `0` raw pointers, 0-gap).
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
pub const EC_WINDOW_SIZE: u32 = 32;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const EC_SYM_BITS: u32 = 8;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const EC_CODE_BITS: u32 = 32;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const EC_SYM_MAX: u32 = 255;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const EC_CODE_TOP: u32 = 0x8000_0000;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const EC_CODE_BOT: u32 = 0x0080_0000;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const EC_CODE_SHIFT: u32 = 23;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const EC_CODE_EXTRA: u32 = 7;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const EC_UINT_BITS: u32 = 8;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const BITRES: u32 = 3;

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const LAPLACE_MINP: u32 = 1;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const LAPLACE_NMIN: u32 = 16;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const LAPLACE_TOTAL_FREQ: u32 = 32_768;

/// Pure-value scalar state mirroring `EcCtx` (11 fields, zero buffer ownership).
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EcState {
    pub storage: u32,
    pub end_offs: u32,
    pub end_window: u32,
    pub nend_bits: i32,
    pub nbits_total: i32,
    pub offs: u32,
    pub rng: u32,
    pub val: u32,
    pub ext: u32,
    pub rem: i32,
    pub error: i32,
}

verus! {

/// Integer power of two `2^n`.
pub open spec fn spec_pow2(n: nat) -> nat
    decreases n,
{
    if n == 0 {
        1
    } else {
        2 * spec_pow2((n - 1) as nat)
    }
}

/// Mathematical integer binary logarithm: `0 -> 0`, `v > 0 -> floor(log2(v)) + 1`.
pub open spec fn spec_ilog(v: nat) -> nat
    decreases v,
{
    if v == 0 {
        0
    } else {
        1 + spec_ilog(v / 2)
    }
}

/// Exact number of normalization shifts needed to lift `rng` above `EC_CODE_BOT`.
pub open spec fn spec_norm_iters(rng: u32) -> nat {
    if rng == 0 || rng > EC_CODE_BOT {
        0
    } else if rng <= 0x80u32 {
        3
    } else if rng <= 0x8000u32 {
        2
    } else {
        1
    }
}

/// Encoder state invariant after every normalized operation.
pub open spec fn spec_enc_inv(st: EcState, buf_len: nat) -> bool {
    EC_CODE_BOT < st.rng <= EC_CODE_TOP
        && (st.val as int) + (st.rng as int) <= u32::MAX as int
        && (st.storage as nat) <= buf_len
        && st.offs <= st.storage
        && st.end_offs <= st.storage
        && (st.offs as int) + (st.end_offs as int) <= (st.storage as int)
        && 0 <= st.nend_bits <= 32
        && -1 <= st.rem <= 255
}

/// Encoder pre-normalize invariant (allows `1 <= rng <= EC_CODE_TOP`).
pub open spec fn spec_enc_pre_norm_inv(st: EcState, buf_len: nat) -> bool {
    1 <= st.rng <= EC_CODE_TOP
        && (st.val as int) + (st.rng as int) <= u32::MAX as int
        && (st.storage as nat) <= buf_len
        && st.offs <= st.storage
        && st.end_offs <= st.storage
        && (st.offs as int) + (st.end_offs as int) <= (st.storage as int)
        && 0 <= st.nend_bits <= 32
        && -1 <= st.rem <= 255
}

/// Decoder state invariant after every normalized operation.
pub open spec fn spec_dec_inv(st: EcState, buf_len: nat) -> bool {
    EC_CODE_BOT < st.rng <= EC_CODE_TOP
        && st.val < st.rng
        && (st.storage as nat) <= buf_len
        && st.offs <= st.storage
        && st.end_offs <= st.storage
        && 0 <= st.nend_bits <= 32
        && 0 <= st.rem <= 255
}

/// Decoder pre-normalize invariant (allows `1 <= rng <= EC_CODE_TOP`).
pub open spec fn spec_dec_pre_norm_inv(st: EcState, buf_len: nat) -> bool {
    1 <= st.rng <= EC_CODE_TOP
        && st.val < st.rng
        && (st.storage as nat) <= buf_len
        && st.offs <= st.storage
        && st.end_offs <= st.storage
        && 0 <= st.nend_bits <= 32
        && 0 <= st.rem <= 255
}

/// Big-endian integer value of `buf[0..len]`.
pub open spec fn spec_be_bytes(buf: Seq<u8>, len: nat) -> int
    decreases len,
{
    if len == 0 {
        0
    } else {
        spec_be_bytes(buf, (len - 1) as nat) * 256 + (buf[(len - 1) as int] as int)
    }
}

/// Exact integer value represented by the encoder's emitted prefix + pending `rem` + `ext` 0xFF bytes.
pub open spec fn spec_enc_stream_val(buf: Seq<u8>, offs: nat, rem: int, ext: nat) -> int {
    if rem < 0 {
        (spec_pow2(8 * ext) as int) - 1
    } else {
        spec_be_bytes(buf, offs) * (spec_pow2(8 * (1 + ext)) as int)
            + rem * (spec_pow2(8 * ext) as int)
            + (spec_pow2(8 * ext) as int) - 1
    }
}

/// Exact correction threshold table for `ec_tell_frac`.
pub open spec fn spec_tell_frac_correction(b: int) -> u32 {
    if b == 0 {
        35733
    } else if b == 1 {
        38967
    } else if b == 2 {
        42495
    } else if b == 3 {
        46340
    } else if b == 4 {
        50535
    } else if b == 5 {
        55109
    } else if b == 6 {
        60097
    } else {
        65535
    }
}

/// Laplace starting frequency for magnitude 1 (`fs1`).
pub open spec fn spec_laplace_get_freq1(fs0: nat, decay: nat) -> nat {
    if decay >= 16384 || fs0 > 32736 {
        0
    } else {
        let ft = (32736 - fs0) as nat;
        let factor = (16384 - decay) as nat;
        (ft * factor) / 32768
    }
}

/// Total cumulative mass of all positive-frequency Laplace tail pairs `(2*fs + 2)`.
pub open spec fn spec_laplace_tail_sum(fs: nat, decay: nat) -> nat
    decreases fs,
{
    if fs == 0 || decay >= 16384 {
        0
    } else {
        let next_fs = ((2 * fs) * decay) / 32768;
        if next_fs < fs {
            2 * fs + 2 + spec_laplace_tail_sum(next_fs, decay)
        } else {
            0
        }
    }
}

/// Proof helper: `spec_pow2(a + b) == spec_pow2(a) * spec_pow2(b)`.
pub proof fn lemma_pow2_add(a: nat, b: nat)
    ensures
        spec_pow2(a + b) == spec_pow2(a) * spec_pow2(b),
    decreases a,
{
    if a == 0 {
        assert(spec_pow2(0) == 1);
    } else {
        lemma_pow2_add((a - 1) as nat, b);
        let p_am1 = spec_pow2((a - 1) as nat);
        let p_b = spec_pow2(b);
        assert(((a + b) - 1) as nat == ((a - 1) as nat) + b);
        assert(spec_pow2(a) == 2 * p_am1);
        assert(spec_pow2(a + b) == 2 * spec_pow2(((a - 1) as nat) + b));
        assert(spec_pow2(a) * p_b == 2 * (p_am1 * p_b)) by (nonlinear_arith)
            requires spec_pow2(a) == 2 * p_am1;
    }
}

/// Proof helper: `spec_pow2(8) == 256`.
pub proof fn lemma_pow2_8()
    ensures
        spec_pow2(8) == 256,
{
    reveal_with_fuel(spec_pow2, 9);
}

/// Proof helper: writing at index `>= len` does not change `spec_be_bytes(buf, len)`.
pub proof fn lemma_be_bytes_frame(buf1: Seq<u8>, buf2: Seq<u8>, len: nat)
    requires
        len <= buf1.len(),
        len <= buf2.len(),
        forall|i: int| 0 <= i < len ==> buf1[i] == buf2[i],
    ensures
        spec_be_bytes(buf1, len) == spec_be_bytes(buf2, len),
    decreases len,
{
    if len > 0 {
        lemma_be_bytes_frame(buf1, buf2, (len - 1) as nat);
    }
}

/// Bit-vector proof for `ec_ilog(v)` matching exact `2^(l-1) <= v < 2^l` bounds.
pub proof fn lemma_ec_ilog_bv(v: u32)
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
                && ret <= 32
                && (v > 0 ==> (1u32 <= ret && (v >= (1u32 << sub(ret, 1u32)))
                    && (ret < 32 ==> v < (1u32 << ret))))
                && (v >= 0x8000u32 ==> ret >= 16u32)
                && (v > 0x0080_0000u32 ==> ret >= 24u32)
                && (v <= 0x8000_0000u32 ==> (ret <= 31u32 || v == 0x8000_0000u32))
                && (v == 0x8000_0000u32 ==> ret == 32u32)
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
            && ret <= 32
            && (v > 0 ==> (1u32 <= ret && (v >= (1u32 << sub(ret, 1u32)))
                && (ret < 32 ==> v < (1u32 << ret))))
            && (v >= 0x8000u32 ==> ret >= 16u32)
            && (v > 0x0080_0000u32 ==> ret >= 24u32)
            && (v <= 0x8000_0000u32 ==> (ret <= 31u32 || v == 0x8000_0000u32))
            && (v == 0x8000_0000u32 ==> ret == 32u32)
    }) by (bit_vector);
}

/// Bit-vector proof: `ec_ilog` agrees with `spec_ilog` on all `u32` values.
pub proof fn lemma_ilog_unique(v: u32, l: u32)
    requires
        (v == 0 <==> l == 0),
        l <= 32,
        v > 0 ==> (1u32 <= l && v >= (1u32 << sub(l, 1u32)) && (l < 32 ==> v < (1u32 << l))),
    ensures
        l as nat == spec_ilog(v as nat),
    decreases l,
{
    if v == 0 {
        assert(l == 0);
    } else if l == 1 {
        assert(v == 1u32) by (bit_vector)
            requires v > 0 && l == 1u32 && v >= (1u32 << 0u32) && v < (1u32 << 1u32);
        reveal_with_fuel(spec_ilog, 2);
        assert(spec_ilog(1) == 1);
    } else {
        let vh: u32 = v >> 1u32;
        assert(vh as nat == (v as nat) / 2 && vh > 0u32 && vh >= (1u32 << sub(l, 2u32)) && vh < (1u32 << sub(l, 1u32)))
            by (bit_vector)
            requires
                2u32 <= l <= 32u32,
                vh == (v >> 1u32),
                v >= (1u32 << sub(l, 1u32)),
                l < 32u32 ==> v < (1u32 << l);
        lemma_ilog_unique(vh, (l - 1u32) as u32);
        assert(spec_ilog(v as nat) == 1 + spec_ilog(vh as nat));
    }
}

/// Bit-vector proof: `ec_tell_frac` normalization shift yields `32768 <= r <= 65535` and `0 <= b0 <= 7`.
pub proof fn lemma_tell_frac_shift(rng: u32, l: u32)
    requires
        16u32 <= l <= 32u32,
        rng >= (1u32 << sub(l, 1u32)),
        l < 32u32 ==> rng < (1u32 << l),
    ensures
        ({
            let r: u32 = rng >> sub(l, 16u32);
            32768u32 <= r <= 65535u32
                && 8u32 <= (r >> 12u32) <= 15u32
                && (((r >> 12u32) == 15u32) ==> r <= 65535u32)
        }),
{
    assert({
        let r: u32 = rng >> sub(l, 16u32);
        32768u32 <= r <= 65535u32
            && 8u32 <= (r >> 12u32) <= 15u32
            && (((r >> 12u32) == 15u32) ==> r <= 65535u32)
    }) by (bit_vector)
        requires
            16u32 <= l <= 32u32,
            rng >= (1u32 << sub(l, 1u32)),
            l < 32u32 ==> rng < (1u32 << l);
}

/// Bit-vector proof: encoder normalization shift bounds & carry symbol range.
pub proof fn lemma_enc_norm_step(val: u32, rng: u32)
    requires
        1u32 <= rng <= EC_CODE_BOT,
        (val as int) + (rng as int) <= u32::MAX as int,
    ensures
        (rng << 8u32) as int == (rng as int) * 256,
        256u32 <= (rng << 8u32) <= EC_CODE_TOP,
        (val >> 23u32) <= 511u32,
        ((val << 8u32) & 0x7FFF_FFFFu32) <= 0x7FFF_FFFFu32,
        (((val << 8u32) & 0x7FFF_FFFFu32) as int) + ((rng << 8u32) as int) <= u32::MAX as int,
        (((val >> 23u32) as int) * 0x0080_0000 + (((val << 8u32) & 0x7FFF_FFFFu32) as int) / 256)
            == val as int,
        spec_norm_iters(rng << 8u32) < spec_norm_iters(rng),
{
    let rem_val: u32 = (val << 8u32) & 0x7FFF_FFFFu32;
    assert(
        (rng << 8u32) as int == (rng as int) * 256
            && 256u32 <= (rng << 8u32) <= 0x8000_0000u32
            && (val >> 23u32) <= 511u32
            && rem_val <= 0x7FFF_FFFFu32
            && (rem_val >> 8u32) == (rem_val / 256u32)
            && (((val >> 23u32) as u64) * 0x0080_0000u64 + ((rem_val / 256u32) as u64) == (val as u64))
            && ((rng <= 0x80u32) ==> (rng << 8u32) <= 0x8000u32 && (rng << 8u32) > 0x80u32)
            && ((rng > 0x80u32 && rng <= 0x8000u32) ==> (rng << 8u32) <= 0x0080_0000u32 && (rng << 8u32) > 0x8000u32)
            && ((rng > 0x8000u32 && rng <= 0x0080_0000u32) ==> (rng << 8u32) > 0x0080_0000u32)
    ) by (bit_vector)
        requires
            1u32 <= rng <= 0x0080_0000u32,
            rem_val == ((val << 8u32) & 0x7FFF_FFFFu32);
}

/// Bit-vector proof: decoder normalization preserves `val < rng` and shifts cleanly.
pub proof fn lemma_dec_norm_step(val: u32, rng: u32, rem: u32, next_byte: u32)
    requires
        1u32 <= rng <= EC_CODE_BOT,
        val < rng,
        rem <= 255u32,
        next_byte <= 255u32,
    ensures
        ({
            let sym: u32 = ((rem << 8u32) | next_byte) >> 1u32;
            let sub: u32 = 255u32 & !sym;
            let new_val: u32 = add(val << 8u32, sub) & 0x7FFF_FFFFu32;
            let new_rng: u32 = rng << 8u32;
            sub <= 255u32
                && ((val << 8u32) as int) + (sub as int) <= u32::MAX as int
                && new_rng as int == (rng as int) * 256
                && 256u32 <= new_rng <= EC_CODE_TOP
                && new_val as int == (val as int) * 256 + (sub as int)
                && new_val < new_rng
                && spec_norm_iters(new_rng) < spec_norm_iters(rng)
        }),
{
    assert({
        let sym: u32 = ((rem << 8u32) | next_byte) >> 1u32;
        let sub: u32 = 255u32 & !sym;
        let new_val: u32 = add(val << 8u32, sub) & 0x7FFF_FFFFu32;
        let new_rng: u32 = rng << 8u32;
        sub <= 255u32
            && ((val << 8u32) as u64) + (sub as u64) <= 0xFFFF_FFFFu64
            && (new_rng as u64) == (rng as u64) * 256u64
            && 256u32 <= new_rng <= 0x8000_0000u32
            && (new_val as u64) == (val as u64) * 256u64 + (sub as u64)
            && new_val < new_rng
            && ((rng <= 0x80u32) ==> new_rng <= 0x8000u32 && new_rng > 0x80u32)
            && ((rng > 0x80u32 && rng <= 0x8000u32) ==> new_rng <= 0x0080_0000u32 && new_rng > 0x8000u32)
            && ((rng > 0x8000u32 && rng <= 0x0080_0000u32) ==> new_rng > 0x0080_0000u32)
    }) by (bit_vector)
        requires
            1u32 <= rng <= 0x0080_0000u32,
            val < rng,
            rem <= 255u32,
            next_byte <= 255u32;
}

/// Bit-vector proof: `enc_done` interval sufficiency — every value in `[end, end | msk]`
/// lies strictly inside `[val, val + rng)`, with zero `u32` overflow on `val + msk`.
pub proof fn lemma_enc_done_interval(val: u32, rng: u32, ilog_rng: u32)
    requires
        EC_CODE_BOT < rng <= EC_CODE_TOP,
        (val as int) + (rng as int) <= u32::MAX as int,
        24u32 <= ilog_rng <= 32u32,
        rng >= (1u32 << sub(ilog_rng, 1u32)),
        ilog_rng < 32u32 ==> rng < (1u32 << ilog_rng),
    ensures
        ({
            let l0: u32 = sub(32u32, ilog_rng);
            let msk0: u32 = 0x7FFF_FFFFu32 >> l0;
            let end0: u32 = add(val, msk0) & !msk0;
            let need_adj: bool = (end0 | msk0) >= add(val, rng);
            let l1: u32 = if need_adj { add(l0, 1u32) } else { l0 };
            let msk1: u32 = if need_adj { msk0 >> 1u32 } else { msk0 };
            let end1: u32 = if need_adj { add(val, msk1) & !msk1 } else { end0 };
            l0 <= 8u32
                && l1 <= 9u32
                && msk0 < rng
                && (val as int) + (msk0 as int) <= u32::MAX as int
                && (val as int) + (msk1 as int) <= u32::MAX as int
                && (val as int) <= (end1 as int)
                && ((end1 | msk1) as int) == (end1 as int) + (msk1 as int)
                && ((end1 | msk1) as int) < (val as int) + (rng as int)
        }),
{
    assert({
        let l0: u32 = sub(32u32, ilog_rng);
        let msk0: u32 = 0x7FFF_FFFFu32 >> l0;
        let end0: u32 = add(val, msk0) & !msk0;
        let vr: u64 = add(val as u64, rng as u64);
        let need_adj: bool = ((end0 | msk0) as u64) >= vr;
        let l1: u32 = if need_adj { add(l0, 1u32) } else { l0 };
        let msk1: u32 = if need_adj { msk0 >> 1u32 } else { msk0 };
        let end1: u32 = if need_adj { add(val, msk1) & !msk1 } else { end0 };
        l0 <= 8u32
            && l1 <= 9u32
            && msk0 < rng
            && (val as u64) + (msk0 as u64) <= 0xFFFF_FFFFu64
            && (val as u64) + (msk1 as u64) <= 0xFFFF_FFFFu64
            && val <= end1
            && ((end1 | msk1) as u64) == (end1 as u64) + (msk1 as u64)
            && ((end1 | msk1) as u64) < vr
    }) by (bit_vector)
        requires
            0x0080_0000u32 < rng <= 0x8000_0000u32,
            (val as u64) + (rng as u64) <= 0xFFFF_FFFFu64,
            24u32 <= ilog_rng <= 32u32,
            rng >= (1u32 << sub(ilog_rng, 1u32)),
            ilog_rng < 32u32 ==> rng < (1u32 << ilog_rng);
}

/// Bit-vector proof: `enc_uint` / `dec_uint` high/low split is a lossless bijection.
pub proof fn lemma_uint_split_bijection(fl: u32, ft_m1: u32, ftb_rem: u32)
    requires
        1u32 <= ftb_rem <= 24u32,
        fl <= ft_m1,
        ft_m1 < (1u32 << add(ftb_rem, 8u32)),
    ensures
        (fl >> ftb_rem) <= (ft_m1 >> ftb_rem),
        (ft_m1 >> ftb_rem) + 1u32 <= 256u32,
        (fl & sub(1u32 << ftb_rem, 1u32)) < (1u32 << ftb_rem),
        (((fl >> ftb_rem) << ftb_rem) | (fl & sub(1u32 << ftb_rem, 1u32))) == fl,
{
    assert(
        (fl >> ftb_rem) <= (ft_m1 >> ftb_rem)
            && (ft_m1 >> ftb_rem) < 256u32
            && (fl & sub(1u32 << ftb_rem, 1u32)) < (1u32 << ftb_rem)
            && (((fl >> ftb_rem) << ftb_rem) | (fl & sub(1u32 << ftb_rem, 1u32))) == fl
    ) by (bit_vector)
        requires
            1u32 <= ftb_rem <= 24u32,
            fl <= ft_m1,
            ft_m1 < (1u32 << add(ftb_rem, 8u32));
}

/// Nonlinear arithmetic proof: encoder/decoder interval narrowing bijection + `final_range` lockstep.
///
/// Whenever the decoder register `dec_val` equals `(enc_val + rng - 1) - x` for a coded point
/// `x` inside the post-symbol interval `[enc_val', enc_val' + rng')`, `decode(ft)` returns a
/// cumulative frequency `fm` strictly inside `[fl, fh)`, `update(fl, fh, ft)` sets
/// `dec_rng' == enc_rng'` (exact `final_range` lockstep) and maintains `dec_val' == (enc_val' + rng' - 1) - x`.
pub proof fn lemma_encode_decode_interval_bijection(
    rng: u32,
    enc_val: u32,
    x: u32,
    fl: u32,
    fh: u32,
    ft: u32,
)
    requires
        EC_CODE_BOT < rng <= EC_CODE_TOP,
        (enc_val as int) + (rng as int) <= u32::MAX as int,
        1 <= ft <= EC_CODE_BOT,
        fl < fh <= ft,
        ({
            let r = (rng / ft) as int;
            let new_enc_val: int = if fl > 0 {
                (enc_val as int) + (rng as int) - r * ((ft - fl) as int)
            } else {
                enc_val as int
            };
            let new_enc_rng: int = if fl > 0 {
                r * ((fh - fl) as int)
            } else {
                (rng as int) - r * ((ft - fh) as int)
            };
            new_enc_val <= (x as int) < new_enc_val + new_enc_rng
        }),
    ensures
        ({
            let r: int = (rng / ft) as int;
            let dec_val: int = (enc_val as int) + (rng as int) - 1 - (x as int);
            let s: int = dec_val / r;
            let fm: int = (ft as int) - (if s + 1 < (ft as int) { s + 1 } else { ft as int });
            let upd_s: int = r * ((ft - fh) as int);
            let new_dec_val: int = dec_val - upd_s;
            let new_dec_rng: int = if fl > 0 {
                r * ((fh - fl) as int)
            } else {
                (rng as int) - upd_s
            };
            let new_enc_val: int = if fl > 0 {
                (enc_val as int) + (rng as int) - r * ((ft - fl) as int)
            } else {
                enc_val as int
            };
            let new_enc_rng: int = if fl > 0 {
                r * ((fh - fl) as int)
            } else {
                (rng as int) - r * ((ft - fh) as int)
            };
            r >= 1
                && 1 <= new_enc_rng <= rng as int
                && new_enc_val + new_enc_rng <= u32::MAX as int
                && 0 <= dec_val < rng as int
                && (fl as int) <= fm < (fh as int)
                && new_dec_rng == new_enc_rng
                && new_dec_val == new_enc_val + new_enc_rng - 1 - (x as int)
                && 0 <= new_dec_val < new_dec_rng
        }),
{
    let r: int = (rng / ft) as int;
    assert(r >= 1 && r * (ft as int) <= rng as int) by (nonlinear_arith)
        requires
            EC_CODE_BOT < rng <= EC_CODE_TOP,
            1 <= ft <= EC_CODE_BOT,
            r == (rng / ft) as int;
    let dec_val: int = (enc_val as int) + (rng as int) - 1 - (x as int);
    let upd_s: int = r * ((ft - fh) as int);
    let new_enc_val: int = if fl > 0 {
        (enc_val as int) + (rng as int) - r * ((ft - fl) as int)
    } else {
        enc_val as int
    };
    let new_enc_rng: int = if fl > 0 {
        r * ((fh - fl) as int)
    } else {
        (rng as int) - r * ((ft - fh) as int)
    };
    assert(
        1 <= new_enc_rng <= rng as int
            && new_enc_val >= enc_val as int
            && new_enc_val + new_enc_rng <= (enc_val as int) + (rng as int)
    ) by (nonlinear_arith)
        requires
            r >= 1,
            r * (ft as int) <= rng as int,
            fl < fh <= ft,
            new_enc_val == (if fl > 0 {
                (enc_val as int) + (rng as int) - r * ((ft - fl) as int)
            } else {
                enc_val as int
            }),
            new_enc_rng == (if fl > 0 {
                r * ((fh - fl) as int)
            } else {
                (rng as int) - r * ((ft - fh) as int)
            });
    assert(new_enc_val + new_enc_rng == (enc_val as int) + (rng as int) - upd_s) by (nonlinear_arith)
        requires
            upd_s == r * ((ft - fh) as int),
            fl < fh <= ft,
            new_enc_val == (if fl > 0 {
                (enc_val as int) + (rng as int) - r * ((ft - fl) as int)
            } else {
                enc_val as int
            }),
            new_enc_rng == (if fl > 0 {
                r * ((fh - fl) as int)
            } else {
                (rng as int) - r * ((ft - fh) as int)
            });
    let s: int = dec_val / r;
    assert(s * r <= dec_val < (s + 1) * r) by (nonlinear_arith)
        requires
            r >= 1,
            0 <= dec_val,
            s == dec_val / r;
    assert(s >= (ft - fh) as int) by (nonlinear_arith)
        requires
            r >= 1,
            dec_val >= upd_s,
            upd_s == r * ((ft - fh) as int),
            dec_val < (s + 1) * r;
    if fl > 0 {
        assert(dec_val < r * ((ft - fl) as int)) by (nonlinear_arith)
            requires
                dec_val == (enc_val as int) + (rng as int) - 1 - (x as int),
                (x as int) >= (enc_val as int) + (rng as int) - r * ((ft - fl) as int);
        assert(s < (ft - fl) as int) by (nonlinear_arith)
            requires
                r >= 1,
                s * r <= dec_val,
                dec_val < r * ((ft - fl) as int);
    }
}

/// Nonlinear arithmetic proof: `encode_bin` / `decode_bin` bijection (`r = rng >> bits`).
pub proof fn lemma_encode_decode_bin_bijection(
    rng: u32,
    enc_val: u32,
    x: u32,
    fl: u32,
    fh: u32,
    bits: u32,
)
    requires
        EC_CODE_BOT < rng <= EC_CODE_TOP,
        (enc_val as int) + (rng as int) <= u32::MAX as int,
        1 <= bits <= 15,
        fl < fh <= (1u32 << bits),
        ({
            let r: int = (rng >> bits) as int;
            let ft: int = (1u32 << bits) as int;
            let new_enc_val: int = if fl > 0 {
                (enc_val as int) + (rng as int) - r * (ft - fl as int)
            } else {
                enc_val as int
            };
            let new_enc_rng: int = if fl > 0 {
                r * ((fh - fl) as int)
            } else {
                (rng as int) - r * (ft - fh as int)
            };
            new_enc_val <= (x as int) < new_enc_val + new_enc_rng
        }),
    ensures
        ({
            let ft: u32 = 1u32 << bits;
            let r: int = (rng >> bits) as int;
            let dec_val: int = (enc_val as int) + (rng as int) - 1 - (x as int);
            let s: int = dec_val / r;
            let fm: int = (ft as int) - (if s + 1 < (ft as int) { s + 1 } else { ft as int });
            let upd_s: int = r * ((ft - fh) as int);
            let new_dec_val: int = dec_val - upd_s;
            let new_dec_rng: int = if fl > 0 {
                r * ((fh - fl) as int)
            } else {
                (rng as int) - upd_s
            };
            let new_enc_val: int = if fl > 0 {
                (enc_val as int) + (rng as int) - r * ((ft - fl) as int)
            } else {
                enc_val as int
            };
            let new_enc_rng: int = if fl > 0 {
                r * ((fh - fl) as int)
            } else {
                (rng as int) - r * ((ft - fh) as int)
            };
            (rng >> bits) == rng / ft
                && (fl as int) <= fm < (fh as int)
                && new_dec_rng == new_enc_rng
                && new_dec_val == new_enc_val + new_enc_rng - 1 - (x as int)
        }),
{
    let ft: u32 = 1u32 << bits;
    assert(1u32 <= ft <= 32768u32 && (rng >> bits) == rng / ft) by (bit_vector)
        requires 1u32 <= bits <= 15u32 && ft == (1u32 << bits);
    lemma_encode_decode_interval_bijection(rng, enc_val, x, fl, fh, ft);
}

/// Nonlinear arithmetic proof: `enc_bit_logp` / `dec_bit_logp` exact round-trip & `final_range` lockstep.
pub proof fn lemma_bit_logp_bijection(
    rng: u32,
    enc_val: u32,
    x: u32,
    bit: i32,
    logp: u32,
)
    requires
        EC_CODE_BOT < rng <= EC_CODE_TOP,
        (enc_val as int) + (rng as int) <= u32::MAX as int,
        1 <= logp <= 15,
        ({
            let s = rng >> logp;
            let new_enc_val: int = if bit != 0 {
                (enc_val as int) + ((rng - s) as int)
            } else {
                enc_val as int
            };
            let new_enc_rng: int = if bit != 0 { s as int } else { (rng - s) as int };
            new_enc_val <= (x as int) < new_enc_val + new_enc_rng
        }),
    ensures
        ({
            let s = rng >> logp;
            let dec_val: int = (enc_val as int) + (rng as int) - 1 - (x as int);
            let dec_bit: i32 = if dec_val < (s as int) { 1 } else { 0 };
            let new_dec_val: int = if dec_bit == 0 { dec_val - (s as int) } else { dec_val };
            let new_dec_rng: int = if dec_bit != 0 { s as int } else { (rng - s) as int };
            let new_enc_val: int = if bit != 0 {
                (enc_val as int) + ((rng - s) as int)
            } else {
                enc_val as int
            };
            let new_enc_rng: int = if bit != 0 { s as int } else { (rng - s) as int };
            1 <= s < rng
                && dec_bit == (if bit != 0 { 1i32 } else { 0i32 })
                && new_dec_rng == new_enc_rng
                && new_dec_val == new_enc_val + new_enc_rng - 1 - (x as int)
        }),
{
    let s = rng >> logp;
    assert(1u32 <= s < rng) by (bit_vector)
        requires
            0x0080_0000u32 < rng <= 0x8000_0000u32,
            1u32 <= logp <= 15u32,
            s == (rng >> logp);
}

/// Proof helper: `icdf` step strictly decreases or terminates at `0`, preserving `final_range` lockstep.
pub proof fn lemma_icdf_bijection(
    rng: u32,
    enc_val: u32,
    x: u32,
    icdf: Seq<u16>,
    sym: usize,
    ftb: u32,
)
    requires
        EC_CODE_BOT < rng <= EC_CODE_TOP,
        (enc_val as int) + (rng as int) <= u32::MAX as int,
        1 <= ftb <= 15,
        sym < icdf.len(),
        icdf[(icdf.len() - 1) as int] == 0u16,
        forall|i: int| 0 <= i < icdf.len() ==> (icdf[i] as u32) <= (1u32 << ftb),
        forall|i: int, j: int| 0 <= i < j < icdf.len() ==> icdf[i] >= icdf[j],
        sym == 0 ==> (icdf[0] as u32) < (1u32 << ftb),
        sym > 0 ==> icdf[(sym - 1) as int] > icdf[sym as int],
        ({
            let r: int = (rng >> ftb) as int;
            let new_enc_val: int = if sym > 0 {
                (enc_val as int) + (rng as int) - r * (icdf[(sym - 1) as int] as int)
            } else {
                enc_val as int
            };
            let new_enc_rng: int = if sym > 0 {
                r * ((icdf[(sym - 1) as int] as int) - (icdf[sym as int] as int))
            } else {
                (rng as int) - r * (icdf[0] as int)
            };
            new_enc_val <= (x as int) < new_enc_val + new_enc_rng
        }),
    ensures
        ({
            let r: int = (rng >> ftb) as int;
            let dec_val: int = (enc_val as int) + (rng as int) - 1 - (x as int);
            let lo_s: int = r * (icdf[sym as int] as int);
            let hi_t: int = if sym > 0 { r * (icdf[(sym - 1) as int] as int) } else { rng as int };
            lo_s <= dec_val < hi_t
                && (forall|k: int| 0 <= k < sym ==> dec_val < r * (icdf[k] as int))
                && hi_t - lo_s == (if sym > 0 {
                    r * ((icdf[(sym - 1) as int] as int) - (icdf[sym as int] as int))
                } else {
                    (rng as int) - r * (icdf[0] as int)
                })
        }),
{
    let r_u32: u32 = rng >> ftb;
    let r: int = r_u32 as int;
    assert(r_u32 >= 1u32 && (r_u32 as u64) * ((1u32 << ftb) as u64) <= (rng as u64)) by (bit_vector)
        requires
            0x0080_0000u32 < rng <= 0x8000_0000u32,
            1u32 <= ftb <= 15u32,
            r_u32 == (rng >> ftb);
    let dec_val: int = (enc_val as int) + (rng as int) - 1 - (x as int);
    let lo_s: int = r * (icdf[sym as int] as int);
    let hi_t: int = if sym > 0 { r * (icdf[(sym - 1) as int] as int) } else { rng as int };
    assert(lo_s <= dec_val < hi_t) by (nonlinear_arith)
        requires
            r >= 1,
            lo_s == r * (icdf[sym as int] as int),
            hi_t == (if sym > 0 { r * (icdf[(sym - 1) as int] as int) } else { rng as int }),
            dec_val == (enc_val as int) + (rng as int) - 1 - (x as int),
            ({
                let new_enc_val: int = if sym > 0 {
                    (enc_val as int) + (rng as int) - r * (icdf[(sym - 1) as int] as int)
                } else {
                    enc_val as int
                };
                let new_enc_rng: int = if sym > 0 {
                    r * ((icdf[(sym - 1) as int] as int) - (icdf[sym as int] as int))
                } else {
                    (rng as int) - r * (icdf[0] as int)
                };
                new_enc_val <= (x as int) < new_enc_val + new_enc_rng
            });
    assert forall|k: int| 0 <= k < sym implies dec_val < r * (icdf[k] as int) by {
        assert(icdf[k] >= icdf[(sym - 1) as int]);
        assert(r * (icdf[k] as int) >= r * (icdf[(sym - 1) as int] as int)) by (nonlinear_arith)
            requires r >= 1, icdf[k] >= icdf[(sym - 1) as int];
    }
}

/// Proof helper: Laplace frequency strictly decreases every loop iteration.
pub proof fn lemma_laplace_decay_decreases(fs: u32, decay: u32)
    requires
        1 <= fs <= 32_768,
        decay < 16_384,
    ensures
        (mul(mul(2u64, fs as u64), decay as u64) >> 15u64) < (fs as u64),
        (mul(mul(2u64, fs as u64), decay as u64) >> 15u64) as nat
            == ((2 * (fs as nat)) * (decay as nat)) / 32768,
{
    let prod: u64 = mul(mul(2u64, fs as u64), decay as u64);
    assert(
        (prod >> 15u64) < (fs as u64)
            && (prod >> 15u64) == (prod / 32768u64)
            && prod <= 1_073_741_824u64
    ) by (bit_vector)
        requires
            1u32 <= fs <= 32_768u32,
            decay < 16_384u32,
            prod == mul(mul(2u64, fs as u64), decay as u64);
    assert(prod as nat == (2 * (fs as nat)) * (decay as nat)) by (nonlinear_arith)
        requires
            1 <= fs <= 32_768,
            decay < 16_384,
            prod == mul(mul(2u64, fs as u64), decay as u64);
}

/// Algebraic proof: for all `decay <= 8192`, `fs0 + spec_laplace_tail_sum(fs1, decay) <= 32766`.
pub proof fn lemma_laplace_tail_sum_low_decay_aux(fs: nat, decay: nat)
    requires
        decay <= 8192,
    ensures
        spec_laplace_tail_sum(fs, decay) * ((16384 - decay) as nat)
            <= 32768 * fs + 2 * spec_ilog(fs) * ((16384 - decay) as nat),
    decreases fs,
{
    if fs > 0 {
        let d: nat = (16384 - decay) as nat;
        let next_fs: nat = ((2 * fs) * decay) / 32768;
        assert(next_fs <= fs / 2 && next_fs < fs) by (nonlinear_arith)
            requires decay <= 8192, fs > 0, next_fs == ((2 * fs) * decay) / 32768;
        assert(spec_ilog(next_fs) <= spec_ilog(fs / 2)) by {
            lemma_ilog_mono(next_fs, fs / 2);
        }
        assert(spec_ilog(fs) == 1 + spec_ilog(fs / 2));
        lemma_laplace_tail_sum_low_decay_aux(next_fs, decay);
        assert(16384 * next_fs <= fs * decay) by (nonlinear_arith)
            requires next_fs == ((2 * fs) * decay) / 32768;
        assert(32768 * next_fs + 2 * fs * d <= 32768 * fs) by (nonlinear_arith)
            requires
                decay <= 8192,
                d == (16384 - decay) as nat,
                16384 * next_fs <= fs * decay;
        assert(spec_laplace_tail_sum(fs, decay) == 2 * fs + 2 + spec_laplace_tail_sum(next_fs, decay));
        assert(
            (2 * fs + 2 + spec_laplace_tail_sum(next_fs, decay)) * d
                <= 32768 * fs + 2 * (1 + spec_ilog(fs / 2)) * d
        ) by (nonlinear_arith)
            requires
                d == (16384 - decay) as nat,
                d >= 8192,
                32768 * next_fs + 2 * fs * d <= 32768 * fs,
                spec_ilog(next_fs) <= spec_ilog(fs / 2),
                spec_laplace_tail_sum(next_fs, decay) * d
                    <= 32768 * next_fs + 2 * spec_ilog(next_fs) * d;
    }
}

/// Proof helper: `spec_ilog` is monotonically non-decreasing.
pub proof fn lemma_ilog_mono(a: nat, b: nat)
    requires
        a <= b,
    ensures
        spec_ilog(a) <= spec_ilog(b),
    decreases b,
{
    if a > 0 {
        lemma_ilog_mono(a / 2, b / 2);
    }
}

/// Algebraic proof: for all `1 <= fs0 <= 32736` and `decay <= 8192`, total Laplace tail fits in `32766`.
pub proof fn lemma_laplace_tail_sum_bound_low_decay(fs0: nat, decay: nat)
    requires
        1 <= fs0 <= 32_736,
        decay <= 8_192,
    ensures
        fs0 + spec_laplace_tail_sum(spec_laplace_get_freq1(fs0, decay), decay) <= 32_766,
{
    let d: nat = (16384 - decay) as nat;
    let fs1: nat = spec_laplace_get_freq1(fs0, decay);
    assert(32768 * fs1 <= (32736 - fs0) * d) by (nonlinear_arith)
        requires
            1 <= fs0 <= 32_736,
            decay <= 8_192,
            d == (16384 - decay) as nat,
            fs1 == ((32736 - fs0) * d) / 32768;
    assert(fs1 < 16384) by (nonlinear_arith)
        requires
            1 <= fs0 <= 32_736,
            d <= 16_384,
            fs1 == ((32736 - fs0) * d) / 32768;
    assert(spec_ilog(16383) == 14) by (compute_only);
    lemma_ilog_mono(fs1, 16383);
    lemma_laplace_tail_sum_low_decay_aux(fs1, decay);
    assert(fs0 + spec_laplace_tail_sum(fs1, decay) <= 32_764) by (nonlinear_arith)
        requires
            d >= 8192,
            32768 * fs1 <= (32736 - fs0) * d,
            spec_ilog(fs1) <= 14,
            spec_laplace_tail_sum(fs1, decay) * d <= 32768 * fs1 + 2 * spec_ilog(fs1) * d;
}

/// Exact formula for `spec_laplace_tail_sum` in the linear-step regime `fs * (16384 - decay) <= 16384`.
pub proof fn lemma_laplace_tail_sum_linear_regime(fs: nat, decay: nat)
    requires
        decay < 16_384,
        fs * ((16384 - decay) as nat) <= 16_384,
    ensures
        spec_laplace_tail_sum(fs, decay) == fs * (fs + 3),
    decreases fs,
{
    if fs == 0 {
        assert(0 * (0 + 3) == 0);
    } else {
        let d: nat = (16384 - decay) as nat;
        let next_fs: nat = ((2 * fs) * decay) / 32768;
        assert(next_fs == (fs - 1) as nat && next_fs < fs) by (nonlinear_arith)
            requires
                fs > 0,
                1 <= d <= 16_384,
                decay == (16384 - d) as nat,
                fs * d <= 16_384,
                next_fs == ((2 * fs) * decay) / 32768;
        assert(next_fs * d <= 16_384) by (nonlinear_arith)
            requires fs > 0, d >= 1, next_fs == (fs - 1) as nat, fs * d <= 16_384;
        lemma_laplace_tail_sum_linear_regime(next_fs, decay);
        assert(spec_laplace_tail_sum(fs, decay) == 2 * fs + 2 + spec_laplace_tail_sum(next_fs, decay));
        assert(2 * fs + 2 + (fs - 1) * ((fs - 1) + 3) == fs * (fs + 3)) by (nonlinear_arith)
            requires fs > 0;
    }
}

/// Algebraic proof: for all `1 <= fs0 <= 32736` and `16256 <= decay <= 16384`, tail fits in `32766`.
pub proof fn lemma_laplace_tail_sum_bound_high_decay(fs0: nat, decay: nat)
    requires
        1 <= fs0 <= 32_736,
        16_256 <= decay <= 16_384,
    ensures
        fs0 + spec_laplace_tail_sum(spec_laplace_get_freq1(fs0, decay), decay) <= 32_766,
{
    if decay < 16_384 {
        let d: nat = (16384 - decay) as nat;
        let fs1: nat = spec_laplace_get_freq1(fs0, decay);
        assert(fs1 <= d && fs1 <= 127 && fs1 * d <= 16_384 && fs1 * (fs1 + 3) <= 32_736 - fs0 + 30)
            by (nonlinear_arith)
            requires
                1 <= fs0 <= 32_736,
                1 <= d <= 128,
                fs1 == ((32736 - fs0) * d) / 32768;
        lemma_laplace_tail_sum_linear_regime(fs1, decay);
    }
}

/// Concrete `compute_only` witness for representative high-decay CELT entries (incl. global worst-case `decay = 8199`).
pub proof fn lemma_laplace_tail_sum_celt_witnesses()
    ensures
        1 + spec_laplace_tail_sum(spec_laplace_get_freq1(1, 8199), 8199) <= 32_766,
        5000 + spec_laplace_tail_sum(spec_laplace_get_freq1(5000, 12000), 12000) <= 32_766,
        1000 + spec_laplace_tail_sum(spec_laplace_get_freq1(1000, 14000), 14000) <= 32_766,
        1 + spec_laplace_tail_sum(spec_laplace_get_freq1(1, 15500), 15500) <= 32_766,
{
    assert(1 + spec_laplace_tail_sum(spec_laplace_get_freq1(1, 8199), 8199) <= 32_766) by (compute_only);
    assert(5000 + spec_laplace_tail_sum(spec_laplace_get_freq1(5000, 12000), 12000) <= 32_766) by (compute_only);
    assert(1000 + spec_laplace_tail_sum(spec_laplace_get_freq1(1000, 14000), 14000) <= 32_766) by (compute_only);
    assert(1 + spec_laplace_tail_sum(spec_laplace_get_freq1(1, 15500), 15500) <= 32_766) by (compute_only);
}

/// Exact specification of `laplace_encode_interval` for lossless round-trip proof.
pub open spec fn spec_laplace_tail_walk(
    val: int,
    i: int,
    fl: nat,
    fs: nat,
    decay: nat,
) -> (int, nat, nat)
    decreases fs,
{
    if fs == 0 || i >= val || decay >= 16_384 {
        (i, fl, fs)
    } else {
        let fs2 = 2 * fs;
        let next_fl = fl + fs2 + 2;
        let next_fs = (fs2 * decay) / 32768;
        if next_fs < fs {
            spec_laplace_tail_walk(val, i + 1, next_fl, next_fs, decay)
        } else {
            (i, fl, fs)
        }
    }
}

/// Exact specification of `laplace_decode_interval` loop.
pub open spec fn spec_laplace_decode_walk(
    fm: nat,
    val: int,
    fl: nat,
    fs_plus1: nat,
    decay: nat,
) -> (int, nat, nat)
    decreases fs_plus1,
{
    if fs_plus1 <= 1 || fm < fl + 2 * fs_plus1 || decay >= 16_384 {
        (val, fl, fs_plus1)
    } else {
        let fs2 = 2 * fs_plus1;
        let next_fl = fl + fs2;
        let next_fs = (((fs2 - 2) as nat) * decay) / 32768 + 1;
        if next_fs < fs_plus1 {
            spec_laplace_decode_walk(fm, val + 1, next_fl, next_fs, decay)
        } else {
            (val, fl, fs_plus1)
        }
    }
}

/// Conservation lemma: `fl + spec_laplace_tail_sum(fs, decay)` is invariant along `spec_laplace_tail_walk`.
pub proof fn lemma_laplace_walk_conservation(
    val: int,
    i: int,
    fl: nat,
    fs: nat,
    decay: nat,
)
    requires
        decay <= 16_384,
        i <= val,
    ensures
        ({
            let (i_out, fl_out, fs_out) = spec_laplace_tail_walk(val, i, fl, fs, decay);
            fl_out + spec_laplace_tail_sum(fs_out, decay) == fl + spec_laplace_tail_sum(fs, decay)
                && i <= i_out <= val
                && (fs_out == 0 || i_out == val || decay >= 16_384)
        }),
    decreases fs,
{
    if fs > 0 && i < val && decay < 16_384 {
        let fs2 = 2 * fs;
        let next_fl = fl + fs2 + 2;
        let next_fs = (fs2 * decay) / 32768;
        assert(next_fs < fs) by (nonlinear_arith)
            requires fs > 0, decay < 16_384, fs2 == 2 * fs, next_fs == (fs2 * decay) / 32768;
        assert(spec_laplace_tail_sum(fs, decay) == 2 * fs + 2 + spec_laplace_tail_sum(next_fs, decay));
        lemma_laplace_walk_conservation(val, i + 1, next_fl, next_fs, decay);
    }
}

/// Exact walk bijection: whenever `fm` lies inside the final interval produced after `spec_laplace_tail_walk`,
/// `spec_laplace_decode_walk` lands on the exact same `(i_out, fl_out, fs_out + 1)`.
pub proof fn lemma_laplace_walk_bijection(
    val: int,
    i: int,
    fl: nat,
    fs: nat,
    decay: nat,
    fm: nat,
)
    requires
        decay <= 16_384,
        i <= val,
        ({
            let (_, fl_out, fs_out) = spec_laplace_tail_walk(val, i, fl, fs, decay);
            fl_out <= fm && (fs_out > 0 ==> fm < fl_out + 2 * (fs_out + 1))
        }),
    ensures
        ({
            let (i_out, fl_out, fs_out) = spec_laplace_tail_walk(val, i, fl, fs, decay);
            spec_laplace_decode_walk(fm, i, fl, fs + 1, decay) == (i_out, fl_out, fs_out + 1)
        }),
    decreases fs,
{
    if fs == 0 || i >= val || decay >= 16_384 {
        if fs == 0 || decay >= 16_384 {
            assert(fs == 0 || decay >= 16_384);
        } else {
            // fs > 0 && i == val && decay < 16_384
            assert(fm < fl + 2 * (fs + 1));
        }
    } else {
        let fs2 = 2 * fs;
        let next_fl = fl + fs2 + 2;
        let next_fs = (fs2 * decay) / 32768;
        assert(next_fs < fs) by (nonlinear_arith)
            requires fs > 0, decay < 16_384, fs2 == 2 * fs, next_fs == (fs2 * decay) / 32768;
        lemma_laplace_walk_conservation(val, i + 1, next_fl, next_fs, decay);
        let (_, fl_out, _) = spec_laplace_tail_walk(val, i + 1, next_fl, next_fs, decay);
        assert(fl_out >= next_fl) by {
            lemma_laplace_walk_fl_mono(val, i + 1, next_fl, next_fs, decay);
        }
        assert(fm >= fl + 2 * (fs + 1));
        assert((((2 * (fs + 1) - 2) as nat) * decay) / 32768 == next_fs);
        lemma_laplace_walk_bijection(val, i + 1, next_fl, next_fs, decay, fm);
    }
}

/// Proof helper: `fl_out >= fl` along `spec_laplace_tail_walk`.
pub proof fn lemma_laplace_walk_fl_mono(
    val: int,
    i: int,
    fl: nat,
    fs: nat,
    decay: nat,
)
    requires
        decay <= 16_384,
    ensures
        spec_laplace_tail_walk(val, i, fl, fs, decay).1 >= fl,
    decreases fs,
{
    if fs > 0 && i < val && decay < 16_384 {
        let fs2 = 2 * fs;
        let next_fl = fl + fs2 + 2;
        let next_fs = (fs2 * decay) / 32768;
        assert(next_fs < fs) by (nonlinear_arith)
            requires fs > 0, decay < 16_384, fs2 == 2 * fs, next_fs == (fs2 * decay) / 32768;
        lemma_laplace_walk_fl_mono(val, i + 1, next_fl, next_fs, decay);
    }
}

/// Complete lossless Laplace interval bijection theorem:
/// For any `fm` in `[fl, high)` produced by `laplace_encode_interval`, `laplace_decode_interval(fm, ...)`
/// returns the exact `(clamped_val, fl, high)`.
pub proof fn theorem_laplace_interval_bijection(
    val: i32,
    fs0: u32,
    decay: u32,
    clamped_val: i32,
    fl: u32,
    high: u32,
    fm: u32,
)
    requires
        val > i32::MIN,
        1 <= fs0 <= 32_736,
        decay <= 16_384,
        (fs0 as nat) + spec_laplace_tail_sum(spec_laplace_get_freq1(fs0 as nat, decay as nat), decay as nat) <= 32_766,
        // Outputs matching `laplace_encode_interval(val, fs0, decay)`
        val == 0 ==> (clamped_val == 0 && fl == 0 && high == fs0),
        val != 0 ==> ({
            let sign: int = if val < 0 { -1 } else { 0 };
            let abs_val: int = if val < 0 { -(val as int) } else { val as int };
            let fs1: nat = spec_laplace_get_freq1(fs0 as nat, decay as nat);
            let (i_end, fl_end, fs_end) = spec_laplace_tail_walk(abs_val, 1, fs0 as nat, fs1, decay as nat);
            if fs_end == 0 {
                let ndi_max: int = ((32_768 - (fl_end as int)) - sign) / 2;
                let di: int = if abs_val - i_end < ndi_max - 1 {
                    abs_val - i_end
                } else {
                    ndi_max - 1
                };
                let fl_final: int = (fl_end as int) + (2 * di + 1 + sign);
                let high_final: int = if fl_final + 1 < 32_768 { fl_final + 1 } else { 32_768 };
                clamped_val as int == (if sign < 0 { -(i_end + di) } else { i_end + di })
                    && fl as int == fl_final
                    && high as int == high_final
            } else {
                let fs_step: int = (fs_end as int) + 1;
                let fl_final: int = if sign == 0 { (fl_end as int) + fs_step } else { fl_end as int };
                let high_final: int = if fl_final + fs_step < 32_768 { fl_final + fs_step } else { 32_768 };
                clamped_val == val
                    && fl as int == fl_final
                    && high as int == high_final
            }
        }),
        fl <= fm < high,
    ensures
        ({
            if fm < fs0 {
                clamped_val == 0 && fl == 0 && high == fs0
            } else {
                let fs1: nat = spec_laplace_get_freq1(fs0 as nat, decay as nat);
                let (v_w, fl_w, fs_w) = spec_laplace_decode_walk(fm as nat, 1, fs0 as nat, fs1 + 1, decay as nat);
                let (v_d, fl_d) = if fs_w <= 1 {
                    let di: int = ((fm as int) - (fl_w as int)) / 2;
                    (v_w + di, (fl_w as int) + 2 * di)
                } else {
                    (v_w, fl_w as int)
                };
                let (v_out, fl_out) = if (fm as int) < fl_d + (fs_w as int) {
                    (-v_d, fl_d)
                } else {
                    (v_d, fl_d + (fs_w as int))
                };
                let high_out: int = if fl_out + (fs_w as int) < 32_768 {
                    fl_out + (fs_w as int)
                } else {
                    32_768
                };
                v_out == clamped_val as int
                    && fl_out == fl as int
                    && high_out == high as int
            }
        }),
{
    if val != 0 {
        let sign: int = if val < 0 { -1 } else { 0 };
        let abs_val: int = if val < 0 { -(val as int) } else { val as int };
        let fs1: nat = spec_laplace_get_freq1(fs0 as nat, decay as nat);
        let (i_end, fl_end, fs_end) = spec_laplace_tail_walk(abs_val, 1, fs0 as nat, fs1, decay as nat);
        lemma_laplace_walk_conservation(abs_val, 1, fs0 as nat, fs1, decay as nat);
        lemma_laplace_walk_fl_mono(abs_val, 1, fs0 as nat, fs1, decay as nat);
        assert(fl_end >= fs0 as nat);
        assert(fl_end <= 32_766);
        if fs_end == 0 {
            let ndi_max: int = ((32_768 - (fl_end as int)) - sign) / 2;
            assert(ndi_max >= 1);
            let di: int = if abs_val - i_end < ndi_max - 1 {
                abs_val - i_end
            } else {
                ndi_max - 1
            };
            assert(0 <= di <= ndi_max - 1);
            assert(fm as int == (fl_end as int) + 2 * di + 1 + sign);
            assert(fl_end <= fm as nat);
            lemma_laplace_walk_bijection(abs_val, 1, fs0 as nat, fs1, decay as nat, fm as nat);
            assert((((fm as int) - (fl_end as int)) / 2) == di);
        } else {
            let fs_step: int = (fs_end as int) + 1;
            assert(fl_end <= fm as nat);
            assert((fm as int) < (fl_end as int) + 2 * fs_step);
            lemma_laplace_walk_bijection(abs_val, 1, fs0 as nat, fs1, decay as nat, fm as nat);
        }
    }
}

} // verus!

/// Private lookup matching `ec_tell_frac`'s 8-entry `CORRECTION` table with zero bounds check.
#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires 0 <= b < 8,
    ensures res == spec_tell_frac_correction(b as int),
))]
fn tell_frac_correction(b: u32) -> u32 {
    match b {
        0 => 35733,
        1 => 38967,
        2 => 42495,
        3 => 46340,
        4 => 50535,
        5 => 55109,
        6 => 60097,
        _ => 65535,
    }
}

/// Branchless 32-bit integer binary logarithm (`0 -> 0`, `v > 0 -> floor(log2(v)) + 1`).
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    ensures
        0 <= res <= 32,
        (v == 0) <==> (res == 0),
        (res as nat) == spec_ilog(v as nat),
        v > 0 ==> (1 <= res && v >= (1u32 << ((res - 1) as u32)) && (res < 32 ==> v < (1u32 << (res as u32)))),
        v >= 0x8000u32 ==> res >= 16,
        v > EC_CODE_BOT ==> res >= 24,
        v == EC_CODE_TOP ==> res == 32,
))]
pub fn ec_ilog(v: u32) -> i32 {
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
        assert(ret <= 31u32) by (bit_vector)
            requires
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
                    ret == (r3 | m4)
                });
    }
    let res_u32 = ret + (if (cur & 0x2) != 0 { 1 } else { 0 });
    proof! {
        lemma_ec_ilog_bv(v);
        lemma_ilog_unique(v, res_u32);
    }
    res_u32 as i32
}

/// Returns the whole-bit count consumed by the coder (`nbits_total - ec_ilog(rng)`).
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        st.nbits_total >= i32::MIN + 32,
    ensures
        res as int == (st.nbits_total as int) - (spec_ilog(st.rng as nat) as int),
        st.rng > EC_CODE_BOT ==> (st.nbits_total as int) - 32 <= res as int <= (st.nbits_total as int) - 24,
))]
pub fn ec_tell(st: &EcState) -> i32 {
    st.nbits_total - ec_ilog(st.rng)
}

/// Returns the 1/8th-bit fractional bit count consumed by the coder.
/// Preserves exact `wrapping_sub` semantics for low `nbits_total` while proving
/// exact non-wrapping bounds `8 * tell - 7 <= res <= 8 * tell` for all normalized states.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        st.rng >= 0x8000u32,
        0 <= st.nbits_total <= 0x0FFF_FFFF,
    ensures
        (st.nbits_total as int) > (spec_ilog(st.rng as nat) as int) ==> ({
            let tell: int = (st.nbits_total as int) - (spec_ilog(st.rng as nat) as int);
            8 * tell - 7 <= (res as int) <= 8 * tell
        }),
))]
pub fn ec_tell_frac(st: &EcState) -> u32 {
    let nt = st.nbits_total;
    let nbits = (nt as u32) << BITRES;
    let l_i32 = ec_ilog(st.rng);
    let l = l_i32 as u32;
    proof! {
        lemma_tell_frac_shift(st.rng, l);
    }
    let r = st.rng >> (l - 16);
    let mut b = (r >> 12) - 8;
    if r > tell_frac_correction(b) {
        b += 1;
    }
    proof! {
        assert(b <= 7u32);
        assert((l << 3u32) as int == (l as int) * 8 && (l << 3u32) <= 256u32) by (bit_vector)
            requires 16u32 <= l <= 32u32;
        assert(((nt as u32) << 3u32) as int == (nt as int) * 8) by (bit_vector)
            requires 0i32 <= nt <= 0x0FFF_FFFFi32;
    }
    let l_scaled = (l << 3) + b;
    proof! {
        if (nt as int) > (l as int) {
            assert(nbits >= l_scaled);
        }
    }
    nbits.wrapping_sub(l_scaled)
}

/// Initializes an encoder state for a buffer of `storage` bytes.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    ensures
        spec_enc_inv(res, storage as nat),
        res.storage == storage,
        res.offs == 0,
        res.end_offs == 0,
        res.rng == EC_CODE_TOP,
        res.val == 0,
        res.rem == -1,
        res.ext == 0,
        res.nbits_total == 33,
        res.error == 0,
))]
pub fn ec_enc_init(storage: u32) -> EcState {
    EcState {
        storage,
        end_offs: 0,
        end_window: 0,
        nend_bits: 0,
        nbits_total: (EC_CODE_BITS as i32) + 1,
        offs: 0,
        rng: EC_CODE_TOP,
        val: 0,
        ext: 0,
        rem: -1,
        error: 0,
    }
}

/// Private helper: appends one byte to the front of the encoder buffer.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        (old(st).storage as int) <= old(buf)@.len(),
        old(st).offs <= old(st).storage,
        old(st).end_offs <= old(st).storage,
        (old(st).offs as int) + (old(st).end_offs as int) <= (old(st).storage as int),
    ensures
        final(buf)@.len() == old(buf)@.len(),
        final(st).storage == old(st).storage,
        final(st).end_offs == old(st).end_offs,
        final(st).end_window == old(st).end_window,
        final(st).nend_bits == old(st).nend_bits,
        final(st).nbits_total == old(st).nbits_total,
        final(st).rng == old(st).rng,
        final(st).val == old(st).val,
        final(st).ext == old(st).ext,
        final(st).rem == old(st).rem,
        final(st).error == old(st).error,
        final(st).offs <= final(st).storage,
        (final(st).offs as int) + (final(st).end_offs as int) <= (final(st).storage as int),
        (old(st).offs as int) + (old(st).end_offs as int) >= (old(st).storage as int) ==> (
            res == -1 && final(st).offs == old(st).offs && final(buf)@ =~= old(buf)@
        ),
        (old(st).offs as int) + (old(st).end_offs as int) < (old(st).storage as int) ==> (
            res == 0
                && final(st).offs == old(st).offs + 1
                && final(buf)@ == old(buf)@.update(old(st).offs as int, value as u8)
                && spec_be_bytes(final(buf)@, final(st).offs as nat)
                    == spec_be_bytes(old(buf)@, old(st).offs as nat) * 256 + ((value as u8) as int)
        ),
))]
fn ec_write_byte(st: &mut EcState, buf: &mut [u8], value: u32) -> i32 {
    let idx = st.offs as usize;
    if st.offs + st.end_offs >= st.storage || idx >= buf.len() {
        -1
    } else {
        proof_decl! {
            let ghost prev_buf = buf@;
            let ghost prev_offs = st.offs as nat;
        }
        buf[idx] = value as u8;
        st.offs += 1;
        proof! {
            lemma_be_bytes_frame(prev_buf, buf@, prev_offs);
        }
        0
    }
}

/// Private helper: appends one byte to the tail of the encoder buffer.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        (old(st).storage as int) <= old(buf)@.len(),
        old(st).offs <= old(st).storage,
        old(st).end_offs <= old(st).storage,
        (old(st).offs as int) + (old(st).end_offs as int) <= (old(st).storage as int),
    ensures
        final(buf)@.len() == old(buf)@.len(),
        final(st).storage == old(st).storage,
        final(st).offs == old(st).offs,
        final(st).end_window == old(st).end_window,
        final(st).nend_bits == old(st).nend_bits,
        final(st).nbits_total == old(st).nbits_total,
        final(st).rng == old(st).rng,
        final(st).val == old(st).val,
        final(st).ext == old(st).ext,
        final(st).rem == old(st).rem,
        final(st).error == old(st).error,
        final(st).end_offs <= final(st).storage,
        (final(st).offs as int) + (final(st).end_offs as int) <= (final(st).storage as int),
        forall|i: int| 0 <= i < (old(st).offs as int) ==> final(buf)@[i] == old(buf)@[i],
        res == 0 || res == -1,
))]
fn ec_write_byte_at_end(st: &mut EcState, buf: &mut [u8], value: u32) -> i32 {
    if st.offs + st.end_offs >= st.storage {
        -1
    } else {
        let next_end = st.end_offs + 1;
        let idx = (st.storage - next_end) as usize;
        if idx >= buf.len() {
            -1
        } else {
            st.end_offs = next_end;
            buf[idx] = value as u8;
            0
        }
    }
}

/// Private helper: propagates carry bit across buffered `rem` and `ext` 0xFF run.
/// Proves exact stream identity `stream_after == 256 * stream_before + c` whenever `error == 0`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        0 <= c <= 511,
        (old(st).storage as int) <= old(buf)@.len(),
        old(st).offs <= old(st).storage,
        old(st).end_offs <= old(st).storage,
        (old(st).offs as int) + (old(st).end_offs as int) <= (old(st).storage as int),
        -1 <= old(st).rem <= 255,
        old(st).rem < 0 ==> old(st).offs == 0,
        old(st).ext < u32::MAX,
    ensures
        final(buf)@.len() == old(buf)@.len(),
        final(st).storage == old(st).storage,
        final(st).end_offs == old(st).end_offs,
        final(st).end_window == old(st).end_window,
        final(st).nend_bits == old(st).nend_bits,
        final(st).nbits_total == old(st).nbits_total,
        final(st).rng == old(st).rng,
        final(st).val == old(st).val,
        final(st).offs <= final(st).storage,
        (final(st).offs as int) + (final(st).end_offs as int) <= (final(st).storage as int),
        -1 <= final(st).rem <= 255,
        final(st).rem < 0 ==> final(st).offs == 0,
        c != 255 ==> final(st).ext == 0 && final(st).rem == (c & 255),
        c == 255 ==> final(st).ext == old(st).ext + 1 && final(st).rem == old(st).rem,
        (old(st).error == 0 && final(st).error == 0 && (old(st).rem < 255 || c <= 255) && (old(st).rem >= 0 || c <= 255)) ==> (
            spec_enc_stream_val(final(buf)@, final(st).offs as nat, final(st).rem as int, final(st).ext as nat)
                == 256 * spec_enc_stream_val(old(buf)@, old(st).offs as nat, old(st).rem as int, old(st).ext as nat) + (c as int)
        ),
))]
fn ec_enc_carry_out(st: &mut EcState, buf: &mut [u8], c: i32) {
    if c == EC_SYM_MAX as i32 {
        st.ext = st.ext.wrapping_add(1);
        proof! {
            lemma_pow2_8();
            let e = (st.ext - 1) as nat;
            lemma_pow2_add(8, 8 * e);
            assert(8 * (e + 1) == 8 + 8 * e);
            if st.rem >= 0 {
                lemma_pow2_add(8, 8 * (1 + e));
                assert(8 * (1 + (e + 1)) == 8 + 8 * (1 + e));
                assert(
                    spec_be_bytes(buf@, st.offs as nat) * (256 * (spec_pow2(8 * (1 + e)) as int))
                        + (st.rem as int) * (256 * (spec_pow2(8 * e) as int))
                        + (256 * (spec_pow2(8 * e) as int)) - 1
                        == 256 * (spec_be_bytes(buf@, st.offs as nat) * (spec_pow2(8 * (1 + e)) as int)
                            + (st.rem as int) * (spec_pow2(8 * e) as int)
                            + (spec_pow2(8 * e) as int) - 1) + 255
                ) by (nonlinear_arith);
            } else {
                let pe = spec_pow2(8 * e) as int;
                assert(256 * pe - 1 == 256 * (pe - 1) + 255) by (nonlinear_arith);
            }
        }
    } else {
        let carry: i32 = c >> EC_SYM_BITS;
        let low: i32 = c & (EC_SYM_MAX as i32);
        proof! {
            assert((carry == 0 || carry == 1) && 0 <= low <= 255 && carry * 256 + low == c)
                by (bit_vector)
                requires 0 <= c <= 511 && carry == (c >> 8u32) && low == (c & 255i32);
            assert((0i32 | (-1i32)) != 0i32 && (0i32 | 0i32) == 0i32) by (bit_vector);
        }
        proof_decl! {
            let ghost init_stream = spec_enc_stream_val(buf@, st.offs as nat, st.rem as int, st.ext as nat);
            let ghost init_err = st.error;
            let ghost init_rem = st.rem;
            let ghost init_ext = st.ext as nat;
            let ghost init_be = spec_be_bytes(buf@, st.offs as nat);
        }
        if st.rem >= 0 {
            let value = (st.rem + carry) as u32;
            proof! {
                assert(0 <= st.rem + carry <= 256);
            }
            let err = ec_write_byte(st, buf, value);
            proof_decl! {
                let ghost prev_err = st.error;
            }
            st.error |= err;
            proof! {
                if init_err == 0 && st.error == 0 {
                    assert(prev_err == 0);
                    assert(err == 0);
                    if init_rem + carry <= 255 {
                        assert(((value as u8) as int) == init_rem + carry);
                        assert(spec_be_bytes(buf@, st.offs as nat) == init_be * 256 + init_rem + carry);
                    }
                }
            }
        }
        if st.ext > 0 {
            let sym: u32 = (EC_SYM_MAX + (carry as u32)) & EC_SYM_MAX;
            proof! {
                assert(sym == (if carry == 0 { 255u32 } else { 0u32 })) by (bit_vector)
                    requires (carry == 0 || carry == 1) && sym == (add(255u32, carry as u32) & 255u32);
                lemma_pow2_8();
                lemma_pow2_add(8, 8 * init_ext);
                assert(8 * (1 + init_ext) == 8 + 8 * init_ext);
                if init_err == 0 && st.error == 0 && (init_rem >= 0 || c <= 255) && init_rem + carry <= 255 {
                    let p = spec_pow2(8 * init_ext) as int;
                    if init_rem >= 0 {
                        assert(spec_pow2(8 * (1 + init_ext)) as int == 256 * p);
                        if carry == 0 {
                            assert((init_be * 256 + init_rem) * p + (p - 1) == init_be * (256 * p) + init_rem * p + p - 1)
                                by (nonlinear_arith);
                        } else {
                            assert((init_be * 256 + init_rem + 1) * p == init_be * (256 * p) + init_rem * p + p)
                                by (nonlinear_arith);
                        }
                    } else {
                        assert(carry == 0 && st.offs == 0 && spec_be_bytes(buf@, 0) == 0);
                        assert(0 * p + (p - 1) == init_stream + 0) by (nonlinear_arith)
                            requires init_stream == p - 1;
                    }
                }
            }
            verus_while! {
                while (st.ext > 0)
                spec [
                    invariant
                        buf@.len() == old(buf)@.len(),
                        st.storage == old(st).storage,
                        (st.storage as int) <= buf@.len(),
                        st.end_offs == old(st).end_offs,
                        st.end_window == old(st).end_window,
                        st.nend_bits == old(st).nend_bits,
                        st.nbits_total == old(st).nbits_total,
                        st.rng == old(st).rng,
                        st.val == old(st).val,
                        st.rem == old(st).rem,
                        st.offs <= st.storage,
                        (st.offs as int) + (st.end_offs as int) <= (st.storage as int),
                        -1 <= st.rem <= 255,
                        carry == 0 || carry == 1,
                        sym == (if carry == 0 { 255u32 } else { 0u32 }),
                        (init_err == 0 && st.error == 0 && (init_rem >= 0 || c <= 255) && init_rem + carry <= 255) ==> (
                            spec_be_bytes(buf@, st.offs as nat) * (spec_pow2(8 * (st.ext as nat)) as int)
                                + (if carry == 0 { (spec_pow2(8 * (st.ext as nat)) as int) - 1 } else { 0 })
                                == init_stream + (carry as int)
                        ),
                    decreases st.ext,
                ]
                {
                    proof_decl! {
                        let ghost prev_be = spec_be_bytes(buf@, st.offs as nat);
                        let ghost prev_ext = st.ext as nat;
                        let ghost prev_err = st.error;
                    }
                    let err = ec_write_byte(st, buf, sym);
                    st.error |= err;
                    st.ext -= 1;
                    proof! {
                        assert((prev_err == 0 && (prev_err | err) == 0) ==> err == 0) by (bit_vector)
                            requires err == 0i32 || err == -1i32;
                        if init_err == 0 && st.error == 0 && (init_rem >= 0 || c <= 255) && init_rem + carry <= 255 {
                            assert(prev_err == 0) by (bit_vector)
                                requires (prev_err | err) == 0i32 && (err == 0i32 || err == -1i32);
                            assert(err == 0);
                            assert((sym as u8) as int == (if carry == 0 { 255int } else { 0int }));
                            lemma_pow2_8();
                            let next_ext = st.ext as nat;
                            lemma_pow2_add(8, 8 * next_ext);
                            assert(8 * prev_ext == 8 + 8 * next_ext);
                            let p = spec_pow2(8 * next_ext) as int;
                            assert(spec_pow2(8 * prev_ext) as int == 256 * p);
                            if carry == 0 {
                                assert((prev_be * 256 + 255) * p + (p - 1) == prev_be * (256 * p) + (256 * p - 1))
                                    by (nonlinear_arith);
                            } else {
                                assert((prev_be * 256 + 0) * p == prev_be * (256 * p))
                                    by (nonlinear_arith);
                            }
                        }
                    }
                }
            }
            proof! {
                if init_err == 0 && st.error == 0 && (init_rem >= 0 || c <= 255) && init_rem + carry <= 255 {
                    assert(st.ext == 0);
                    assert(8 * (st.ext as nat) == 0);
                    assert(spec_pow2(0) == 1);
                    let p0: int = spec_pow2(8 * (st.ext as nat)) as int;
                    assert(p0 == 1);
                    assert(spec_be_bytes(buf@, st.offs as nat) == init_stream + (carry as int))
                        by (nonlinear_arith)
                        requires
                            p0 == 1,
                            spec_be_bytes(buf@, st.offs as nat) * p0
                                + (if carry == 0 { p0 - 1 } else { 0 })
                                == init_stream + (carry as int);
                }
            }
        } else {
            proof! {
                if init_err == 0 && st.error == 0 && (init_rem >= 0 || c <= 255) && init_rem + carry <= 255 {
                    assert(init_ext == 0);
                    lemma_pow2_8();
                    assert(spec_pow2(0) == 1);
                    assert(spec_pow2(8) == 256);
                    assert(8 * (1 + init_ext) == 8 && 8 * init_ext == 0);
                    if init_rem >= 0 {
                        let p8: int = spec_pow2(8 * (1 + init_ext)) as int;
                        let p0: int = spec_pow2(8 * init_ext) as int;
                        assert(p8 == 256 && p0 == 1);
                        assert(init_be * p8 + init_rem * p0 + p0 - 1 == init_be * 256 + init_rem) by (nonlinear_arith)
                            requires p8 == 256, p0 == 1;
                        assert(spec_be_bytes(buf@, st.offs as nat) == init_stream + (carry as int));
                    } else {
                        assert(carry == 0 && st.offs == 0 && spec_be_bytes(buf@, 0) == 0 && init_stream == 0);
                    }
                }
            }
        }
        st.rem = low;
        proof! {
            lemma_pow2_8();
            if init_err == 0 && st.error == 0 && (init_rem >= 0 || c <= 255) && init_rem + carry <= 255 {
                assert(st.ext == 0);
                assert(spec_pow2(0) == 1);
                assert(spec_pow2(8) == 256);
                let p8: int = spec_pow2(8 * (1 + (st.ext as nat))) as int;
                let p0: int = spec_pow2(8 * (st.ext as nat)) as int;
                assert(p8 == 256 && p0 == 1);
                assert(spec_be_bytes(buf@, st.offs as nat) * p8 + (low as int) * p0 + p0 - 1
                    == 256 * init_stream + (c as int))
                    by (nonlinear_arith)
                    requires
                        p8 == 256,
                        p0 == 1,
                        spec_be_bytes(buf@, st.offs as nat) == init_stream + (carry as int),
                        carry * 256 + low == c;
            }
        }
    }
}

/// Private helper: normalizes encoder state into `EC_CODE_BOT < rng <= EC_CODE_TOP` in `<= 3` iterations.
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        spec_enc_pre_norm_inv(*old(st), old(buf)@.len()),
        old(st).rem < 0 ==> old(st).offs == 0,
        old(st).ext <= u32::MAX - 3,
        old(st).nbits_total <= i32::MAX - 24,
    ensures
        final(buf)@.len() == old(buf)@.len(),
        spec_enc_inv(*final(st), final(buf)@.len()),
        final(st).storage == old(st).storage,
        final(st).end_offs == old(st).end_offs,
        final(st).end_window == old(st).end_window,
        final(st).nend_bits == old(st).nend_bits,
        final(st).rem < 0 ==> final(st).offs == 0,
        final(st).nbits_total == old(st).nbits_total + (spec_norm_iters(old(st).rng) as i32) * 8,
        spec_norm_iters(old(st).rng) <= 3,
        final(st).rng as int == (old(st).rng as int) * (spec_pow2(8 * spec_norm_iters(old(st).rng)) as int),
))]
fn ec_enc_normalize(st: &mut EcState, buf: &mut [u8]) {
    proof_decl! {
        let ghost init_iters = spec_norm_iters(st.rng);
        let ghost init_nbits = st.nbits_total as int;
        let ghost init_rng = st.rng as int;
        let ghost mut steps: nat = 0;
    }
    proof! {
        assert(spec_pow2(8 * steps) == 1);
    }
    verus_while! {
        while (st.rng <= EC_CODE_BOT)
        spec [
            invariant
                buf@.len() == old(buf)@.len(),
                spec_enc_pre_norm_inv(*st, buf@.len()),
                st.storage == old(st).storage,
                st.end_offs == old(st).end_offs,
                st.end_window == old(st).end_window,
                st.nend_bits == old(st).nend_bits,
                st.rem < 0 ==> st.offs == 0,
                steps + spec_norm_iters(st.rng) == init_iters,
                init_iters <= 3,
                init_nbits <= i32::MAX - 24,
                st.ext <= u32::MAX - 3 + steps,
                st.nbits_total as int == init_nbits + (steps as int) * 8,
                st.rng as int == init_rng * (spec_pow2(8 * steps) as int),
            decreases spec_norm_iters(st.rng),
        ]
        {
            proof! {
                lemma_enc_norm_step(st.val, st.rng);
            }
            let sym = (st.val >> EC_CODE_SHIFT) as i32;
            ec_enc_carry_out(st, buf, sym);
            st.val = (st.val << EC_SYM_BITS) & (EC_CODE_TOP - 1);
            st.rng <<= EC_SYM_BITS;
            st.nbits_total += EC_SYM_BITS as i32;
            proof! {
                lemma_pow2_8();
                lemma_pow2_add(8, 8 * steps);
                assert(8 * (steps + 1) == 8 + 8 * steps);
                assert(
                    (init_rng * (spec_pow2(8 * steps) as int)) * 256
                        == init_rng * (256 * (spec_pow2(8 * steps) as int))
                ) by (nonlinear_arith);
                steps = steps + 1;
            }
        }
    }
}

/// Encodes a symbol with cumulative frequency interval `[fl, fh)` out of `ft`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        spec_enc_inv(*old(st), old(buf)@.len()),
        old(st).rem < 0 ==> old(st).offs == 0,
        old(st).ext <= u32::MAX - 3,
        old(st).nbits_total <= i32::MAX - 24,
        1 <= ft <= EC_CODE_BOT,
        fl < fh <= ft,
    ensures
        final(buf)@.len() == old(buf)@.len(),
        spec_enc_inv(*final(st), final(buf)@.len()),
        final(st).storage == old(st).storage,
        final(st).end_offs == old(st).end_offs,
        final(st).rem < 0 ==> final(st).offs == 0,
        final(st).nbits_total <= old(st).nbits_total + 24,
))]
pub fn ec_encode(st: &mut EcState, buf: &mut [u8], fl: u32, fh: u32, ft: u32) {
    if ft == 0 {
        return;
    }
    let r = st.rng / ft;
    proof! {
        assert(r >= 1 && (r as int) * (ft as int) <= (st.rng as int)) by (nonlinear_arith)
            requires
                EC_CODE_BOT < st.rng <= EC_CODE_TOP,
                1 <= ft <= EC_CODE_BOT,
                r == st.rng / ft;
    }
    if fl > 0 {
        let diff = ft - fl;
        let span = fh - fl;
        proof! {
            assert((r as int) * (diff as int) <= (st.rng as int)
                && 1 <= (r as int) * (span as int) <= (r as int) * (diff as int)) by (nonlinear_arith)
                requires
                    r >= 1,
                    (r as int) * (ft as int) <= (st.rng as int),
                    0 < fl < fh <= ft,
                    diff == ft - fl,
                    span == fh - fl;
        }
        let prod_diff = r * diff;
        let prod_span = r * span;
        st.val = st.val + (st.rng - prod_diff);
        st.rng = prod_span;
    } else {
        let hi_rem = ft - fh;
        proof! {
            assert((r as int) * (hi_rem as int) < (st.rng as int)) by (nonlinear_arith)
                requires
                    r >= 1,
                    (r as int) * (ft as int) <= (st.rng as int),
                    0 < fh <= ft,
                    hi_rem == ft - fh;
        }
        let prod_hi = r * hi_rem;
        st.rng = st.rng - prod_hi;
    }
    ec_enc_normalize(st, buf);
}

/// Encodes a symbol with cumulative frequency interval `[fl, fh)` out of `2^bits`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        spec_enc_inv(*old(st), old(buf)@.len()),
        old(st).rem < 0 ==> old(st).offs == 0,
        old(st).ext <= u32::MAX - 3,
        old(st).nbits_total <= i32::MAX - 24,
        1 <= bits <= 15,
        fl < fh <= (1u32 << bits),
    ensures
        final(buf)@.len() == old(buf)@.len(),
        spec_enc_inv(*final(st), final(buf)@.len()),
        final(st).storage == old(st).storage,
        final(st).end_offs == old(st).end_offs,
))]
pub fn ec_encode_bin(st: &mut EcState, buf: &mut [u8], fl: u32, fh: u32, bits: u32) {
    let cur_rng = st.rng;
    let r = cur_rng >> bits;
    let total = 1u32 << bits;
    proof! {
        assert(1u32 <= total <= 32768u32 && r >= 1u32 && (r as u64) * (total as u64) <= (cur_rng as u64))
            by (bit_vector)
            requires
                0x0080_0000u32 < cur_rng <= 0x8000_0000u32,
                1u32 <= bits <= 15u32,
                r == (cur_rng >> bits),
                total == (1u32 << bits);
    }
    if fl > 0 {
        let diff = total - fl;
        let span = fh - fl;
        proof! {
            assert((r as int) * (diff as int) <= (cur_rng as int)
                && 1 <= (r as int) * (span as int) <= (r as int) * (diff as int)) by (nonlinear_arith)
                requires
                    r >= 1,
                    (r as int) * (total as int) <= (cur_rng as int),
                    0 < fl < fh <= total,
                    diff == total - fl,
                    span == fh - fl;
        }
        let prod_diff = r * diff;
        let prod_span = r * span;
        st.val = st.val + (cur_rng - prod_diff);
        st.rng = prod_span;
    } else {
        let hi_rem = total - fh;
        proof! {
            assert((r as int) * (hi_rem as int) < (cur_rng as int)) by (nonlinear_arith)
                requires
                    r >= 1,
                    (r as int) * (total as int) <= (cur_rng as int),
                    0 < fh <= total,
                    hi_rem == total - fh;
        }
        let prod_hi = r * hi_rem;
        st.rng = cur_rng - prod_hi;
    }
    ec_enc_normalize(st, buf);
}

/// Encodes a single bit with probability `1 / 2^logp` of being 1.
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        spec_enc_inv(*old(st), old(buf)@.len()),
        old(st).rem < 0 ==> old(st).offs == 0,
        old(st).ext <= u32::MAX - 3,
        old(st).nbits_total <= i32::MAX - 24,
        1 <= logp <= 15,
    ensures
        final(buf)@.len() == old(buf)@.len(),
        spec_enc_inv(*final(st), final(buf)@.len()),
        final(st).storage == old(st).storage,
        final(st).end_offs == old(st).end_offs,
))]
pub fn ec_enc_bit_logp(st: &mut EcState, buf: &mut [u8], val: i32, logp: u32) {
    let r = st.rng;
    let l = st.val;
    let s = r >> logp;
    proof! {
        assert(1u32 <= s < r) by (bit_vector)
            requires
                0x0080_0000u32 < r <= 0x8000_0000u32,
                1u32 <= logp <= 15u32,
                s == (r >> logp);
    }
    let r_minus_s = r - s;
    if val != 0 {
        st.val = l + r_minus_s;
        st.rng = s;
    } else {
        st.rng = r_minus_s;
    }
    ec_enc_normalize(st, buf);
}

/// Encodes a symbol using an 8-bit inverse CDF table.
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        spec_enc_inv(*old(st), old(buf)@.len()),
        old(st).rem < 0 ==> old(st).offs == 0,
        old(st).ext <= u32::MAX - 3,
        old(st).nbits_total <= i32::MAX - 24,
        1 <= ftb <= 8,
        s < icdf@.len(),
        s == 0 ==> (icdf@[0] as u32) < (1u32 << ftb),
        s > 0 ==> (icdf@[(s - 1) as int] as u32) <= (1u32 << ftb)
            && icdf@[(s - 1) as int] > icdf@[s as int],
    ensures
        final(buf)@.len() == old(buf)@.len(),
        spec_enc_inv(*final(st), final(buf)@.len()),
        final(st).storage == old(st).storage,
        final(st).end_offs == old(st).end_offs,
))]
pub fn ec_enc_icdf(st: &mut EcState, buf: &mut [u8], s: usize, icdf: &[u8], ftb: u32) {
    if s >= icdf.len() {
        return;
    }
    let cur_rng = st.rng;
    let r = cur_rng >> ftb;
    proof! {
        assert(r >= 1u32 && (r as u64) * ((1u32 << ftb) as u64) <= (cur_rng as u64)) by (bit_vector)
            requires
                0x0080_0000u32 < cur_rng <= 0x8000_0000u32,
                1u32 <= ftb <= 8u32,
                r == (cur_rng >> ftb);
    }
    if s > 0 {
        let high = icdf[s - 1] as u32;
        let low = icdf[s] as u32;
        let span = high - low;
        proof! {
            assert((r as int) * (high as int) <= (cur_rng as int)
                && 1 <= (r as int) * (span as int) <= (r as int) * (high as int)) by (nonlinear_arith)
                requires
                    r >= 1,
                    (r as int) * ((1u32 << ftb) as int) <= (cur_rng as int),
                    low < high <= (1u32 << ftb),
                    span == high - low;
        }
        let prod_hi = r * high;
        let prod_span = r * span;
        st.val = st.val + (cur_rng - prod_hi);
        st.rng = prod_span;
    } else {
        let low = icdf[0] as u32;
        proof! {
            assert((r as int) * (low as int) < (cur_rng as int)) by (nonlinear_arith)
                requires
                    r >= 1,
                    (r as int) * ((1u32 << ftb) as int) <= (cur_rng as int),
                    low < (1u32 << ftb);
        }
        let prod_lo = r * low;
        st.rng = cur_rng - prod_lo;
    }
    ec_enc_normalize(st, buf);
}

/// Encodes a symbol using a 16-bit inverse CDF table.
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        spec_enc_inv(*old(st), old(buf)@.len()),
        old(st).rem < 0 ==> old(st).offs == 0,
        old(st).ext <= u32::MAX - 3,
        old(st).nbits_total <= i32::MAX - 24,
        1 <= ftb <= 15,
        s < icdf@.len(),
        s == 0 ==> (icdf@[0] as u32) < (1u32 << ftb),
        s > 0 ==> (icdf@[(s - 1) as int] as u32) <= (1u32 << ftb)
            && icdf@[(s - 1) as int] > icdf@[s as int],
    ensures
        final(buf)@.len() == old(buf)@.len(),
        spec_enc_inv(*final(st), final(buf)@.len()),
        final(st).storage == old(st).storage,
        final(st).end_offs == old(st).end_offs,
))]
pub fn ec_enc_icdf16(st: &mut EcState, buf: &mut [u8], s: usize, icdf: &[u16], ftb: u32) {
    if s >= icdf.len() {
        return;
    }
    let cur_rng = st.rng;
    let r = cur_rng >> ftb;
    proof! {
        assert(r >= 1u32 && (r as u64) * ((1u32 << ftb) as u64) <= (cur_rng as u64)) by (bit_vector)
            requires
                0x0080_0000u32 < cur_rng <= 0x8000_0000u32,
                1u32 <= ftb <= 15u32,
                r == (cur_rng >> ftb);
    }
    if s > 0 {
        let high = icdf[s - 1] as u32;
        let low = icdf[s] as u32;
        let span = high - low;
        proof! {
            assert((r as int) * (high as int) <= (cur_rng as int)
                && 1 <= (r as int) * (span as int) <= (r as int) * (high as int)) by (nonlinear_arith)
                requires
                    r >= 1,
                    (r as int) * ((1u32 << ftb) as int) <= (cur_rng as int),
                    low < high <= (1u32 << ftb),
                    span == high - low;
        }
        let prod_hi = r * high;
        let prod_span = r * span;
        st.val = st.val + (cur_rng - prod_hi);
        st.rng = prod_span;
    } else {
        let low = icdf[0] as u32;
        proof! {
            assert((r as int) * (low as int) < (cur_rng as int)) by (nonlinear_arith)
                requires
                    r >= 1,
                    (r as int) * ((1u32 << ftb) as int) <= (cur_rng as int),
                    low < (1u32 << ftb);
        }
        let prod_lo = r * low;
        st.rng = cur_rng - prod_lo;
    }
    ec_enc_normalize(st, buf);
}

/// Appends `bits` raw bits (`1..=25`) to the tail of the stream.
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        spec_enc_inv(*old(st), old(buf)@.len()),
        old(st).rem < 0 ==> old(st).offs == 0,
        old(st).nbits_total <= i32::MAX - 25,
        1 <= bits <= 25,
    ensures
        final(buf)@.len() == old(buf)@.len(),
        spec_enc_inv(*final(st), final(buf)@.len()),
        final(st).storage == old(st).storage,
        final(st).offs == old(st).offs,
        final(st).rng == old(st).rng,
        final(st).val == old(st).val,
        final(st).rem == old(st).rem,
        final(st).ext == old(st).ext,
        final(st).nbits_total == old(st).nbits_total + (bits as i32),
))]
pub fn ec_enc_bits(st: &mut EcState, buf: &mut [u8], fl: u32, bits: u32) {
    let mut window = st.end_window;
    let mut used = st.nend_bits;
    if (used as u32) + bits > EC_WINDOW_SIZE {
        verus_while! {
            while (used >= EC_SYM_BITS as i32)
            spec [
                invariant
                    buf@.len() == old(buf)@.len(),
                    spec_enc_inv(*st, buf@.len()),
                    st.storage == old(st).storage,
                    st.offs == old(st).offs,
                    st.rng == old(st).rng,
                    st.val == old(st).val,
                    st.rem == old(st).rem,
                    st.ext == old(st).ext,
                    st.nbits_total == old(st).nbits_total,
                    0 <= used <= 32,
                decreases used,
            ]
            {
                let err = ec_write_byte_at_end(st, buf, window & EC_SYM_MAX);
                st.error |= err;
                window >>= EC_SYM_BITS;
                used -= EC_SYM_BITS as i32;
            }
        }
    }
    window |= fl << (used as u32);
    used += bits as i32;
    st.end_window = window;
    st.nend_bits = used;
    st.nbits_total += bits as i32;
}

/// Encodes an unsigned integer `fl` in `[0, ft)` (`ft >= 2`).
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        spec_enc_inv(*old(st), old(buf)@.len()),
        old(st).rem < 0 ==> old(st).offs == 0,
        old(st).ext <= u32::MAX - 3,
        old(st).nbits_total <= i32::MAX - 49,
        ft > 1,
        fl < ft,
    ensures
        final(buf)@.len() == old(buf)@.len(),
        spec_enc_inv(*final(st), final(buf)@.len()),
        final(st).storage == old(st).storage,
))]
pub fn ec_enc_uint(st: &mut EcState, buf: &mut [u8], fl: u32, ft: u32) {
    if ft <= 1 {
        return;
    }
    let ft_m1 = ft - 1;
    let ftb_i32 = ec_ilog(ft_m1);
    if (ftb_i32 as u32) > EC_UINT_BITS {
        let ftb_rem = (ftb_i32 as u32) - EC_UINT_BITS;
        proof! {
            assert(1u32 <= ftb_rem <= 24u32);
            if ftb_i32 < 32 {
                lemma_uint_split_bijection(fl, ft_m1, ftb_rem);
            } else {
                assert((fl >> 24u32) <= (ft_m1 >> 24u32) && (ft_m1 >> 24u32) < 256u32) by (bit_vector)
                    requires fl <= ft_m1 && ftb_rem == 24u32;
            }
        }
        let ft_small = (ft_m1 >> ftb_rem) + 1;
        let fl_small = fl >> ftb_rem;
        ec_encode(st, buf, fl_small, fl_small + 1, ft_small);
        proof! {
            assert((1u32 << ftb_rem) >= 2u32) by (bit_vector)
                requires 1u32 <= ftb_rem <= 24u32;
        }
        let mask = (1u32 << ftb_rem) - 1;
        ec_enc_bits(st, buf, fl & mask, ftb_rem);
    } else {
        proof! {
            assert(ft <= 256u32) by (bit_vector)
                requires
                    ft > 1u32,
                    ft_m1 == ft - 1u32,
                    1i32 <= ftb_i32 <= 8i32,
                    ft_m1 < (1u32 << (ftb_i32 as u32));
        }
        ec_encode(st, buf, fl, fl + 1, ft);
    }
}

/// Patches the top `nbits` (`<= 8`) bits at the start of the encoded stream.
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        spec_enc_inv(*old(st), old(buf)@.len()),
        nbits <= EC_SYM_BITS,
    ensures
        final(buf)@.len() == old(buf)@.len(),
        final(st).storage == old(st).storage,
        final(st).offs == old(st).offs,
        final(st).end_offs == old(st).end_offs,
        final(st).rng == old(st).rng,
        final(st).nend_bits == old(st).nend_bits,
        -1 <= final(st).rem <= 255,
))]
pub fn ec_enc_patch_initial_bits(st: &mut EcState, buf: &mut [u8], val: u32, nbits: u32) {
    let shift = EC_SYM_BITS - nbits;
    proof! {
        assert((1u32 << nbits) >= 1u32) by (bit_vector)
            requires nbits <= 8u32;
    }
    let low_mask = (1u32 << nbits) - 1;
    let mask = low_mask << shift;
    let val_masked = (val & low_mask) << shift;
    proof! {
        assert(mask <= 255u32 && val_masked <= 255u32) by (bit_vector)
            requires
                nbits <= 8u32,
                shift == 8u32 - nbits,
                low_mask == sub(1u32 << nbits, 1u32),
                mask == (low_mask << shift),
                val_masked == ((val & low_mask) << shift);
    }
    if st.offs > 0 {
        if buf.is_empty() {
            return;
        }
        let byte = buf[0] as u32;
        let patched = (byte & !mask) | val_masked;
        proof! {
            assert(patched <= 255u32) by (bit_vector)
                requires byte <= 255u32 && mask <= 255u32 && val_masked <= 255u32
                    && patched == ((byte & !mask) | val_masked);
        }
        buf[0] = patched as u8;
    } else if st.rem >= 0 {
        let rem_u = st.rem as u32;
        let new_rem = (rem_u & !mask) | val_masked;
        proof! {
            assert(new_rem <= 255u32) by (bit_vector)
                requires rem_u <= 255u32 && mask <= 255u32 && val_masked <= 255u32
                    && new_rem == ((rem_u & !mask) | val_masked);
        }
        st.rem = new_rem as i32;
    } else if st.rng <= (EC_CODE_TOP >> nbits) {
        let mask_shifted = mask << EC_CODE_SHIFT;
        st.val = (st.val & !mask_shifted) | (val_masked << EC_CODE_SHIFT);
    } else {
        st.error = -1;
    }
}

/// Shrinks encoder storage to `size`, shifting tail raw-bit bytes down with zero panic/OOB.
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        spec_enc_inv(*old(st), old(buf)@.len()),
        (old(st).offs as int) + (old(st).end_offs as int) <= (size as int),
        (size as int) <= old(buf)@.len(),
    ensures
        final(buf)@.len() == old(buf)@.len(),
        spec_enc_inv(*final(st), final(buf)@.len()),
        size < old(st).storage ==> final(st).storage == size,
        size >= old(st).storage ==> final(st).storage == old(st).storage,
        final(st).offs == old(st).offs,
        final(st).end_offs == old(st).end_offs,
        final(st).rng == old(st).rng,
        final(st).val == old(st).val,
        forall|i: int| 0 <= i < (old(st).offs as int) ==> #[trigger] final(buf)@[i] == old(buf)@[i],
        size < old(st).storage ==> forall|k: int| 0 <= k < (old(st).end_offs as int) ==>
            #[trigger] final(buf)@[(size - old(st).end_offs) as int + k]
                == old(buf)@[(old(st).storage - old(st).end_offs) as int + k],
))]
pub fn ec_enc_shrink(st: &mut EcState, buf: &mut [u8], size: u32) {
    if size < st.storage {
        let len = st.end_offs as usize;
        if len > 0 {
            let src_start = (st.storage - st.end_offs) as usize;
            let dst_start = (size - st.end_offs) as usize;
            if buf.len() < len || src_start > buf.len() - len || dst_start > buf.len() - len {
                return;
            }
            let mut k: usize = 0;
            verus_while! {
                while (k < len)
                spec [
                    invariant
                        buf@.len() == old(buf)@.len(),
                        len == old(st).end_offs as usize,
                        size < old(st).storage,
                        (old(st).storage as usize) <= buf@.len(),
                        (old(st).offs as int) + (old(st).end_offs as int) <= (size as int),
                        src_start == (old(st).storage - old(st).end_offs) as usize,
                        dst_start == (size - old(st).end_offs) as usize,
                        dst_start < src_start,
                        0 <= k <= len,
                        forall|i: int| 0 <= i < (old(st).offs as int) ==> #[trigger] buf@[i] == old(buf)@[i],
                        forall|j: int| 0 <= j < k ==> #[trigger] buf@[dst_start + j] == old(buf)@[src_start + j],
                        forall|j: int| k <= j < len ==> #[trigger] buf@[src_start + j] == old(buf)@[src_start + j],
                    decreases len - k,
                ]
                {
                    let byte = buf[src_start + k];
                    buf[dst_start + k] = byte;
                    k += 1;
                }
            }
        }
        st.storage = size;
    }
}

/// Finalizes the range encoder, flushing carry bytes, tail window bytes, zero gap, and residual tail bits.
/// Preserves `st.rng` (`final_range`) unchanged.
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        spec_enc_inv(*old(st), old(buf)@.len()),
        old(st).rem < 0 ==> old(st).offs == 0,
        old(st).ext <= u32::MAX - 3,
    ensures
        final(buf)@.len() == old(buf)@.len(),
        final(st).rng == old(st).rng,
        final(st).storage == old(st).storage,
        final(st).offs <= final(st).storage,
        final(st).end_offs <= final(st).storage,
        (final(st).offs as int) + (final(st).end_offs as int) <= (final(st).storage as int),
        0 <= final(st).nend_bits < 8,
))]
pub fn ec_enc_done(st: &mut EcState, buf: &mut [u8]) {
    let mut window = st.end_window;
    let mut used = st.nend_bits;
    let ilog_rng = ec_ilog(st.rng);
    proof! {
        lemma_enc_done_interval(st.val, st.rng, ilog_rng as u32);
    }
    let mut l: i32 = (EC_CODE_BITS as i32) - ilog_rng;
    let mut msk: u32 = (EC_CODE_TOP - 1) >> (l as u32);
    let mut end: u32 = (st.val + msk) & !msk;
    if (end | msk) >= st.val.wrapping_add(st.rng) {
        l += 1;
        msk >>= 1;
        end = (st.val + msk) & !msk;
    }
    verus_while! {
        while (l > 0)
        spec [
            invariant
                buf@.len() == old(buf)@.len(),
                st.storage == old(st).storage,
                (st.storage as int) <= buf@.len(),
                st.rng == old(st).rng,
                st.end_offs == old(st).end_offs,
                st.offs <= st.storage,
                st.end_offs <= st.storage,
                (st.offs as int) + (st.end_offs as int) <= (st.storage as int),
                -1 <= st.rem <= 255,
                st.rem < 0 ==> st.offs == 0,
                -7 <= l <= 9,
                l > 8 ==> st.ext <= u32::MAX - 3,
                0 < l <= 8 ==> st.ext <= u32::MAX - 2,
                l <= 0 ==> st.ext <= u32::MAX - 1,
            decreases if l > 0 { l } else { 0 },
        ]
        {
            let carry_u = end >> EC_CODE_SHIFT;
            proof! {
                assert(carry_u <= 511u32) by (bit_vector)
                    requires carry_u == (end >> 23u32);
            }
            let carry_in = carry_u as i32;
            ec_enc_carry_out(st, buf, carry_in);
            end = (end << EC_SYM_BITS) & (EC_CODE_TOP - 1);
            l -= EC_SYM_BITS as i32;
        }
    }
    if st.rem >= 0 || st.ext > 0 {
        ec_enc_carry_out(st, buf, 0);
    }
    verus_while! {
        while (used >= EC_SYM_BITS as i32)
        spec [
            invariant
                buf@.len() == old(buf)@.len(),
                st.storage == old(st).storage,
                (st.storage as int) <= buf@.len(),
                st.rng == old(st).rng,
                st.offs <= st.storage,
                st.end_offs <= st.storage,
                (st.offs as int) + (st.end_offs as int) <= (st.storage as int),
                0 <= used <= 32,
                -7 <= l <= 0,
            decreases used,
        ]
        {
            let err = ec_write_byte_at_end(st, buf, window & EC_SYM_MAX);
            st.error |= err;
            window >>= EC_SYM_BITS;
            used -= EC_SYM_BITS as i32;
        }
    }
    if st.error == 0 {
        let start = st.offs as usize;
        let end_idx = (st.storage - st.end_offs) as usize;
        let safe_end = if end_idx <= buf.len() { end_idx } else { buf.len() };
        let mut idx = start;
        verus_while! {
            while (idx < safe_end)
            spec [
                invariant
                    buf@.len() == old(buf)@.len(),
                    start <= idx <= safe_end,
                    safe_end == end_idx,
                    safe_end <= buf@.len(),
                decreases safe_end - idx,
            ]
            {
                buf[idx] = 0;
                idx += 1;
            }
        }
        if used > 0 {
            if st.end_offs >= st.storage {
                st.error = -1;
            } else {
                let l_remaining = -l;
                if st.offs + st.end_offs >= st.storage && l_remaining < used {
                    if l_remaining > 0 {
                        let lr_u = l_remaining as u32;
                        proof! {
                            assert((1u32 << lr_u) >= 2u32) by (bit_vector)
                                requires 1u32 <= lr_u <= 7u32;
                        }
                        window &= (1u32 << lr_u) - 1;
                    } else {
                        window = 0;
                    }
                    st.error = -1;
                }
                let idx_last = (st.storage - st.end_offs - 1) as usize;
                let low_byte = (window & 0xFF) as u8;
                if idx_last < buf.len() {
                    buf[idx_last] |= low_byte;
                }
            }
        }
    }
    st.end_window = window;
    st.nend_bits = used;
}

/// Private helper: reads one byte from the front of the decoder buffer, zero-padding on EOF.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        (old(st).storage as int) <= buf@.len(),
        old(st).offs <= old(st).storage,
    ensures
        final(st).storage == old(st).storage,
        final(st).end_offs == old(st).end_offs,
        final(st).end_window == old(st).end_window,
        final(st).nend_bits == old(st).nend_bits,
        final(st).nbits_total == old(st).nbits_total,
        final(st).rng == old(st).rng,
        final(st).val == old(st).val,
        final(st).ext == old(st).ext,
        final(st).rem == old(st).rem,
        final(st).error == old(st).error,
        final(st).offs <= final(st).storage,
        old(st).offs < old(st).storage ==> (
            final(st).offs == old(st).offs + 1 && res == buf@[old(st).offs as int]
        ),
        old(st).offs >= old(st).storage ==> (
            final(st).offs == old(st).offs && res == 0u8
        ),
))]
fn ec_read_byte(st: &mut EcState, buf: &[u8]) -> u8 {
    let idx = st.offs as usize;
    if st.offs < st.storage && idx < buf.len() {
        let byte = buf[idx];
        st.offs += 1;
        byte
    } else {
        0
    }
}

/// Private helper: reads one byte from the tail of the decoder buffer, zero-padding on EOF.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        (old(st).storage as int) <= buf@.len(),
        old(st).end_offs <= old(st).storage,
    ensures
        final(st).storage == old(st).storage,
        final(st).offs == old(st).offs,
        final(st).end_window == old(st).end_window,
        final(st).nend_bits == old(st).nend_bits,
        final(st).nbits_total == old(st).nbits_total,
        final(st).rng == old(st).rng,
        final(st).val == old(st).val,
        final(st).ext == old(st).ext,
        final(st).rem == old(st).rem,
        final(st).error == old(st).error,
        final(st).end_offs <= final(st).storage,
        old(st).end_offs < old(st).storage ==> (
            final(st).end_offs == old(st).end_offs + 1
                && res == buf@[(old(st).storage - old(st).end_offs - 1) as int]
        ),
        old(st).end_offs >= old(st).storage ==> (
            final(st).end_offs == old(st).end_offs && res == 0u8
        ),
))]
fn ec_read_byte_from_end(st: &mut EcState, buf: &[u8]) -> u8 {
    if st.end_offs < st.storage {
        let next_end = st.end_offs + 1;
        let idx = (st.storage - next_end) as usize;
        if idx < buf.len() {
            st.end_offs = next_end;
            buf[idx]
        } else {
            0
        }
    } else {
        0
    }
}

/// Private helper: normalizes decoder state into `EC_CODE_BOT < rng <= EC_CODE_TOP` in `<= 3` iterations,
/// strictly maintaining `0 <= val < rng`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        spec_dec_pre_norm_inv(*old(st), buf@.len()),
        old(st).nbits_total <= i32::MAX - 24,
    ensures
        spec_dec_inv(*final(st), buf@.len()),
        final(st).storage == old(st).storage,
        final(st).end_offs == old(st).end_offs,
        final(st).end_window == old(st).end_window,
        final(st).nend_bits == old(st).nend_bits,
        final(st).error == old(st).error,
        final(st).nbits_total == old(st).nbits_total + (spec_norm_iters(old(st).rng) as i32) * 8,
        spec_norm_iters(old(st).rng) <= 3,
        final(st).rng as int == (old(st).rng as int) * (spec_pow2(8 * spec_norm_iters(old(st).rng)) as int),
))]
fn ec_dec_normalize(st: &mut EcState, buf: &[u8]) {
    proof_decl! {
        let ghost init_iters = spec_norm_iters(st.rng);
        let ghost init_nbits = st.nbits_total as int;
        let ghost init_rng = st.rng as int;
        let ghost mut steps: nat = 0;
    }
    proof! {
        assert(spec_pow2(8 * steps) == 1);
    }
    verus_while! {
        while (st.rng <= EC_CODE_BOT)
        spec [
            invariant
                spec_dec_pre_norm_inv(*st, buf@.len()),
                st.storage == old(st).storage,
                st.end_offs == old(st).end_offs,
                st.end_window == old(st).end_window,
                st.nend_bits == old(st).nend_bits,
                st.error == old(st).error,
                steps + spec_norm_iters(st.rng) == init_iters,
                init_iters <= 3,
                init_nbits <= i32::MAX - 24,
                st.nbits_total as int == init_nbits + (steps as int) * 8,
                st.rng as int == init_rng * (spec_pow2(8 * steps) as int),
            decreases spec_norm_iters(st.rng),
        ]
        {
            let prev_rem = st.rem as u32;
            let next_byte = ec_read_byte(st, buf);
            let next_byte_u32 = next_byte as u32;
            proof! {
                lemma_dec_norm_step(st.val, st.rng, prev_rem, next_byte_u32);
            }
            st.nbits_total += EC_SYM_BITS as i32;
            st.rng <<= EC_SYM_BITS;
            st.rem = next_byte as i32;
            let sym = ((prev_rem << EC_SYM_BITS) | next_byte_u32) >> (EC_SYM_BITS - EC_CODE_EXTRA);
            let sub = EC_SYM_MAX & !sym;
            st.val = ((st.val << EC_SYM_BITS) + sub) & (EC_CODE_TOP - 1);
            proof! {
                lemma_pow2_8();
                lemma_pow2_add(8, 8 * steps);
                assert(8 * (steps + 1) == 8 + 8 * steps);
                assert(
                    (init_rng * (spec_pow2(8 * steps) as int)) * 256
                        == init_rng * (256 * (spec_pow2(8 * steps) as int))
                ) by (nonlinear_arith);
                steps = steps + 1;
            }
        }
    }
}

/// Initializes a decoder state from `buf` (executes exactly 3 normalization steps, lifting `rng` to `2^31`).
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        buf@.len() <= u32::MAX as usize,
    ensures
        spec_dec_inv(res, buf@.len()),
        res.storage == buf@.len() as u32,
        res.rng == EC_CODE_TOP,
        res.nbits_total == 33,
        res.error == 0,
))]
pub fn ec_dec_init(buf: &[u8]) -> EcState {
    let storage = buf.len() as u32;
    let init_nbits: i32 = (EC_CODE_BITS as i32) + 1 - 24;
    let init_rng = 1u32 << EC_CODE_EXTRA;
    let mut st = EcState {
        storage,
        end_offs: 0,
        end_window: 0,
        nend_bits: 0,
        nbits_total: init_nbits,
        offs: 0,
        rng: init_rng,
        val: 0,
        ext: 0,
        rem: 0,
        error: 0,
    };
    let b0 = ec_read_byte(&mut st, buf);
    st.rem = b0 as i32;
    let top7 = (b0 as u32) >> (EC_SYM_BITS - EC_CODE_EXTRA);
    proof! {
        assert(top7 <= 127u32 && init_rng == 128u32 && init_nbits == 9) by (bit_vector)
            requires top7 == ((b0 as u32) >> 1u32) && init_rng == (1u32 << 7u32) && init_nbits == 9;
    }
    st.val = st.rng - 1 - top7;
    ec_dec_normalize(&mut st, buf);
    proof! {
        assert(spec_norm_iters(128u32) == 3);
        lemma_pow2_8();
        reveal_with_fuel(spec_pow2, 25);
    }
    st
}

/// Computes the cumulative frequency in `[0, ft)` corresponding to the current decoder register.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        EC_CODE_BOT < old(st).rng <= EC_CODE_TOP,
        old(st).val < old(st).rng,
        1 <= ft <= EC_CODE_BOT,
    ensures
        final(st).rng == old(st).rng,
        final(st).val == old(st).val,
        final(st).storage == old(st).storage,
        final(st).offs == old(st).offs,
        final(st).end_offs == old(st).end_offs,
        final(st).end_window == old(st).end_window,
        final(st).nend_bits == old(st).nend_bits,
        final(st).nbits_total == old(st).nbits_total,
        final(st).rem == old(st).rem,
        final(st).error == old(st).error,
        final(st).ext == old(st).rng / ft,
        final(st).ext >= 1,
        res < ft,
        ({
            let q = old(st).val / (old(st).rng / ft);
            res as int == (ft as int) - (if (q as int) + 1 < (ft as int) { (q as int) + 1 } else { ft as int })
        }),
))]
pub fn ec_decode(st: &mut EcState, ft: u32) -> u32 {
    if ft == 0 {
        return 0;
    }
    let ext = st.rng / ft;
    proof! {
        assert(ext >= 1 && (ext as int) * (ft as int) <= (st.rng as int)) by (nonlinear_arith)
            requires
                EC_CODE_BOT < st.rng <= EC_CODE_TOP,
                1 <= ft <= EC_CODE_BOT,
                ext == st.rng / ft;
    }
    st.ext = ext;
    if ext == 0 {
        return 0;
    }
    let s = st.val / ext;
    proof! {
        assert(s < st.rng) by (nonlinear_arith)
            requires ext >= 1, st.val < st.rng, s == st.val / ext;
    }
    let clamped = if s + 1 < ft { s + 1 } else { ft };
    ft - clamped
}

/// Computes the cumulative frequency in `[0, 2^bits)` using shift division.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        EC_CODE_BOT < old(st).rng <= EC_CODE_TOP,
        old(st).val < old(st).rng,
        1 <= bits <= 15,
    ensures
        final(st).rng == old(st).rng,
        final(st).val == old(st).val,
        final(st).storage == old(st).storage,
        final(st).offs == old(st).offs,
        final(st).end_offs == old(st).end_offs,
        final(st).end_window == old(st).end_window,
        final(st).nend_bits == old(st).nend_bits,
        final(st).nbits_total == old(st).nbits_total,
        final(st).rem == old(st).rem,
        final(st).error == old(st).error,
        final(st).ext == (old(st).rng >> bits),
        final(st).ext >= 1,
        res < (1u32 << bits),
))]
pub fn ec_decode_bin(st: &mut EcState, bits: u32) -> u32 {
    let cur_rng = st.rng;
    let ext = cur_rng >> bits;
    let ft = 1u32 << bits;
    proof! {
        assert(ext >= 1u32 && ft >= 2u32 && ft <= 32768u32 && (ext as u64) * (ft as u64) <= (cur_rng as u64))
            by (bit_vector)
            requires
                0x0080_0000u32 < cur_rng <= 0x8000_0000u32,
                1u32 <= bits <= 15u32,
                ext == (cur_rng >> bits),
                ft == (1u32 << bits);
    }
    st.ext = ext;
    if ext == 0 {
        return 0;
    }
    let s = st.val / ext;
    proof! {
        assert(s < cur_rng) by (nonlinear_arith)
            requires ext >= 1, st.val < cur_rng, s == st.val / ext;
    }
    let clamped = if s + 1 < ft { s + 1 } else { ft };
    ft - clamped
}

/// Updates the decoder interval after identifying symbol range `[fl, fh)` out of `ft`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        spec_dec_inv(*old(st), buf@.len()),
        old(st).nbits_total <= i32::MAX - 24,
        1 <= ft <= EC_CODE_BOT,
        fl < fh <= ft,
        old(st).ext == old(st).rng / ft,
        (old(st).ext as int) * ((ft - fh) as int) <= (old(st).val as int),
        fl > 0 ==> (old(st).val as int) < (old(st).ext as int) * ((ft - fl) as int),
    ensures
        spec_dec_inv(*final(st), buf@.len()),
        final(st).storage == old(st).storage,
        final(st).end_offs == old(st).end_offs,
        final(st).nbits_total <= old(st).nbits_total + 24,
))]
pub fn ec_dec_update(st: &mut EcState, buf: &[u8], fl: u32, fh: u32, ft: u32) {
    let r = st.ext;
    let hi_rem = ft - fh;
    proof! {
        assert(r >= 1 && (r as int) * (ft as int) <= (st.rng as int)
            && (r as int) * (hi_rem as int) <= (st.rng as int)) by (nonlinear_arith)
            requires
                EC_CODE_BOT < st.rng <= EC_CODE_TOP,
                1 <= ft <= EC_CODE_BOT,
                fl < fh <= ft,
                hi_rem == ft - fh,
                r == st.rng / ft;
    }
    let prev_val = st.val;
    let s = r * hi_rem;
    st.val = prev_val - s;
    if fl > 0 {
        let diff = fh - fl;
        proof! {
            assert(1 <= (r as int) * (diff as int) <= (st.rng as int)
                && (st.val as int) < (r as int) * (diff as int)) by (nonlinear_arith)
                requires
                    r >= 1,
                    (r as int) * (ft as int) <= (st.rng as int),
                    0 < fl < fh <= ft,
                    diff == fh - fl,
                    s == r * (ft - fh),
                    (prev_val as int) < (r as int) * ((ft - fl) as int),
                    st.val == prev_val - s;
        }
        let span = r * diff;
        st.rng = span;
    } else {
        st.rng = st.rng - s;
    }
    ec_dec_normalize(st, buf);
}

/// Decodes a single bit with probability `1 / 2^logp` of being 1.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        spec_dec_inv(*old(st), buf@.len()),
        old(st).nbits_total <= i32::MAX - 24,
        1 <= logp <= 15,
    ensures
        res == 0 || res == 1,
        spec_dec_inv(*final(st), buf@.len()),
        final(st).storage == old(st).storage,
        final(st).end_offs == old(st).end_offs,
))]
pub fn ec_dec_bit_logp(st: &mut EcState, buf: &[u8], logp: u32) -> i32 {
    let r = st.rng;
    let d = st.val;
    let s = r >> logp;
    proof! {
        assert(1u32 <= s < r) by (bit_vector)
            requires
                0x0080_0000u32 < r <= 0x8000_0000u32,
                1u32 <= logp <= 15u32,
                s == (r >> logp);
    }
    let ret: i32 = if d < s { 1 } else { 0 };
    if ret == 0 {
        st.val = d - s;
    }
    st.rng = if ret != 0 { s } else { r - s };
    ec_dec_normalize(st, buf);
    ret
}

/// Decodes a symbol using an 8-bit inverse CDF table terminating in `0`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        spec_dec_inv(*old(st), buf@.len()),
        old(st).nbits_total <= i32::MAX - 24,
        1 <= ftb <= 8,
        icdf@.len() > 0,
        icdf@.len() <= i32::MAX as usize,
        icdf@[(icdf@.len() - 1) as int] == 0u8,
        forall|i: int| 0 <= i < icdf@.len() ==> (icdf@[i] as u32) <= (1u32 << ftb),
    ensures
        0 <= res && (res as usize) < icdf@.len(),
        spec_dec_inv(*final(st), buf@.len()),
        final(st).storage == old(st).storage,
        final(st).end_offs == old(st).end_offs,
))]
pub fn ec_dec_icdf(st: &mut EcState, buf: &[u8], icdf: &[u8], ftb: u32) -> i32 {
    let cur_rng = st.rng;
    let mut s = cur_rng;
    let d = st.val;
    let r = cur_rng >> ftb;
    proof! {
        assert(r >= 1u32 && (r as u64) * ((1u32 << ftb) as u64) <= (cur_rng as u64)) by (bit_vector)
            requires
                0x0080_0000u32 < cur_rng <= 0x8000_0000u32,
                1u32 <= ftb <= 8u32,
                r == (cur_rng >> ftb);
    }
    let mut idx: usize = 0;
    verus_while! {
        while (idx < icdf.len())
        spec [
            invariant
                idx < icdf@.len(),
                icdf@.len() <= i32::MAX as usize,
                d < s <= st.rng,
                spec_dec_inv(*st, buf@.len()),
                st.storage == old(st).storage,
                st.end_offs == old(st).end_offs,
                st.nbits_total == old(st).nbits_total,
                st.nbits_total <= i32::MAX - 24,
                (r as int) * ((1u32 << ftb) as int) <= (st.rng as int),
                r >= 1,
                icdf@[(icdf@.len() - 1) as int] == 0u8,
                forall|i: int| 0 <= i < icdf@.len() ==> (icdf@[i] as u32) <= (1u32 << ftb),
            decreases icdf@.len() - idx,
        ]
        {
            let t = s;
            let entry = icdf[idx] as u32;
            proof! {
                assert((r as int) * (entry as int) <= (st.rng as int)) by (nonlinear_arith)
                    requires
                        r >= 1,
                        (r as int) * ((1u32 << ftb) as int) <= (st.rng as int),
                        entry <= (1u32 << ftb);
            }
            s = r * entry;
            if d >= s {
                st.val = d - s;
                st.rng = t - s;
                ec_dec_normalize(st, buf);
                return idx as i32;
            }
            proof! {
                if idx == icdf@.len() - 1 {
                    assert(entry == 0u32);
                    assert(s == 0u32) by (nonlinear_arith)
                        requires entry == 0u32, s == r * entry;
                    assert(d >= s);
                }
            }
            idx += 1;
        }
    }
    0
}

/// Decodes a symbol using a 16-bit inverse CDF table terminating in `0`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        spec_dec_inv(*old(st), buf@.len()),
        old(st).nbits_total <= i32::MAX - 24,
        1 <= ftb <= 15,
        icdf@.len() > 0,
        icdf@.len() <= i32::MAX as usize,
        icdf@[(icdf@.len() - 1) as int] == 0u16,
        forall|i: int| 0 <= i < icdf@.len() ==> (icdf@[i] as u32) <= (1u32 << ftb),
    ensures
        0 <= res && (res as usize) < icdf@.len(),
        spec_dec_inv(*final(st), buf@.len()),
        final(st).storage == old(st).storage,
        final(st).end_offs == old(st).end_offs,
))]
pub fn ec_dec_icdf16(st: &mut EcState, buf: &[u8], icdf: &[u16], ftb: u32) -> i32 {
    let cur_rng = st.rng;
    let mut s = cur_rng;
    let d = st.val;
    let r = cur_rng >> ftb;
    proof! {
        assert(r >= 1u32 && (r as u64) * ((1u32 << ftb) as u64) <= (cur_rng as u64)) by (bit_vector)
            requires
                0x0080_0000u32 < cur_rng <= 0x8000_0000u32,
                1u32 <= ftb <= 15u32,
                r == (cur_rng >> ftb);
    }
    let mut idx: usize = 0;
    verus_while! {
        while (idx < icdf.len())
        spec [
            invariant
                idx < icdf@.len(),
                icdf@.len() <= i32::MAX as usize,
                d < s <= st.rng,
                spec_dec_inv(*st, buf@.len()),
                st.storage == old(st).storage,
                st.end_offs == old(st).end_offs,
                st.nbits_total == old(st).nbits_total,
                st.nbits_total <= i32::MAX - 24,
                (r as int) * ((1u32 << ftb) as int) <= (st.rng as int),
                r >= 1,
                icdf@[(icdf@.len() - 1) as int] == 0u16,
                forall|i: int| 0 <= i < icdf@.len() ==> (icdf@[i] as u32) <= (1u32 << ftb),
            decreases icdf@.len() - idx,
        ]
        {
            let t = s;
            let entry = icdf[idx] as u32;
            proof! {
                assert((r as int) * (entry as int) <= (st.rng as int)) by (nonlinear_arith)
                    requires
                        r >= 1,
                        (r as int) * ((1u32 << ftb) as int) <= (st.rng as int),
                        entry <= (1u32 << ftb);
            }
            s = r * entry;
            if d >= s {
                st.val = d - s;
                st.rng = t - s;
                ec_dec_normalize(st, buf);
                return idx as i32;
            }
            proof! {
                if idx == icdf@.len() - 1 {
                    assert(icdf@[idx as int] == 0u16);
                    assert(entry == 0u32);
                    assert(s == 0u32) by (nonlinear_arith)
                        requires entry == 0u32, s == r * entry;
                    assert(d >= s);
                }
            }
            idx += 1;
        }
    }
    0
}

/// Reads `bits` (`0..=25`) raw bits from the tail of the stream.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        spec_dec_inv(*old(st), buf@.len()),
        old(st).nbits_total <= i32::MAX - 25,
        bits <= 25,
    ensures
        res < (1u32 << bits),
        spec_dec_inv(*final(st), buf@.len()),
        final(st).storage == old(st).storage,
        final(st).offs == old(st).offs,
        final(st).rng == old(st).rng,
        final(st).val == old(st).val,
        final(st).rem == old(st).rem,
        final(st).nbits_total == old(st).nbits_total + (bits as i32),
))]
pub fn ec_dec_bits(st: &mut EcState, buf: &[u8], bits: u32) -> u32 {
    let mut window = st.end_window;
    let mut available = st.nend_bits;
    if (available as u32) < bits {
        verus_while! {
            while (available <= (EC_WINDOW_SIZE as i32) - (EC_SYM_BITS as i32))
            spec [
                invariant
                    spec_dec_inv(*st, buf@.len()),
                    st.storage == old(st).storage,
                    st.offs == old(st).offs,
                    st.rng == old(st).rng,
                    st.val == old(st).val,
                    st.rem == old(st).rem,
                    st.nbits_total == old(st).nbits_total,
                    0 <= available <= 32,
                decreases 32 - available,
            ]
            {
                let byte = ec_read_byte_from_end(st, buf);
                window |= (byte as u32) << (available as u32);
                available += EC_SYM_BITS as i32;
            }
        }
    }
    proof! {
        assert((1u32 << bits) >= 1u32) by (bit_vector)
            requires bits <= 25u32;
    }
    let mask = (1u32 << bits) - 1;
    let ret = window & mask;
    proof! {
        assert(ret < (1u32 << bits)) by (bit_vector)
            requires
                bits <= 25u32,
                mask == ((1u32 << bits) - 1u32),
                ret == (window & mask);
    }
    window >>= bits;
    available -= bits as i32;
    st.end_window = window;
    st.nend_bits = available;
    st.nbits_total += bits as i32;
    ret
}

/// Decodes an unsigned integer in `[0, ft)` (`ft >= 2`), setting `error = 1` and clamping on overflow.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        spec_dec_inv(*old(st), buf@.len()),
        old(st).nbits_total <= i32::MAX - 49,
        ft > 1,
    ensures
        res < ft,
        spec_dec_inv(*final(st), buf@.len()),
        final(st).storage == old(st).storage,
))]
pub fn ec_dec_uint(st: &mut EcState, buf: &[u8], ft: u32) -> u32 {
    if ft <= 1 {
        return 0;
    }
    let ft_m1 = ft - 1;
    let ftb_i32 = ec_ilog(ft_m1);
    if (ftb_i32 as u32) > EC_UINT_BITS {
        let ftb_rem = (ftb_i32 as u32) - EC_UINT_BITS;
        proof! {
            assert(1u32 <= ftb_rem <= 24u32);
            assert((ft_m1 >> ftb_rem) < 256u32) by (bit_vector)
                requires
                    9i32 <= ftb_i32 <= 32i32,
                    ftb_rem == (ftb_i32 as u32) - 8u32,
                    ftb_i32 < 32i32 ==> ft_m1 < (1u32 << (ftb_i32 as u32));
        }
        let ft_small = (ft_m1 >> ftb_rem) + 1;
        let s = ec_decode(st, ft_small);
        proof! {
            let r = st.ext;
            let q = st.val / r;
            assert(r >= 1 && (r as int) * (ft_small as int) <= (st.rng as int)) by (nonlinear_arith)
                requires
                    EC_CODE_BOT < st.rng <= EC_CODE_TOP,
                    1 <= ft_small <= 256,
                    r == st.rng / ft_small;
            assert((q as int) * (r as int) <= (st.val as int) && (st.val as int) < ((q as int) + 1) * (r as int))
                by (nonlinear_arith)
                requires r >= 1, q == st.val / r;
            assert((r as int) * ((ft_small - (s + 1)) as int) <= (st.val as int)) by (nonlinear_arith)
                requires
                    r >= 1,
                    s as int == (ft_small as int) - (if (q as int) + 1 < (ft_small as int) { (q as int) + 1 } else { ft_small as int }),
                    q == st.val / r,
                    (q as int) * (r as int) <= (st.val as int);
            if s > 0 {
                assert(q + 1 < ft_small);
                assert((st.val as int) < (r as int) * ((ft_small - s) as int)) by (nonlinear_arith)
                    requires
                        r >= 1,
                        q == st.val / r,
                        (st.val as int) < ((q as int) + 1) * (r as int),
                        ft_small - s == q + 1;
            }
        }
        ec_dec_update(st, buf, s, s + 1, ft_small);
        let lo = ec_dec_bits(st, buf, ftb_rem);
        let t = (s << ftb_rem) | lo;
        if t <= ft_m1 {
            t
        } else {
            st.error = 1;
            ft_m1
        }
    } else {
        proof! {
            assert(ft <= 256u32) by (bit_vector)
                requires
                    ft > 1u32,
                    ft_m1 == ft - 1u32,
                    1i32 <= ftb_i32 <= 8i32,
                    ft_m1 < (1u32 << (ftb_i32 as u32));
        }
        let s = ec_decode(st, ft);
        proof! {
            let r = st.ext;
            let q = st.val / r;
            assert(r >= 1 && (r as int) * (ft as int) <= (st.rng as int)) by (nonlinear_arith)
                requires
                    EC_CODE_BOT < st.rng <= EC_CODE_TOP,
                    1 <= ft <= 256,
                    r == st.rng / ft;
            assert((q as int) * (r as int) <= (st.val as int) && (st.val as int) < ((q as int) + 1) * (r as int))
                by (nonlinear_arith)
                requires r >= 1, q == st.val / r;
            assert((r as int) * ((ft - (s + 1)) as int) <= (st.val as int)) by (nonlinear_arith)
                requires
                    r >= 1,
                    s as int == (ft as int) - (if (q as int) + 1 < (ft as int) { (q as int) + 1 } else { ft as int }),
                    q == st.val / r,
                    (q as int) * (r as int) <= (st.val as int);
            if s > 0 {
                assert(q + 1 < ft);
                assert((st.val as int) < (r as int) * ((ft - s) as int)) by (nonlinear_arith)
                    requires
                        r >= 1,
                        q == st.val / r,
                        (st.val as int) < ((q as int) + 1) * (r as int),
                        ft - s == q + 1;
            }
        }
        ec_dec_update(st, buf, s, s + 1, ft);
        s
    }
}

/// Computes the initial Laplace frequency for magnitude 1 (`fs1`).
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        fs0 <= 32_736,
    ensures
        res as nat == spec_laplace_get_freq1(fs0 as nat, decay as nat),
        res <= 16_368,
))]
pub fn laplace_get_freq1(fs0: u32, decay: u32) -> u32 {
    let ft = LAPLACE_TOTAL_FREQ - LAPLACE_MINP * (2 * LAPLACE_NMIN) - fs0;
    if decay >= 16_384 {
        0
    } else {
        let factor = 16_384u32 - decay;
        proof! {
            assert((ft as int) * (factor as int) <= 32_736 * 16_384) by (nonlinear_arith)
                requires ft <= 32_736, factor <= 16_384;
        }
        let prod = (ft as u64) * (factor as u64);
        proof! {
            assert((prod >> 15u64) == prod / 32768u64 && (prod >> 15u64) <= 16_368u64) by (bit_vector)
                requires
                    ft <= 32_736u32,
                    factor <= 16_384u32,
                    prod == mul(ft as u64, factor as u64);
        }
        let res = (prod >> 15) as u32;
        res
    }
}

/// Computes `(clamped_value, fl, high)` for Laplace encoding in `[0, 32768]`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        val > i32::MIN,
        1 <= fs0 <= 32_736,
        decay <= 16_384,
        (fs0 as nat) + spec_laplace_tail_sum(spec_laplace_get_freq1(fs0 as nat, decay as nat), decay as nat) <= 32_766,
    ensures
        res.1 < res.2 <= LAPLACE_TOTAL_FREQ,
        val == 0 ==> (res.0 == 0 && res.1 == 0 && res.2 == fs0),
))]
pub fn laplace_encode_interval(val: i32, fs0: u32, decay: u32) -> (i32, u32, u32) {
    let mut fl: u32 = 0;
    let mut fs: u32 = fs0;
    let mut out_val = val;

    if val != 0 {
        let sign: i32 = if val < 0 { -1 } else { 0 };
        let abs_val: i32 = if val < 0 { -val } else { val };
        let mut i: i32 = 1;
        fl = fs;
        fs = laplace_get_freq1(fs, decay);

        verus_while! {
            while (fs > 0 && i < abs_val)
            spec [
                invariant
                    decay <= 16_384,
                    1 <= i <= abs_val,
                    (fl as nat) + spec_laplace_tail_sum(fs as nat, decay as nat) <= 32_766,
                    fs <= 16_368,
                    (decay >= 16_384) ==> fs == 0,
                decreases fs,
            ]
            {
                proof! {
                    lemma_laplace_decay_decreases(fs, decay);
                }
                let fs2 = fs * 2;
                fl = fl + fs2 + 2 * LAPLACE_MINP;
                fs = (((fs2 as u64) * (decay as u64)) >> 15) as u32;
                i += 1;
            }
        }

        if fs == 0 {
            let diff = LAPLACE_TOTAL_FREQ - fl + LAPLACE_MINP - 1;
            let diff_i = (diff as i32) - sign;
            let ndi_max = diff_i >> 1;
            proof! {
                assert(2 <= diff <= 32_768 && ndi_max >= 1 && ndi_max <= 16_385
                    && 2 * (ndi_max - 1) + 1 + sign < diff as i32) by (bit_vector)
                    requires
                        2u32 <= diff <= 32_768u32,
                        (sign == 0i32 || sign == -1i32),
                        diff_i == sub(diff as i32, sign),
                        ndi_max == (diff_i >> 1i32);
            }
            let delta = abs_val - i;
            let di = if delta < ndi_max - 1 { delta } else { ndi_max - 1 };
            let offset = (2 * di + 1 + sign) as u32;
            proof! {
                assert(0 <= di <= ndi_max - 1);
                assert(fl + offset < LAPLACE_TOTAL_FREQ);
            }
            fl += offset * LAPLACE_MINP;
            let rem = LAPLACE_TOTAL_FREQ - fl;
            fs = if LAPLACE_MINP < rem { LAPLACE_MINP } else { rem };
            let mag = i + di;
            out_val = if sign < 0 { -mag } else { mag };
        } else {
            proof! {
                lemma_laplace_decay_decreases(fs, decay);
                assert(spec_laplace_tail_sum(fs as nat, decay as nat) >= 2 * (fs as nat) + 2);
            }
            fs += LAPLACE_MINP;
            proof! {
                assert((fl as nat) + 2 * (fs as nat) <= 32_766);
            }
            if sign == 0 {
                fl += fs;
            }
        }
    }

    let sum = fl + fs;
    let high = if sum < LAPLACE_TOTAL_FREQ { sum } else { LAPLACE_TOTAL_FREQ };
    (out_val, fl, high)
}

/// Computes `(decoded_value, fl, high)` for Laplace decoding from `fm` in `[0, 32768)`.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        fm < LAPLACE_TOTAL_FREQ,
        1 <= fs0 <= 32_736,
        decay <= 16_384,
    ensures
        res.1 <= fm < res.2 <= LAPLACE_TOTAL_FREQ,
        fm < fs0 ==> (res.0 == 0 && res.1 == 0 && res.2 == fs0),
))]
pub fn laplace_decode_interval(fm: u32, fs0: u32, decay: u32) -> (i32, u32, u32) {
    let mut val: i32 = 0;
    let mut fl: u32 = 0;
    let mut fs: u32 = fs0;

    if fm >= fs {
        val += 1;
        fl = fs;
        fs = laplace_get_freq1(fs, decay) + LAPLACE_MINP;

        verus_while! {
            while (fs > LAPLACE_MINP && fm >= fl + 2 * fs)
            spec [
                invariant
                    fm < LAPLACE_TOTAL_FREQ,
                    decay <= 16_384,
                    fl <= fm,
                    1 <= fs <= 16_369,
                    1 <= val,
                    2 * val <= (fl as int) + 1,
                    (decay >= 16_384) ==> fs == LAPLACE_MINP,
                decreases fs,
            ]
            {
                proof! {
                    let fs_base = (fs - LAPLACE_MINP) as u32;
                    lemma_laplace_decay_decreases(fs_base, decay);
                }
                let fs2 = fs * 2;
                fl += fs2;
                fs = ((((fs2 - 2 * LAPLACE_MINP) as u64) * (decay as u64)) >> 15) as u32 + LAPLACE_MINP;
                val += 1;
            }
        }

        if fs <= LAPLACE_MINP {
            let rem_fm = fm - fl;
            proof! {
                assert((rem_fm >> 1u32) <= 16_384u32) by (bit_vector)
                    requires rem_fm < 32_768u32;
            }
            let di = (rem_fm >> 1) as i32;
            proof! {
                assert(0 <= di <= 16_384 && fl + 2 * (di as u32) <= fm && fm < fl + 2 * (di as u32) + 2)
                    by (bit_vector)
                    requires
                        fl <= fm < 32_768u32,
                        rem_fm == sub(fm, fl),
                        di == ((rem_fm >> 1u32) as i32);
            }
            val += di;
            fl += 2 * (di as u32) * LAPLACE_MINP;
        }

        if fm < fl + fs {
            val = -val;
        } else {
            fl += fs;
        }
    }

    let sum = fl + fs;
    let high = if sum < LAPLACE_TOTAL_FREQ { sum } else { LAPLACE_TOTAL_FREQ };
    (val, fl, high)
}

/// Builds the 3-entry 16-bit ICDF for `ec_laplace_{encode,decode}_p0` sign coding.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        1 <= p0 <= 32_766,
    ensures
        res@[2] == 0u16,
        res@[0] < 32_768u16,
        res@[1] < res@[0],
        res@[2] < res@[1],
))]
pub fn laplace_p0_sign_icdf(p0: u16) -> [u16; 3] {
    let s0 = 32_768u16 - p0;
    let s1 = s0 / 2;
    [s0, s1, 0]
}

/// Builds the 8-entry 16-bit ICDF for `ec_laplace_{encode,decode}_p0` magnitude coding.
#[cfg_attr(verus_keep_ghost, verus_spec(
    res =>
    requires
        decay < 32_768u16,
    ensures
        res@[7] == 0u16,
        forall|i: int| 0 <= i < 8 ==> #[trigger] res@[i] < 32_768u16,
        forall|i: int| 0 <= i < 7 ==> #[trigger] res@[i] > res@[i + 1],
))]
pub fn laplace_p0_mag_icdf(decay: u16) -> [u16; 8] {
    let mut icdf = [0u16; 8];
    let d32 = decay as u32;
    let head_val = if 7u32 > d32 { 7u32 } else { d32 };
    icdf[0] = head_val as u16;
    let mut i: usize = 1;
    verus_while! {
        while (i < 7)
        spec [
            invariant
                1 <= i <= 7,
                d32 == decay as u32,
                d32 < 32_768u32,
                icdf@[0] < 32_768u16,
                icdf@[(i - 1) as int] >= (8 - i) as u16,
                icdf@[(i - 1) as int] < 32_768u16,
                forall|k: int| 0 <= k < i ==> #[trigger] icdf@[k] < 32_768u16,
                forall|k: int| 0 <= k < (i - 1) ==> #[trigger] icdf@[k] > icdf@[k + 1],
            decreases 7 - i,
        ]
        {
            let prev = icdf[i - 1] as u32;
            let baseline = (7 - i) as u32;
            proof! {
                assert((prev as int) * (d32 as int) < 32_768 * 32_768) by (nonlinear_arith)
                    requires prev < 32_768, d32 < 32_768;
            }
            let prod = prev * d32;
            let decayed = prod >> 15;
            proof! {
                assert(decayed < prev) by (bit_vector)
                    requires
                        1u32 <= prev < 32_768u32,
                        d32 < 32_768u32,
                        prod == mul(prev, d32),
                        decayed == (prod >> 15u32);
            }
            let next = if baseline > decayed { baseline } else { decayed };
            icdf[i] = next as u16;
            i += 1;
        }
    }
    icdf[7] = 0;
    icdf
}
