//! Verified RFC 6716 Section 3 Opus packet TOC, framing, self-delimited sizing,
//! and CVE-2013-0899 non-overflow padding header parser.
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
pub const MAX_PACKET_SAMPLES_48K: u16 = 5760;

#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifiedPacketError {
    BadArgument,
    InvalidPacket,
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TocFields {
    pub config: u8,
    pub mode_code: u8,
    pub bandwidth_code: u8,
    pub nb_channels: u8,
    pub code: u8,
    pub samples_per_frame_48k: u16,
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedPacketMeta {
    pub toc: u8,
    pub frame_count: usize,
    pub frame_offsets: [usize; 48],
    pub frame_sizes: [u16; 48],
    pub payload_offset: usize,
    pub padding_offset: usize,
    pub padding_len: usize,
    pub packet_offset: usize,
    pub samples_per_frame_48k: u16,
    pub total_samples_48k: u16,
}

verus! {

pub open spec fn spec_toc_config(toc: u8) -> int {
    (toc >> 3u8) as int
}

pub open spec fn spec_toc_channels(toc: u8) -> int {
    if (toc & 0x04u8) != 0u8 { 2 } else { 1 }
}

pub open spec fn spec_toc_code(toc: u8) -> int {
    (toc & 0x03u8) as int
}

/// 0 = SILK (config 0..12), 1 = HYBRID (config 12..16), 2 = CELT (config 16..32).
pub open spec fn spec_toc_mode(toc: u8) -> int {
    let cfg = spec_toc_config(toc);
    if cfg >= 16 {
        2
    } else if cfg >= 12 {
        1
    } else {
        0
    }
}

/// RFC 6716 Table 2 bandwidth code: 0 = NB, 1 = MB, 2 = WB, 3 = SWB, 4 = FB.
pub open spec fn spec_toc_bandwidth(toc: u8) -> int {
    let cfg = spec_toc_config(toc);
    if cfg < 4 {
        0
    } else if cfg < 8 {
        1
    } else if cfg < 12 {
        2
    } else if cfg < 14 {
        3
    } else if cfg < 16 {
        4
    } else if cfg < 20 {
        0
    } else if cfg < 24 {
        2
    } else if cfg < 28 {
        3
    } else {
        4
    }
}

/// RFC 6716 Table 2 samples per frame at 48 kHz (`120..=2880`, multiples of `120`).
pub open spec fn spec_samples_per_frame_48k(toc: u8) -> int {
    let cfg = spec_toc_config(toc);
    if cfg >= 16 {
        let sc = cfg % 4;
        if sc == 0 {
            120
        } else if sc == 1 {
            240
        } else if sc == 2 {
            480
        } else {
            960
        }
    } else if cfg >= 12 {
        if (cfg % 2) == 1 { 960 } else { 480 }
    } else {
        let sc = cfg % 4;
        if sc == 0 {
            480
        } else if sc == 1 {
            960
        } else if sc == 2 {
            1920
        } else {
            2880
        }
    }
}

/// Sum of the prefix `sizes[0..n]`.
pub open spec fn spec_sum_frame_sizes(sizes: Seq<u16>, n: int) -> int
    decreases n,
{
    if n <= 0 {
        0
    } else {
        spec_sum_frame_sizes(sizes, n - 1) + sizes[n - 1] as int
    }
}

pub proof fn lemma_sum_frame_sizes_nonneg(sizes: Seq<u16>, n: int)
    requires
        0 <= n <= sizes.len(),
    ensures
        spec_sum_frame_sizes(sizes, n) >= 0,
    decreases n,
{
    if n > 0 {
        lemma_sum_frame_sizes_nonneg(sizes, n - 1);
    }
}

pub proof fn lemma_sum_frame_sizes_mono(sizes: Seq<u16>, k: int, n: int)
    requires
        0 <= k <= n <= sizes.len(),
    ensures
        spec_sum_frame_sizes(sizes, k) <= spec_sum_frame_sizes(sizes, n),
    decreases n - k,
{
    if k < n {
        lemma_sum_frame_sizes_mono(sizes, k, n - 1);
    }
}

pub proof fn lemma_sum_frame_sizes_uniform(sizes: Seq<u16>, n: int, val: u16)
    requires
        0 <= n <= sizes.len(),
        forall|j: int| 0 <= j < n ==> sizes[j] == val,
    ensures
        spec_sum_frame_sizes(sizes, n) == n * (val as int),
    decreases n,
{
    if n > 0 {
        lemma_sum_frame_sizes_uniform(sizes, n - 1, val);
        assert(sizes[n - 1] == val);
        assert((n - 1) * (val as int) + (val as int) == n * (val as int)) by (nonlinear_arith);
    } else {
        assert(0int * (val as int) == 0int) by (nonlinear_arith);
    }
}

pub proof fn lemma_sum_frame_sizes_eq_prefix(a: Seq<u16>, b: Seq<u16>, n: int)
    requires
        0 <= n <= a.len(),
        n <= b.len(),
        forall|j: int| 0 <= j < n ==> a[j] == b[j],
    ensures
        spec_sum_frame_sizes(a, n) == spec_sum_frame_sizes(b, n),
    decreases n,
{
    if n > 0 {
        lemma_sum_frame_sizes_eq_prefix(a, b, n - 1);
    }
}

pub proof fn lemma_toc_bit_bounds(toc: u8)
    ensures
        (toc >> 3u8) < 32u8,
        (toc & 0x03u8) < 4u8,
        ((toc >> 3u8) >= 16u8) <==> ((toc & 0x80u8) != 0u8),
        ((toc >> 3u8) >= 12u8 && (toc >> 3u8) < 16u8)
            <==> ((toc & 0x80u8) == 0u8 && (toc & 0x60u8) == 0x60u8),
        ((toc >> 3u8) & 3u8) == ((toc >> 3u8) % 4u8),
        (((toc >> 3u8) % 2u8) == 1u8) <==> ((toc & 0x08u8) != 0u8),
        ((toc >> 5u8) & 0x03u8) == ((toc >> 3u8) / 4u8) % 4u8,
        (((toc >> 3u8) == 14u8 || (toc >> 3u8) == 15u8)
            <==> ((toc & 0x80u8) == 0u8 && (toc & 0x60u8) == 0x60u8 && (toc & 0x10u8) != 0u8)),
{
    assert((toc >> 3u8) < 32u8) by (bit_vector);
    assert((toc & 0x03u8) < 4u8) by (bit_vector);
    assert(((toc >> 3u8) >= 16u8) <==> ((toc & 0x80u8) != 0u8)) by (bit_vector);
    assert(((toc >> 3u8) >= 12u8 && (toc >> 3u8) < 16u8)
        <==> ((toc & 0x80u8) == 0u8 && (toc & 0x60u8) == 0x60u8)) by (bit_vector);
    assert(((toc >> 3u8) & 3u8) == ((toc >> 3u8) % 4u8)) by (bit_vector);
    assert((((toc >> 3u8) % 2u8) == 1u8) <==> ((toc & 0x08u8) != 0u8)) by (bit_vector);
    assert(((toc >> 5u8) & 0x03u8) == ((toc >> 3u8) / 4u8) % 4u8) by (bit_vector);
    assert(((toc >> 3u8) == 14u8 || (toc >> 3u8) == 15u8)
        <==> ((toc & 0x80u8) == 0u8 && (toc & 0x60u8) == 0x60u8 && (toc & 0x10u8) != 0u8))
        by (bit_vector);
}

} // verus!

/// Total RFC 6716 Section 3.1 TOC decoder.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        res.config < 32,
        res.config as int == spec_toc_config(toc),
        res.mode_code <= 2,
        res.mode_code as int == spec_toc_mode(toc),
        res.bandwidth_code <= 4,
        res.bandwidth_code as int == spec_toc_bandwidth(toc),
        res.nb_channels == 1 || res.nb_channels == 2,
        res.nb_channels as int == spec_toc_channels(toc),
        res.code < 4,
        res.code as int == spec_toc_code(toc),
        res.samples_per_frame_48k as int == spec_samples_per_frame_48k(toc),
        120 <= res.samples_per_frame_48k <= 2880,
        res.samples_per_frame_48k % 120 == 0,
        res.mode_code != 2 ==> (
            res.samples_per_frame_48k == 480
                || res.samples_per_frame_48k == 960
                || res.samples_per_frame_48k == 1920
                || res.samples_per_frame_48k == 2880
        ),
))]
pub fn decode_toc(toc: u8) -> TocFields {
    proof! {
        lemma_toc_bit_bounds(toc);
    }
    let config: u8 = toc >> 3u8;
    let nb_channels: u8 = if (toc & 0x04u8) != 0u8 { 2u8 } else { 1u8 };
    let code: u8 = toc & 0x03u8;

    let mode_code: u8 = if config >= 16u8 {
        2u8
    } else if config >= 12u8 {
        1u8
    } else {
        0u8
    };

    let bandwidth_code: u8 = if config < 4u8 {
        0u8
    } else if config < 8u8 {
        1u8
    } else if config < 12u8 {
        2u8
    } else if config < 14u8 {
        3u8
    } else if config < 16u8 {
        4u8
    } else if config < 20u8 {
        0u8
    } else if config < 24u8 {
        2u8
    } else if config < 28u8 {
        3u8
    } else {
        4u8
    };

    let size_code: u8 = config % 4u8;
    let samples_per_frame_48k: u16 = if config >= 16u8 {
        if size_code == 0u8 {
            120u16
        } else if size_code == 1u8 {
            240u16
        } else if size_code == 2u8 {
            480u16
        } else {
            960u16
        }
    } else if config >= 12u8 {
        if (config % 2u8) == 1u8 {
            960u16
        } else {
            480u16
        }
    } else if size_code == 0u8 {
        480u16
    } else if size_code == 1u8 {
        960u16
    } else if size_code == 2u8 {
        1920u16
    } else {
        2880u16
    };

    TocFields {
        config,
        mode_code,
        bandwidth_code,
        nb_channels,
        code,
        samples_per_frame_48k,
    }
}

/// Computes samples per frame at arbitrary sample rate `fs_hz` from TOC byte.
/// Matches `opus_packet_get_samples_per_frame` in `src/opus.c` & `rust/src/packet.rs`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        fs_hz == 48_000u32 ==> res == Some(spec_samples_per_frame_48k(toc) as usize),
        match res {
            Some(spf) => spf <= u32::MAX as usize,
            None => true,
        },
))]
pub fn toc_samples_per_frame(toc: u8, fs_hz: u32) -> Option<usize> {
    proof! {
        lemma_toc_bit_bounds(toc);
    }
    let config: u8 = toc >> 3u8;
    let size_code: u8 = config % 4u8;
    let fs64: u64 = fs_hz as u64;

    if config >= 16u8 {
        let scale: u64 = if size_code == 0u8 {
            1u64
        } else if size_code == 1u8 {
            2u64
        } else if size_code == 2u8 {
            4u64
        } else {
            8u64
        };
        let shifted_u32: u32 = fs_hz.wrapping_shl(size_code as u32);
        if fs64 * scale > (u32::MAX as u64) {
            Some((shifted_u32 / 400u32) as usize)
        } else {
            Some(((fs64 * scale) / 400u64) as usize)
        }
    } else if config >= 12u8 {
        if (config % 2u8) == 1u8 {
            Some((fs_hz / 50u32) as usize)
        } else {
            Some((fs_hz / 100u32) as usize)
        }
    } else if size_code == 3u8 {
        if fs_hz > u32::MAX / 60u32 {
            None
        } else {
            Some(((fs64 * 60u64) / 1000u64) as usize)
        }
    } else {
        let scale: u64 = if size_code == 0u8 {
            1u64
        } else if size_code == 1u8 {
            2u64
        } else {
            4u64
        };
        let shifted_u32: u32 = fs_hz.wrapping_shl(size_code as u32);
        if fs64 * scale > (u32::MAX as u64) {
            Some((shifted_u32 / 100u32) as usize)
        } else {
            Some(((fs64 * scale) / 100u64) as usize)
        }
    }
}

/// Returns the raw frame count encoded in the packet header (`0..=63` for Code 3).
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        (len == 0 || len > packet@.len()) <==> res == Err(VerifiedPacketError::BadArgument),
        match res {
            Ok(n) => {
                len >= 1
                    && len <= packet@.len()
                    && n <= 63
                    && ((packet@[0] & 3u8) == 0u8 ==> n == 1)
                    && (((packet@[0] & 3u8) == 1u8 || (packet@[0] & 3u8) == 2u8) ==> n == 2)
                    && ((packet@[0] & 3u8) == 3u8 ==> (len >= 2 && n == (packet@[1] & 0x3Fu8) as usize))
            }
            Err(VerifiedPacketError::BadArgument) => len == 0 || len > packet@.len(),
            Err(VerifiedPacketError::InvalidPacket) => {
                len == 1 && len <= packet@.len() && (packet@[0] & 3u8) == 3u8
            }
        },
))]
pub fn packet_nb_frames(packet: &[u8], len: usize) -> Result<usize, VerifiedPacketError> {
    if len == 0 || len > packet.len() {
        return Err(VerifiedPacketError::BadArgument);
    }

    let b0: u8 = packet[0];
    let count_code: u8 = b0 & 0x03u8;
    if count_code == 0u8 {
        return Ok(1);
    }
    if count_code != 3u8 {
        proof! {
            assert((b0 & 0x03u8) < 4u8) by (bit_vector);
        }
        return Ok(2);
    }
    if len < 2 {
        return Err(VerifiedPacketError::InvalidPacket);
    }
    let b1: u8 = packet[1];
    let raw: u8 = b1 & 0x3Fu8;
    proof! {
        assert((b1 & 0x3Fu8) <= 63u8) by (bit_vector);
    }
    Ok(raw as usize)
}

/// Returns total samples in a packet at `fs_hz`, rejecting packets exceeding 120 ms.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        match res {
            Ok(samples) => (samples as int) * 25 <= (fs_hz as int) * 3,
            Err(_) => true,
        },
        (len == 0 || len > packet@.len()) ==> res == Err(VerifiedPacketError::BadArgument),
))]
pub fn packet_nb_samples(
    packet: &[u8],
    len: usize,
    fs_hz: u32,
) -> Result<usize, VerifiedPacketError> {
    if len == 0 || len > packet.len() {
        return Err(VerifiedPacketError::BadArgument);
    }
    let count: usize = match packet_nb_frames(packet, len) {
        Ok(n) => n,
        Err(e) => return Err(e),
    };
    let spf: usize = match toc_samples_per_frame(packet[0], fs_hz) {
        Some(v) => v,
        None => return Err(VerifiedPacketError::BadArgument),
    };

    let count64: u64 = count as u64;
    let spf64: u64 = spf as u64;
    proof! {
        assert((count64 as int) * (spf64 as int) <= 63int * (u32::MAX as int)) by (nonlinear_arith)
            requires 0 <= count64 <= 63u64 && 0 <= spf64 <= (u32::MAX as u64);
    }
    let samples64: u64 = count64 * spf64;
    if samples64 > (usize::MAX as u64) {
        return Err(VerifiedPacketError::InvalidPacket);
    }
    let max_samples: u64 = (fs_hz as u64) * 3u64;
    let scaled: u64 = samples64 * 25u64;
    if scaled > max_samples {
        Err(VerifiedPacketError::InvalidPacket)
    } else {
        Ok(samples64 as usize)
    }
}

/// Parses a 1-byte (`0..=251`) or 2-byte (`252..=1275`) RFC 6716 frame size at `packet[idx..]`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        idx + rem <= packet@.len(),
    ensures
        rem == 0 ==> res == Err(VerifiedPacketError::InvalidPacket),
        match res {
            Ok((sb, sz)) => {
                sb <= rem
                    && sz <= MAX_FRAME_BYTES
                    && (
                        (sb == 1
                            && sz <= 251
                            && sz == packet@[idx as int] as usize)
                        || (sb == 2
                            && rem >= 2
                            && packet@[idx as int] >= 252
                            && sz == 4 * (packet@[idx as int + 1] as usize) + (packet@[idx as int] as usize)
                            && 252 <= sz
                            && sz <= MAX_FRAME_BYTES)
                    )
            }
            Err(e) => e == VerifiedPacketError::InvalidPacket,
        },
))]
pub fn parse_frame_size_at(
    packet: &[u8],
    idx: usize,
    rem: usize,
) -> Result<(usize, usize), VerifiedPacketError> {
    let pkt_len: usize = packet.len();
    if rem == 0 || idx >= pkt_len {
        return Err(VerifiedPacketError::InvalidPacket);
    }
    let b0: u8 = packet[idx];
    if b0 < 252u8 {
        Ok((1, b0 as usize))
    } else {
        if rem < 2 || idx + 1 >= pkt_len {
            return Err(VerifiedPacketError::InvalidPacket);
        }
        let b1: u8 = packet[idx + 1];
        let sz: usize = 4 * (b1 as usize) + (b0 as usize);
        Ok((2, sz))
    }
}

/// Decodes an RFC 6716 Section 3.2.5 Code-3 padding header chain starting at `packet[start_idx..]`.
///
/// Proves CVE-2013-0899 non-overflow (`pad <= start_rem <= packet@.len()`),
/// strict in-bounds reads, and strict termination (`decreases rem`).
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        start_idx + start_rem <= packet@.len(),
    ensures
        match res {
            Ok((idx, rem, pad)) => {
                idx >= start_idx + 1
                    && idx + rem + pad == start_idx + start_rem
                    && idx + rem <= packet@.len()
                    && pad <= start_rem
            }
            Err(e) => e == VerifiedPacketError::InvalidPacket,
        },
        start_rem == 0 ==> res == Err(VerifiedPacketError::InvalidPacket),
))]
pub fn parse_padding_header(
    packet: &[u8],
    start_idx: usize,
    start_rem: usize,
) -> Result<(usize, usize, usize), VerifiedPacketError> {
    let pkt_len: usize = packet.len();
    let mut idx: usize = start_idx;
    let mut rem: usize = start_rem;
    let mut pad: usize = 0;
    let mut done: bool = false;

    verus_while! {
        while (!done)
        spec [
            invariant
                pkt_len == packet@.len(),
                start_idx + start_rem <= pkt_len,
                start_idx <= idx,
                idx + rem + pad == start_idx + start_rem,
                idx + rem <= pkt_len,
                done ==> idx >= start_idx + 1,
            decreases if done { 0int } else { (rem as int) + 1 },
        ]
        {
            if rem == 0 || idx >= pkt_len {
                return Err(VerifiedPacketError::InvalidPacket);
            }
            let p: u8 = packet[idx];
            idx = idx + 1;
            rem = rem - 1;

            let tmp: usize = if p == 255u8 { 254usize } else { p as usize };
            if rem < tmp {
                return Err(VerifiedPacketError::InvalidPacket);
            }
            rem = rem - tmp;
            pad = pad + tmp;
            if p != 255u8 {
                done = true;
            }
        }
    }

    Ok((idx, rem, pad))
}

/// Parses `frame_count - 1` VBR frame size headers in a Code-3 packet.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        len <= packet@.len(),
        1 <= frame_count <= MAX_FRAMES_PER_PACKET,
        1 <= start_idx,
        start_idx + start_rem + pad == len,
        forall|j: int| 0 <= j < MAX_FRAMES_PER_PACKET ==> (#[trigger] old(frame_sizes)@[j]) == 0u16,
    ensures
        match res {
            Ok((idx, rem, last_size)) => {
                1 <= idx
                    && idx + rem + pad == len
                    && spec_sum_frame_sizes(final(frame_sizes)@, (frame_count - 1) as int) + last_size == rem
                    && (forall|j: int| 0 <= j < frame_count - 1 ==> (#[trigger] final(frame_sizes)@[j]) <= MAX_FRAME_BYTES)
                    && (forall|j: int| (frame_count - 1) <= j < MAX_FRAMES_PER_PACKET ==> (#[trigger] final(frame_sizes)@[j]) == 0u16)
            }
            Err(e) => e == VerifiedPacketError::InvalidPacket,
        },
))]
fn parse_code3_vbr_sizes(
    packet: &[u8],
    start_idx: usize,
    start_rem: usize,
    pad: usize,
    len: usize,
    frame_count: usize,
    frame_sizes: &mut [u16; 48],
) -> Result<(usize, usize, usize), VerifiedPacketError> {
    let _ = (pad, len);
    let mut idx: usize = start_idx;
    let mut rem: usize = start_rem;
    let mut last_size: usize = start_rem;
    let limit_vbr: usize = frame_count - 1;
    let mut i: usize = 0;

    verus_while! {
        while (i < limit_vbr && i < MAX_FRAMES_PER_PACKET)
        spec [
            invariant
                len <= packet@.len(),
                1 <= frame_count <= MAX_FRAMES_PER_PACKET,
                limit_vbr == frame_count - 1,
                0 <= i <= limit_vbr,
                1 <= idx,
                idx + rem + pad == len,
                spec_sum_frame_sizes(frame_sizes@, i as int) + last_size == rem,
                forall|j: int| 0 <= j < i ==> (#[trigger] frame_sizes@[j]) <= MAX_FRAME_BYTES,
                forall|j: int| i <= j < MAX_FRAMES_PER_PACKET ==> (#[trigger] frame_sizes@[j]) == 0u16,
            decreases limit_vbr - i,
        ]
        {
            let (sb, sz) = match parse_frame_size_at(packet, idx, rem) {
                Ok(v) => v,
                Err(e) => return Err(e),
            };
            if sz > rem - sb {
                return Err(VerifiedPacketError::InvalidPacket);
            }
            if sb + sz > last_size {
                return Err(VerifiedPacketError::InvalidPacket);
            }
            idx = idx + sb;
            rem = rem - sb;
            proof_decl! {
                let ghost prev_sizes = frame_sizes@;
            }
            frame_sizes[i] = sz as u16;
            proof! {
                lemma_sum_frame_sizes_eq_prefix(prev_sizes, frame_sizes@, i as int);
                assert(spec_sum_frame_sizes(frame_sizes@, (i + 1) as int)
                    == spec_sum_frame_sizes(frame_sizes@, i as int) + (sz as int));
            }
            last_size = last_size - (sb + sz);
            i = i + 1;
        }
    }

    Ok((idx, rem, last_size))
}

/// Fills `frame_sizes[0..count]` with `fill_val` and proves exact uniform sum.
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        count <= MAX_FRAMES_PER_PACKET,
        fill_val <= MAX_FRAME_BYTES,
        forall|j: int| 0 <= j < MAX_FRAMES_PER_PACKET ==> (#[trigger] old(frame_sizes)@[j]) == 0u16,
    ensures
        spec_sum_frame_sizes(final(frame_sizes)@, count as int) == (count as int) * (fill_val as int),
        forall|j: int| 0 <= j < count ==> (#[trigger] final(frame_sizes)@[j]) == fill_val,
        forall|j: int| count <= j < MAX_FRAMES_PER_PACKET ==> (#[trigger] final(frame_sizes)@[j]) == 0u16,
))]
fn fill_uniform_frame_sizes(frame_sizes: &mut [u16; 48], count: usize, fill_val: u16) {
    let mut i: usize = 0;
    verus_while! {
        while (i < count && i < MAX_FRAMES_PER_PACKET)
        spec [
            invariant
                count <= MAX_FRAMES_PER_PACKET,
                0 <= i <= count,
                fill_val <= MAX_FRAME_BYTES,
                forall|j: int| 0 <= j < i ==> (#[trigger] frame_sizes@[j]) == fill_val,
                forall|j: int| i <= j < MAX_FRAMES_PER_PACKET ==> (#[trigger] frame_sizes@[j]) == 0u16,
            decreases count - i,
        ]
        {
            frame_sizes[i] = fill_val;
            i = i + 1;
        }
    }
    proof! {
        lemma_sum_frame_sizes_uniform(frame_sizes@, count as int, fill_val);
    }
}

/// Computes cumulative frame offsets `[0..frame_count]` and final padding offset.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        1 <= frame_count <= MAX_FRAMES_PER_PACKET,
        1 <= payload_offset,
        payload_offset + rem + pad == len,
        spec_sum_frame_sizes(frame_sizes@, frame_count as int) <= rem,
        !self_delimited ==> spec_sum_frame_sizes(frame_sizes@, frame_count as int) == rem,
        forall|j: int| 0 <= j < frame_count ==> (#[trigger] frame_sizes@[j]) <= MAX_FRAME_BYTES,
    ensures
        match res {
            Ok((offsets, padding_offset)) => {
                payload_offset <= padding_offset
                    && padding_offset <= payload_offset + rem
                    && padding_offset == payload_offset + spec_sum_frame_sizes(frame_sizes@, frame_count as int)
                    && (!self_delimited ==> padding_offset + pad == len)
                    && forall|j: int|
                        0 <= j < frame_count ==> (
                            frame_sizes@[j] <= MAX_FRAME_BYTES
                                && (#[trigger] offsets@[j]) == payload_offset + spec_sum_frame_sizes(frame_sizes@, j)
                                && offsets@[j] + (frame_sizes@[j] as usize) <= padding_offset
                        )
            }
            Err(e) => e == VerifiedPacketError::InvalidPacket,
        },
))]
fn compute_frame_offsets(
    frame_sizes: &[u16; 48],
    frame_count: usize,
    payload_offset: usize,
    rem: usize,
    pad: usize,
    len: usize,
    self_delimited: bool,
) -> Result<([usize; 48], usize), VerifiedPacketError> {
    let _ = (rem, pad, self_delimited);
    let mut frame_offsets: [usize; 48] = [0usize; 48];
    let mut cursor: usize = payload_offset;
    let mut k: usize = 0;

    verus_while! {
        while (k < frame_count && k < MAX_FRAMES_PER_PACKET)
        spec [
            invariant
                1 <= frame_count <= MAX_FRAMES_PER_PACKET,
                0 <= k <= frame_count,
                1 <= payload_offset,
                payload_offset + rem + pad == len,
                spec_sum_frame_sizes(frame_sizes@, frame_count as int) <= rem,
                !self_delimited ==> spec_sum_frame_sizes(frame_sizes@, frame_count as int) == rem,
                cursor == payload_offset + spec_sum_frame_sizes(frame_sizes@, k as int),
                cursor <= payload_offset + rem,
                forall|j: int| 0 <= j < frame_count ==> (#[trigger] frame_sizes@[j]) <= MAX_FRAME_BYTES,
                forall|j: int|
                    0 <= j < k ==> (
                        (#[trigger] frame_offsets@[j])
                            == payload_offset + spec_sum_frame_sizes(frame_sizes@, j)
                            && frame_offsets@[j] + (frame_sizes@[j] as usize) <= cursor
                    ),
            decreases frame_count - k,
        ]
        {
            let sz: usize = frame_sizes[k] as usize;
            proof! {
                lemma_sum_frame_sizes_nonneg(frame_sizes@, k as int);
                lemma_sum_frame_sizes_mono(frame_sizes@, (k + 1) as int, frame_count as int);
            }
            if sz > len - cursor {
                return Err(VerifiedPacketError::InvalidPacket);
            }
            frame_offsets[k] = cursor;
            cursor = cursor + sz;
            k = k + 1;
        }
    }

    proof! {
        lemma_sum_frame_sizes_nonneg(frame_sizes@, frame_count as int);
    }
    Ok((frame_offsets, cursor))
}

/// Parses a Code-3 packet's count byte, optional padding lacing header, and
/// VBR/CBR frame size prefix.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        1 <= len <= packet@.len(),
        120 <= spf48 <= 2880,
        forall|j: int| 0 <= j < MAX_FRAMES_PER_PACKET ==> (#[trigger] old(frame_sizes)@[j]) == 0u16,
    ensures
        match res {
            Ok((idx, rem, pad, frame_count, cbr, last_size)) => {
                1 <= frame_count <= MAX_FRAMES_PER_PACKET
                    && (spf48 as int) * (frame_count as int) <= MAX_PACKET_SAMPLES_48K
                    && 1 <= idx
                    && idx + rem + pad == len
                    && ((!cbr || !self_delimited) ==> (
                        spec_sum_frame_sizes(final(frame_sizes)@, (frame_count - 1) as int) + last_size == rem
                            && (forall|j: int| 0 <= j < frame_count - 1 ==> (#[trigger] final(frame_sizes)@[j]) <= MAX_FRAME_BYTES)
                            && (forall|j: int| (frame_count - 1) <= j < MAX_FRAMES_PER_PACKET ==> (#[trigger] final(frame_sizes)@[j]) == 0u16)
                    ))
                    && ((cbr && self_delimited) ==> (
                        forall|j: int| 0 <= j < MAX_FRAMES_PER_PACKET ==> (#[trigger] final(frame_sizes)@[j]) == 0u16
                    ))
            }
            Err(e) => e == VerifiedPacketError::InvalidPacket,
        },
))]
fn parse_code3_body(
    packet: &[u8],
    len: usize,
    self_delimited: bool,
    spf48: u16,
    frame_sizes: &mut [u16; 48],
) -> Result<(usize, usize, usize, usize, bool, usize), VerifiedPacketError> {
    let pkt_len: usize = packet.len();
    let mut idx: usize = 1;
    let mut rem: usize = len - 1;
    let mut pad: usize = 0;

    if rem == 0 || idx >= pkt_len {
        return Err(VerifiedPacketError::InvalidPacket);
    }
    let ch: u8 = packet[idx];
    idx = idx + 1;
    rem = rem - 1;

    let fc_u8: u8 = ch & 0x3Fu8;
    proof! {
        assert((ch & 0x3Fu8) <= 63u8) by (bit_vector);
    }
    let frame_count: usize = fc_u8 as usize;
    if frame_count == 0 || frame_count > MAX_FRAMES_PER_PACKET {
        return Err(VerifiedPacketError::InvalidPacket);
    }
    proof! {
        assert((spf48 as int) * (frame_count as int) <= 2880 * 48) by (nonlinear_arith)
            requires 120 <= (spf48 as int) <= 2880 && 1 <= (frame_count as int) <= 48;
    }
    let total_48k_check: usize = (spf48 as usize) * frame_count;
    if total_48k_check > (MAX_PACKET_SAMPLES_48K as usize) {
        return Err(VerifiedPacketError::InvalidPacket);
    }

    if (ch & 0x40u8) != 0u8 {
        let (new_idx, new_rem, new_pad) = match parse_padding_header(packet, idx, rem) {
            Ok(v) => v,
            Err(e) => return Err(e),
        };
        idx = new_idx;
        rem = new_rem;
        pad = new_pad;
    }

    let cbr: bool = (ch & 0x80u8) == 0u8;
    let mut last_size: usize = rem;
    if !cbr {
        let (new_idx, new_rem, new_last) =
            match parse_code3_vbr_sizes(packet, idx, rem, pad, len, frame_count, frame_sizes) {
                Ok(v) => v,
                Err(e) => return Err(e),
            };
        idx = new_idx;
        rem = new_rem;
        last_size = new_last;
    } else if !self_delimited {
        let per_frame: usize = rem / frame_count;
        if per_frame > MAX_FRAME_BYTES {
            return Err(VerifiedPacketError::InvalidPacket);
        }
        proof! {
            assert((per_frame as int) * (frame_count as int) <= 1275 * 48) by (nonlinear_arith)
                requires 0 <= (per_frame as int) <= 1275 && 1 <= (frame_count as int) <= 48;
        }
        if per_frame * frame_count != rem {
            return Err(VerifiedPacketError::InvalidPacket);
        }
        last_size = per_frame;
        fill_uniform_frame_sizes(frame_sizes, frame_count - 1, per_frame as u16);
        proof! {
            assert(((frame_count - 1) as int) * (per_frame as int) + (per_frame as int)
                == (per_frame as int) * (frame_count as int)) by (nonlinear_arith);
            assert(spec_sum_frame_sizes(frame_sizes@, (frame_count - 1) as int) + (last_size as int) == rem as int);
        }
    }

    Ok((idx, rem, pad, frame_count, cbr, last_size))
}

/// Total, panic-free RFC 6716 Section 3 packet framing parser.
///
/// Handles Codes 0..=3, CBR/VBR, Code-3 padding lacing (CVE-2013-0899 safe),
/// and self-delimited framing. Proves exact frame-count, duration (`<= 120 ms`),
/// frame-size (`<= 1275`), and byte-offset accounting invariants.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        (len > packet@.len()) <==> res == Err(VerifiedPacketError::BadArgument),
        (len == 0) ==> res == Err(VerifiedPacketError::InvalidPacket),
        match res {
            Ok(m) => {
                1 <= len
                    && len <= packet@.len()
                    && m.toc == packet@[0]
                    && 1 <= m.frame_count
                    && m.frame_count <= MAX_FRAMES_PER_PACKET
                    && m.samples_per_frame_48k as int == spec_samples_per_frame_48k(m.toc)
                    && 120 <= m.samples_per_frame_48k
                    && m.samples_per_frame_48k <= 2880
                    && m.samples_per_frame_48k % 120 == 0
                    && m.total_samples_48k as int
                        == (m.frame_count as int) * (m.samples_per_frame_48k as int)
                    && 120 <= m.total_samples_48k
                    && m.total_samples_48k <= MAX_PACKET_SAMPLES_48K
                    && m.total_samples_48k % 120 == 0
                    && 1 <= m.payload_offset
                    && m.payload_offset <= m.padding_offset
                    && m.padding_offset <= m.packet_offset
                    && m.packet_offset <= len
                    && m.padding_offset + m.padding_len == m.packet_offset
                    && (!self_delimited ==> m.packet_offset == len)
                    && m.payload_offset + spec_sum_frame_sizes(m.frame_sizes@, m.frame_count as int)
                        == m.padding_offset
                    && (forall|j: int|
                        0 <= j < m.frame_count ==> (
                            m.frame_sizes@[j] <= MAX_FRAME_BYTES
                                && (#[trigger] m.frame_offsets@[j])
                                    == m.payload_offset + spec_sum_frame_sizes(m.frame_sizes@, j)
                                && m.frame_offsets@[j] + (m.frame_sizes@[j] as usize)
                                    <= m.padding_offset
                        ))
                    && (forall|j: int|
                        m.frame_count <= j < MAX_FRAMES_PER_PACKET ==> (
                            #[trigger] m.frame_sizes@[j] == 0u16
                        ))
            }
            Err(_) => true,
        },
))]
pub fn parse_packet_meta(
    packet: &[u8],
    len: usize,
    self_delimited: bool,
) -> Result<ParsedPacketMeta, VerifiedPacketError> {
    let pkt_len: usize = packet.len();
    if len > pkt_len {
        return Err(VerifiedPacketError::BadArgument);
    }
    if len == 0 {
        return Err(VerifiedPacketError::InvalidPacket);
    }

    let mut frame_sizes: [u16; 48] = [0u16; 48];

    let toc: u8 = packet[0];
    let toc_fields: TocFields = decode_toc(toc);
    let spf48: u16 = toc_fields.samples_per_frame_48k;
    let code: u8 = toc_fields.code;

    let mut idx: usize = 1;
    let mut rem: usize = len - 1;
    let mut pad: usize = 0;
    let mut cbr: bool = false;
    let frame_count: usize;
    let mut last_size: usize = rem;

    if code == 0u8 {
        frame_count = 1;
        proof! {
            assert(spec_sum_frame_sizes(frame_sizes@, 0) == 0);
        }
    } else if code == 1u8 {
        frame_count = 2;
        cbr = true;
        if !self_delimited {
            if (rem % 2) != 0 {
                return Err(VerifiedPacketError::InvalidPacket);
            }
            let half: usize = rem / 2;
            if half > MAX_FRAME_BYTES {
                return Err(VerifiedPacketError::InvalidPacket);
            }
            last_size = half;
            frame_sizes[0] = half as u16;
            proof! {
                assert(spec_sum_frame_sizes(frame_sizes@, 0) == 0);
                assert(spec_sum_frame_sizes(frame_sizes@, 1) == half as int);
            }
        }
    } else if code == 2u8 {
        frame_count = 2;
        let (sb, sz) = match parse_frame_size_at(packet, idx, rem) {
            Ok(v) => v,
            Err(e) => return Err(e),
        };
        if sz > rem - sb {
            return Err(VerifiedPacketError::InvalidPacket);
        }
        idx = idx + sb;
        rem = rem - sb;
        frame_sizes[0] = sz as u16;
        last_size = rem - sz;
        proof! {
            assert(spec_sum_frame_sizes(frame_sizes@, 0) == 0);
            assert(spec_sum_frame_sizes(frame_sizes@, 1) == sz as int);
        }
    } else {
        let (c3_idx, c3_rem, c3_pad, c3_fc, c3_cbr, c3_last) =
            match parse_code3_body(packet, len, self_delimited, spf48, &mut frame_sizes) {
                Ok(v) => v,
                Err(e) => return Err(e),
            };
        if c3_fc == 0 || c3_fc > MAX_FRAMES_PER_PACKET {
            return Err(VerifiedPacketError::InvalidPacket);
        }
        idx = c3_idx;
        rem = c3_rem;
        pad = c3_pad;
        frame_count = c3_fc;
        cbr = c3_cbr;
        last_size = c3_last;
    }

    if self_delimited {
        let (sb, sz) = match parse_frame_size_at(packet, idx, rem) {
            Ok(v) => v,
            Err(e) => return Err(e),
        };
        if sz > rem - sb {
            return Err(VerifiedPacketError::InvalidPacket);
        }
        idx = idx + sb;
        rem = rem - sb;

        if cbr {
            proof! {
                assert((sz as int) * (frame_count as int) <= 1275 * 48) by (nonlinear_arith)
                    requires 0 <= (sz as int) <= 1275 && 1 <= (frame_count as int) <= 48;
            }
            let total: usize = sz * frame_count;
            if total > rem {
                return Err(VerifiedPacketError::InvalidPacket);
            }
            fill_uniform_frame_sizes(&mut frame_sizes, frame_count, sz as u16);
            proof! {
                assert((frame_count as int) * (sz as int) == (sz as int) * (frame_count as int))
                    by (nonlinear_arith);
                assert(spec_sum_frame_sizes(frame_sizes@, frame_count as int) <= rem as int);
            }
        } else {
            if sb + sz > last_size {
                return Err(VerifiedPacketError::InvalidPacket);
            }
            proof_decl! {
                let ghost prev_sizes = frame_sizes@;
            }
            frame_sizes[frame_count - 1] = sz as u16;
            proof! {
                lemma_sum_frame_sizes_eq_prefix(prev_sizes, frame_sizes@, (frame_count - 1) as int);
                assert(spec_sum_frame_sizes(frame_sizes@, frame_count as int)
                    == spec_sum_frame_sizes(frame_sizes@, (frame_count - 1) as int) + (sz as int));
            }
        }
    } else {
        if last_size > MAX_FRAME_BYTES {
            return Err(VerifiedPacketError::InvalidPacket);
        }
        proof_decl! {
            let ghost prev_sizes = frame_sizes@;
        }
        frame_sizes[frame_count - 1] = last_size as u16;
        proof! {
            lemma_sum_frame_sizes_eq_prefix(prev_sizes, frame_sizes@, (frame_count - 1) as int);
            assert(spec_sum_frame_sizes(frame_sizes@, frame_count as int)
                == spec_sum_frame_sizes(frame_sizes@, (frame_count - 1) as int) + (last_size as int));
        }
    }

    let payload_offset: usize = idx;
    let (frame_offsets, padding_offset) = match compute_frame_offsets(
        &frame_sizes,
        frame_count,
        payload_offset,
        rem,
        pad,
        len,
        self_delimited,
    ) {
        Ok(v) => v,
        Err(e) => return Err(e),
    };

    let packet_offset: usize = padding_offset + pad;
    proof! {
        assert(120 <= (frame_count as int) * (spf48 as int) && (frame_count as int) * (spf48 as int) <= 5760)
            by (nonlinear_arith)
            requires
                1 <= (frame_count as int) && (frame_count as int) <= 48,
                120 <= (spf48 as int) && (spf48 as int) <= 2880,
                (frame_count as int) <= 2 || (spf48 as int) * (frame_count as int) <= 5760;
        let q: int = (spf48 as int) / 120;
        assert((spf48 as int) == q * 120);
        let prod_q: int = (frame_count as int) * q;
        assert((frame_count as int) * (spf48 as int) == prod_q * 120) by (nonlinear_arith)
            requires (spf48 as int) == q * 120 && prod_q == (frame_count as int) * q;
        assert((prod_q * 120) % 120 == 0);
    }
    let total_samples_48k: u16 = (frame_count as u16) * spf48;

    Ok(ParsedPacketMeta {
        toc,
        frame_count,
        frame_offsets,
        frame_sizes,
        payload_offset,
        padding_offset,
        padding_len: pad,
        packet_offset,
        samples_per_frame_48k: spf48,
        total_samples_48k,
    })
}

/// Reports whether the leading SILK frame in a valid Opus packet carries LBRR redundancy.
/// CELT-only packets return `Ok(false)` without full frame parsing (matching `src/opus.c`).
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        (len == 0 || len > packet@.len()) <==> res == Err(VerifiedPacketError::BadArgument),
))]
pub fn packet_has_lbrr(packet: &[u8], len: usize) -> Result<bool, VerifiedPacketError> {
    let pkt_len: usize = packet.len();
    if len == 0 || len > pkt_len {
        return Err(VerifiedPacketError::BadArgument);
    }
    let toc_fields: TocFields = decode_toc(packet[0]);
    if toc_fields.mode_code == 2u8 {
        return Ok(false);
    }

    let spf48: u16 = toc_fields.samples_per_frame_48k;
    let silk_frames: u8 = if spf48 > 960u16 {
        (spf48 / 960u16) as u8
    } else {
        1u8
    };
    let channels: u8 = toc_fields.nb_channels;
    let meta: ParsedPacketMeta = match parse_packet_meta(packet, len, false) {
        Ok(m) => m,
        Err(e) => return Err(e),
    };
    if meta.frame_sizes[0] == 0u16 {
        return Ok(false);
    }
    let off0: usize = meta.frame_offsets[0];
    if off0 >= pkt_len {
        return Err(VerifiedPacketError::InvalidPacket);
    }
    let byte0: u8 = packet[off0];
    let mono_shift: u8 = 7u8 - silk_frames;
    let stereo_shift: u8 = 6u8 - 2u8 * silk_frames;
    let has_mono: bool = ((byte0 >> mono_shift) & 1u8) != 0u8;
    let has_stereo: bool = channels == 2u8 && (((byte0 >> stereo_shift) & 1u8) != 0u8);
    Ok(has_mono || has_stereo)
}
