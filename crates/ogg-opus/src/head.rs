//! RFC 7845 §5.1 and RFC 8486 §3 `OpusHead` parser, serializer, and Verus Q1 proofs
//! (Theorem 1: total panic-free parsing and 5-family round-trip bijection).

use crate::OggOpusError;

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// RFC 7845 §5.1 identification header magic signature (`"OpusHead"`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const OPUS_HEAD_MAGIC: [u8; 8] = *b"OpusHead";

/// Minimum RFC 7845 §5.1 `OpusHead` packet size in bytes (Family 0).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const OPUS_HEAD_MIN_LEN: usize = 19;

/// RFC 7845 §5.1.1 silent channel sentinel value in a channel mapping table.
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const OPUS_SILENT_CHANNEL: u8 = 255;

/// Channel mapping layout carried in an RFC 7845 / RFC 8486 `OpusHead` header.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelMapping {
    /// RFC 7845 Family 0 (mono/stereo, no mapping table on wire).
    Family0,
    /// RFC 7845 Family 1 (Vorbis surround, 1..=8 channels).
    Family1 {
        stream_count: u8,
        coupled_count: u8,
        mapping: Vec<u8>,
    },
    /// RFC 8486 Family 2 (Ambisonics ACN/SN3D).
    Family2 {
        stream_count: u8,
        coupled_count: u8,
        mapping: Vec<u8>,
    },
    /// RFC 8486 Family 3 (Ambisonics projection, column-major Q15 i16 demixing matrix).
    Family3 {
        stream_count: u8,
        coupled_count: u8,
        demixing_matrix: Vec<i16>,
    },
    /// RFC 7845 Family 255 (discrete unidentified channels, 1..=255).
    Family255 {
        stream_count: u8,
        coupled_count: u8,
        mapping: Vec<u8>,
    },
}

/// RFC 7845 §5.1 / RFC 8486 §3 Opus identification header (`OpusHead`).
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpusHead {
    pub version: u8,
    pub channels: u8,
    pub pre_skip: u16,
    pub input_sample_rate: u32,
    pub output_gain: i16,
    pub mapping_family: u8,
    pub mapping: ChannelMapping,
}

#[cfg(verus_keep_ghost)]
verus! {

pub open spec fn spec_u16_le_bytes(v: u16) -> Seq<u8> {
    seq![
        (v & 0xFFu16) as u8,
        ((v >> 8u16) & 0xFFu16) as u8,
    ]
}

pub open spec fn spec_u16_from_le(b0: u8, b1: u8) -> u16 {
    (b0 as u16) | ((b1 as u16) << 8u16)
}

pub open spec fn spec_i16_le_bytes(v: i16) -> Seq<u8> {
    spec_u16_le_bytes(v as u16)
}

pub open spec fn spec_i16_from_le(b0: u8, b1: u8) -> i16 {
    spec_u16_from_le(b0, b1) as i16
}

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

pub proof fn lemma_u16_le_roundtrip(v: u16)
    ensures
        spec_u16_from_le(
            (v & 0xFFu16) as u8,
            ((v >> 8u16) & 0xFFu16) as u8,
        ) == v,
{
    assert(
        spec_u16_from_le(
            (v & 0xFFu16) as u8,
            ((v >> 8u16) & 0xFFu16) as u8,
        ) == v
    ) by (bit_vector);
}

pub proof fn lemma_u16_le_bytes_inverse(b0: u8, b1: u8)
    ensures
        spec_u16_le_bytes(spec_u16_from_le(b0, b1)) =~= seq![b0, b1],
{
    let v = spec_u16_from_le(b0, b1);
    assert((spec_u16_from_le(b0, b1) & 0xFFu16) as u8 == b0) by (bit_vector);
    assert(((spec_u16_from_le(b0, b1) >> 8u16) & 0xFFu16) as u8 == b1) by (bit_vector);
    assert(spec_u16_le_bytes(v) =~= seq![b0, b1]);
}

pub proof fn lemma_i16_le_roundtrip(v: i16)
    ensures
        spec_i16_from_le(
            ((v as u16) & 0xFFu16) as u8,
            (((v as u16) >> 8u16) & 0xFFu16) as u8,
        ) == v,
{
    assert(
        spec_i16_from_le(
            ((v as u16) & 0xFFu16) as u8,
            (((v as u16) >> 8u16) & 0xFFu16) as u8,
        ) == v
    ) by (bit_vector);
}

pub proof fn lemma_i16_le_bytes_inverse(b0: u8, b1: u8)
    ensures
        spec_i16_le_bytes(spec_i16_from_le(b0, b1)) =~= seq![b0, b1],
{
    let v = spec_i16_from_le(b0, b1);
    assert((((spec_i16_from_le(b0, b1) as u16) & 0xFFu16) as u8) == b0) by (bit_vector);
    assert(((((spec_i16_from_le(b0, b1) as u16) >> 8u16) & 0xFFu16) as u8) == b1) by (bit_vector);
    assert(spec_i16_le_bytes(v) =~= seq![b0, b1]);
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

pub open spec fn spec_i16_seq_le_bytes(mat: Seq<i16>) -> Seq<u8>
    decreases mat.len(),
{
    if mat.len() == 0 {
        Seq::empty()
    } else {
        spec_i16_seq_le_bytes(mat.drop_last()) + spec_i16_le_bytes(mat.last())
    }
}

pub proof fn lemma_i16_seq_le_bytes_push(mat: Seq<i16>, x: i16)
    ensures
        spec_i16_seq_le_bytes(mat.push(x)) =~= spec_i16_seq_le_bytes(mat) + spec_i16_le_bytes(x),
{
    let p = mat.push(x);
    assert(p.drop_last() =~= mat);
    assert(p.last() == x);
}

pub proof fn lemma_i16_seq_le_bytes_props(mat: Seq<i16>)
    ensures
        spec_i16_seq_le_bytes(mat).len() == 2 * mat.len(),
        forall|k: int| 0 <= k < mat.len() ==> (
            #[trigger] spec_i16_seq_le_bytes(mat)[2 * k] == ((mat[k] as u16) & 0xFFu16) as u8
            && spec_i16_seq_le_bytes(mat)[2 * k + 1] == (((mat[k] as u16) >> 8u16) & 0xFFu16) as u8
        ),
    decreases mat.len(),
{
    if mat.len() > 0 {
        let prefix = mat.drop_last();
        lemma_i16_seq_le_bytes_props(prefix);
        let full = spec_i16_seq_le_bytes(mat);
        let pbytes = spec_i16_seq_le_bytes(prefix);
        let last_bytes = spec_i16_le_bytes(mat.last());
        assert(full =~= pbytes + last_bytes);
        assert forall|k: int| 0 <= k < mat.len() implies (
            #[trigger] full[2 * k] == ((mat[k] as u16) & 0xFFu16) as u8
            && full[2 * k + 1] == (((mat[k] as u16) >> 8u16) & 0xFFu16) as u8
        ) by {
            if k < prefix.len() {
                assert(prefix[k] == mat[k]);
                assert(full[2 * k] == pbytes[2 * k]);
                assert(full[2 * k + 1] == pbytes[2 * k + 1]);
            } else {
                assert(k == prefix.len());
                assert(mat[k] == mat.last());
                assert(full[2 * k] == last_bytes[0]);
                assert(full[2 * k + 1] == last_bytes[1]);
            }
        };
    }
}

pub open spec fn spec_i16_seq_from_le_bytes(bytes: Seq<u8>, offset: int, count: int) -> Seq<i16>
    recommends
        0 <= offset,
        0 <= count,
        offset + 2 * count <= bytes.len(),
{
    Seq::new(count as nat, |k: int| spec_i16_from_le(bytes[offset + 2 * k], bytes[offset + 2 * k + 1]))
}

pub proof fn lemma_i16_seq_le_roundtrip(mat: Seq<i16>, bytes: Seq<u8>, offset: int)
    requires
        0 <= offset,
        offset + 2 * mat.len() <= bytes.len(),
        bytes.subrange(offset, offset + 2 * mat.len()) =~= spec_i16_seq_le_bytes(mat),
    ensures
        spec_i16_seq_from_le_bytes(bytes, offset, mat.len() as int) =~= mat,
{
    lemma_i16_seq_le_bytes_props(mat);
    let sub = bytes.subrange(offset, offset + 2 * mat.len());
    let decoded = spec_i16_seq_from_le_bytes(bytes, offset, mat.len() as int);
    assert(decoded.len() == mat.len());
    assert forall|k: int| 0 <= k < mat.len() implies decoded[k] == mat[k] by {
        assert(bytes[offset + 2 * k] == sub[2 * k]);
        assert(bytes[offset + 2 * k + 1] == sub[2 * k + 1]);
        assert(sub[2 * k] == spec_i16_seq_le_bytes(mat)[2 * k]);
        assert(sub[2 * k + 1] == spec_i16_seq_le_bytes(mat)[2 * k + 1]);
        lemma_i16_le_roundtrip(mat[k]);
    };
}

pub open spec fn spec_ambix_formula(n: int, j: int) -> int {
    (1 + n) * (1 + n) + 2 * j
}

pub open spec fn spec_is_valid_ambix(channels: u8) -> bool {
    exists|n: int, j: int|
        0 <= n < 15 && (j == 0 || j == 1) && #[trigger] spec_ambix_formula(n, j) == channels as int
}

pub open spec fn spec_has_opus_head_magic(bytes: Seq<u8>) -> bool {
    bytes.len() >= 8
        && bytes[0] == 0x4Fu8
        && bytes[1] == 0x70u8
        && bytes[2] == 0x75u8
        && bytes[3] == 0x73u8
        && bytes[4] == 0x48u8
        && bytes[5] == 0x65u8
        && bytes[6] == 0x61u8
        && bytes[7] == 0x64u8
}

pub open spec fn spec_stream_counts_valid(n: u8, m: u8) -> bool {
    n >= 1u8 && m <= n && (n as int) + (m as int) <= 255
}

pub open spec fn spec_mapping_entries_valid(map: Seq<u8>, channels: u8, n: u8, m: u8) -> bool {
    spec_stream_counts_valid(n, m)
        && map.len() == channels as int
        && forall|i: int| 0 <= i < map.len() ==> (
            (#[trigger] map[i] as int) < (n as int) + (m as int) || map[i] == OPUS_SILENT_CHANNEL
        )
}

pub open spec fn spec_head_well_formed(h: &OpusHead) -> bool {
    h.version <= 15u8
        && h.channels >= 1u8
        && match (h.mapping_family, &h.mapping) {
            (0u8, ChannelMapping::Family0) => h.channels <= 2u8,
            (1u8, ChannelMapping::Family1 { stream_count, coupled_count, mapping }) => {
                h.channels <= 8u8
                    && spec_mapping_entries_valid(mapping@, h.channels, *stream_count, *coupled_count)
            }
            (2u8, ChannelMapping::Family2 { stream_count, coupled_count, mapping }) => {
                spec_is_valid_ambix(h.channels)
                    && spec_mapping_entries_valid(mapping@, h.channels, *stream_count, *coupled_count)
            }
            (3u8, ChannelMapping::Family3 { stream_count, coupled_count, demixing_matrix }) => {
                spec_is_valid_ambix(h.channels)
                    && spec_stream_counts_valid(*stream_count, *coupled_count)
                    && demixing_matrix@.len() == (h.channels as int) * ((*stream_count as int) + (*coupled_count as int))
            }
            (255u8, ChannelMapping::Family255 { stream_count, coupled_count, mapping }) => {
                spec_mapping_entries_valid(mapping@, h.channels, *stream_count, *coupled_count)
            }
            _ => false,
        }
}

pub open spec fn spec_head_prefix(h: &OpusHead) -> Seq<u8> {
    seq![
        0x4Fu8, 0x70u8, 0x75u8, 0x73u8, 0x48u8, 0x65u8, 0x61u8, 0x64u8,
        h.version,
        h.channels,
    ]
        + spec_u16_le_bytes(h.pre_skip)
        + spec_u32_le_bytes(h.input_sample_rate)
        + spec_i16_le_bytes(h.output_gain)
        + seq![h.mapping_family]
}

pub open spec fn spec_head_serialized(h: &OpusHead) -> Seq<u8> {
    spec_head_prefix(h)
        + match &h.mapping {
            ChannelMapping::Family0 => Seq::empty(),
            ChannelMapping::Family1 { stream_count, coupled_count, mapping } => {
                seq![*stream_count, *coupled_count] + mapping@
            }
            ChannelMapping::Family2 { stream_count, coupled_count, mapping } => {
                seq![*stream_count, *coupled_count] + mapping@
            }
            ChannelMapping::Family3 { stream_count, coupled_count, demixing_matrix } => {
                seq![*stream_count, *coupled_count] + spec_i16_seq_le_bytes(demixing_matrix@)
            }
            ChannelMapping::Family255 { stream_count, coupled_count, mapping } => {
                seq![*stream_count, *coupled_count] + mapping@
            }
        }
}

pub open spec fn spec_head_eq(a: &OpusHead, b: &OpusHead) -> bool {
    a.version == b.version
        && a.channels == b.channels
        && a.pre_skip == b.pre_skip
        && a.input_sample_rate == b.input_sample_rate
        && a.output_gain == b.output_gain
        && a.mapping_family == b.mapping_family
        && match (&a.mapping, &b.mapping) {
            (ChannelMapping::Family0, ChannelMapping::Family0) => true,
            (
                ChannelMapping::Family1 { stream_count: n1, coupled_count: m1, mapping: map1 },
                ChannelMapping::Family1 { stream_count: n2, coupled_count: m2, mapping: map2 },
            ) => n1 == n2 && m1 == m2 && map1@ =~= map2@,
            (
                ChannelMapping::Family2 { stream_count: n1, coupled_count: m1, mapping: map1 },
                ChannelMapping::Family2 { stream_count: n2, coupled_count: m2, mapping: map2 },
            ) => n1 == n2 && m1 == m2 && map1@ =~= map2@,
            (
                ChannelMapping::Family3 { stream_count: n1, coupled_count: m1, demixing_matrix: d1 },
                ChannelMapping::Family3 { stream_count: n2, coupled_count: m2, demixing_matrix: d2 },
            ) => n1 == n2 && m1 == m2 && d1@ =~= d2@,
            (
                ChannelMapping::Family255 { stream_count: n1, coupled_count: m1, mapping: map1 },
                ChannelMapping::Family255 { stream_count: n2, coupled_count: m2, mapping: map2 },
            ) => n1 == n2 && m1 == m2 && map1@ =~= map2@,
            _ => false,
        }
}

pub open spec fn spec_bytes_valid_head(bytes: Seq<u8>) -> bool {
    bytes.len() >= 19
        && spec_has_opus_head_magic(bytes)
        && bytes[8] <= 15u8
        && bytes[9] >= 1u8
        && match bytes[18] {
            0u8 => bytes[9] <= 2u8 && (bytes[8] <= 1u8 ==> bytes.len() == 19),
            1u8 => {
                let c = bytes[9];
                let expected = 21 + (c as int);
                c <= 8u8
                    && bytes.len() >= expected
                    && (bytes[8] <= 1u8 ==> bytes.len() == expected)
                    && spec_mapping_entries_valid(bytes.subrange(21, expected), c, bytes[19], bytes[20])
            }
            2u8 => {
                let c = bytes[9];
                let expected = 21 + (c as int);
                spec_is_valid_ambix(c)
                    && bytes.len() >= expected
                    && (bytes[8] <= 1u8 ==> bytes.len() == expected)
                    && spec_mapping_entries_valid(bytes.subrange(21, expected), c, bytes[19], bytes[20])
            }
            3u8 => {
                let c = bytes[9];
                spec_is_valid_ambix(c)
                    && bytes.len() >= 21
                    && spec_stream_counts_valid(bytes[19], bytes[20])
                    && ({
                        let entries = (c as int) * ((bytes[19] as int) + (bytes[20] as int));
                        let expected = 21 + 2 * entries;
                        bytes.len() >= expected
                            && (bytes[8] <= 1u8 ==> bytes.len() == expected)
                    })
            }
            255u8 => {
                let c = bytes[9];
                let expected = 21 + (c as int);
                bytes.len() >= expected
                    && (bytes[8] <= 1u8 ==> bytes.len() == expected)
                    && spec_mapping_entries_valid(bytes.subrange(21, expected), c, bytes[19], bytes[20])
            }
            _ => false,
        }
}

pub open spec fn spec_head_expected_len(bytes: Seq<u8>) -> int {
    match bytes[18] {
        0u8 => 19,
        1u8 | 2u8 | 255u8 => 21 + (bytes[9] as int),
        3u8 => 21 + 2 * ((bytes[9] as int) * ((bytes[19] as int) + (bytes[20] as int))),
        _ => 0,
    }
}

pub proof fn lemma_serialized_head_valid(head: &OpusHead, bytes: Seq<u8>)
    requires
        spec_head_well_formed(head),
        bytes =~= spec_head_serialized(head),
    ensures
        spec_bytes_valid_head(bytes),
        bytes[8] == head.version,
        bytes[9] == head.channels,
        spec_u16_from_le(bytes[10], bytes[11]) == head.pre_skip,
        spec_u32_from_le(bytes[12], bytes[13], bytes[14], bytes[15]) == head.input_sample_rate,
        spec_i16_from_le(bytes[16], bytes[17]) == head.output_gain,
        bytes[18] == head.mapping_family,
        bytes.len() == spec_head_expected_len(bytes),
        match &head.mapping {
            ChannelMapping::Family0 => true,
            ChannelMapping::Family1 { stream_count, coupled_count, mapping }
            | ChannelMapping::Family2 { stream_count, coupled_count, mapping }
            | ChannelMapping::Family255 { stream_count, coupled_count, mapping } => {
                bytes[19] == *stream_count
                    && bytes[20] == *coupled_count
                    && bytes.subrange(21, 21 + (head.channels as int)) =~= mapping@
            }
            ChannelMapping::Family3 { stream_count, coupled_count, demixing_matrix } => {
                bytes[19] == *stream_count
                    && bytes[20] == *coupled_count
                    && spec_i16_seq_from_le_bytes(
                        bytes,
                        21,
                        (head.channels as int) * ((*stream_count as int) + (*coupled_count as int)),
                    ) =~= demixing_matrix@
            }
        },
{
    lemma_u16_le_roundtrip(head.pre_skip);
    lemma_u32_le_roundtrip(head.input_sample_rate);
    lemma_i16_le_roundtrip(head.output_gain);
    let prefix = spec_head_prefix(head);
    assert(prefix.len() == 19);
    assert(bytes.subrange(0, 19) =~= prefix);
    assert(bytes[8] == head.version);
    assert(bytes[9] == head.channels);
    assert(bytes[18] == head.mapping_family);
    match &head.mapping {
        ChannelMapping::Family0 => {
            assert(bytes.len() == 19);
            assert(spec_head_expected_len(bytes) == 19);
        }
        ChannelMapping::Family1 { stream_count, coupled_count, mapping }
        | ChannelMapping::Family2 { stream_count, coupled_count, mapping }
        | ChannelMapping::Family255 { stream_count, coupled_count, mapping } => {
            let expected = 21 + (head.channels as int);
            assert(bytes.len() == expected);
            assert(bytes[19] == *stream_count);
            assert(bytes[20] == *coupled_count);
            assert(bytes.subrange(21, expected) =~= mapping@);
            assert(spec_head_expected_len(bytes) == expected);
        }
        ChannelMapping::Family3 { stream_count, coupled_count, demixing_matrix } => {
            lemma_i16_seq_le_bytes_props(demixing_matrix@);
            let entries = (head.channels as int) * ((*stream_count as int) + (*coupled_count as int));
            let expected = 21 + 2 * entries;
            assert(bytes.len() == expected);
            assert(bytes[19] == *stream_count);
            assert(bytes[20] == *coupled_count);
            assert(bytes.subrange(21, expected) =~= spec_i16_seq_le_bytes(demixing_matrix@));
            lemma_i16_seq_le_roundtrip(demixing_matrix@, bytes, 21);
            assert(spec_head_expected_len(bytes) == expected);
        }
    }
}

} // verus!

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        offset + 2 <= data@.len(),
    ensures
        ret == spec_u16_from_le(data@[offset as int], data@[offset as int + 1]),
))]
fn read_u16_le(data: &[u8], offset: usize) -> u16 {
    let b0 = data[offset] as u16;
    let b1 = data[offset + 1] as u16;
    b0 | (b1 << 8u16)
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        offset + 2 <= data@.len(),
    ensures
        ret == spec_i16_from_le(data@[offset as int], data@[offset as int + 1]),
))]
fn read_i16_le(data: &[u8], offset: usize) -> i16 {
    read_u16_le(data, offset) as i16
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        offset + 4 <= data@.len(),
    ensures
        ret == spec_u32_from_le(
            data@[offset as int],
            data@[offset as int + 1],
            data@[offset as int + 2],
            data@[offset as int + 3],
        ),
))]
pub(crate) fn read_u32_le(data: &[u8], offset: usize) -> u32 {
    let b0 = data[offset] as u32;
    let b1 = data[offset + 1] as u32;
    let b2 = data[offset + 2] as u32;
    let b3 = data[offset + 3] as u32;
    b0 | (b1 << 8u32) | (b2 << 16u32) | (b3 << 24u32)
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        start <= end <= data@.len(),
    ensures
        ret@ =~= data@.subrange(start as int, end as int),
))]
pub(crate) fn copy_range_to_vec(data: &[u8], start: usize, end: usize) -> Vec<u8> {
    let bound = if end <= data.len() { end } else { data.len() };
    let mut i: usize = if start <= bound { start } else { bound };
    let mut out: Vec<u8> = Vec::with_capacity(bound - i);
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            bound == end,
            start <= i <= bound,
            bound <= data@.len(),
            out@ =~= data@.subrange(start as int, i as int),
        decreases bound - i,
    ))]
    while i < bound {
        out.push(data[i]);
        i += 1;
    }
    out
}

/// Checks whether `channels` is a valid RFC 8486 Ambisonics channel count:
/// `C = (1 + n)^2 + 2 * j` for `n in 0..=14` and `j in {0, 1}`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_is_valid_ambix(channels),
))]
pub fn is_valid_ambisonics_channels(channels: u8) -> bool {
    let target = channels as u16;
    let mut n: u16 = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            0 <= n <= 15,
            target == channels as u16,
            forall|k: int, j: int|
                0 <= k < n && (j == 0 || j == 1)
                    ==> #[trigger] spec_ambix_formula(k, j) != channels as int,
        decreases 15 - n,
    ))]
    while n < 15 {
        let r = n + 1;
        #[cfg(verus_keep_ghost)]
        proof! {
            assert((r as int) * (r as int) <= 225) by (nonlinear_arith)
                requires 1 <= r <= 15;
        }
        let sq = r * r;
        if sq == target {
            #[cfg(verus_keep_ghost)]
            proof! {
                assert(spec_ambix_formula(n as int, 0) == channels as int);
            }
            return true;
        }
        if sq + 2 == target {
            #[cfg(verus_keep_ghost)]
            proof! {
                assert(spec_ambix_formula(n as int, 1) == channels as int);
            }
            return true;
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(spec_ambix_formula(n as int, 0) != channels as int);
            assert(spec_ambix_formula(n as int, 1) != channels as int);
        }
        n += 1;
    }
    false
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        channels >= 1u8,
        data@.len() >= 21 + (channels as int),
    ensures
        spec_mapping_entries_valid(
            data@.subrange(21, 21 + (channels as int)),
            channels,
            data@[19],
            data@[20],
        ) <==> ret is Ok,
        ret matches Ok((n, m, map)) ==> (
            n == data@[19]
            && m == data@[20]
            && map@ =~= data@.subrange(21, 21 + (channels as int))
            && spec_mapping_entries_valid(map@, channels, n, m)
        ),
))]
fn parse_mapping_table(data: &[u8], channels: u8) -> Result<(u8, u8, Vec<u8>), OggOpusError> {
    let expected = 21 + (channels as usize);
    if data.len() < expected {
        return Err(OggOpusError::BadHeader);
    }
    let stream_count = data[19];
    let coupled_count = data[20];
    let limit_u16 = (stream_count as u16) + (coupled_count as u16);
    if stream_count == 0 || coupled_count > stream_count || limit_u16 > 255 {
        return Err(OggOpusError::BadHeader);
    }
    let limit = limit_u16 as u8;
    let c_len = channels as usize;
    let mut mapping: Vec<u8> = Vec::with_capacity(c_len);
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            c_len == channels as usize,
            expected == 21 + c_len,
            expected <= data@.len(),
            0 <= i <= c_len,
            stream_count == data@[19],
            coupled_count == data@[20],
            spec_stream_counts_valid(stream_count, coupled_count),
            limit as int == (stream_count as int) + (coupled_count as int),
            mapping@ =~= data@.subrange(21, (21 + i) as int),
            forall|k: int| 0 <= k < i ==> (
                (#[trigger] mapping@[k] as int) < (stream_count as int) + (coupled_count as int)
                || mapping@[k] == OPUS_SILENT_CHANNEL
            ),
        decreases c_len - i,
    ))]
    while i < c_len {
        let entry = data[21 + i];
        if entry >= limit && entry != OPUS_SILENT_CHANNEL {
            #[cfg(verus_keep_ghost)]
            proof! {
                let sub = data@.subrange(21, expected as int);
                assert(0 <= (i as int) < sub.len());
                assert(sub[i as int] == entry);
                assert(!spec_mapping_entries_valid(sub, channels, stream_count, coupled_count));
            }
            return Err(OggOpusError::BadHeader);
        }
        mapping.push(entry);
        i += 1;
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        let sub = data@.subrange(21, expected as int);
        assert(mapping@ =~= sub);
        assert(spec_mapping_entries_valid(mapping@, channels, stream_count, coupled_count));
        assert(spec_mapping_entries_valid(sub, channels, stream_count, coupled_count));
    }
    Ok((stream_count, coupled_count, mapping))
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        channels >= 1u8,
        spec_stream_counts_valid(stream_count, coupled_count),
        entries == (channels as usize) * ((stream_count as usize) + (coupled_count as usize)),
        21 + 2 * entries <= data@.len(),
    ensures
        ret@ =~= spec_i16_seq_from_le_bytes(data@, 21, entries as int),
        spec_i16_seq_le_bytes(ret@) =~= data@.subrange(21, (21 + 2 * entries) as int),
))]
fn parse_demixing_matrix(
    data: &[u8],
    channels: u8,
    stream_count: u8,
    coupled_count: u8,
    entries: usize,
) -> Vec<i16> {
    let _ = (channels, stream_count, coupled_count);
    let mut matrix: Vec<i16> = Vec::with_capacity(entries);
    let mut k: usize = 0;
    let mut pos: usize = 21;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            0 <= k <= entries,
            pos == 21 + 2 * k,
            21 + 2 * entries <= data@.len(),
            matrix@.len() == k as int,
            matrix@ =~= spec_i16_seq_from_le_bytes(data@, 21, k as int),
            spec_i16_seq_le_bytes(matrix@) =~= data@.subrange(21, pos as int),
        decreases entries - k,
    ))]
    while k < entries && pos <= data.len() && data.len() - pos >= 2 {
        let b0 = data[pos];
        let b1 = data[pos + 1];
        let val = ((b0 as u16) | ((b1 as u16) << 8u16)) as i16;
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_i16_le_bytes_inverse(b0, b1);
            lemma_i16_seq_le_bytes_push(matrix@, val);
            assert(data@.subrange(21, (pos + 2) as int) =~= data@.subrange(21, pos as int) + seq![b0, b1]);
        }
        matrix.push(val);
        pos += 2;
        k += 1;
    }
    matrix
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        channels >= 1u8,
    ensures
        ret == spec_mapping_entries_valid(mapping@, channels, stream_count, coupled_count),
))]
fn validate_mapping_table(
    channels: u8,
    stream_count: u8,
    coupled_count: u8,
    mapping: &[u8],
) -> bool {
    let limit_u16 = (stream_count as u16) + (coupled_count as u16);
    if stream_count == 0 || coupled_count > stream_count || limit_u16 > 255 {
        return false;
    }
    if mapping.len() != channels as usize {
        return false;
    }
    let limit = limit_u16 as u8;
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            0 <= i <= mapping@.len(),
            mapping@.len() == channels as int,
            spec_stream_counts_valid(stream_count, coupled_count),
            limit as int == (stream_count as int) + (coupled_count as int),
            forall|k: int| 0 <= k < i ==> (
                (#[trigger] mapping@[k] as int) < (stream_count as int) + (coupled_count as int)
                || mapping@[k] == OPUS_SILENT_CHANNEL
            ),
        decreases mapping@.len() - i,
    ))]
    while i < mapping.len() {
        let entry = mapping[i];
        if entry >= limit && entry != OPUS_SILENT_CHANNEL {
            return false;
        }
        i += 1;
    }
    true
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
impl OpusHead {
    /// Checks whether `channels` is a valid RFC 8486 Ambisonics channel count.
    #[cfg_attr(verus_keep_ghost, verus_spec(ret =>
        ensures
            ret == spec_is_valid_ambix(channels),
    ))]
    pub fn is_valid_ambisonics_channels(channels: u8) -> bool {
        is_valid_ambisonics_channels(channels)
    }

    /// Returns the total elementary Opus stream count `N`.
    pub fn stream_count(&self) -> u8 {
        match &self.mapping {
            ChannelMapping::Family0 => 1,
            ChannelMapping::Family1 { stream_count, .. }
            | ChannelMapping::Family2 { stream_count, .. }
            | ChannelMapping::Family3 { stream_count, .. }
            | ChannelMapping::Family255 { stream_count, .. } => *stream_count,
        }
    }

    /// Returns the coupled (stereo) elementary Opus stream count `M`.
    pub fn coupled_count(&self) -> u8 {
        match &self.mapping {
            ChannelMapping::Family0 => {
                if self.channels >= 2 {
                    1
                } else {
                    0
                }
            }
            ChannelMapping::Family1 { coupled_count, .. }
            | ChannelMapping::Family2 { coupled_count, .. }
            | ChannelMapping::Family3 { coupled_count, .. }
            | ChannelMapping::Family255 { coupled_count, .. } => *coupled_count,
        }
    }

    /// Returns the channel mapping table slice for Families 1, 2, and 255.
    pub fn channel_mapping_slice(&self) -> Option<&[u8]> {
        match &self.mapping {
            ChannelMapping::Family1 { mapping, .. }
            | ChannelMapping::Family2 { mapping, .. }
            | ChannelMapping::Family255 { mapping, .. } => Some(mapping.as_slice()),
            ChannelMapping::Family0 | ChannelMapping::Family3 { .. } => None,
        }
    }

    /// Returns the column-major Q15 demixing matrix slice for Family 3.
    pub fn demixing_matrix(&self) -> Option<&[i16]> {
        match &self.mapping {
            ChannelMapping::Family3 {
                demixing_matrix, ..
            } => Some(demixing_matrix.as_slice()),
            ChannelMapping::Family0
            | ChannelMapping::Family1 { .. }
            | ChannelMapping::Family2 { .. }
            | ChannelMapping::Family255 { .. } => None,
        }
    }

    /// Returns `true` when `pre_skip < 120` (2.5 ms @ 48 kHz; RFC 7845 recommendation warning).
    pub const fn has_low_preskip_warning(&self) -> bool {
        self.pre_skip < 120
    }

    /// Parse an RFC 7845 §5.1 / RFC 8486 §3 `OpusHead` packet.
    ///
    /// Total and panic-free over arbitrary untrusted byte slices across all 5 mapping
    /// families (`0`, `1`, `2`, `3`, `255`).
    #[cfg_attr(verus_keep_ghost, verus_spec(ret =>
        ensures
            (data@.len() < 8 || !spec_has_opus_head_magic(data@)) ==> (ret matches Err(OggOpusError::NotFormat)),
            (data@.len() >= 8 && spec_has_opus_head_magic(data@) && data@.len() < 19)
                ==> (ret matches Err(OggOpusError::BadHeader)),
            (data@.len() >= 19 && spec_has_opus_head_magic(data@) && data@[8] >= 16u8)
                ==> (ret matches Err(OggOpusError::BadVersion(_))),
            spec_bytes_valid_head(data@) ==> (
                ret matches Ok(h)
                && h.version == data@[8]
                && h.channels == data@[9]
                && h.pre_skip == spec_u16_from_le(data@[10], data@[11])
                && h.input_sample_rate == spec_u32_from_le(data@[12], data@[13], data@[14], data@[15])
                && h.output_gain == spec_i16_from_le(data@[16], data@[17])
                && h.mapping_family == data@[18]
                && match &h.mapping {
                    ChannelMapping::Family0 => data@[18] == 0u8,
                    ChannelMapping::Family1 { stream_count, coupled_count, mapping } => {
                        data@[18] == 1u8
                            && *stream_count == data@[19]
                            && *coupled_count == data@[20]
                            && mapping@ =~= data@.subrange(21, 21 + (data@[9] as int))
                    }
                    ChannelMapping::Family2 { stream_count, coupled_count, mapping } => {
                        data@[18] == 2u8
                            && *stream_count == data@[19]
                            && *coupled_count == data@[20]
                            && mapping@ =~= data@.subrange(21, 21 + (data@[9] as int))
                    }
                    ChannelMapping::Family3 { stream_count, coupled_count, demixing_matrix } => {
                        data@[18] == 3u8
                            && *stream_count == data@[19]
                            && *coupled_count == data@[20]
                            && demixing_matrix@ =~= spec_i16_seq_from_le_bytes(
                                data@,
                                21,
                                (data@[9] as int) * ((data@[19] as int) + (data@[20] as int)),
                            )
                    }
                    ChannelMapping::Family255 { stream_count, coupled_count, mapping } => {
                        data@[18] == 255u8
                            && *stream_count == data@[19]
                            && *coupled_count == data@[20]
                            && mapping@ =~= data@.subrange(21, 21 + (data@[9] as int))
                    }
                }
            ),
            ret matches Ok(h) ==> (
                spec_head_well_formed(&h)
                && (h.version <= 1u8 ==> data@ =~= spec_head_serialized(&h))
                && (h.version >= 2u8 ==> (
                    data@.len() >= spec_head_serialized(&h).len()
                    && data@.subrange(0, spec_head_serialized(&h).len() as int) =~= spec_head_serialized(&h)
                ))
            ),
    ))]
    pub fn parse(data: &[u8]) -> Result<Self, OggOpusError> {
        if data.len() < 8 {
            return Err(OggOpusError::NotFormat);
        }
        if data[0] != 0x4Fu8
            || data[1] != 0x70u8
            || data[2] != 0x75u8
            || data[3] != 0x73u8
            || data[4] != 0x48u8
            || data[5] != 0x65u8
            || data[6] != 0x61u8
            || data[7] != 0x64u8
        {
            return Err(OggOpusError::NotFormat);
        }
        if data.len() < OPUS_HEAD_MIN_LEN {
            return Err(OggOpusError::BadHeader);
        }
        let version = data[8];
        if version >= 16u8 {
            return Err(OggOpusError::BadVersion(version));
        }
        let channels = data[9];
        if channels == 0u8 {
            return Err(OggOpusError::BadHeader);
        }
        let pre_skip = read_u16_le(data, 10);
        let input_sample_rate = read_u32_le(data, 12);
        let output_gain = read_i16_le(data, 16);
        let mapping_family = data[18];

        let mapping = match mapping_family {
            0u8 => {
                if channels > 2u8 {
                    return Err(OggOpusError::BadHeader);
                }
                if version <= 1u8 && data.len() != OPUS_HEAD_MIN_LEN {
                    return Err(OggOpusError::BadHeader);
                }
                ChannelMapping::Family0
            }
            1u8 => {
                if channels > 8u8 {
                    return Err(OggOpusError::BadHeader);
                }
                let expected = 21 + (channels as usize);
                if data.len() < expected || (version <= 1u8 && data.len() != expected) {
                    return Err(OggOpusError::BadHeader);
                }
                let (stream_count, coupled_count, map) = parse_mapping_table(data, channels)?;
                ChannelMapping::Family1 {
                    stream_count,
                    coupled_count,
                    mapping: map,
                }
            }
            2u8 => {
                if !is_valid_ambisonics_channels(channels) {
                    return Err(OggOpusError::BadHeader);
                }
                let expected = 21 + (channels as usize);
                if data.len() < expected || (version <= 1u8 && data.len() != expected) {
                    return Err(OggOpusError::BadHeader);
                }
                let (stream_count, coupled_count, map) = parse_mapping_table(data, channels)?;
                ChannelMapping::Family2 {
                    stream_count,
                    coupled_count,
                    mapping: map,
                }
            }
            3u8 => {
                if !is_valid_ambisonics_channels(channels) {
                    return Err(OggOpusError::BadHeader);
                }
                if data.len() < 21 {
                    return Err(OggOpusError::BadHeader);
                }
                let stream_count = data[19];
                let coupled_count = data[20];
                let limit_u16 = (stream_count as u16) + (coupled_count as u16);
                if stream_count == 0 || coupled_count > stream_count || limit_u16 > 255 {
                    return Err(OggOpusError::BadHeader);
                }
                let limit = limit_u16 as usize;
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert((channels as int) * (limit as int) <= 255 * 255) by (nonlinear_arith)
                        requires 0 <= channels <= 255 && 0 <= limit <= 255;
                }
                let entries = (channels as usize) * limit;
                let expected = 21 + 2 * entries;
                if data.len() < expected || (version <= 1u8 && data.len() != expected) {
                    return Err(OggOpusError::BadHeader);
                }
                let demixing_matrix =
                    parse_demixing_matrix(data, channels, stream_count, coupled_count, entries);
                ChannelMapping::Family3 {
                    stream_count,
                    coupled_count,
                    demixing_matrix,
                }
            }
            255u8 => {
                let expected = 21 + (channels as usize);
                if data.len() < expected || (version <= 1u8 && data.len() != expected) {
                    return Err(OggOpusError::BadHeader);
                }
                let (stream_count, coupled_count, map) = parse_mapping_table(data, channels)?;
                ChannelMapping::Family255 {
                    stream_count,
                    coupled_count,
                    mapping: map,
                }
            }
            other => return Err(OggOpusError::InvalidMappingFamily(other)),
        };

        let head = Self {
            version,
            channels,
            pre_skip,
            input_sample_rate,
            output_gain,
            mapping_family,
            mapping,
        };

        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_u16_le_bytes_inverse(data@[10], data@[11]);
            lemma_u32_le_bytes_inverse(data@[12], data@[13], data@[14], data@[15]);
            lemma_i16_le_bytes_inverse(data@[16], data@[17]);
            assert(data@.subrange(0, 19) =~= spec_head_prefix(&head));
            let ser = spec_head_serialized(&head);
            assert(data@.len() >= ser.len());
            assert(data@.subrange(0, ser.len() as int) =~= ser);
            if head.version <= 1u8 {
                assert(data@ =~= ser);
            }
        }

        Ok(head)
    }

    /// Serialize this `OpusHead` into its RFC 7845 §5.1 / RFC 8486 §3 wire representation.
    #[cfg_attr(verus_keep_ghost, verus_spec(ret =>
        ensures
            spec_head_well_formed(self) <==> ret is Ok,
            ret matches Ok(bytes) ==> bytes@ =~= spec_head_serialized(self),
    ))]
    pub fn serialize(&self) -> Result<Vec<u8>, OggOpusError> {
        if self.version >= 16u8 {
            return Err(OggOpusError::BadVersion(self.version));
        }
        if self.channels == 0u8 {
            return Err(OggOpusError::BadHeader);
        }

        let ps = self.pre_skip;
        let sr = self.input_sample_rate;
        let og = self.output_gain as u16;
        let prefix: [u8; 19] = [
            0x4Fu8,
            0x70u8,
            0x75u8,
            0x73u8,
            0x48u8,
            0x65u8,
            0x61u8,
            0x64u8,
            self.version,
            self.channels,
            (ps & 0xFFu16) as u8,
            ((ps >> 8u16) & 0xFFu16) as u8,
            (sr & 0xFFu32) as u8,
            ((sr >> 8u32) & 0xFFu32) as u8,
            ((sr >> 16u32) & 0xFFu32) as u8,
            ((sr >> 24u32) & 0xFFu32) as u8,
            (og & 0xFFu16) as u8,
            ((og >> 8u16) & 0xFFu16) as u8,
            self.mapping_family,
        ];

        match (self.mapping_family, &self.mapping) {
            (0u8, ChannelMapping::Family0) => {
                if self.channels > 2u8 {
                    return Err(OggOpusError::BadHeader);
                }
                let mut out: Vec<u8> = Vec::with_capacity(19);
                out.extend_from_slice(&prefix);
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert((&prefix)@ =~= spec_head_prefix(self));
                    assert(out@ =~= spec_head_serialized(self));
                }
                Ok(out)
            }
            (
                1u8,
                ChannelMapping::Family1 {
                    stream_count,
                    coupled_count,
                    mapping,
                },
            ) => {
                if self.channels > 8u8 {
                    return Err(OggOpusError::BadHeader);
                }
                if !validate_mapping_table(self.channels, *stream_count, *coupled_count, mapping) {
                    return Err(OggOpusError::BadHeader);
                }
                let mut out: Vec<u8> = Vec::with_capacity(21 + mapping.len());
                out.extend_from_slice(&prefix);
                out.push(*stream_count);
                out.push(*coupled_count);
                out.extend_from_slice(mapping);
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert((&prefix)@ =~= spec_head_prefix(self));
                    assert(out@ =~= spec_head_serialized(self));
                }
                Ok(out)
            }
            (
                2u8,
                ChannelMapping::Family2 {
                    stream_count,
                    coupled_count,
                    mapping,
                },
            ) => {
                if !is_valid_ambisonics_channels(self.channels) {
                    return Err(OggOpusError::BadHeader);
                }
                if !validate_mapping_table(self.channels, *stream_count, *coupled_count, mapping) {
                    return Err(OggOpusError::BadHeader);
                }
                let mut out: Vec<u8> = Vec::with_capacity(21 + mapping.len());
                out.extend_from_slice(&prefix);
                out.push(*stream_count);
                out.push(*coupled_count);
                out.extend_from_slice(mapping);
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert((&prefix)@ =~= spec_head_prefix(self));
                    assert(out@ =~= spec_head_serialized(self));
                }
                Ok(out)
            }
            (
                3u8,
                ChannelMapping::Family3 {
                    stream_count,
                    coupled_count,
                    demixing_matrix,
                },
            ) => {
                if !is_valid_ambisonics_channels(self.channels) {
                    return Err(OggOpusError::BadHeader);
                }
                let limit_u16 = (*stream_count as u16) + (*coupled_count as u16);
                if *stream_count == 0 || *coupled_count > *stream_count || limit_u16 > 255 {
                    return Err(OggOpusError::BadHeader);
                }
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert((self.channels as int) * (limit_u16 as int) <= 255 * 255) by (nonlinear_arith)
                        requires 0 <= self.channels <= 255 && 0 <= limit_u16 <= 255;
                }
                let entries = (self.channels as usize) * (limit_u16 as usize);
                if demixing_matrix.len() != entries {
                    return Err(OggOpusError::BadHeader);
                }
                let mut out: Vec<u8> = Vec::with_capacity(21 + 2 * entries);
                out.extend_from_slice(&prefix);
                out.push(*stream_count);
                out.push(*coupled_count);
                let mut k: usize = 0;
                #[cfg_attr(verus_keep_ghost, verus_spec(
                    invariant
                        0 <= k <= entries,
                        entries == demixing_matrix@.len(),
                        (&prefix)@ =~= spec_head_prefix(self),
                        out@ =~= spec_head_prefix(self)
                            + seq![*stream_count, *coupled_count]
                            + spec_i16_seq_le_bytes(demixing_matrix@.subrange(0, k as int)),
                    decreases entries - k,
                ))]
                while k < entries && k < demixing_matrix.len() {
                    let v = demixing_matrix[k];
                    let vu = v as u16;
                    out.push((vu & 0xFFu16) as u8);
                    out.push(((vu >> 8u16) & 0xFFu16) as u8);
                    #[cfg(verus_keep_ghost)]
                    proof! {
                        let prev = demixing_matrix@.subrange(0, k as int);
                        let next = demixing_matrix@.subrange(0, (k + 1) as int);
                        assert(next =~= prev.push(v));
                        lemma_i16_seq_le_bytes_push(prev, v);
                        assert(out@ =~= spec_head_prefix(self)
                            + seq![*stream_count, *coupled_count]
                            + spec_i16_seq_le_bytes(next));
                    }
                    k += 1;
                }
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert(demixing_matrix@.subrange(0, entries as int) =~= demixing_matrix@);
                    assert(out@ =~= spec_head_serialized(self));
                }
                Ok(out)
            }
            (
                255u8,
                ChannelMapping::Family255 {
                    stream_count,
                    coupled_count,
                    mapping,
                },
            ) => {
                if !validate_mapping_table(self.channels, *stream_count, *coupled_count, mapping) {
                    return Err(OggOpusError::BadHeader);
                }
                let mut out: Vec<u8> = Vec::with_capacity(21 + mapping.len());
                out.extend_from_slice(&prefix);
                out.push(*stream_count);
                out.push(*coupled_count);
                out.extend_from_slice(mapping);
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert((&prefix)@ =~= spec_head_prefix(self));
                    assert(out@ =~= spec_head_serialized(self));
                }
                Ok(out)
            }
            (f, _) => {
                if f == 0u8 || f == 1u8 || f == 2u8 || f == 3u8 || f == 255u8 {
                    Err(OggOpusError::BadHeader)
                } else {
                    Err(OggOpusError::InvalidMappingFamily(f))
                }
            }
        }
    }
}

/// Executable Verus-verified witness of Theorem 1:
/// `OpusHead::parse(&head.serialize()?) == Ok(head)` across all 5 mapping families (`0, 1, 2, 3, 255`).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        spec_head_well_formed(head),
    ensures
        ret matches Ok(parsed) && spec_head_eq(&parsed, head),
))]
pub fn verified_head_roundtrip(head: &OpusHead) -> Result<OpusHead, OggOpusError> {
    let bytes = head.serialize()?;
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_serialized_head_valid(head, bytes@);
    }
    OpusHead::parse(&bytes)
}

/// Computes the RFC 7845 linear playback gain `10^((header_gain + r128_gain + offset_q8) / (20 * 256))`.
#[cfg(not(verus_keep_ghost))]
pub fn total_gain_linear(header_gain: i16, r128_gain: i16, offset_q8: i32) -> f64 {
    let total_q8 = i64::from(header_gain) + i64::from(r128_gain) + i64::from(offset_q8);
    10.0_f64.powf((total_q8 as f64) / (20.0 * 256.0))
}

#[cfg(not(verus_keep_ghost))]
impl OpusHead {
    /// Returns the header output gain in dB (`output_gain / 256.0`).
    pub fn output_gain_db(&self) -> f64 {
        f64::from(self.output_gain) / 256.0
    }

    /// Returns the linear amplitude multiplier for `self.output_gain`:
    /// `10^(output_gain / (20 * 256))`.
    pub fn output_gain_linear(&self) -> f64 {
        total_gain_linear(self.output_gain, 0, 0)
    }

    /// Computes combined linear gain `10^((header_gain + r128_gain + offset_q8) / (20 * 256))`.
    pub fn total_gain_linear(header_gain: i16, r128_gain: i16, offset_q8: i32) -> f64 {
        total_gain_linear(header_gain, r128_gain, offset_q8)
    }
}
