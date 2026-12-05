//! Verus Q1 verified pure-Rust PCAP header and L2/L3/L4 network-frame offset parsers
//! (zero external dependencies).
//!
//! Verified Q1 theorems:
//! - Total panic/overflow-free parsing of classic LE/BE and nanosecond PCAP global & record
//!   headers over arbitrary `&[u8]`.
//! - Total panic/overflow-free L2 (`DLT_NULL`, `DLT_EN10MB` + stacked VLAN `0x8100`/`0x88A8`/
//!   `0x9100`, `DLT_LINUX_SLL` + VLAN), L3 (IPv4 variable IHL + fragmentation filter + `total_len`
//!   clamp; IPv6 40B + RFC 8200 extension header chain `0, 43, 44, 51, 60, 135`), and L4 (UDP)
//!   offset extraction with proven loop termination (`decreases`), strict offset monotonicity,
//!   and `Some(s) ==> s.payload_start <= s.payload_end && s.payload_end <= frame@.len()`.

use crate::rtp::{read_u16_be, read_u32_be};
use crate::RtpError;

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Classic libpcap global header size in bytes.
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const PCAP_GLOBAL_HEADER_LEN: usize = 24;
/// Classic libpcap per-packet record header size in bytes.
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const PCAP_RECORD_HEADER_LEN: usize = 16;

/// `DLT_NULL`: BSD loopback encapsulation (4-byte address family header).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const DLT_NULL: u32 = 0;
/// `DLT_EN10MB`: Ethernet II (14-byte header + optional stacked 802.1Q/802.1ad VLAN tags).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const DLT_EN10MB: u32 = 1;
/// `DLT_LINUX_SLL`: Linux cooked capture v1 (16-byte header + optional VLAN tags).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub const DLT_LINUX_SLL: u32 = 113;

#[cfg_attr(verus_keep_ghost, verus_verify)]
const ETHERTYPE_IPV4: u16 = 0x0800;
#[cfg_attr(verus_keep_ghost, verus_verify)]
const ETHERTYPE_IPV6: u16 = 0x86DD;
#[cfg_attr(verus_keep_ghost, verus_verify)]
const ETHERTYPE_VLAN_8021Q: u16 = 0x8100;
#[cfg_attr(verus_keep_ghost, verus_verify)]
const ETHERTYPE_VLAN_8021AD: u16 = 0x88A8;
#[cfg_attr(verus_keep_ghost, verus_verify)]
const ETHERTYPE_VLAN_QINQ_LEGACY: u16 = 0x9100;

#[cfg_attr(verus_keep_ghost, verus_verify)]
const IP_PROTO_UDP: u8 = 17;

/// Supported libpcap data-link layer types.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PcapLinkType {
    Null,
    Ethernet,
    LinuxSll,
}

/// Parsed 24-byte libpcap global header.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcapGlobalHeader {
    pub big_endian: bool,
    pub nanosecond: bool,
    pub version_major: u16,
    pub version_minor: u16,
    pub thiszone: i32,
    pub sigfigs: u32,
    pub snaplen: u32,
    pub raw_linktype: u32,
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
impl PcapGlobalHeader {
    /// Maps the raw PCAP network linktype to a supported [`PcapLinkType`].
    #[cfg_attr(verus_keep_ghost, verus_spec(ret =>
        ensures
            self.raw_linktype == 0u32 ==> (ret matches Ok(PcapLinkType::Null)),
            self.raw_linktype == 1u32 ==> (ret matches Ok(PcapLinkType::Ethernet)),
            self.raw_linktype == 113u32 ==> (ret matches Ok(PcapLinkType::LinuxSll)),
            (self.raw_linktype != 0u32 && self.raw_linktype != 1u32 && self.raw_linktype != 113u32)
                ==> (ret matches Err(RtpError::InvalidPcap)),
    ))]
    pub fn link_type(&self) -> Result<PcapLinkType, RtpError> {
        match self.raw_linktype {
            DLT_NULL => Ok(PcapLinkType::Null),
            DLT_EN10MB => Ok(PcapLinkType::Ethernet),
            DLT_LINUX_SLL => Ok(PcapLinkType::LinuxSll),
            _ => Err(RtpError::InvalidPcap),
        }
    }
}

/// Parsed 16-byte libpcap per-packet record header.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcapRecordHeader {
    pub ts_sec: u32,
    pub ts_subsec: u32,
    pub incl_len: u32,
    pub orig_len: u32,
}

/// Verified UDP datagram slice bounds within a captured L2 frame.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UdpFrameSlice {
    pub src_port: u16,
    pub dst_port: u16,
    pub payload_start: usize,
    pub payload_end: usize,
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        offset + 2 <= data@.len(),
))]
fn read_u16_le(data: &[u8], offset: usize) -> u16 {
    let b0 = data[offset] as u16;
    let b1 = data[offset + 1] as u16;
    b0 | (b1 << 8u16)
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        offset + 4 <= data@.len(),
))]
fn read_u32_le(data: &[u8], offset: usize) -> u32 {
    let b0 = data[offset] as u32;
    let b1 = data[offset + 1] as u32;
    let b2 = data[offset + 2] as u32;
    let b3 = data[offset + 3] as u32;
    b0 | (b1 << 8u32) | (b2 << 16u32) | (b3 << 24u32)
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        offset + 2 <= data@.len(),
))]
fn read_u16_endian(data: &[u8], offset: usize, big_endian: bool) -> u16 {
    if big_endian {
        read_u16_be(data, offset)
    } else {
        read_u16_le(data, offset)
    }
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        offset + 4 <= data@.len(),
))]
fn read_u32_endian(data: &[u8], offset: usize, big_endian: bool) -> u32 {
    if big_endian {
        read_u32_be(data, offset)
    } else {
        read_u32_le(data, offset)
    }
}

/// Parses a 24-byte libpcap global header (microsecond or nanosecond, little- or big-endian).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        bytes@.len() < 24 ==> (ret matches Err(RtpError::InvalidPcap)),
))]
pub fn parse_pcap_global_header(bytes: &[u8]) -> Result<PcapGlobalHeader, RtpError> {
    if bytes.len() < PCAP_GLOBAL_HEADER_LEN {
        return Err(RtpError::InvalidPcap);
    }
    let b0 = bytes[0];
    let b1 = bytes[1];
    let b2 = bytes[2];
    let b3 = bytes[3];

    let (big_endian, nanosecond) = if b0 == 0xD4u8 && b1 == 0xC3u8 && b2 == 0xB2u8 && b3 == 0xA1u8 {
        (false, false)
    } else if b0 == 0xA1u8 && b1 == 0xB2u8 && b2 == 0xC3u8 && b3 == 0xD4u8 {
        (true, false)
    } else if b0 == 0x4Du8 && b1 == 0x3Cu8 && b2 == 0xB2u8 && b3 == 0xA1u8 {
        (false, true)
    } else if b0 == 0xA1u8 && b1 == 0xB2u8 && b2 == 0x3Cu8 && b3 == 0x4Du8 {
        (true, true)
    } else {
        return Err(RtpError::InvalidPcap);
    };

    let version_major = read_u16_endian(bytes, 4, big_endian);
    let version_minor = read_u16_endian(bytes, 6, big_endian);
    let thiszone = read_u32_endian(bytes, 8, big_endian) as i32;
    let sigfigs = read_u32_endian(bytes, 12, big_endian);
    let snaplen = read_u32_endian(bytes, 16, big_endian);
    let raw_linktype = read_u32_endian(bytes, 20, big_endian);

    Ok(PcapGlobalHeader {
        big_endian,
        nanosecond,
        version_major,
        version_minor,
        thiszone,
        sigfigs,
        snaplen,
        raw_linktype,
    })
}

/// Parses a 16-byte libpcap per-packet record header in the specified byte order.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        bytes@.len() < 16 ==> (ret matches Err(RtpError::Truncated)),
        bytes@.len() >= 16 ==> (ret matches Ok(_)),
))]
pub fn parse_pcap_record_header(bytes: &[u8], big_endian: bool) -> Result<PcapRecordHeader, RtpError> {
    if bytes.len() < PCAP_RECORD_HEADER_LEN {
        return Err(RtpError::Truncated);
    }
    let ts_sec = read_u32_endian(bytes, 0, big_endian);
    let ts_subsec = read_u32_endian(bytes, 4, big_endian);
    let incl_len = read_u32_endian(bytes, 8, big_endian);
    let orig_len = read_u32_endian(bytes, 12, big_endian);
    Ok(PcapRecordHeader {
        ts_sec,
        ts_subsec,
        incl_len,
        orig_len,
    })
}

/// Parses a UDP header within `frame[l4_start..l4_end]` and returns verified payload bounds.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        l4_start <= l4_end,
        l4_end <= frame@.len(),
    ensures
        ret matches Some(s) ==> (
            l4_start + 8 <= s.payload_start
            && s.payload_start <= s.payload_end
            && s.payload_end <= l4_end
            && s.payload_end <= frame@.len()
        ),
))]
fn parse_udp_slice(frame: &[u8], l4_start: usize, l4_end: usize) -> Option<UdpFrameSlice> {
    if l4_start > l4_end || l4_end > frame.len() {
        return None;
    }
    let l4_rem = l4_end - l4_start;
    if l4_rem < 8 {
        return None;
    }
    let src_port = read_u16_be(frame, l4_start);
    let dst_port = read_u16_be(frame, l4_start + 2);
    let udp_len = read_u16_be(frame, l4_start + 4) as usize;
    if udp_len < 8 || udp_len > l4_rem {
        return None;
    }
    Some(UdpFrameSlice {
        src_port,
        dst_port,
        payload_start: l4_start + 8,
        payload_end: l4_start + udp_len,
    })
}

/// Parses an IPv4 packet starting at `ip_start`, rejecting truncated or fragmented packets and
/// clamping to IPv4 `total_len` (stripping Ethernet trailing padding/FCS).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        ip_start <= frame@.len(),
    ensures
        ret matches Some(s) ==> (
            ip_start <= s.payload_start
            && s.payload_start <= s.payload_end
            && s.payload_end <= frame@.len()
        ),
))]
fn parse_ipv4_udp(frame: &[u8], ip_start: usize) -> Option<UdpFrameSlice> {
    if ip_start > frame.len() {
        return None;
    }
    let rem = frame.len() - ip_start;
    if rem < 20 {
        return None;
    }
    let b0 = frame[ip_start];
    let version = (b0 >> 4u8) & 0x0Fu8;
    if version != 4u8 {
        return None;
    }
    let ihl = (b0 & 0x0Fu8) as usize;
    if ihl < 5 {
        return None;
    }
    let hdr_len = ihl * 4;
    if rem < hdr_len {
        return None;
    }
    let total_len = read_u16_be(frame, ip_start + 2) as usize;
    if total_len < hdr_len || total_len > rem {
        return None;
    }
    let flags_frag = read_u16_be(frame, ip_start + 6);
    if (flags_frag & 0x3FFFu16) != 0u16 {
        return None;
    }
    let proto = frame[ip_start + 9];
    if proto != IP_PROTO_UDP {
        return None;
    }
    parse_udp_slice(frame, ip_start + hdr_len, ip_start + total_len)
}

/// Parses an IPv6 packet starting at `ip_start`, clamping to `40 + payload_len` and walking
/// RFC 8200 / RFC 4302 extension headers (`0, 43, 44, 51, 60, 135`) until UDP (`17`).
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        ip_start <= frame@.len(),
    ensures
        ret matches Some(s) ==> (
            ip_start <= s.payload_start
            && s.payload_start <= s.payload_end
            && s.payload_end <= frame@.len()
        ),
))]
fn parse_ipv6_udp(frame: &[u8], ip_start: usize) -> Option<UdpFrameSlice> {
    if ip_start > frame.len() {
        return None;
    }
    let rem = frame.len() - ip_start;
    if rem < 40 {
        return None;
    }
    let version = (frame[ip_start] >> 4u8) & 0x0Fu8;
    if version != 6u8 {
        return None;
    }
    let payload_len = read_u16_be(frame, ip_start + 4) as usize;
    let body_rem = rem - 40;
    if payload_len > body_rem {
        return None;
    }
    let ip_end = ip_start + 40 + payload_len;
    let mut next_hdr = frame[ip_start + 6];
    let mut pos = ip_start + 40;

    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            ip_start + 40 <= pos,
            pos <= ip_end,
            ip_end <= frame@.len(),
        decreases ip_end - pos,
    ))]
    while pos <= ip_end && ip_end <= frame.len() {
        if next_hdr == 0u8 || next_hdr == 43u8 || next_hdr == 60u8 || next_hdr == 135u8 {
            if pos > ip_end - 8 || pos > frame.len() - 8 {
                return None;
            }
            let ext_next = frame[pos];
            let ext_len = ((frame[pos + 1] as usize) + 1) * 8;
            if ip_end - pos < ext_len {
                return None;
            }
            pos += ext_len;
            next_hdr = ext_next;
        } else if next_hdr == 44u8 {
            if pos > ip_end - 8 || pos > frame.len() - 8 {
                return None;
            }
            let frag_field = read_u16_be(frame, pos + 2);
            if (frag_field & 0xFFF9u16) != 0u16 {
                return None;
            }
            let ext_next = frame[pos];
            pos += 8;
            next_hdr = ext_next;
        } else if next_hdr == 51u8 {
            if pos > ip_end - 8 || pos > frame.len() - 8 {
                return None;
            }
            let ext_next = frame[pos];
            let ext_len = ((frame[pos + 1] as usize) + 2) * 4;
            if ip_end - pos < ext_len {
                return None;
            }
            pos += ext_len;
            next_hdr = ext_next;
        } else {
            break;
        }
    }

    if next_hdr != IP_PROTO_UDP {
        return None;
    }
    parse_udp_slice(frame, pos, ip_end)
}

/// Peels arbitrary stacked IEEE 802.1Q (`0x8100`), 802.1ad (`0x88A8`), or legacy Q-in-Q
/// (`0x9100`) VLAN tags starting at `start_offset`.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    requires
        start_offset <= frame@.len(),
    ensures
        ret matches Some((off, _)) ==> (start_offset <= off && off <= frame@.len()),
))]
fn peel_vlan_tags(
    frame: &[u8],
    start_offset: usize,
    initial_ethertype: u16,
) -> Option<(usize, u16)> {
    if start_offset > frame.len() {
        return None;
    }
    let mut offset = start_offset;
    let mut ethertype = initial_ethertype;

    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            start_offset <= offset,
            offset <= frame@.len(),
        decreases frame@.len() - offset,
    ))]
    while offset <= frame.len()
        && (ethertype == ETHERTYPE_VLAN_8021Q
            || ethertype == ETHERTYPE_VLAN_8021AD
            || ethertype == ETHERTYPE_VLAN_QINQ_LEGACY)
    {
        if frame.len() < 4 || offset > frame.len() - 4 {
            return None;
        }
        ethertype = read_u16_be(frame, offset + 2);
        offset += 4;
    }
    Some((offset, ethertype))
}

#[inline(always)]
#[cfg_attr(verus_keep_ghost, verus_spec)]
fn is_dlt_null_ipv6_af(af: u32) -> bool {
    af == 10u32 || af == 24u32 || af == 28u32 || af == 30u32
}

/// Extracts UDP source/destination ports and verified payload byte bounds from a raw L2 frame.
///
/// Total and panic-free over arbitrary `frame` slices; returns `None` for non-UDP, fragmented,
/// truncated, or unrecognized packets.
#[cfg_attr(verus_keep_ghost, verus_spec(ret =>
    ensures
        ret matches Some(s) ==> (
            s.payload_start <= s.payload_end
            && s.payload_end <= frame@.len()
        ),
))]
pub fn extract_udp_from_frame(
    frame: &[u8],
    link_type: PcapLinkType,
    pcap_big_endian: bool,
) -> Option<UdpFrameSlice> {
    match link_type {
        PcapLinkType::Null => {
            if frame.len() < 4 {
                return None;
            }
            let af_primary = read_u32_endian(frame, 0, pcap_big_endian);
            let af_alt = read_u32_endian(frame, 0, !pcap_big_endian);
            if af_primary == 2u32 || af_alt == 2u32 {
                parse_ipv4_udp(frame, 4)
            } else if is_dlt_null_ipv6_af(af_primary) || is_dlt_null_ipv6_af(af_alt) {
                parse_ipv6_udp(frame, 4)
            } else {
                None
            }
        }
        PcapLinkType::Ethernet => {
            if frame.len() < 14 {
                return None;
            }
            let initial_eth = read_u16_be(frame, 12);
            let (l3_offset, ethertype) = peel_vlan_tags(frame, 14, initial_eth)?;
            if ethertype == ETHERTYPE_IPV4 {
                parse_ipv4_udp(frame, l3_offset)
            } else if ethertype == ETHERTYPE_IPV6 {
                parse_ipv6_udp(frame, l3_offset)
            } else {
                None
            }
        }
        PcapLinkType::LinuxSll => {
            if frame.len() < 16 {
                return None;
            }
            let initial_proto = read_u16_be(frame, 14);
            let (l3_offset, proto) = peel_vlan_tags(frame, 16, initial_proto)?;
            if proto == ETHERTYPE_IPV4 {
                parse_ipv4_udp(frame, l3_offset)
            } else if proto == ETHERTYPE_IPV6 {
                parse_ipv6_udp(frame, l3_offset)
            } else {
                None
            }
        }
    }
}
