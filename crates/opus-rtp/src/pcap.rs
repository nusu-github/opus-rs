//! Pure-Rust `.pcap` stream reader wrapping the Verus-verified header and L2/L3/L4 frame parsers.

use std::io::{self, Read};

use crate::frame::{
    extract_udp_from_frame, parse_pcap_global_header, parse_pcap_record_header, PcapGlobalHeader,
    PcapLinkType, PcapRecordHeader, PCAP_GLOBAL_HEADER_LEN, PCAP_RECORD_HEADER_LEN,
};
use crate::rtp::copy_range_to_vec;
use crate::RtpError;

/// Upper bound on a single PCAP record's `incl_len` (256 KiB, matching libpcap's
/// `MAXIMUM_SNAPLEN`) enforced prior to allocation to prevent OOM on crafted captures.
pub const MAX_PCAP_PACKET_LEN: usize = 262_144;

/// Streaming pure-Rust libpcap reader (`DLT_NULL`, `DLT_EN10MB`, `DLT_LINUX_SLL`).
#[derive(Debug)]
pub struct PcapReader<R> {
    reader: R,
    header: PcapGlobalHeader,
}

fn read_up_to<R: Read>(reader: &mut R, buf: &mut [u8]) -> Result<usize, io::Error> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

impl<R: Read> PcapReader<R> {
    /// Opens a libpcap stream, reading and validating the 24-byte global header.
    pub fn open(mut reader: R) -> Result<Self, RtpError> {
        let mut hdr = [0u8; PCAP_GLOBAL_HEADER_LEN];
        let n = read_up_to(&mut reader, &mut hdr)?;
        if n < PCAP_GLOBAL_HEADER_LEN {
            return Err(RtpError::InvalidPcap);
        }
        let header = parse_pcap_global_header(&hdr)?;
        Ok(Self { reader, header })
    }

    /// Returns the parsed 24-byte libpcap global header.
    pub fn global_header(&self) -> PcapGlobalHeader {
        self.header
    }

    /// Returns the data-link layer type, or `Err(RtpError::InvalidPcap)` if unsupported.
    pub fn link_type(&self) -> Result<PcapLinkType, RtpError> {
        self.header.link_type()
    }

    /// Reads the next raw PCAP record `(header, captured_bytes)` or `Ok(None)` at clean/trailing EOF.
    pub fn next_record(&mut self) -> Result<Option<(PcapRecordHeader, Vec<u8>)>, RtpError> {
        let mut hdr_buf = [0u8; PCAP_RECORD_HEADER_LEN];
        let n = read_up_to(&mut self.reader, &mut hdr_buf)?;
        if n == 0 {
            return Ok(None);
        }
        if n < PCAP_RECORD_HEADER_LEN {
            return Ok(None);
        }
        let rec = parse_pcap_record_header(&hdr_buf, self.header.big_endian)?;
        let incl_len = rec.incl_len as usize;
        if incl_len > MAX_PCAP_PACKET_LEN {
            return Err(RtpError::InvalidPcap);
        }
        let mut data = Vec::with_capacity(incl_len.min(4096));
        self.reader
            .by_ref()
            .take(incl_len as u64)
            .read_to_end(&mut data)?;
        if data.len() < incl_len {
            return Ok(None);
        }
        Ok(Some((rec, data)))
    }

    /// Reads the next valid UDP datagram `(src_port, dst_port, udp_payload)` from the PCAP stream,
    /// gracefully skipping non-UDP, fragmented, malformed, or truncated frames.
    pub fn next_udp_payload(&mut self) -> Result<Option<(u16, u16, Vec<u8>)>, RtpError> {
        let link_type = self.link_type()?;
        loop {
            let Some((_rec, frame)) = self.next_record()? else {
                return Ok(None);
            };
            if let Some(slice) = extract_udp_from_frame(&frame, link_type, self.header.big_endian) {
                let payload = copy_range_to_vec(&frame, slice.payload_start, slice.payload_end);
                return Ok(Some((slice.src_port, slice.dst_port, payload)));
            }
        }
    }
}
