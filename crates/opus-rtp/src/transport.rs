//! Real-time UDP RTP transport (`RtpSender` and `RtpReceiver`) and zero-dependency `SplitMix64`
//! PRNG for initial SSRC, sequence number, timestamp, and Ogg serial selection.

use std::io::{self, Read};
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ogg_core::{OggStreamState, OggSyncState};
use ogg_opus::{OggOpusError, OpusHead, OpusTags};

use crate::extract::opus_packet_samples_48k;
use crate::rtp::{
    parse_rtp, serialize_rtp, RtpHeader, RtpPacket, RTP_MAX_PAYLOAD_TYPE, RTP_VERSION,
};
use crate::RtpError;

static ENTROPY_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Lightweight zero-dependency SplitMix64 PRNG seeded from clock, process ID, and an atomic counter.
pub(crate) struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub(crate) fn from_entropy() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let lo = nanos as u64;
        let hi = (nanos >> 64) as u64;
        let pid = u64::from(std::process::id());
        let ctr = ENTROPY_COUNTER.fetch_add(1, Ordering::Relaxed);
        let seed = lo
            ^ hi.rotate_left(29)
            ^ pid.wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ ctr.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        Self { state: seed }
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub(crate) fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }

    pub(crate) fn next_u16(&mut self) -> u16 {
        (self.next_u64() >> 48) as u16
    }
}

/// Generates a random non-edge 32-bit Ogg serial number (never `0` or `u32::MAX`).
pub(crate) fn random_ogg_serial() -> u32 {
    let mut rng = SplitMix64::from_entropy();
    let v = rng.next_u32();
    if v == 0 || v == u32::MAX {
        0x5254_5031
    } else {
        v
    }
}

/// Real-time RFC 7587 / RFC 3550 UDP Opus RTP sender.
#[derive(Debug)]
pub struct RtpSender {
    socket: UdpSocket,
    dest: SocketAddr,
    payload_type: u8,
    sequence_number: u16,
    timestamp: u32,
    ssrc: u32,
    pacing_enabled: bool,
    next_slot: Option<Instant>,
}

impl RtpSender {
    /// Creates an RTP sender targeting `(destination, port)` with the given 7-bit `payload_type`.
    ///
    /// Supports both IPv4 and IPv6 destinations. Rejects `port == 0` and `payload_type > 127`.
    pub fn bind(destination: &str, port: u16, payload_type: u8) -> Result<Self, RtpError> {
        if port == 0 {
            return Err(RtpError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "RTP destination port must be non-zero",
            )));
        }
        if payload_type > RTP_MAX_PAYLOAD_TYPE {
            return Err(RtpError::InvalidPayloadType(payload_type));
        }

        let mut addrs = (destination, port).to_socket_addrs()?;
        let dest = addrs.next().ok_or_else(|| {
            RtpError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "could not resolve RTP destination address",
            ))
        })?;

        let bind_addr = match dest {
            SocketAddr::V4(_) => "0.0.0.0:0",
            SocketAddr::V6(_) => "[::]:0",
        };
        let socket = UdpSocket::bind(bind_addr)?;

        let mut rng = SplitMix64::from_entropy();
        let mut ssrc = rng.next_u32();
        if ssrc == 0 {
            ssrc = 0x4F50_5553;
        }
        let sequence_number = rng.next_u16();
        let timestamp = rng.next_u32();

        Ok(Self {
            socket,
            dest,
            payload_type,
            sequence_number,
            timestamp,
            ssrc,
            pacing_enabled: true,
            next_slot: None,
        })
    }

    /// Enables or disables real-time `Instant` pacing between consecutive packets.
    pub fn set_pacing(&mut self, enabled: bool) {
        self.pacing_enabled = enabled;
        if !enabled {
            self.next_slot = None;
        }
    }

    /// Returns whether real-time pacing is currently enabled.
    pub fn pacing(&self) -> bool {
        self.pacing_enabled
    }

    /// Returns the constant 32-bit SSRC used by this sender session.
    pub fn ssrc(&self) -> u32 {
        self.ssrc
    }

    /// Returns the sequence number that will be stamped on the next packet.
    pub fn sequence_number(&self) -> u16 {
        self.sequence_number
    }

    /// Returns the 48 kHz RTP timestamp that will be stamped on the next packet.
    pub fn timestamp(&self) -> u32 {
        self.timestamp
    }

    /// Returns the configured 7-bit RTP payload type.
    pub fn payload_type(&self) -> u8 {
        self.payload_type
    }

    /// Returns the resolved destination socket address.
    pub fn destination(&self) -> SocketAddr {
        self.dest
    }

    /// Returns the local bound UDP socket address.
    pub fn local_addr(&self) -> Result<SocketAddr, RtpError> {
        Ok(self.socket.local_addr()?)
    }

    /// Sends a single Opus packet over UDP with RFC 7587 RTP framing (`V=2, P=0, X=0, CC=0, M=0`).
    ///
    /// Paces packet `i >= 1` to the scheduled `Instant` slot (`samples_48k * 62_500 / 3` ns per
    /// previous packet) when pacing is enabled, and post-increments `sequence_number` (`mod 2^16`)
    /// and `timestamp` (`mod 2^32`) by `samples_48k`.
    pub fn send_opus_packet(
        &mut self,
        opus_packet: &[u8],
        samples_48k: u32,
    ) -> Result<(), RtpError> {
        if self.pacing_enabled {
            if let Some(target) = self.next_slot {
                let now = Instant::now();
                if target > now {
                    thread::sleep(target.duration_since(now));
                }
            }
        }

        let header = RtpHeader {
            version: RTP_VERSION,
            padding: false,
            extension: false,
            marker: false,
            payload_type: self.payload_type,
            sequence_number: self.sequence_number,
            timestamp: self.timestamp,
            ssrc: self.ssrc,
            csrcs: Vec::new(),
        };
        let wire = serialize_rtp(&header, opus_packet);
        self.socket.send_to(&wire, self.dest)?;

        self.sequence_number = self.sequence_number.wrapping_add(1);
        self.timestamp = self.timestamp.wrapping_add(samples_48k);

        if self.pacing_enabled {
            let delta_ns = ((u128::from(samples_48k)) * 62_500u128 / 3u128) as u64;
            let delta = Duration::from_nanos(delta_ns);
            let now = Instant::now();
            let base = match self.next_slot {
                Some(prev) if now.saturating_duration_since(prev) <= Duration::from_secs(1) => prev,
                _ => now,
            };
            self.next_slot = Some(base + delta);
        }

        Ok(())
    }

    /// Streams raw Opus audio packets from an Ogg Opus reader over UDP without re-encoding.
    ///
    /// Validates the Ogg Opus BOS (`OpusHead`) and comment (`OpusTags`) headers before transmitting
    /// any UDP datagram. May be called sequentially across multiple `.opus` files while preserving
    /// continuous `ssrc`, `sequence_number`, `timestamp`, and real-time pacing.
    pub fn send_ogg_opus_reader<R: Read>(&mut self, mut reader: R) -> Result<usize, RtpError> {
        let mut sync = OggSyncState::new();
        let mut buf = [0u8; 8192];
        let mut active: Option<(OggStreamState, u64)> = None;
        let mut found_valid_opus = false;
        let mut sent = 0usize;

        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(RtpError::Io(e)),
            };
            sync.write(&buf[..n]);
            while let Some(page) = sync.page_out()? {
                self.process_ogg_page(page, &mut active, &mut found_valid_opus, &mut sent)?;
            }
        }

        while let (Some(page), _) = sync.page_out_with_skipped_eof() {
            self.process_ogg_page(page, &mut active, &mut found_valid_opus, &mut sent)?;
        }

        if !found_valid_opus {
            return Err(RtpError::OggOpus(OggOpusError::NotFormat));
        }

        Ok(sent)
    }

    fn process_ogg_page(
        &mut self,
        page: ogg_core::OggPage,
        active: &mut Option<(OggStreamState, u64)>,
        found_valid_opus: &mut bool,
        sent: &mut usize,
    ) -> Result<(), RtpError> {
        let is_eos = page.is_eos();
        if page.is_bos() {
            if active.is_none() {
                let mut candidate = OggStreamState::new(page.bitstream_serial_number);
                candidate.page_in(&page)?;
                if let Some(pkt) = candidate.packet_out()? {
                    if OpusHead::parse(&pkt.data).is_ok() {
                        *active = Some((candidate, 1));
                    }
                }
            }
        } else if let Some((ref mut stream, _)) = active {
            if page.bitstream_serial_number == stream.serial_no() {
                stream.page_in(&page)?;
            }
        }

        if let Some((ref mut stream, ref mut pkt_idx)) = active {
            if page.bitstream_serial_number == stream.serial_no() {
                loop {
                    match stream.packet_out() {
                        Ok(Some(pkt)) => {
                            if *pkt_idx == 1 {
                                OpusTags::parse(&pkt.data)?;
                                *found_valid_opus = true;
                            } else if *pkt_idx >= 2 && !pkt.data.is_empty() {
                                let samples_48k = opus_packet_samples_48k(&pkt.data)?;
                                self.send_opus_packet(&pkt.data, samples_48k)?;
                                *sent += 1;
                            }
                            *pkt_idx += 1;
                        }
                        Ok(None) => break,
                        Err(ogg_core::OggError::Discontinuity) => continue,
                        Err(err) => return Err(RtpError::from(err)),
                    }
                }
                if is_eos {
                    *active = None;
                }
            }
        }

        Ok(())
    }
}

/// UDP RTP receiver filtering by optional 7-bit payload type and skipping malformed datagrams.
#[derive(Debug)]
pub struct RtpReceiver {
    socket: UdpSocket,
    payload_type: Option<u8>,
    buf: Vec<u8>,
}

impl RtpReceiver {
    /// Binds an IPv4 UDP socket on `0.0.0.0:port` (pass `port = 0` for an OS-assigned ephemeral port).
    pub fn bind(port: u16, payload_type: Option<u8>) -> Result<Self, RtpError> {
        Self::bind_addr(("0.0.0.0", port), payload_type)
    }

    /// Binds a UDP socket on an arbitrary IPv4 or IPv6 address.
    pub fn bind_addr<A: ToSocketAddrs>(addr: A, payload_type: Option<u8>) -> Result<Self, RtpError> {
        if let Some(pt) = payload_type {
            if pt > RTP_MAX_PAYLOAD_TYPE {
                return Err(RtpError::InvalidPayloadType(pt));
            }
        }
        let socket = UdpSocket::bind(addr)?;
        Ok(Self {
            socket,
            payload_type,
            buf: vec![0u8; 65_535],
        })
    }

    /// Returns the local bound UDP socket address.
    pub fn local_addr(&self) -> Result<SocketAddr, RtpError> {
        Ok(self.socket.local_addr()?)
    }

    /// Sets the read timeout on the underlying UDP socket.
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> Result<(), RtpError> {
        self.socket.set_read_timeout(timeout)?;
        Ok(())
    }

    /// Returns the optional 7-bit payload type filter.
    pub fn payload_type(&self) -> Option<u8> {
        self.payload_type
    }

    /// Receives and parses the next matching RFC 3550 / RFC 7587 RTP packet.
    ///
    /// Malformed non-RTP datagrams and packets whose payload type does not match `self.payload_type`
    /// are silently skipped until a matching packet arrives or an I/O error / timeout occurs.
    pub fn recv_rtp(&mut self) -> Result<RtpPacket, RtpError> {
        loop {
            let (n, _src) = self.socket.recv_from(&mut self.buf)?;
            if let Ok(pkt) = parse_rtp(&self.buf[..n]) {
                if self.payload_type.is_none() || self.payload_type == Some(pkt.header.payload_type)
                {
                    return Ok(pkt);
                }
            }
        }
    }
}
