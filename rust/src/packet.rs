/// The remaining two bits of the `TOC` byte, labeled `c`, code the number
/// of frames per packet (codes 0 to 3) as follows
///
/// See [section-3.1](https://datatracker.ietf.org/doc/html/rfc6716#section-3.1)
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(u8)]
pub enum FrameCountCode {
    /// 1 frame in the packet
    Single = 0,
    /// 2 frames in the packet, each with equal compressed size
    DoubleEqual = 1,
    /// 2 frames in the packet, with different compressed sizes
    DoubleDifferent = 2,
    /// an arbitrary number of frames in the packet
    // invariant: max_count = 48
    // see https://datatracker.ietf.org/doc/html/rfc6716#section-3.2.5
    Arbitrary = 3,
}

/// See [section-3.1](https://datatracker.ietf.org/doc/html/rfc6716#section-3.1)
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Mode {
    SILK,
    CELT,
    HYBRID,
}

/// Derives the coding mode from the TOC byte.
#[inline]
pub fn opus_packet_get_mode(data: &[u8]) -> Result<Mode, PacketError> {
    let toc = *data.first().ok_or(PacketError::BadArgument)?;
    let fields = crate::verified::packet::decode_toc(toc);
    let mode = match fields.mode_code {
        2 => Mode::CELT,
        1 => Mode::HYBRID,
        _ => Mode::SILK,
    };
    Ok(mode)
}

/// Bandwidth
///
/// See [section-2](https://datatracker.ietf.org/doc/html/rfc6716#section-2)
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Bandwidth {
    Narrow,
    Medium,
    Wide,
    SuperWide,
    Full,
}

impl Bandwidth {
    #[inline]
    pub const fn from_opus_int(value: i32) -> Option<Self> {
        match value {
            1101 => Some(Self::Narrow),
            1102 => Some(Self::Medium),
            1103 => Some(Self::Wide),
            1104 => Some(Self::SuperWide),
            1105 => Some(Self::Full),
            _ => None,
        }
    }

    #[inline]
    pub const fn to_opus_int(&self) -> i32 {
        match self {
            Bandwidth::Narrow => 1101,
            Bandwidth::Medium => 1102,
            Bandwidth::Wide => 1103,
            Bandwidth::SuperWide => 1104,
            Bandwidth::Full => 1105,
        }
    }

    #[inline]
    pub const fn audio_band_width(&self) -> u16 {
        match self {
            Bandwidth::Narrow => 4000,
            Bandwidth::Medium => 6000,
            Bandwidth::Wide => 8000,
            Bandwidth::SuperWide => 12000,
            Bandwidth::Full => 20000,
        }
    }

    #[inline]
    pub const fn sample_rate(&self) -> u16 {
        match self {
            Bandwidth::Narrow => 8000,
            Bandwidth::Medium => 12000,
            Bandwidth::Wide => 16000,
            Bandwidth::SuperWide => 24000,
            Bandwidth::Full => 48000,
        }
    }

    /// let n be the number of samples in a subframe (40 for NB, 60 for
    /// MB, and 80 for WB)
    ///
    /// See [section-4.2.7.9](https://www.rfc-editor.org/rfc/rfc6716.html#section-4.2.7.9)
    #[inline]
    pub const fn samples_in_subframe(&self) -> u8 {
        match self {
            Bandwidth::Narrow => 40,
            Bandwidth::Medium => 60,
            Bandwidth::Wide => 80,
            _ => 0,
        }
    }
}

/// See [section-2.1.4](https://datatracker.ietf.org/doc/html/rfc6716#section-2.1.4)
#[derive(Clone, Copy, PartialEq)]
pub enum FrameDuration {
    /// 2.5 ms
    Ms2_5,
    /// 5 ms
    Ms5,
    /// 10 ms
    Ms10,
    /// 20 ms
    Ms20,
    /// 40 ms
    Ms40,
    /// 60 ms
    Ms60,
}

impl core::fmt::Debug for FrameDuration {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            FrameDuration::Ms2_5 => write!(f, "2.5 ms"),
            FrameDuration::Ms5 => write!(f, "5 ms"),
            FrameDuration::Ms10 => write!(f, "10 ms"),
            FrameDuration::Ms20 => write!(f, "20 ms"),
            FrameDuration::Ms40 => write!(f, "40 ms"),
            FrameDuration::Ms60 => write!(f, "60 ms"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Packet<'a> {
    frame_count_code: FrameCountCode,
    variable_bitrate: bool,
    stereo: bool,
    opus_padding: u16,
    mode: Mode,
    bandwidth: Bandwidth,
    frame_duration: FrameDuration,
    raw_data: &'a [u8],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketError {
    BadArgument,
    InvalidPacket,
}

impl PacketError {
    #[inline]
    pub const fn code(self) -> i32 {
        match self {
            PacketError::BadArgument => -1,
            PacketError::InvalidPacket => -4,
        }
    }
}

#[inline]
const fn from_verified_packet_err(err: crate::verified::packet::VerifiedPacketError) -> PacketError {
    match err {
        crate::verified::packet::VerifiedPacketError::BadArgument => PacketError::BadArgument,
        crate::verified::packet::VerifiedPacketError::InvalidPacket => PacketError::InvalidPacket,
    }
}

#[inline]
pub fn opus_packet_get_bandwidth(data: &[u8]) -> Result<Bandwidth, PacketError> {
    let toc = *data.first().ok_or(PacketError::BadArgument)?;
    let fields = crate::verified::packet::decode_toc(toc);
    let bandwidth = match fields.bandwidth_code {
        0 => Bandwidth::Narrow,
        1 => Bandwidth::Medium,
        2 => Bandwidth::Wide,
        3 => Bandwidth::SuperWide,
        _ => Bandwidth::Full,
    };
    Ok(bandwidth)
}

#[inline]
pub fn opus_packet_get_nb_channels(data: &[u8]) -> Result<usize, PacketError> {
    let toc = *data.first().ok_or(PacketError::BadArgument)?;
    Ok(usize::from(
        crate::verified::packet::decode_toc(toc).nb_channels,
    ))
}

#[inline]
pub fn opus_packet_get_samples_per_frame(data: &[u8], fs_hz: u32) -> Result<usize, PacketError> {
    let toc = *data.first().ok_or(PacketError::BadArgument)?;
    crate::verified::packet::toc_samples_per_frame(toc, fs_hz).ok_or(PacketError::BadArgument)
}

#[inline]
pub fn opus_packet_get_nb_frames(packet: &[u8], len: usize) -> Result<usize, PacketError> {
    crate::verified::packet::packet_nb_frames(packet, len).map_err(from_verified_packet_err)
}

#[inline]
pub fn opus_packet_get_nb_samples(
    packet: &[u8],
    len: usize,
    fs_hz: u32,
) -> Result<usize, PacketError> {
    crate::verified::packet::packet_nb_samples(packet, len, fs_hz).map_err(from_verified_packet_err)
}

/// Reports low-bitrate redundancy in the first SILK frame of a packet.
///
/// CELT-only packets never carry SILK redundancy. The frame payload is inspected
/// only after the packet framing has been validated, matching libopus.
pub fn opus_packet_has_lbrr(packet: &[u8], len: usize) -> Result<bool, PacketError> {
    crate::verified::packet::packet_has_lbrr(packet, len).map_err(from_verified_packet_err)
}

/// Maximum number of frames allowed in a single Opus packet.
pub const MAX_FRAMES_PER_PACKET: usize = crate::verified::packet::MAX_FRAMES_PER_PACKET;

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedPacket<'a> {
    pub toc: u8,
    pub frame_count: usize,
    pub frames: [&'a [u8]; MAX_FRAMES_PER_PACKET],
    pub frame_sizes: [u16; MAX_FRAMES_PER_PACKET],
    pub payload_offset: usize,
    pub packet_offset: usize,
    pub padding: &'a [u8],
}

/// Parses an Opus packet, optionally treating it as self-delimited.
///
/// Mirrors `opus_packet_parse_impl` from the reference C implementation. On
/// success, returns the number of frames plus their sizes and slices, along
/// with bookkeeping offsets used by the multistream decode path.
pub fn opus_packet_parse_impl<'a>(
    packet: &'a [u8],
    len: usize,
    self_delimited: bool,
) -> Result<ParsedPacket<'a>, PacketError> {
    let meta = crate::verified::packet::parse_packet_meta(packet, len, self_delimited)
        .map_err(from_verified_packet_err)?;

    let mut frames = [&packet[..0]; MAX_FRAMES_PER_PACKET];
    for i in 0..meta.frame_count {
        let start = meta.frame_offsets[i];
        let end = start + usize::from(meta.frame_sizes[i]);
        frames[i] = &packet[start..end];
    }

    Ok(ParsedPacket {
        toc: meta.toc,
        frame_count: meta.frame_count,
        frames,
        frame_sizes: meta.frame_sizes,
        payload_offset: meta.payload_offset,
        packet_offset: meta.packet_offset,
        padding: &packet[meta.padding_offset..meta.packet_offset],
    })
}

/// Convenience wrapper for non-self-delimited packets.
#[inline]
pub fn opus_packet_parse<'a>(
    packet: &'a [u8],
    len: usize,
) -> Result<ParsedPacket<'a>, PacketError> {
    opus_packet_parse_impl(packet, len, false)
}
