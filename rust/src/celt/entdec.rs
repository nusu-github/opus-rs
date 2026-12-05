#![allow(dead_code)]

//! Range decoder implementation mirroring `celt/entdec.c`.
//!
//! The decoder operates on the shared [`EcCtx`](crate::celt::entcode::EcCtx)
//! structure and provides the scalar range decoding logic used throughout the
//! CELT bitstream reader. The port keeps the arithmetic and control flow close
//! to the C implementation to ease future verification against the reference
//! sources.

use alloc::boxed::Box;

use crate::celt::entcode::EcCtx;
use crate::celt::types::{OpusInt32, OpusUint32};
use crate::verified::range_coder as verified_rc;

/// Range decoder operating on a read-only packet buffer.
#[derive(Clone, Debug)]
pub struct EcDec<'a> {
    ctx: EcCtx<'a>,
}

impl<'a> EcDec<'a> {
    /// Creates a new decoder backed by the provided buffer.
    #[must_use]
    pub fn new(buf: &'a [u8]) -> Self {
        let st = verified_rc::ec_dec_init(buf);
        let mut ctx = EcCtx::from_decoder_buffer(buf);
        ctx.apply_verified_state(st);
        Self { ctx }
    }

    /// Borrows the underlying entropy context.
    #[must_use]
    pub fn ctx(&self) -> &EcCtx<'a> {
        &self.ctx
    }

    /// Borrows the underlying entropy context mutably.
    #[must_use]
    pub fn ctx_mut(&mut self) -> &mut EcCtx<'a> {
        &mut self.ctx
    }

    /// Decodes a symbol with total frequency `ft`.
    #[must_use]
    pub fn decode(&mut self, ft: OpusUint32) -> OpusUint32 {
        let mut st = self.ctx.to_verified_state();
        let ret = verified_rc::ec_decode(&mut st, ft);
        self.ctx.apply_verified_state(st);
        ret
    }

    /// Decodes a binary symbol with `bits` precision.
    #[must_use]
    pub fn decode_bin(&mut self, bits: u32) -> OpusUint32 {
        let mut st = self.ctx.to_verified_state();
        let ret = verified_rc::ec_decode_bin(&mut st, bits);
        self.ctx.apply_verified_state(st);
        ret
    }

    /// Updates the decoder interval with the symbol range `[fl, fh)`.
    pub fn update(&mut self, fl: OpusUint32, fh: OpusUint32, ft: OpusUint32) {
        let mut st = self.ctx.to_verified_state();
        verified_rc::ec_dec_update(&mut st, self.ctx.buffer(), fl, fh, ft);
        self.ctx.apply_verified_state(st);
    }

    /// Decodes a bit with probability `1/(1<<logp)` of being 1.
    #[must_use]
    pub fn dec_bit_logp(&mut self, logp: u32) -> OpusInt32 {
        let mut st = self.ctx.to_verified_state();
        let ret = verified_rc::ec_dec_bit_logp(&mut st, self.ctx.buffer(), logp);
        self.ctx.apply_verified_state(st);
        ret
    }

    /// Decodes a symbol using an inverse cumulative distribution in 8-bit form.
    #[must_use]
    pub fn dec_icdf(&mut self, icdf: &[u8], ftb: u32) -> OpusInt32 {
        let mut st = self.ctx.to_verified_state();
        let ret = verified_rc::ec_dec_icdf(&mut st, self.ctx.buffer(), icdf, ftb);
        self.ctx.apply_verified_state(st);
        ret
    }

    /// Decodes a symbol using a 16-bit inverse cumulative distribution.
    #[must_use]
    pub fn dec_icdf16(&mut self, icdf: &[u16], ftb: u32) -> OpusInt32 {
        let mut st = self.ctx.to_verified_state();
        let ret = verified_rc::ec_dec_icdf16(&mut st, self.ctx.buffer(), icdf, ftb);
        self.ctx.apply_verified_state(st);
        ret
    }

    /// Decodes an unsigned integer in `[0, ft)`.
    #[must_use]
    pub fn dec_uint(&mut self, ft: OpusUint32) -> OpusUint32 {
        assert!(ft > 1);
        let mut st = self.ctx.to_verified_state();
        let ret = verified_rc::ec_dec_uint(&mut st, self.ctx.buffer(), ft);
        self.ctx.apply_verified_state(st);
        ret
    }

    /// Reads raw bits from the tail of the stream.
    #[must_use]
    pub fn dec_bits(&mut self, bits: u32) -> OpusUint32 {
        let mut st = self.ctx.to_verified_state();
        let ret = verified_rc::ec_dec_bits(&mut st, self.ctx.buffer(), bits);
        self.ctx.apply_verified_state(st);
        ret
    }

    /// Returns the number of whole bytes read from the range coder.
    #[must_use]
    pub fn range_bytes(&self) -> OpusUint32 {
        self.ctx.range_bytes()
    }
}

impl EcDec<'static> {
    /// Creates a decoder that owns its packet buffer.
    #[must_use]
    pub(crate) fn from_owned_buffer(buf: Box<[u8]>) -> Self {
        let st = verified_rc::ec_dec_init(&buf);
        let mut ctx = EcCtx::from_owned_buffer(buf);
        ctx.apply_verified_state(st);
        Self { ctx }
    }
}

impl<'a> core::ops::Deref for EcDec<'a> {
    type Target = EcCtx<'a>;

    fn deref(&self) -> &Self::Target {
        &self.ctx
    }
}

impl<'a> core::ops::DerefMut for EcDec<'a> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.ctx
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec;

    use super::EcDec;
    use crate::celt::EcEnc;
    use crate::celt::entcode::{
        EC_CODE_BITS, EC_CODE_BOT, EC_CODE_EXTRA, EC_CODE_TOP, EC_SYM_BITS, EC_SYM_MAX,
        EC_WINDOW_SIZE,
    };
    use crate::celt::types::{OpusInt32, OpusUint32};

    fn reference_initial_state(
        buf: &[u8],
    ) -> (OpusInt32, OpusUint32, OpusUint32, OpusUint32, OpusInt32) {
        let storage = buf.len() as OpusUint32;
        let mut offs = 0u32;
        let mut rng = 1u32 << EC_CODE_EXTRA;
        let nbits_total = (EC_CODE_BITS as OpusInt32) + 1
            - (((EC_CODE_BITS - EC_CODE_EXTRA) / EC_SYM_BITS) as OpusInt32)
                * EC_SYM_BITS as OpusInt32;
        let rem = if offs < storage {
            let b = buf[offs as usize];
            offs += 1;
            OpusInt32::from(b)
        } else {
            0
        };
        let mut val = rng - 1 - ((rem as OpusUint32) >> (EC_SYM_BITS - EC_CODE_EXTRA));
        let mut nbits_total = nbits_total;
        let mut rem = rem;
        while rng <= EC_CODE_BOT {
            nbits_total += EC_SYM_BITS as OpusInt32;
            rng <<= EC_SYM_BITS;
            let mut sym = rem as OpusUint32;
            rem = if offs < storage {
                let b = buf[offs as usize];
                offs += 1;
                OpusInt32::from(b)
            } else {
                0
            };
            sym = ((sym << EC_SYM_BITS) | (rem as OpusUint32)) >> (EC_SYM_BITS - EC_CODE_EXTRA);
            let sub = EC_SYM_MAX & !sym;
            val = ((val << EC_SYM_BITS) + sub) & (EC_CODE_TOP - 1);
        }
        (nbits_total, rng, val, offs, rem)
    }

    #[test]
    fn decoder_initialises_like_reference() {
        let mut buf = vec![0xAA, 0xBB, 0xCC, 0xDD];
        let reference = reference_initial_state(&buf);
        let dec = EcDec::new(&mut buf);
        assert_eq!(dec.nbits_total, reference.0);
        assert_eq!(dec.rng, reference.1);
        assert_eq!(dec.val, reference.2);
        assert_eq!(dec.offs, reference.3);
        assert_eq!(dec.rem, reference.4);
    }

    #[test]
    fn dec_bits_reads_from_end() {
        let mut buf = vec![0u8; 4];
        buf[3] = 0b1011_0101;
        let mut dec = EcDec::new(&mut buf);
        dec.end_offs = 0;
        dec.end_window = 0;
        dec.nend_bits = 0;
        dec.nbits_total = 0;
        let bits = dec.dec_bits(4);
        assert_eq!(bits, 0b0101);
        assert_eq!(dec.nbits_total, 4);
        assert_eq!(dec.nend_bits, EC_WINDOW_SIZE as OpusInt32 - 4);
    }

    #[test]
    fn dec_uint_respects_requested_range() {
        let mut buf = vec![0xFF, 0xFF, 0xFF, 0xFF];
        let mut dec = EcDec::new(&mut buf);
        let value = dec.dec_uint(16);
        assert!(value < 16);
        assert_eq!(dec.error, 0);
    }

    #[test]
    fn dec_icdf_matches_reference_for_simple_case() {
        let icdf = [192u8, 128, 64, 0];
        let mut storage = vec![0u8; 16];
        let mut enc = EcEnc::new(storage.as_mut_slice());
        enc.enc_icdf(2, &icdf, 8);
        enc.enc_done();
        let size = enc.range_bytes() as usize;

        let mut data = storage[..size].to_vec();
        let mut dec = EcDec::new(data.as_mut_slice());
        let ret = dec.dec_icdf(&icdf, 8);
        assert_eq!(ret, 2);
    }
}
