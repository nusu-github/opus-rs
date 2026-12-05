//! Comprehensive unit, property, and adversarial tests for Sub-Milestone M2b:
//! - F08: RFC 6716 §4.1 Range Coder (`ec_enc`/`ec_dec`, `ec_ilog`, `ec_tell`,
//!        `ec_tell_frac`, `enc_done`, carry-out, buffer non-collision) & Laplace
//!        (including live CELT `quant_bands` & DRED `p0` paths).
//! - F09: CELT CWRS/PVQ bijection & `fits_in32` exact boundaries, `log2_frac`,
//!        `clt_compute_allocation` / `interp_bits2pulses` band & budget bounds,
//!        and `bitexact_cos` / `bitexact_log2tan` domain invariants.
//! - F10: SILK fixed-point invariants (`LPC_inv_pred_gain` RFC 8251 §6,
//!        `NLSF_stabilize` RFC 8251 §7, shell coder, resampler family) and
//!        PR #1 `find_pred_coefs{,_flp}.rs` `lbrr_flag` regression test.
//!
//! Compiled as a `#![no_std]` + `alloc` test module via `rust/src/verified/mod.rs`.

use alloc::vec;
use alloc::vec::Vec;

use crate::celt::{
    EC_CODE_BOT, EC_CODE_TOP, EcDec, EcEnc, bitexact_cos, bitexact_log2tan,
    clt_compute_allocation, decode_pulses, ec_ilog, ec_laplace_decode, ec_laplace_decode_p0,
    ec_laplace_encode, ec_laplace_encode_p0, ec_tell, ec_tell_frac, encode_pulses, fits_in32,
    get_pulses, log2_frac, opus_custom_mode_create,
};
use crate::opus_encoder::{OpusEncoderCtlRequest, opus_encode, opus_encoder_create, opus_encoder_ctl};
use crate::range::RangeEncoder;
use crate::silk::lpc_inv_pred_gain::{inverse32_varq, lpc_inverse_pred_gain};
use crate::silk::nlsf_stabilize::nlsf_stabilize;
use crate::silk::resampler::{Resampler, silk_resampler};
use crate::silk::resampler_down2::resampler_down2;
use crate::silk::resampler_down2_3::resampler_down2_3;
use crate::silk::resampler_private_up2_hq::resampler_private_up2_hq;
use crate::silk::shell_coder::{silk_shell_decoder, silk_shell_encoder};
use crate::silk::tables_nlsf_cb_nb_mb::SILK_NLSF_CB_NB_MB;
use crate::silk::tables_nlsf_cb_wb::SILK_NLSF_CB_WB;
use crate::silk::tables_pulses_per_block::{
    SILK_SHELL_CODE_TABLE0, SILK_SHELL_CODE_TABLE1, SILK_SHELL_CODE_TABLE2, SILK_SHELL_CODE_TABLE3,
};
use crate::verified::cwrs as v_cwrs;
use crate::verified::range_coder as v_rc;
use crate::verified::rate as v_rate;
use crate::verified::silk as v_silk;

struct XorShift64(u64);

impl XorShift64 {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn next_u32(&mut self) -> u32 {
        (self.next_u64() & 0xFFFF_FFFF) as u32
    }
}

// ============================================================================
// F08: Range Coder & Laplace
// ============================================================================

#[test]
fn f08_ec_ilog_and_tell_frac_invariants() {
    assert_eq!(ec_ilog(0), 0);
    assert_eq!(ec_ilog(1), 1);
    assert_eq!(ec_ilog(u32::MAX), 32);

    for k in 1..=31u32 {
        let p = 1u32 << k;
        assert_eq!(ec_ilog(p - 1), k as i32);
        assert_eq!(ec_ilog(p), (k + 1) as i32);
        if p < u32::MAX {
            assert_eq!(ec_ilog(p + 1), (k + 1) as i32);
        }
    }

    // Check ec_tell / ec_tell_frac exact relation across normalized rng values
    let mut buf = [0u8; 64];
    let mut enc = EcEnc::new(&mut buf);
    let mut prev_frac = ec_tell_frac(enc.ctx());
    for i in 0..40u32 {
        enc.enc_bit_logp((i & 1) as i32, 1 + (i % 6));
        assert!(enc.ctx().rng > EC_CODE_BOT && enc.ctx().rng <= EC_CODE_TOP);
        assert!(u64::from(enc.ctx().val) + u64::from(enc.ctx().rng) <= u64::from(u32::MAX));
        assert!(enc.ctx().offs + enc.ctx().end_offs <= enc.ctx().storage);

        let tell = ec_tell(enc.ctx());
        let frac = ec_tell_frac(enc.ctx());
        assert!(tell >= 0);
        let tell_u = tell as u32;
        assert!(frac >= tell_u * 8 - 7 && frac <= tell_u * 8);
        assert!(frac >= prev_frac);
        prev_frac = frac;
    }
}

#[test]
fn f08_range_coder_mixed_ops_bijection_and_final_range() {
    let mut rng = XorShift64(0xCAFE_BABE_1234_5678);
    let icdf8: [u8; 5] = [200, 140, 80, 20, 0];
    let icdf16: [u16; 4] = [24_000, 12_000, 3_000, 0];

    enum Op {
        General(u32, u32, u32),
        Bin(u32, u32, u32),
        BitLogp(i32, u32),
        Icdf8(usize),
        Icdf16(usize),
        RawBits(u32, u32),
        Uint(u32, u32),
        Laplace(i32, u32, u32),
    }

    let mut ops = Vec::new();
    for _ in 0..120 {
        match rng.next_u32() % 8 {
            0 => {
                let ft = 2 + (rng.next_u32() % 500);
                let fl = rng.next_u32() % ft;
                let fh = fl + 1 + (rng.next_u32() % (ft - fl));
                ops.push(Op::General(fl, fh, ft));
            }
            1 => {
                let bits = 1 + (rng.next_u32() % 14);
                let ft = 1u32 << bits;
                let fl = rng.next_u32() % ft;
                let fh = fl + 1 + (rng.next_u32() % (ft - fl));
                ops.push(Op::Bin(fl, fh, bits));
            }
            2 => {
                let bit = (rng.next_u32() & 1) as i32;
                let logp = 1 + (rng.next_u32() % 15);
                ops.push(Op::BitLogp(bit, logp));
            }
            3 => ops.push(Op::Icdf8((rng.next_u32() % 5) as usize)),
            4 => ops.push(Op::Icdf16((rng.next_u32() % 4) as usize)),
            5 => {
                let bits = 1 + (rng.next_u32() % 25);
                let mask = if bits == 32 { u32::MAX } else { (1u32 << bits) - 1 };
                ops.push(Op::RawBits(rng.next_u32() & mask, bits));
            }
            6 => {
                let ft = if (rng.next_u32() & 1) == 0 {
                    2 + (rng.next_u32() % 250)
                } else {
                    257 + (rng.next_u32() % 10_000_000)
                };
                ops.push(Op::Uint(rng.next_u32() % ft, ft));
            }
            _ => {
                let val = (rng.next_u32() % 41) as i32 - 20;
                let decay = 1_000 + (rng.next_u32() % 14_500);
                let fs = 2_000 + (rng.next_u32() % 10_000);
                ops.push(Op::Laplace(val, fs, decay));
            }
        }
    }

    let mut buf = vec![0u8; 4096];
    let mut enc = EcEnc::new(&mut buf);
    let mut clamped_laplace = Vec::new();
    for op in &ops {
        match *op {
            Op::General(fl, fh, ft) => enc.encode(fl, fh, ft),
            Op::Bin(fl, fh, bits) => enc.encode_bin(fl, fh, bits),
            Op::BitLogp(bit, logp) => enc.enc_bit_logp(bit, logp),
            Op::Icdf8(s) => enc.enc_icdf(s, &icdf8, 8),
            Op::Icdf16(s) => enc.enc_icdf16(s, &icdf16, 15),
            Op::RawBits(v, bits) => enc.enc_bits(v, bits),
            Op::Uint(fl, ft) => enc.enc_uint(fl, ft),
            Op::Laplace(val, fs, decay) => {
                let (clamped, fl, high) = v_rc::laplace_encode_interval(val, fs, decay);
                clamped_laplace.push(clamped);
                enc.encode_bin(fl, high, 15);
            }
        }
        assert!(enc.ctx().rng > EC_CODE_BOT && enc.ctx().rng <= EC_CODE_TOP);
        assert!(enc.ctx().offs + enc.ctx().end_offs <= enc.ctx().storage);
    }
    enc.enc_done();
    let enc_final_range = enc.ctx().rng;
    assert_eq!(enc.ctx().error, 0);

    let mut dec = EcDec::new(&mut buf);
    let mut lap_idx = 0usize;
    for op in &ops {
        match *op {
            Op::General(fl, fh, ft) => {
                let sym = dec.decode(ft);
                assert!(sym >= fl && sym < fh);
                dec.update(fl, fh, ft);
            }
            Op::Bin(fl, fh, bits) => {
                let sym = dec.decode_bin(bits);
                assert!(sym >= fl && sym < fh);
                dec.update(fl, fh, 1u32 << bits);
            }
            Op::BitLogp(bit, logp) => {
                assert_eq!(dec.dec_bit_logp(logp), bit);
            }
            Op::Icdf8(s) => {
                assert_eq!(dec.dec_icdf(&icdf8, 8), s as i32);
            }
            Op::Icdf16(s) => {
                assert_eq!(dec.dec_icdf16(&icdf16, 15), s as i32);
            }
            Op::RawBits(v, bits) => {
                assert_eq!(dec.dec_bits(bits), v);
            }
            Op::Uint(fl, ft) => {
                assert_eq!(dec.dec_uint(ft), fl);
            }
            Op::Laplace(_val, fs, decay) => {
                let fm = dec.decode_bin(15);
                let (decoded, fl, high) = v_rc::laplace_decode_interval(fm, fs, decay);
                dec.update(fl, high, 1 << 15);
                assert_eq!(decoded, clamped_laplace[lap_idx]);
                lap_idx += 1;
            }
        }
        assert!(dec.ctx().rng > EC_CODE_BOT && dec.ctx().rng <= EC_CODE_TOP);
        assert!(dec.ctx().val < dec.ctx().rng);
    }
    assert_eq!(dec.ctx().rng, enc_final_range);
}

#[test]
fn f08_adversarial_overfill_non_collision_and_laplace_extremes() {
    // Tiny buffer overfill must never panic and must maintain offs + end_offs <= storage
    for cap in [0usize, 1, 2, 3, 4, 8] {
        let mut buf = vec![0u8; cap];
        let mut enc = EcEnc::new(&mut buf);
        for i in 0..32u32 {
            enc.enc_uint(i % 17, 17);
            enc.enc_bits(i & 0xFF, 8);
            assert!(enc.ctx().offs + enc.ctx().end_offs <= enc.ctx().storage);
        }
        enc.enc_done();
        assert!(enc.ctx().offs + enc.ctx().end_offs <= enc.ctx().storage);
        assert_ne!(enc.ctx().error, 0);

        // Decoding truncated/overfilled buffer must remain panic-free with val < rng
        let mut dec = EcDec::new(&mut buf);
        for _ in 0..32 {
            let _ = dec.dec_uint(17);
            let _ = dec.dec_bits(8);
            assert!(dec.ctx().rng > EC_CODE_BOT && dec.ctx().rng <= EC_CODE_TOP);
            assert!(dec.ctx().val < dec.ctx().rng);
        }
    }

    // Laplace extremes (including clamping and p0 path)
    let mut re = RangeEncoder::with_capacity(1024);
    let cases = [
        (0, 1000u32, 0u32),
        (500, 1000, 0),
        (-500, 1000, 0),
        (100, 100, 16_383),
        (-100, 100, 16_383),
        (10, 32_000, 16_384),
        (-10, 32_000, 16_384),
    ];
    let mut encoded_vals = Vec::new();
    for &(v, fs, decay) in &cases {
        let mut val = v;
        ec_laplace_encode(&mut re, &mut val, fs, decay);
        encoded_vals.push(val);
    }
    for &v in &[-25, -7, -1, 0, 1, 7, 25] {
        ec_laplace_encode_p0(&mut re, v, 16_000, 14_000);
    }
    let mut bytes = re.finish();
    let mut dec = EcDec::new(&mut bytes);
    for (idx, &(_, fs, decay)) in cases.iter().enumerate() {
        assert_eq!(ec_laplace_decode(&mut dec, fs, decay), encoded_vals[idx]);
    }
    for &expected in &[-25, -7, -1, 0, 1, 7, 25] {
        assert_eq!(ec_laplace_decode_p0(&mut dec, 16_000, 14_000), expected);
    }
}

// ============================================================================
// F09: CELT CWRS/PVQ, Bit Allocation & bitexact_cos / bitexact_log2tan
// ============================================================================

#[test]
fn f09_fits_in32_exact_rfc_boundaries_and_cwrs_bijection() {
    let max_n: [(i32, i32); 12] = [
        (3, 1476),
        (4, 283),
        (5, 109),
        (6, 60),
        (7, 40),
        (8, 29),
        (9, 24),
        (10, 20),
        (11, 18),
        (12, 16),
        (13, 14),
        (14, 13),
    ];
    for &(k, lim) in &max_n {
        assert!(fits_in32(lim, k), "expected fits_in32({lim}, {k}) == true");
        assert!(
            !fits_in32(lim + 1, k),
            "expected fits_in32({}, {k}) == false",
            lim + 1
        );
    }

    let max_k: [(i32, i32); 12] = [
        (3, 32767),
        (4, 1172),
        (5, 238),
        (6, 95),
        (7, 53),
        (8, 36),
        (9, 27),
        (10, 22),
        (11, 18),
        (12, 16),
        (13, 15),
        (14, 13),
    ];
    for &(n, lim) in &max_k {
        assert!(fits_in32(n, lim), "expected fits_in32({n}, {lim}) == true");
        assert!(
            !fits_in32(n, lim + 1),
            "expected fits_in32({n}, {}) == false",
            lim + 1
        );
    }

    // Generic & PVQ fast-path CWRS bijection + L1 == K across dimensions
    for &(n, k) in &[(2usize, 1usize), (2, 15), (3, 7), (5, 8), (8, 6), (14, 5)] {
        let mut u = vec![0u32; k + 2];
        let v = v_cwrs::ncwrs_urow_verified(n, k, &mut u);
        assert!(v >= 2);
        let step = core::cmp::max(1, v / 64);
        let mut idx = 0u32;
        while idx < v {
            let mut u_dec = vec![0u32; k + 2];
            let v2 = v_cwrs::ncwrs_urow_verified(n, k, &mut u_dec);
            assert_eq!(v2, v);
            let mut y = vec![0i32; n];
            v_cwrs::cwrsi_verified(n, k, idx, &mut y, &mut u_dec);
            let l1: usize = y.iter().map(|&c| c.unsigned_abs() as usize).sum();
            assert_eq!(l1, k);
            let mut u_enc = vec![0u32; k + 2];
            let (enc_idx, enc_v) = v_cwrs::icwrs_verified(&y, n, k, &mut u_enc);
            assert_eq!(enc_v, v);
            assert_eq!(enc_idx, idx);

            // Also round-trip via live range-coder encode_pulses / decode_pulses
            let mut buf = [0u8; 32];
            let mut enc = EcEnc::new(&mut buf);
            encode_pulses(&y, n, k, &mut enc);
            enc.enc_done();
            let enc_rng = enc.ctx().rng;
            let mut dec = EcDec::new(&mut buf);
            let mut y_rt = vec![0i32; n];
            let energy = decode_pulses(&mut y_rt, n, k, &mut dec);
            assert_eq!(y_rt, y);
            assert_eq!(dec.ctx().rng, enc_rng);
            assert!(energy > 0.0);

            idx = idx.saturating_add(step);
            if idx == u32::MAX {
                break;
            }
        }
    }

    // log2_frac monotonicity & upper bound
    for frac in 0..=8i32 {
        let mut prev = -1i32;
        for &val in &[1u32, 2, 3, 7, 8, 255, 256, 65535, 65536, 1 << 24, u32::MAX] {
            let res = log2_frac(val, frac);
            assert!(res >= prev);
            assert!(res <= (32 << frac));
            prev = res;
        }
    }
}

#[test]
fn f09_bit_allocation_and_bitexact_trig_exhaustive() {
    // get_pulses strictly increasing 0..=40 -> 0..=128
    assert_eq!(get_pulses(0), 0);
    assert_eq!(get_pulses(40), 128);
    for i in 1..=40 {
        assert!(get_pulses(i) > get_pulses(i - 1));
    }

    // clt_compute_allocation invariants across budgets, trims, modes, mono/stereo
    let owned_mode = opus_custom_mode_create(48_000, 960).expect("standard 48k mode");
    let mode = owned_mode.mode();
    let nb_ebands = mode.num_ebands;
    for channels in [1i32, 2] {
        for lm in [0i32, 1, 2, 3] {
            for total in [-100i32, 0, 16, 64, 256, 1024, 8192] {
                let cap = vec![33_176i32; nb_ebands];
                let offsets = vec![0i32; nb_ebands];
                let mut pulses = vec![0i32; nb_ebands];
                let mut ebits = vec![0i32; nb_ebands];
                let mut fine_priority = vec![0i32; nb_ebands];
                let mut intensity = 0i32;
                let mut dual_stereo = 0i32;
                let mut balance = 0i32;
                let mut buf = [0u8; 64];
                let mut enc = EcEnc::new(&mut buf);

                let coded_bands = clt_compute_allocation(
                    &mode,
                    0,
                    nb_ebands,
                    &offsets,
                    &cap,
                    5,
                    &mut intensity,
                    &mut dual_stereo,
                    total,
                    &mut balance,
                    &mut pulses,
                    &mut ebits,
                    &mut fine_priority,
                    channels,
                    lm,
                    Some(&mut enc),
                    None,
                    0,
                    nb_ebands as i32,
                );
                assert!(coded_bands >= 1 && coded_bands <= nb_ebands as i32);
                assert!(balance >= 0);
                for j in 0..nb_ebands {
                    assert!(pulses[j] >= 0);
                    assert!((0..=8).contains(&ebits[j]));
                    assert!(fine_priority[j] == 0 || fine_priority[j] == 1);
                }
            }
        }
    }

    // Exhaustive bitexact_cos over ALL 65,536 i16 inputs
    for x in i16::MIN..=i16::MAX {
        let c = bitexact_cos(x);
        if x > i16::MIN {
            assert_eq!(bitexact_cos(-x), c);
        }
        let ax = (x as i32).abs();
        if ax <= 63 {
            assert_eq!(c, -32_768);
        } else if ax <= 16_383 {
            assert!((3..=32_767).contains(&c));
            if ax > 64 {
                assert!(c <= bitexact_cos((ax - 1) as i16));
            }
        }
    }
    assert_eq!(bitexact_cos(64), 32_767);
    assert_eq!(bitexact_cos(8_192), 23_171);
    assert_eq!(bitexact_cos(16_320), 200);
    assert_eq!(bitexact_cos(16_383), 3);

    // bitexact_log2tan antisymmetry, diagonal, tight range, octave monotonicity, cos composition
    assert_eq!(bitexact_log2tan(32_767, 1), 30_690);
    assert_eq!(bitexact_log2tan(1, 32_767), -30_690);
    assert_eq!(bitexact_log2tan(32_767, 200), 15_059);
    assert_eq!(bitexact_log2tan(30_274, 12_540), 2_611);
    assert_eq!(bitexact_log2tan(23_171, 23_171), 0);

    for itheta in 64..=16_320i16 {
        let imid = i32::from(bitexact_cos(itheta));
        let iside = i32::from(bitexact_cos(16_384 - itheta));
        assert!((200..=32_767).contains(&imid));
        assert!((200..=32_767).contains(&iside));
        let t = bitexact_log2tan(iside, imid);
        assert_eq!(bitexact_log2tan(imid, iside), -t);
        assert!((-16_354..=16_354).contains(&t));
        assert_eq!(v_rate::bitexact_log2tan_verified(iside, imid), t);
    }
}

// ============================================================================
// F10: SILK Fixed-Point Invariants & PR #1 LBRR_flag Fix Regression
// ============================================================================

#[test]
fn f10_lpc_inv_pred_gain_rfc8251_sec6_adversarial() {
    assert_eq!(lpc_inverse_pred_gain(&[]), 1 << 30);
    assert_eq!(v_silk::inverse32_varq_verified(0, 32), 0);
    assert_eq!(v_silk::inverse32_varq_verified(i32::MIN, 32), -2);
    assert_eq!(v_silk::inverse32_varq_verified(1024, 0), 0);
    assert!(inverse32_varq(1024, 32) > 0);
    assert!(inverse32_varq(-1024, 32) < 0);
    assert!(inverse32_varq(i32::MAX, 46) > 0);

    // DC sum >= 4096 rejected
    assert_eq!(lpc_inverse_pred_gain(&[4096]), 0);
    assert_eq!(lpc_inverse_pred_gain(&[2048, 2048]), 0);

    // Extreme i16::MIN / i16::MAX wrap-around inputs across all orders 1..=24
    for order in 1..=24usize {
        let zeros = vec![0i16; order];
        assert_eq!(lpc_inverse_pred_gain(&zeros), 1 << 30);

        let all_max = vec![i16::MAX; order];
        assert_eq!(lpc_inverse_pred_gain(&all_max), 0);

        let all_min = vec![i16::MIN; order];
        assert_eq!(lpc_inverse_pred_gain(&all_min), 0);

        let alt: Vec<i16> = (0..order)
            .map(|i| if i % 2 == 0 { i16::MAX } else { i16::MIN })
            .collect();
        let g = lpc_inverse_pred_gain(&alt);
        assert!(g == 0 || (v_silk::LPC_MIN_INV_GAIN_S30..=(1 << 30)).contains(&g));
    }
}

#[test]
fn f10_nlsf_stabilize_rfc8251_sec7_adversarial_fallback() {
    let nb_deltas = SILK_NLSF_CB_NB_MB.delta_min_q15;
    let wb_deltas = SILK_NLSF_CB_WB.delta_min_q15;

    let adversarial_patterns: [fn(usize) -> i16; 4] = [
        |_| i16::MIN,
        |_| i16::MAX,
        |i| 32_767 - (i as i16) * 1000,
        |i| if i % 2 == 0 { 32_000 } else { -32_000 },
    ];

    for &(order, deltas) in &[(10usize, nb_deltas), (16usize, wb_deltas)] {
        for pat_fn in adversarial_patterns {
            let mut nlsf: Vec<i16> = (0..order).map(pat_fn).collect();
            nlsf_stabilize(&mut nlsf, deltas);
            assert!(i32::from(nlsf[0]) >= i32::from(deltas[0]));
            assert!(nlsf[0] > 0);
            for i in 1..order {
                assert!(i32::from(nlsf[i]) - i32::from(nlsf[i - 1]) >= i32::from(deltas[i]));
                assert!(nlsf[i] > nlsf[i - 1]);
            }
            assert!(i32::from(nlsf[order - 1]) <= 32_768 - i32::from(deltas[order]));
        }
    }
}

#[test]
fn f10_shell_coder_and_resampler_invariants() {
    // Exhaustive shell table bounds 1..=16
    for p in 1..=16usize {
        let (start, len) = v_silk::shell_table_bounds_verified(p);
        assert_eq!(len, p + 1);
        assert!(start + len <= SILK_SHELL_CODE_TABLE0.len());
        assert!(start + len <= SILK_SHELL_CODE_TABLE1.len());
        assert!(start + len <= SILK_SHELL_CODE_TABLE2.len());
        assert!(start + len <= SILK_SHELL_CODE_TABLE3.len());
    }

    // Exhaustive block count 1..=320
    for fl in 1..=320usize {
        let blocks = v_silk::silk_shell_block_count_verified(fl);
        assert!((1..=20).contains(&blocks));
        assert!(blocks * 16 >= fl);
        assert!((blocks - 1) * 16 < fl);
    }

    // Shell coder full round-trip across totals 0..=16
    for total in 0..=16i32 {
        let mut pulses = [0i32; 16];
        for i in 0..(total as usize) {
            pulses[i % 16] += 1;
        }
        let mut enc = RangeEncoder::with_capacity(64);
        silk_shell_encoder(&mut enc, &pulses);
        let mut buf = enc.finish();
        let mut dec = EcDec::new(&mut buf);
        let mut decoded = [0i16; 16];
        silk_shell_decoder(&mut decoded, &mut dec, total);
        for i in 0..16 {
            assert_eq!(i32::from(decoded[i]), pulses[i]);
        }
    }

    // Resampler inv_ratio_q16 across standard rates (including 96 kHz)
    let rates = [8_000, 12_000, 16_000, 24_000, 48_000, 96_000];
    for &fs_in in &rates {
        for &fs_out in &rates {
            for up2x in [0u32, 1] {
                if let Some(inv) = v_silk::resampler_inv_ratio_q16_verified(fs_in, fs_out, up2x) {
                    assert!(inv > 0);
                    assert!(
                        ((i64::from(inv) * i64::from(fs_out)) >> 16)
                            >= (i64::from(fs_in) << up2x)
                    );
                }
            }
        }
    }

    // Direct verified resampler kernels on extreme i16::MIN/i16::MAX & non-multiple-of-3 lengths
    let extremes: Vec<i16> = (0..101)
        .map(|i| if i % 2 == 0 { i16::MAX } else { i16::MIN })
        .collect();
    let mut s2 = [0i32; 2];
    let mut out_d2 = vec![0i16; extremes.len() / 2];
    resampler_down2(&mut s2, &mut out_d2, &extremes);

    let mut s6 = [0i32; 6];
    let mut out_u2 = vec![0i16; extremes.len() * 2];
    resampler_private_up2_hq(&mut s6, &mut out_u2, &extremes);

    let mut s23 = [0i32; 6];
    let mut out_d23 = vec![0i16; 2 * (extremes.len() / 3)];
    let produced = resampler_down2_3(&mut s23, &mut out_d23, &extremes);
    assert_eq!(produced, 2 * (extremes.len() / 3));

    // Full SILK Resampler across rate pairs (decoder & encoder rates)
    for &(fs_in, fs_out, for_enc) in &[
        (48_000, 16_000, true),
        (16_000, 48_000, false),
        (24_000, 16_000, true),
        (16_000, 24_000, false),
        (12_000, 16_000, false),
        (8_000, 16_000, false),
    ] {
        let mut resamp = Resampler::default();
        resamp
            .silk_resampler_init(fs_in, fs_out, for_enc)
            .expect("valid rate pair");
        let in_len = (fs_in / 50) as usize;
        let out_len = (fs_out / 50) as usize;
        let input: Vec<i16> = (0..in_len)
            .map(|i| ((i as i32 * 513) % 30_000 - 15_000) as i16)
            .collect();
        let mut output = vec![0i16; out_len];
        let produced = silk_resampler(&mut resamp, &mut output, &input);
        assert_eq!(produced, out_len);
    }
}

#[test]
fn f10_pr1_lbrr_flag_cbr_fec_silence_to_speech_regression() {
    // Directly verify the verified LTP scale index contract when lbrr_flag == false
    // vs lbrr_flag == true under CBR + Inband FEC (packet_loss_perc = 15, fpp = 1):
    // When lbrr_flag == false, round_loss = 15; when lbrr_flag == true, round_loss = 2 + 225/100 = 4.
    let (idx_no_lbrr, _) = v_silk::ltp_scale_index_verified(15, 1, false, true, 600, 2_500, 8_000);
    let (idx_with_lbrr, _) = v_silk::ltp_scale_index_verified(15, 1, true, true, 600, 2_500, 8_000);
    assert_eq!(idx_no_lbrr, 2);
    assert_eq!(idx_with_lbrr, 0);

    // End-to-end SILK CBR + Inband FEC silence -> voiced speech transition
    // (16 kHz mono, 20 ms frames = 320 samples, VBR=0, INBAND_FEC=1, PACKET_LOSS_PERC=15).
    // Tests both 24 kbps and 32 kbps; at 32 kbps frame 15 exercises the live
    // lbrr_enabled==true && lbrr_flag==false divergence (ltp_scale_index 2 vs old buggy 1).
    for bitrate in [24_000i32, 32_000i32] {
        let mut enc = opus_encoder_create(16_000, 1, 2048).expect("create SILK VOIP encoder");
        for req in [
            OpusEncoderCtlRequest::SetForceMode(1000),
            OpusEncoderCtlRequest::SetBandwidth(1103),
            OpusEncoderCtlRequest::SetBitrate(bitrate),
            OpusEncoderCtlRequest::SetVbr(false),
            OpusEncoderCtlRequest::SetInbandFec(true),
            OpusEncoderCtlRequest::SetPacketLossPerc(15),
            OpusEncoderCtlRequest::SetComplexity(10),
        ] {
            opus_encoder_ctl(&mut enc, req).expect("encoder ctl");
        }

        let frame_size = 320usize;
        let mut pkt = [0u8; 4000];
        let mut total_bytes = 0usize;
        let mut lbrr_seen_after_speech = false;

        for frame in 0..35usize {
            let mut pcm = [0i16; 320];
            if frame >= 15 {
                // Strong voiced harmonic speech-like waveform after 15 silence frames
                for (i, sample) in pcm.iter_mut().enumerate() {
                    let t = frame * frame_size + i;
                    let h1 = ((t * 7) % 100) as i32 - 50;
                    let h2 = ((t * 14) % 100) as i32 - 50;
                    *sample = ((h1 * 240 + h2 * 120).clamp(-30_000, 30_000)) as i16;
                }
            }
            let len = opus_encode(&mut enc, &pcm, frame_size, &mut pkt).expect("encode frame");
            assert!(len > 0);
            total_bytes += len;
            if frame >= 18 && crate::packet::opus_packet_has_lbrr(&pkt[..len], len).unwrap_or(false)
            {
                lbrr_seen_after_speech = true;
            }
        }
        assert!(total_bytes > 0);
        assert!(
            lbrr_seen_after_speech,
            "expected LBRR packets after voiced speech onset in CBR+FEC mode at bitrate={bitrate}"
        );
    }
}

#[test]
fn m2b_out_of_contract_non_panic_guards() {
    // Empty and 1-element slices must never panic or underflow under debug/overflow-checks or release.
    let mut empty: [u32; 0] = [];
    v_cwrs::unext_verified(&mut empty, 0);
    v_cwrs::uprev_verified(&mut empty, 0);

    let mut single = [42u32];
    v_cwrs::unext_verified(&mut single, 0);
    assert_eq!(single, [42u32]);
    v_cwrs::uprev_verified(&mut single, 0);
    assert_eq!(single, [42u32]);

    // Degenerate tables/slices on the other guarded hot paths must also return safely.
    assert_eq!(v_rate::bits2pulses_search_verified(&[], 10), 0);
    assert_eq!(v_rate::bits2pulses_search_verified(&[255], 10), 0);

    let mut out_i32 = [0i32; 4];
    assert!(!v_silk::shell_combine_and_check_verified(&mut out_i32, &[1], 10));

    let mut state = [0i32; 2];
    let mut out_i16 = [0i16; 1];
    v_silk::resampler_down2_verified(&mut state, &mut out_i16, &[1, 2, 3, 4], 100, 200);
}

