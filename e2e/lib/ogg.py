"""RFC 3533 Ogg container framing, CRC32 (0x04C11DB7), lacing, parser, and adversarial corruptors.

Pure Python 3.12 standard library only.
"""

from __future__ import annotations

import struct
from collections.abc import Sequence
from dataclasses import dataclass

OGG_FLAG_CONTINUATION: int = 0x01
OGG_FLAG_BOS: int = 0x02
OGG_FLAG_EOS: int = 0x04

OGG_MAX_BODY_SIZE: int = 255 * 255  # 65025
OGG_MAX_HEADER_SIZE: int = 27 + 255  # 282
OGG_MAX_PAGE_SIZE: int = OGG_MAX_HEADER_SIZE + OGG_MAX_BODY_SIZE  # 65307


def _make_ogg_crc32_table() -> tuple[int, ...]:
    table = [0] * 256
    for i in range(256):
        r = i << 24
        for _ in range(8):
            if r & 0x80000000:
                r = ((r << 1) ^ 0x04C11DB7) & 0xFFFFFFFF
            else:
                r = (r << 1) & 0xFFFFFFFF
        table[i] = r
    return tuple(table)


_OGG_CRC32_TABLE: tuple[int, ...] = _make_ogg_crc32_table()


def ogg_crc32(data: bytes | bytearray | memoryview) -> int:
    """Compute RFC 3533 non-reflected Ogg CRC32 (poly 0x04C11DB7, init 0, xorout 0).

    KAT: ogg_crc32(b"123456789") == 0x89A1897F.
    """
    crc = 0
    tbl = _OGG_CRC32_TABLE
    for b in data:
        crc = ((crc << 8) ^ tbl[((crc >> 24) ^ b) & 0xFF]) & 0xFFFFFFFF
    return crc


def encode_lacing(n: int) -> bytes:
    """Encode a packet length into RFC 3533 lacing segment values.

    Examples:
      0 -> b"\\x00"
      255 -> b"\\xff\\x00"
      510 -> b"\\xff\\xff\\x00"
    """
    if n < 0:
        raise ValueError(f"Packet length must be >= 0, got {n}")
    return (b"\xff" * (n // 255)) + bytes([n % 255])


def decode_lacing(segs: bytes) -> tuple[list[int], bool]:
    """Decode RFC 3533 segment table into (completed_packet_lengths, ends_unfinished)."""
    completed: list[int] = []
    acc = 0
    unfinished = False
    for s in segs:
        acc += s
        if s < 255:
            completed.append(acc)
            acc = 0
            unfinished = False
        else:
            unfinished = True
    return completed, unfinished


@dataclass(frozen=True)
class OggPage:
    version: int
    flags: int
    granule: int
    serial: int
    seq: int
    crc: int
    segments: bytes
    body: bytes
    raw_bytes: bytes

    @property
    def is_continuation(self) -> bool:
        return bool(self.flags & OGG_FLAG_CONTINUATION)

    @property
    def is_bos(self) -> bool:
        return bool(self.flags & OGG_FLAG_BOS)

    @property
    def is_eos(self) -> bool:
        return bool(self.flags & OGG_FLAG_EOS)

    @property
    def total_size(self) -> int:
        return len(self.raw_bytes)


def _patch_page_crc(page_buf: bytearray) -> bytes:
    page_buf[22:26] = b"\x00\x00\x00\x00"
    crc = ogg_crc32(page_buf)
    page_buf[22:26] = struct.pack("<I", crc)
    return bytes(page_buf)


def build_ogg_page(
    body: bytes,
    segments: bytes,
    serial: int,
    seq: int,
    granule: int = 0,
    flags: int = 0,
    version: int = 0,
) -> bytes:
    """Build a single RFC 3533 Ogg page with valid LE CRC32."""
    if len(segments) > 255:
        raise ValueError(f"Ogg page cannot exceed 255 segments, got {len(segments)}")
    if sum(segments) != len(body):
        raise ValueError(
            f"Ogg segment sum {sum(segments)} != body length {len(body)}"
        )
    if len(body) > OGG_MAX_BODY_SIZE:
        raise ValueError(f"Ogg page body {len(body)} > max {OGG_MAX_BODY_SIZE}")

    header = struct.pack(
        "<4sBBqIIIB",
        b"OggS",
        version & 0xFF,
        flags & 0xFF,
        granule,
        serial & 0xFFFFFFFF,
        seq & 0xFFFFFFFF,
        0,
        len(segments),
    )
    buf = bytearray(header)
    buf.extend(segments)
    buf.extend(body)
    return _patch_page_crc(buf)


class OggStreamBuilder:
    """Stateful RFC 3533 Ogg logical stream builder supporting multi-page spanning packets."""

    def __init__(self, serial: int = 0x12345678, initial_seq: int = 0) -> None:
        self.serial: int = serial & 0xFFFFFFFF
        self.seq: int = initial_seq & 0xFFFFFFFF
        self.pages: list[bytes] = []
        self._bos_emitted: bool = False
        self._eos_emitted: bool = False
        self._segs: bytearray = bytearray()
        self._body: bytearray = bytearray()
        self._granule: int = -1
        self._has_completed: bool = False
        self._page_is_cont: bool = False

    def _emit_current_page(self, *, eos: bool = False) -> bytes:
        flags = 0
        if self._page_is_cont:
            flags |= OGG_FLAG_CONTINUATION
        if not self._bos_emitted:
            flags |= OGG_FLAG_BOS
            self._bos_emitted = True
        if eos:
            flags |= OGG_FLAG_EOS
            self._eos_emitted = True

        gp = self._granule if self._has_completed else -1
        page = build_ogg_page(
            body=bytes(self._body),
            segments=bytes(self._segs),
            serial=self.serial,
            seq=self.seq,
            granule=gp,
            flags=flags,
        )
        self.seq = (self.seq + 1) & 0xFFFFFFFF
        self.pages.append(page)

        self._segs.clear()
        self._body.clear()
        self._granule = -1
        self._has_completed = False
        self._page_is_cont = False
        return page

    def add_packet(
        self,
        packet: bytes,
        granule: int,
        *,
        flush_after: bool = False,
        eos: bool = False,
    ) -> list[bytes]:
        """Add one logical packet (arbitrary length, including 0, 255, 510, or >65025 bytes).

        Returns the list of Ogg pages emitted during this call.
        """
        emitted: list[bytes] = []
        pkt_segs = encode_lacing(len(packet))
        seg_pos = 0
        body_pos = 0
        total_segs = len(pkt_segs)

        while seg_pos < total_segs:
            if len(self._segs) == 255:
                # Page is full before starting or continuing packet
                emitted.append(self._emit_current_page(eos=False))
                if seg_pos > 0:
                    self._page_is_cont = True

            avail = 255 - len(self._segs)
            take = min(avail, total_segs - seg_pos)
            seg_chunk = pkt_segs[seg_pos : seg_pos + take]
            chunk_bytes = sum(seg_chunk)
            self._segs.extend(seg_chunk)
            self._body.extend(packet[body_pos : body_pos + chunk_bytes])
            seg_pos += take
            body_pos += chunk_bytes

            if seg_pos < total_segs:
                # Packet continues onto next page
                emitted.append(self._emit_current_page(eos=False))
                self._page_is_cont = True
            else:
                # Packet completed on current page
                self._granule = granule
                self._has_completed = True
                if eos or flush_after or not self._bos_emitted:
                    emitted.append(self._emit_current_page(eos=eos))

        return emitted

    def flush(self, *, eos: bool = False) -> bytes | None:
        """Flush buffered segments into a page (or emit an empty EOS page if requested)."""
        if self._segs:
            return self._emit_current_page(eos=eos)
        if eos and not self._eos_emitted:
            self._has_completed = True
            self._granule = 0 if self._granule == -1 else self._granule
            return self._emit_current_page(eos=True)
        return None

    def to_bytes(self) -> bytes:
        """Return all emitted pages concatenated."""
        return b"".join(self.pages)


def interleave_multiplexed_streams(streams_pages: Sequence[Sequence[bytes]]) -> bytes:
    """Interleave multiple logical streams per RFC 3533: all BOS pages first, then round-robin."""
    queues = [list(pages) for pages in streams_pages if pages]
    out: list[bytes] = []
    # 1. Emit BOS page (page 0) of every stream before any non-BOS page
    for q in queues:
        out.append(q.pop(0))
    # 2. Round-robin remaining pages
    while any(queues):
        for q in queues:
            if q:
                out.append(q.pop(0))
    return b"".join(out)


def parse_ogg_pages(
    data: bytes,
    *,
    strict_crc: bool = True,
    strict_version: bool = True,
) -> tuple[list[OggPage], int]:
    """Parse RFC 3533 Ogg pages from `data`.

    Returns (pages, skipped_hole_bytes).
    Raises ValueError on CRC/version failure when strict_* is True.
    """
    pages: list[OggPage] = []
    skipped = 0
    pos = 0
    n = len(data)

    while pos < n:
        idx = data.find(b"OggS", pos)
        if idx == -1:
            skipped += n - pos
            break
        if idx > pos:
            skipped += idx - pos
            pos = idx

        if pos + 27 > n:
            if strict_crc:
                raise ValueError(
                    f"Truncated Ogg page header at offset {pos}: {n - pos} < 27 bytes"
                )
            skipped += n - pos
            break

        _, version, flags, granule, serial, seq, stored_crc, num_segs = struct.unpack(
            "<4sBBqIIIB", data[pos : pos + 27]
        )
        if version != 0:
            if strict_version:
                raise ValueError(f"Unsupported Ogg page version {version} at offset {pos}")
            skipped += 1
            pos += 1
            continue

        header_len = 27 + num_segs
        if pos + header_len > n:
            if strict_crc:
                raise ValueError(f"Truncated Ogg lacing table at offset {pos}")
            skipped += n - pos
            break

        segs = data[pos + 27 : pos + header_len]
        body_len = sum(segs)
        page_len = header_len + body_len
        if page_len > OGG_MAX_PAGE_SIZE:
            raise ValueError(
                f"Ogg page length {page_len} exceeds RFC 3533 max {OGG_MAX_PAGE_SIZE}"
            )
        if pos + page_len > n:
            if strict_crc:
                raise ValueError(
                    f"Truncated Ogg page body at offset {pos}: need {page_len}, have {n - pos}"
                )
            skipped += n - pos
            break

        raw = data[pos : pos + page_len]
        check_buf = bytearray(raw)
        check_buf[22:26] = b"\x00\x00\x00\x00"
        calc_crc = ogg_crc32(check_buf)
        if calc_crc != stored_crc:
            if strict_crc:
                raise ValueError(
                    f"Ogg page CRC mismatch at offset {pos}: stored=0x{stored_crc:08x}, calc=0x{calc_crc:08x}"
                )
            skipped += 1
            pos += 1
            continue

        body = raw[header_len:]
        pages.append(
            OggPage(
                version=version,
                flags=flags,
                granule=granule,
                serial=serial,
                seq=seq,
                crc=stored_crc,
                segments=segs,
                body=body,
                raw_bytes=raw,
            )
        )
        pos += page_len

    return pages, skipped


@dataclass
class OggLogicalStream:
    serial: int
    chain_index: int
    pages: list[OggPage]
    packets: list[bytes]
    packet_granules: list[int]


def demux_ogg_streams(
    data: bytes,
    *,
    strict_crc: bool = True,
) -> list[OggLogicalStream]:
    """Demux physical Ogg stream (single, chained, or multiplexed) into logical streams."""
    pages, _ = parse_ogg_pages(data, strict_crc=strict_crc)

    streams: list[OggLogicalStream] = []
    # Map serial -> active (stream, pending_packet_buf)
    active: dict[int, tuple[OggLogicalStream, bytearray]] = {}
    chain_index = 0
    any_non_bos_seen = False

    for page in pages:
        if page.is_bos:
            if any_non_bos_seen and not active:
                chain_index += 1
                any_non_bos_seen = False
            stream = OggLogicalStream(
                serial=page.serial,
                chain_index=chain_index,
                pages=[],
                packets=[],
                packet_granules=[],
            )
            streams.append(stream)
            active[page.serial] = (stream, bytearray())
        else:
            any_non_bos_seen = True

        if page.serial not in active:
            # Page belonging to unknown/post-EOS stream
            stream = OggLogicalStream(
                serial=page.serial,
                chain_index=chain_index,
                pages=[],
                packets=[],
                packet_granules=[],
            )
            streams.append(stream)
            active[page.serial] = (stream, bytearray())

        stream, pending = active[page.serial]
        stream.pages.append(page)

        if not page.is_continuation:
            pending.clear()

        body_pos = 0
        page_completed_start = len(stream.packets)
        for seg in page.segments:
            pending.extend(page.body[body_pos : body_pos + seg])
            body_pos += seg
            if seg < 255:
                stream.packets.append(bytes(pending))
                stream.packet_granules.append(-1)
                pending.clear()

        if len(stream.packets) > page_completed_start:
            stream.packet_granules[-1] = page.granule

        if page.is_eos:
            active.pop(page.serial, None)

    return streams


# --- 8 Adversarial Ogg Corruptors ---


def corrupt_page_crc(page_bytes: bytes, bit: int = 0) -> bytes:
    """Flip a single bit in the stored CRC32 field [22..26] of an Ogg page."""
    if len(page_bytes) < 27:
        raise ValueError("Ogg page too short to corrupt CRC")
    buf = bytearray(page_bytes)
    byte_idx = 22 + ((bit // 8) % 4)
    buf[byte_idx] ^= 1 << (bit % 8)
    return bytes(buf)


def strip_bos_flag(page_bytes: bytes) -> bytes:
    """Clear the BOS flag (0x02) from an Ogg page and recompute a valid CRC32."""
    if len(page_bytes) < 27:
        raise ValueError("Ogg page too short to strip BOS flag")
    buf = bytearray(page_bytes)
    buf[5] &= ~OGG_FLAG_BOS
    return _patch_page_crc(buf)


def append_page_after_eos(
    stream_bytes: bytes,
    serial: int,
    next_seq: int,
    payload: bytes = b"\xfc\xff\xfe",
    granule: int = 0,
) -> bytes:
    """Append a valid-CRC page with the same serial after an EOS page."""
    segs = encode_lacing(len(payload))
    extra_page = build_ogg_page(
        body=payload,
        segments=segs,
        serial=serial,
        seq=next_seq,
        granule=granule,
        flags=0,
    )
    return stream_bytes + extra_page


def make_nonzero_granule_continuation_page(
    serial: int,
    seq: int,
    granule: int = 960,
    flags: int = OGG_FLAG_CONTINUATION,
) -> bytes:
    """Build a continuation-only page (255x 0xFF, 0 completed packets) with illegal granule != -1."""
    segs = b"\xff" * 255
    body = b"\x00" * OGG_MAX_BODY_SIZE
    return build_ogg_page(
        body=body,
        segments=segs,
        serial=serial,
        seq=seq,
        granule=granule,
        flags=flags,
    )


def inject_garbage_hole(
    stream_bytes: bytes,
    offset: int,
    garbage: bytes = b"GARBAGE_SYNC_HOLE",
) -> bytes:
    """Insert non-Ogg garbage bytes into an Ogg stream at `offset`."""
    clamped = max(0, min(len(stream_bytes), offset))
    return stream_bytes[:clamped] + garbage + stream_bytes[clamped:]


def drop_page_create_seq_gap(pages: Sequence[bytes], drop_idx: int) -> bytes:
    """Remove page at `drop_idx` to create a sequence-number discontinuity."""
    if drop_idx < 0 or drop_idx >= len(pages):
        raise ValueError(f"drop_idx={drop_idx} out of range 0..{len(pages) - 1}")
    return b"".join(p for i, p in enumerate(pages) if i != drop_idx)


def create_muxing_violation(
    s1_pages: Sequence[bytes],
    s2_pages: Sequence[bytes],
) -> bytes:
    """Emit BOS of stream 2 AFTER a non-BOS data page of stream 1 (before stream 1 EOS)."""
    if len(s1_pages) < 3 or not s2_pages:
        raise ValueError(
            "create_muxing_violation requires >= 3 pages in s1_pages and >= 1 page in s2_pages"
        )
    # s1 BOS, s1 non-BOS page, then illegal s2 BOS, then remaining s1 + s2 pages
    return b"".join([s1_pages[0], s1_pages[1], s2_pages[0], *s1_pages[2:], *s2_pages[1:]])


def set_invalid_ogg_version(page_bytes: bytes, version: int = 1) -> bytes:
    """Set Ogg page structure version (byte 4) to a non-zero value and recompute valid CRC32."""
    if len(page_bytes) < 27:
        raise ValueError("Ogg page too short to modify version")
    buf = bytearray(page_bytes)
    buf[4] = version & 0xFF
    return _patch_page_crc(buf)
