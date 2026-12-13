#!/usr/bin/env python3
"""Convert a binary PPM (P6) from QEMU's `screendump` into a PNG.

QEMU writes PPM, which GitHub cannot preview. This keeps the dump dependency-free
(no ImageMagick on the runner) while producing an artifact a person can open.

Usage:
    tests/boot/ppm_to_png.py build/boot-logs/nova/desktop.ppm desktop.png
"""

from __future__ import annotations

import struct
import sys
import zlib
from pathlib import Path


def read_ppm(path: Path) -> tuple[int, int, bytes]:
    data = path.read_bytes()
    if not data.startswith(b"P6"):
        raise ValueError(f"{path}: not a binary PPM (P6)")

    # Header: magic, width, height, maxval, each separated by whitespace and
    # optionally comments. The raster starts after the single whitespace byte
    # that follows maxval.
    fields: list[bytes] = []
    index = 2
    while len(fields) < 3:
        while index < len(data) and data[index : index + 1].isspace():
            index += 1
        if data[index : index + 1] == b"#":
            while index < len(data) and data[index : index + 1] not in (b"\n", b"\r"):
                index += 1
            continue
        start = index
        while index < len(data) and not data[index : index + 1].isspace():
            index += 1
        fields.append(data[start:index])
    index += 1

    width, height, maxval = (int(field) for field in fields)
    if maxval != 255:
        raise ValueError(f"{path}: only 8-bit PPM is supported (maxval={maxval})")

    expected = width * height * 3
    raster = data[index : index + expected]
    if len(raster) != expected:
        raise ValueError(f"{path}: truncated raster ({len(raster)} of {expected} bytes)")
    return width, height, raster


def png_chunk(kind: bytes, payload: bytes) -> bytes:
    return (
        struct.pack(">I", len(payload))
        + kind
        + payload
        + struct.pack(">I", zlib.crc32(kind + payload) & 0xFFFFFFFF)
    )


def write_png(path: Path, width: int, height: int, rgb: bytes) -> None:
    stride = width * 3
    rows = b"".join(b"\x00" + rgb[y * stride : (y + 1) * stride] for y in range(height))
    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    png = (
        b"\x89PNG\r\n\x1a\n"
        + png_chunk(b"IHDR", header)
        + png_chunk(b"IDAT", zlib.compress(rows, 9))
        + png_chunk(b"IEND", b"")
    )
    path.write_bytes(png)


def main() -> int:
    if len(sys.argv) != 3:
        print(__doc__.strip(), file=sys.stderr)
        return 2
    source, target = Path(sys.argv[1]), Path(sys.argv[2])
    width, height, rgb = read_ppm(source)
    write_png(target, width, height, rgb)
    print(f"{source} -> {target} ({width}x{height}, {target.stat().st_size} bytes)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
