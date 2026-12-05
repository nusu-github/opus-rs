//! RFC 3533 `OggPage` and `OggPacket` types, parser, serializer, and Verus Q1 proofs
//! (Theorem 2B round-trip bijection and Theorem 3 page size bounds & total parsing).

use alloc::vec::Vec;

use crate::crc::{ogg_crc32_range, ogg_crc32_update};
use crate::{FLAG_BOS, FLAG_CONTINUED, FLAG_EOS, MAX_BODY_SIZE, OggError};

#[cfg(verus_keep_ghost)]
use crate::crc::{lemma_crc_seq_concat, spec_crc_seq};
#[cfg(verus_keep_ghost)]
use crate::lacing::{lemma_sum_bytes_bounds, spec_sum_bytes};
#[cfg(verus_keep_ghost)]
use crate::{MAX_HEADER_SIZE, MAX_PAGE_SIZE};
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// An RFC 3533 Ogg page.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OggPage {
    pub version: u8,
    pub header_type: u8,
    pub granule_position: i64,
    pub bitstream_serial_number: u32,
    pub page_sequence_number: u32,
    pub checksum: u32,
    pub segment_table: Vec<u8>,
    pub body: Vec<u8>,
}

/// A logical Ogg packet reassembled from one or more pages.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OggPacket {
    pub data: Vec<u8>,
    pub bos: bool,
    pub eos: bool,
    pub granule_position: i64,
    pub packet_no: i64,
}

#[cfg(verus_keep_ghost)]
verus! {

/// RFC 3533 page size constant identities.
pub proof fn lemma_size_constants()
    ensures
        MAX_HEADER_SIZE == 282,
        MAX_BODY_SIZE == 65025,
        MAX_PAGE_SIZE == 65307,
        MAX_HEADER_SIZE == 27 + 255,
        MAX_BODY_SIZE == 255 * 255,
        MAX_PAGE_SIZE == MAX_HEADER_SIZE + MAX_BODY_SIZE,
{}

pub open spec fn spec_u32_le_bytes(v: u32) -> Seq<u8> {
    seq![
        (v & 0xFFu32) as u8,
        ((v >> 8u32) & 0xFFu32) as u8,
        ((v >> 16u32) & 0xFFu32) as u8,
        ((v >> 24u32) & 0xFFu32) as u8,
    ]
}

pub open spec fn spec_u32_from_le(b0: u8, b1: u8, b2: u8, b3: u8) -> u32 {
    (b0 as u32)
        | ((b1 as u32) << 8u32)
        | ((b2 as u32) << 16u32)
        | ((b3 as u32) << 24u32)
}

pub open spec fn spec_u64_le_bytes(v: u64) -> Seq<u8> {
    seq![
        (v & 0xFFu64) as u8,
        ((v >> 8u64) & 0xFFu64) as u8,
        ((v >> 16u64) & 0xFFu64) as u8,
        ((v >> 24u64) & 0xFFu64) as u8,
        ((v >> 32u64) & 0xFFu64) as u8,
        ((v >> 40u64) & 0xFFu64) as u8,
        ((v >> 48u64) & 0xFFu64) as u8,
        ((v >> 56u64) & 0xFFu64) as u8,
    ]
}

pub open spec fn spec_u64_from_le(
    b0: u8, b1: u8, b2: u8, b3: u8,
    b4: u8, b5: u8, b6: u8, b7: u8,
) -> u64 {
    (b0 as u64)
        | ((b1 as u64) << 8u64)
        | ((b2 as u64) << 16u64)
        | ((b3 as u64) << 24u64)
        | ((b4 as u64) << 32u64)
        | ((b5 as u64) << 40u64)
        | ((b6 as u64) << 48u64)
        | ((b7 as u64) << 56u64)
}

pub proof fn lemma_u32_le_roundtrip(v: u32)
    ensures
        spec_u32_from_le(
            (v & 0xFFu32) as u8,
            ((v >> 8u32) & 0xFFu32) as u8,
            ((v >> 16u32) & 0xFFu32) as u8,
            ((v >> 24u32) & 0xFFu32) as u8,
        ) == v,
{
    assert(
        spec_u32_from_le(
            (v & 0xFFu32) as u8,
            ((v >> 8u32) & 0xFFu32) as u8,
            ((v >> 16u32) & 0xFFu32) as u8,
            ((v >> 24u32) & 0xFFu32) as u8,
        ) == v
    ) by (bit_vector);
}

pub proof fn lemma_u32_le_bytes_zero()
    ensures
        spec_u32_le_bytes(0u32) =~= seq![0u8, 0u8, 0u8, 0u8],
{
    assert((0u32 & 0xFFu32) as u8 == 0u8) by (bit_vector);
    assert(((0u32 >> 8u32) & 0xFFu32) as u8 == 0u8) by (bit_vector);
    assert(((0u32 >> 16u32) & 0xFFu32) as u8 == 0u8) by (bit_vector);
    assert(((0u32 >> 24u32) & 0xFFu32) as u8 == 0u8) by (bit_vector);
}

pub proof fn lemma_u32_le_bytes_inverse(b0: u8, b1: u8, b2: u8, b3: u8)
    ensures
        spec_u32_le_bytes(spec_u32_from_le(b0, b1, b2, b3)) =~= seq![b0, b1, b2, b3],
{
    let v = spec_u32_from_le(b0, b1, b2, b3);
    assert((spec_u32_from_le(b0, b1, b2, b3) & 0xFFu32) as u8 == b0) by (bit_vector);
    assert(((spec_u32_from_le(b0, b1, b2, b3) >> 8u32) & 0xFFu32) as u8 == b1) by (bit_vector);
    assert(((spec_u32_from_le(b0, b1, b2, b3) >> 16u32) & 0xFFu32) as u8 == b2) by (bit_vector);
    assert(((spec_u32_from_le(b0, b1, b2, b3) >> 24u32) & 0xFFu32) as u8 == b3) by (bit_vector);
    assert(spec_u32_le_bytes(v) =~= seq![b0, b1, b2, b3]);
}

pub proof fn lemma_i64_le_roundtrip(v: i64)
    ensures
        (spec_u64_from_le(
            ((v as u64) & 0xFFu64) as u8,
            (((v as u64) >> 8u64) & 0xFFu64) as u8,
            (((v as u64) >> 16u64) & 0xFFu64) as u8,
            (((v as u64) >> 24u64) & 0xFFu64) as u8,
            (((v as u64) >> 32u64) & 0xFFu64) as u8,
            (((v as u64) >> 40u64) & 0xFFu64) as u8,
            (((v as u64) >> 48u64) & 0xFFu64) as u8,
            (((v as u64) >> 56u64) & 0xFFu64) as u8,
        ) as i64) == v,
{
    assert(
        (spec_u64_from_le(
            ((v as u64) & 0xFFu64) as u8,
            (((v as u64) >> 8u64) & 0xFFu64) as u8,
            (((v as u64) >> 16u64) & 0xFFu64) as u8,
            (((v as u64) >> 24u64) & 0xFFu64) as u8,
            (((v as u64) >> 32u64) & 0xFFu64) as u8,
            (((v as u64) >> 40u64) & 0xFFu64) as u8,
            (((v as u64) >> 48u64) & 0xFFu64) as u8,
            (((v as u64) >> 56u64) & 0xFFu64) as u8,
        ) as i64) == v
    ) by (bit_vector);
}

pub proof fn lemma_i64_le_bytes_inverse(
    b0: u8, b1: u8, b2: u8, b3: u8,
    b4: u8, b5: u8, b6: u8, b7: u8,
)
    ensures
        spec_u64_le_bytes((spec_u64_from_le(b0, b1, b2, b3, b4, b5, b6, b7) as i64) as u64)
            =~= seq![b0, b1, b2, b3, b4, b5, b6, b7],
{
    assert((((spec_u64_from_le(b0, b1, b2, b3, b4, b5, b6, b7) as i64) as u64) & 0xFFu64) as u8 == b0) by (bit_vector);
    assert(((((spec_u64_from_le(b0, b1, b2, b3, b4, b5, b6, b7) as i64) as u64) >> 8u64) & 0xFFu64) as u8 == b1) by (bit_vector);
    assert(((((spec_u64_from_le(b0, b1, b2, b3, b4, b5, b6, b7) as i64) as u64) >> 16u64) & 0xFFu64) as u8 == b2) by (bit_vector);
    assert(((((spec_u64_from_le(b0, b1, b2, b3, b4, b5, b6, b7) as i64) as u64) >> 24u64) & 0xFFu64) as u8 == b3) by (bit_vector);
    assert(((((spec_u64_from_le(b0, b1, b2, b3, b4, b5, b6, b7) as i64) as u64) >> 32u64) & 0xFFu64) as u8 == b4) by (bit_vector);
    assert(((((spec_u64_from_le(b0, b1, b2, b3, b4, b5, b6, b7) as i64) as u64) >> 40u64) & 0xFFu64) as u8 == b5) by (bit_vector);
    assert(((((spec_u64_from_le(b0, b1, b2, b3, b4, b5, b6, b7) as i64) as u64) >> 48u64) & 0xFFu64) as u8 == b6) by (bit_vector);
    assert(((((spec_u64_from_le(b0, b1, b2, b3, b4, b5, b6, b7) as i64) as u64) >> 56u64) & 0xFFu64) as u8 == b7) by (bit_vector);
}

pub open spec fn spec_page_well_formed(page: &OggPage) -> bool {
    page.version == 0u8
        && page.segment_table@.len() <= 255
        && page.body@.len() == spec_sum_bytes(page.segment_table@)
}

pub open spec fn spec_page_header_prefix(page: &OggPage) -> Seq<u8> {
    seq![0x4Fu8, 0x67u8, 0x67u8, 0x53u8, page.version, page.header_type]
        + spec_u64_le_bytes(page.granule_position as u64)
        + spec_u32_le_bytes(page.bitstream_serial_number)
        + spec_u32_le_bytes(page.page_sequence_number)
}

pub open spec fn spec_page_tail(page: &OggPage) -> Seq<u8> {
    seq![page.segment_table@.len() as u8] + page.segment_table@ + page.body@
}

pub open spec fn spec_page_bytes_with_crc(page: &OggPage, crc: u32) -> Seq<u8> {
    spec_page_header_prefix(page) + spec_u32_le_bytes(crc) + spec_page_tail(page)
}

pub open spec fn spec_page_crc(page: &OggPage) -> u32 {
    spec_crc_seq(spec_page_bytes_with_crc(page, 0u32))
}

pub open spec fn spec_page_serialized(page: &OggPage) -> Seq<u8> {
    spec_page_bytes_with_crc(page, spec_page_crc(page))
}

pub open spec fn spec_bytes_valid_page_prefix(bytes: Seq<u8>) -> bool {
    bytes.len() >= 27
        && bytes[0] == 0x4Fu8 && bytes[1] == 0x67u8 && bytes[2] == 0x67u8 && bytes[3] == 0x53u8
        && bytes[4] == 0u8
        && ({
            let header_len: int = 27 + (bytes[26] as int);
            bytes.len() >= header_len
                && ({
                    let body_len = spec_sum_bytes(bytes.subrange(27, header_len));
                    let total_len = header_len + body_len;
                    bytes.len() >= total_len
                        && spec_u32_from_le(bytes[22], bytes[23], bytes[24], bytes[25])
                            == spec_crc_seq(
                                bytes.subrange(0, 22)
                                    + seq![0u8, 0u8, 0u8, 0u8]
                                    + bytes.subrange(26, total_len)
                            )
                })
        })
}

pub open spec fn spec_page_total_len(bytes: Seq<u8>) -> int {
    let header_len: int = 27 + (bytes[26] as int);
    header_len + spec_sum_bytes(bytes.subrange(27, header_len))
}

pub proof fn lemma_serialized_page_valid_prefix(page: &OggPage, bytes: Seq<u8>)
    requires
        spec_page_well_formed(page),
        bytes =~= spec_page_serialized(page),
    ensures
        spec_bytes_valid_page_prefix(bytes),
        spec_page_total_len(bytes) == bytes.len(),
        bytes.len() == 27 + page.segment_table@.len() + page.body@.len(),
        bytes.len() <= MAX_PAGE_SIZE,
        bytes[5] == page.header_type,
        spec_u64_from_le(
            bytes[6], bytes[7], bytes[8], bytes[9],
            bytes[10], bytes[11], bytes[12], bytes[13],
        ) as i64 == page.granule_position,
        spec_u32_from_le(bytes[14], bytes[15], bytes[16], bytes[17]) == page.bitstream_serial_number,
        spec_u32_from_le(bytes[18], bytes[19], bytes[20], bytes[21]) == page.page_sequence_number,
        spec_u32_from_le(bytes[22], bytes[23], bytes[24], bytes[25]) == spec_page_crc(page),
        bytes[26] as int == page.segment_table@.len(),
        bytes.subrange(27, (27 + page.segment_table@.len()) as int) =~= page.segment_table@,
        bytes.subrange((27 + page.segment_table@.len()) as int, bytes.len() as int) =~= page.body@,
{
    lemma_sum_bytes_bounds(page.segment_table@);
    lemma_i64_le_roundtrip(page.granule_position);
    lemma_u32_le_roundtrip(page.bitstream_serial_number);
    lemma_u32_le_roundtrip(page.page_sequence_number);
    lemma_u32_le_roundtrip(spec_page_crc(page));
    lemma_u32_le_bytes_zero();
    let seg_end: int = (27 + page.segment_table@.len()) as int;
    assert(bytes.subrange(0, 22) =~= spec_page_header_prefix(page));
    assert(bytes.subrange(26, bytes.len() as int) =~= spec_page_tail(page));
    assert(bytes.subrange(27, seg_end) =~= page.segment_table@);
    assert(bytes.subrange(seg_end, bytes.len() as int) =~= page.body@);
    assert(
        bytes.subrange(0, 22) + seq![0u8, 0u8, 0u8, 0u8] + bytes.subrange(26, bytes.len() as int)
            =~= spec_page_bytes_with_crc(page, 0u32)
    );
}

} // verus!

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        offset + 4 <= data@.len(),
    ensures
        ret == spec_u32_from_le(
            data@[offset as int],
            data@[offset + 1],
            data@[offset + 2],
            data@[offset + 3],
        ),
))]
fn read_u32_le(data: &[u8], offset: usize) -> u32 {
    let b0 = data[offset] as u32;
    let b1 = data[offset + 1] as u32;
    let b2 = data[offset + 2] as u32;
    let b3 = data[offset + 3] as u32;
    b0 | (b1 << 8u32) | (b2 << 16u32) | (b3 << 24u32)
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        offset + 8 <= data@.len(),
    ensures
        ret == spec_u64_from_le(
            data@[offset as int],
            data@[offset + 1],
            data@[offset + 2],
            data@[offset + 3],
            data@[offset + 4],
            data@[offset + 5],
            data@[offset + 6],
            data@[offset + 7],
        ) as i64,
))]
fn read_i64_le(data: &[u8], offset: usize) -> i64 {
    let b0 = data[offset] as u64;
    let b1 = data[offset + 1] as u64;
    let b2 = data[offset + 2] as u64;
    let b3 = data[offset + 3] as u64;
    let b4 = data[offset + 4] as u64;
    let b5 = data[offset + 5] as u64;
    let b6 = data[offset + 6] as u64;
    let b7 = data[offset + 7] as u64;
    (b0 | (b1 << 8u64)
        | (b2 << 16u64)
        | (b3 << 24u64)
        | (b4 << 32u64)
        | (b5 << 40u64)
        | (b6 << 48u64)
        | (b7 << 56u64)) as i64
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        start <= end <= data@.len(),
        end - start <= 255,
    ensures
        ret as int == spec_sum_bytes(data@.subrange(start as int, end as int)),
        ret <= MAX_BODY_SIZE,
))]
pub(crate) fn sum_segment_table_range(data: &[u8], start: usize, end: usize) -> usize {
    let bound = if end <= data.len() { end } else { data.len() };
    let mut i: usize = if start <= bound { start } else { bound };
    let mut total: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            bound == end,
            start <= i <= bound,
            bound <= data@.len(),
            bound - start <= 255,
            total as int == spec_sum_bytes(data@.subrange(start as int, i as int)),
            total <= 255 * (i - start),
        decreases bound - i,
    ))]
    while i < bound {
        let b = data[i];
        #[cfg(verus_keep_ghost)]
        proof! {
            let next = data@.subrange(start as int, (i + 1) as int);
            assert(next.drop_last() =~= data@.subrange(start as int, i as int));
            assert(next.last() == b);
        }
        total += b as usize;
        i += 1;
    }
    total
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        27 <= total_len <= bytes@.len(),
    ensures
        ret == spec_crc_seq(
            bytes@.subrange(0, 22)
                + seq![0u8, 0u8, 0u8, 0u8]
                + bytes@.subrange(26, total_len as int)
        ),
))]
fn compute_page_crc_from_slice(bytes: &[u8], total_len: usize) -> u32 {
    let zeros: [u8; 4] = [0u8, 0u8, 0u8, 0u8];
    let c1 = ogg_crc32_range(0u32, bytes, 0, 22);
    let c2 = ogg_crc32_update(c1, &zeros);
    let c3 = ogg_crc32_range(c2, bytes, 26, total_len);
    #[cfg(verus_keep_ghost)]
    proof! {
        let s1 = bytes@.subrange(0, 22);
        let z = seq![0u8, 0u8, 0u8, 0u8];
        let s3 = bytes@.subrange(26, total_len as int);
        assert((&zeros)@ =~= z);
        lemma_crc_seq_concat(0u32, s1, z);
        lemma_crc_seq_concat(0u32, s1 + z, s3);
    }
    c3
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
impl OggPage {
    /// Returns `true` if the `FLAG_CONTINUED` (`0x01`) bit is set.
    #[cfg_attr(verus_keep_ghost, verus_spec(ret =>
        ensures
            ret == ((self.header_type & FLAG_CONTINUED) != 0u8),
    ))]
    pub const fn is_continued(&self) -> bool {
        (self.header_type & FLAG_CONTINUED) != 0
    }

    /// Returns `true` if the `FLAG_BOS` (`0x02`) bit is set.
    #[cfg_attr(verus_keep_ghost, verus_spec(ret =>
        ensures
            ret == ((self.header_type & FLAG_BOS) != 0u8),
    ))]
    pub const fn is_bos(&self) -> bool {
        (self.header_type & FLAG_BOS) != 0
    }

    /// Returns `true` if the `FLAG_EOS` (`0x04`) bit is set.
    #[cfg_attr(verus_keep_ghost, verus_spec(ret =>
        ensures
            ret == ((self.header_type & FLAG_EOS) != 0u8),
    ))]
    pub const fn is_eos(&self) -> bool {
        (self.header_type & FLAG_EOS) != 0
    }

    /// Returns the byte length of the page body.
    #[cfg_attr(verus_keep_ghost, verus_spec(ret =>
        ensures
            ret == self.body@.len(),
    ))]
    pub fn body_len(&self) -> usize {
        self.body.len()
    }

    /// Returns the serialized byte size of this page (`27 + segment_table.len() + body.len()`).
    pub fn total_size(&self) -> usize {
        27usize
            .saturating_add(self.segment_table.len())
            .saturating_add(self.body.len())
    }

    /// Returns the number of packets that complete on this page (segment entries `< 255`).
    #[cfg_attr(verus_keep_ghost, verus_spec(ret =>
        ensures
            ret <= self.segment_table@.len(),
    ))]
    pub fn completed_packet_count(&self) -> usize {
        let mut count: usize = 0;
        let mut i: usize = 0;
        #[cfg_attr(verus_keep_ghost, verus_spec(
            invariant
                0 <= i <= self.segment_table@.len(),
                count <= i,
            decreases self.segment_table@.len() - i,
        ))]
        while i < self.segment_table.len() {
            if self.segment_table[i] < 255u8 {
                count += 1;
            }
            i += 1;
        }
        count
    }

    /// Returns `true` if this page ends with an unfinished packet (last segment entry == `255`).
    pub fn ends_with_unfinished_packet(&self) -> bool {
        let n = self.segment_table.len();
        n > 0 && self.segment_table[n - 1] == 255u8
    }

    /// Compute the RFC 3533 CRC32 for a well-formed page header + segment table + body.
    #[cfg_attr(verus_keep_ghost, verus_spec(ret =>
        requires
            self.segment_table@.len() <= 255,
        ensures
            ret == spec_page_crc(self),
    ))]
    pub(crate) fn compute_checksum(&self) -> u32 {
        let seg_count = self.segment_table.len();
        let g = self.granule_position as u64;
        let s = self.bitstream_serial_number;
        let seq = self.page_sequence_number;
        let hdr_zero: [u8; 27] = [
            0x4Fu8,
            0x67u8,
            0x67u8,
            0x53u8,
            self.version,
            self.header_type,
            (g & 0xFFu64) as u8,
            ((g >> 8u64) & 0xFFu64) as u8,
            ((g >> 16u64) & 0xFFu64) as u8,
            ((g >> 24u64) & 0xFFu64) as u8,
            ((g >> 32u64) & 0xFFu64) as u8,
            ((g >> 40u64) & 0xFFu64) as u8,
            ((g >> 48u64) & 0xFFu64) as u8,
            ((g >> 56u64) & 0xFFu64) as u8,
            (s & 0xFFu32) as u8,
            ((s >> 8u32) & 0xFFu32) as u8,
            ((s >> 16u32) & 0xFFu32) as u8,
            ((s >> 24u32) & 0xFFu32) as u8,
            (seq & 0xFFu32) as u8,
            ((seq >> 8u32) & 0xFFu32) as u8,
            ((seq >> 16u32) & 0xFFu32) as u8,
            ((seq >> 24u32) & 0xFFu32) as u8,
            0u8,
            0u8,
            0u8,
            0u8,
            seg_count as u8,
        ];
        let c1 = ogg_crc32_update(0u32, &hdr_zero);
        let c2 = ogg_crc32_update(c1, &self.segment_table);
        let crc = ogg_crc32_update(c2, &self.body);
        #[cfg(verus_keep_ghost)]
        proof! {
            let hp = spec_page_header_prefix(self);
            lemma_u32_le_bytes_zero();
            let z = spec_u32_le_bytes(0u32);
            let sc = seq![self.segment_table@.len() as u8];
            assert((&hdr_zero)@ =~= hp + z + sc);
            lemma_crc_seq_concat(0u32, hp + z + sc, self.segment_table@);
            lemma_crc_seq_concat(0u32, hp + z + sc + self.segment_table@, self.body@);
            assert(
                hp + z + sc + self.segment_table@ + self.body@
                    =~= spec_page_bytes_with_crc(self, 0u32)
            );
        }
        crc
    }

    /// Serialize this Ogg page into RFC 3533 wire format with freshly computed CRC32.
    #[cfg_attr(verus_keep_ghost, verus_spec(ret =>
        ensures
            spec_page_well_formed(self) ==> (
                ret matches Ok(bytes)
                && bytes@ =~= spec_page_serialized(self)
                && bytes@.len() == 27 + self.segment_table@.len() + self.body@.len()
                && bytes@.len() <= MAX_PAGE_SIZE
            ),
            ret matches Ok(bytes) ==> (
                spec_page_well_formed(self)
                && bytes@ =~= spec_page_serialized(self)
                && bytes@.len() == 27 + self.segment_table@.len() + self.body@.len()
                && bytes@.len() <= MAX_PAGE_SIZE
            ),
    ))]
    pub fn serialize(&self) -> Result<Vec<u8>, OggError> {
        if self.version != 0u8 {
            return Err(OggError::InvalidVersion(self.version));
        }
        if self.segment_table.len() > 255 {
            return Err(OggError::PageTooLarge);
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_sum_bytes_bounds(self.segment_table@);
        }
        if self.body.len() > MAX_BODY_SIZE {
            return Err(OggError::PageTooLarge);
        }
        let seg_count = self.segment_table.len();
        let body_len = sum_segment_table_range(&self.segment_table, 0, seg_count);
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(self.segment_table@.subrange(0, seg_count as int) =~= self.segment_table@);
        }
        if self.body.len() != body_len {
            return Err(OggError::InvalidLacing);
        }
        let total_len = 27 + seg_count + body_len;

        let g = self.granule_position as u64;
        let s = self.bitstream_serial_number;
        let seq = self.page_sequence_number;
        let hdr_zero: [u8; 27] = [
            0x4Fu8,
            0x67u8,
            0x67u8,
            0x53u8,
            self.version,
            self.header_type,
            (g & 0xFFu64) as u8,
            ((g >> 8u64) & 0xFFu64) as u8,
            ((g >> 16u64) & 0xFFu64) as u8,
            ((g >> 24u64) & 0xFFu64) as u8,
            ((g >> 32u64) & 0xFFu64) as u8,
            ((g >> 40u64) & 0xFFu64) as u8,
            ((g >> 48u64) & 0xFFu64) as u8,
            ((g >> 56u64) & 0xFFu64) as u8,
            (s & 0xFFu32) as u8,
            ((s >> 8u32) & 0xFFu32) as u8,
            ((s >> 16u32) & 0xFFu32) as u8,
            ((s >> 24u32) & 0xFFu32) as u8,
            (seq & 0xFFu32) as u8,
            ((seq >> 8u32) & 0xFFu32) as u8,
            ((seq >> 16u32) & 0xFFu32) as u8,
            ((seq >> 24u32) & 0xFFu32) as u8,
            0u8,
            0u8,
            0u8,
            0u8,
            seg_count as u8,
        ];

        let c1 = ogg_crc32_update(0u32, &hdr_zero);
        let c2 = ogg_crc32_update(c1, &self.segment_table);
        let crc = ogg_crc32_update(c2, &self.body);

        let mut hdr = hdr_zero;
        hdr[22] = (crc & 0xFFu32) as u8;
        hdr[23] = ((crc >> 8u32) & 0xFFu32) as u8;
        hdr[24] = ((crc >> 16u32) & 0xFFu32) as u8;
        hdr[25] = ((crc >> 24u32) & 0xFFu32) as u8;

        let mut out: Vec<u8> = Vec::with_capacity(total_len);
        out.extend_from_slice(&hdr);
        out.extend_from_slice(&self.segment_table);
        out.extend_from_slice(&self.body);

        #[cfg(verus_keep_ghost)]
        proof! {
            let hp = spec_page_header_prefix(self);
            lemma_u32_le_bytes_zero();
            let z = spec_u32_le_bytes(0u32);
            let sc = seq![self.segment_table@.len() as u8];
            assert((&hdr_zero)@ =~= hp + z + sc);
            lemma_crc_seq_concat(0u32, hp + z + sc, self.segment_table@);
            lemma_crc_seq_concat(0u32, hp + z + sc + self.segment_table@, self.body@);
            assert(
                hp + z + sc + self.segment_table@ + self.body@
                    =~= spec_page_bytes_with_crc(self, 0u32)
            );
            assert((&hdr)@ =~= hp + spec_u32_le_bytes(crc) + sc);
            assert(out@ =~= spec_page_serialized(self));
        }

        Ok(out)
    }

    /// Parse a single RFC 3533 Ogg page from the start of `bytes`, returning `(page, consumed_len)`.
    ///
    /// Total over arbitrary untrusted byte slices with exact RFC 3533 validation order:
    /// 1. `len < 4` -> `Truncated`
    /// 2. capture pattern != `"OggS"` -> `InvalidCapturePattern`
    /// 3. `len < 27` -> `Truncated`
    /// 4. `version != 0` -> `InvalidVersion(v)`
    /// 5. `len < 27 + num_segments` -> `Truncated`
    /// 6. `len < header_len + body_len` -> `Truncated`
    /// 7. CRC32 mismatch -> `CrcMismatch { expected, actual }`
    #[cfg_attr(verus_keep_ghost, verus_spec(ret =>
        ensures
            spec_bytes_valid_page_prefix(bytes@) ==> (
                ret matches Ok((page, consumed))
                && consumed as int == spec_page_total_len(bytes@)
                && page.version == 0u8
                && page.header_type == bytes@[5]
                && page.granule_position == spec_u64_from_le(
                    bytes@[6], bytes@[7], bytes@[8], bytes@[9],
                    bytes@[10], bytes@[11], bytes@[12], bytes@[13],
                ) as i64
                && page.bitstream_serial_number == spec_u32_from_le(
                    bytes@[14], bytes@[15], bytes@[16], bytes@[17],
                )
                && page.page_sequence_number == spec_u32_from_le(
                    bytes@[18], bytes@[19], bytes@[20], bytes@[21],
                )
                && page.checksum == spec_u32_from_le(
                    bytes@[22], bytes@[23], bytes@[24], bytes@[25],
                )
                && page.segment_table@ =~= bytes@.subrange(27, (27 + bytes@[26] as int))
                && page.body@ =~= bytes@.subrange((27 + bytes@[26] as int), consumed as int)
            ),
            ret matches Ok((page, consumed)) ==> (
                spec_page_well_formed(&page)
                && page.segment_table@.len() <= 255
                && page.body@.len() <= MAX_BODY_SIZE
                && 27 <= consumed <= bytes@.len()
                && consumed <= MAX_PAGE_SIZE
                && consumed == 27 + page.segment_table@.len() + page.body@.len()
                && page.checksum == spec_page_crc(&page)
                && bytes@.subrange(0, consumed as int) =~= spec_page_serialized(&page)
            ),
    ))]
    pub fn parse(bytes: &[u8]) -> Result<(Self, usize), OggError> {
        if bytes.len() < 4 {
            return Err(OggError::Truncated);
        }
        if bytes[0] != 0x4Fu8 || bytes[1] != 0x67u8 || bytes[2] != 0x67u8 || bytes[3] != 0x53u8 {
            return Err(OggError::InvalidCapturePattern);
        }
        if bytes.len() < 27 {
            return Err(OggError::Truncated);
        }
        let version = bytes[4];
        if version != 0u8 {
            return Err(OggError::InvalidVersion(version));
        }
        let header_type = bytes[5];
        let granule_position = read_i64_le(bytes, 6);
        let bitstream_serial_number = read_u32_le(bytes, 14);
        let page_sequence_number = read_u32_le(bytes, 18);
        let stored_crc = read_u32_le(bytes, 22);
        let seg_count = bytes[26] as usize;
        let header_len = 27 + seg_count;
        if bytes.len() < header_len {
            return Err(OggError::Truncated);
        }
        let body_len = sum_segment_table_range(bytes, 27, header_len);
        if body_len > MAX_BODY_SIZE {
            return Err(OggError::PageTooLarge);
        }
        let total_len = header_len + body_len;
        if total_len < header_len || bytes.len() < total_len {
            return Err(OggError::Truncated);
        }
        let computed_crc = compute_page_crc_from_slice(bytes, total_len);
        if computed_crc != stored_crc {
            return Err(OggError::CrcMismatch {
                expected: computed_crc,
                actual: stored_crc,
            });
        }
        let mut segment_table: Vec<u8> = Vec::with_capacity(seg_count);
        segment_table.extend_from_slice(&bytes[27..header_len]);
        let mut body: Vec<u8> = Vec::with_capacity(body_len);
        body.extend_from_slice(&bytes[header_len..total_len]);
        let page = OggPage {
            version,
            header_type,
            granule_position,
            bitstream_serial_number,
            page_sequence_number,
            checksum: stored_crc,
            segment_table,
            body,
        };
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(page.segment_table@ =~= bytes@.subrange(27, header_len as int));
            assert(page.body@ =~= bytes@.subrange(header_len as int, total_len as int));
            lemma_i64_le_bytes_inverse(
                bytes@[6], bytes@[7], bytes@[8], bytes@[9],
                bytes@[10], bytes@[11], bytes@[12], bytes@[13],
            );
            lemma_u32_le_bytes_inverse(bytes@[14], bytes@[15], bytes@[16], bytes@[17]);
            lemma_u32_le_bytes_inverse(bytes@[18], bytes@[19], bytes@[20], bytes@[21]);
            lemma_u32_le_bytes_inverse(bytes@[22], bytes@[23], bytes@[24], bytes@[25]);
            lemma_u32_le_bytes_zero();
            assert(bytes@.subrange(0, 22) =~= spec_page_header_prefix(&page));
            assert(bytes@.subrange(22, 26) =~= spec_u32_le_bytes(stored_crc));
            assert(bytes@.subrange(26, total_len as int) =~= spec_page_tail(&page));
            assert(
                bytes@.subrange(0, 22) + seq![0u8, 0u8, 0u8, 0u8] + bytes@.subrange(26, total_len as int)
                    =~= spec_page_bytes_with_crc(&page, 0u32)
            );
            assert(
                bytes@.subrange(0, total_len as int)
                    =~= bytes@.subrange(0, 22) + bytes@.subrange(22, 26) + bytes@.subrange(26, total_len as int)
            );
        }
        Ok((page, total_len))
    }
}

/// Executable Verus-verified witness of the `OggPage::serialize` -> `OggPage::parse` bijection.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        spec_page_well_formed(page),
    ensures
        ret matches Ok((parsed, consumed))
        && consumed == 27 + page.segment_table@.len() + page.body@.len()
        && consumed <= MAX_PAGE_SIZE
        && parsed.version == page.version
        && parsed.header_type == page.header_type
        && parsed.granule_position == page.granule_position
        && parsed.bitstream_serial_number == page.bitstream_serial_number
        && parsed.page_sequence_number == page.page_sequence_number
        && parsed.checksum == spec_page_crc(page)
        && parsed.segment_table@ =~= page.segment_table@
        && parsed.body@ =~= page.body@,
))]
pub fn verified_page_roundtrip(page: &OggPage) -> Result<(OggPage, usize), OggError> {
    let bytes = page.serialize()?;
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_serialized_page_valid_prefix(page, bytes@);
    }
    OggPage::parse(&bytes)
}
