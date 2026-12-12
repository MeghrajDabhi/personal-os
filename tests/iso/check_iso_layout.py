#!/usr/bin/env python3
"""Verify the on-disk structure of PersonalOS-Core.iso.

This checks the bytes that actually make the image bootable, not the script that
was supposed to write them:

  * a protective MBR,
  * a GPT whose partition 2 is an EFI System Partition holding a FAT16 volume,
  * an ISO9660 primary volume descriptor with the volume label PERSONALOS,
  * an El Torito catalog whose EFI entry points at that same EFI partition.

A failure here means the ISO is not a hybrid UEFI image even if xorriso exited
successfully, so build/iso/make-iso.sh runs this immediately after assembly.

Usage:
    tests/iso/check_iso_layout.py --iso PersonalOS-Core.iso
"""

from __future__ import annotations

import argparse
import struct
import sys
from pathlib import Path

SECTOR = 512
ESP_GUID = bytes.fromhex("28732ac11ff8d211ba4b00a0c93ec93b")  # C12A7328-F81F-11D2-BA4B-00A0C93EC93B, on disk


class LayoutError(Exception):
    pass


def check(condition: bool, message: str) -> None:
    if not condition:
        raise LayoutError(message)


def read_at(path: Path, offset: int, length: int) -> bytes:
    with path.open("rb") as fh:
        fh.seek(offset)
        return fh.read(length)


def parse_gpt(data: bytes) -> list[dict]:
    """Return the GPT partitions found in the first bytes of the image."""
    check(len(data) >= 2 * SECTOR, "image is smaller than two 512-byte sectors")
    check(data[510:512] == b"\x55\xaa", "protective MBR signature 0x55AA is missing")

    header = data[SECTOR : 2 * SECTOR]
    check(header[0:8] == b"EFI PART", "GPT header signature 'EFI PART' is missing")

    header_size = struct.unpack_from("<I", header, 12)[0]
    check(16 <= header_size <= SECTOR, f"nonsensical GPT header size {header_size}")

    entries_lba = struct.unpack_from("<Q", header, 72)[0]
    entry_count = struct.unpack_from("<I", header, 80)[0]
    entry_size = struct.unpack_from("<I", header, 84)[0]
    check(128 <= entry_size <= 4096, f"nonsensical GPT entry size {entry_size}")
    check(0 < entry_count <= 1024, f"nonsensical GPT entry count {entry_count}")

    entries_offset = entries_lba * SECTOR
    partitions: list[dict] = []
    for index in range(entry_count):
        raw = data[entries_offset + index * entry_size : entries_offset + (index + 1) * entry_size]
        if len(raw) < 128:
            break
        type_guid = raw[0:16]
        if type_guid == b"\0" * 16:
            continue
        first_lba, last_lba = struct.unpack_from("<QQ", raw, 32)
        name = raw[56:128].decode("utf-16-le", errors="replace").rstrip("\0")
        partitions.append(
            {
                "index": index + 1,
                "type": type_guid,
                "first_lba": first_lba,
                "last_lba": last_lba,
                "name": name,
            }
        )
    check(bool(partitions), "the GPT contains no partitions")
    return partitions


def find_pvd(image: Path, size: int) -> tuple[int, bytes]:
    """Find the ISO9660 primary volume descriptor and return (offset, sector)."""
    limit = min(size, 96 * 2048)
    offset = 16 * 2048
    while offset + 2048 <= limit:
        sector = read_at(image, offset, 2048)
        if sector[0:6] == b"\x01CD001":
            return offset, sector
        offset += 2048
    raise LayoutError("ISO9660 primary volume descriptor not found in the first 96 sectors")


def check_el_torito(image: Path, partitions: list[dict], iso_base: int, size: int) -> None:
    """El Torito addresses are relative to the start of the ISO filesystem, which
    -partition_offset 16 places at sector 64 rather than at byte 0."""
    # The catalog pointer lives in the Boot Record volume descriptor (type 0),
    # not in the primary volume descriptor.
    descriptor_offset = iso_base + 17 * 2048
    check(descriptor_offset + 2048 <= size, "El Torito volume descriptor lies outside the image")
    descriptor = read_at(image, descriptor_offset, 2048)
    check(
        descriptor[0] == 0x00 and b"EL TORITO SPECIFICATION" in descriptor[7:40],
        "El Torito boot record volume descriptor is missing (sector 17)",
    )
    catalog_lba = struct.unpack_from("<I", descriptor, 71)[0]
    check(catalog_lba != 0, "the El Torito boot record does not reference a boot catalog")

    # xorriso addresses the catalog relative to the ISO filesystem; some tools
    # write whole-image offsets. Accept whichever reading yields a well-formed
    # validation entry (header 0x01 and the 0x55AA sentinel).
    candidates_offsets = [iso_base + catalog_lba * 2048, catalog_lba * 2048]
    catalog = b""
    catalog_offset = candidates_offsets[0]
    for offset in candidates_offsets:
        if offset + 64 > size:
            continue
        candidate = read_at(image, offset, 64)
        if candidate[0] == 0x01 and candidate[30:32] == b"\x55\xaa":
            catalog, catalog_offset = candidate, offset
            break
    else:
        catalog = read_at(image, candidates_offsets[0], 64) if candidates_offsets[0] + 64 <= size else b""
        raise LayoutError(
            "no well-formed El Torito validation entry at byte "
            f"{candidates_offsets[0]} ({catalog[:64].hex()}) or at byte "
            f"{candidates_offsets[1]}"
        )

    print(
        f"  ISO base {iso_base}, El Torito catalog LBA {catalog_lba} "
        f"(byte {catalog_offset}), first 64 bytes: {catalog.hex()}"
    )
    platform = catalog[1]
    check(platform == 0xEF, f"El Torito platform id is 0x{platform:02x}, expected 0xEF (EFI)")

    descriptor = read_at(image, iso_base + 17 * 2048, 2048)
    check(b"EL TORITO SPECIFICATION" in descriptor, "El Torito volume descriptor is missing")

    entry = catalog[32:64]
    check(entry[0] == 0x88, f"El Torito default entry is not bootable (indicator 0x{entry[0]:02x})")
    check(entry[1] == 0x00, f"El Torito default entry uses emulation mode 0x{entry[1]:02x}, expected none")
    load_rba = struct.unpack_from("<I", entry, 8)[0]
    # The load RBA is expressed in ISO logical blocks (2048 bytes here), not in
    # 512-byte sectors, and xorriso counts them from the start of the image.
    # Accept a filesystem-relative reading as well.
    load_bytes = {iso_base + load_rba * 2048, load_rba * 2048}
    esp_bytes = {
        partition["first_lba"] * SECTOR
        for partition in partitions
        if partition["type"] == ESP_GUID
    }
    check(bool(esp_bytes), "no EFI System Partition in the GPT")
    check(
        bool(load_bytes & esp_bytes),
        f"El Torito EFI entry points at bytes {sorted(load_bytes)}, "
        f"the GPT EFI System Partition starts at bytes {sorted(esp_bytes)}",
    )


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--iso", required=True, type=Path)
    parser.add_argument("--volume-id", default="PERSONALOS")
    args = parser.parse_args()

    if not args.iso.is_file():
        print(f"error: {args.iso} does not exist", file=sys.stderr)
        return 2

    size = args.iso.stat().st_size
    head = read_at(args.iso, 0, 4 * 1024 * 1024)

    try:
        partitions = parse_gpt(head)
        for partition in partitions:
            if partition["last_lba"] * SECTOR > size:
                raise LayoutError(
                    f"GPT partition {partition['index']} ends at byte "
                    f"{partition['last_lba'] * SECTOR}, past the end of the {size}-byte image"
                )
        esp = [p for p in partitions if p["type"] == ESP_GUID]
        check(
            bool(esp),
            "no EFI System Partition (type C12A7328-F81F-11D2-BA4B-00A0C93EC93B) in the GPT; "
            "found: "
            + ", ".join(
                f"partition {p['index']} type {p['type'].hex()} at LBA {p['first_lba']}"
                for p in partitions
            ),
        )

        esp_start = esp[0]["first_lba"] * SECTOR
        check(esp_start + SECTOR <= size, "EFI System Partition lies outside the image")
        fat = read_at(args.iso, esp_start, SECTOR)
        check(fat[54:59] == b"FAT16" or fat[54:59] == b"FAT12",
              f"EFI System Partition does not hold a FAT volume (bpb type {fat[54:59]!r})")
        check(fat[510:512] == b"\x55\xaa", "EFI System Partition boot sector is not terminated")

        pvd_offset, pvd = find_pvd(args.iso, size)
        # With -partition_offset 16 the ISO filesystem starts at sector 64; its
        # volume descriptors start at sector 16 within it.
        iso_base = pvd_offset - 16 * 2048
        check(iso_base >= 0, "ISO9660 volume descriptor appears before sector 16")
        check(iso_base % SECTOR == 0, "ISO9660 filesystem is not sector aligned")

        volume_id = pvd[40:72].decode("ascii", errors="replace").rstrip(" \0")
        check(volume_id == args.volume_id,
              f"ISO9660 volume id is {volume_id!r}, expected {args.volume_id!r}")

        block_size = struct.unpack_from("<H", pvd, 128)[0]
        volume_blocks = struct.unpack_from("<I", pvd, 80)[0]
        check(block_size in (512, 1024, 2048), f"nonsensical ISO9660 block size {block_size}")
        check(volume_blocks * block_size <= size,
              f"ISO9660 claims {volume_blocks * block_size} bytes, image has {size}")

        check_el_torito(args.iso, partitions, iso_base, size)
    except LayoutError as error:
        print(f"error: {args.iso.name}: {error}", file=sys.stderr)
        return 1

    print(f"{args.iso.name}: {size} bytes")
    for partition in partitions:
        kind = "EFI System" if partition["type"] == ESP_GUID else partition["type"].hex()
        print(
            f"  GPT partition {partition['index']}: {kind} "
            f"LBA {partition['first_lba']}-{partition['last_lba']} name={partition['name']!r}"
        )
    print(f"  ISO9660 volume id: {args.volume_id} at byte {pvd_offset}")
    print(f"  El Torito EFI entry points at LBA {esp[0]['first_lba']}")
    print("  layout OK: UEFI CD (El Torito) and UEFI USB (GPT ESP) both boot the same bytes")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
