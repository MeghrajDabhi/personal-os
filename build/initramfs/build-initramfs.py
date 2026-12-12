#!/usr/bin/env python3
"""Build the Personal OS initramfs (newc cpio).

The initramfs contains exactly one executable and the early device nodes it
needs: /init, a statically linked Rust binary (crates/initramfs). Nothing else
is required because the real root filesystem is mounted by that binary.

Usage:
    build/initramfs/build-initramfs.py --init target/x86_64-unknown-linux-musl/release/personalos-initramfs \
                                      --output build/artifacts/initramfs.img

Output is gzip-compressed (the Linux kernel accepts both raw and gzip-compressed
initial ramdisks).
"""

from __future__ import annotations

import argparse
import gzip
import os
import stat
import struct
import sys

CPIO_MAGIC = b"070701"
CPIO_TRAILER = "TRAILER!!!"

# (path, mode, uid, gid, rdev_major, rdev_minor, data, kind)
# kind: "file" | "dir" | "char"
Entry = tuple


def _padded(data: bytes) -> bytes:
    return data + b"\0" * ((4 - len(data) % 4) % 4)


_ino = 0


def _entry(path: str, mode: int, data: bytes = b"", *, uid=0, gid=0,
           nlink=1, major=0, minor=0) -> bytes:
    global _ino
    _ino += 1
    # In newc archives the name field is the full path relative to the root,
    # including its directory components ("dev/console", not "console").
    name = path
    header = struct.pack(
        "<6s" + "8s" * 13,
        CPIO_MAGIC,
        *(
            b"%08X" % value
            for value in (
                _ino,               # ino
                mode,
                uid,
                gid,
                nlink,
                0,                  # mtime
                len(data),          # filesize
                major,              # devmajor
                minor,              # devminor
                major,              # rdevmajor
                minor,              # rdevminor
                len(name) + 1,      # namesize (includes the NUL)
                0,                  # check
            )
        ),
    )
    assert len(header) == 110, f"newc header must be 110 bytes, got {len(header)}"
    header += name.encode() + b"\0"
    header += b"\0" * ((4 - len(header) % 4) % 4)
    return header + _padded(data)


def build(init_binary: str) -> bytes:
    with open(init_binary, "rb") as fh:
        init_data = fh.read()

    if init_data[:4] != b"\x7fELF":
        sys.exit(f"error: {init_binary} is not an ELF binary")
    if init_data[4] != 2:
        sys.exit(f"error: {init_binary} is not a 64-bit ELF binary")
    if init_data[5] != 1:
        sys.exit(f"error: {init_binary} is not little-endian")

    entries: list[bytes] = []
    # Directories first.
    for path, mode in (
        (".", 0o040755),
        ("dev", 0o040755),
        ("proc", 0o040755),
        ("sys", 0o040755),
        ("run", 0o040755),
        ("mnt", 0o040755),
    ):
        entries.append(_entry(path, mode))
    # Device nodes required before devtmpfs exists.
    entries.append(_entry("dev/console", stat.S_IFCHR | 0o600, major=5, minor=1))
    entries.append(_entry("dev/null", stat.S_IFCHR | 0o666, major=1, minor=3))
    entries.append(_entry("dev/tty", stat.S_IFCHR | 0o666, major=5, minor=0))
    # The init binary itself.
    entries.append(_entry("init", 0o100755, init_data))
    entries.append(_entry(CPIO_TRAILER, 0))

    return b"".join(entries)


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--init", required=True, help="statically linked init binary")
    ap.add_argument("--output", required=True)
    ap.add_argument("--no-gzip", action="store_true")
    args = ap.parse_args()

    blob = build(args.init)
    os.makedirs(os.path.dirname(os.path.abspath(args.output)), exist_ok=True)
    payload = blob if args.no_gzip else gzip.compress(blob, compresslevel=9, mtime=0)
    with open(args.output, "wb") as fh:
        fh.write(payload)

    size = os.path.getsize(args.output)
    print(f"[initramfs] wrote {args.output} ({size} bytes, init={os.path.basename(args.init)})")


if __name__ == "__main__":
    main()
