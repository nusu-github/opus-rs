//! Pure-Rust RFC 4648 Base64 codec, FLAC `METADATA_BLOCK_PICTURE` binary parser/serializer,
//! PNG/JPEG/GIF header inspection, and RFC 7845 §5.2 picture validation.

use crate::head::copy_range_to_vec;
use crate::tags::is_valid_utf8;
use crate::OggOpusError;

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Maximum valid FLAC / ID3v2 picture type index (`0..=20`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const MAX_PICTURE_TYPE: u32 = 20;

/// Verified byte-level representation of a FLAC `METADATA_BLOCK_PICTURE` block.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawPictureTag {
    pub picture_type: u32,
    pub mime_type: Vec<u8>,
    pub description: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub colors: u32,
    pub data: Vec<u8>,
}

/// High-level `METADATA_BLOCK_PICTURE` tag.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpusPictureTag {
    pub picture_type: u32,
    pub mime_type: String,
    pub description: String,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub colors: u32,
    pub data: Vec<u8>,
}

/// Recognized embedded image container formats for `METADATA_BLOCK_PICTURE`.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
    Gif,
}

/// Parsed intrinsic image header properties extracted from PNG, JPEG, or GIF bytes.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageInfo {
    pub format: ImageFormat,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub colors: u32,
}

impl ImageInfo {
    /// Returns the canonical MIME type string for this detected image format.
    pub const fn mime(&self) -> &'static str {
        match self.format {
            ImageFormat::Png => "image/png",
            ImageFormat::Jpeg => "image/jpeg",
            ImageFormat::Gif => "image/gif",
        }
    }
}

#[cfg(verus_keep_ghost)]
verus! {

pub open spec fn spec_u32_be_bytes(v: u32) -> Seq<u8> {
    seq![
        ((v >> 24u32) & 0xFFu32) as u8,
        ((v >> 16u32) & 0xFFu32) as u8,
        ((v >> 8u32) & 0xFFu32) as u8,
        (v & 0xFFu32) as u8,
    ]
}

pub open spec fn spec_u32_from_be(b0: u8, b1: u8, b2: u8, b3: u8) -> u32 {
    ((b0 as u32) << 24u32)
        | ((b1 as u32) << 16u32)
        | ((b2 as u32) << 8u32)
        | (b3 as u32)
}

pub proof fn lemma_u32_be_roundtrip(v: u32)
    ensures
        spec_u32_from_be(
            ((v >> 24u32) & 0xFFu32) as u8,
            ((v >> 16u32) & 0xFFu32) as u8,
            ((v >> 8u32) & 0xFFu32) as u8,
            (v & 0xFFu32) as u8,
        ) == v,
{
    assert(
        spec_u32_from_be(
            ((v >> 24u32) & 0xFFu32) as u8,
            ((v >> 16u32) & 0xFFu32) as u8,
            ((v >> 8u32) & 0xFFu32) as u8,
            (v & 0xFFu32) as u8,
        ) == v
    ) by (bit_vector);
}

pub proof fn lemma_u32_be_bytes_inverse(b0: u8, b1: u8, b2: u8, b3: u8)
    ensures
        spec_u32_be_bytes(spec_u32_from_be(b0, b1, b2, b3)) =~= seq![b0, b1, b2, b3],
{
    let v = spec_u32_from_be(b0, b1, b2, b3);
    assert(((spec_u32_from_be(b0, b1, b2, b3) >> 24u32) & 0xFFu32) as u8 == b0) by (bit_vector);
    assert(((spec_u32_from_be(b0, b1, b2, b3) >> 16u32) & 0xFFu32) as u8 == b1) by (bit_vector);
    assert(((spec_u32_from_be(b0, b1, b2, b3) >> 8u32) & 0xFFu32) as u8 == b2) by (bit_vector);
    assert((spec_u32_from_be(b0, b1, b2, b3) & 0xFFu32) as u8 == b3) by (bit_vector);
    assert(spec_u32_be_bytes(v) =~= seq![b0, b1, b2, b3]);
}

pub proof fn lemma_u32_be_injective(x: u32, y: u32)
    requires
        spec_u32_be_bytes(x) =~= spec_u32_be_bytes(y),
    ensures
        x == y,
{
    let bx = spec_u32_be_bytes(x);
    let by = spec_u32_be_bytes(y);
    assert(bx[0] == by[0] && bx[1] == by[1] && bx[2] == by[2] && bx[3] == by[3]);
    lemma_u32_be_roundtrip(x);
    lemma_u32_be_roundtrip(y);
}

pub proof fn lemma_seq_concat_split(a1: Seq<u8>, a2: Seq<u8>, b1: Seq<u8>, b2: Seq<u8>)
    requires
        a1 + a2 =~= b1 + b2,
        a1.len() == b1.len(),
    ensures
        a1 =~= b1,
        a2 =~= b2,
{
    let n = a1.len() as int;
    assert(a1 =~= (a1 + a2).subrange(0, n));
    assert(b1 =~= (b1 + b2).subrange(0, n));
    assert(a2 =~= (a1 + a2).subrange(n, (a1 + a2).len() as int));
    assert(b2 =~= (b1 + b2).subrange(n, (b1 + b2).len() as int));
}

pub proof fn lemma_b64_sextet_bounds(b0: u8, b1: u8, b2: u8)
    ensures
        (b0 >> 2u8) < 64u8,
        (((b0 & 0x03u8) << 4u8) | (b1 >> 4u8)) < 64u8,
        (((b1 & 0x0Fu8) << 2u8) | (b2 >> 6u8)) < 64u8,
        (b2 & 0x3Fu8) < 64u8,
        ((b0 & 0x03u8) << 4u8) < 64u8,
        ((b1 & 0x0Fu8) << 2u8) < 64u8,
{
    assert((b0 >> 2u8) < 64u8) by (bit_vector);
    assert((((b0 & 0x03u8) << 4u8) | (b1 >> 4u8)) < 64u8) by (bit_vector);
    assert((((b1 & 0x0Fu8) << 2u8) | (b2 >> 6u8)) < 64u8) by (bit_vector);
    assert((b2 & 0x3Fu8) < 64u8) by (bit_vector);
    assert(((b0 & 0x03u8) << 4u8) < 64u8) by (bit_vector);
    assert(((b1 & 0x0Fu8) << 2u8) < 64u8) by (bit_vector);
}

pub open spec fn spec_is_printable_ascii(bytes: Seq<u8>) -> bool {
    forall|i: int| 0 <= i < bytes.len() ==> (0x20u8 <= #[trigger] bytes[i] && bytes[i] <= 0x7Eu8)
}

pub open spec fn spec_raw_picture_well_formed(p: &RawPictureTag) -> bool {
    p.picture_type <= MAX_PICTURE_TYPE
        && p.mime_type@.len() <= u32::MAX as int
        && p.description@.len() <= u32::MAX as int
        && p.data@.len() <= u32::MAX as int
        && spec_is_printable_ascii(p.mime_type@)
        && 32 + p.mime_type@.len() + p.description@.len() + p.data@.len() <= usize::MAX as int
}

pub open spec fn spec_raw_picture_serialized(p: &RawPictureTag) -> Seq<u8> {
    spec_u32_be_bytes(p.picture_type) + (
        spec_u32_be_bytes(p.mime_type@.len() as u32) + (
            p.mime_type@ + (
                spec_u32_be_bytes(p.description@.len() as u32) + (
                    p.description@ + (
                        spec_u32_be_bytes(p.width) + (
                            spec_u32_be_bytes(p.height) + (
                                spec_u32_be_bytes(p.depth) + (
                                    spec_u32_be_bytes(p.colors) + (
                                        spec_u32_be_bytes(p.data@.len() as u32) + p.data@
                                    )
                                )
                            )
                        )
                    )
                )
            )
        )
    )
}

pub proof fn lemma_raw_picture_serialized_injective(a: &RawPictureTag, b: &RawPictureTag)
    requires
        spec_raw_picture_well_formed(a),
        spec_raw_picture_well_formed(b),
        spec_raw_picture_serialized(a) =~= spec_raw_picture_serialized(b),
    ensures
        spec_raw_picture_eq(a, b),
{
    let a10 = spec_u32_be_bytes(a.data@.len() as u32) + a.data@;
    let b10 = spec_u32_be_bytes(b.data@.len() as u32) + b.data@;
    let a9 = spec_u32_be_bytes(a.colors) + a10;
    let b9 = spec_u32_be_bytes(b.colors) + b10;
    let a8 = spec_u32_be_bytes(a.depth) + a9;
    let b8 = spec_u32_be_bytes(b.depth) + b9;
    let a7 = spec_u32_be_bytes(a.height) + a8;
    let b7 = spec_u32_be_bytes(b.height) + b8;
    let a6 = spec_u32_be_bytes(a.width) + a7;
    let b6 = spec_u32_be_bytes(b.width) + b7;
    let a5 = a.description@ + a6;
    let b5 = b.description@ + b6;
    let a4 = spec_u32_be_bytes(a.description@.len() as u32) + a5;
    let b4 = spec_u32_be_bytes(b.description@.len() as u32) + b5;
    let a3 = a.mime_type@ + a4;
    let b3 = b.mime_type@ + b4;
    let a2 = spec_u32_be_bytes(a.mime_type@.len() as u32) + a3;
    let b2 = spec_u32_be_bytes(b.mime_type@.len() as u32) + b3;

    lemma_seq_concat_split(spec_u32_be_bytes(a.picture_type), a2, spec_u32_be_bytes(b.picture_type), b2);
    lemma_u32_be_injective(a.picture_type, b.picture_type);

    lemma_seq_concat_split(spec_u32_be_bytes(a.mime_type@.len() as u32), a3, spec_u32_be_bytes(b.mime_type@.len() as u32), b3);
    lemma_u32_be_injective(a.mime_type@.len() as u32, b.mime_type@.len() as u32);

    lemma_seq_concat_split(a.mime_type@, a4, b.mime_type@, b4);

    lemma_seq_concat_split(spec_u32_be_bytes(a.description@.len() as u32), a5, spec_u32_be_bytes(b.description@.len() as u32), b5);
    lemma_u32_be_injective(a.description@.len() as u32, b.description@.len() as u32);

    lemma_seq_concat_split(a.description@, a6, b.description@, b6);

    lemma_seq_concat_split(spec_u32_be_bytes(a.width), a7, spec_u32_be_bytes(b.width), b7);
    lemma_u32_be_injective(a.width, b.width);

    lemma_seq_concat_split(spec_u32_be_bytes(a.height), a8, spec_u32_be_bytes(b.height), b8);
    lemma_u32_be_injective(a.height, b.height);

    lemma_seq_concat_split(spec_u32_be_bytes(a.depth), a9, spec_u32_be_bytes(b.depth), b9);
    lemma_u32_be_injective(a.depth, b.depth);

    lemma_seq_concat_split(spec_u32_be_bytes(a.colors), a10, spec_u32_be_bytes(b.colors), b10);
    lemma_u32_be_injective(a.colors, b.colors);

    lemma_seq_concat_split(spec_u32_be_bytes(a.data@.len() as u32), a.data@, spec_u32_be_bytes(b.data@.len() as u32), b.data@);
}

pub open spec fn spec_raw_picture_eq(a: &RawPictureTag, b: &RawPictureTag) -> bool {
    a.picture_type == b.picture_type
        && a.mime_type@ =~= b.mime_type@
        && a.description@ =~= b.description@
        && a.width == b.width
        && a.height == b.height
        && a.depth == b.depth
        && a.colors == b.colors
        && a.data@ =~= b.data@
}

pub open spec fn spec_b64_encode_byte(v: u8) -> u8 {
    if v < 26u8 {
        (b'A' + v) as u8
    } else if v < 52u8 {
        (b'a' + (v - 26u8)) as u8
    } else if v < 62u8 {
        (b'0' + (v - 52u8)) as u8
    } else if v == 62u8 {
        b'+'
    } else {
        b'/'
    }
}

pub open spec fn spec_b64_decode_byte(c: u8) -> int {
    if b'A' <= c && c <= b'Z' {
        (c - b'A') as int
    } else if b'a' <= c && c <= b'z' {
        (c - b'a') as int + 26
    } else if b'0' <= c && c <= b'9' {
        (c - b'0') as int + 52
    } else if c == b'+' {
        62
    } else if c == b'/' {
        63
    } else {
        -1
    }
}

} // verus!

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        offset + 4 <= data@.len(),
    ensures
        ret == spec_u32_from_be(
            data@[offset as int],
            data@[offset as int + 1],
            data@[offset as int + 2],
            data@[offset as int + 3],
        ),
))]
fn read_u32_be(data: &[u8], offset: usize) -> u32 {
    let b0 = data[offset] as u32;
    let b1 = data[offset + 1] as u32;
    let b2 = data[offset + 2] as u32;
    let b3 = data[offset + 3] as u32;
    (b0 << 24u32) | (b1 << 16u32) | (b2 << 8u32) | b3
}

#[inline(always)]
fn read_u16_be(data: &[u8], offset: usize) -> u16 {
    if data.len() < 2 || offset > data.len() - 2 {
        return 0;
    }
    ((data[offset] as u16) << 8u16) | (data[offset + 1] as u16)
}

#[inline(always)]
fn read_u16_le_checked(data: &[u8], offset: usize) -> u16 {
    if data.len() < 2 || offset > data.len() - 2 {
        return 0;
    }
    (data[offset] as u16) | ((data[offset + 1] as u16) << 8u16)
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(
    ensures
        final(out)@ =~= old(out)@ + spec_u32_be_bytes(v),
))]
fn push_u32_be(out: &mut Vec<u8>, v: u32) {
    out.push(((v >> 24u32) & 0xFFu32) as u8);
    out.push(((v >> 16u32) & 0xFFu32) as u8);
    out.push(((v >> 8u32) & 0xFFu32) as u8);
    out.push((v & 0xFFu32) as u8);
}

#[inline(always)]
#[allow(clippy::manual_range_contains)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_is_printable_ascii(bytes@),
))]
fn is_printable_ascii(bytes: &[u8]) -> bool {
    let n = bytes.len();
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            n == bytes@.len(),
            0 <= i <= n,
            forall|k: int| 0 <= k < i ==> (0x20u8 <= #[trigger] bytes@[k] && bytes@[k] <= 0x7Eu8),
        decreases n - i,
    ))]
    while i < n {
        let b = bytes[i];
        if b < 0x20u8 || b > 0x7Eu8 {
            return false;
        }
        i += 1;
    }
    true
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        v < 64u8,
    ensures
        ret == spec_b64_encode_byte(v),
        spec_b64_decode_byte(ret) == v as int,
))]
const fn b64_encode_sextet(v: u8) -> u8 {
    if v < 26u8 {
        b'A' + v
    } else if v < 52u8 {
        b'a' + (v - 26u8)
    } else if v < 62u8 {
        b'0' + (v - 52u8)
    } else if v == 62u8 {
        b'+'
    } else {
        b'/'
    }
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (spec_b64_decode_byte(c) < 0) ==> ret is None,
        (spec_b64_decode_byte(c) >= 0) ==> (ret == Some(spec_b64_decode_byte(c) as u8)),
))]
const fn b64_decode_sextet(c: u8) -> Option<u8> {
    if c >= b'A' && c <= b'Z' {
        Some(c - b'A')
    } else if c >= b'a' && c <= b'z' {
        Some(c - b'a' + 26u8)
    } else if c >= b'0' && c <= b'9' {
        Some(c - b'0' + 52u8)
    } else if c == b'+' {
        Some(62u8)
    } else if c == b'/' {
        Some(63u8)
    } else {
        None
    }
}

/// Pure-Rust RFC 4648 standard Base64 encoder (verified total, zero bounds checks).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        input@.len() <= usize::MAX / 4 * 3,
    ensures
        ret@.len() == ((input@.len() + 2) / 3) * 4,
))]
pub fn encode_base64(input: &[u8]) -> Vec<u8> {
    let n = input.len();
    if n == 0 {
        return Vec::new();
    }
    let full_triples = n / 3;
    let rem = n % 3;
    let out_len = (full_triples + if rem > 0 { 1 } else { 0 }) * 4;
    let mut out: Vec<u8> = Vec::with_capacity(out_len);
    let mut i: usize = 0;

    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            n == input@.len(),
            0 <= i <= n,
            i % 3 == 0,
            out@.len() == (i / 3) * 4,
        decreases n - i,
    ))]
    while i < n && n - i >= 3 && i + 2 < n {
        let b2 = input[i + 2];
        let b1 = input[i + 1];
        let b0 = input[i];
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_b64_sextet_bounds(b0, b1, b2);
        }
        out.push(b64_encode_sextet(b0 >> 2u8));
        out.push(b64_encode_sextet(((b0 & 0x03u8) << 4u8) | (b1 >> 4u8)));
        out.push(b64_encode_sextet(((b1 & 0x0Fu8) << 2u8) | (b2 >> 6u8)));
        out.push(b64_encode_sextet(b2 & 0x3Fu8));
        i += 3;
    }

    if i < n && n - i == 1 {
        let b0 = input[i];
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_b64_sextet_bounds(b0, 0u8, 0u8);
        }
        out.push(b64_encode_sextet(b0 >> 2u8));
        out.push(b64_encode_sextet((b0 & 0x03u8) << 4u8));
        out.push(b'=');
        out.push(b'=');
    } else if i < n && n - i == 2 && i + 1 < n {
        let b1 = input[i + 1];
        let b0 = input[i];
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_b64_sextet_bounds(b0, b1, 0u8);
        }
        out.push(b64_encode_sextet(b0 >> 2u8));
        out.push(b64_encode_sextet(((b0 & 0x03u8) << 4u8) | (b1 >> 4u8)));
        out.push(b64_encode_sextet((b1 & 0x0Fu8) << 2u8));
        out.push(b'=');
    }

    out
}

/// Pure-Rust strict RFC 4648 standard Base64 decoder (verified total, zero bounds checks).
///
/// Rejects whitespace, non-alphabet bytes, non-multiple-of-4 length, misplaced `'='`,
/// and non-canonical non-zero padding bits.
#[allow(clippy::manual_is_multiple_of)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (input@.len() % 4 != 0) ==> (ret matches Err(OggOpusError::InvalidPicture)),
        (input@.len() == 0) ==> (ret matches Ok(v) && v@.len() == 0),
        ret matches Ok(v) ==> v@.len() <= (input@.len() / 4) * 3,
))]
pub fn decode_base64(input: &[u8]) -> Result<Vec<u8>, OggOpusError> {
    let n = input.len();
    if n == 0 {
        return Ok(Vec::new());
    }
    if n % 4 != 0 {
        return Err(OggOpusError::InvalidPicture);
    }
    let quanta = n / 4;
    let mut out: Vec<u8> = Vec::with_capacity(quanta * 3);
    let mut i: usize = 0;

    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            n == input@.len(),
            n % 4 == 0,
            0 <= i <= n,
            i % 4 == 0,
            out@.len() <= (i / 4) * 3,
        decreases n - i,
    ))]
    while n - i >= 4 && i + 3 < n {
        let c3 = input[i + 3];
        let c2 = input[i + 2];
        let c1 = input[i + 1];
        let c0 = input[i];
        let is_last = n - i == 4;

        let v0 = match b64_decode_sextet(c0) {
            Some(v) => v,
            None => return Err(OggOpusError::InvalidPicture),
        };
        let v1 = match b64_decode_sextet(c1) {
            Some(v) => v,
            None => return Err(OggOpusError::InvalidPicture),
        };

        if c2 == b'=' {
            if !is_last || c3 != b'=' || (v1 & 0x0Fu8) != 0u8 {
                return Err(OggOpusError::InvalidPicture);
            }
            out.push((v0 << 2u8) | (v1 >> 4u8));
        } else if c3 == b'=' {
            if !is_last {
                return Err(OggOpusError::InvalidPicture);
            }
            let v2 = match b64_decode_sextet(c2) {
                Some(v) => v,
                None => return Err(OggOpusError::InvalidPicture),
            };
            if (v2 & 0x03u8) != 0u8 {
                return Err(OggOpusError::InvalidPicture);
            }
            out.push((v0 << 2u8) | (v1 >> 4u8));
            out.push((v1 << 4u8) | (v2 >> 2u8));
        } else {
            let v2 = match b64_decode_sextet(c2) {
                Some(v) => v,
                None => return Err(OggOpusError::InvalidPicture),
            };
            let v3 = match b64_decode_sextet(c3) {
                Some(v) => v,
                None => return Err(OggOpusError::InvalidPicture),
            };
            out.push((v0 << 2u8) | (v1 >> 4u8));
            out.push((v1 << 4u8) | (v2 >> 2u8));
            out.push((v2 << 6u8) | v3);
        }

        i += 4;
    }

    Ok(out)
}

/// Parses a binary FLAC `METADATA_BLOCK_PICTURE` payload with anti-OOM BE `u32` guards.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (raw@.len() < 32) ==> (ret matches Err(OggOpusError::InvalidPicture)),
        ret matches Ok(p) ==> (
            spec_raw_picture_well_formed(&p)
            && raw@ =~= spec_raw_picture_serialized(&p)
        ),
))]
pub fn parse_picture_raw(raw: &[u8]) -> Result<RawPictureTag, OggOpusError> {
    if raw.len() < 32 {
        return Err(OggOpusError::InvalidPicture);
    }
    let picture_type = read_u32_be(raw, 0);
    if picture_type > MAX_PICTURE_TYPE {
        return Err(OggOpusError::InvalidPicture);
    }
    let mime_len = read_u32_be(raw, 4) as usize;
    let rem_after_mime_len = raw.len() - 8;
    if mime_len > rem_after_mime_len || rem_after_mime_len - mime_len < 24 {
        return Err(OggOpusError::InvalidPicture);
    }
    let mime_end = 8 + mime_len;
    let mime_type = copy_range_to_vec(raw, 8, mime_end);
    if !is_printable_ascii(&mime_type) {
        return Err(OggOpusError::InvalidPicture);
    }
    if mime_end + 3 >= raw.len() {
        return Err(OggOpusError::InvalidPicture);
    }

    let desc_len = read_u32_be(raw, mime_end) as usize;
    let desc_start = mime_end + 4;
    let rem_after_desc_len = raw.len() - desc_start;
    if desc_len > rem_after_desc_len || rem_after_desc_len - desc_len < 20 {
        return Err(OggOpusError::InvalidPicture);
    }
    let desc_end = desc_start + desc_len;
    let description = copy_range_to_vec(raw, desc_start, desc_end);
    if !is_valid_utf8(&description) {
        return Err(OggOpusError::InvalidPicture);
    }
    if desc_end + 19 >= raw.len() {
        return Err(OggOpusError::InvalidPicture);
    }

    let data_len = read_u32_be(raw, desc_end + 16) as usize;
    let width = read_u32_be(raw, desc_end);
    let height = read_u32_be(raw, desc_end + 4);
    let depth = read_u32_be(raw, desc_end + 8);
    let colors = read_u32_be(raw, desc_end + 12);
    let data_start = desc_end + 20;
    if data_len != raw.len() - data_start {
        return Err(OggOpusError::InvalidPicture);
    }
    let data = copy_range_to_vec(raw, data_start, raw.len());

    let parsed = RawPictureTag {
        picture_type,
        mime_type,
        description,
        width,
        height,
        depth,
        colors,
        data,
    };

    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_u32_be_bytes_inverse(raw@[0], raw@[1], raw@[2], raw@[3]);
        lemma_u32_be_bytes_inverse(raw@[4], raw@[5], raw@[6], raw@[7]);
        lemma_u32_be_bytes_inverse(
            raw@[mime_end as int],
            raw@[mime_end as int + 1],
            raw@[mime_end as int + 2],
            raw@[mime_end as int + 3],
        );
        lemma_u32_be_bytes_inverse(
            raw@[desc_end as int],
            raw@[desc_end as int + 1],
            raw@[desc_end as int + 2],
            raw@[desc_end as int + 3],
        );
        lemma_u32_be_bytes_inverse(
            raw@[(desc_end + 4) as int],
            raw@[(desc_end + 5) as int],
            raw@[(desc_end + 6) as int],
            raw@[(desc_end + 7) as int],
        );
        lemma_u32_be_bytes_inverse(
            raw@[(desc_end + 8) as int],
            raw@[(desc_end + 9) as int],
            raw@[(desc_end + 10) as int],
            raw@[(desc_end + 11) as int],
        );
        lemma_u32_be_bytes_inverse(
            raw@[(desc_end + 12) as int],
            raw@[(desc_end + 13) as int],
            raw@[(desc_end + 14) as int],
            raw@[(desc_end + 15) as int],
        );
        lemma_u32_be_bytes_inverse(
            raw@[(desc_end + 16) as int],
            raw@[(desc_end + 17) as int],
            raw@[(desc_end + 18) as int],
            raw@[(desc_end + 19) as int],
        );
        assert(spec_u32_be_bytes(picture_type) =~= raw@.subrange(0, 4));
        assert(spec_u32_be_bytes(mime_len as u32) =~= raw@.subrange(4, 8));
        assert(spec_u32_be_bytes(desc_len as u32) =~= raw@.subrange(mime_end as int, desc_start as int));
        assert(spec_u32_be_bytes(width) =~= raw@.subrange(desc_end as int, (desc_end + 4) as int));
        assert(spec_u32_be_bytes(height) =~= raw@.subrange((desc_end + 4) as int, (desc_end + 8) as int));
        assert(spec_u32_be_bytes(depth) =~= raw@.subrange((desc_end + 8) as int, (desc_end + 12) as int));
        assert(spec_u32_be_bytes(colors) =~= raw@.subrange((desc_end + 12) as int, (desc_end + 16) as int));
        assert(spec_u32_be_bytes(data_len as u32) =~= raw@.subrange((desc_end + 16) as int, data_start as int));
        assert(raw@ =~= spec_raw_picture_serialized(&parsed));
    }

    Ok(parsed)
}

/// Serializes a byte-level [`RawPictureTag`] to its binary FLAC `METADATA_BLOCK_PICTURE` form.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        spec_raw_picture_well_formed(pic) <==> ret is Ok,
        ret matches Ok(bytes) ==> bytes@ =~= spec_raw_picture_serialized(pic),
))]
pub fn serialize_picture_raw(pic: &RawPictureTag) -> Result<Vec<u8>, OggOpusError> {
    if pic.picture_type > MAX_PICTURE_TYPE
        || pic.mime_type.len() > (u32::MAX as usize)
        || pic.description.len() > (u32::MAX as usize)
        || pic.data.len() > (u32::MAX as usize)
        || !is_printable_ascii(&pic.mime_type)
    {
        return Err(OggOpusError::InvalidPicture);
    }
    let l1 = match 32usize.checked_add(pic.mime_type.len()) {
        Some(v) => v,
        None => return Err(OggOpusError::InvalidPicture),
    };
    let l2 = match l1.checked_add(pic.description.len()) {
        Some(v) => v,
        None => return Err(OggOpusError::InvalidPicture),
    };
    let total_len = match l2.checked_add(pic.data.len()) {
        Some(v) => v,
        None => return Err(OggOpusError::InvalidPicture),
    };

    let mut out: Vec<u8> = Vec::with_capacity(total_len);
    push_u32_be(&mut out, pic.picture_type);
    push_u32_be(&mut out, pic.mime_type.len() as u32);
    out.extend_from_slice(&pic.mime_type);
    push_u32_be(&mut out, pic.description.len() as u32);
    out.extend_from_slice(&pic.description);
    push_u32_be(&mut out, pic.width);
    push_u32_be(&mut out, pic.height);
    push_u32_be(&mut out, pic.depth);
    push_u32_be(&mut out, pic.colors);
    push_u32_be(&mut out, pic.data.len() as u32);
    out.extend_from_slice(&pic.data);

    #[cfg(verus_keep_ghost)]
    proof! {
        assert(out@ =~= spec_raw_picture_serialized(pic));
    }

    Ok(out)
}

/// Verified round-trip witness for FLAC binary `METADATA_BLOCK_PICTURE` framing.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        spec_raw_picture_well_formed(pic),
    ensures
        ret matches Ok(parsed) ==> spec_raw_picture_eq(&parsed, pic),
))]
pub fn verified_picture_roundtrip(pic: &RawPictureTag) -> Result<RawPictureTag, OggOpusError> {
    let bytes = serialize_picture_raw(pic)?;
    let parsed = parse_picture_raw(&bytes)?;
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_raw_picture_serialized_injective(&parsed, pic);
    }
    Ok(parsed)
}

/// Computes IEEE 802.3 reflected CRC32 (`0xEDB8_8320`) used by PNG chunk validation.
fn png_crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    let mut i: usize = 0;
    while i < data.len() {
        crc ^= data[i] as u32;
        let mut bit: u8 = 0;
        while bit < 8 {
            if (crc & 1u32) != 0 {
                crc = (crc >> 1u32) ^ 0xEDB8_8320u32;
            } else {
                crc >>= 1u32;
            }
            bit += 1;
        }
        i += 1;
    }
    !crc
}

/// Extracts intrinsic image info from a PNG byte stream (signature + IHDR + CRC + PLTE).
pub fn parse_png_info(data: &[u8]) -> Option<ImageInfo> {
    if data.len() < 33 {
        return None;
    }
    if data[0] != 0x89u8
        || data[1] != b'P'
        || data[2] != b'N'
        || data[3] != b'G'
        || data[4] != 0x0Du8
        || data[5] != 0x0Au8
        || data[6] != 0x1Au8
        || data[7] != 0x0Au8
    {
        return None;
    }
    let ihdr_len = read_u32_be(data, 8);
    if ihdr_len != 13
        || data[12] != b'I'
        || data[13] != b'H'
        || data[14] != b'D'
        || data[15] != b'R'
    {
        return None;
    }
    let stored_crc = read_u32_be(data, 29);
    let ihdr_slice = data.get(12..29)?;
    if png_crc32(ihdr_slice) != stored_crc {
        return None;
    }

    let width = read_u32_be(data, 16);
    let height = read_u32_be(data, 20);
    let bit_depth = data[24];
    let color_type = data[25];
    let compression = data[26];
    let filter = data[27];
    let interlace = data[28];

    if width == 0 || height == 0 || compression != 0 || filter != 0 || interlace > 1 {
        return None;
    }

    let (depth, colors) = match color_type {
        0 => match bit_depth {
            1 | 2 | 4 | 8 | 16 => (bit_depth as u32, 0u32),
            _ => return None,
        },
        2 => match bit_depth {
            8 | 16 => ((bit_depth as u32) * 3, 0u32),
            _ => return None,
        },
        3 => {
            if !matches!(bit_depth, 1 | 2 | 4 | 8) {
                return None;
            }
            let mut pos: usize = 8;
            let mut plte_colors: Option<u32> = None;
            while pos <= data.len() && data.len() - pos >= 12 {
                let clen = read_u32_be(data, pos) as usize;
                let rem = data.len() - pos - 12;
                if clen > rem {
                    return None;
                }
                if data[pos + 4] == b'P'
                    && data[pos + 5] == b'L'
                    && data[pos + 6] == b'T'
                    && data[pos + 7] == b'E'
                {
                    let max_plte_bytes = 3usize << (bit_depth as u32);
                    if clen == 0 || !clen.is_multiple_of(3) || clen > max_plte_bytes {
                        return None;
                    }
                    plte_colors = Some((clen / 3) as u32);
                    break;
                }
                if data[pos + 4] == b'I'
                    && data[pos + 5] == b'E'
                    && data[pos + 6] == b'N'
                    && data[pos + 7] == b'D'
                {
                    break;
                }
                pos += 12 + clen;
            }
            (24u32, plte_colors?)
        }
        4 => match bit_depth {
            8 | 16 => ((bit_depth as u32) * 2, 0u32),
            _ => return None,
        },
        6 => match bit_depth {
            8 | 16 => ((bit_depth as u32) * 4, 0u32),
            _ => return None,
        },
        _ => return None,
    };

    Some(ImageInfo {
        format: ImageFormat::Png,
        width,
        height,
        depth,
        colors,
    })
}

/// Extracts intrinsic image info from a JPEG byte stream (SOI + marker scan to SOF0..SOF15).
pub fn parse_jpeg_info(data: &[u8]) -> Option<ImageInfo> {
    if data.len() < 4 || data[0] != 0xFFu8 || data[1] != 0xD8u8 {
        return None;
    }
    let n = data.len();
    let mut pos: usize = 2;

    while pos < n {
        if data[pos] != 0xFFu8 {
            return None;
        }
        while pos < n && data[pos] == 0xFFu8 {
            pos += 1;
        }
        if pos >= n {
            return None;
        }
        let marker = data[pos];
        pos += 1;

        if marker == 0x01u8 || (0xD0u8..=0xD7u8).contains(&marker) {
            continue;
        }
        if marker == 0x00u8 || marker == 0xD8u8 || marker == 0xD9u8 || marker == 0xDAu8 {
            return None;
        }
        if n - pos < 2 {
            return None;
        }
        let seg_len = read_u16_be(data, pos) as usize;
        if seg_len < 2 || seg_len > n - pos {
            return None;
        }

        let is_sof = matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );
        if is_sof {
            if seg_len < 8 || n - pos < 8 || pos + 7 >= n {
                return None;
            }
            let components = data[pos + 7] as u32;
            let width = read_u16_be(data, pos + 5) as u32;
            let height = read_u16_be(data, pos + 3) as u32;
            let precision = data[pos + 2] as u32;
            if width == 0 || height == 0 || components == 0 {
                return None;
            }
            return Some(ImageInfo {
                format: ImageFormat::Jpeg,
                width,
                height,
                depth: precision.saturating_mul(components),
                colors: 0,
            });
        }

        pos += seg_len;
    }

    None
}

/// Extracts intrinsic image info from a GIF87a / GIF89a byte stream.
pub fn parse_gif_info(data: &[u8]) -> Option<ImageInfo> {
    if data.len() < 14 {
        return None;
    }
    let valid_magic = data[0] == b'G'
        && data[1] == b'I'
        && data[2] == b'F'
        && data[3] == b'8'
        && (data[4] == b'7' || data[4] == b'9')
        && data[5] == b'a';
    if !valid_magic {
        return None;
    }
    let width = read_u16_le_checked(data, 6) as u32;
    let height = read_u16_le_checked(data, 8) as u32;
    if width == 0 || height == 0 {
        return None;
    }
    let packed = data[10];
    let colors = if (packed & 0x80u8) != 0 {
        1u32 << ((packed & 0x07u8) + 1u8)
    } else {
        0u32
    };
    Some(ImageInfo {
        format: ImageFormat::Gif,
        width,
        height,
        depth: 24,
        colors,
    })
}

/// Detects PNG, JPEG, or GIF image metadata from raw bytes.
pub fn parse_image_info(data: &[u8]) -> Option<ImageInfo> {
    if let Some(info) = parse_png_info(data) {
        return Some(info);
    }
    if let Some(info) = parse_jpeg_info(data) {
        return Some(info);
    }
    parse_gif_info(data)
}

/// Extracts actual `(width, height)` dimensions from PNG, JPEG, or GIF bytes.
pub fn parse_image_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    parse_image_info(data).map(|info| (info.width, info.height))
}

impl OpusPictureTag {
    /// Parses a binary FLAC `METADATA_BLOCK_PICTURE` payload into an [`OpusPictureTag`].
    pub fn parse_bytes(raw: &[u8]) -> Result<Self, OggOpusError> {
        let parsed = parse_picture_raw(raw)?;
        let mime_type = match String::from_utf8(parsed.mime_type) {
            Ok(s) => s,
            Err(_) => return Err(OggOpusError::InvalidPicture),
        };
        let description = match String::from_utf8(parsed.description) {
            Ok(s) => s,
            Err(_) => return Err(OggOpusError::InvalidPicture),
        };
        Ok(Self {
            picture_type: parsed.picture_type,
            mime_type,
            description,
            width: parsed.width,
            height: parsed.height,
            depth: parsed.depth,
            colors: parsed.colors,
            data: parsed.data,
        })
    }

    /// Serializes this [`OpusPictureTag`] to its binary FLAC `METADATA_BLOCK_PICTURE` bytes.
    pub fn to_bytes(&self) -> Result<Vec<u8>, OggOpusError> {
        let raw = RawPictureTag {
            picture_type: self.picture_type,
            mime_type: self.mime_type.as_bytes().to_vec(),
            description: self.description.as_bytes().to_vec(),
            width: self.width,
            height: self.height,
            depth: self.depth,
            colors: self.colors,
            data: self.data.clone(),
        };
        serialize_picture_raw(&raw)
    }

    /// Decodes a Base64-encoded `METADATA_BLOCK_PICTURE` comment value.
    pub fn parse_base64(value: &str) -> Result<Self, OggOpusError> {
        let raw = decode_base64(value.as_bytes())?;
        Self::parse_bytes(&raw)
    }

    /// Encodes this [`OpusPictureTag`] as a Base64 `METADATA_BLOCK_PICTURE` comment value.
    pub fn to_base64(&self) -> Result<String, OggOpusError> {
        let bytes = self.to_bytes()?;
        if bytes.len() > (usize::MAX / 4) * 3 {
            return Err(OggOpusError::InvalidPicture);
        }
        let b64 = encode_base64(&bytes);
        match String::from_utf8(b64) {
            Ok(s) => Ok(s),
            Err(_) => Err(OggOpusError::InvalidPicture),
        }
    }
}

/// Validation issues detected on `METADATA_BLOCK_PICTURE` tags (for `opusinfo` and encoders).
#[cfg(not(verus_keep_ghost))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PictureDiagnostic {
    InvalidPictureType(u32),
    InvalidIconMime(String),
    InvalidIconDimensions { width: u32, height: u32 },
    InvalidImageData,
    MimeMismatch { declared: String, detected: &'static str },
    DimensionMismatch { declared: (u32, u32), actual: (u32, u32) },
    DuplicateSingletonType(u32),
}

#[cfg(not(verus_keep_ghost))]
impl PictureDiagnostic {
    /// Formats a human-readable diagnostic description.
    pub fn message(&self) -> String {
        match self {
            Self::InvalidPictureType(t) => format!("invalid picture type {t} (must be 0..=20)"),
            Self::InvalidIconMime(m) => {
                format!("picture type 1 (32x32 file icon) requires image/png MIME type, got '{m}'")
            }
            Self::InvalidIconDimensions { width, height } => {
                format!("picture type 1 (file icon) must be 32x32, got {width}x{height}")
            }
            Self::InvalidImageData => {
                String::from("unrecognized or corrupt embedded image payload")
            }
            Self::MimeMismatch { declared, detected } => {
                format!("declared MIME type '{declared}' does not match detected '{detected}'")
            }
            Self::DimensionMismatch { declared, actual } => {
                format!(
                    "declared dimensions {}x{} do not match actual image dimensions {}x{}",
                    declared.0, declared.1, actual.0, actual.1
                )
            }
            Self::DuplicateSingletonType(t) => {
                format!("duplicate picture of singleton type {t}")
            }
        }
    }
}

/// Validates a single [`OpusPictureTag`] (type bounds, type-1 32×32 PNG rule, image header
/// magic & actual dimension cross-check).
#[cfg(not(verus_keep_ghost))]
pub fn validate_picture(pic: &OpusPictureTag) -> Vec<PictureDiagnostic> {
    let mut diags = Vec::new();
    if pic.picture_type > MAX_PICTURE_TYPE {
        diags.push(PictureDiagnostic::InvalidPictureType(pic.picture_type));
    }

    if pic.mime_type == "-->" {
        if pic.picture_type == 1 {
            diags.push(PictureDiagnostic::InvalidIconMime(pic.mime_type.clone()));
        }
        return diags;
    }

    if pic.picture_type == 1 && !pic.mime_type.eq_ignore_ascii_case("image/png") {
        diags.push(PictureDiagnostic::InvalidIconMime(pic.mime_type.clone()));
    }

    if let Some(info) = parse_image_info(&pic.data) {
        if !pic.mime_type.is_empty() && !pic.mime_type.eq_ignore_ascii_case(info.mime()) {
            diags.push(PictureDiagnostic::MimeMismatch {
                declared: pic.mime_type.clone(),
                detected: info.mime(),
            });
        }
        if (pic.width != 0 && pic.width != info.width)
            || (pic.height != 0 && pic.height != info.height)
        {
            diags.push(PictureDiagnostic::DimensionMismatch {
                declared: (pic.width, pic.height),
                actual: (info.width, info.height),
            });
        }
        if pic.picture_type == 1 && (info.width != 32 || info.height != 32) {
            diags.push(PictureDiagnostic::InvalidIconDimensions {
                width: info.width,
                height: info.height,
            });
        }
    } else {
        diags.push(PictureDiagnostic::InvalidImageData);
        if pic.picture_type == 1
            && ((pic.width != 0 && pic.width != 32) || (pic.height != 0 && pic.height != 32))
        {
            diags.push(PictureDiagnostic::InvalidIconDimensions {
                width: pic.width,
                height: pic.height,
            });
        }
    }

    diags
}

/// Validates a slice of [`OpusPictureTag`]s, including duplicate singleton type 1 and type 2 checks.
#[cfg(not(verus_keep_ghost))]
pub fn validate_pictures(pics: &[OpusPictureTag]) -> Vec<PictureDiagnostic> {
    let mut diags = Vec::new();
    let mut seen_type1 = false;
    let mut seen_type2 = false;
    for pic in pics {
        diags.extend(validate_picture(pic));
        if pic.picture_type == 1 {
            if seen_type1 {
                diags.push(PictureDiagnostic::DuplicateSingletonType(1));
            }
            seen_type1 = true;
        } else if pic.picture_type == 2 {
            if seen_type2 {
                diags.push(PictureDiagnostic::DuplicateSingletonType(2));
            }
            seen_type2 = true;
        }
    }
    diags
}
