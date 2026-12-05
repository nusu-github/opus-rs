"""AIFF / AIFC generator, IEEE-80 extended float codec, adversarial builders, and parser.

Pure Python 3.12 standard library only.
Matches Apple AIFF / AIFF-C specifications and xiph/opus-tools/src/audio-in.c.
"""

from __future__ import annotations

import math
import struct
from collections.abc import Sequence
from dataclasses import dataclass

from .pcm import pack_pcm, unpack_pcm

AIFC_VERSION_1: int = 0xA2805140


def encode_ieee80(val: float) -> bytes:
    """Encode a Python float into 10-byte big-endian IEEE 754 80-bit extended float.

    KATs:
      44100.0 -> 400eac44000000000000
      48000.0 -> 400ebb80000000000000
    """
    if math.isnan(val):
        return struct.pack(">HII", 0x7FFF, 0xC0000000, 0)
    sign = 0x8000 if math.copysign(1.0, val) < 0.0 else 0
    aval = abs(val)
    if aval == 0.0:
        return struct.pack(">HII", sign, 0, 0)
    if math.isinf(aval):
        return struct.pack(">HII", sign | 0x7FFF, 0x80000000, 0)

    mant_f, exp = math.frexp(aval)
    e = (exp - 1) + 16383
    if e <= 0:
        # Subnormal or underflow
        shift = 64 + e - 1
        if shift <= 0:
            return struct.pack(">HII", sign, 0, 0)
        mant = int(round(mant_f * (1 << shift)))
        e = 0
    else:
        mant = int(round(mant_f * (1 << 64)))
        if mant == (1 << 64):
            mant >>= 1
            e += 1
        if e >= 0x7FFF:
            return struct.pack(">HII", sign | 0x7FFF, 0x80000000, 0)

    hi = (mant >> 32) & 0xFFFFFFFF
    lo = mant & 0xFFFFFFFF
    return struct.pack(">HII", sign | (e & 0x7FFF), hi, lo)


def decode_ieee80(buf: bytes) -> float:
    """Decode a 10-byte big-endian IEEE 754 80-bit extended float to Python float."""
    if len(buf) != 10:
        raise ValueError(f"IEEE-80 buffer must be exactly 10 bytes, got {len(buf)}")
    se, hi, lo = struct.unpack(">HII", buf)
    sign = -1.0 if (se & 0x8000) else 1.0
    exp = se & 0x7FFF
    if exp == 0 and hi == 0 and lo == 0:
        return -0.0 if sign < 0.0 else 0.0
    if exp == 0x7FFF:
        if (hi & 0x7FFFFFFF) == 0 and lo == 0:
            return sign * math.inf
        return math.nan
    unbiased = exp - 16383
    val = math.ldexp(float(hi) + math.ldexp(float(lo), -32), unbiased - 31)
    return sign * val


@dataclass(frozen=True)
class AiffData:
    form_type: bytes
    channels: int
    num_frames: int
    bits: int
    rate: float
    compression: bytes | None
    comp_name: bytes | None
    ssnd_offset: int
    ssnd_block_size: int
    pcm_bytes: bytes
    samples: list[float]
    chunk_ids: list[bytes]


def _build_iff_chunk(chunk_id: bytes, payload: bytes) -> bytes:
    if len(chunk_id) != 4:
        raise ValueError(f"IFF chunk_id must be 4 bytes, got {chunk_id!r}")
    pad = b"\x00" if (len(payload) & 1) else b""
    return chunk_id + struct.pack(">I", len(payload)) + payload + pad


def make_aiff(
    samples: Sequence[float],
    rate: float,
    channels: int,
    bits: int = 16,
    ssnd_first: bool = False,
    extra_chunks: Sequence[tuple[bytes, bytes]] = (),
) -> bytes:
    """Build a valid FORM..AIFF file (8/16/24-bit signed big-endian PCM)."""
    if rate <= 0:
        raise ValueError(f"rate must be > 0, got {rate}")
    if channels < 1 or channels > 65535:
        raise ValueError(f"channels must be in 1..65535, got {channels}")
    if bits not in (8, 16, 24):
        raise ValueError(f"AIFF bits must be in (8, 16, 24), got {bits}")
    if len(samples) % channels != 0:
        raise ValueError(
            f"len(samples)={len(samples)} not divisible by channels={channels}"
        )

    num_frames = len(samples) // channels
    comm_payload = (
        struct.pack(">HIH", channels, num_frames, bits) + encode_ieee80(float(rate))
    )
    pcm_bytes = pack_pcm(
        samples, bits=bits, is_float=False, endian=">", unsigned_8bit=False
    )
    ssnd_payload = struct.pack(">II", 0, 0) + pcm_bytes

    comm_chunk = _build_iff_chunk(b"COMM", comm_payload)
    ssnd_chunk = _build_iff_chunk(b"SSND", ssnd_payload)

    chunks = [b"AIFF"]
    if ssnd_first:
        chunks.append(ssnd_chunk)
        for cid, cdata in extra_chunks:
            chunks.append(_build_iff_chunk(cid, cdata))
        chunks.append(comm_chunk)
    else:
        chunks.append(comm_chunk)
        for cid, cdata in extra_chunks:
            chunks.append(_build_iff_chunk(cid, cdata))
        chunks.append(ssnd_chunk)

    body = b"".join(chunks)
    return b"FORM" + struct.pack(">I", len(body)) + body


def make_aifc(
    samples: Sequence[float],
    rate: float,
    channels: int,
    bits: int = 16,
    compression: bytes = b"NONE",
    comp_name: bytes = b"not compressed",
    ssnd_first: bool = False,
) -> bytes:
    """Build a FORM..AIFC file supporting NONE (BE), sowt (LE), or arbitrary compression tag."""
    if rate <= 0:
        raise ValueError(f"rate must be > 0, got {rate}")
    if channels < 1 or channels > 65535:
        raise ValueError(f"channels must be in 1..65535, got {channels}")
    if bits not in (8, 16, 24):
        raise ValueError(f"AIFC bits must be in (8, 16, 24), got {bits}")
    if len(compression) != 4:
        raise ValueError(f"compression tag must be 4 bytes, got {compression!r}")
    if len(comp_name) > 255:
        raise ValueError(f"comp_name too long ({len(comp_name)} > 255)")
    if len(samples) % channels != 0:
        raise ValueError(
            f"len(samples)={len(samples)} not divisible by channels={channels}"
        )

    num_frames = len(samples) // channels
    pstr = bytes([len(comp_name)]) + comp_name
    if len(pstr) & 1:
        pstr += b"\x00"
    comm_payload = (
        struct.pack(">HIH", channels, num_frames, bits)
        + encode_ieee80(float(rate))
        + compression
        + pstr
    )

    endian = "<" if compression == b"sowt" else ">"
    pcm_bytes = pack_pcm(
        samples, bits=bits, is_float=False, endian=endian, unsigned_8bit=False
    )
    ssnd_payload = struct.pack(">II", 0, 0) + pcm_bytes

    fver_chunk = _build_iff_chunk(b"FVER", struct.pack(">I", AIFC_VERSION_1))
    comm_chunk = _build_iff_chunk(b"COMM", comm_payload)
    ssnd_chunk = _build_iff_chunk(b"SSND", ssnd_payload)

    chunks = [b"AIFC", fver_chunk]
    if ssnd_first:
        chunks.extend([ssnd_chunk, comm_chunk])
    else:
        chunks.extend([comm_chunk, ssnd_chunk])

    body = b"".join(chunks)
    return b"FORM" + struct.pack(">I", len(body)) + body


def make_aifc_compressed(
    comp: bytes = b"ulaw",
    rate: float = 48000.0,
    channels: int = 2,
    bits: int = 16,
    num_frames: int = 256,
) -> bytes:
    """Build an adversarial compressed AIFC (e.g. ulaw, alaw, fl32) that opusenc must reject."""
    samples = [0.0] * (num_frames * channels)
    name = b"mu-law 2:1" if comp == b"ulaw" else comp
    return make_aifc(
        samples=samples,
        rate=rate,
        channels=channels,
        bits=bits,
        compression=comp,
        comp_name=name,
    )


def make_aiff_truncated_comm(rate: float = 48000.0, channels: int = 2) -> bytes:
    """Build an adversarial AIFF whose COMM chunk declares 18 bytes but truncates at 10 bytes."""
    comm_partial = struct.pack(">HIH", channels, 100, 16) + encode_ieee80(rate)[:2]
    body = b"AIFF" + b"COMM" + struct.pack(">I", 18) + comm_partial
    return b"FORM" + struct.pack(">I", len(body)) + body


def make_aiff_missing_ssnd(
    rate: float = 48000.0,
    channels: int = 2,
    bits: int = 16,
) -> bytes:
    """Build an adversarial AIFF containing COMM but missing SSND."""
    comm_payload = struct.pack(">HIH", channels, 64, bits) + encode_ieee80(rate)
    body = b"AIFF" + _build_iff_chunk(b"COMM", comm_payload)
    return b"FORM" + struct.pack(">I", len(body)) + body


def make_aiff_zero_channels(rate: float = 48000.0, bits: int = 16) -> bytes:
    """Build an adversarial AIFF with channels == 0."""
    comm_payload = struct.pack(">HIH", 0, 64, bits) + encode_ieee80(rate)
    ssnd_payload = struct.pack(">II", 0, 0) + b"\x00" * 64
    body = (
        b"AIFF"
        + _build_iff_chunk(b"COMM", comm_payload)
        + _build_iff_chunk(b"SSND", ssnd_payload)
    )
    return b"FORM" + struct.pack(">I", len(body)) + body


def parse_aiff(data: bytes) -> AiffData:
    """Strictly parse a FORM..AIFF or FORM..AIFC buffer into AiffData."""
    if len(data) < 12:
        raise ValueError(f"AIFF data too short ({len(data)} < 12)")
    if data[0:4] != b"FORM":
        raise ValueError(f"Invalid AIFF magic: expected b'FORM', got {data[0:4]!r}")
    form_type = data[8:12]
    if form_type not in (b"AIFF", b"AIFC"):
        raise ValueError(f"Unsupported FORM type: {form_type!r}")

    offset = 12
    total_len = len(data)
    chunk_ids: list[bytes] = []

    comm_found = False
    channels = 0
    num_frames = 0
    bits = 0
    rate = 0.0
    compression: bytes | None = None
    comp_name: bytes | None = None

    ssnd_found = False
    ssnd_offset = 0
    ssnd_block_size = 0
    pcm_bytes = b""

    while offset < total_len:
        if offset + 8 > total_len:
            raise ValueError(f"Truncated IFF chunk header at offset {offset}")
        cid = data[offset : offset + 4]
        csize = struct.unpack(">I", data[offset + 4 : offset + 8])[0]
        offset += 8
        chunk_ids.append(cid)

        if offset + csize > total_len:
            raise ValueError(
                f"Truncated IFF chunk {cid!r}: declared {csize}, available {total_len - offset}"
            )
        payload = data[offset : offset + csize]
        offset += csize + (csize & 1)

        if cid == b"COMM":
            if csize < 18:
                raise ValueError(f"AIFF COMM chunk too short: {csize} < 18")
            comm_found = True
            channels, num_frames, bits = struct.unpack(">HIH", payload[0:8])
            rate = decode_ieee80(payload[8:18])
            if channels == 0:
                raise ValueError("Invalid AIFF COMM: channels == 0")
            if not math.isfinite(rate) or rate <= 0.0:
                raise ValueError(f"Invalid AIFF COMM sample rate: {rate}")
            if bits not in (8, 16, 24):
                raise ValueError(f"Unsupported AIFF bit depth: {bits}")

            if form_type == b"AIFC":
                if csize < 22:
                    raise ValueError(f"AIFC COMM chunk too short for compression type: {csize}")
                compression = payload[18:22]
                if csize > 22:
                    name_len = payload[22]
                    comp_name = payload[23 : 23 + name_len]
                else:
                    comp_name = b""
                if compression not in (b"NONE", b"sowt"):
                    raise ValueError(f"Unsupported AIFC compression: {compression!r}")

        elif cid == b"SSND":
            if csize < 8:
                raise ValueError(f"AIFF SSND chunk too short: {csize} < 8")
            ssnd_found = True
            ssnd_offset, ssnd_block_size = struct.unpack(">II", payload[0:8])
            pcm_bytes = payload[8 + ssnd_offset :]

    if not comm_found:
        raise ValueError("AIFF file missing required 'COMM' chunk")
    if not ssnd_found:
        raise ValueError("AIFF file missing required 'SSND' chunk")

    expected_bytes = num_frames * channels * (bits // 8)
    if len(pcm_bytes) < expected_bytes:
        raise ValueError(
            f"AIFF SSND PCM truncated: {len(pcm_bytes)} < expected {expected_bytes}"
        )
    pcm_slice = pcm_bytes[:expected_bytes]
    endian = "<" if compression == b"sowt" else ">"
    samples = unpack_pcm(
        pcm_slice,
        bits=bits,
        is_float=False,
        endian=endian,
        unsigned_8bit=False,
    )

    return AiffData(
        form_type=form_type,
        channels=channels,
        num_frames=num_frames,
        bits=bits,
        rate=rate,
        compression=compression,
        comp_name=comp_name,
        ssnd_offset=ssnd_offset,
        ssnd_block_size=ssnd_block_size,
        pcm_bytes=pcm_slice,
        samples=samples,
        chunk_ids=chunk_ids,
    )
