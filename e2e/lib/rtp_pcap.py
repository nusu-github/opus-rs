"""RFC 3550 / RFC 7587 RTP, IPv4/IPv6/UDP framing, classic .pcap builder/parser, and UDP loopback capture.

Pure Python 3.12 standard library only.
"""

from __future__ import annotations

import socket
import struct
import threading
import time
from collections.abc import Sequence
from dataclasses import dataclass

DLT_NULL: int = 0
DLT_EN10MB: int = 1
DLT_LINUX_SLL: int = 113

PCAP_MAGIC: int = 0xA1B2C3D4

ETHERTYPE_IPV4: int = 0x0800
ETHERTYPE_ARP: int = 0x0806
ETHERTYPE_VLAN_8021Q: int = 0x8100
ETHERTYPE_IPV6: int = 0x86DD
ETHERTYPE_VLAN_8021AD: int = 0x88A8

IPPROTO_TCP: int = 6
IPPROTO_UDP: int = 17
IPPROTO_IPV6_HOPOPTS: int = 0
IPPROTO_IPV6_DSTOPS: int = 60

AF_INET_LOOPBACK: int = 2
AF_INET6_LINUX_LOOPBACK: int = 10


def inet_checksum(data: bytes | bytearray | memoryview) -> int:
    """Compute RFC 1071 16-bit ones'-complement Internet checksum.

    KAT: inet_checksum(bytes.fromhex("0001f203f4f5f6f7")) == 0x220D.
    """
    n = len(data)
    acc = 0
    i = 0
    while i + 1 < n:
        acc += (data[i] << 8) | data[i + 1]
        i += 2
    if i < n:
        acc += data[i] << 8
    while acc >> 16:
        acc = (acc & 0xFFFF) + (acc >> 16)
    return (~acc) & 0xFFFF


@dataclass(frozen=True)
class RtpPacket:
    version: int
    padding: bool
    extension: bool
    marker: bool
    payload_type: int
    seq: int
    timestamp: int
    ssrc: int
    csrcs: tuple[int, ...]
    ext_profile: int | None
    ext_words: tuple[int, ...]
    payload: bytes
    pad_len: int


def build_rtp_packet(
    payload: bytes,
    *,
    seq: int = 0,
    timestamp: int = 0,
    ssrc: int = 0x12345678,
    payload_type: int = 120,
    marker: bool = False,
    version: int = 2,
    csrcs: Sequence[int] = (),
    ext_profile: int | None = None,
    ext_words: Sequence[int] = (),
    pad_len: int = 0,
) -> bytes:
    """Serialize an RFC 3550 / RFC 7587 RTP packet (supports CC, X=1 ext, P=1 padding)."""
    if len(csrcs) > 15:
        raise ValueError(f"RTP CSRC count cannot exceed 15, got {len(csrcs)}")
    if pad_len < 0 or pad_len > 255:
        raise ValueError(f"RTP pad_len must be in 0..255, got {pad_len}")

    has_p = 1 if pad_len > 0 else 0
    has_x = 1 if ext_profile is not None else 0
    cc = len(csrcs)
    b0 = ((version & 0x03) << 6) | (has_p << 5) | (has_x << 4) | (cc & 0x0F)
    b1 = ((1 if marker else 0) << 7) | (payload_type & 0x7F)

    parts = [
        struct.pack(
            ">BBHII",
            b0,
            b1,
            seq & 0xFFFF,
            timestamp & 0xFFFFFFFF,
            ssrc & 0xFFFFFFFF,
        )
    ]
    if csrcs:
        parts.append(struct.pack(f">{cc}I", *(c & 0xFFFFFFFF for c in csrcs)))
    if ext_profile is not None:
        parts.append(struct.pack(">HH", ext_profile & 0xFFFF, len(ext_words) & 0xFFFF))
        if ext_words:
            parts.append(
                struct.pack(f">{len(ext_words)}I", *(w & 0xFFFFFFFF for w in ext_words))
            )
    parts.append(payload)
    if pad_len > 0:
        parts.append((b"\x00" * (pad_len - 1)) + bytes([pad_len]))
    return b"".join(parts)


def parse_rtp_packet(data: bytes, *, strict_version: bool = True) -> RtpPacket:
    """Strictly parse an RFC 3550 / RFC 7587 RTP packet, stripping CSRC/ext/padding."""
    n = len(data)
    if n < 12:
        raise ValueError(f"Truncated RTP header: {n} < 12 bytes")

    b0, b1, seq, timestamp, ssrc = struct.unpack(">BBHII", data[0:12])
    version = (b0 >> 6) & 0x03
    padding = bool((b0 >> 5) & 0x01)
    extension = bool((b0 >> 4) & 0x01)
    cc = b0 & 0x0F
    marker = bool((b1 >> 7) & 0x01)
    payload_type = b1 & 0x7F

    if strict_version and version != 2:
        raise ValueError(f"Invalid RTP version {version} (expected 2)")

    pos = 12
    csrc_end = pos + 4 * cc
    if csrc_end > n:
        raise ValueError(f"Truncated RTP CSRC list: need {csrc_end}, have {n}")
    csrcs = struct.unpack(f">{cc}I", data[pos:csrc_end]) if cc else ()
    pos = csrc_end

    ext_profile: int | None = None
    ext_words: tuple[int, ...] = ()
    if extension:
        if pos + 4 > n:
            raise ValueError("Truncated RTP extension header")
        ext_profile, ext_len_words = struct.unpack(">HH", data[pos : pos + 4])
        pos += 4
        ext_end = pos + 4 * ext_len_words
        if ext_end > n:
            raise ValueError(
                f"Truncated RTP extension payload: need {ext_end}, have {n}"
            )
        ext_words = (
            struct.unpack(f">{ext_len_words}I", data[pos:ext_end])
            if ext_len_words
            else ()
        )
        pos = ext_end

    end = n
    pad_len = 0
    if padding:
        if end <= pos:
            raise ValueError("RTP P=1 set but no payload/padding bytes remain")
        pad_len = data[end - 1]
        if pad_len == 0 or pad_len > (end - pos):
            raise ValueError(
                f"Invalid RTP padding length {pad_len} for remaining {end - pos} bytes"
            )
        end -= pad_len

    return RtpPacket(
        version=version,
        padding=padding,
        extension=extension,
        marker=marker,
        payload_type=payload_type,
        seq=seq,
        timestamp=timestamp,
        ssrc=ssrc,
        csrcs=csrcs,
        ext_profile=ext_profile,
        ext_words=ext_words,
        payload=data[pos:end],
        pad_len=pad_len,
    )


def wrap_udp(
    payload: bytes,
    src_port: int = 40000,
    dst_port: int = 5004,
    src_ip: str = "127.0.0.1",
    dst_ip: str = "127.0.0.1",
    *,
    ipv6: bool = False,
    zero_checksum: bool = False,
) -> bytes:
    """Wrap payload in a UDP datagram with exact RFC 768 (IPv4) or RFC 8200 (IPv6) checksum."""
    udp_len = 8 + len(payload)
    if udp_len > 65535:
        raise ValueError(f"UDP datagram too large: {udp_len} > 65535")

    hdr_zero = struct.pack(">HHHH", src_port & 0xFFFF, dst_port & 0xFFFF, udp_len, 0)
    if zero_checksum:
        return hdr_zero + payload

    if ipv6:
        src_b = socket.inet_pton(socket.AF_INET6, src_ip)
        dst_b = socket.inet_pton(socket.AF_INET6, dst_ip)
        pseudo = src_b + dst_b + struct.pack(">I3xB", udp_len, IPPROTO_UDP)
    else:
        src_b = socket.inet_pton(socket.AF_INET, src_ip)
        dst_b = socket.inet_pton(socket.AF_INET, dst_ip)
        pseudo = src_b + dst_b + struct.pack(">BBH", 0, IPPROTO_UDP, udp_len)

    csum = inet_checksum(pseudo + hdr_zero + payload)
    if csum == 0:
        csum = 0xFFFF
    return struct.pack(">HHHH", src_port & 0xFFFF, dst_port & 0xFFFF, udp_len, csum) + payload


def wrap_ipv4(
    l4_payload: bytes,
    src_ip: str = "127.0.0.1",
    dst_ip: str = "127.0.0.1",
    *,
    proto: int = IPPROTO_UDP,
    ihl_options: bytes = b"",
    ttl: int = 64,
    ident: int = 0,
) -> bytes:
    """Wrap L4 payload in an RFC 791 IPv4 packet with exact header checksum."""
    if len(ihl_options) % 4 != 0 or len(ihl_options) > 40:
        raise ValueError(
            f"IPv4 options length must be a multiple of 4 and <= 40, got {len(ihl_options)}"
        )
    ihl = 5 + (len(ihl_options) // 4)
    total_len = ihl * 4 + len(l4_payload)
    if total_len > 65535:
        raise ValueError(f"IPv4 total_len {total_len} > 65535")

    src_b = socket.inet_pton(socket.AF_INET, src_ip)
    dst_b = socket.inet_pton(socket.AF_INET, dst_ip)
    hdr = bytearray(
        struct.pack(
            ">BBHHHBBH4s4s",
            (4 << 4) | ihl,
            0,
            total_len,
            ident & 0xFFFF,
            0,
            ttl & 0xFF,
            proto & 0xFF,
            0,
            src_b,
            dst_b,
        )
        + ihl_options
    )
    csum = inet_checksum(hdr)
    hdr[10:12] = struct.pack(">H", csum)
    return bytes(hdr) + l4_payload


def make_ipv6_destopts_padn() -> tuple[int, bytes]:
    """Return an 8-byte RFC 8200 Destination Options extension header (PadN) tuple for wrap_ipv6."""
    return (IPPROTO_IPV6_DSTOPS, b"\x01\x04\x00\x00\x00\x00")


def wrap_ipv6(
    l4_payload: bytes,
    src_ip: str = "::1",
    dst_ip: str = "::1",
    *,
    next_hdr: int = IPPROTO_UDP,
    ext_headers: Sequence[tuple[int, bytes]] = (),
    hop_limit: int = 64,
) -> bytes:
    """Wrap L4 payload in an RFC 8200 IPv6 packet with optional extension headers.

    Each item in `ext_headers` is `(ext_proto, ext_body)` where `2 + len(ext_body)` is a
    multiple of 8 bytes (e.g. `make_ipv6_destopts_padn()`).
    """
    ext_blobs: list[bytes] = []
    if ext_headers:
        first_nh = ext_headers[0][0] & 0xFF
        for idx, (_, body) in enumerate(ext_headers):
            total_ext_len = 2 + len(body)
            if total_ext_len < 8 or (total_ext_len % 8) != 0:
                raise ValueError(
                    f"IPv6 ext header length {total_ext_len} must be a multiple of 8 >= 8"
                )
            nxt = (
                ext_headers[idx + 1][0] & 0xFF
                if idx + 1 < len(ext_headers)
                else (next_hdr & 0xFF)
            )
            hdr_ext_len = (total_ext_len // 8) - 1
            ext_blobs.append(bytes([nxt, hdr_ext_len]) + body)
    else:
        first_nh = next_hdr & 0xFF

    full_payload = b"".join(ext_blobs) + l4_payload
    if len(full_payload) > 65535:
        raise ValueError(f"IPv6 payload length {len(full_payload)} > 65535")

    src_b = socket.inet_pton(socket.AF_INET6, src_ip)
    dst_b = socket.inet_pton(socket.AF_INET6, dst_ip)
    hdr = struct.pack(
        ">IHBB16s16s",
        0x60000000,
        len(full_payload),
        first_nh,
        hop_limit & 0xFF,
        src_b,
        dst_b,
    )
    return hdr + full_payload


def wrap_eth(
    l3_payload: bytes,
    ethertype: int = ETHERTYPE_IPV4,
    *,
    vlan_tags: Sequence[tuple[int, int]] = (),
    dst_mac: bytes = b"\x02\x00\x00\x00\x00\x02",
    src_mac: bytes = b"\x02\x00\x00\x00\x00\x01",
) -> bytes:
    """Wrap L3 packet in Ethernet II header with optional 802.1Q / Q-in-Q VLAN tags."""
    if len(dst_mac) != 6 or len(src_mac) != 6:
        raise ValueError("MAC addresses must be 6 bytes each")
    parts = [dst_mac, src_mac]
    for tpid, tci in vlan_tags:
        parts.append(struct.pack(">HH", tpid & 0xFFFF, tci & 0xFFFF))
    parts.append(struct.pack(">H", ethertype & 0xFFFF))
    parts.append(l3_payload)
    return b"".join(parts)


def wrap_loopback(l3_payload: bytes, family: int = AF_INET_LOOPBACK) -> bytes:
    """Wrap L3 packet in libpcap DLT_NULL 4-byte host-order (LE) address family header."""
    return struct.pack("<I", family & 0xFFFFFFFF) + l3_payload


def wrap_linux_sll(
    l3_payload: bytes,
    proto: int = ETHERTYPE_IPV4,
    *,
    src_mac: bytes = b"\x02\x00\x00\x00\x00\x01",
) -> bytes:
    """Wrap L3 packet in 16-byte Linux cooked capture (DLT_LINUX_SLL = 113) header."""
    if len(src_mac) != 6:
        raise ValueError("src_mac must be 6 bytes")
    return struct.pack(">HHH6s2sH", 0, 1, 6, src_mac, b"\x00\x00", proto & 0xFFFF) + l3_payload


@dataclass(frozen=True)
class PcapRecord:
    ts_sec: int
    ts_usec: int
    incl_len: int
    orig_len: int
    data: bytes


@dataclass(frozen=True)
class PcapFile:
    endian: str
    version_major: int
    version_minor: int
    snaplen: int
    linktype: int
    records: list[PcapRecord]


def build_pcap(
    frames: Sequence[
        bytes
        | tuple[bytes, int, int]
        | tuple[bytes, int, int, int]
    ],
    *,
    linktype: int = DLT_EN10MB,
    big_endian: bool = False,
    snaplen: int = 65535,
    base_ts_sec: int = 1700000000,
    step_usec: int = 20000,
) -> bytes:
    """Build a classic libpcap file (magic 0xA1B2C3D4, LE or BE, optional incl_len < orig_len)."""
    endian = ">" if big_endian else "<"
    parts = [
        struct.pack(
            f"{endian}IHHiIII",
            PCAP_MAGIC,
            2,
            4,
            0,
            0,
            snaplen & 0xFFFFFFFF,
            linktype & 0xFFFFFFFF,
        )
    ]

    for idx, item in enumerate(frames):
        if isinstance(item, (bytes, bytearray)):
            raw = bytes(item)
            total_us = idx * step_usec
            ts_sec = base_ts_sec + (total_us // 1_000_000)
            ts_usec = total_us % 1_000_000
            orig_len = len(raw)
        elif len(item) == 3:
            raw, ts_sec, ts_usec = item
            orig_len = len(raw)
        elif len(item) == 4:
            raw, ts_sec, ts_usec, orig_len = item
        else:
            raise ValueError(f"Unsupported pcap frame entry: {item!r}")

        incl_len = len(raw)
        parts.append(
            struct.pack(
                f"{endian}IIII",
                ts_sec & 0xFFFFFFFF,
                ts_usec & 0xFFFFFFFF,
                incl_len & 0xFFFFFFFF,
                orig_len & 0xFFFFFFFF,
            )
        )
        parts.append(raw)

    return b"".join(parts)


def parse_pcap(data: bytes) -> PcapFile:
    """Strictly parse a classic LE or BE libpcap byte buffer."""
    if len(data) < 24:
        raise ValueError(f"Truncated pcap global header: {len(data)} < 24 bytes")

    magic_le = struct.unpack("<I", data[0:4])[0]
    magic_be = struct.unpack(">I", data[0:4])[0]
    if magic_le == PCAP_MAGIC:
        endian = "<"
    elif magic_be == PCAP_MAGIC:
        endian = ">"
    else:
        raise ValueError(f"Invalid pcap magic bytes: {data[0:4].hex()}")

    _, v_maj, v_min, _tz, _sigfigs, snaplen, linktype = struct.unpack(
        f"{endian}IHHiIII", data[0:24]
    )

    records: list[PcapRecord] = []
    pos = 24
    n = len(data)
    while pos < n:
        if pos + 16 > n:
            raise ValueError(f"Truncated pcap record header at offset {pos}")
        ts_sec, ts_usec, incl_len, orig_len = struct.unpack(
            f"{endian}IIII", data[pos : pos + 16]
        )
        pos += 16
        if pos + incl_len > n:
            raise ValueError(
                f"Truncated pcap record payload at offset {pos}: need {incl_len}, have {n - pos}"
            )
        records.append(
            PcapRecord(
                ts_sec=ts_sec,
                ts_usec=ts_usec,
                incl_len=incl_len,
                orig_len=orig_len,
                data=data[pos : pos + incl_len],
            )
        )
        pos += incl_len

    return PcapFile(
        endian=endian,
        version_major=v_maj,
        version_minor=v_min,
        snaplen=snaplen,
        linktype=linktype,
        records=records,
    )


class UdpCaptureServer:
    """Pure-Python loopback 127.0.0.1:0 ephemeral-port background UDP datagram collector."""

    def __init__(self, host: str = "127.0.0.1", port: int = 0, bufsize: int = 65536) -> None:
        self.host = host
        self._requested_port = port
        self.bufsize = bufsize
        self._sock: socket.socket | None = None
        self._stop = threading.Event()
        self._lock = threading.Lock()
        self._cv = threading.Condition(self._lock)
        self._thread: threading.Thread | None = None
        self._packets: list[bytes] = []
        self.port: int = 0

    def start(self) -> int:
        if self._sock is not None:
            return self.port
        sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        sock.bind((self.host, self._requested_port))
        sock.settimeout(0.05)
        self.port = sock.getsockname()[1]
        self._sock = sock
        self._stop.clear()
        self._thread = threading.Thread(target=self._run, name="UdpCaptureServer", daemon=True)
        self._thread.start()
        return self.port

    def _run(self) -> None:
        assert self._sock is not None
        while not self._stop.is_set():
            try:
                datagram, _ = self._sock.recvfrom(self.bufsize)
            except socket.timeout:
                continue
            except OSError:
                break
            with self._cv:
                self._packets.append(datagram)
                self._cv.notify_all()

    def wait_for_packets(self, min_count: int, timeout: float = 5.0) -> list[bytes]:
        deadline = time.monotonic() + timeout
        with self._cv:
            while len(self._packets) < min_count:
                remaining = deadline - time.monotonic()
                if remaining <= 0.0:
                    break
                self._cv.wait(timeout=remaining)
            return list(self._packets)

    @property
    def packets(self) -> list[bytes]:
        with self._lock:
            return list(self._packets)

    def parsed_rtp(self, *, strict_version: bool = True) -> list[RtpPacket]:
        return [parse_rtp_packet(p, strict_version=strict_version) for p in self.packets]

    def stop(self) -> list[bytes]:
        self._stop.set()
        if self._thread is not None:
            self._thread.join(timeout=2.0)
            self._thread = None
        if self._sock is not None:
            try:
                self._sock.close()
            finally:
                self._sock = None
        return self.packets

    def __enter__(self) -> UdpCaptureServer:
        self.start()
        return self

    def __exit__(self, exc_type: object, exc: object, tb: object) -> None:
        self.stop()
