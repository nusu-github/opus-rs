"""Pure-Python RFC 9639 FLAC & Ogg-FLAC generator, full CRC8/CRC16/MD5 validator, and corruptors.

Pure Python 3.12 standard library only.
"""

from __future__ import annotations

import hashlib
import struct
from collections.abc import Sequence
from dataclasses import dataclass

from .ogg import OggStreamBuilder, demux_ogg_streams
from .pcm import float_to_int_samples, int_to_float_samples

FLAC_META_STREAMINFO: int = 0
FLAC_META_PADDING: int = 1
FLAC_META_APPLICATION: int = 2
FLAC_META_SEEKTABLE: int = 3
FLAC_META_VORBIS_COMMENT: int = 4
FLAC_META_CUESHEET: int = 5
FLAC_META_PICTURE: int = 6

_BLOCKSIZE_TO_CODE: dict[int, int] = {
    192: 1,
    576: 2,
    1152: 3,
    2304: 4,
    4608: 5,
    256: 8,
    512: 9,
    1024: 10,
    2048: 11,
    4096: 12,
    8192: 13,
    16384: 14,
    32768: 15,
}
_CODE_TO_BLOCKSIZE: dict[int, int] = {v: k for k, v in _BLOCKSIZE_TO_CODE.items()}

_RATE_TO_CODE: dict[int, int] = {
    88200: 1,
    176400: 2,
    192000: 3,
    8000: 4,
    16000: 5,
    22050: 6,
    24000: 7,
    32000: 8,
    44100: 9,
    48000: 10,
    96000: 11,
}
_CODE_TO_RATE: dict[int, int] = {v: k for k, v in _RATE_TO_CODE.items()}

_BPS_TO_CODE: dict[int, int] = {
    8: 1,
    12: 2,
    16: 4,
    20: 5,
    24: 6,
}
_CODE_TO_BPS: dict[int, int] = {v: k for k, v in _BPS_TO_CODE.items()}


def _make_crc8_table() -> tuple[int, ...]:
    table = [0] * 256
    for i in range(256):
        c = i
        for _ in range(8):
            c = ((c << 1) ^ 0x07) & 0xFF if (c & 0x80) else (c << 1) & 0xFF
        table[i] = c
    return tuple(table)


def _make_crc16_table() -> tuple[int, ...]:
    table = [0] * 256
    for i in range(256):
        c = i << 8
        for _ in range(8):
            c = ((c << 1) ^ 0x8005) & 0xFFFF if (c & 0x8000) else (c << 1) & 0xFFFF
        table[i] = c
    return tuple(table)


_CRC8_TABLE: tuple[int, ...] = _make_crc8_table()
_CRC16_TABLE: tuple[int, ...] = _make_crc16_table()


def flac_crc8(data: bytes | bytearray | memoryview) -> int:
    """Compute RFC 9639 FLAC CRC-8 (MSB-first, poly 0x07, init 0, xorout 0).

    KAT: flac_crc8(b"123456789") == 0xF4.
    """
    crc = 0
    tbl = _CRC8_TABLE
    for b in data:
        crc = tbl[crc ^ b]
    return crc


def flac_crc16(data: bytes | bytearray | memoryview) -> int:
    """Compute RFC 9639 FLAC CRC-16 (MSB-first, poly 0x8005, init 0, xorout 0).

    KAT: flac_crc16(b"123456789") == 0xFEE8.
    """
    crc = 0
    tbl = _CRC16_TABLE
    for b in data:
        crc = ((crc << 8) ^ tbl[((crc >> 8) ^ b) & 0xFF]) & 0xFFFF
    return crc


def encode_flac_utf8(val: int) -> bytes:
    """Encode a 0..=0xFFFFFFFFF (36-bit) frame/sample number in RFC 9639 UTF-8 format (1..7 bytes)."""
    if val < 0 or val > 0xFFFFFFFFF:
        raise ValueError(f"FLAC UTF-8 value out of range 0..0xFFFFFFFFF: {val}")
    if val <= 0x7F:
        return bytes([val])
    if val <= 0x7FF:
        return bytes([0xC0 | (val >> 6), 0x80 | (val & 0x3F)])
    if val <= 0xFFFF:
        return bytes(
            [
                0xE0 | (val >> 12),
                0x80 | ((val >> 6) & 0x3F),
                0x80 | (val & 0x3F),
            ]
        )
    if val <= 0x1FFFFF:
        return bytes(
            [
                0xF0 | (val >> 18),
                0x80 | ((val >> 12) & 0x3F),
                0x80 | ((val >> 6) & 0x3F),
                0x80 | (val & 0x3F),
            ]
        )
    if val <= 0x3FFFFFF:
        return bytes(
            [
                0xF8 | (val >> 24),
                0x80 | ((val >> 18) & 0x3F),
                0x80 | ((val >> 12) & 0x3F),
                0x80 | ((val >> 6) & 0x3F),
                0x80 | (val & 0x3F),
            ]
        )
    if val <= 0x7FFFFFFF:
        return bytes(
            [
                0xFC | (val >> 30),
                0x80 | ((val >> 24) & 0x3F),
                0x80 | ((val >> 18) & 0x3F),
                0x80 | ((val >> 12) & 0x3F),
                0x80 | ((val >> 6) & 0x3F),
                0x80 | (val & 0x3F),
            ]
        )
    return bytes(
        [
            0xFE,
            0x80 | ((val >> 30) & 0x3F),
            0x80 | ((val >> 24) & 0x3F),
            0x80 | ((val >> 18) & 0x3F),
            0x80 | ((val >> 12) & 0x3F),
            0x80 | ((val >> 6) & 0x3F),
            0x80 | (val & 0x3F),
        ]
    )


def decode_flac_utf8(buf: bytes, pos: int = 0) -> tuple[int, int]:
    """Decode RFC 9639 UTF-8 coded integer starting at `pos`. Returns (value, next_pos)."""
    if pos >= len(buf):
        raise ValueError("Unexpected EOF decoding FLAC UTF-8 number")
    b0 = buf[pos]
    if (b0 & 0x80) == 0:
        return b0, pos + 1
    if (b0 & 0xE0) == 0xC0:
        total = 2
        val = b0 & 0x1F
    elif (b0 & 0xF0) == 0xE0:
        total = 3
        val = b0 & 0x0F
    elif (b0 & 0xF8) == 0xF0:
        total = 4
        val = b0 & 0x07
    elif (b0 & 0xFC) == 0xF8:
        total = 5
        val = b0 & 0x03
    elif (b0 & 0xFE) == 0xFC:
        total = 6
        val = b0 & 0x01
    elif b0 == 0xFE:
        total = 7
        val = 0
    else:
        raise ValueError(f"Invalid FLAC UTF-8 leading byte 0x{b0:02x} at pos {pos}")

    if pos + total > len(buf):
        raise ValueError(
            f"Truncated FLAC UTF-8 number at pos {pos}: need {total} bytes"
        )
    for i in range(1, total):
        bi = buf[pos + i]
        if (bi & 0xC0) != 0x80:
            raise ValueError(
                f"Invalid FLAC UTF-8 continuation byte 0x{bi:02x} at pos {pos + i}"
            )
        val = (val << 6) | (bi & 0x3F)
    return val, pos + total


def _build_metadata_block(block_type: int, payload: bytes, is_last: bool) -> bytes:
    if len(payload) > 0xFFFFFF:
        raise ValueError(f"FLAC metadata block too large: {len(payload)}")
    hdr_b0 = (0x80 if is_last else 0x00) | (block_type & 0x7F)
    return bytes([hdr_b0]) + len(payload).to_bytes(3, "big") + payload


def build_flac_vorbis_comment(
    vendor: str = "opus-rs-e2e",
    comments: Sequence[str] = (),
) -> bytes:
    """Build RFC 9639 VORBIS_COMMENT metadata payload (little-endian lengths)."""
    vendor_b = vendor.encode("utf-8")
    parts = [struct.pack("<I", len(vendor_b)), vendor_b, struct.pack("<I", len(comments))]
    for c in comments:
        cb = c.encode("utf-8")
        parts.append(struct.pack("<I", len(cb)))
        parts.append(cb)
    return b"".join(parts)


def build_flac_picture_block(
    pic_type: int,
    mime: str,
    desc: str,
    width: int,
    height: int,
    depth: int,
    colors: int,
    img_data: bytes,
) -> bytes:
    """Build RFC 9639 PICTURE metadata payload (big-endian fields)."""
    mime_b = mime.encode("ascii")
    desc_b = desc.encode("utf-8")
    return (
        struct.pack(">II", pic_type, len(mime_b))
        + mime_b
        + struct.pack(">I", len(desc_b))
        + desc_b
        + struct.pack(">IIIII", width, height, depth, colors, len(img_data))
        + img_data
    )


def _compute_flac_md5(int_samples: Sequence[int], bits: int) -> bytes:
    """Compute RFC 9639 §8.2.1 MD5 over signed two's-complement LITTLE-ENDIAN interleaved samples."""
    h = hashlib.md5()
    if bits == 8:
        if int_samples:
            h.update(struct.pack(f"{len(int_samples)}b", *int_samples))
    elif bits == 16:
        if int_samples:
            h.update(struct.pack(f"<{len(int_samples)}h", *int_samples))
    elif bits == 24:
        buf = bytearray(len(int_samples) * 3)
        for i, v in enumerate(int_samples):
            off = i * 3
            buf[off : off + 3] = v.to_bytes(3, "little", signed=True)
        h.update(buf)
    else:
        raise ValueError(f"Unsupported FLAC bit depth for MD5: {bits}")
    return h.digest()


def _encode_verbatim_frame(
    frame_ints_per_ch: Sequence[Sequence[int]],
    frame_idx: int,
    rate: int,
    bits: int,
) -> bytes:
    """Encode one RFC 9639 fixed-blocksize VERBATIM FLAC audio frame."""
    channels = len(frame_ints_per_ch)
    n = len(frame_ints_per_ch[0])
    if n < 1 or n > 65535:
        raise ValueError(f"FLAC frame blocksize out of range: {n}")

    bs_code = _BLOCKSIZE_TO_CODE.get(n, 6 if n <= 256 else 7)
    sr_code = _RATE_TO_CODE.get(rate, 0)
    bps_code = _BPS_TO_CODE.get(bits, 0)
    if bps_code == 0:
        raise ValueError(f"Unsupported FLAC bit depth: {bits}")

    hdr = bytearray()
    hdr.append(0xFF)
    hdr.append(0xF8)  # sync + reserved 0 + fixed-blocksize (0)
    hdr.append((bs_code << 4) | sr_code)
    hdr.append(((channels - 1) << 4) | (bps_code << 1) | 0)
    hdr.extend(encode_flac_utf8(frame_idx))
    if bs_code == 6:
        hdr.append(n - 1)
    elif bs_code == 7:
        hdr.extend(struct.pack(">H", n - 1))
    hdr.append(flac_crc8(hdr))

    frame = bytearray(hdr)
    for ch_samples in frame_ints_per_ch:
        frame.append(0x02)  # 0 pad, 000001 VERBATIM, 0 no wasted bits
        if bits == 8:
            frame.extend(struct.pack(f"{n}b", *ch_samples))
        elif bits == 16:
            frame.extend(struct.pack(f">{n}h", *ch_samples))
        elif bits == 24:
            for v in ch_samples:
                frame.extend(v.to_bytes(3, "big", signed=True))
        else:
            raise ValueError(f"Unsupported FLAC bit depth: {bits}")

    frame.extend(struct.pack(">H", flac_crc16(frame)))
    return bytes(frame)


def _prepare_flac_parts(
    samples: Sequence[float],
    rate: int,
    channels: int,
    bits: int,
    block_size: int,
    vendor: str,
    comments: Sequence[str] | None,
    pictures: Sequence[bytes | tuple[int, str, str, int, int, int, int, bytes]] | None,
) -> tuple[bytes, list[tuple[int, bytes]], list[bytes]]:
    if rate < 1 or rate > 655350:
        raise ValueError(f"FLAC sample rate out of range: {rate}")
    if channels < 1 or channels > 8:
        raise ValueError(f"FLAC channels must be in 1..8, got {channels}")
    if bits not in (8, 16, 24):
        raise ValueError(f"FLAC bits must be in (8, 16, 24), got {bits}")
    if block_size < 16 or block_size > 65535:
        raise ValueError(f"FLAC block_size must be in 16..65535, got {block_size}")
    if len(samples) % channels != 0:
        raise ValueError(
            f"len(samples)={len(samples)} not divisible by channels={channels}"
        )

    num_frames = len(samples) // channels
    int_samples = float_to_int_samples(samples, bits)
    md5_digest = _compute_flac_md5(int_samples, bits)

    # Encode all audio frames first so min/max frame sizes are exact
    audio_frames: list[bytes] = []
    frame_idx = 0
    pos = 0
    while pos < num_frames:
        n = min(block_size, num_frames - pos)
        per_ch: list[list[int]] = [[] for _ in range(channels)]
        for f in range(pos, pos + n):
            base = f * channels
            for c in range(channels):
                per_ch[c].append(int_samples[base + c])
        audio_frames.append(_encode_verbatim_frame(per_ch, frame_idx, rate, bits))
        pos += n
        frame_idx += 1

    min_frame_size = min((len(fr) for fr in audio_frames), default=0)
    max_frame_size = max((len(fr) for fr in audio_frames), default=0)

    packed_field = (
        ((rate & 0xFFFFF) << 44)
        | (((channels - 1) & 0x7) << 41)
        | (((bits - 1) & 0x1F) << 36)
        | (num_frames & 0xFFFFFFFFF)
    )
    streaminfo_payload = (
        struct.pack(">HH", block_size, block_size)
        + min_frame_size.to_bytes(3, "big")
        + max_frame_size.to_bytes(3, "big")
        + struct.pack(">Q", packed_field)
        + md5_digest
    )

    extra_blocks: list[tuple[int, bytes]] = []
    if comments is not None:
        extra_blocks.append(
            (FLAC_META_VORBIS_COMMENT, build_flac_vorbis_comment(vendor, comments))
        )
    if pictures:
        for pic in pictures:
            if isinstance(pic, (bytes, bytearray)):
                extra_blocks.append((FLAC_META_PICTURE, bytes(pic)))
            else:
                extra_blocks.append((FLAC_META_PICTURE, build_flac_picture_block(*pic)))

    return streaminfo_payload, extra_blocks, audio_frames


def make_flac(
    samples: Sequence[float],
    rate: int,
    channels: int,
    bits: int = 16,
    block_size: int = 1152,
    vendor: str = "opus-rs-e2e",
    comments: Sequence[str] | None = None,
    pictures: Sequence[bytes | tuple[int, str, str, int, int, int, int, bytes]] | None = None,
) -> bytes:
    """Build a valid RFC 9639 native FLAC file with VERBATIM subframes and exact MD5/CRCs."""
    streaminfo_payload, extra_blocks, audio_frames = _prepare_flac_parts(
        samples=samples,
        rate=rate,
        channels=channels,
        bits=bits,
        block_size=block_size,
        vendor=vendor,
        comments=comments,
        pictures=pictures,
    )

    out = [b"fLaC"]
    out.append(
        _build_metadata_block(
            FLAC_META_STREAMINFO, streaminfo_payload, is_last=(len(extra_blocks) == 0)
        )
    )
    for idx, (btype, payload) in enumerate(extra_blocks):
        out.append(
            _build_metadata_block(
                btype, payload, is_last=(idx == len(extra_blocks) - 1)
            )
        )
    out.extend(audio_frames)
    return b"".join(out)


def make_ogg_flac(
    samples: Sequence[float],
    rate: int,
    channels: int,
    bits: int = 16,
    block_size: int = 1152,
    vendor: str = "opus-rs-e2e",
    comments: Sequence[str] | None = None,
    pictures: Sequence[bytes | tuple[int, str, str, int, int, int, int, bytes]] | None = None,
    serial: int = 0x464C4143,
) -> bytes:
    """Build a valid RFC 9639 §10.1 Ogg-FLAC stream with b'\\x7fFLAC' at file offset 28..33."""
    streaminfo_payload, extra_blocks, audio_frames = _prepare_flac_parts(
        samples=samples,
        rate=rate,
        channels=channels,
        bits=bits,
        block_size=block_size,
        vendor=vendor,
        comments=comments,
        pictures=pictures,
    )

    builder = OggStreamBuilder(serial=serial)
    si_block = _build_metadata_block(
        FLAC_META_STREAMINFO, streaminfo_payload, is_last=(len(extra_blocks) == 0)
    )
    bos_packet = (
        b"\x7fFLAC"
        + b"\x01\x00"
        + struct.pack(">H", len(extra_blocks))
        + b"fLaC"
        + si_block
    )
    builder.add_packet(bos_packet, granule=0, flush_after=True, eos=(not audio_frames and not extra_blocks))

    for idx, (btype, payload) in enumerate(extra_blocks):
        is_last_meta = idx == len(extra_blocks) - 1
        meta_pkt = _build_metadata_block(btype, payload, is_last=is_last_meta)
        builder.add_packet(
            meta_pkt,
            granule=0,
            flush_after=is_last_meta,
            eos=(is_last_meta and not audio_frames),
        )

    num_frames = len(samples) // channels
    cumulative = 0
    for idx, fr in enumerate(audio_frames):
        n = min(block_size, num_frames - cumulative)
        cumulative += n
        is_last = idx == len(audio_frames) - 1
        builder.add_packet(fr, granule=cumulative, flush_after=is_last, eos=is_last)

    return builder.to_bytes()


@dataclass(frozen=True)
class FlacPicture:
    pic_type: int
    mime: str
    desc: str
    width: int
    height: int
    depth: int
    colors: int
    img_data: bytes


@dataclass(frozen=True)
class FlacData:
    min_block_size: int
    max_block_size: int
    min_frame_size: int
    max_frame_size: int
    rate: int
    channels: int
    bits: int
    total_samples: int
    md5: bytes
    vendor: str | None
    comments: list[str]
    pictures: list[FlacPicture]
    frame_count: int
    int_samples: list[int]
    samples: list[float]


def _parse_streaminfo(payload: bytes) -> tuple[int, int, int, int, int, int, int, int, bytes]:
    if len(payload) != 34:
        raise ValueError(f"STREAMINFO must be 34 bytes, got {len(payload)}")
    min_bs, max_bs = struct.unpack(">HH", payload[0:4])
    min_fs = int.from_bytes(payload[4:7], "big")
    max_fs = int.from_bytes(payload[7:10], "big")
    packed = struct.unpack(">Q", payload[10:18])[0]
    rate = (packed >> 44) & 0xFFFFF
    channels = ((packed >> 41) & 0x7) + 1
    bits = ((packed >> 36) & 0x1F) + 1
    total_samples = packed & 0xFFFFFFFFF
    md5 = payload[18:34]
    return min_bs, max_bs, min_fs, max_fs, rate, channels, bits, total_samples, md5


def _parse_vorbis_comment(payload: bytes) -> tuple[str, list[str]]:
    if len(payload) < 8:
        raise ValueError("Truncated FLAC VORBIS_COMMENT block")
    pos = 0
    vlen = struct.unpack("<I", payload[pos : pos + 4])[0]
    pos += 4
    if pos + vlen + 4 > len(payload):
        raise ValueError("Truncated FLAC VORBIS_COMMENT vendor string")
    vendor = payload[pos : pos + vlen].decode("utf-8")
    pos += vlen
    count = struct.unpack("<I", payload[pos : pos + 4])[0]
    pos += 4
    comments: list[str] = []
    for _ in range(count):
        if pos + 4 > len(payload):
            raise ValueError("Truncated FLAC VORBIS_COMMENT entry length")
        clen = struct.unpack("<I", payload[pos : pos + 4])[0]
        pos += 4
        if pos + clen > len(payload):
            raise ValueError("Truncated FLAC VORBIS_COMMENT entry payload")
        comments.append(payload[pos : pos + clen].decode("utf-8"))
        pos += clen
    return vendor, comments


def _parse_picture_block(payload: bytes) -> FlacPicture:
    pos = 0
    if len(payload) < 32:
        raise ValueError("Truncated FLAC PICTURE block")
    pic_type, mime_len = struct.unpack(">II", payload[pos : pos + 8])
    pos += 8
    if pos + mime_len + 4 > len(payload):
        raise ValueError("Truncated FLAC PICTURE MIME")
    mime = payload[pos : pos + mime_len].decode("ascii")
    pos += mime_len
    desc_len = struct.unpack(">I", payload[pos : pos + 4])[0]
    pos += 4
    if pos + desc_len + 20 > len(payload):
        raise ValueError("Truncated FLAC PICTURE description/header")
    desc = payload[pos : pos + desc_len].decode("utf-8")
    pos += desc_len
    width, height, depth, colors, data_len = struct.unpack(">IIIII", payload[pos : pos + 20])
    pos += 20
    if pos + data_len > len(payload):
        raise ValueError("Truncated FLAC PICTURE image data")
    img_data = payload[pos : pos + data_len]
    return FlacPicture(pic_type, mime, desc, width, height, depth, colors, img_data)


def _decode_one_verbatim_frame(
    data: bytes,
    start: int,
    stream_rate: int,
    stream_channels: int,
    stream_bits: int,
) -> tuple[list[int], int]:
    """Decode and CRC-verify one VERBATIM FLAC frame starting at `start`.

    Returns (interleaved_int_samples, next_pos).
    """
    n_total = len(data)
    if start + 6 > n_total:
        raise ValueError(f"Truncated FLAC frame header at offset {start}")
    b0, b1, b2, b3 = data[start : start + 4]
    if b0 != 0xFF or (b1 & 0xFC) != 0xF8:
        raise ValueError(
            f"Invalid FLAC frame sync 0x{b0:02x}{b1:02x} at offset {start}"
        )
    bs_code = (b2 >> 4) & 0x0F
    sr_code = b2 & 0x0F
    ch_assign = (b3 >> 4) & 0x0F
    bps_code = (b3 >> 1) & 0x07
    if (b3 & 1) != 0:
        raise ValueError(f"Non-zero reserved bit in FLAC frame header at {start}")

    if ch_assign > 7:
        raise ValueError(
            f"Validator supports independent channels 0..7, got ch_assign={ch_assign}"
        )
    channels = ch_assign + 1
    if channels != stream_channels:
        raise ValueError(
            f"FLAC frame channel count {channels} != STREAMINFO {stream_channels}"
        )

    bits = stream_bits if bps_code == 0 else _CODE_TO_BPS.get(bps_code, 0)
    if bits not in (8, 16, 24) or bits != stream_bits:
        raise ValueError(f"Unsupported or mismatched FLAC frame bits={bits}")

    pos = start + 4
    _, pos = decode_flac_utf8(data, pos)

    if bs_code == 6:
        if pos + 1 > n_total:
            raise ValueError("Truncated FLAC 8-bit uncommon blocksize")
        block_size = data[pos] + 1
        pos += 1
    elif bs_code == 7:
        if pos + 2 > n_total:
            raise ValueError("Truncated FLAC 16-bit uncommon blocksize")
        block_size = struct.unpack(">H", data[pos : pos + 2])[0] + 1
        pos += 2
    elif bs_code in _CODE_TO_BLOCKSIZE:
        block_size = _CODE_TO_BLOCKSIZE[bs_code]
    else:
        raise ValueError(f"Reserved FLAC blocksize code {bs_code}")

    if sr_code == 12:
        if pos + 1 > n_total:
            raise ValueError("Truncated FLAC 8-bit kHz sample rate")
        pos += 1
    elif sr_code == 13 or sr_code == 14:
        if pos + 2 > n_total:
            raise ValueError("Truncated FLAC 16-bit sample rate")
        pos += 2
    elif sr_code == 15:
        raise ValueError("Invalid FLAC sample rate code 15")
    elif sr_code != 0:
        if _CODE_TO_RATE[sr_code] != stream_rate:
            raise ValueError(
                f"FLAC frame rate {_CODE_TO_RATE[sr_code]} != STREAMINFO {stream_rate}"
            )

    if pos >= n_total:
        raise ValueError("Truncated FLAC frame header CRC-8")
    stored_crc8 = data[pos]
    calc_crc8 = flac_crc8(data[start:pos])
    if stored_crc8 != calc_crc8:
        raise ValueError(
            f"FLAC frame CRC-8 mismatch at offset {start}: stored=0x{stored_crc8:02x}, calc=0x{calc_crc8:02x}"
        )
    pos += 1

    bps_bytes = bits // 8
    per_ch: list[list[int]] = []
    for _ in range(channels):
        if pos >= n_total:
            raise ValueError("Truncated FLAC subframe header")
        sf_hdr = data[pos]
        pos += 1
        if sf_hdr != 0x02:
            raise ValueError(
                f"Expected VERBATIM subframe header 0x02, got 0x{sf_hdr:02x}"
            )
        byte_len = block_size * bps_bytes
        if pos + byte_len > n_total:
            raise ValueError(
                f"Truncated FLAC VERBATIM subframe data at offset {pos}: need {byte_len}"
            )
        raw_ch = data[pos : pos + byte_len]
        pos += byte_len
        if bits == 8:
            per_ch.append(list(struct.unpack(f"{block_size}b", raw_ch)))
        elif bits == 16:
            per_ch.append(list(struct.unpack(f">{block_size}h", raw_ch)))
        else:
            vals = [
                int.from_bytes(raw_ch[i * 3 : i * 3 + 3], "big", signed=True)
                for i in range(block_size)
            ]
            per_ch.append(vals)

    if pos + 2 > n_total:
        raise ValueError("Truncated FLAC frame footer CRC-16")
    stored_crc16 = struct.unpack(">H", data[pos : pos + 2])[0]
    calc_crc16 = flac_crc16(data[start:pos])
    if stored_crc16 != calc_crc16:
        raise ValueError(
            f"FLAC frame CRC-16 mismatch at offset {start}: stored=0x{stored_crc16:04x}, calc=0x{calc_crc16:04x}"
        )
    pos += 2

    interleaved = [0] * (block_size * channels)
    for i in range(block_size):
        base = i * channels
        for c in range(channels):
            interleaved[base + c] = per_ch[c][i]
    return interleaved, pos


def validate_flac(data: bytes) -> FlacData:
    """Strictly parse and validate a native RFC 9639 VERBATIM FLAC file (CRC-8, CRC-16, MD5)."""
    if len(data) < 42 or data[0:4] != b"fLaC":
        raise ValueError("Invalid or truncated native FLAC magic (expected b'fLaC')")

    pos = 4
    streaminfo = None
    vendor: str | None = None
    comments: list[str] = []
    pictures: list[FlacPicture] = []

    is_last = False
    while not is_last:
        if pos + 4 > len(data):
            raise ValueError(f"Truncated FLAC metadata block header at offset {pos}")
        b0 = data[pos]
        is_last = bool(b0 & 0x80)
        btype = b0 & 0x7F
        blen = int.from_bytes(data[pos + 1 : pos + 4], "big")
        pos += 4
        if pos + blen > len(data):
            raise ValueError(f"Truncated FLAC metadata block payload (type={btype})")
        payload = data[pos : pos + blen]
        pos += blen

        if btype == FLAC_META_STREAMINFO:
            streaminfo = _parse_streaminfo(payload)
        elif btype == FLAC_META_VORBIS_COMMENT:
            vendor, comments = _parse_vorbis_comment(payload)
        elif btype == FLAC_META_PICTURE:
            pictures.append(_parse_picture_block(payload))

    if streaminfo is None:
        raise ValueError("FLAC stream missing STREAMINFO block")

    min_bs, max_bs, min_fs, max_fs, rate, channels, bits, total_samples, stored_md5 = (
        streaminfo
    )

    decoded_ints: list[int] = []
    frame_count = 0
    while pos < len(data):
        frame_ints, pos = _decode_one_verbatim_frame(data, pos, rate, channels, bits)
        decoded_ints.extend(frame_ints)
        frame_count += 1

    decoded_frames = len(decoded_ints) // channels
    if total_samples != 0 and decoded_frames != total_samples:
        raise ValueError(
            f"FLAC total_samples mismatch: STREAMINFO={total_samples}, decoded={decoded_frames}"
        )

    calc_md5 = _compute_flac_md5(decoded_ints, bits)
    if stored_md5 != b"\x00" * 16 and calc_md5 != stored_md5:
        raise ValueError(
            f"FLAC MD5 mismatch: stored={stored_md5.hex()}, calc={calc_md5.hex()}"
        )

    return FlacData(
        min_block_size=min_bs,
        max_block_size=max_bs,
        min_frame_size=min_fs,
        max_frame_size=max_fs,
        rate=rate,
        channels=channels,
        bits=bits,
        total_samples=total_samples,
        md5=stored_md5,
        vendor=vendor,
        comments=comments,
        pictures=pictures,
        frame_count=frame_count,
        int_samples=decoded_ints,
        samples=int_to_float_samples(decoded_ints, bits),
    )


def validate_ogg_flac(data: bytes) -> FlacData:
    """Strictly validate an RFC 9639 §10.1 Ogg-FLAC stream (magic @ 28..33, CRCs, MD5)."""
    if len(data) < 33 or data[0:4] != b"OggS":
        raise ValueError("Invalid Ogg-FLAC: missing OggS header")
    if data[28:33] != b"\x7fFLAC":
        raise ValueError(
            f"Invalid Ogg-FLAC: expected b'\\x7fFLAC' at offset 28..33, got {data[28:33]!r}"
        )

    streams = demux_ogg_streams(data, strict_crc=True)
    if not streams:
        raise ValueError("Ogg-FLAC contains no logical streams")
    pkts = streams[0].packets
    if not pkts:
        raise ValueError("Ogg-FLAC logical stream contains no packets")

    bos = pkts[0]
    if len(bos) != 51 or bos[0:5] != b"\x7fFLAC" or bos[5:7] != b"\x01\x00" or bos[9:13] != b"fLaC":
        raise ValueError("Malformed Ogg-FLAC BOS packet header")
    num_extra_headers = struct.unpack(">H", bos[7:9])[0]
    si_hdr_b0 = bos[13]
    si_len = int.from_bytes(bos[14:17], "big")
    if (si_hdr_b0 & 0x7F) != FLAC_META_STREAMINFO or si_len != 34:
        raise ValueError("Malformed STREAMINFO inside Ogg-FLAC BOS packet")
    streaminfo = _parse_streaminfo(bos[17:51])
    min_bs, max_bs, min_fs, max_fs, rate, channels, bits, total_samples, stored_md5 = (
        streaminfo
    )

    vendor: str | None = None
    comments: list[str] = []
    pictures: list[FlacPicture] = []

    if len(pkts) < 1 + num_extra_headers:
        raise ValueError("Ogg-FLAC truncated before extra metadata packets finished")
    for idx in range(num_extra_headers):
        mpkt = pkts[1 + idx]
        if len(mpkt) < 4:
            raise ValueError("Truncated Ogg-FLAC metadata packet")
        btype = mpkt[0] & 0x7F
        blen = int.from_bytes(mpkt[1:4], "big")
        payload = mpkt[4 : 4 + blen]
        if len(payload) != blen:
            raise ValueError("Truncated Ogg-FLAC metadata payload")
        if btype == FLAC_META_VORBIS_COMMENT:
            vendor, comments = _parse_vorbis_comment(payload)
        elif btype == FLAC_META_PICTURE:
            pictures.append(_parse_picture_block(payload))

    decoded_ints: list[int] = []
    audio_pkts = pkts[1 + num_extra_headers :]
    for apkt in audio_pkts:
        frame_ints, end_pos = _decode_one_verbatim_frame(apkt, 0, rate, channels, bits)
        if end_pos != len(apkt):
            raise ValueError(
                f"Trailing bytes in Ogg-FLAC audio packet: {end_pos} != {len(apkt)}"
            )
        decoded_ints.extend(frame_ints)

    decoded_frames = len(decoded_ints) // channels
    if total_samples != 0 and decoded_frames != total_samples:
        raise ValueError(
            f"Ogg-FLAC total_samples mismatch: STREAMINFO={total_samples}, decoded={decoded_frames}"
        )

    calc_md5 = _compute_flac_md5(decoded_ints, bits)
    if stored_md5 != b"\x00" * 16 and calc_md5 != stored_md5:
        raise ValueError(
            f"Ogg-FLAC MD5 mismatch: stored={stored_md5.hex()}, calc={calc_md5.hex()}"
        )

    return FlacData(
        min_block_size=min_bs,
        max_block_size=max_bs,
        min_frame_size=min_fs,
        max_frame_size=max_fs,
        rate=rate,
        channels=channels,
        bits=bits,
        total_samples=total_samples,
        md5=stored_md5,
        vendor=vendor,
        comments=comments,
        pictures=pictures,
        frame_count=len(audio_pkts),
        int_samples=decoded_ints,
        samples=int_to_float_samples(decoded_ints, bits),
    )


# --- Adversarial FLAC Corruptors ---


def _locate_flac_frames(flac_bytes: bytes) -> list[tuple[int, int, int]]:
    """Locate native FLAC audio frames, returning [(frame_start, crc8_pos, frame_end), ...]."""
    if len(flac_bytes) < 42 or flac_bytes[0:4] != b"fLaC":
        raise ValueError("Not a native FLAC buffer")
    pos = 4
    stream_rate = 0
    stream_ch = 0
    stream_bits = 0
    is_last = False
    while not is_last:
        b0 = flac_bytes[pos]
        is_last = bool(b0 & 0x80)
        btype = b0 & 0x7F
        blen = int.from_bytes(flac_bytes[pos + 1 : pos + 4], "big")
        pos += 4
        if btype == FLAC_META_STREAMINFO:
            _, _, _, _, stream_rate, stream_ch, stream_bits, _, _ = _parse_streaminfo(
                flac_bytes[pos : pos + blen]
            )
        pos += blen

    spans: list[tuple[int, int, int]] = []
    while pos < len(flac_bytes):
        fstart = pos
        b2 = flac_bytes[pos + 2]
        bs_code = (b2 >> 4) & 0x0F
        sr_code = b2 & 0x0F
        p = pos + 4
        _, p = decode_flac_utf8(flac_bytes, p)
        if bs_code == 6:
            p += 1
        elif bs_code == 7:
            p += 2
        if sr_code == 12:
            p += 1
        elif sr_code in (13, 14):
            p += 2
        crc8_pos = p
        _, fend = _decode_one_verbatim_frame(
            flac_bytes, fstart, stream_rate, stream_ch, stream_bits
        )
        spans.append((fstart, crc8_pos, fend))
        pos = fend
    return spans


def corrupt_flac_crc8(flac_bytes: bytes, frame_idx: int = 0) -> bytes:
    """Flip bits in the frame-header CRC-8 byte of frame `frame_idx`."""
    spans = _locate_flac_frames(flac_bytes)
    if frame_idx < 0 or frame_idx >= len(spans):
        raise ValueError(f"frame_idx={frame_idx} out of range 0..{len(spans) - 1}")
    _, crc8_pos, _ = spans[frame_idx]
    buf = bytearray(flac_bytes)
    buf[crc8_pos] ^= 0x01
    return bytes(buf)


def corrupt_flac_crc16(flac_bytes: bytes, frame_idx: int = 0) -> bytes:
    """Flip a bit in the frame-footer CRC-16 of frame `frame_idx`."""
    spans = _locate_flac_frames(flac_bytes)
    if frame_idx < 0 or frame_idx >= len(spans):
        raise ValueError(f"frame_idx={frame_idx} out of range 0..{len(spans) - 1}")
    _, _, fend = spans[frame_idx]
    buf = bytearray(flac_bytes)
    buf[fend - 1] ^= 0x01
    return bytes(buf)


def corrupt_flac_md5(flac_bytes: bytes) -> bytes:
    """Flip a bit in the STREAMINFO 16-byte MD5 digest."""
    if len(flac_bytes) < 42 or flac_bytes[0:4] != b"fLaC":
        raise ValueError("Not a native FLAC buffer")
    # STREAMINFO starts at offset 8 (4B magic + 4B meta header); MD5 is bytes 18..34 of STREAMINFO -> [26..42]
    buf = bytearray(flac_bytes)
    buf[26] ^= 0xFF
    return bytes(buf)


def truncate_flac_frame(flac_bytes: bytes, keep_bytes_of_last_frame: int = 8) -> bytes:
    """Truncate the final audio frame of a native FLAC file mid-frame."""
    spans = _locate_flac_frames(flac_bytes)
    if not spans:
        raise ValueError("FLAC buffer has no audio frames to truncate")
    fstart, _, fend = spans[-1]
    keep = max(1, min(keep_bytes_of_last_frame, (fend - fstart) - 1))
    return flac_bytes[: fstart + keep]
