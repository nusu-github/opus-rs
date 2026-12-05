"""Minimal valid PNG, baseline DCT JPEG, and GIF89a generators, parsers, and adversarial images.

Pure Python 3.12 standard library only.
Matches PNG (ISO/IEC 15948), JPEG (ITU-T T.81), GIF89a, and xiph/opus-tools/src/picture.c.
"""

from __future__ import annotations

import struct
import zlib
from dataclasses import dataclass

PNG_SIGNATURE: bytes = b"\x89PNG\r\n\x1a\n"


def _png_chunk(chunk_type: bytes, data: bytes) -> bytes:
    if len(chunk_type) != 4:
        raise ValueError(f"PNG chunk type must be 4 bytes, got {chunk_type!r}")
    crc = zlib.crc32(chunk_type + data) & 0xFFFFFFFF
    return struct.pack(">I", len(data)) + chunk_type + data + struct.pack(">I", crc)


def make_png(
    width: int,
    height: int,
    *,
    color_type: int = 2,
    bit_depth: int = 8,
    palette_colors: int = 16,
) -> bytes:
    """Generate a valid PNG image (color_type: 0=Gray, 2=RGB, 3=PLTE, 6=RGBA)."""
    if width < 1 or height < 1:
        raise ValueError(f"PNG dimensions must be >= 1, got {width}x{height}")
    if bit_depth != 8:
        raise ValueError(f"make_png supports bit_depth=8, got {bit_depth}")
    if color_type not in (0, 2, 3, 6):
        raise ValueError(f"Unsupported PNG color_type: {color_type}")

    ihdr = struct.pack(">IIBBBBB", width, height, bit_depth, color_type, 0, 0, 0)
    chunks = [PNG_SIGNATURE, _png_chunk(b"IHDR", ihdr)]

    if color_type == 3:
        if palette_colors < 1 or palette_colors > 256:
            raise ValueError(
                f"palette_colors must be in 1..256, got {palette_colors}"
            )
        plte = bytearray()
        for i in range(palette_colors):
            plte.extend(((i * 17) & 0xFF, (i * 53) & 0xFF, (i * 97) & 0xFF))
        chunks.append(_png_chunk(b"PLTE", bytes(plte)))

    raw_rows = bytearray()
    for y in range(height):
        raw_rows.append(0)  # Filter type 0 (None)
        if color_type == 0:
            raw_rows.extend(((x + y) & 0xFF) for x in range(width))
        elif color_type == 2:
            for x in range(width):
                raw_rows.extend((x & 0xFF, y & 0xFF, ((x + y) >> 1) & 0xFF))
        elif color_type == 3:
            raw_rows.extend(((x + y) % palette_colors) for x in range(width))
        elif color_type == 6:
            for x in range(width):
                raw_rows.extend((x & 0xFF, y & 0xFF, 0x80, 0xFF))

    idat = zlib.compress(bytes(raw_rows), level=6)
    chunks.append(_png_chunk(b"IDAT", idat))
    chunks.append(_png_chunk(b"IEND", b""))
    return b"".join(chunks)


def make_png_32x32(color_type: int = 2) -> bytes:
    """Generate a valid 32x32 PNG (valid FLAC/Opus picture type 1 icon)."""
    return make_png(32, 32, color_type=color_type)


def make_png_64x64(color_type: int = 2) -> bytes:
    """Generate a valid 64x64 PNG."""
    return make_png(64, 64, color_type=color_type)


def make_jpeg(width: int = 64, height: int = 64, components: int = 3) -> bytes:
    """Generate a minimal real decodable baseline sequential DCT JPEG (SOI/APP0/DQT/SOF0/DHT/SOS/EOI)."""
    if width < 1 or width > 65535 or height < 1 or height > 65535:
        raise ValueError(f"JPEG dimensions out of range: {width}x{height}")
    if components not in (1, 3):
        raise ValueError(f"JPEG components must be 1 (Gray) or 3 (YCbCr), got {components}")

    parts: list[bytes] = []
    # SOI
    parts.append(b"\xff\xd8")
    # APP0 (JFIF 1.01)
    app0_body = b"JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00"
    parts.append(b"\xff\xe0" + struct.pack(">H", len(app0_body) + 2) + app0_body)
    # DQT (8-bit table 0, all 0x10)
    dqt_body = bytes([0x00]) + (b"\x10" * 64)
    parts.append(b"\xff\xdb" + struct.pack(">H", len(dqt_body) + 2) + dqt_body)
    # SOF0 (Baseline DCT)
    sof_body = bytearray(struct.pack(">BHHB", 8, height, width, components))
    for i in range(components):
        sof_body.extend((i + 1, 0x11, 0x00))
    parts.append(b"\xff\xc0" + struct.pack(">H", len(sof_body) + 2) + bytes(sof_body))
    # DHT (DC table 0x00: 1-bit code 0 -> diff 0; AC table 0x10: 1-bit code 0 -> EOB)
    dc_table = bytes([0x00, 1]) + (b"\x00" * 15) + bytes([0x00])
    ac_table = bytes([0x10, 1]) + (b"\x00" * 15) + bytes([0x00])
    dht_body = dc_table + ac_table
    parts.append(b"\xff\xc4" + struct.pack(">H", len(dht_body) + 2) + dht_body)
    # SOS
    sos_body = bytearray([components])
    for i in range(components):
        sos_body.extend((i + 1, 0x00))
    sos_body.extend((0x00, 0x3F, 0x00))  # Ss=0, Se=63, AhAl=0
    parts.append(b"\xff\xda" + struct.pack(">H", len(sos_body) + 2) + bytes(sos_body))

    # Entropy-coded scan: each 8x8 block is 2 zero bits (DC=0, AC=EOB)
    mcu_w = (width + 7) // 8
    mcu_h = (height + 7) // 8
    total_bits = 2 * mcu_w * mcu_h * components
    full_bytes = total_bits // 8
    rem_bits = total_bits % 8
    scan = bytearray(full_bytes)
    if rem_bits:
        # Top `rem_bits` bits are 0, bottom `8 - rem_bits` pad bits are 1 (never 0xFF)
        scan.append((1 << (8 - rem_bits)) - 1)
    parts.append(bytes(scan))

    # EOI
    parts.append(b"\xff\xd9")
    return b"".join(parts)


def make_gif(width: int = 32, height: int = 32) -> bytes:
    """Generate a minimal valid decodable GIF89a image (2-color Global Color Table)."""
    if width < 1 or width > 65535 or height < 1 or height > 65535:
        raise ValueError(f"GIF dimensions out of range: {width}x{height}")

    # Header + Logical Screen Descriptor: GCT flag=1, color res=7, sort=0, size=0 (2 colors)
    header = b"GIF89a" + struct.pack("<HHBBB", width, height, 0xF0, 0, 0)
    # Global Color Table (2 RGB entries)
    gct = bytes((0x20, 0x40, 0x80, 0xE0, 0xE0, 0xE0))
    # Image Descriptor (left=0, top=0, w, h, packed=0)
    img_desc = b"\x2c" + struct.pack("<HHHHB", 0, 0, width, height, 0)

    # Valid LZW bitstream with min_code_size=2 (clear=4, EOI=5, width stays 3 bits via periodic clear)
    min_code_size = 2
    clear_code = 4
    eoi_code = 5
    bits = 0
    bit_count = 0
    lzw_bytes = bytearray()

    def push_code(code: int, code_bits: int = 3) -> None:
        nonlocal bits, bit_count
        bits |= (code & ((1 << code_bits) - 1)) << bit_count
        bit_count += code_bits
        while bit_count >= 8:
            lzw_bytes.append(bits & 0xFF)
            bits >>= 8
            bit_count -= 8

    push_code(clear_code)
    total_pixels = width * height
    since_clear = 0
    for i in range(total_pixels):
        push_code(i & 1)
        since_clear += 1
        # Reset dictionary before code table reaches 8 (keeps code width fixed at 3 bits)
        if since_clear >= 2 and i + 1 < total_pixels:
            push_code(clear_code)
            since_clear = 0
    push_code(eoi_code)
    if bit_count > 0:
        lzw_bytes.append(bits & 0xFF)

    # Split into <=255-byte GIF data sub-blocks + 0x00 block terminator
    sub_blocks = bytearray([min_code_size])
    pos = 0
    while pos < len(lzw_bytes):
        chunk = lzw_bytes[pos : pos + 255]
        sub_blocks.append(len(chunk))
        sub_blocks.extend(chunk)
        pos += len(chunk)
    sub_blocks.append(0x00)

    return header + gct + img_desc + bytes(sub_blocks) + b"\x3b"


@dataclass(frozen=True)
class PngInfo:
    width: int
    height: int
    bit_depth: int
    color_type: int
    depth: int
    colors: int
    has_palette: bool


@dataclass(frozen=True)
class JpegInfo:
    width: int
    height: int
    components: int
    depth: int
    colors: int


@dataclass(frozen=True)
class GifInfo:
    width: int
    height: int
    depth: int
    colors: int


def parse_png_info(data: bytes) -> PngInfo:
    """Strictly parse PNG signature, IHDR, optional PLTE, IEND, and verify every chunk CRC32."""
    if len(data) < 33 or data[0:8] != PNG_SIGNATURE:
        raise ValueError("Invalid PNG signature or truncated file")

    pos = 8
    n = len(data)
    ihdr_parsed = False
    iend_seen = False
    width = height = bit_depth = color_type = 0
    has_palette = False
    palette_entries = 0

    while pos < n:
        if pos + 12 > n:
            raise ValueError(f"Truncated PNG chunk at offset {pos}")
        clen = struct.unpack(">I", data[pos : pos + 4])[0]
        ctype = data[pos + 4 : pos + 8]
        pos += 8
        if pos + clen + 4 > n:
            raise ValueError(f"Truncated PNG chunk {ctype!r} payload/CRC")
        payload = data[pos : pos + clen]
        stored_crc = struct.unpack(">I", data[pos + clen : pos + clen + 4])[0]
        calc_crc = zlib.crc32(ctype + payload) & 0xFFFFFFFF
        if stored_crc != calc_crc:
            raise ValueError(
                f"PNG chunk {ctype!r} CRC mismatch: stored=0x{stored_crc:08x}, calc=0x{calc_crc:08x}"
            )
        pos += clen + 4

        if ctype == b"IHDR":
            if clen != 13:
                raise ValueError(f"Invalid PNG IHDR length: {clen}")
            width, height, bit_depth, color_type, comp, filt, interlace = struct.unpack(
                ">IIBBBBB", payload
            )
            if width == 0 or height == 0:
                raise ValueError(f"Invalid PNG dimensions: {width}x{height}")
            if comp != 0 or filt != 0 or interlace not in (0, 1):
                raise ValueError("Invalid PNG IHDR compression/filter/interlace byte")
            ihdr_parsed = True
        elif ctype == b"PLTE":
            if clen == 0 or (clen % 3) != 0:
                raise ValueError(f"Invalid PNG PLTE length: {clen}")
            has_palette = True
            palette_entries = clen // 3
        elif ctype == b"IEND":
            iend_seen = True
            break

    if not ihdr_parsed:
        raise ValueError("PNG missing IHDR chunk")
    if not iend_seen:
        raise ValueError("PNG missing IEND chunk")

    if color_type == 0:
        depth = bit_depth
        colors = 0
    elif color_type == 2:
        depth = bit_depth * 3
        colors = 0
    elif color_type == 3:
        if not has_palette:
            raise ValueError("Indexed PNG (color_type=3) missing PLTE chunk")
        depth = 24
        colors = palette_entries
    elif color_type == 4:
        depth = bit_depth * 2
        colors = 0
    elif color_type == 6:
        depth = bit_depth * 4
        colors = 0
    else:
        raise ValueError(f"Invalid PNG color_type: {color_type}")

    return PngInfo(
        width=width,
        height=height,
        bit_depth=bit_depth,
        color_type=color_type,
        depth=depth,
        colors=colors,
        has_palette=has_palette,
    )


def parse_jpeg_info(data: bytes) -> JpegInfo:
    """Parse JPEG markers to SOF0..SOF15 and verify EOI marker is present."""
    if len(data) < 4 or data[0:2] != b"\xff\xd8":
        raise ValueError("Invalid JPEG SOI marker")

    pos = 2
    n = len(data)
    width = height = components = precision = 0
    sof_found = False
    eoi_found = False

    while pos < n:
        if data[pos] != 0xFF:
            raise ValueError(f"Expected JPEG marker 0xFF at offset {pos}")
        while pos < n and data[pos] == 0xFF:
            pos += 1
        if pos >= n:
            raise ValueError("Truncated JPEG marker")
        marker = data[pos]
        pos += 1

        if marker == 0xD9:  # EOI
            eoi_found = True
            break
        if marker in (0x01, 0xD0, 0xD1, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7):
            continue

        if pos + 2 > n:
            raise ValueError(f"Truncated JPEG segment length for marker 0xFF{marker:02X}")
        seg_len = struct.unpack(">H", data[pos : pos + 2])[0]
        if seg_len < 2 or pos + seg_len > n:
            raise ValueError(
                f"Truncated JPEG segment for marker 0xFF{marker:02X}: len={seg_len}"
            )
        seg = data[pos + 2 : pos + seg_len]
        pos += seg_len

        if marker in (0xC0, 0xC1, 0xC2, 0xC3, 0xC5, 0xC6, 0xC7, 0xC9, 0xCA, 0xCB, 0xCD, 0xCE, 0xCF):
            if len(seg) < 6:
                raise ValueError("Truncated JPEG SOF segment")
            precision, height, width, components = struct.unpack(">BHHB", seg[0:6])
            if width == 0 or height == 0 or components == 0:
                raise ValueError("Invalid JPEG SOF dimensions/components")
            sof_found = True
        elif marker == 0xDA:  # SOS -> scan until EOI (FF D9)
            idx = pos
            while idx + 1 < n:
                if data[idx] == 0xFF and data[idx + 1] != 0x00:
                    if data[idx + 1] == 0xD9:
                        eoi_found = True
                        pos = idx + 2
                        break
                    if 0xD0 <= data[idx + 1] <= 0xD7:
                        idx += 2
                        continue
                    pos = idx
                    break
                idx += 1
            if eoi_found:
                break

    if not sof_found:
        raise ValueError("JPEG missing SOF marker")
    if not eoi_found:
        raise ValueError("JPEG missing EOI marker")

    return JpegInfo(
        width=width,
        height=height,
        components=components,
        depth=precision * components,
        colors=0,
    )


def parse_gif_info(data: bytes) -> GifInfo:
    """Parse minimal GIF87a/GIF89a header dimensions and color count."""
    if len(data) < 14 or data[0:6] not in (b"GIF87a", b"GIF89a"):
        raise ValueError("Invalid GIF header")
    width, height, packed = struct.unpack("<HHB", data[6:11])
    if width == 0 or height == 0:
        raise ValueError(f"Invalid GIF dimensions: {width}x{height}")
    colors = (1 << ((packed & 0x07) + 1)) if (packed & 0x80) else 0
    return GifInfo(width=width, height=height, depth=24, colors=colors)


# --- Adversarial Image Builders ---


def make_png_bad_crc(width: int = 32, height: int = 32) -> bytes:
    """Build a PNG with a corrupted IHDR CRC32."""
    buf = bytearray(make_png(width, height))
    # IHDR CRC is at bytes 29..33 (8B sig + 4B len + 4B 'IHDR' + 13B payload = 29)
    buf[29] ^= 0xFF
    return bytes(buf)


def make_png_truncated(width: int = 32, height: int = 32) -> bytes:
    """Build a truncated PNG cutting off mid-IHDR/IDAT."""
    raw = make_png(width, height)
    return raw[:24]


def make_jpeg_truncated_sof(width: int = 64, height: int = 64) -> bytes:
    """Build a JPEG truncated inside the SOF0 marker."""
    raw = make_jpeg(width, height)
    sof_idx = raw.find(b"\xff\xc0")
    assert sof_idx != -1
    return raw[: sof_idx + 5]


def make_invalid_image(payload: bytes = b"NOT_AN_IMG") -> bytes:
    """Return arbitrary non-image bytes for negative picture validation tests."""
    return bytes(payload)
