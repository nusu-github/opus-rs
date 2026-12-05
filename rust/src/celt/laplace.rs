#![allow(dead_code)]

//! Laplace probability model helpers from `celt/laplace.c`.
//!
//! The Laplace coder is used by CELT to model the distribution of band energy
//! deltas.  It sits on top of the range coder and has limited dependencies,
//! making it a good candidate for early porting efforts.

use crate::celt::EcDec;
use crate::range::RangeEncoder;
use crate::verified::range_coder as verified_rc;

const LAPLACE_LOG_MINP: u32 = 0;
const LAPLACE_MINP: u32 = 1 << LAPLACE_LOG_MINP;
const LAPLACE_NMIN: u32 = 16;
const TOTAL_FREQ: u32 = 1 << 15;

fn laplace_get_freq1(fs0: u32, decay: u32) -> u32 {
    verified_rc::laplace_get_freq1(fs0, decay)
}

pub(crate) fn ec_laplace_encode(enc: &mut RangeEncoder, value: &mut i32, fs: u32, decay: u32) {
    let (clamped, fl, high) = verified_rc::laplace_encode_interval(*value, fs, decay);
    *value = clamped;
    enc.encode_bin(fl, high, 15);
}

pub(crate) fn ec_laplace_decode(dec: &mut EcDec, fs: u32, decay: u32) -> i32 {
    let fm = dec.decode_bin(15);
    let (val, fl, high) = verified_rc::laplace_decode_interval(fm, fs, decay);
    dec.update(fl, high, TOTAL_FREQ);
    val
}

pub(crate) fn ec_laplace_encode_p0(enc: &mut RangeEncoder, value: i32, p0: u16, decay: u16) {
    let sign_icdf = verified_rc::laplace_p0_sign_icdf(p0);
    let sign_symbol = match value.cmp(&0) {
        core::cmp::Ordering::Equal => 0,
        core::cmp::Ordering::Greater => 1,
        core::cmp::Ordering::Less => 2,
    };
    enc.encode_icdf16(sign_symbol as usize, &sign_icdf, 15);

    let magnitude = value.abs();
    if magnitude != 0 {
        let icdf = verified_rc::laplace_p0_mag_icdf(decay);
        let mut remaining = magnitude - 1;
        loop {
            let symbol = remaining.min(7) as usize;
            enc.encode_icdf16(symbol, &icdf, 15);
            remaining -= 7;
            if remaining < 0 {
                break;
            }
        }
    }
}

pub(crate) fn ec_laplace_decode_p0(dec: &mut EcDec, p0: u16, decay: u16) -> i32 {
    let sign_icdf = verified_rc::laplace_p0_sign_icdf(p0);
    let mut sign = dec.dec_icdf16(&sign_icdf, 15);
    if sign == 2 {
        sign = -1;
    }

    if sign != 0 {
        let icdf = verified_rc::laplace_p0_mag_icdf(decay);
        let mut value = 1;
        loop {
            let v = dec.dec_icdf16(&icdf, 15);
            value += v;
            if v != 7 {
                return sign * value;
            }
        }
    }

    0
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Lcg(u32);

    impl Lcg {
        fn new(seed: u32) -> Self {
            Self(seed)
        }

        fn next(&mut self) -> u32 {
            self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            self.0 >> 16
        }
    }

    fn laplace_start_freq(decay: u32) -> u32 {
        let ft = TOTAL_FREQ - LAPLACE_MINP * (2 * LAPLACE_NMIN + 1);
        let numerator = u64::from(ft) * u64::from(16384 - decay);
        let denominator = u64::from(16384 + decay);
        (numerator / denominator) as u32 + LAPLACE_MINP
    }

    #[test]
    fn laplace_encode_decode_roundtrip() {
        let mut encoder = RangeEncoder::new();
        let decay = 12000;
        let fs = 5000;
        let inputs = [-4, -1, 0, 1, 3, 5];
        let mut encoded = inputs;

        for value in &mut encoded {
            ec_laplace_encode(&mut encoder, value, fs, decay);
        }

        let mut storage = encoder.finish();
        let mut decoder = EcDec::new(storage.as_mut_slice());

        for expected in &encoded {
            let decoded = ec_laplace_decode(&mut decoder, fs, decay);
            assert_eq!(decoded, *expected);
        }
    }

    #[test]
    fn laplace_encode_decode_p0_roundtrip() {
        let mut encoder = RangeEncoder::new();
        let values = [6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
        let p0 = 16000u16;
        let decay = 16000u16;

        for &value in &values {
            ec_laplace_encode_p0(&mut encoder, value, p0, decay);
        }

        let mut storage = encoder.finish();
        let mut decoder = EcDec::new(storage.as_mut_slice());

        for &expected in &values {
            let decoded = ec_laplace_decode_p0(&mut decoder, p0, decay);
            assert_eq!(decoded, expected);
        }
    }

    #[test]
    fn laplace_reference_harness_roundtrip() {
        const SAMPLES: usize = 10_000;
        let mut values = [0i32; SAMPLES];
        let mut decays = [0u32; SAMPLES];

        values[0] = 3;
        values[1] = 0;
        values[2] = -1;
        decays[0] = 6000;
        decays[1] = 5800;
        decays[2] = 5600;

        let mut rng = Lcg::new(1);
        for i in 3..SAMPLES {
            values[i] = (rng.next() % 15) as i32 - 7;
            decays[i] = (rng.next() % 11_000) + 5_000;
        }

        let mut encoder = RangeEncoder::with_capacity(SAMPLES * 4);
        for i in 0..SAMPLES {
            let fs = laplace_start_freq(decays[i]);
            ec_laplace_encode(&mut encoder, &mut values[i], fs, decays[i]);
        }

        let mut storage = encoder.finish();
        let mut decoder = EcDec::new(storage.as_mut_slice());

        for i in 0..SAMPLES {
            let fs = laplace_start_freq(decays[i]);
            let decoded = ec_laplace_decode(&mut decoder, fs, decays[i]);
            assert_eq!(decoded, values[i], "mismatch at sample {}", i);
        }
    }
}
