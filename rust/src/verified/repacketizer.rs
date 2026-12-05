//! Verified Opus repacketizer framing, RFC 6716 size encoding bijection,
//! Code-3 padding lacing layout, multistream pad/unpad offset invariants,
//! and `parse(repacketize(p))` round-trip theorems (Codes 0..=3 + lossless pad/unpad).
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
pub const MAX_FRAMES_PER_PACKET: usize = 48;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MAX_FRAME_BYTES: usize = 1275;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MAX_SAMPLES_8K: usize = 960;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MAX_SAMPLES_48K: usize = 5760;

verus! {

/// Encoded byte length of an RFC 6716 frame size in `0..=1275`.
pub open spec fn spec_encode_size_len(size: int) -> int {
    if size < 252 { 1 } else { 2 }
}

/// Number of padding-length header bytes for total padding addition `pad_amount`.
pub open spec fn spec_padding_header_bytes(pad_amount: int) -> int {
    if pad_amount <= 0 { 0 } else { (pad_amount - 1) / 255 + 1 }
}

/// Number of trailing padding payload bytes for total padding addition `pad_amount`.
pub open spec fn spec_padding_payload_bytes(pad_amount: int) -> int {
    pad_amount - spec_padding_header_bytes(pad_amount)
}

/// Exact RFC 6716 Section 3.2.1 1-byte / 2-byte frame length decoder.
pub open spec fn spec_parse_size(data: Seq<u8>, pos: int, rem: int) -> Option<(int, int)> {
    if rem <= 0 || pos < 0 || pos >= data.len() {
        None
    } else {
        let b0 = data[pos] as int;
        if b0 < 252 {
            Some((1, b0))
        } else if rem < 2 || pos + 1 >= data.len() {
            None
        } else {
            let b1 = data[pos + 1] as int;
            Some((2, 4 * b1 + b0))
        }
    }
}

/// Exact recursive RFC 6716 Section 3.2.5 padding lacing decoder.
/// Returns `Some((header_bytes_consumed, trailing_pad_bytes))`.
pub open spec fn spec_decode_padding_lacing(
    data: Seq<u8>,
    pos: int,
    rem: int,
) -> Option<(int, int)>
    decreases rem,
{
    if rem <= 0 || pos < 0 || pos >= data.len() {
        None
    } else {
        let p = data[pos] as int;
        let rem1 = rem - 1;
        let tmp = if p == 255 { 254 } else { p };
        if rem1 < tmp {
            None
        } else if p != 255 {
            Some((1, tmp))
        } else {
            match spec_decode_padding_lacing(data, pos + 1, rem1 - tmp) {
                Some((hdr, pad)) => Some((hdr + 1, pad + 254)),
                None => None,
            }
        }
    }
}

/// Sum of a sequence of frame lengths `lens[0..n]`.
pub open spec fn spec_sum_ints(lens: Seq<int>, n: int) -> int
    decreases n,
{
    if n <= 0 {
        0
    } else {
        spec_sum_ints(lens, n - 1) + lens[n - 1]
    }
}

/// Sum of encoded frame-size header bytes for `lens[0..n]`.
pub open spec fn spec_sum_size_hdrs(lens: Seq<int>, n: int) -> int
    decreases n,
{
    if n <= 0 {
        0
    } else {
        spec_sum_size_hdrs(lens, n - 1) + spec_encode_size_len(lens[n - 1])
    }
}

/// Recursive VBR frame-size header sequence parser (`count` entries).
/// Returns `Some((hdr_bytes_consumed, parsed_sizes, sum_of_parsed_sizes))`.
pub open spec fn spec_parse_vbr_sizes(
    data: Seq<u8>,
    pos: int,
    rem: int,
    count: int,
) -> Option<(int, Seq<int>, int)>
    decreases count,
{
    if count <= 0 {
        Some((0, Seq::empty(), 0))
    } else {
        match spec_parse_size(data, pos, rem) {
            None => None,
            Some((sb, sz)) => {
                if sz > rem - sb {
                    None
                } else {
                    match spec_parse_vbr_sizes(data, pos + sb, rem - sb, count - 1) {
                        None => None,
                        Some((rest_sb, rest_sizes, rest_sum)) => {
                            if rest_sum + sz > rem - sb - rest_sb {
                                None
                            } else {
                                Some((sb + rest_sb, seq![sz].add(rest_sizes), sz + rest_sum))
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Parsed packet framing model matching RFC 6716 Section 3.2 (non-self-delimited).
pub struct SpecParsedFraming {
    pub toc: u8,
    pub frame_count: int,
    pub frame_sizes: Seq<int>,
    pub payload_offset: int,
    pub padding_len: int,
}

/// Complete RFC 6716 Section 3.2 non-self-delimited packet framing specification.
pub open spec fn spec_parse_packet_framing(
    data: Seq<u8>,
    len: int,
) -> Option<SpecParsedFraming> {
    if len <= 0 || len > data.len() {
        None
    } else {
        let toc = data[0];
        let code = (toc & 0x03u8) as int;
        let rem0 = len - 1;
        if code == 0 {
            if rem0 > 1275 {
                None
            } else {
                Some(SpecParsedFraming {
                    toc,
                    frame_count: 1,
                    frame_sizes: seq![rem0],
                    payload_offset: 1,
                    padding_len: 0,
                })
            }
        } else if code == 1 {
            if rem0 % 2 != 0 || rem0 / 2 > 1275 {
                None
            } else {
                let half = rem0 / 2;
                Some(SpecParsedFraming {
                    toc,
                    frame_count: 2,
                    frame_sizes: seq![half, half],
                    payload_offset: 1,
                    padding_len: 0,
                })
            }
        } else if code == 2 {
            match spec_parse_size(data, 1, rem0) {
                None => None,
                Some((sb, s0)) => {
                    let rem1 = rem0 - sb;
                    if s0 > rem1 || rem1 - s0 > 1275 {
                        None
                    } else {
                        Some(SpecParsedFraming {
                            toc,
                            frame_count: 2,
                            frame_sizes: seq![s0, rem1 - s0],
                            payload_offset: 1 + sb,
                            padding_len: 0,
                        })
                    }
                }
            }
        } else {
            if rem0 < 1 {
                None
            } else {
                let ch = data[1];
                let m = (ch & 0x3Fu8) as int;
                let has_pad = (ch & 0x40u8) != 0u8;
                let vbr = (ch & 0x80u8) != 0u8;
                if m == 0 || m > 48 {
                    None
                } else {
                    let pad_res = if has_pad {
                        spec_decode_padding_lacing(data, 2, rem0 - 1)
                    } else {
                        Some((0, 0))
                    };
                    match pad_res {
                        None => None,
                        Some((pad_hdr, pad_bytes)) => {
                            let idx = 2 + pad_hdr;
                            let rem_after_pad = rem0 - 1 - pad_hdr - pad_bytes;
                            if !vbr {
                                let per_frame = rem_after_pad / m;
                                if per_frame * m != rem_after_pad || per_frame > 1275 {
                                    None
                                } else {
                                    Some(SpecParsedFraming {
                                        toc,
                                        frame_count: m,
                                        frame_sizes: Seq::new(m as nat, |_i: int| per_frame),
                                        payload_offset: idx,
                                        padding_len: pad_bytes,
                                    })
                                }
                            } else {
                                match spec_parse_vbr_sizes(data, idx, rem_after_pad, m - 1) {
                                    None => None,
                                    Some((vbr_hdr, prefix_sizes, prefix_sum)) => {
                                        let payload_rem = rem_after_pad - vbr_hdr;
                                        let last_sz = payload_rem - prefix_sum;
                                        if last_sz < 0 || last_sz > 1275 {
                                            None
                                        } else {
                                            Some(SpecParsedFraming {
                                                toc,
                                                frame_count: m,
                                                frame_sizes: prefix_sizes.push(last_sz),
                                                payload_offset: idx + vbr_hdr,
                                                padding_len: pad_bytes,
                                            })
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Arithmetic helper for RFC 6716 frame size encoding (`252..=1275`).
pub proof fn lemma_encode_size_bits(size: usize)
    requires
        252 <= size <= 1275,
    ensures
        ({
            let low: int = 252 + (size as int) % 4;
            let high: int = (size as int - low) / 4;
            252 <= low && low <= 255
                && 0 <= high && high <= 255
                && (4 * high + low == size as int)
        }),
{
    let low: int = 252 + (size as int) % 4;
    let high: int = (size as int - low) / 4;
    assert(252 <= low && low <= 255);
    assert((size as int - low) % 4 == 0);
    assert(0 <= high && high <= 255);
    assert(4 * high + low == size as int);
}

/// Two-way bijection theorem between `0..=1275` and RFC 6716 1-byte/2-byte encodings.
pub proof fn proof_encode_parse_size_bijection(data: Seq<u8>, pos: int, rem: int, size: int)
    requires
        0 <= size <= 1275,
        0 <= pos,
        pos + spec_encode_size_len(size) <= data.len(),
        rem >= spec_encode_size_len(size),
        size < 252 ==> data[pos] == size as u8,
        size >= 252 ==> (
            data[pos] == (252 + (size % 4)) as u8
                && data[pos + 1] == ((size - (252 + (size % 4))) / 4) as u8
        ),
    ensures
        spec_parse_size(data, pos, rem) == Some((spec_encode_size_len(size), size)),
{
    if size >= 252 {
        let low = 252 + (size % 4);
        let high = (size - low) / 4;
        assert(252 <= low <= 255);
        assert((size - low) % 4 == 0);
        assert(0 <= high <= 255);
        assert(4 * high + low == size);
    }
}

/// Proves that RFC 6716 Section 3.2.5 padding lacing bytes (`nb_255s` of `255` + `last_pad_byte`)
/// decode back to `(nb_255s + 1, 254 * nb_255s + last_pad_byte)`.
pub proof fn proof_padding_lacing_roundtrip(
    data: Seq<u8>,
    pos: int,
    rem: int,
    nb_255s: int,
    last_pad_byte: u8,
)
    requires
        0 <= pos,
        0 <= nb_255s,
        last_pad_byte <= 254u8,
        pos + nb_255s + 1 <= data.len(),
        rem >= (nb_255s + 1) + (254 * nb_255s + last_pad_byte as int),
        forall|k: int| 0 <= k < nb_255s ==> (#[trigger] data[pos + k]) == 255u8,
        data[pos + nb_255s] == last_pad_byte,
    ensures
        spec_decode_padding_lacing(data, pos, rem)
            == Some((nb_255s + 1, 254 * nb_255s + last_pad_byte as int)),
    decreases nb_255s,
{
    if nb_255s == 0 {
        assert(data[pos] == last_pad_byte);
        assert(last_pad_byte != 255u8);
    } else {
        assert(data[pos + 0] == 255u8);
        assert forall|k: int| 0 <= k < nb_255s - 1 implies (#[trigger] data[(pos + 1) + k]) == 255u8 by {
            assert(data[pos + (k + 1)] == 255u8);
        }
        assert(data[(pos + 1) + (nb_255s - 1)] == data[pos + nb_255s]);
        proof_padding_lacing_roundtrip(data, pos + 1, rem - 255, nb_255s - 1, last_pad_byte);
    }
}

/// Bit-vector helper for TOC and Code-3 count header byte masking.
pub proof fn lemma_toc_and_code3_header_bits(toc: u8, count: u8, has_pad: bool, vbr: bool)
    requires
        1u8 <= count <= 48u8,
    ensures
        (((toc & 0xFCu8) & 0x03u8) == 0u8),
        ((((toc & 0xFCu8) | 0x01u8) & 0x03u8) == 1u8),
        ((((toc & 0xFCu8) | 0x02u8) & 0x03u8) == 2u8),
        ((((toc & 0xFCu8) | 0x03u8) & 0x03u8) == 3u8),
        (((toc & 0xFCu8) & 0xFCu8) == (toc & 0xFCu8)),
        ((((toc & 0xFCu8) | 0x01u8) & 0xFCu8) == (toc & 0xFCu8)),
        ((((toc & 0xFCu8) | 0x02u8) & 0xFCu8) == (toc & 0xFCu8)),
        ((((toc & 0xFCu8) | 0x03u8) & 0xFCu8) == (toc & 0xFCu8)),
        ({
            let ch: u8 = count | (if has_pad { 0x40u8 } else { 0u8 }) | (if vbr { 0x80u8 } else { 0u8 });
            (ch & 0x3Fu8) == count
                && (((ch & 0x40u8) != 0u8) == has_pad)
                && (((ch & 0x80u8) != 0u8) == vbr)
        }),
{
    assert(((toc & 0xFCu8) & 0x03u8) == 0u8) by (bit_vector);
    assert((((toc & 0xFCu8) | 0x01u8) & 0x03u8) == 1u8) by (bit_vector);
    assert((((toc & 0xFCu8) | 0x02u8) & 0x03u8) == 2u8) by (bit_vector);
    assert((((toc & 0xFCu8) | 0x03u8) & 0x03u8) == 3u8) by (bit_vector);
    assert(((toc & 0xFCu8) & 0xFCu8) == (toc & 0xFCu8)) by (bit_vector);
    assert((((toc & 0xFCu8) | 0x01u8) & 0xFCu8) == (toc & 0xFCu8)) by (bit_vector);
    assert((((toc & 0xFCu8) | 0x02u8) & 0xFCu8) == (toc & 0xFCu8)) by (bit_vector);
    assert((((toc & 0xFCu8) | 0x03u8) & 0xFCu8) == (toc & 0xFCu8)) by (bit_vector);
    assert(1u8 <= count <= 48u8 ==> ((((count | 0u8 | 0u8) & 0x3Fu8) == count)
        && (((count | 0u8 | 0u8) & 0x40u8) == 0u8)
        && (((count | 0u8 | 0u8) & 0x80u8) == 0u8))) by (bit_vector);
    assert(1u8 <= count <= 48u8 ==> ((((count | 0x40u8 | 0u8) & 0x3Fu8) == count)
        && (((count | 0x40u8 | 0u8) & 0x40u8) != 0u8)
        && (((count | 0x40u8 | 0u8) & 0x80u8) == 0u8))) by (bit_vector);
    assert(1u8 <= count <= 48u8 ==> ((((count | 0u8 | 0x80u8) & 0x3Fu8) == count)
        && (((count | 0u8 | 0x80u8) & 0x40u8) == 0u8)
        && (((count | 0u8 | 0x80u8) & 0x80u8) != 0u8))) by (bit_vector);
    assert(1u8 <= count <= 48u8 ==> ((((count | 0x40u8 | 0x80u8) & 0x3Fu8) == count)
        && (((count | 0x40u8 | 0x80u8) & 0x40u8) != 0u8)
        && (((count | 0x40u8 | 0x80u8) & 0x80u8) != 0u8))) by (bit_vector);
    assert(1u8 <= count <= 48u8 ==> ((count | 0u8) == (count | 0u8 | 0u8))) by (bit_vector);
    assert(1u8 <= count <= 48u8 ==> ((count | 0x40u8) == (count | 0x40u8 | 0u8))) by (bit_vector);
}

/// Round-trip theorem 1: Code 0 (single frame, unpadded).
pub proof fn proof_roundtrip_code0(data: Seq<u8>, toc: u8, len0: int)
    requires
        0 <= len0 <= 1275,
        1 + len0 <= data.len(),
        data[0] == (toc & 0xFCu8),
    ensures
        match spec_parse_packet_framing(data, 1 + len0) {
            Some(p) => {
                (p.toc & 0xFCu8) == (toc & 0xFCu8)
                    && p.frame_count == 1
                    && p.frame_sizes == seq![len0]
                    && p.payload_offset == 1
                    && p.padding_len == 0
            }
            None => false,
        },
{
    lemma_toc_and_code3_header_bits(toc, 1u8, false, false);
}

/// Round-trip theorem 2: Code 1 (two equal-length frames, unpadded).
pub proof fn proof_roundtrip_code1(data: Seq<u8>, toc: u8, len0: int)
    requires
        0 <= len0 <= 1275,
        1 + 2 * len0 <= data.len(),
        data[0] == ((toc & 0xFCu8) | 0x01u8),
    ensures
        match spec_parse_packet_framing(data, 1 + 2 * len0) {
            Some(p) => {
                (p.toc & 0xFCu8) == (toc & 0xFCu8)
                    && p.frame_count == 2
                    && p.frame_sizes == seq![len0, len0]
                    && p.payload_offset == 1
                    && p.padding_len == 0
            }
            None => false,
        },
{
    lemma_toc_and_code3_header_bits(toc, 2u8, false, false);
}

/// Round-trip theorem 3: Code 2 (two unequal-length frames, unpadded).
pub proof fn proof_roundtrip_code2(data: Seq<u8>, toc: u8, len0: int, len1: int)
    requires
        0 <= len0 <= 1275,
        0 <= len1 <= 1275,
        1 + spec_encode_size_len(len0) + len0 + len1 <= data.len(),
        data[0] == ((toc & 0xFCu8) | 0x02u8),
        len0 < 252 ==> data[1] == len0 as u8,
        len0 >= 252 ==> (
            data[1] == (252 + (len0 % 4)) as u8
                && data[2] == ((len0 - (252 + (len0 % 4))) / 4) as u8
        ),
    ensures
        match spec_parse_packet_framing(data, 1 + spec_encode_size_len(len0) + len0 + len1) {
            Some(p) => {
                (p.toc & 0xFCu8) == (toc & 0xFCu8)
                    && p.frame_count == 2
                    && p.frame_sizes == seq![len0, len1]
                    && p.payload_offset == 1 + spec_encode_size_len(len0)
                    && p.padding_len == 0
            }
            None => false,
        },
{
    lemma_toc_and_code3_header_bits(toc, 2u8, false, false);
    proof_encode_parse_size_bijection(data, 1, spec_encode_size_len(len0) + len0 + len1, len0);
}

/// Round-trip theorem 4: Code 3 CBR (`1 <= M <= 48`) with arbitrary padding `pad_amount >= 0`.
pub proof fn proof_roundtrip_code3_cbr_and_pad(
    data: Seq<u8>,
    toc: u8,
    count: int,
    frame_len: int,
    pad_amount: int,
)
    requires
        1 <= count <= 48,
        0 <= frame_len <= 1275,
        0 <= pad_amount,
        2 + count * frame_len + pad_amount <= data.len(),
        data[0] == ((toc & 0xFCu8) | 0x03u8),
        data[1] == ((count as u8) | (if pad_amount > 0 { 0x40u8 } else { 0u8 })),
        pad_amount > 0 ==> ({
            let nb_255s = (pad_amount - 1) / 255;
            let last_b = (pad_amount - 255 * nb_255s - 1) as u8;
            (forall|k: int| 0 <= k < nb_255s ==> (#[trigger] data[2 + k]) == 255u8)
                && data[2 + nb_255s] == last_b
        }),
    ensures
        match spec_parse_packet_framing(data, 2 + count * frame_len + pad_amount) {
            Some(p) => {
                (p.toc & 0xFCu8) == (toc & 0xFCu8)
                    && p.frame_count == count
                    && p.frame_sizes.len() == count
                    && (forall|j: int| 0 <= j < count ==> (#[trigger] p.frame_sizes[j]) == frame_len)
                    && p.payload_offset == 2 + spec_padding_header_bytes(pad_amount)
                    && p.padding_len == spec_padding_payload_bytes(pad_amount)
            }
            None => false,
        },
{
    lemma_toc_and_code3_header_bits(toc, count as u8, pad_amount > 0, false);
    let ch1: u8 = data[1];
    assert((ch1 | 0u8) == ch1) by (bit_vector);
    let total_len = 2 + count * frame_len + pad_amount;
    assert(count * frame_len >= 0) by (nonlinear_arith)
        requires 1 <= count && 0 <= frame_len;
    if pad_amount > 0 {
        let nb_255s = (pad_amount - 1) / 255;
        let last_b = (pad_amount - 255 * nb_255s - 1) as u8;
        assert(0 <= nb_255s);
        assert(last_b <= 254u8);
        assert(nb_255s + 1 == spec_padding_header_bytes(pad_amount));
        assert(254 * nb_255s + last_b as int == pad_amount - (nb_255s + 1));
        assert(254 * nb_255s + last_b as int == spec_padding_payload_bytes(pad_amount));
        proof_padding_lacing_roundtrip(data, 2, total_len - 2, nb_255s, last_b);
    } else {
        assert(spec_padding_header_bytes(0) == 0);
        assert(spec_padding_payload_bytes(0) == 0);
    }
    assert(total_len - 2 - spec_padding_header_bytes(pad_amount) - spec_padding_payload_bytes(pad_amount)
        == count * frame_len);
    assert((count * frame_len) / count == frame_len) by (nonlinear_arith)
        requires 1 <= count && 0 <= frame_len;
    assert(frame_len * count == count * frame_len) by (nonlinear_arith);
}

/// Predicate asserting that `data[pos..]` encodes the RFC 6716 size header for `sz`.
pub open spec fn spec_size_encoded_at(data: Seq<u8>, pos: int, sz: int) -> bool {
    0 <= sz <= 1275
        && 0 <= pos
        && pos + spec_encode_size_len(sz) <= data.len()
        && (sz < 252 ==> data[pos] == sz as u8)
        && (sz >= 252 ==> (
            data[pos] == (252 + (sz % 4)) as u8
                && data[pos + 1] == ((sz - (252 + (sz % 4))) / 4) as u8
        ))
}

/// Inductive helper: `count` consecutively encoded VBR size headers decode back identically.
pub proof fn lemma_vbr_sizes_roundtrip(
    data: Seq<u8>,
    pos: int,
    rem: int,
    lens: Seq<int>,
    start: int,
    count: int,
)
    requires
        0 <= start,
        0 <= count,
        start + count <= lens.len(),
        0 <= pos,
        pos + spec_sum_size_hdrs(lens.subrange(start, start + count), count) <= data.len(),
        rem >= spec_sum_size_hdrs(lens.subrange(start, start + count), count)
            + spec_sum_ints(lens.subrange(start, start + count), count),
        forall|i: int|
            0 <= i < count ==> (
                0 <= (#[trigger] lens[start + i]) <= 1275
                    && spec_size_encoded_at(
                        data,
                        pos + spec_sum_size_hdrs(lens.subrange(start, start + count), i),
                        lens[start + i],
                    )
            ),
    ensures
        spec_parse_vbr_sizes(data, pos, rem, count) == Some((
            spec_sum_size_hdrs(lens.subrange(start, start + count), count),
            lens.subrange(start, start + count),
            spec_sum_ints(lens.subrange(start, start + count), count),
        )),
    decreases count,
{
    let sub = lens.subrange(start, start + count);
    if count == 0 {
        assert(sub =~= Seq::<int>::empty());
    } else {
        let s0 = lens[start];
        let sb0 = spec_encode_size_len(s0);
        assert(sub[0] == s0);
        let tail = lens.subrange(start + 1, start + count);
        assert forall|i: int| 0 <= i < count - 1 implies (#[trigger] tail[i]) >= 0 by {
            assert(0 <= i + 1 && i + 1 < count);
            assert(lens[start + (i + 1)] >= 0);
            assert(tail[i] == lens[start + (i + 1)]);
        }
        lemma_sum_split_head(sub, tail, count);
        lemma_hdr_split_head(sub, tail, count);
        lemma_sum_nonneg_tail(tail, count - 1);
        lemma_hdr_nonneg_tail(tail, count - 1);

        assert(lens[start + 0] == s0);
        assert(spec_sum_size_hdrs(sub, 0) == 0);
        assert(spec_size_encoded_at(data, pos, s0));
        proof_encode_parse_size_bijection(data, pos, rem, s0);

        assert forall|i: int| 0 <= i < count - 1 implies (
            0 <= (#[trigger] lens[(start + 1) + i]) <= 1275
                && spec_size_encoded_at(
                    data,
                    (pos + sb0) + spec_sum_size_hdrs(tail, i),
                    lens[(start + 1) + i],
                )
        ) by {
            assert(0 <= i + 1 && i + 1 < count);
            assert(lens[start + (i + 1)] == lens[(start + 1) + i]);
            lemma_hdr_split_prefix(sub, tail, i + 1);
            assert((pos + sb0) + spec_sum_size_hdrs(tail, i)
                == pos + spec_sum_size_hdrs(sub, i + 1));
        }

        lemma_vbr_sizes_roundtrip(data, pos + sb0, rem - sb0, lens, start + 1, count - 1);
        assert(seq![s0].add(tail) =~= sub);
    }
}

pub proof fn lemma_sum_nonneg_tail(s: Seq<int>, n: int)
    requires
        0 <= n <= s.len(),
        forall|i: int| 0 <= i < n ==> (#[trigger] s[i]) >= 0,
    ensures
        spec_sum_ints(s, n) >= 0,
    decreases n,
{
    if n > 0 {
        lemma_sum_nonneg_tail(s, n - 1);
    }
}

pub proof fn lemma_hdr_nonneg_tail(s: Seq<int>, n: int)
    requires
        0 <= n <= s.len(),
    ensures
        spec_sum_size_hdrs(s, n) >= n,
    decreases n,
{
    if n > 0 {
        lemma_hdr_nonneg_tail(s, n - 1);
    }
}

pub proof fn lemma_sum_split_head(sub: Seq<int>, tail: Seq<int>, count: int)
    requires
        1 <= count,
        sub.len() == count,
        tail.len() == count - 1,
        forall|i: int| 0 <= i < count - 1 ==> (#[trigger] tail[i]) == sub[i + 1],
    ensures
        spec_sum_ints(sub, count) == sub[0] + spec_sum_ints(tail, count - 1),
    decreases count,
{
    if count == 1 {
        assert(spec_sum_ints(sub, 0) == 0);
        assert(spec_sum_ints(tail, 0) == 0);
    } else {
        let sub_p = sub.subrange(0, count - 1);
        let tail_p = tail.subrange(0, count - 2);
        assert forall|i: int| 0 <= i < count - 2 implies (#[trigger] tail_p[i]) == sub_p[i + 1] by {
            assert(tail[i] == sub[i + 1]);
        }
        lemma_sum_split_head(sub_p, tail_p, count - 1);
        lemma_sum_eq_prefix(sub, sub_p, count - 1);
        lemma_sum_eq_prefix(tail, tail_p, count - 2);
        assert(tail[count - 2] == sub[count - 1]);
    }
}

pub proof fn lemma_sum_eq_prefix(a: Seq<int>, b: Seq<int>, n: int)
    requires
        0 <= n <= a.len(),
        n <= b.len(),
        forall|i: int| 0 <= i < n ==> a[i] == b[i],
    ensures
        spec_sum_ints(a, n) == spec_sum_ints(b, n),
    decreases n,
{
    if n > 0 {
        lemma_sum_eq_prefix(a, b, n - 1);
    }
}

pub proof fn lemma_hdr_eq_prefix(a: Seq<int>, b: Seq<int>, n: int)
    requires
        0 <= n <= a.len(),
        n <= b.len(),
        forall|i: int| 0 <= i < n ==> a[i] == b[i],
    ensures
        spec_sum_size_hdrs(a, n) == spec_sum_size_hdrs(b, n),
    decreases n,
{
    if n > 0 {
        lemma_hdr_eq_prefix(a, b, n - 1);
    }
}

pub proof fn lemma_hdr_split_prefix(sub: Seq<int>, tail: Seq<int>, k: int)
    requires
        1 <= k <= sub.len(),
        tail.len() >= k - 1,
        forall|i: int| 0 <= i < k - 1 ==> (#[trigger] tail[i]) == sub[i + 1],
    ensures
        spec_sum_size_hdrs(sub, k) == spec_encode_size_len(sub[0]) + spec_sum_size_hdrs(tail, k - 1),
    decreases k,
{
    if k == 1 {
        assert(spec_sum_size_hdrs(sub, 0) == 0);
        assert(spec_sum_size_hdrs(tail, 0) == 0);
    } else {
        lemma_hdr_split_prefix(sub, tail, k - 1);
        assert(tail[k - 2] == sub[k - 1]);
    }
}

pub proof fn lemma_hdr_split_head(sub: Seq<int>, tail: Seq<int>, count: int)
    requires
        1 <= count,
        sub.len() == count,
        tail.len() == count - 1,
        forall|i: int| 0 <= i < count - 1 ==> (#[trigger] tail[i]) == sub[i + 1],
    ensures
        spec_sum_size_hdrs(sub, count)
            == spec_encode_size_len(sub[0]) + spec_sum_size_hdrs(tail, count - 1),
{
    lemma_hdr_split_prefix(sub, tail, count);
}

/// Helper for Code-3 padding lacing precondition without inline `if` in quantifier patterns.
pub open spec fn spec_code3_pad_header_valid(data: Seq<u8>, pad_amount: int) -> bool {
    pad_amount == 0 || ({
        let nb_255s = (pad_amount - 1) / 255;
        let last_b = (pad_amount - 255 * nb_255s - 1) as u8;
        (forall|k: int| 0 <= k < nb_255s ==> (#[trigger] data[2 + k]) == 255u8)
            && data[2 + nb_255s] == last_b
    })
}

/// Minimal unpadded header byte count for `count` equal-length frames.
pub open spec fn spec_unpad_cbr_hdr(count: int) -> int {
    if count <= 2 { 1 } else { 2 }
}

/// Round-trip theorem 5: Code 3 VBR (`2 <= M <= 48`) with arbitrary padding `pad_amount >= 0`.
pub proof fn proof_roundtrip_code3_vbr_and_pad(
    data: Seq<u8>,
    toc: u8,
    frame_lens: Seq<int>,
    pad_amount: int,
)
    requires
        2 <= frame_lens.len() <= 48,
        0 <= pad_amount,
        forall|i: int| 0 <= i < frame_lens.len() ==> 0 <= (#[trigger] frame_lens[i]) <= 1275,
        2 + spec_sum_size_hdrs(frame_lens.subrange(0, frame_lens.len() - 1), frame_lens.len() - 1)
            + spec_sum_ints(frame_lens, frame_lens.len() as int)
            + pad_amount <= data.len(),
        data.len() >= 2,
        data[0] == ((toc & 0xFCu8) | 0x03u8),
        data[1] == ((frame_lens.len() as u8) | (if pad_amount > 0 { 0x40u8 } else { 0u8 }) | 0x80u8),
        spec_code3_pad_header_valid(data, pad_amount),
        forall|i: int|
            0 <= i < frame_lens.len() - 1 ==> spec_size_encoded_at(
                data,
                2 + spec_padding_header_bytes(pad_amount)
                    + spec_sum_size_hdrs(frame_lens.subrange(0, frame_lens.len() - 1), i),
                #[trigger] frame_lens[i],
            ),
    ensures
        ({
            let m = frame_lens.len() as int;
            let pad_hdr = spec_padding_header_bytes(pad_amount);
            let vbr_hdr = spec_sum_size_hdrs(frame_lens.subrange(0, m - 1), m - 1);
            let payload_total = spec_sum_ints(frame_lens, m);
            let total_len = 2 + vbr_hdr + payload_total + pad_amount;
            match spec_parse_packet_framing(data, total_len) {
                Some(p) => {
                    (p.toc & 0xFCu8) == (toc & 0xFCu8)
                        && p.frame_count == m
                        && p.frame_sizes =~= frame_lens
                        && p.payload_offset == 2 + pad_hdr + vbr_hdr
                        && p.padding_len == spec_padding_payload_bytes(pad_amount)
                }
                None => false,
            }
        }),
{
    let m = frame_lens.len() as int;
    let prefix = frame_lens.subrange(0, m - 1);
    let pad_hdr = spec_padding_header_bytes(pad_amount);
    let pad_bytes = spec_padding_payload_bytes(pad_amount);
    let vbr_hdr = spec_sum_size_hdrs(prefix, m - 1);
    let payload_total = spec_sum_ints(frame_lens, m);
    let total_len = 2 + vbr_hdr + payload_total + pad_amount;

    lemma_toc_and_code3_header_bits(toc, m as u8, pad_amount > 0, true);
    lemma_sum_eq_prefix(frame_lens, prefix, m - 1);
    assert(payload_total == spec_sum_ints(prefix, m - 1) + frame_lens[m - 1]);
    assert forall|i: int| 0 <= i < m - 1 implies (#[trigger] prefix[i]) >= 0 by {
        assert(frame_lens[i] >= 0);
    }
    lemma_sum_nonneg_tail(prefix, m - 1);
    lemma_hdr_nonneg_tail(prefix, m - 1);

    if pad_amount > 0 {
        let nb_255s = (pad_amount - 1) / 255;
        let last_b = (pad_amount - 255 * nb_255s - 1) as u8;
        assert(nb_255s + 1 == pad_hdr);
        assert(254 * nb_255s + last_b as int == pad_amount - (nb_255s + 1));
        assert(254 * nb_255s + last_b as int == pad_bytes);
        proof_padding_lacing_roundtrip(data, 2, total_len - 2, nb_255s, last_b);
    } else {
        assert(pad_hdr == 0 && pad_bytes == 0);
    }

    let rem_after_pad = total_len - 2 - pad_hdr - pad_bytes;
    assert(rem_after_pad == vbr_hdr + payload_total);
    assert forall|i: int| 0 <= i < m - 1 implies (
        0 <= (#[trigger] frame_lens[0 + i]) <= 1275
            && spec_size_encoded_at(
                data,
                (2 + pad_hdr) + spec_sum_size_hdrs(frame_lens.subrange(0, m - 1), i),
                frame_lens[0 + i],
            )
    ) by {
        assert(frame_lens[0 + i] == frame_lens[i]);
    }
    lemma_vbr_sizes_roundtrip(data, 2 + pad_hdr, rem_after_pad, frame_lens, 0, m - 1);
    assert(prefix.push(frame_lens[m - 1]) =~= frame_lens);
}

/// Round-trip theorem 6: Lossless `pad` -> `parse` -> `unpad` preservation for Code-3 padded packets
/// unpadded back to minimal Code 0 (1 frame), Code 1 (2 equal frames), or Code 3 CBR (`>= 3`).
pub proof fn proof_pad_unpad_lossless_roundtrip(
    padded: Seq<u8>,
    unpadded: Seq<u8>,
    toc: u8,
    count: int,
    frame_len: int,
    pad_amount: int,
)
    requires
        1 <= count <= 48,
        0 <= frame_len <= 1275,
        0 <= pad_amount,
        2 + count * frame_len + pad_amount <= padded.len(),
        padded[0] == ((toc & 0xFCu8) | 0x03u8),
        padded[1] == ((count as u8) | (if pad_amount > 0 { 0x40u8 } else { 0u8 })),
        spec_code3_pad_header_valid(padded, pad_amount),
        spec_unpad_cbr_hdr(count) + count * frame_len <= unpadded.len(),
        count == 1 ==> unpadded[0] == (toc & 0xFCu8),
        count == 2 ==> unpadded[0] == ((toc & 0xFCu8) | 0x01u8),
        count >= 3 ==> (unpadded[0] == ((toc & 0xFCu8) | 0x03u8) && unpadded[1] == count as u8),
        forall|k: int|
            0 <= k < count * frame_len ==> (#[trigger] unpadded[spec_unpad_cbr_hdr(count) + k])
                == padded[2 + spec_padding_header_bytes(pad_amount) + k],
    ensures
        ({
            let padded_len: int = 2 + count * frame_len + pad_amount;
            let unpad_len: int = spec_unpad_cbr_hdr(count) + count * frame_len;
            match (
                spec_parse_packet_framing(padded, padded_len),
                spec_parse_packet_framing(unpadded, unpad_len),
            ) {
                (Some(p_pad), Some(p_unpad)) => {
                    1 <= unpad_len <= padded_len
                        && (p_unpad.toc & 0xFCu8) == (p_pad.toc & 0xFCu8)
                        && p_unpad.frame_count == p_pad.frame_count
                        && p_unpad.frame_sizes =~= p_pad.frame_sizes
                        && p_unpad.padding_len == 0
                        && (forall|k: int|
                            0 <= k < count * frame_len ==> (#[trigger] unpadded[p_unpad.payload_offset + k])
                                == padded[p_pad.payload_offset + k])
                }
                _ => false,
            }
        }),
{
    assert(count * frame_len >= 0) by (nonlinear_arith)
        requires 1 <= count && 0 <= frame_len;
    proof_roundtrip_code3_cbr_and_pad(padded, toc, count, frame_len, pad_amount);
    if count == 1 {
        proof_roundtrip_code0(unpadded, toc, frame_len);
    } else if count == 2 {
        proof_roundtrip_code1(unpadded, toc, frame_len);
    } else {
        let c_u8: u8 = count as u8;
        assert((c_u8 | 0u8) == c_u8) by (bit_vector);
        proof_roundtrip_code3_cbr_and_pad(unpadded, toc, count, frame_len, 0);
    }
}

} // verus!

/// Encodes an RFC 6716 frame size (`0..=1275`) into `out[0..written]`, returning `written in {1, 2}`.
#[cfg_attr(verus_keep_ghost, verus_spec(written =>
    requires
        size <= MAX_FRAME_BYTES,
        old(out)@.len() >= spec_encode_size_len(size as int),
    ensures
        final(out)@.len() == old(out)@.len(),
        written as int == spec_encode_size_len(size as int),
        written == 1 ==> (final(out)@[0] as usize == size && size < 252),
        written == 2 ==> (
            final(out)@[0] >= 252u8
                && 4 * (final(out)@[1] as usize) + (final(out)@[0] as usize) == size
                && size >= 252
        ),
        forall|j: int| written as int <= j < old(out)@.len() ==> (#[trigger] final(out)@[j]) == old(out)@[j],
))]
pub fn encode_size_verified(size: usize, out: &mut [u8]) -> usize {
    let out_len: usize = out.len();
    if size < 252 {
        if out_len >= 1 {
            out[0] = size as u8;
        }
        1
    } else {
        proof! {
            lemma_encode_size_bits(size);
        }
        let low_usize: usize = 252usize + (size % 4usize);
        let high_usize: usize = (size - low_usize) / 4usize;
        let low: u8 = low_usize as u8;
        let high: u8 = high_usize as u8;
        if out_len >= 2 {
            out[0] = low;
            out[1] = high;
        }
        2
    }
}

/// Total RFC 6716 frame size parser matching `encode_size_verified` bijectively on `0..=1275`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        match res {
            Some((sb, sz)) => {
                spec_parse_size(data@, 0, data@.len() as int) == Some((sb as int, sz as int))
                    && (sb == 1 || sb == 2)
                    && sz <= MAX_FRAME_BYTES
            }
            None => spec_parse_size(data@, 0, data@.len() as int).is_none(),
        },
))]
pub fn parse_size_verified(data: &[u8]) -> Option<(usize, usize)> {
    let data_len: usize = data.len();
    if data_len == 0 {
        return None;
    }
    let b0: u8 = data[0];
    if b0 < 252u8 {
        Some((1, b0 as usize))
    } else {
        if data_len < 2 {
            return None;
        }
        let b1: u8 = data[1];
        Some((2, 4 * (b1 as usize) + (b0 as usize)))
    }
}

/// Validates repacketizer `cat` TOC compatibility, frame count (`<= 48`),
/// and total duration (`<= 960` samples @ 8 kHz = `<= 5760` samples @ 48 kHz = 120 ms).
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        existing_nb_frames <= MAX_FRAMES_PER_PACKET,
        existing_nb_frames > 0 ==> (
            20 <= existing_framesize_8k
                && existing_framesize_8k <= 480
                && existing_nb_frames * existing_framesize_8k <= MAX_SAMPLES_8K
        ),
        20 <= new_framesize_8k <= 480,
    ensures
        match res {
            Some((toc, fs8k, total_frames)) => {
                (existing_nb_frames > 0 ==> (existing_toc & 0xFCu8) == (new_toc & 0xFCu8))
                    && toc == (if existing_nb_frames == 0 { new_toc } else { existing_toc })
                    && fs8k == (if existing_nb_frames == 0 { new_framesize_8k } else { existing_framesize_8k })
                    && 1 <= new_nb_frames <= MAX_FRAMES_PER_PACKET
                    && total_frames == existing_nb_frames + new_nb_frames
                    && total_frames <= MAX_FRAMES_PER_PACKET
                    && 20 <= fs8k <= 480
                    && total_frames * fs8k <= MAX_SAMPLES_8K
                    && total_frames * (fs8k * 6) <= MAX_SAMPLES_48K
            }
            None => !(
                (existing_nb_frames == 0 || (existing_toc & 0xFCu8) == (new_toc & 0xFCu8))
                    && 1 <= new_nb_frames
                    && new_nb_frames <= MAX_FRAMES_PER_PACKET
                    && existing_nb_frames + new_nb_frames <= MAX_FRAMES_PER_PACKET
                    && (existing_nb_frames + new_nb_frames)
                        * (if existing_nb_frames == 0 {
                            new_framesize_8k
                        } else {
                            existing_framesize_8k
                        }) <= MAX_SAMPLES_8K
            ),
        },
))]
pub fn validate_cat_state(
    existing_nb_frames: usize,
    existing_toc: u8,
    existing_framesize_8k: usize,
    new_toc: u8,
    new_nb_frames: usize,
    new_framesize_8k: usize,
) -> Option<(u8, usize, usize)> {
    let toc: u8;
    let fs8k: usize;
    if existing_nb_frames == 0 {
        toc = new_toc;
        fs8k = new_framesize_8k;
    } else {
        if (existing_toc & 0xFCu8) != (new_toc & 0xFCu8) {
            return None;
        }
        toc = existing_toc;
        fs8k = existing_framesize_8k;
    }

    if new_nb_frames == 0 || new_nb_frames > MAX_FRAMES_PER_PACKET {
        return None;
    }
    let total_frames: usize = existing_nb_frames + new_nb_frames;
    if total_frames > MAX_FRAMES_PER_PACKET {
        return None;
    }
    proof! {
        assert((total_frames as int) * (fs8k as int) <= 48 * 480) by (nonlinear_arith)
            requires 1 <= (total_frames as int) <= 48 && 20 <= (fs8k as int) <= 480;
    }
    if total_frames * fs8k > MAX_SAMPLES_8K {
        return None;
    }
    proof! {
        assert((total_frames as int) * ((fs8k as int) * 6) <= 5760) by (nonlinear_arith)
            requires (total_frames as int) * (fs8k as int) <= 960;
    }
    Some((toc, fs8k, total_frames))
}

/// Validates `opus_repacketizer_out_range_impl` range and buffer arguments.
#[cfg_attr(verus_keep_ghost, verus_spec(ok =>
    ensures
        ok <==> (begin < end && end <= nb_frames && maxlen <= buf_len),
))]
pub fn validate_out_range_args(
    begin: usize,
    end: usize,
    nb_frames: usize,
    maxlen: usize,
    buf_len: usize,
) -> bool {
    begin < end && end <= nb_frames && maxlen <= buf_len
}

/// Computes Code-3 padding lacing layout:
/// `(pad_amount, nb_255s, last_pad_byte, ones_begin, ones_end, new_tot_size)`.
///
/// Proves RFC 6716 Section 3.2.5 exact byte accounting and the 254-byte extension
/// lacing tightness identity when `!pad && ext_len > 0`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        base_tot_size <= maxlen,
        ext_count == 0 ==> ext_len == 0,
        ext_len <= maxlen - base_tot_size,
    ensures
        match res {
            Some((pad_amount, nb_255s, last_pad_byte, ones_begin, ones_end, new_tot_size)) => {
                new_tot_size == base_tot_size + pad_amount
                    && new_tot_size <= maxlen
                    && (pad ==> new_tot_size == maxlen)
                    && (pad_amount == 0 ==> (
                        nb_255s == 0
                            && last_pad_byte == 0u8
                            && ext_len == 0
                            && ones_begin == 0
                            && ones_end == 0
                    ))
                    && (pad_amount > 0 ==> (
                        nb_255s == (pad_amount - 1) / 255
                            && last_pad_byte <= 254u8
                            && 254 * nb_255s + (last_pad_byte as usize) == pad_amount - (nb_255s + 1)
                            && ones_begin == base_tot_size + nb_255s + 1
                            && ones_end == base_tot_size + pad_amount - ext_len
                            && ones_begin <= ones_end
                            && ones_end + ext_len == new_tot_size
                    ))
                    && (!pad && ext_count > 0 ==> pad_amount > 0)
                    && (!pad && ext_len > 0 ==> (
                        pad_amount > 0
                            && 254 * nb_255s + (last_pad_byte as usize) == ext_len
                            && ones_begin == ones_end
                    ))
            }
            None => {
                (pad && base_tot_size < maxlen
                    && spec_padding_header_bytes((maxlen - base_tot_size) as int)
                        + (ext_len as int)
                        > (maxlen - base_tot_size) as int)
                    || (!pad && ext_count > 0
                        && (ext_len as int)
                            + (if ext_len == 0 {
                                1int
                            } else {
                                ((ext_len as int) - 1) / 254 + 1
                            })
                            > (maxlen - base_tot_size) as int)
            }
        },
))]
pub fn compute_code3_padding_layout(
    base_tot_size: usize,
    maxlen: usize,
    pad: bool,
    ext_count: usize,
    ext_len: usize,
) -> Option<(usize, usize, u8, usize, usize, usize)> {
    let available: usize = maxlen - base_tot_size;
    let pad_amount: usize = if pad && base_tot_size < maxlen {
        available
    } else if !pad && ext_count > 0 {
        let lacing_overhead: usize = if ext_len == 0 {
            1
        } else {
            (ext_len - 1) / 254 + 1
        };
        if ext_len > usize::MAX - lacing_overhead {
            return None;
        }
        let needed: usize = ext_len + lacing_overhead;
        if needed > available {
            return None;
        }
        needed
    } else {
        0
    };

    if pad_amount == 0 {
        return Some((0, 0, 0u8, 0, 0, base_tot_size));
    }

    let nb_255s: usize = (pad_amount - 1) / 255;
    let pad_hdr_len: usize = nb_255s + 1;
    proof! {
        if !pad && ext_count > 0 {
            if ext_len == 0 {
                assert(pad_amount == 1);
                assert(nb_255s == 0);
                assert(pad_hdr_len == 1);
                assert(pad_hdr_len + ext_len <= pad_amount);
            } else {
                let a: int = (ext_len as int - 1) / 254;
                let b: int = (ext_len as int - 1) % 254 + 1;
                assert(1 <= b <= 254);
                assert(ext_len as int == 254 * a + b);
                assert(pad_amount as int == 255 * a + b + 1);
                assert((pad_amount as int - 1) == 255 * a + b);
                assert(nb_255s as int == a);
                assert(pad_hdr_len as int == a + 1);
                assert(pad_hdr_len as int + ext_len as int == pad_amount as int);
            }
        }
    }
    if pad_hdr_len > available || ext_len > available - pad_hdr_len {
        return None;
    }
    if pad_hdr_len + ext_len > pad_amount {
        return None;
    }

    let last_pad_byte: u8 = ((pad_amount - 1) % 255) as u8;
    let ones_begin: usize = base_tot_size + pad_hdr_len;
    let ones_end: usize = base_tot_size + (pad_amount - ext_len);
    let new_tot_size: usize = base_tot_size + pad_amount;

    proof! {
        assert((pad_amount - 1) == 255 * nb_255s + (last_pad_byte as int));
        assert(254 * nb_255s + (last_pad_byte as int) == pad_amount - (nb_255s + 1));
        if !pad && ext_len > 0 {
            let a: int = (ext_len as int - 1) / 254;
            let b: int = (ext_len as int - 1) % 254 + 1;
            assert(1 <= b <= 254);
            assert(ext_len as int == 254 * a + b);
            assert(pad_amount as int == 255 * a + b + 1);
            assert((pad_amount as int - 1) == 255 * a + b);
            assert(nb_255s as int == a);
            assert(last_pad_byte as int == b);
            assert(254 * (nb_255s as int) + (last_pad_byte as int) == ext_len as int);
        }
    }

    Some((pad_amount, nb_255s, last_pad_byte, ones_begin, ones_end, new_tot_size))
}

/// Writes Code-3 padding lacing bytes (`nb_255s` bytes of `255` + `last_pad_byte`) at `out[pos..]`.
#[cfg_attr(verus_keep_ghost, verus_spec(new_pos =>
    requires
        last_pad_byte <= 254u8,
        pos + nb_255s + 1 <= old(out)@.len(),
    ensures
        final(out)@.len() == old(out)@.len(),
        new_pos == pos + nb_255s + 1,
        forall|k: int| 0 <= k < nb_255s as int ==> (#[trigger] final(out)@[pos as int + k]) == 255u8,
        final(out)@[pos as int + nb_255s as int] == last_pad_byte,
        forall|j: int| 0 <= j < pos as int ==> (#[trigger] final(out)@[j]) == old(out)@[j],
        forall|j: int| new_pos as int <= j < old(out)@.len() ==> (#[trigger] final(out)@[j]) == old(out)@[j],
))]
pub fn write_code3_padding_header(
    out: &mut [u8],
    pos: usize,
    nb_255s: usize,
    last_pad_byte: u8,
) -> usize {
    let out_len: usize = out.len();
    let mut i: usize = 0;
    verus_while! {
        while (i < nb_255s && pos + i < out_len)
        spec [
            invariant
                out_len == out@.len(),
                out_len == old(out)@.len(),
                pos + nb_255s + 1 <= out_len,
                0 <= i <= nb_255s,
                forall|k: int| 0 <= k < i as int ==> (#[trigger] out@[pos as int + k]) == 255u8,
                forall|j: int| 0 <= j < pos as int ==> (#[trigger] out@[j]) == old(out)@[j],
                forall|j: int| (pos + nb_255s + 1) as int <= j < out_len ==> (#[trigger] out@[j]) == old(out)@[j],
            decreases nb_255s - i,
        ]
        {
            out[pos + i] = 255u8;
            i = i + 1;
        }
    }
    let tail_idx: usize = pos + nb_255s;
    if tail_idx < out_len {
        out[tail_idx] = last_pad_byte;
    }
    tail_idx + 1
}

/// Validates `opus_packet_pad` / `opus_multistream_packet_pad` arguments, returning `new_len - len`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        match res {
            Some(delta) => 1 <= len && len <= new_len && new_len <= buf_len && delta == new_len - len,
            None => !(1 <= len && len <= new_len && new_len <= buf_len),
        },
))]
pub fn validate_pad_args(len: usize, new_len: usize, buf_len: usize) -> Option<usize> {
    if len < 1 || len > buf_len || len > new_len || new_len > buf_len {
        return None;
    }
    Some(new_len - len)
}

/// Advances the cursor across self-delimited streams in `opus_multistream_packet_pad`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        offset + remaining == total_len,
    ensures
        match res {
            Some((new_off, new_rem)) => {
                packet_offset <= remaining
                    && new_off == offset + packet_offset
                    && new_rem == remaining - packet_offset
                    && new_off + new_rem == total_len
            }
            None => packet_offset > remaining,
        },
))]
pub fn advance_multistream_offset(
    offset: usize,
    remaining: usize,
    packet_offset: usize,
    total_len: usize,
) -> Option<(usize, usize)> {
    let _ = total_len;
    if packet_offset > remaining {
        return None;
    }
    Some((offset + packet_offset, remaining - packet_offset))
}

/// Advances in-place destination and source cursors in `opus_multistream_packet_unpad`,
/// proving the non-overlap invariant `new_dst <= new_off <= total_len`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        dst_len <= offset,
        offset + packet_offset <= total_len,
    ensures
        match res {
            Some((new_dst, new_off, new_rem)) => {
                out_len <= packet_offset
                    && new_dst == dst_len + out_len
                    && new_off == offset + packet_offset
                    && new_rem == total_len - new_off
                    && new_dst <= new_off
                    && new_off + new_rem == total_len
            }
            None => out_len > packet_offset,
        },
))]
pub fn advance_multistream_unpad_dst(
    dst_len: usize,
    out_len: usize,
    offset: usize,
    packet_offset: usize,
    total_len: usize,
) -> Option<(usize, usize, usize)> {
    if out_len > packet_offset {
        return None;
    }
    let new_dst: usize = dst_len + out_len;
    let new_off: usize = offset + packet_offset;
    let new_rem: usize = total_len - new_off;
    Some((new_dst, new_off, new_rem))
}
