#!/usr/bin/env python3
"""Exercise build/iso/make-iso.sh end to end with placeholder payloads.

The real ISO build happens after Buildroot has compiled a kernel and a systemd
root filesystem, roughly an hour into CI. If the xorriso invocation or the boot
menu substitution were wrong, that whole build would be wasted. This test runs
the same script against tiny placeholder files in seconds and verifies the
resulting image with tests/iso/check_iso_layout.py.

It does not claim the real image boots; the QEMU tests do that. It claims the
assembly step is correct before the expensive work starts.

Usage:
    python3 tests/iso/smoke_make_iso.py
"""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent.parent
MAKE_ISO = REPO / "build" / "iso" / "make-iso.sh"
CHECK = REPO / "tests" / "iso" / "check_iso_layout.py"

REQUIRED = ("xorriso", "mkfs.vfat", "mcopy", "mmd", "sha256sum")


def main() -> int:
    missing = [tool for tool in REQUIRED if shutil.which(tool) is None]
    if missing:
        print(f"error: missing tools for the ISO smoke test: {', '.join(missing)}", file=sys.stderr)
        return 2

    work = Path(tempfile.mkdtemp(prefix="pos-iso-smoke-"))
    binaries = work / "images"
    (binaries / "efi-part" / "EFI" / "BOOT").mkdir(parents=True)

    # Placeholder payloads: the script only copies and measures them.
    (binaries / "bzImage").write_bytes(b"MZ" + bytes(8192))
    (binaries / "rootfs.squashfs").write_bytes(bytes(64 * 1024))
    (binaries / "efi-part" / "EFI" / "BOOT" / "bootx64.efi").write_bytes(b"EFI" + bytes(4096))
    initramfs = work / "initramfs.img"
    initramfs.write_bytes(b"\x1f\x8b" + bytes(2048))

    def run(mode: str, name: str) -> Path:
        env = dict(os.environ)
        env["PERSONALOS_BOOT_MODE"] = mode
        env["PERSONALOS_ISO_NAME"] = name
        env["PERSONALOS_INITRAMFS"] = str(initramfs)
        subprocess.run(["sh", str(MAKE_ISO), str(binaries), str(REPO)], check=True, env=env)
        iso = binaries / name
        if not iso.is_file():
            raise SystemExit(f"error: {name} was not produced")
        return iso

    iso = run("normal", "smoke.iso")
    for report in ("-report_system_area", "-report_el_torito"):
        subprocess.run(["xorriso", "-indev", str(iso), report, "plain"], check=False)
    subprocess.run([sys.executable, str(CHECK), "--iso", str(iso)], check=True)

    # The derived-ISO mechanism the boot tests rely on: only the default entry
    # changes, and the substitution must actually happen.
    derived = run("persistent", "smoke-persistent.iso")
    subprocess.run([sys.executable, str(CHECK), "--iso", str(derived)], check=True)

    print("ISO assembly smoke test passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
