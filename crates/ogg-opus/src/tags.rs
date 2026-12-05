//! RFC 7845 §5.2 `OpusTags` parser, serializer, strict RFC 3629 UTF-8 validator,
//! R128 gain parser, diagnostic inspector, and Verus Q1 proofs
//! (Theorem 2: overflow-free anti-OOM parsing and framing round-trip bijection).

use crate::head::{copy_range_to_vec, read_u32_le};
use crate::OggOpusError;

#[cfg(verus_keep_ghost)]
use crate::head::{lemma_u32_le_bytes_inverse, lemma_u32_le_roundtrip, spec_u32_from_le, spec_u32_le_bytes};
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// RFC 7845 §5.2 comment header magic signature (`"OpusTags"`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const OPUS_TAGS_MAGIC: [u8; 8] = *b"OpusTags";

/// Verified byte-level representation of an RFC 7845 §5.2 `OpusTags` packet.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawOpusTags {
    pub vendor: Vec<u8>,
    pub comments: Vec<Vec<u8>>,
    pub binary_suffix: Option<Vec<u8>>,
    pub padding_len: usize,
}

/// High-level UTF-8 RFC 7845 §5.2 comment header (`OpusTags`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OpusTags {
    pub vendor: String,
    pub comments: Vec<(String, String)>,
    pub binary_suffix: Option<Vec<u8>>,
}

#[cfg(verus_keep_ghost)]
verus! {

pub open spec fn spec_has_opus_tags_magic(bytes: Seq<u8>) -> bool {
    bytes.len() >= 8
        && bytes[0] == 0x4Fu8
        && bytes[1] == 0x70u8
        && bytes[2] == 0x75u8
        && bytes[3] == 0x73u8
        && bytes[4] == 0x54u8
        && bytes[5] == 0x61u8
        && bytes[6] == 0x67u8
        && bytes[7] == 0x73u8
}

pub open spec fn spec_vec_views(comments: Seq<Vec<u8>>) -> Seq<Seq<u8>> {
    Seq::new(comments.len(), |i: int| comments[i]@)
}

pub open spec fn spec_comments_valid(comments: Seq<Vec<u8>>) -> bool {
    comments.len() <= u32::MAX as int
        && forall|i: int| 0 <= i < comments.len() ==> (#[trigger] comments[i]@).len() <= u32::MAX as int
}

pub open spec fn spec_comments_bytes(comments: Seq<Vec<u8>>) -> Seq<u8>
    decreases comments.len(),
{
    if comments.len() == 0 {
        Seq::empty()
    } else {
        spec_u32_le_bytes(comments[0]@.len() as u32)
            + comments[0]@
            + spec_comments_bytes(comments.subrange(1, comments.len() as int))
    }
}

pub open spec fn spec_zero_bytes(n: nat) -> Seq<u8> {
    Seq::new(n, |_i: int| 0u8)
}

pub open spec fn spec_raw_tags_well_formed(raw: &RawOpusTags, padding: usize) -> bool {
    raw.vendor@.len() <= u32::MAX as int
        && spec_comments_valid(raw.comments@)
        && match &raw.binary_suffix {
            Some(suf) => suf@.len() >= 1 && (suf@[0] & 1u8) == 1u8 && padding == 0,
            None => true,
        }
        && 16 + raw.vendor@.len() + spec_comments_bytes(raw.comments@).len()
            + match &raw.binary_suffix {
                Some(suf) => suf@.len(),
                None => padding as nat,
            }
            <= usize::MAX as int
}

pub open spec fn spec_raw_tags_prefix(raw: &RawOpusTags) -> Seq<u8> {
    seq![0x4Fu8, 0x70u8, 0x75u8, 0x73u8, 0x54u8, 0x61u8, 0x67u8, 0x73u8]
        + spec_u32_le_bytes(raw.vendor@.len() as u32)
        + raw.vendor@
        + spec_u32_le_bytes(raw.comments@.len() as u32)
}

pub open spec fn spec_raw_tags_serialized(raw: &RawOpusTags, padding: usize) -> Seq<u8> {
    spec_raw_tags_prefix(raw)
        + spec_comments_bytes(raw.comments@)
        + match &raw.binary_suffix {
            Some(suf) => suf@,
            None => spec_zero_bytes(padding as nat),
        }
}

pub open spec fn spec_raw_tags_eq(parsed: &RawOpusTags, expected: &RawOpusTags, padding: usize) -> bool {
    parsed.vendor@ =~= expected.vendor@
        && spec_vec_views(parsed.comments@) =~= spec_vec_views(expected.comments@)
        && match (&parsed.binary_suffix, &expected.binary_suffix) {
            (Some(a), Some(b)) => a@ =~= b@ && parsed.padding_len == 0,
            (None, None) => parsed.padding_len == padding,
            _ => false,
        }
}

pub open spec fn spec_parse_comments(bytes: Seq<u8>, pos: int, count: nat) -> Option<(Seq<Seq<u8>>, int)>
    decreases count,
{
    if count == 0 {
        if 0 <= pos <= bytes.len() {
            Some((Seq::empty(), pos))
        } else {
            None
        }
    } else if pos < 0 || pos + 4 > bytes.len() {
        None
    } else {
        let clen = spec_u32_from_le(bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]) as int;
        let start = pos + 4;
        if clen > bytes.len() - start {
            None
        } else {
            let entry = bytes.subrange(start, start + clen);
            match spec_parse_comments(bytes, start + clen, (count - 1) as nat) {
                Some((rest, end_pos)) => Some((seq![entry] + rest, end_pos)),
                None => None,
            }
        }
    }
}

pub open spec fn spec_bytes_valid_tags(bytes: Seq<u8>) -> bool {
    bytes.len() >= 16
        && spec_has_opus_tags_magic(bytes)
        && ({
            let vlen = spec_u32_from_le(bytes[8], bytes[9], bytes[10], bytes[11]) as int;
            vlen <= bytes.len() - 12
                && (bytes.len() - 12) - vlen >= 4
                && ({
                    let count_off = 12 + vlen;
                    let count = spec_u32_from_le(
                        bytes[count_off],
                        bytes[count_off + 1],
                        bytes[count_off + 2],
                        bytes[count_off + 3],
                    ) as nat;
                    let start_pos = count_off + 4;
                    count <= ((bytes.len() - start_pos) / 4) as nat
                        && spec_parse_comments(bytes, start_pos, count) is Some
                })
        })
}

pub proof fn lemma_comments_bytes_append(prefix: Seq<Vec<u8>>, last: Vec<u8>)
    ensures
        spec_comments_bytes(prefix.push(last))
            =~= spec_comments_bytes(prefix) + spec_u32_le_bytes(last@.len() as u32) + last@,
    decreases prefix.len(),
{
    let full = prefix.push(last);
    if prefix.len() == 0 {
        assert(full.len() == 1);
        assert(full[0] == last);
        let tail = full.subrange(1, full.len() as int);
        assert(tail.len() == 0);
        assert(spec_comments_bytes(tail) =~= Seq::<u8>::empty());
        assert(spec_comments_bytes(prefix) =~= Seq::<u8>::empty());
        assert(spec_comments_bytes(full) =~= spec_u32_le_bytes(last@.len() as u32) + last@ + spec_comments_bytes(tail));
    } else {
        let tail = prefix.subrange(1, prefix.len() as int);
        assert(full[0] == prefix[0]);
        assert(full.subrange(1, full.len() as int) =~= tail.push(last));
        lemma_comments_bytes_append(tail, last);
        let head_bytes = spec_u32_le_bytes(prefix[0]@.len() as u32) + prefix[0]@;
        let last_bytes = spec_u32_le_bytes(last@.len() as u32) + last@;
        assert(spec_comments_bytes(prefix) =~= head_bytes + spec_comments_bytes(tail));
        assert(spec_comments_bytes(full) =~= head_bytes + (spec_comments_bytes(tail) + last_bytes));
        assert(spec_comments_bytes(full) =~= (head_bytes + spec_comments_bytes(tail)) + last_bytes);
    }
}

pub proof fn lemma_comments_bytes_prefix_le(comments: Seq<Vec<u8>>, k: int)
    requires
        0 <= k <= comments.len(),
    ensures
        spec_comments_bytes(comments.subrange(0, k)).len() <= spec_comments_bytes(comments).len(),
    decreases comments.len() - k,
{
    if k == comments.len() {
        assert(comments.subrange(0, k) =~= comments);
    } else {
        let prev = comments.subrange(0, k);
        let next = comments.subrange(0, k + 1);
        assert(next =~= prev.push(comments[k]));
        lemma_comments_bytes_append(prev, comments[k]);
        lemma_comments_bytes_prefix_le(comments, k + 1);
    }
}

pub proof fn lemma_comments_bytes_min_len(comments: Seq<Vec<u8>>)
    ensures
        spec_comments_bytes(comments).len() >= 4 * comments.len(),
    decreases comments.len(),
{
    if comments.len() > 0 {
        let tail = comments.subrange(1, comments.len() as int);
        lemma_comments_bytes_min_len(tail);
    }
}

pub proof fn lemma_parse_serialized_comments(
    bytes: Seq<u8>,
    pos: int,
    comments: Seq<Vec<u8>>,
)
    requires
        spec_comments_valid(comments),
        0 <= pos,
        pos + spec_comments_bytes(comments).len() <= bytes.len(),
        bytes.subrange(pos, pos + spec_comments_bytes(comments).len()) =~= spec_comments_bytes(comments),
    ensures
        spec_parse_comments(bytes, pos, comments.len())
            == Some((spec_vec_views(comments), pos + spec_comments_bytes(comments).len())),
    decreases comments.len(),
{
    if comments.len() == 0 {
        assert(spec_vec_views(comments) =~= Seq::<Seq<u8>>::empty());
    } else {
        let first = comments[0];
        let tail = comments.subrange(1, comments.len() as int);
        let first_len_u32 = first@.len() as u32;
        let len_bytes = spec_u32_le_bytes(first_len_u32);
        let cb = spec_comments_bytes(comments);
        let tail_bytes = spec_comments_bytes(tail);
        assert(cb =~= len_bytes + first@ + tail_bytes);
        let sub = bytes.subrange(pos, pos + (cb.len() as int));
        assert(sub =~= cb);
        assert(sub.len() >= 4 + first@.len());
        assert(bytes[pos] == sub[0] && sub[0] == len_bytes[0]);
        assert(bytes[pos + 1] == sub[1] && sub[1] == len_bytes[1]);
        assert(bytes[pos + 2] == sub[2] && sub[2] == len_bytes[2]);
        assert(bytes[pos + 3] == sub[3] && sub[3] == len_bytes[3]);
        lemma_u32_le_roundtrip(first_len_u32);
        let clen = first@.len() as int;
        assert(spec_u32_from_le(bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]) as int == clen);
        assert(sub.subrange(4, 4 + clen) =~= first@);
        assert(bytes.subrange(pos + 4, pos + 4 + clen) =~= sub.subrange(4, 4 + clen));
        assert(sub.subrange(4 + clen, 4 + clen + (tail_bytes.len() as int)) =~= tail_bytes);
        assert(bytes.subrange(pos + 4 + clen, pos + 4 + clen + (tail_bytes.len() as int))
            =~= sub.subrange(4 + clen, 4 + clen + (tail_bytes.len() as int)));
        assert(spec_comments_valid(tail)) by {
            assert forall|i: int| 0 <= i < tail.len() implies (#[trigger] tail[i]@).len() <= u32::MAX as int by {
                assert(tail[i] == comments[i + 1]);
            };
        };
        lemma_parse_serialized_comments(bytes, pos + 4 + clen, tail);
        assert(seq![first@] + spec_vec_views(tail) =~= spec_vec_views(comments));
    }
}

pub proof fn lemma_parse_comments_step(
    bytes: Seq<u8>,
    pos: int,
    rem_count: nat,
    clen: int,
    entry: Seq<u8>,
)
    requires
        rem_count >= 1,
        0 <= pos,
        pos + 4 <= bytes.len(),
        clen == spec_u32_from_le(bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]) as int,
        0 <= clen <= bytes.len() - (pos + 4),
        entry =~= bytes.subrange(pos + 4, pos + 4 + clen),
    ensures
        spec_parse_comments(bytes, pos, rem_count) == match spec_parse_comments(bytes, pos + 4 + clen, (rem_count - 1) as nat) {
            Some((rest, end_pos)) => Some((seq![entry] + rest, end_pos)),
            None => None,
        },
{}

pub proof fn lemma_serialized_tags_valid(raw: &RawOpusTags, padding: usize, bytes: Seq<u8>)
    requires
        spec_raw_tags_well_formed(raw, padding),
        bytes =~= spec_raw_tags_serialized(raw, padding),
    ensures
        spec_bytes_valid_tags(bytes),
        spec_u32_from_le(bytes[8], bytes[9], bytes[10], bytes[11]) as int == raw.vendor@.len(),
        bytes.subrange(12, 12 + (raw.vendor@.len() as int)) =~= raw.vendor@,
        ({
            let count_off: int = 12 + (raw.vendor@.len() as int);
            let start_pos: int = count_off + 4;
            let cbytes = spec_comments_bytes(raw.comments@);
            let end_pos: int = start_pos + (cbytes.len() as int);
            spec_u32_from_le(
                bytes[count_off],
                bytes[count_off + 1],
                bytes[count_off + 2],
                bytes[count_off + 3],
            ) as int == raw.comments@.len()
                && spec_parse_comments(bytes, start_pos, raw.comments@.len())
                    == Some((spec_vec_views(raw.comments@), end_pos))
                && match &raw.binary_suffix {
                    Some(suf) => bytes.subrange(end_pos, bytes.len() as int) =~= suf@,
                    None => bytes.subrange(end_pos, bytes.len() as int) =~= spec_zero_bytes(padding as nat),
                }
        }),
{
    let vlen_u32 = raw.vendor@.len() as u32;
    let count_u32 = raw.comments@.len() as u32;
    lemma_u32_le_roundtrip(vlen_u32);
    lemma_u32_le_roundtrip(count_u32);
    lemma_comments_bytes_min_len(raw.comments@);
    let count_off: int = 12 + (raw.vendor@.len() as int);
    let start_pos: int = count_off + 4;
    let cbytes = spec_comments_bytes(raw.comments@);
    let end_pos: int = start_pos + (cbytes.len() as int);
    assert(bytes.subrange(0, 8) =~= seq![0x4Fu8, 0x70u8, 0x75u8, 0x73u8, 0x54u8, 0x61u8, 0x67u8, 0x73u8]);
    assert(bytes.subrange(8, 12) =~= spec_u32_le_bytes(vlen_u32));
    assert(bytes.subrange(12, count_off) =~= raw.vendor@);
    assert(bytes.subrange(count_off, start_pos) =~= spec_u32_le_bytes(count_u32));
    assert(bytes.subrange(start_pos, end_pos) =~= cbytes);
    lemma_parse_serialized_comments(bytes, start_pos, raw.comments@);
    match &raw.binary_suffix {
        Some(suf) => {
            assert(bytes.subrange(end_pos, bytes.len() as int) =~= suf@);
        }
        None => {
            assert(bytes.subrange(end_pos, bytes.len() as int) =~= spec_zero_bytes(padding as nat));
        }
    }
}

pub open spec fn spec_is_valid_tag_name_bytes(bytes: Seq<u8>) -> bool {
    bytes.len() > 0
        && forall|i: int| 0 <= i < bytes.len() ==> (
            0x20u8 <= #[trigger] bytes[i] && bytes[i] <= 0x7Du8 && bytes[i] != 0x3Du8
        )
}

} // verus!

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(
    ensures
        final(out)@ =~= old(out)@ + spec_u32_le_bytes(v),
))]
fn push_u32_le(out: &mut Vec<u8>, v: u32) {
    out.push((v & 0xFFu32) as u8);
    out.push(((v >> 8u32) & 0xFFu32) as u8);
    out.push(((v >> 16u32) & 0xFFu32) as u8);
    out.push(((v >> 24u32) & 0xFFu32) as u8);
}

/// Strict RFC 3629 UTF-8 validator over arbitrary byte slices.
///
/// Rejects overlong sequences (`\xc0\xaf`), UTF-16 surrogates (`\xed\xa0\x80`),
/// truncated multi-byte sequences (`\xe2\x82`), bare continuation bytes (`\x80`),
/// and code points above `U+10FFFF` (`\xf4\x90\x80\x80`).
#[allow(clippy::manual_range_contains)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        bytes@.len() == 0 ==> ret,
))]
pub fn is_valid_utf8(bytes: &[u8]) -> bool {
    let n = bytes.len();
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            n == bytes@.len(),
            0 <= i <= n,
        decreases n - i,
    ))]
    while i < n {
        let b0 = bytes[i];
        if b0 <= 0x7Fu8 {
            i += 1;
        } else if b0 >= 0xC2u8 && b0 <= 0xDFu8 {
            if n - i < 2 || i + 1 >= n {
                return false;
            }
            let b1 = bytes[i + 1];
            if b1 < 0x80u8 || b1 > 0xBFu8 {
                return false;
            }
            i += 2;
        } else if b0 == 0xE0u8 {
            if n - i < 3 || i + 2 >= n {
                return false;
            }
            let b2 = bytes[i + 2];
            let b1 = bytes[i + 1];
            if b1 < 0xA0u8 || b1 > 0xBFu8 || b2 < 0x80u8 || b2 > 0xBFu8 {
                return false;
            }
            i += 3;
        } else if (b0 >= 0xE1u8 && b0 <= 0xECu8) || (b0 >= 0xEEu8 && b0 <= 0xEFu8) {
            if n - i < 3 || i + 2 >= n {
                return false;
            }
            let b2 = bytes[i + 2];
            let b1 = bytes[i + 1];
            if b1 < 0x80u8 || b1 > 0xBFu8 || b2 < 0x80u8 || b2 > 0xBFu8 {
                return false;
            }
            i += 3;
        } else if b0 == 0xEDu8 {
            if n - i < 3 || i + 2 >= n {
                return false;
            }
            let b2 = bytes[i + 2];
            let b1 = bytes[i + 1];
            if b1 < 0x80u8 || b1 > 0x9Fu8 || b2 < 0x80u8 || b2 > 0xBFu8 {
                return false;
            }
            i += 3;
        } else if b0 == 0xF0u8 {
            if n - i < 4 || i + 3 >= n {
                return false;
            }
            let b3 = bytes[i + 3];
            let b2 = bytes[i + 2];
            let b1 = bytes[i + 1];
            if b1 < 0x90u8 || b1 > 0xBFu8 || b2 < 0x80u8 || b2 > 0xBFu8 || b3 < 0x80u8 || b3 > 0xBFu8 {
                return false;
            }
            i += 4;
        } else if b0 >= 0xF1u8 && b0 <= 0xF3u8 {
            if n - i < 4 || i + 3 >= n {
                return false;
            }
            let b3 = bytes[i + 3];
            let b2 = bytes[i + 2];
            let b1 = bytes[i + 1];
            if b1 < 0x80u8 || b1 > 0xBFu8 || b2 < 0x80u8 || b2 > 0xBFu8 || b3 < 0x80u8 || b3 > 0xBFu8 {
                return false;
            }
            i += 4;
        } else if b0 == 0xF4u8 {
            if n - i < 4 || i + 3 >= n {
                return false;
            }
            let b3 = bytes[i + 3];
            let b2 = bytes[i + 2];
            let b1 = bytes[i + 1];
            if b1 < 0x80u8 || b1 > 0x8Fu8 || b2 < 0x80u8 || b2 > 0xBFu8 || b3 < 0x80u8 || b3 > 0xBFu8 {
                return false;
            }
            i += 4;
        } else {
            return false;
        }
    }
    true
}

/// Validates RFC 7845 §5.2 Vorbis comment field name bytes:
/// non-empty, ASCII `0x20..=0x7D`, excluding `'='` (`0x3D`).
#[allow(clippy::manual_range_contains)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_is_valid_tag_name_bytes(bytes@),
))]
pub fn is_valid_tag_name_bytes(bytes: &[u8]) -> bool {
    let n = bytes.len();
    if n == 0 {
        return false;
    }
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            n == bytes@.len(),
            0 <= i <= n,
            forall|k: int| 0 <= k < i ==> (
                0x20u8 <= #[trigger] bytes@[k] && bytes@[k] <= 0x7Du8 && bytes@[k] != 0x3Du8
            ),
        decreases n - i,
    ))]
    while i < n {
        let b = bytes[i];
        if b < 0x20u8 || b > 0x7Du8 || b == 0x3Du8 {
            return false;
        }
        i += 1;
    }
    true
}

/// Strict RFC 7845 §5.2.1 `R128_TRACK_GAIN` / `R128_ALBUM_GAIN` integer parser (`-32768..=32767`).
///
/// Rejects empty strings, leading `'+'`, whitespace, non-ASCII digits, and out-of-range values
/// without overflow on arbitrarily long inputs.
#[allow(clippy::manual_range_contains)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        bytes@.len() == 0 ==> ret is None,
        (bytes@.len() > 0 && bytes@[0] == b'+') ==> ret is None,
        (bytes@.len() == 1 && bytes@[0] == b'-') ==> ret is None,
))]
pub fn parse_r128_gain_bytes(bytes: &[u8]) -> Option<i16> {
    let n = bytes.len();
    if n == 0 {
        return None;
    }
    let mut i: usize = 0;
    let neg = if bytes[0] == b'-' {
        if n == 1 {
            return None;
        }
        i = 1;
        true
    } else {
        false
    };
    let limit: i32 = if neg { 32768 } else { 32767 };
    let mut acc: i32 = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            n == bytes@.len(),
            n >= 1,
            0 <= i <= n,
            0 <= acc <= limit,
            limit == if neg { 32768i32 } else { 32767i32 },
            (i > 0) ==> (bytes@[0] != b'+'),
        decreases n - i,
    ))]
    while i < n {
        let b = bytes[i];
        if b < b'0' || b > b'9' {
            return None;
        }
        let d = (b - b'0') as i32;
        if acc > (limit - d) / 10 {
            return None;
        }
        acc = acc * 10 + d;
        i += 1;
    }
    if neg {
        Some((-acc) as i16)
    } else {
        Some(acc as i16)
    }
}

/// Parses an RFC 7845 §5.2 `OpusTags` packet into its byte-level [`RawOpusTags`] framing.
///
/// Total, overflow-free, and anti-OOM guarded (`vendor_len <= rem`, `comment_count <= rem / 4`,
/// per-comment `clen <= rem` checked BEFORE allocation) over arbitrary untrusted byte slices.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (data@.len() < 8 || !spec_has_opus_tags_magic(data@))
            ==> (ret matches Err(OggOpusError::NotFormat)),
        (data@.len() >= 8 && spec_has_opus_tags_magic(data@) && data@.len() < 16)
            ==> (ret matches Err(OggOpusError::BadHeader)),
        ret matches Ok(parsed) ==> (
            spec_raw_tags_well_formed(&parsed, parsed.padding_len)
            && parsed.comments@.len() <= data@.len() / 4
        ),
        spec_bytes_valid_tags(data@) ==> (
            ret matches Ok(parsed)
            && ({
                let vlen = spec_u32_from_le(data@[8], data@[9], data@[10], data@[11]) as int;
                let count_off = 12 + vlen;
                let count = spec_u32_from_le(
                    data@[count_off],
                    data@[count_off + 1],
                    data@[count_off + 2],
                    data@[count_off + 3],
                ) as nat;
                let start_pos = count_off + 4;
                parsed.vendor@ =~= data@.subrange(12, count_off)
                    && match spec_parse_comments(data@, start_pos, count) {
                        Some((exp_comments, end_pos)) => {
                            let trailing = data@.subrange(end_pos, data@.len() as int);
                            spec_vec_views(parsed.comments@) =~= exp_comments
                                && if trailing.len() > 0 && (trailing[0] & 1u8) == 1u8 {
                                    parsed.binary_suffix matches Some(suf)
                                        && suf@ =~= trailing
                                        && parsed.padding_len == 0
                                } else {
                                    parsed.binary_suffix is None
                                        && parsed.padding_len == trailing.len()
                                }
                        }
                        None => false,
                    }
            })
        ),
))]
pub fn parse_tags_raw(data: &[u8]) -> Result<RawOpusTags, OggOpusError> {
    if data.len() < 8 {
        return Err(OggOpusError::NotFormat);
    }
    if data[0] != 0x4Fu8
        || data[1] != 0x70u8
        || data[2] != 0x75u8
        || data[3] != 0x73u8
        || data[4] != 0x54u8
        || data[5] != 0x61u8
        || data[6] != 0x67u8
        || data[7] != 0x73u8
    {
        return Err(OggOpusError::NotFormat);
    }
    if data.len() < 16 {
        return Err(OggOpusError::BadHeader);
    }
    let vendor_len_u32 = read_u32_le(data, 8);
    let vendor_len = vendor_len_u32 as usize;
    let rem_after_magic = data.len() - 12;
    if vendor_len > rem_after_magic || rem_after_magic - vendor_len < 4 {
        return Err(OggOpusError::BadHeader);
    }
    let count_off = 12 + vendor_len;
    if count_off + 3 >= data.len() {
        return Err(OggOpusError::BadHeader);
    }
    let comment_count_u32 = read_u32_le(data, count_off);
    let comment_count = comment_count_u32 as usize;
    let start_pos = count_off + 4;
    let rem_after_count = data.len() - start_pos;
    if comment_count > rem_after_count / 4 {
        return Err(OggOpusError::BadHeader);
    }

    let vendor = copy_range_to_vec(data, 12, count_off);
    let mut comments: Vec<Vec<u8>> = Vec::new();
    let mut pos: usize = start_pos;
    let mut i: usize = 0;

    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            0 <= i <= comment_count,
            data@.len() >= 16,
            spec_has_opus_tags_magic(data@),
            start_pos <= pos <= data@.len(),
            vendor_len_u32 == spec_u32_from_le(data@[8], data@[9], data@[10], data@[11]),
            vendor_len == vendor_len_u32 as usize,
            count_off == 12 + vendor_len,
            comment_count_u32 == spec_u32_from_le(
                data@[count_off as int],
                data@[count_off as int + 1],
                data@[count_off as int + 2],
                data@[count_off as int + 3],
            ),
            comment_count == comment_count_u32 as usize,
            start_pos == count_off + 4,
            comment_count <= (data@.len() - start_pos) / 4,
            vendor@ =~= data@.subrange(12, count_off as int),
            comments@.len() == i as int,
            spec_comments_valid(comments@),
            pos - start_pos == spec_comments_bytes(comments@).len(),
            spec_parse_comments(data@, start_pos as int, comment_count as nat)
                == match spec_parse_comments(data@, pos as int, (comment_count - i) as nat) {
                    Some((rest, end_pos)) => Some((spec_vec_views(comments@) + rest, end_pos)),
                    None => None,
                },
        decreases comment_count - i,
    ))]
    while i < comment_count {
        if pos > data.len() || data.len() - pos < 4 || pos + 3 >= data.len() {
            return Err(OggOpusError::BadHeader);
        }
        let clen_u32 = read_u32_le(data, pos);
        let clen = clen_u32 as usize;
        let entry_start = pos + 4;
        if clen > data.len() - entry_start {
            return Err(OggOpusError::BadHeader);
        }
        let entry_end = entry_start + clen;
        let entry = copy_range_to_vec(data, entry_start, entry_end);
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_parse_comments_step(
                data@,
                pos as int,
                (comment_count - i) as nat,
                clen as int,
                entry@,
            );
            lemma_comments_bytes_append(comments@, entry);
            let next_comments = comments@.push(entry);
            assert(spec_vec_views(next_comments) =~= spec_vec_views(comments@) + seq![entry@]);
            match spec_parse_comments(data@, entry_end as int, (comment_count - i - 1) as nat) {
                Some((rest, end_pos)) => {
                    assert((spec_vec_views(comments@) + seq![entry@]) + rest =~= spec_vec_views(comments@) + (seq![entry@] + rest));
                }
                None => {}
            }
        }
        comments.push(entry);
        pos = entry_end;
        i += 1;
    }

    let trailing_len = data.len() - pos;
    let (binary_suffix, padding_len) = if pos < data.len() && (data[pos] & 1u8) == 1u8 {
        (Some(copy_range_to_vec(data, pos, data.len())), 0usize)
    } else {
        (None, trailing_len)
    };

    let parsed = RawOpusTags {
        vendor,
        comments,
        binary_suffix,
        padding_len,
    };

    #[cfg(verus_keep_ghost)]
    proof! {
        assert(spec_vec_views(parsed.comments@) + Seq::<Seq<u8>>::empty() =~= spec_vec_views(parsed.comments@));
        assert(data@.len() == 16 + parsed.vendor@.len() + spec_comments_bytes(parsed.comments@).len() + trailing_len);
        assert(spec_raw_tags_well_formed(&parsed, parsed.padding_len));
    }

    Ok(parsed)
}

/// Serializes a byte-level [`RawOpusTags`] packet with optional zero padding.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        spec_raw_tags_well_formed(raw, padding) <==> ret is Ok,
        ret matches Ok(bytes) ==> bytes@ =~= spec_raw_tags_serialized(raw, padding),
))]
pub fn serialize_tags_raw(raw: &RawOpusTags, padding: usize) -> Result<Vec<u8>, OggOpusError> {
    if raw.vendor.len() > (u32::MAX as usize) || raw.comments.len() > (u32::MAX as usize) {
        return Err(OggOpusError::BadHeader);
    }
    let trailing_len = match &raw.binary_suffix {
        Some(suf) => {
            if suf.is_empty() || (suf[0] & 1u8) != 1u8 || padding != 0 {
                return Err(OggOpusError::BadArg);
            }
            suf.len()
        }
        None => padding,
    };

    let mut total_len: usize = match 16usize.checked_add(raw.vendor.len()) {
        Some(v) => v,
        None => return Err(OggOpusError::BadHeader),
    };

    let comment_count = raw.comments.len();
    let mut k: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            0 <= k <= comment_count,
            comment_count == raw.comments@.len(),
            total_len == 16 + raw.vendor@.len() + spec_comments_bytes(raw.comments@.subrange(0, k as int)).len(),
            forall|j: int| 0 <= j < k ==> (#[trigger] raw.comments@[j]@).len() <= u32::MAX as int,
        decreases comment_count - k,
    ))]
    while k < comment_count {
        let c_len = raw.comments[k].len();
        if c_len > (u32::MAX as usize) {
            return Err(OggOpusError::BadHeader);
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            let prev = raw.comments@.subrange(0, k as int);
            let next = raw.comments@.subrange(0, (k + 1) as int);
            assert(next =~= prev.push(raw.comments@[k as int]));
            lemma_comments_bytes_append(prev, raw.comments@[k as int]);
            lemma_comments_bytes_prefix_le(raw.comments@, (k + 1) as int);
        }
        let after_len_prefix = match total_len.checked_add(4) {
            Some(v) => v,
            None => return Err(OggOpusError::BadHeader),
        };
        total_len = match after_len_prefix.checked_add(c_len) {
            Some(v) => v,
            None => return Err(OggOpusError::BadHeader),
        };
        k += 1;
    }

    #[cfg(verus_keep_ghost)]
    proof! {
        assert(raw.comments@.subrange(0, comment_count as int) =~= raw.comments@);
    }

    let final_len = match total_len.checked_add(trailing_len) {
        Some(v) => v,
        None => return Err(OggOpusError::BadHeader),
    };

    let magic: [u8; 8] = [0x4Fu8, 0x70u8, 0x75u8, 0x73u8, 0x54u8, 0x61u8, 0x67u8, 0x73u8];
    let mut out: Vec<u8> = Vec::with_capacity(final_len);
    out.extend_from_slice(&magic);
    push_u32_le(&mut out, raw.vendor.len() as u32);
    out.extend_from_slice(&raw.vendor);
    push_u32_le(&mut out, comment_count as u32);

    #[cfg(verus_keep_ghost)]
    proof! {
        assert((&magic)@ =~= seq![0x4Fu8, 0x70u8, 0x75u8, 0x73u8, 0x54u8, 0x61u8, 0x67u8, 0x73u8]);
        assert(out@ =~= spec_raw_tags_prefix(raw));
        assert(raw.comments@.subrange(0, 0) =~= Seq::<Vec<u8>>::empty());
        assert(spec_comments_bytes(raw.comments@.subrange(0, 0)) =~= Seq::<u8>::empty());
    }

    let mut idx: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            0 <= idx <= comment_count,
            comment_count == raw.comments@.len(),
            spec_comments_valid(raw.comments@),
            out@ =~= spec_raw_tags_prefix(raw)
                + spec_comments_bytes(raw.comments@.subrange(0, idx as int)),
        decreases comment_count - idx,
    ))]
    while idx < comment_count {
        let c = &raw.comments[idx];
        push_u32_le(&mut out, c.len() as u32);
        out.extend_from_slice(c);
        #[cfg(verus_keep_ghost)]
        proof! {
            let prev = raw.comments@.subrange(0, idx as int);
            let next = raw.comments@.subrange(0, (idx + 1) as int);
            assert(next =~= prev.push(raw.comments@[idx as int]));
            lemma_comments_bytes_append(prev, raw.comments@[idx as int]);
            let pfx = spec_raw_tags_prefix(raw);
            let cb_prev = spec_comments_bytes(prev);
            let c_len_bytes = spec_u32_le_bytes(c@.len() as u32);
            assert(out@ =~= (pfx + cb_prev) + c_len_bytes + c@);
            assert(out@ =~= pfx + (cb_prev + c_len_bytes + c@));
            assert(out@ =~= pfx + spec_comments_bytes(next));
        }
        idx += 1;
    }

    #[cfg(verus_keep_ghost)]
    proof! {
        assert(raw.comments@.subrange(0, comment_count as int) =~= raw.comments@);
    }

    match &raw.binary_suffix {
        Some(suf) => {
            out.extend_from_slice(suf);
        }
        None => {
            let mut p: usize = 0;
            #[cfg_attr(verus_keep_ghost, verus_spec(
                invariant
                    0 <= p <= padding,
                    out@ =~= spec_raw_tags_prefix(raw)
                        + spec_comments_bytes(raw.comments@)
                        + spec_zero_bytes(p as nat),
                decreases padding - p,
            ))]
            while p < padding {
                out.push(0u8);
                p += 1;
            }
        }
    }

    #[cfg(verus_keep_ghost)]
    proof! {
        assert(out@ =~= spec_raw_tags_serialized(raw, padding));
    }

    Ok(out)
}

/// Executable Verus-verified witness of Theorem 2:
/// `parse_tags_raw(&serialize_tags_raw(raw, padding)?)` recovers the exact `vendor`, `comments`,
/// `binary_suffix`, and `padding_len` (for both zero padding and RFC 7845 §5.2 binary suffixes).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        spec_raw_tags_well_formed(raw, padding),
    ensures
        ret matches Ok(parsed) && spec_raw_tags_eq(&parsed, raw, padding),
))]
pub fn verified_tags_roundtrip(
    raw: &RawOpusTags,
    padding: usize,
) -> Result<RawOpusTags, OggOpusError> {
    let bytes = serialize_tags_raw(raw, padding)?;
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_serialized_tags_valid(raw, padding, bytes@);
    }
    let parsed = parse_tags_raw(&bytes)?;
    #[cfg(verus_keep_ghost)]
    proof! {
        let count_off: int = 12 + (raw.vendor@.len() as int);
        let start_pos: int = count_off + 4;
        let cbytes = spec_comments_bytes(raw.comments@);
        let end_pos: int = start_pos + (cbytes.len() as int);
        let trailing = bytes@.subrange(end_pos, bytes@.len() as int);
        assert(parsed.vendor@ =~= raw.vendor@);
        assert(spec_vec_views(parsed.comments@) =~= spec_vec_views(raw.comments@));
        match &raw.binary_suffix {
            Some(suf) => {
                assert(trailing =~= suf@);
                assert(trailing.len() > 0 && (trailing[0] & 1u8) == 1u8);
                assert(parsed.binary_suffix matches Some(psuf) && psuf@ =~= suf@);
                assert(parsed.padding_len == 0);
            }
            None => {
                assert(trailing =~= spec_zero_bytes(padding as nat));
                if trailing.len() > 0 {
                    assert(trailing[0] == 0u8);
                    assert((0u8 & 1u8) == 0u8) by (bit_vector);
                }
                assert(parsed.binary_suffix is None);
                assert(parsed.padding_len == padding);
            }
        }
    }
    Ok(parsed)
}

#[cfg(not(verus_keep_ghost))]
use crate::picture::{validate_picture, OpusPictureTag, PictureDiagnostic};

/// Diagnostic categories emitted by [`OpusTags::parse_with_diagnostics`] for `opusinfo`.
#[cfg(not(verus_keep_ghost))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagDiagnosticKind {
    InvalidVendorUtf8,
    InvalidCommentUtf8 { index: usize },
    MissingEquals { index: usize },
    InvalidTagName { index: usize, name: String },
    NonZeroPadding { offset: usize, byte: u8 },
    PictureError { index: usize, message: String },
}

/// Single diagnostic issue encountered while inspecting an `OpusTags` packet.
#[cfg(not(verus_keep_ghost))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagDiagnostic {
    pub kind: TagDiagnosticKind,
    pub message: String,
}

/// Result of diagnostic-aware `OpusTags` parsing (retains both lossy display tags and raw bytes).
#[cfg(not(verus_keep_ghost))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedOpusTags {
    pub tags: OpusTags,
    pub raw: RawOpusTags,
    pub padding_len: usize,
    pub diagnostics: Vec<TagDiagnostic>,
}

/// Strict RFC 7845 §5.2.1 R128 gain integer parser over `&str`.
#[cfg(not(verus_keep_ghost))]
pub fn parse_r128_gain(val: &str) -> Option<i16> {
    parse_r128_gain_bytes(val.as_bytes())
}

impl OpusTags {
    /// Creates an empty `OpusTags` header with the given vendor string.
    pub fn new(vendor: impl Into<String>) -> Self {
        Self {
            vendor: vendor.into(),
            comments: Vec::new(),
            binary_suffix: None,
        }
    }

    /// Appends a `KEY=VALUE` comment after validating RFC 7845 §5.2 ASCII tag-name rules.
    pub fn add_comment(
        &mut self,
        key: impl Into<String>,
        value: impl Into<String>,
    ) -> Result<(), OggOpusError> {
        let key = key.into();
        if !is_valid_tag_name_bytes(key.as_bytes()) {
            return Err(OggOpusError::BadArg);
        }
        self.comments.push((key, value.into()));
        Ok(())
    }

    /// Returns all comment values matching `name` (ASCII case-insensitive).
    pub fn get_comments(&self, name: &str) -> Vec<&str> {
        let mut out = Vec::new();
        for (k, v) in &self.comments {
            if k.eq_ignore_ascii_case(name) {
                out.push(v.as_str());
            }
        }
        out
    }

    /// Returns the first comment value matching `name` (ASCII case-insensitive).
    pub fn get_first_comment(&self, name: &str) -> Option<&str> {
        for (k, v) in &self.comments {
            if k.eq_ignore_ascii_case(name) {
                return Some(v.as_str());
            }
        }
        None
    }

    /// Parses the first valid `R128_TRACK_GAIN` value (skipping malformed entries).
    pub fn r128_track_gain(&self) -> Result<Option<i16>, OggOpusError> {
        for (k, v) in &self.comments {
            if k.eq_ignore_ascii_case("R128_TRACK_GAIN") {
                if let Some(gain) = parse_r128_gain_bytes(v.as_bytes()) {
                    return Ok(Some(gain));
                }
            }
        }
        Ok(None)
    }

    /// Parses the first valid `R128_ALBUM_GAIN` value (skipping malformed entries).
    pub fn r128_album_gain(&self) -> Result<Option<i16>, OggOpusError> {
        for (k, v) in &self.comments {
            if k.eq_ignore_ascii_case("R128_ALBUM_GAIN") {
                if let Some(gain) = parse_r128_gain_bytes(v.as_bytes()) {
                    return Ok(Some(gain));
                }
            }
        }
        Ok(None)
    }

    /// Decodes all `METADATA_BLOCK_PICTURE` comments in order.
    pub fn pictures(&self) -> Result<Vec<crate::picture::OpusPictureTag>, OggOpusError> {
        let mut out = Vec::new();
        for (k, v) in &self.comments {
            if k.eq_ignore_ascii_case("METADATA_BLOCK_PICTURE") {
                out.push(crate::picture::OpusPictureTag::parse_base64(v)?);
            }
        }
        Ok(out)
    }

    /// Strictly parses an RFC 7845 §5.2 `OpusTags` packet, requiring valid UTF-8 and `'='`
    /// separators in all comments.
    pub fn parse(data: &[u8]) -> Result<Self, OggOpusError> {
        let raw = parse_tags_raw(data)?;
        if !is_valid_utf8(&raw.vendor) {
            return Err(OggOpusError::BadHeader);
        }
        let vendor = match String::from_utf8(raw.vendor) {
            Ok(s) => s,
            Err(_) => return Err(OggOpusError::BadHeader),
        };
        let mut comments = Vec::new();
        for c_bytes in raw.comments {
            if !is_valid_utf8(&c_bytes) {
                return Err(OggOpusError::BadHeader);
            }
            let eq_pos = match c_bytes.iter().position(|&b| b == b'=') {
                Some(idx) => idx,
                None => return Err(OggOpusError::BadHeader),
            };
            let key_bytes = match c_bytes.get(..eq_pos) {
                Some(s) => s.to_vec(),
                None => return Err(OggOpusError::BadHeader),
            };
            let val_bytes = match c_bytes.get(eq_pos + 1..) {
                Some(s) => s.to_vec(),
                None => return Err(OggOpusError::BadHeader),
            };
            let key = match String::from_utf8(key_bytes) {
                Ok(s) => s,
                Err(_) => return Err(OggOpusError::BadHeader),
            };
            let val = match String::from_utf8(val_bytes) {
                Ok(s) => s,
                Err(_) => return Err(OggOpusError::BadHeader),
            };
            comments.push((key, val));
        }
        Ok(Self {
            vendor,
            comments,
            binary_suffix: raw.binary_suffix,
        })
    }

    /// Serializes this `OpusTags` header with optional zero padding (`0` when `binary_suffix` is `Some`).
    pub fn serialize(&self, padding: usize) -> Result<Vec<u8>, OggOpusError> {
        let mut raw_comments = Vec::new();
        for (k, v) in &self.comments {
            if !is_valid_tag_name_bytes(k.as_bytes()) {
                return Err(OggOpusError::BadArg);
            }
            let mut entry = Vec::with_capacity(k.len().saturating_add(1).saturating_add(v.len()));
            entry.extend_from_slice(k.as_bytes());
            entry.push(b'=');
            entry.extend_from_slice(v.as_bytes());
            raw_comments.push(entry);
        }
        let raw = RawOpusTags {
            vendor: self.vendor.as_bytes().to_vec(),
            comments: raw_comments,
            binary_suffix: self.binary_suffix.clone(),
            padding_len: if self.binary_suffix.is_some() {
                0
            } else {
                padding
            },
        };
        serialize_tags_raw(&raw, padding)
    }
}

#[cfg(not(verus_keep_ghost))]
impl OpusTags {
    /// Lenient diagnostic-aware parser for `opusinfo` and `OggOpusFile`.
    ///
    /// Rejects binary framing / magic / anti-OOM violations with `Err`, while collecting
    /// UTF-8, missing `'='`, illegal tag name, non-zero padding, and picture diagnostics.
    pub fn parse_with_diagnostics(data: &[u8]) -> Result<ParsedOpusTags, OggOpusError> {
        let raw = parse_tags_raw(data)?;
        let mut diagnostics = Vec::new();

        if !is_valid_utf8(&raw.vendor) {
            diagnostics.push(TagDiagnostic {
                kind: TagDiagnosticKind::InvalidVendorUtf8,
                message: String::from("Vendor string contains invalid UTF-8"),
            });
        }
        let vendor = String::from_utf8_lossy(&raw.vendor).into_owned();

        let mut comments = Vec::new();
        let mut seen_type1 = false;
        let mut seen_type2 = false;

        for (index, c_bytes) in raw.comments.iter().enumerate() {
            if !is_valid_utf8(c_bytes) {
                diagnostics.push(TagDiagnostic {
                    kind: TagDiagnosticKind::InvalidCommentUtf8 { index },
                    message: format!("Comment {index} contains invalid UTF-8"),
                });
            }

            if let Some(eq_pos) = c_bytes.iter().position(|&b| b == b'=') {
                let key_slice = c_bytes.get(..eq_pos).unwrap_or(&[]);
                let val_slice = c_bytes.get(eq_pos + 1..).unwrap_or(&[]);
                let key_str = String::from_utf8_lossy(key_slice).into_owned();
                let val_str = String::from_utf8_lossy(val_slice).into_owned();

                if !is_valid_tag_name_bytes(key_slice) {
                    diagnostics.push(TagDiagnostic {
                        kind: TagDiagnosticKind::InvalidTagName {
                            index,
                            name: key_str.clone(),
                        },
                        message: format!(
                            "Comment {index} has invalid tag name '{key_str}' (must be ASCII 0x20..=0x7D excluding '=')"
                        ),
                    });
                } else if key_str.eq_ignore_ascii_case("METADATA_BLOCK_PICTURE") {
                    match OpusPictureTag::parse_base64(&val_str) {
                        Ok(pic) => {
                            for diag in validate_picture(&pic) {
                                diagnostics.push(TagDiagnostic {
                                    kind: TagDiagnosticKind::PictureError {
                                        index,
                                        message: diag.message(),
                                    },
                                    message: format!("Picture comment {index}: {}", diag.message()),
                                });
                            }
                            if pic.picture_type == 1 {
                                if seen_type1 {
                                    let msg = PictureDiagnostic::DuplicateSingletonType(1).message();
                                    diagnostics.push(TagDiagnostic {
                                        kind: TagDiagnosticKind::PictureError {
                                            index,
                                            message: msg.clone(),
                                        },
                                        message: format!(
                                            "Duplicate picture constraint violation: {msg}"
                                        ),
                                    });
                                }
                                seen_type1 = true;
                            } else if pic.picture_type == 2 {
                                if seen_type2 {
                                    let msg = PictureDiagnostic::DuplicateSingletonType(2).message();
                                    diagnostics.push(TagDiagnostic {
                                        kind: TagDiagnosticKind::PictureError {
                                            index,
                                            message: msg.clone(),
                                        },
                                        message: format!(
                                            "Duplicate picture constraint violation: {msg}"
                                        ),
                                    });
                                }
                                seen_type2 = true;
                            }
                        }
                        Err(_) => {
                            diagnostics.push(TagDiagnostic {
                                kind: TagDiagnosticKind::PictureError {
                                    index,
                                    message: String::from("malformed METADATA_BLOCK_PICTURE payload"),
                                },
                                message: format!(
                                    "Picture comment {index}: malformed METADATA_BLOCK_PICTURE payload"
                                ),
                            });
                        }
                    }
                }
                comments.push((key_str, val_str));
            } else {
                diagnostics.push(TagDiagnostic {
                    kind: TagDiagnosticKind::MissingEquals { index },
                    message: format!("Comment {index} is missing '=' separator"),
                });
            }
        }

        let padding_len = raw.padding_len;
        if raw.binary_suffix.is_none() && padding_len > 0 && padding_len <= data.len() {
            let pad_start = data.len() - padding_len;
            if let Some(pad_slice) = data.get(pad_start..) {
                for (offset, &byte) in pad_slice.iter().enumerate() {
                    if byte != 0 {
                        diagnostics.push(TagDiagnostic {
                            kind: TagDiagnosticKind::NonZeroPadding { offset, byte },
                            message: format!(
                                "Non-zero trailing padding byte 0x{byte:02x} at padding offset {offset}"
                            ),
                        });
                        break;
                    }
                }
            }
        }

        let tags = Self {
            vendor,
            comments,
            binary_suffix: raw.binary_suffix.clone(),
        };

        Ok(ParsedOpusTags {
            tags,
            raw,
            padding_len,
            diagnostics,
        })
    }
}
