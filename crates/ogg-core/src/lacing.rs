//! RFC 3533 Ogg segment lacing encode/decode with Verus Q1 bijection proofs (Theorem 2A).

use alloc::vec::Vec;

use crate::OggError;

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg(verus_keep_ghost)]
verus! {

/// Right-recursive sum of bytes in a segment table.
pub open spec fn spec_sum_bytes(s: Seq<u8>) -> int
    decreases s.len(),
{
    if s.len() == 0 {
        0
    } else {
        spec_sum_bytes(s.drop_last()) + (s.last() as int)
    }
}

/// Right-recursive sum of integer packet lengths.
pub open spec fn spec_sum_ints(xs: Seq<int>) -> int
    decreases xs.len(),
{
    if xs.len() == 0 {
        0
    } else {
        spec_sum_ints(xs.drop_last()) + xs.last()
    }
}

/// Bounds on the sum of a byte sequence.
pub proof fn lemma_sum_bytes_bounds(s: Seq<u8>)
    ensures
        0 <= spec_sum_bytes(s) <= 255 * s.len(),
    decreases s.len(),
{
    if s.len() > 0 {
        lemma_sum_bytes_bounds(s.drop_last());
    }
}

/// Sum after appending one byte.
pub proof fn lemma_sum_bytes_push(s: Seq<u8>, b: u8)
    ensures
        spec_sum_bytes(s.push(b)) == spec_sum_bytes(s) + (b as int),
{
    assert(s.push(b).drop_last() =~= s);
}

/// Sum homomorphism across sequence concatenation.
pub proof fn lemma_sum_bytes_concat(a: Seq<u8>, b: Seq<u8>)
    ensures
        spec_sum_bytes(a + b) == spec_sum_bytes(a) + spec_sum_bytes(b),
    decreases b.len(),
{
    if b.len() == 0 {
        assert(a + b =~= a);
    } else {
        assert((a + b).drop_last() =~= a + b.drop_last());
        assert((a + b).last() == b.last());
        lemma_sum_bytes_concat(a, b.drop_last());
    }
}

/// Sequence of `n` consecutive `255u8` lacing bytes.
pub open spec fn spec_255s(n: nat) -> Seq<u8> {
    Seq::new(n, |_i: int| 255u8)
}

/// Sum of `n` consecutive `255u8` bytes equals `255 * n`.
pub proof fn lemma_sum_bytes_255s(n: nat)
    ensures
        spec_sum_bytes(spec_255s(n)) == 255 * (n as int),
    decreases n,
{
    if n > 0 {
        assert(spec_255s(n).drop_last() =~= spec_255s((n - 1) as nat));
        lemma_sum_bytes_255s((n - 1) as nat);
    }
}

/// Specification of RFC 3533 lacing encoding for a single packet of length `len`.
pub open spec fn spec_encode_lacing(len: nat) -> Seq<u8> {
    spec_255s(len / 255).push((len % 255) as u8)
}

/// Specification of concatenated RFC 3533 lacing encodings for multiple packets.
pub open spec fn spec_encode_lacing_many(lens: Seq<nat>) -> Seq<u8>
    decreases lens.len(),
{
    if lens.len() == 0 {
        Seq::empty()
    } else {
        spec_encode_lacing_many(lens.drop_last()) + spec_encode_lacing(lens.last())
    }
}

/// Specification of RFC 3533 lacing decoding state: `(completed_lengths, trailing_acc, ends_unfinished)`.
pub open spec fn spec_decode_lacing_state(s: Seq<u8>) -> (Seq<int>, int, bool)
    decreases s.len(),
{
    if s.len() == 0 {
        (Seq::empty(), 0, false)
    } else {
        let (lens, acc, _unfin) = spec_decode_lacing_state(s.drop_last());
        let b = s.last() as int;
        if b < 255 {
            (lens.push(acc + b), 0, false)
        } else {
            (lens, acc + 255, true)
        }
    }
}

/// Conservation and structural invariants of `spec_decode_lacing_state`.
pub proof fn lemma_decode_lacing_invariants(s: Seq<u8>)
    ensures
        ({
            let (lens, acc, unfin) = spec_decode_lacing_state(s);
            &&& 0 <= acc <= spec_sum_bytes(s)
            &&& (forall|k: int| 0 <= k < lens.len() ==> 0 <= #[trigger] lens[k] && lens[k] <= spec_sum_bytes(s))
            &&& spec_sum_ints(lens) + acc == spec_sum_bytes(s)
            &&& (unfin <==> (s.len() > 0 && s.last() == 255u8))
            &&& (!unfin ==> acc == 0)
        }),
    decreases s.len(),
{
    if s.len() > 0 {
        lemma_decode_lacing_invariants(s.drop_last());
        let (lens, acc, _unfin) = spec_decode_lacing_state(s.drop_last());
        let b = s.last() as int;
        if b < 255 {
            assert(lens.push(acc + b).drop_last() =~= lens);
        }
    }
}

/// Decoding `n` consecutive `255u8` bytes produces no completed packets and accumulator `255 * n`.
pub proof fn lemma_decode_lacing_255s(n: nat)
    ensures
        spec_decode_lacing_state(spec_255s(n)) == (Seq::<int>::empty(), 255 * (n as int), n > 0),
    decreases n,
{
    if n > 0 {
        assert(spec_255s(n).drop_last() =~= spec_255s((n - 1) as nat));
        lemma_decode_lacing_255s((n - 1) as nat);
    }
}

/// Single-packet lacing encode/decode bijection for arbitrary `len: nat`.
pub proof fn lemma_decode_lacing_single(len: nat)
    ensures
        spec_decode_lacing_state(spec_encode_lacing(len)) == (seq![len as int], 0int, false),
        spec_sum_bytes(spec_encode_lacing(len)) == len as int,
{
    let q = len / 255;
    let r = (len % 255) as u8;
    let enc = spec_encode_lacing(len);
    assert(enc.drop_last() =~= spec_255s(q));
    assert(enc.last() == r);
    assert((r as int) < 255);
    lemma_decode_lacing_255s(q);
    lemma_sum_bytes_255s(q);
    lemma_sum_bytes_push(spec_255s(q), r);
    assert(Seq::<int>::empty().push(len as int) =~= seq![len as int]);
}

/// Concatenation lemma for lacing decode when the first table ends on a packet boundary.
pub proof fn lemma_decode_lacing_concat(s1: Seq<u8>, s2: Seq<u8>)
    requires
        s1.len() == 0 || s1.last() < 255u8,
    ensures
        ({
            let (l1, _a1, _u1) = spec_decode_lacing_state(s1);
            let (l2, a2, u2) = spec_decode_lacing_state(s2);
            let (l12, a12, u12) = spec_decode_lacing_state(s1 + s2);
            l12 =~= l1 + l2 && a12 == a2 && u12 == u2
        }),
    decreases s2.len(),
{
    lemma_decode_lacing_invariants(s1);
    if s2.len() == 0 {
        assert(s1 + s2 =~= s1);
        let (l1, _a1, _u1) = spec_decode_lacing_state(s1);
        assert(l1 + Seq::<int>::empty() =~= l1);
    } else {
        assert((s1 + s2).drop_last() =~= s1 + s2.drop_last());
        assert((s1 + s2).last() == s2.last());
        lemma_decode_lacing_concat(s1, s2.drop_last());
        let (l1, _a1, _u1) = spec_decode_lacing_state(s1);
        let (l2p, a2p, _u2p) = spec_decode_lacing_state(s2.drop_last());
        let b = s2.last() as int;
        if b < 255 {
            assert((l1 + l2p).push(a2p + b) =~= l1 + l2p.push(a2p + b));
        }
    }
}

/// Multi-packet lacing encode/decode bijection for arbitrary sequences of packet lengths.
pub proof fn lemma_decode_encode_lacing_many(lens: Seq<nat>)
    ensures
        ({
            let enc = spec_encode_lacing_many(lens);
            let (out, acc, unfin) = spec_decode_lacing_state(enc);
            &&& out =~= Seq::new(lens.len(), |i: int| lens[i] as int)
            &&& acc == 0
            &&& !unfin
            &&& (enc.len() == 0 || enc.last() < 255u8)
            &&& spec_sum_bytes(enc) == spec_sum_ints(Seq::new(lens.len(), |i: int| lens[i] as int))
        }),
    decreases lens.len(),
{
    if lens.len() == 0 {
        assert(Seq::new(0, |i: int| lens[i] as int) =~= Seq::<int>::empty());
    } else {
        let prefix = lens.drop_last();
        let last_len = lens.last();
        lemma_decode_encode_lacing_many(prefix);
        lemma_decode_lacing_single(last_len);
        let enc_p = spec_encode_lacing_many(prefix);
        let enc_l = spec_encode_lacing(last_len);
        lemma_decode_lacing_concat(enc_p, enc_l);
        lemma_sum_bytes_concat(enc_p, enc_l);
        let full_ints = Seq::new(lens.len(), |i: int| lens[i] as int);
        let pref_ints = Seq::new(prefix.len(), |i: int| prefix[i] as int);
        assert(full_ints.drop_last() =~= pref_ints);
        assert(pref_ints + seq![last_len as int] =~= full_ints);
    }
}

} // verus!

/// Encode a single packet byte length into its RFC 3533 lacing values.
///
/// Exact multiples of 255 (including `0`, `255`, `510`) terminate with a trailing `0`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret@ =~= spec_encode_lacing(len as nat),
        ret@.len() == (len as int) / 255 + 1,
        forall|i: int| 0 <= i < (len as int) / 255 ==> ret@[i] == 255u8,
        ret@[(len as int) / 255] == ((len as int) % 255) as u8,
        ret@[ret@.len() - 1] < 255u8,
        spec_sum_bytes(ret@) == len as int,
))]
pub fn encode_lacing(len: usize) -> Vec<u8> {
    let full = len / 255;
    let rem = (len % 255) as u8;
    let mut out = Vec::with_capacity(full + 1);
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            0 <= i <= full,
            full == len / 255,
            rem == (len % 255) as u8,
            out@.len() == i,
            forall|k: int| 0 <= k < i ==> out@[k] == 255u8,
        decreases full - i,
    ))]
    while i < full {
        out.push(255u8);
        i += 1;
    }
    out.push(rem);
    #[cfg(verus_keep_ghost)]
    proof! {
        assert(out@.drop_last() =~= spec_255s(full as nat));
        assert(out@ =~= spec_encode_lacing(len as nat));
        lemma_decode_lacing_single(len as nat);
    }
    out
}

/// Decode an RFC 3533 segment lacing table into `(completed_packet_lengths, ends_unfinished)`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        spec_sum_bytes(segments@) <= usize::MAX ==> (
            ret matches Ok((lens, unfin))
            && ({
                let (spec_lens, _acc, spec_unfin) = spec_decode_lacing_state(segments@);
                lens@.len() == spec_lens.len()
                && (forall|k: int| 0 <= k < lens@.len() ==> (#[trigger] lens@[k]) as int == spec_lens[k])
                && unfin == spec_unfin
            })
        ),
        ret matches Ok((lens, unfin)) ==> ({
            let (spec_lens, _acc, spec_unfin) = spec_decode_lacing_state(segments@);
            lens@.len() == spec_lens.len()
            && (forall|k: int| 0 <= k < lens@.len() ==> (#[trigger] lens@[k]) as int == spec_lens[k])
            && unfin == spec_unfin
        }),
))]
pub fn decode_lacing_ex(segments: &[u8]) -> Result<(Vec<usize>, bool), OggError> {
    let mut packets: Vec<usize> = Vec::new();
    let mut acc: usize = 0;
    let mut ends_unfinished: bool = false;
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            0 <= i <= segments@.len(),
            ({
                let (spec_lens, spec_acc, spec_unfin) =
                    spec_decode_lacing_state(segments@.subrange(0, i as int));
                &&& packets@.len() == spec_lens.len()
                &&& (forall|k: int| 0 <= k < packets@.len() ==> (#[trigger] packets@[k]) as int == spec_lens[k])
                &&& acc as int == spec_acc
                &&& ends_unfinished == spec_unfin
            }),
        decreases segments@.len() - i,
    ))]
    while i < segments.len() {
        let b = segments[i];
        #[cfg(verus_keep_ghost)]
        proof! {
            let pref = segments@.subrange(0, i as int);
            let next = segments@.subrange(0, (i + 1) as int);
            assert(next.drop_last() =~= pref);
            assert(next.last() == b);
            lemma_decode_lacing_invariants(pref);
            let rest = segments@.subrange((i + 1) as int, segments@.len() as int);
            assert(next + rest =~= segments@);
            lemma_sum_bytes_concat(next, rest);
            lemma_sum_bytes_bounds(rest);
        }
        let next_acc = match acc.checked_add(b as usize) {
            Some(v) => v,
            None => return Err(OggError::InvalidLacing),
        };
        if b < 255u8 {
            packets.push(next_acc);
            acc = 0;
            ends_unfinished = false;
        } else {
            acc = next_acc;
            ends_unfinished = true;
        }
        i += 1;
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        assert(segments@.subrange(0, segments@.len() as int) =~= segments@);
    }
    Ok((packets, ends_unfinished))
}

/// Decode an RFC 3533 segment lacing table into the lengths of all completed packets.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        spec_sum_bytes(segments@) <= usize::MAX ==> (
            ret matches Ok(lens)
            && ({
                let (spec_lens, _acc, _spec_unfin) = spec_decode_lacing_state(segments@);
                lens@.len() == spec_lens.len()
                && (forall|k: int| 0 <= k < lens@.len() ==> (#[trigger] lens@[k]) as int == spec_lens[k])
            })
        ),
        ret matches Ok(lens) ==> ({
            let (spec_lens, _acc, _spec_unfin) = spec_decode_lacing_state(segments@);
            lens@.len() == spec_lens.len()
            && (forall|k: int| 0 <= k < lens@.len() ==> (#[trigger] lens@[k]) as int == spec_lens[k])
        }),
))]
pub fn decode_lacing(segments: &[u8]) -> Result<Vec<usize>, OggError> {
    match decode_lacing_ex(segments) {
        Ok((lens, _)) => Ok(lens),
        Err(e) => Err(e),
    }
}

/// Executable Verus-verified witness of the lacing encode/decode round-trip bijection.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret matches Ok((lens, ends_unfinished))
        && lens@.len() == 1
        && lens@[0] == len
        && !ends_unfinished,
))]
pub fn verified_lacing_roundtrip(len: usize) -> Result<(Vec<usize>, bool), OggError> {
    let enc = encode_lacing(len);
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_decode_lacing_single(len as nat);
    }
    decode_lacing_ex(&enc)
}
