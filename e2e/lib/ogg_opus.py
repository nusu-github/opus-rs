"""RFC 7845 + RFC 8486 Ogg Opus headers/tags/streams and RFC 6716 synthetic packet helpers.

Pure Python 3.12 standard library only.
"""

from __future__ import annotations

import base64
import math
import struct
from collections.abc import Sequence
from dataclasses import dataclass

from .ogg import OggPage, OggStreamBuilder, demux_ogg_streams

OPUS_HEAD_MAGIC: bytes = b"OpusHead"
OPUS_TAGS_MAGIC: bytes = b"OpusTags"


def is_valid_ambix_channel_count(channels: int) -> bool:
    """Return True iff C = (1 + n)^2 + 2*j for some 0 <= n <= 14, j in {0, 1} (1..=227)."""
    if channels < 1 or channels > 227:
        return False
    for j in (0, 1):
        rem = channels - 2 * j
        if rem >= 1:
            root = math.isqrt(rem)
            if root * root == rem and 1 <= root <= 15:
                return True
    return False


def make_identity_demix_matrix(
    channels: int,
    n_plus_m: int | None = None,
) -> list[int]:
    """Create a column-major Q15 identity demixing matrix (32767 on diagonal, 0 off-diagonal).

    Total length = channels * (n_plus_m), ordered column-major: index = col * channels + row.
    """
    cols = channels if n_plus_m is None else n_plus_m
    if channels < 1 or cols < 1:
        raise ValueError(f"Invalid matrix dimensions: {channels}x{cols}")
    mat = [0] * (channels * cols)
    for col in range(cols):
        if col < channels:
            mat[col * channels + col] = 32767
    return mat


@dataclass(frozen=True)
class OpusHead:
    version: int
    channels: int
    pre_skip: int
    input_sample_rate: int
    output_gain: int
    mapping_family: int
    stream_count: int
    coupled_count: int
    channel_mapping: tuple[int, ...] = ()
    demix_matrix: tuple[int, ...] = ()
    trailing_bytes: bytes = b""


def build_opus_head(
    channels: int = 2,
    *,
    version: int = 1,
    pre_skip: int = 312,
    input_sample_rate: int = 48000,
    output_gain: int = 0,
    mapping_family: int = 0,
    stream_count: int | None = None,
    coupled_count: int | None = None,
    channel_mapping: Sequence[int] | None = None,
    demix_matrix: Sequence[int] | None = None,
    trailing_bytes: bytes = b"",
) -> bytes:
    """Serialize an RFC 7845 / RFC 8486 OpusHead packet (supports valid and adversarial inputs)."""
    base = struct.pack(
        "<8sBBHIhB",
        OPUS_HEAD_MAGIC,
        version & 0xFF,
        channels & 0xFF,
        pre_skip & 0xFFFF,
        input_sample_rate & 0xFFFFFFFF,
        output_gain,
        mapping_family & 0xFF,
    )
    if mapping_family == 0:
        return base + trailing_bytes

    n_streams = channels if stream_count is None else stream_count
    m_coupled = 0 if coupled_count is None else coupled_count
    header_ext = struct.pack("<BB", n_streams & 0xFF, m_coupled & 0xFF)

    if mapping_family == 3:
        if demix_matrix is None:
            mat = make_identity_demix_matrix(channels, n_streams + m_coupled)
        else:
            mat = list(demix_matrix)
        mat_bytes = struct.pack(f"<{len(mat)}h", *mat) if mat else b""
        return base + header_ext + mat_bytes + trailing_bytes

    if channel_mapping is None:
        cmap = bytes(range(channels))
    else:
        cmap = bytes(b & 0xFF for b in channel_mapping)
    return base + header_ext + cmap + trailing_bytes


def parse_opus_head(data: bytes) -> OpusHead:
    """Strictly parse and validate an RFC 7845 / RFC 8486 OpusHead packet."""
    if len(data) < 8 or data[0:8] != OPUS_HEAD_MAGIC:
        raise ValueError("OP_ENOTFORMAT: missing 'OpusHead' magic")
    if len(data) < 19:
        raise ValueError(f"OP_EBADHEADER: OpusHead too short ({len(data)} < 19 bytes)")

    _, version, channels, pre_skip, input_rate, output_gain, family = struct.unpack(
        "<8sBBHIhB", data[0:19]
    )
    if (version & 0xF0) != 0:
        raise ValueError(f"OP_EVERSION: unsupported OpusHead major version {version >> 4} (v={version})")
    if channels == 0:
        raise ValueError("OP_EBADHEADER: OpusHead channels == 0")

    pos = 19
    if family == 0:
        if channels > 2:
            raise ValueError(
                f"OP_EBADHEADER: mapping family 0 requires 1..2 channels, got {channels}"
            )
        stream_count = 1
        coupled_count = channels - 1
        channel_mapping: tuple[int, ...] = tuple(range(channels))
        demix_matrix: tuple[int, ...] = ()
    elif family in (1, 2, 255):
        if family == 1 and channels > 8:
            raise ValueError(
                f"OP_EBADHEADER: mapping family 1 requires 1..8 channels, got {channels}"
            )
        if family == 2 and not is_valid_ambix_channel_count(channels):
            raise ValueError(
                f"OP_EBADHEADER: mapping family 2 invalid Ambisonics channel count {channels}"
            )
        expected_min = 21 + channels
        if len(data) < expected_min:
            raise ValueError(
                f"OP_EBADHEADER: truncated OpusHead family {family}: {len(data)} < {expected_min}"
            )
        stream_count = data[19]
        coupled_count = data[20]
        if stream_count == 0 or coupled_count > stream_count or (stream_count + coupled_count) > 255:
            raise ValueError(
                f"OP_EBADHEADER: invalid stream/coupled counts N={stream_count}, M={coupled_count}"
            )
        cmap = tuple(data[21 : 21 + channels])
        limit = stream_count + coupled_count
        for ch_idx, mapped in enumerate(cmap):
            if mapped != 255 and mapped >= limit:
                raise ValueError(
                    f"OP_EBADHEADER: channel_mapping[{ch_idx}]={mapped} >= N+M ({limit})"
                )
        channel_mapping = cmap
        demix_matrix = ()
        pos = expected_min
    elif family == 3:
        if not is_valid_ambix_channel_count(channels):
            raise ValueError(
                f"OP_EBADHEADER: mapping family 3 invalid Ambisonics channel count {channels}"
            )
        if len(data) < 21:
            raise ValueError("OP_EBADHEADER: truncated OpusHead family 3 counts")
        stream_count = data[19]
        coupled_count = data[20]
        if stream_count == 0 or coupled_count > stream_count or (stream_count + coupled_count) > 255:
            raise ValueError(
                f"OP_EBADHEADER: invalid family 3 counts N={stream_count}, M={coupled_count}"
            )
        entries = channels * (stream_count + coupled_count)
        mat_bytes_len = 2 * entries
        expected_min = 21 + mat_bytes_len
        if len(data) < expected_min:
            raise ValueError(
                f"OP_EBADHEADER: truncated OpusHead family 3 demix matrix: {len(data)} < {expected_min}"
            )
        demix_matrix = struct.unpack(f"<{entries}h", data[21:expected_min])
        channel_mapping = ()
        pos = expected_min
    else:
        raise ValueError(f"OP_EBADHEADER: unsupported OpusHead mapping family {family}")

    trailing = data[pos:]
    if version <= 1 and trailing:
        raise ValueError(
            f"OP_EBADHEADER: OpusHead version {version} forbids {len(trailing)} trailing bytes"
        )

    return OpusHead(
        version=version,
        channels=channels,
        pre_skip=pre_skip,
        input_sample_rate=input_rate,
        output_gain=output_gain,
        mapping_family=family,
        stream_count=stream_count,
        coupled_count=coupled_count,
        channel_mapping=channel_mapping,
        demix_matrix=demix_matrix,
        trailing_bytes=trailing,
    )


@dataclass(frozen=True)
class PictureTag:
    pic_type: int
    mime: str
    desc: str
    width: int
    height: int
    depth: int
    colors: int
    img_data: bytes


def build_metadata_block_picture(
    pic_type: int,
    mime: str,
    desc: str,
    width: int,
    height: int,
    depth: int,
    colors: int,
    img_data: bytes,
) -> str:
    """Build a Base64-encoded RFC 7845 / FLAC METADATA_BLOCK_PICTURE value string."""
    mime_b = mime.encode("ascii")
    desc_b = desc.encode("utf-8")
    raw = (
        struct.pack(">II", pic_type & 0xFFFFFFFF, len(mime_b))
        + mime_b
        + struct.pack(">I", len(desc_b))
        + desc_b
        + struct.pack(">IIIII", width, height, depth, colors, len(img_data))
        + img_data
    )
    return base64.b64encode(raw).decode("ascii")


def make_picture_comment(
    pic_type: int,
    mime: str,
    desc: str,
    width: int,
    height: int,
    depth: int,
    colors: int,
    img_data: bytes,
) -> str:
    """Return full 'METADATA_BLOCK_PICTURE=<base64>' comment entry."""
    return "METADATA_BLOCK_PICTURE=" + build_metadata_block_picture(
        pic_type, mime, desc, width, height, depth, colors, img_data
    )


def parse_metadata_block_picture(b64_val: str) -> PictureTag:
    """Strictly decode and validate a Base64 METADATA_BLOCK_PICTURE value."""
    try:
        raw = base64.b64decode(b64_val.encode("ascii"), validate=True)
    except Exception as exc:
        raise ValueError(f"Invalid Base64 in METADATA_BLOCK_PICTURE: {exc}") from exc

    if len(raw) < 32:
        raise ValueError(f"Truncated METADATA_BLOCK_PICTURE ({len(raw)} < 32 bytes)")
    pos = 0
    pic_type, mime_len = struct.unpack(">II", raw[pos : pos + 8])
    pos += 8
    if pic_type > 20:
        raise ValueError(f"Invalid METADATA_BLOCK_PICTURE type {pic_type} > 20")
    if pos + mime_len + 4 > len(raw):
        raise ValueError("Truncated METADATA_BLOCK_PICTURE MIME string")
    try:
        mime = raw[pos : pos + mime_len].decode("ascii")
    except UnicodeDecodeError as exc:
        raise ValueError("Non-ASCII MIME in METADATA_BLOCK_PICTURE") from exc
    pos += mime_len
    desc_len = struct.unpack(">I", raw[pos : pos + 4])[0]
    pos += 4
    if pos + desc_len + 20 > len(raw):
        raise ValueError("Truncated METADATA_BLOCK_PICTURE description/dimensions")
    try:
        desc = raw[pos : pos + desc_len].decode("utf-8")
    except UnicodeDecodeError as exc:
        raise ValueError("Invalid UTF-8 description in METADATA_BLOCK_PICTURE") from exc
    pos += desc_len
    width, height, depth, colors, data_len = struct.unpack(">IIIII", raw[pos : pos + 20])
    pos += 20
    if pos + data_len != len(raw):
        raise ValueError(
            f"METADATA_BLOCK_PICTURE image data length mismatch: declared={data_len}, remaining={len(raw) - pos}"
        )
    return PictureTag(
        pic_type=pic_type,
        mime=mime,
        desc=desc,
        width=width,
        height=height,
        depth=depth,
        colors=colors,
        img_data=raw[pos:],
    )


def r128_gain_tag(kind: str, q78_value: int | str) -> str:
    """Build an R128_TRACK_GAIN or R128_ALBUM_GAIN comment string."""
    norm = kind.strip().upper()
    if norm in ("TRACK", "R128_TRACK_GAIN"):
        key = "R128_TRACK_GAIN"
    elif norm in ("ALBUM", "R128_ALBUM_GAIN"):
        key = "R128_ALBUM_GAIN"
    else:
        raise ValueError(f"Unknown R128 gain kind: {kind!r}")
    return f"{key}={q78_value}"


def _parse_r128_value(val: str) -> int | None:
    """Parse strict RFC 7845 / opusfile R128 signed decimal integer (-32768..=32767, no leading '+')."""
    if not val:
        return None
    if val[0] == "-":
        digits = val[1:]
        neg = True
    else:
        digits = val
        neg = False
    if not digits or not digits.isascii() or not digits.isdigit():
        return None
    num = -int(digits) if neg else int(digits)
    if num < -32768 or num > 32767:
        return None
    return num


@dataclass(frozen=True)
class OpusTags:
    vendor: str
    comments: tuple[str, ...]
    raw_comments: tuple[bytes, ...]
    trailing_bytes: bytes
    binary_suffix: bytes | None
    padding_len: int

    def get_comments(self, name: str) -> list[str]:
        prefix = name.upper() + "="
        out: list[str] = []
        for entry in self.comments:
            eq = entry.find("=")
            if eq != -1 and entry[: eq + 1].upper() == prefix:
                out.append(entry[eq + 1 :])
        return out

    def r128_track_gain(self) -> int | None:
        for val in self.get_comments("R128_TRACK_GAIN"):
            parsed = _parse_r128_value(val)
            if parsed is not None:
                return parsed
        return None

    def r128_album_gain(self) -> int | None:
        for val in self.get_comments("R128_ALBUM_GAIN"):
            parsed = _parse_r128_value(val)
            if parsed is not None:
                return parsed
        return None

    def pictures(self) -> list[PictureTag]:
        return [
            parse_metadata_block_picture(val)
            for val in self.get_comments("METADATA_BLOCK_PICTURE")
        ]


def build_opus_tags(
    vendor: str = "opus-rs-e2e",
    comments: Sequence[str] = (),
    *,
    raw_comment_entries: Sequence[bytes] | None = None,
    padding_bytes: int = 0,
    binary_suffix: bytes = b"",
) -> bytes:
    """Build an RFC 7845 OpusTags packet with optional UTF-8/raw comments, zero padding, or binary suffix."""
    vendor_b = vendor.encode("utf-8")
    entries = [c.encode("utf-8") for c in comments]
    if raw_comment_entries:
        entries.extend(bytes(e) for e in raw_comment_entries)

    parts = [
        OPUS_TAGS_MAGIC,
        struct.pack("<I", len(vendor_b)),
        vendor_b,
        struct.pack("<I", len(entries)),
    ]
    for e in entries:
        parts.append(struct.pack("<I", len(e)))
        parts.append(e)
    if padding_bytes > 0:
        parts.append(b"\x00" * padding_bytes)
    if binary_suffix:
        parts.append(binary_suffix)
    return b"".join(parts)


def parse_opus_tags(data: bytes, *, strict_utf8: bool = True) -> OpusTags:
    """Strictly parse an RFC 7845 OpusTags packet."""
    if len(data) < 8 or data[0:8] != OPUS_TAGS_MAGIC:
        raise ValueError("OP_ENOTFORMAT: missing 'OpusTags' magic")
    if len(data) < 16:
        raise ValueError(f"OP_EBADHEADER: OpusTags too short ({len(data)} < 16 bytes)")

    pos = 8
    n = len(data)
    vendor_len = struct.unpack("<I", data[pos : pos + 4])[0]
    pos += 4
    if vendor_len > n - pos or pos + vendor_len + 4 > n:
        raise ValueError(f"OP_EBADHEADER: OpusTags vendor_len={vendor_len} overflows packet")
    vendor_raw = data[pos : pos + vendor_len]
    vendor = (
        vendor_raw.decode("utf-8")
        if strict_utf8
        else vendor_raw.decode("utf-8", errors="replace")
    )
    pos += vendor_len

    comment_count = struct.unpack("<I", data[pos : pos + 4])[0]
    pos += 4
    if comment_count > (n - pos) // 4:
        raise ValueError(
            f"OP_EBADHEADER: OpusTags user_comment_count={comment_count} exceeds packet size"
        )

    comments: list[str] = []
    raw_comments: list[bytes] = []
    for i in range(comment_count):
        if pos + 4 > n:
            raise ValueError(f"OP_EBADHEADER: truncated OpusTags comment {i} length")
        clen = struct.unpack("<I", data[pos : pos + 4])[0]
        pos += 4
        if clen > n - pos:
            raise ValueError(
                f"OP_EBADHEADER: OpusTags comment {i} len={clen} exceeds remaining {n - pos}"
            )
        raw_c = data[pos : pos + clen]
        pos += clen
        raw_comments.append(raw_c)
        if strict_utf8:
            comments.append(raw_c.decode("utf-8"))
        else:
            comments.append(raw_c.decode("utf-8", errors="replace"))

    trailing = data[pos:]
    if trailing and (trailing[0] & 1) == 1:
        binary_suffix: bytes | None = trailing
        padding_len = 0
    else:
        binary_suffix = None
        padding_len = len(trailing)

    return OpusTags(
        vendor=vendor,
        comments=tuple(comments),
        raw_comments=tuple(raw_comments),
        trailing_bytes=trailing,
        binary_suffix=binary_suffix,
        padding_len=padding_len,
    )


# --- RFC 6716 Synthetic Opus Packet & .bit File Helpers ---

# RFC 6716 Section 3.1 Table 2: config -> frame duration in samples @ 48 kHz
_CONFIG_FRAME_SAMPLES_48K: tuple[int, ...] = (
    480, 960, 1920, 2880,   # 0..3: SILK NB (10, 20, 40, 60 ms)
    480, 960, 1920, 2880,   # 4..7: SILK MB
    480, 960, 1920, 2880,   # 8..11: SILK WB
    480, 960,               # 12..13: Hybrid SWB (10, 20 ms)
    480, 960,               # 14..15: Hybrid FB (10, 20 ms)
    120, 240, 480, 960,     # 16..19: CELT NB (2.5, 5, 10, 20 ms)
    120, 240, 480, 960,     # 20..23: CELT WB
    120, 240, 480, 960,     # 24..27: CELT SWB
    120, 240, 480, 960,     # 28..31: CELT FB
)


def opus_toc_frame_samples_48k(config: int) -> int:
    """Return frame duration in samples @ 48 kHz for RFC 6716 TOC config (0..31)."""
    if config < 0 or config > 31:
        raise ValueError(f"Opus TOC config must be in 0..31, got {config}")
    return _CONFIG_FRAME_SAMPLES_48K[config]


def make_opus_packet(
    config: int = 31,
    stereo: bool = True,
    payload: bytes = b"\xff\xfe",
    code: int = 0,
) -> bytes:
    """Build a minimal valid RFC 6716 Opus packet (default: CELT FB 20 ms stereo, 3 bytes)."""
    if config < 0 or config > 31:
        raise ValueError(f"Opus TOC config must be in 0..31, got {config}")
    if code < 0 or code > 3:
        raise ValueError(f"Opus TOC frame code must be in 0..3, got {code}")
    toc = (config << 3) | ((1 if stereo else 0) << 2) | code
    return bytes([toc]) + payload


def make_multistream_opus_packet(
    num_streams: int,
    coupled_streams: int,
    config: int = 31,
    payload: bytes = b"\xff\xfe",
) -> bytes:
    """Build a valid RFC 7845 / RFC 6716 multistream Opus packet (self-delimited prefix streams)."""
    if num_streams < 1 or num_streams > 255:
        raise ValueError(f"num_streams must be in 1..255, got {num_streams}")
    if coupled_streams < 0 or coupled_streams > num_streams:
        raise ValueError(
            f"coupled_streams={coupled_streams} out of range 0..{num_streams}"
        )
    if len(payload) >= 252:
        raise ValueError("make_multistream_opus_packet expects short payload < 252 bytes")

    parts: list[bytes] = []
    for s in range(num_streams):
        is_stereo = s < coupled_streams
        toc = (config << 3) | ((1 if is_stereo else 0) << 2) | 0
        if s < num_streams - 1:
            # RFC 6716 §3.2.5 self-delimited single-frame packet
            parts.append(bytes([toc, len(payload)]) + payload)
        else:
            # Final stream is NOT self-delimited
            parts.append(bytes([toc]) + payload)
    return b"".join(parts)


def make_exact_len_opus_packet(
    target_len: int,
    stereo: bool = True,
    config: int = 31,
) -> bytes:
    """Build a valid RFC 6716 code-3 CBR padded Opus packet of exact length `target_len` (>= 5)."""
    if target_len < 5:
        raise ValueError(
            f"make_exact_len_opus_packet requires target_len >= 5, got {target_len}"
        )
    if config < 0 or config > 31:
        raise ValueError(f"Opus TOC config must be in 0..31, got {config}")
    toc = (config << 3) | ((1 if stereo else 0) << 2) | 3
    count_byte = 0x41  # v=0 (CBR), p=1 (padded), M=1 frame
    pad_total = target_len - 4  # 1(TOC) + 1(count) + 2(frame payload) = 4
    num_255 = (pad_total - 1) // 255
    rem = (pad_total - 1) % 255
    pad_hdr = (b"\xff" * num_255) + bytes([rem])
    zeros = b"\x00" * (254 * num_255 + rem)
    pkt = bytes([toc, count_byte]) + pad_hdr + b"\xff\xfe" + zeros
    assert len(pkt) == target_len
    return pkt


def make_cve_2013_0899_packet(
    num_255_bytes: int = 300,
    config: int = 31,
    stereo: bool = True,
) -> bytes:
    """Build a CVE-2013-0899 adversarial Opus code-3 padding overflow packet."""
    if num_255_bytes < 1:
        raise ValueError("num_255_bytes must be >= 1")
    toc = (config << 3) | ((1 if stereo else 0) << 2) | 3
    # v=0, p=1, M=1 followed by `num_255_bytes` of 0xFF declaring far more padding than packet length
    return bytes([toc, 0x41]) + (b"\xff" * num_255_bytes) + b"\x00\x00"


def make_bit_file(packets_with_ranges: Sequence[tuple[bytes, int]]) -> bytes:
    """Serialize RFC 8251 / opus_demo .bit packets: repeated [4B BE len][4B BE final_range][payload]."""
    parts: list[bytes] = []
    for pkt, final_range in packets_with_ranges:
        parts.append(struct.pack(">II", len(pkt), final_range & 0xFFFFFFFF))
        parts.append(pkt)
    return b"".join(parts)


def parse_bit_file(data: bytes) -> list[tuple[bytes, int]]:
    """Parse RFC 8251 / opus_demo .bit stream into [(payload_bytes, final_range_u32), ...]."""
    out: list[tuple[bytes, int]] = []
    pos = 0
    n = len(data)
    while pos < n:
        if pos + 8 > n:
            raise ValueError(f"Truncated .bit packet header at offset {pos}")
        plen, final_range = struct.unpack(">II", data[pos : pos + 8])
        pos += 8
        if pos + plen > n:
            raise ValueError(
                f"Truncated .bit packet payload at offset {pos}: need {plen}, have {n - pos}"
            )
        out.append((data[pos : pos + plen], final_range))
        pos += plen
    return out


# --- Full Ogg Opus Stream Builder & Parser ---


def build_ogg_opus_stream(
    head_bytes: bytes,
    tags_bytes: bytes,
    audio_packets: Sequence[tuple[bytes, int]],
    *,
    serial: int = 0x4F505553,
    initial_granule_offset: int = 0,
    end_trim_samples: int = 0,
    packets_per_page: int = 10,
    override_eos_granule: int | None = None,
    single_audio_page_eos: bool = False,
) -> bytes:
    """Build a complete RFC 7845 Ogg Opus logical stream.

    Supports standard gapless streams, live initial granule offsets, single-page EOS
    end-trimming, negative duration adversarial streams, high muxing delay (>=240000),
    and multi-page OpusTags (>65025 bytes).
    """
    if packets_per_page < 1:
        raise ValueError(f"packets_per_page must be >= 1, got {packets_per_page}")

    builder = OggStreamBuilder(serial=serial)
    # Page 0 (BOS): OpusHead alone
    builder.add_packet(head_bytes, granule=0, flush_after=True, eos=False)

    # Page 1+: OpusTags (flushed onto its own page(s) before audio)
    has_audio = len(audio_packets) > 0
    builder.add_packet(tags_bytes, granule=0, flush_after=True, eos=(not has_audio))

    if not has_audio:
        return builder.to_bytes()

    cumulative = initial_granule_offset
    total_pkts = len(audio_packets)

    if single_audio_page_eos:
        for idx, (pkt, dur) in enumerate(audio_packets):
            cumulative += dur
            is_last = idx == total_pkts - 1
            gp = (
                (
                    override_eos_granule
                    if override_eos_granule is not None
                    else (cumulative - end_trim_samples)
                )
                if is_last
                else cumulative
            )
            builder.add_packet(pkt, granule=gp, flush_after=is_last, eos=is_last)
        return builder.to_bytes()

    in_page = 0
    for idx, (pkt, dur) in enumerate(audio_packets):
        cumulative += dur
        in_page += 1
        is_last = idx == total_pkts - 1
        flush_now = is_last or (in_page >= packets_per_page)
        gp = (
            (
                override_eos_granule
                if override_eos_granule is not None
                else (cumulative - end_trim_samples)
            )
            if is_last
            else cumulative
        )
        builder.add_packet(pkt, granule=gp, flush_after=flush_now, eos=is_last)
        if flush_now:
            in_page = 0

    return builder.to_bytes()


@dataclass(frozen=True)
class OggOpusStream:
    serial: int
    chain_index: int
    head: OpusHead
    tags: OpusTags
    audio_packets: tuple[bytes, ...]
    audio_granules: tuple[int, ...]
    pages: tuple[OggPage, ...]


def parse_ogg_opus_stream(
    data: bytes,
    *,
    strict_crc: bool = True,
    strict_utf8: bool = True,
) -> list[OggOpusStream]:
    """Demux and parse all Ogg Opus logical streams in `data`."""
    logical_streams = demux_ogg_streams(data, strict_crc=strict_crc)
    out: list[OggOpusStream] = []
    for ls in logical_streams:
        if len(ls.packets) < 2:
            raise ValueError(
                f"Ogg Opus stream serial=0x{ls.serial:08x} has fewer than 2 header packets"
            )
        head = parse_opus_head(ls.packets[0])
        tags = parse_opus_tags(ls.packets[1], strict_utf8=strict_utf8)
        out.append(
            OggOpusStream(
                serial=ls.serial,
                chain_index=ls.chain_index,
                head=head,
                tags=tags,
                audio_packets=tuple(ls.packets[2:]),
                audio_granules=tuple(ls.packet_granules[2:]),
                pages=tuple(ls.pages),
            )
        )
    return out
