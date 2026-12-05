//! Verus Q1 verified audio container framing helpers:
//! RIFF/AIFF even-alignment padding, WAV plausible-length predicate,
//! `WAVEFORMATEXTENSIBLE` channel masks & GUIDs, RF64 `ds64` parser, and format probing.

use crate::DspUtilError;

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Microsoft `KSDATAFORMAT_SUBTYPE_PCM` (`{00000001-0000-0010-8000-00aa00389b71}`).
pub const WAV_PCM_GUID: [u8; 16] = [
    0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00,
    0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71,
];

/// Microsoft `KSDATAFORMAT_SUBTYPE_IEEE_FLOAT` (`{00000003-0000-0010-8000-00aa00389b71}`).
pub const WAV_IEEE_GUID: [u8; 16] = [
    0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00,
    0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71,
];

/// Standard Microsoft `WAVEFORMATEXTENSIBLE` speaker bitmasks for `1..=8` channels
/// (`xiph/opus-tools/src/wav_io.c`).
pub const WAV_CHANNEL_MASKS: [u32; 8] = [
    0x0004, // 1.0 mono: FC
    0x0003, // 2.0 stereo: FL | FR
    0x0007, // 3.0 linear: FL | FR | FC
    0x0033, // 4.0 quad: FL | FR | BL | BR
    0x0037, // 5.0: FL | FR | FC | BL | BR
    0x003F, // 5.1: FL | FR | FC | LFE | BL | BR
    0x070F, // 6.1: FL | FR | FC | LFE | BC | SL | SR
    0x063F, // 7.1: FL | FR | FC | LFE | BL | BR | SL | SR
];

/// Parsed 28-byte fixed header of an EBU Tech 3306 RF64 `ds64` chunk.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ds64Header {
    pub riff_size: u64,
    pub data_size: u64,
    pub sample_count: u64,
    pub table_length: u32,
}

/// Auto-detected audio container format from initial magic bytes.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectedFormat {
    Wav,
    Rf64,
    Aiff,
    Aifc,
    Flac,
    OggFlac,
    Unknown,
}

#[cfg(verus_keep_ghost)]
verus! {

pub open spec fn spec_u32_le(s: Seq<u8>, off: int) -> u32
    recommends
        0 <= off && off + 4 <= s.len(),
{
    (s[off] as u32)
        | ((s[off + 1] as u32) << 8u32)
        | ((s[off + 2] as u32) << 16u32)
        | ((s[off + 3] as u32) << 24u32)
}

pub open spec fn spec_u64_le(s: Seq<u8>, off: int) -> u64
    recommends
        0 <= off && off + 8 <= s.len(),
{
    (s[off] as u64)
        | ((s[off + 1] as u64) << 8u64)
        | ((s[off + 2] as u64) << 16u64)
        | ((s[off + 3] as u64) << 24u64)
        | ((s[off + 4] as u64) << 32u64)
        | ((s[off + 5] as u64) << 40u64)
        | ((s[off + 6] as u64) << 48u64)
        | ((s[off + 7] as u64) << 56u64)
}

pub open spec fn spec_wav_channel_mask(mapping_family: u8, channels: int) -> u32 {
    if mapping_family != 1u8 {
        0u32
    } else if channels == 1 {
        0x0004u32
    } else if channels == 2 {
        0x0003u32
    } else if channels == 3 {
        0x0007u32
    } else if channels == 4 {
        0x0033u32
    } else if channels == 5 {
        0x0037u32
    } else if channels == 6 {
        0x003Fu32
    } else if channels == 7 {
        0x070Fu32
    } else if channels == 8 {
        0x063Fu32
    } else {
        0u32
    }
}

} // verus!

/// Rounds a RIFF/AIFF subchunk length up to the next even byte boundary without overflow.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (chunk_len == u64::MAX) ==> ret.is_none(),
        (chunk_len < u64::MAX) ==> (
            ret matches Some(p)
            && p >= chunk_len
            && (p as int) <= (chunk_len as int) + 1
            && p % 2 == 0
        ),
))]
pub fn riff_padded_chunk_size(chunk_len: u64) -> Option<u64> {
    if (chunk_len & 1u64) == 0u64 {
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(((chunk_len & 1u64) == 0u64) ==> (chunk_len % 2u64 == 0u64)) by (bit_vector);
        }
        Some(chunk_len)
    } else if chunk_len < u64::MAX {
        let padded = chunk_len + 1u64;
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(((chunk_len & 1u64) != 0u64) ==> ((chunk_len % 2u64) == 1u64)) by (bit_vector);
        }
        Some(padded)
    } else {
        None
    }
}

/// Checks whether a 32-bit RIFF WAV `data` chunk length is plausible
/// (`audio-in.c:674`: strictly greater than `4 * channels * sample_bytes` and below `0x7FFF_0000`).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (channels == 0 || sample_bytes == 0) ==> !ret,
        (data_len >= 0x7FFF_0000u32) ==> !ret,
        ret == (
            channels > 0
            && sample_bytes > 0
            && (data_len as int) > (channels as int) * (sample_bytes as int) * 4
            && data_len < 0x7FFF_0000u32
        ),
))]
pub fn wav_data_length_plausible(data_len: u32, channels: u16, sample_bytes: u16) -> bool {
    if channels == 0 || sample_bytes == 0 {
        return false;
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        assert((channels as int) * (sample_bytes as int) <= 65535 * 65535)
            by (nonlinear_arith)
            requires
                0 <= channels <= 65535,
                0 <= sample_bytes <= 65535;
    }
    let frame_bytes: u64 = (channels as u64) * (sample_bytes as u64);
    #[cfg(verus_keep_ghost)]
    proof! {
        assert((frame_bytes as int) == (channels as int) * (sample_bytes as int));
        assert((frame_bytes as int) * 4 <= 65535 * 65535 * 4);
    }
    let min_bytes: u64 = frame_bytes * 4u64;
    (data_len as u64) > min_bytes && data_len < 0x7FFF_0000u32
}

/// Returns the Microsoft `WAVEFORMATEXTENSIBLE` channel mask for Opus `mapping_family` and `channels`.
///
/// Returns `0` (undeclared) whenever `mapping_family != 1` or `channels` is outside `1..=8`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret == spec_wav_channel_mask(mapping_family, channels as int),
        (mapping_family != 1 || channels < 1 || channels > 8) ==> ret == 0u32,
))]
pub fn wav_channel_mask(mapping_family: u8, channels: usize) -> u32 {
    if mapping_family != 1 {
        return 0;
    }
    match channels {
        1 => 0x0004,
        2 => 0x0003,
        3 => 0x0007,
        4 => 0x0033,
        5 => 0x0037,
        6 => 0x003F,
        7 => 0x070F,
        8 => 0x063F,
        _ => 0,
    }
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        off + 4 <= bytes@.len(),
    ensures
        ret == spec_u32_le(bytes@, off as int),
))]
fn read_u32_le(bytes: &[u8], off: usize) -> u32 {
    (bytes[off] as u32)
        | ((bytes[off + 1] as u32) << 8u32)
        | ((bytes[off + 2] as u32) << 16u32)
        | ((bytes[off + 3] as u32) << 24u32)
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        off + 8 <= bytes@.len(),
    ensures
        ret == spec_u64_le(bytes@, off as int),
))]
fn read_u64_le(bytes: &[u8], off: usize) -> u64 {
    (bytes[off] as u64)
        | ((bytes[off + 1] as u64) << 8u64)
        | ((bytes[off + 2] as u64) << 16u64)
        | ((bytes[off + 3] as u64) << 24u64)
        | ((bytes[off + 4] as u64) << 32u64)
        | ((bytes[off + 5] as u64) << 40u64)
        | ((bytes[off + 6] as u64) << 48u64)
        | ((bytes[off + 7] as u64) << 56u64)
}

/// Parses the 28-byte fixed header of an RF64 `ds64` chunk in total, panic-free fashion.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (bytes@.len() < 28) ==> (ret matches Err(DspUtilError::MalformedHeader)),
        (bytes@.len() >= 28) ==> (
            ret matches Ok(h)
            && h.riff_size == spec_u64_le(bytes@, 0)
            && h.data_size == spec_u64_le(bytes@, 8)
            && h.sample_count == spec_u64_le(bytes@, 16)
            && h.table_length == spec_u32_le(bytes@, 24)
        ),
))]
pub fn parse_ds64_header(bytes: &[u8]) -> Result<Ds64Header, DspUtilError> {
    if bytes.len() < 28 {
        return Err(DspUtilError::MalformedHeader);
    }
    Ok(Ds64Header {
        riff_size: read_u64_le(bytes, 0),
        data_size: read_u64_le(bytes, 8),
        sample_count: read_u64_le(bytes, 16),
        table_length: read_u32_le(bytes, 24),
    })
}

/// Detects the audio container format from an initial header byte slice without panicking.
///
/// Recognizes standard WAV (`RIFF..WAVE`), RF64 (`RF64..WAVE`), AIFF (`FORM..AIFF`),
/// AIFC (`FORM..AIFC`), native FLAC (`fLaC` or `ID3` + syncsafe tag + `fLaC`), and
/// Ogg-FLAC (`OggS` + `\x7fFLAC` BOS packet).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        (header@.len() < 4) ==> ret == DetectedFormat::Unknown,
))]
pub fn detect_format(header: &[u8]) -> DetectedFormat {
    if header.len() < 4 {
        return DetectedFormat::Unknown;
    }
    let b0 = header[0];
    let b1 = header[1];
    let b2 = header[2];
    let b3 = header[3];

    // Native FLAC: "fLaC"
    if b0 == b'f' && b1 == b'L' && b2 == b'a' && b3 == b'C' {
        return DetectedFormat::Flac;
    }

    // Native FLAC with leading ID3v2 tag
    if b0 == b'I' && b1 == b'D' && b2 == b'3' && header.len() >= 10 {
        let s0 = header[6];
        let s1 = header[7];
        let s2 = header[8];
        let s3 = header[9];
        if ((s0 | s1 | s2 | s3) & 0x80u8) == 0u8 {
            let id3_payload: usize = ((s0 as usize) << 21usize)
                | ((s1 as usize) << 14usize)
                | ((s2 as usize) << 7usize)
                | (s3 as usize);
            if id3_payload <= usize::MAX - 14usize {
                let off = id3_payload + 10usize;
                if off + 4usize <= header.len()
                    && header[off] == b'f'
                    && header[off + 1] == b'L'
                    && header[off + 2] == b'a'
                    && header[off + 3] == b'C'
                {
                    return DetectedFormat::Flac;
                }
            }
        }
    }

    // RIFF / RF64 / AIFF / AIFC require at least 12 bytes
    if header.len() >= 12 {
        let f8 = header[8];
        let f9 = header[9];
        let f10 = header[10];
        let f11 = header[11];

        if b0 == b'R' && b1 == b'I' && b2 == b'F' && b3 == b'F'
            && f8 == b'W' && f9 == b'A' && f10 == b'V' && f11 == b'E'
        {
            return DetectedFormat::Wav;
        }
        if b0 == b'R' && b1 == b'F' && b2 == b'6' && b3 == b'4'
            && f8 == b'W' && f9 == b'A' && f10 == b'V' && f11 == b'E'
        {
            return DetectedFormat::Rf64;
        }
        if b0 == b'F' && b1 == b'O' && b2 == b'R' && b3 == b'M'
            && f8 == b'A' && f9 == b'I' && f10 == b'F'
        {
            if f11 == b'F' {
                return DetectedFormat::Aiff;
            }
            if f11 == b'C' {
                return DetectedFormat::Aifc;
            }
        }
    }

    // Ogg-FLAC: "OggS" + page_segments at offset 26 + "\x7fFLAC" at start of BOS packet
    if b0 == b'O' && b1 == b'g' && b2 == b'g' && b3 == b'S' && header.len() >= 27 {
        let segs = header[26] as usize;
        let pkt_off = 27usize + segs;
        if pkt_off + 5usize <= header.len()
            && header[pkt_off] == 0x7Fu8
            && header[pkt_off + 1] == b'F'
            && header[pkt_off + 2] == b'L'
            && header[pkt_off + 3] == b'A'
            && header[pkt_off + 4] == b'C'
        {
            return DetectedFormat::OggFlac;
        }
    }

    DetectedFormat::Unknown
}
