"""RIFF/WAVE generator, adversarial builders, and strict parser.

Pure Python 3.12 standard library only.
Matches xiph/opus-tools/src/wav_io.c and Microsoft WAVEFORMATEXTENSIBLE specs.
"""

from __future__ import annotations

import struct
from collections.abc import Sequence
from dataclasses import dataclass

from .pcm import pack_pcm, unpack_pcm

WAVE_FORMAT_PCM: int = 0x0001
WAVE_FORMAT_IEEE_FLOAT: int = 0x0003
WAVE_FORMAT_EXTENSIBLE: int = 0xFFFE

KSDATAFORMAT_SUBTYPE_PCM: bytes = bytes.fromhex(
    "0100000000001000800000aa00389b71"
)
KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: bytes = bytes.fromhex(
    "0300000000001000800000aa00389b71"
)

WAV_CHANNEL_MASKS: dict[int, int] = {
    1: 0x00000004,  # FC
    2: 0x00000003,  # FL | FR
    3: 0x00000007,  # FL | FR | FC
    4: 0x00000033,  # FL | FR | BL | BR
    5: 0x00000037,  # FL | FR | FC | BL | BR
    6: 0x0000003F,  # FL | FR | FC | LFE | BL | BR (5.1)
    7: 0x0000070F,  # FL | FR | FC | LFE | BC | SL | SR (6.1)
    8: 0x0000063F,  # FL | FR | FC | LFE | BL | BR | SL | SR (7.1)
}

# Exact xiph/opus-tools wav_permute_matrix (1..8 channels):
#   WAV -> Vorbis gather: vorbis[i] = wav[WAV_PERMUTE_MATRIX[c][i]]
#   Vorbis -> WAV scatter: wav[WAV_PERMUTE_MATRIX[c][i]] = vorbis[i]
WAV_PERMUTE_MATRIX: dict[int, tuple[int, ...]] = {
    1: (0,),
    2: (0, 1),
    3: (0, 2, 1),
    4: (0, 1, 2, 3),
    5: (0, 2, 1, 3, 4),
    6: (0, 2, 1, 4, 5, 3),
    7: (0, 2, 1, 5, 6, 4, 3),
    8: (0, 2, 1, 6, 7, 4, 5, 3),
}


def wav_to_vorbis_channels(channel_lists: Sequence[list[float]]) -> list[list[float]]:
    """Permute per-channel lists from WAV order to Vorbis/Opus order (1..8 ch)."""
    c = len(channel_lists)
    if c not in WAV_PERMUTE_MATRIX:
        raise ValueError(f"WAV channel permutation defined only for 1..8 ch, got {c}")
    perm = WAV_PERMUTE_MATRIX[c]
    return [channel_lists[perm[i]] for i in range(c)]


def vorbis_to_wav_channels(channel_lists: Sequence[list[float]]) -> list[list[float]]:
    """Permute per-channel lists from Vorbis/Opus order to WAV order (1..8 ch)."""
    c = len(channel_lists)
    if c not in WAV_PERMUTE_MATRIX:
        raise ValueError(f"WAV channel permutation defined only for 1..8 ch, got {c}")
    perm = WAV_PERMUTE_MATRIX[c]
    out: list[list[float]] = [[] for _ in range(c)]
    for i in range(c):
        out[perm[i]] = channel_lists[i]
    return out


@dataclass(frozen=True)
class WavData:
    riff_size: int
    fmt_size: int
    format_tag: int
    channels: int
    rate: int
    byte_rate: int
    block_align: int
    bits: int
    is_float: bool
    is_extensible: bool
    valid_bits: int | None
    channel_mask: int | None
    subformat_guid: bytes | None
    data_size: int
    pcm_bytes: bytes
    samples: list[float]
    chunk_ids: list[bytes]

    @property
    def num_frames(self) -> int:
        return len(self.samples) // self.channels if self.channels > 0 else 0


def _build_chunk(chunk_id: bytes, payload: bytes, size_override: int | None = None) -> bytes:
    if len(chunk_id) != 4:
        raise ValueError(f"RIFF chunk_id must be 4 bytes, got {chunk_id!r}")
    declared_size = len(payload) if size_override is None else (size_override & 0xFFFFFFFF)
    pad = b"\x00" if ((len(payload) & 1) and size_override != 0xFFFFFFFF) else b""
    return chunk_id + struct.pack("<I", declared_size) + payload + pad


def make_wav(
    samples: Sequence[float],
    rate: int,
    channels: int,
    bits: int = 16,
    is_float: bool = False,
    extensible: bool | None = None,
    channel_mask: int | None = None,
    extra_chunks: Sequence[tuple[bytes, bytes]] = (),
    riff_size_override: int | None = None,
    data_size_override: int | None = None,
) -> bytes:
    """Build a valid RIFF/WAVE file (8/16/24-bit PCM, 32-bit float, or 40B WAVEFORMATEXTENSIBLE)."""
    if rate <= 0:
        raise ValueError(f"rate must be > 0, got {rate}")
    if channels < 1 or channels > 65535:
        raise ValueError(f"channels must be in 1..65535, got {channels}")
    if is_float and bits != 32:
        raise ValueError(f"IEEE float WAV requires bits=32, got {bits}")
    if not is_float and bits not in (8, 16, 24):
        raise ValueError(f"PCM WAV requires bits in (8, 16, 24), got {bits}")

    use_ext = (3 <= channels <= 8) if extensible is None else bool(extensible)
    bytes_per_sample = bits // 8
    block_align = channels * bytes_per_sample
    byte_rate = rate * block_align

    if use_ext:
        mask = WAV_CHANNEL_MASKS.get(channels, 0) if channel_mask is None else channel_mask
        subformat = (
            KSDATAFORMAT_SUBTYPE_IEEE_FLOAT if is_float else KSDATAFORMAT_SUBTYPE_PCM
        )
        fmt_payload = (
            struct.pack(
                "<HHIIHH",
                WAVE_FORMAT_EXTENSIBLE,
                channels,
                rate,
                byte_rate,
                block_align,
                bits,
            )
            + struct.pack("<HHI", 22, bits, mask & 0xFFFFFFFF)
            + subformat
        )
    else:
        tag = WAVE_FORMAT_IEEE_FLOAT if is_float else WAVE_FORMAT_PCM
        fmt_payload = struct.pack(
            "<HHIIHH",
            tag,
            channels,
            rate,
            byte_rate,
            block_align,
            bits,
        )

    pcm_bytes = pack_pcm(
        samples,
        bits=bits,
        is_float=is_float,
        endian="<",
        unsigned_8bit=True,
    )

    chunks = [b"WAVE", _build_chunk(b"fmt ", fmt_payload)]
    for cid, cdata in extra_chunks:
        chunks.append(_build_chunk(cid, cdata))
    chunks.append(_build_chunk(b"data", pcm_bytes, size_override=data_size_override))

    body = b"".join(chunks)
    riff_size = len(body) if riff_size_override is None else (riff_size_override & 0xFFFFFFFF)
    return b"RIFF" + struct.pack("<I", riff_size) + body


def make_wav_implausible_length(
    samples: Sequence[float],
    rate: int = 48000,
    channels: int = 2,
    bits: int = 16,
    is_float: bool = False,
) -> bytes:
    """Build a piped-style WAV with RIFF and data chunk lengths set to 0xFFFFFFFF."""
    return make_wav(
        samples=samples,
        rate=rate,
        channels=channels,
        bits=bits,
        is_float=is_float,
        riff_size_override=0xFFFFFFFF,
        data_size_override=0xFFFFFFFF,
    )


def make_wav_truncated_fmt(rate: int = 48000, channels: int = 2) -> bytes:
    """Build an adversarial WAV whose fmt chunk declares 16 bytes but ends after 10 bytes."""
    fmt_partial = struct.pack("<HHII", WAVE_FORMAT_PCM, channels, rate, rate * channels * 2)[:10]
    body = b"WAVE" + b"fmt " + struct.pack("<I", 16) + fmt_partial
    return b"RIFF" + struct.pack("<I", 36) + body


def make_wav_truncated_data(
    samples: Sequence[float],
    rate: int = 48000,
    channels: int = 2,
    bits: int = 16,
) -> bytes:
    """Build an adversarial WAV whose data chunk declares 4x size but truncates at 1/4."""
    pcm_bytes = pack_pcm(samples, bits=bits, is_float=False, endian="<", unsigned_8bit=True)
    declared_len = max(16, len(pcm_bytes) * 4)
    actual_slice = pcm_bytes[: max(1, len(pcm_bytes) // 4)]
    bytes_per_sample = bits // 8
    block_align = channels * bytes_per_sample
    fmt_payload = struct.pack(
        "<HHIIHH",
        WAVE_FORMAT_PCM,
        channels,
        rate,
        rate * block_align,
        block_align,
        bits,
    )
    body = b"WAVE" + _build_chunk(b"fmt ", fmt_payload) + b"data" + struct.pack("<I", declared_len) + actual_slice
    return b"RIFF" + struct.pack("<I", len(body)) + body


def make_wav_invalid_format_tag(
    tag: int = 0x0055,
    rate: int = 48000,
    channels: int = 2,
    bits: int = 16,
) -> bytes:
    """Build a well-framed RIFF/WAVE with an unsupported wFormatTag (e.g. 0x0055 MP3, 0x0002 ADPCM)."""
    block_align = channels * (bits // 8)
    fmt_payload = struct.pack(
        "<HHIIHH",
        tag & 0xFFFF,
        channels,
        rate,
        rate * block_align,
        block_align,
        bits,
    )
    dummy_data = b"\x00" * (block_align * 64)
    body = b"WAVE" + _build_chunk(b"fmt ", fmt_payload) + _build_chunk(b"data", dummy_data)
    return b"RIFF" + struct.pack("<I", len(body)) + body


def make_wav_zero_channels(rate: int = 48000, bits: int = 16) -> bytes:
    """Build an adversarial WAV with nChannels == 0."""
    fmt_payload = struct.pack("<HHIIHH", WAVE_FORMAT_PCM, 0, rate, 0, 0, bits)
    body = b"WAVE" + _build_chunk(b"fmt ", fmt_payload) + _build_chunk(b"data", b"\x00" * 64)
    return b"RIFF" + struct.pack("<I", len(body)) + body


def make_wav_bad_magic(magic: bytes = b"NOTW") -> bytes:
    """Build an adversarial buffer with invalid RIFF magic."""
    if len(magic) != 4:
        raise ValueError(f"magic must be 4 bytes, got {magic!r}")
    return magic + struct.pack("<I", 28) + b"WAVE" + b"\x00" * 24


def parse_wav(data: bytes, allow_implausible_size: bool = False) -> WavData:
    """Strictly parse a RIFF/WAVE byte buffer into WavData."""
    if len(data) < 12:
        raise ValueError(f"WAV data too short ({len(data)} bytes < 12)")
    if data[0:4] != b"RIFF":
        raise ValueError(f"Invalid WAV magic: expected b'RIFF', got {data[0:4]!r}")
    riff_size = struct.unpack("<I", data[4:8])[0]
    if data[8:12] != b"WAVE":
        raise ValueError(f"Invalid RIFF form type: expected b'WAVE', got {data[8:12]!r}")

    offset = 12
    total_len = len(data)
    chunk_ids: list[bytes] = []

    fmt_found = False
    fmt_size = 0
    format_tag = 0
    channels = 0
    rate = 0
    byte_rate = 0
    block_align = 0
    bits = 0
    is_float = False
    is_extensible = False
    valid_bits: int | None = None
    channel_mask: int | None = None
    subformat_guid: bytes | None = None

    data_found = False
    data_size = 0
    pcm_bytes = b""

    while offset < total_len:
        if offset + 8 > total_len:
            raise ValueError(f"Truncated RIFF chunk header at offset {offset}")
        cid = data[offset : offset + 4]
        csize = struct.unpack("<I", data[offset + 4 : offset + 8])[0]
        offset += 8
        chunk_ids.append(cid)

        if cid == b"data" and allow_implausible_size and (csize == 0xFFFFFFFF or offset + csize > total_len):
            payload = data[offset:]
            data_found = True
            data_size = csize
            pcm_bytes = payload
            offset = total_len
            break

        if offset + csize > total_len:
            raise ValueError(
                f"Truncated RIFF chunk {cid!r}: declared {csize} bytes, only {total_len - offset} available"
            )
        payload = data[offset : offset + csize]
        offset += csize + (csize & 1)

        if cid == b"fmt ":
            if csize < 16:
                raise ValueError(f"WAV fmt chunk too short: {csize} < 16")
            fmt_found = True
            fmt_size = csize
            (
                format_tag,
                channels,
                rate,
                byte_rate,
                block_align,
                bits,
            ) = struct.unpack("<HHIIHH", payload[0:16])

            if channels == 0:
                raise ValueError("Invalid WAV fmt: channels == 0")
            if rate == 0:
                raise ValueError("Invalid WAV fmt: sample rate == 0")

            if format_tag == WAVE_FORMAT_PCM:
                is_float = False
                is_extensible = False
                if bits not in (8, 16, 24):
                    raise ValueError(f"Unsupported PCM bit depth: {bits}")
            elif format_tag == WAVE_FORMAT_IEEE_FLOAT:
                is_float = True
                is_extensible = False
                if bits != 32:
                    raise ValueError(f"Unsupported IEEE float bit depth: {bits}")
            elif format_tag == WAVE_FORMAT_EXTENSIBLE:
                if csize < 40:
                    raise ValueError(
                        f"WAVEFORMATEXTENSIBLE fmt chunk must be >= 40 bytes, got {csize}"
                    )
                cb_size, valid_bits, channel_mask = struct.unpack("<HHI", payload[16:24])
                if cb_size < 22:
                    raise ValueError(
                        f"WAVEFORMATEXTENSIBLE cbSize must be >= 22, got {cb_size}"
                    )
                subformat_guid = payload[24:40]
                is_extensible = True
                if subformat_guid == KSDATAFORMAT_SUBTYPE_PCM:
                    is_float = False
                    if bits not in (8, 16, 24):
                        raise ValueError(f"Unsupported extensible PCM bit depth: {bits}")
                elif subformat_guid == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT:
                    is_float = True
                    if bits != 32:
                        raise ValueError(
                            f"Unsupported extensible float bit depth: {bits}"
                        )
                else:
                    raise ValueError(
                        f"Unsupported WAVEFORMATEXTENSIBLE SubFormat GUID: {subformat_guid.hex()}"
                    )
            else:
                raise ValueError(f"Unsupported WAV wFormatTag: 0x{format_tag:04x}")

        elif cid == b"data":
            data_found = True
            data_size = csize
            pcm_bytes = payload

    if not fmt_found:
        raise ValueError("WAV file missing required 'fmt ' chunk")
    if not data_found:
        raise ValueError("WAV file missing required 'data' chunk")

    bytes_per_sample = bits // 8
    expected_align = channels * bytes_per_sample
    if block_align != expected_align:
        raise ValueError(
            f"WAV block_align mismatch: header={block_align}, expected={expected_align}"
        )
    if len(pcm_bytes) % block_align != 0:
        raise ValueError(
            f"WAV data byte length {len(pcm_bytes)} not divisible by block_align {block_align}"
        )

    samples = unpack_pcm(
        pcm_bytes,
        bits=bits,
        is_float=is_float,
        endian="<",
        unsigned_8bit=True,
    )

    return WavData(
        riff_size=riff_size,
        fmt_size=fmt_size,
        format_tag=format_tag,
        channels=channels,
        rate=rate,
        byte_rate=byte_rate,
        block_align=block_align,
        bits=bits,
        is_float=is_float,
        is_extensible=is_extensible,
        valid_bits=valid_bits,
        channel_mask=channel_mask,
        subformat_guid=subformat_guid,
        data_size=data_size,
        pcm_bytes=pcm_bytes,
        samples=samples,
        chunk_ids=chunk_ids,
    )
