#!/usr/bin/env python3
"""Automated UEFI boot test for PersonalOS-Core.iso.

Starts QEMU with OVMF firmware, captures the serial console, and asserts that the
guest reached the Personal OS boot marker for the expected boot mode. For the
persistence cycle it boots the same disk three times and checks that the counter
on the persistence partition increments, which proves that writes really survive
a reboot.

This is a real boot test: it distinguishes "the ISO was compiled" from "the ISO
boots".
"""

from __future__ import annotations

import argparse
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

BOOT_MARKER = "PERSONALOS_BOOT_OK"
PERSIST_MARKER = "PERSONALOS_PERSIST_OK"

OVMF_CODE_CANDIDATES = [
    "/usr/share/OVMF/OVMF_CODE_4M.fd",
    "/usr/share/OVMF/OVMF_CODE.fd",
    "/usr/share/edk2/x64/OVMF_CODE.4m.fd",
    "/usr/share/edk2/ovmf/OVMF_CODE.fd",
    "/usr/share/qemu/OVMF.fd",
]
OVMF_VARS_CANDIDATES = [
    "/usr/share/OVMF/OVMF_VARS_4M.fd",
    "/usr/share/OVMF/OVMF_VARS.fd",
    "/usr/share/edk2/x64/OVMF_VARS.4m.fd",
    "/usr/share/edk2/ovmf/OVMF_VARS.fd",
]


def find_first(paths: list[str]) -> str | None:
    for p in paths:
        if os.path.exists(p):
            return p
    return None


def qemu_binary() -> str:
    for name in ("qemu-system-x86_64", "qemu-system-x86_64.exe"):
        found = shutil.which(name)
        if found:
            return found
    sys.exit("error: qemu-system-x86_64 not found")


def accel_args(mode: str) -> list[str]:
    """CI runners expose /dev/kvm without usable nested virtualisation, so the
    caller decides. `auto` keeps local runs fast but must never be trusted in
    CI: a dead KVM makes QEMU exit before the guest prints a single byte."""
    if mode == "kvm":
        return ["-accel", "kvm", "-cpu", "host"]
    if mode == "tcg":
        # `-cpu max` is required because the image is built for x86-64-v2 and
        # the default qemu64 model lacks SSE4.2/POPCNT.
        return ["-accel", "tcg", "-cpu", "max"]
    if os.path.exists("/dev/kvm"):
        return ["-accel", "kvm", "-cpu", "host"]
    return ["-accel", "tcg", "-cpu", "max"]


def build_qemu_command(args, serial_path: Path, workdir: Path) -> list[str]:
    code = find_first(OVMF_CODE_CANDIDATES)
    if not code:
        sys.exit("error: OVMF firmware not found (install the 'ovmf' package)")

    cmd = [
        qemu_binary(),
        "-machine", "q35",
        "-m", str(args.memory),
        "-smp", "2",
        "-display", "none",
        "-no-reboot",
        "-serial", f"file:{serial_path}",
    ]
    cmd += accel_args(args.accel)
    if args.vga:
        cmd += ["-vga", args.vga]

    if args.screendump:
        # The display is disabled, but QEMU still owns a graphical console. The
        # HMP monitor is how the test asks it for a PPM after the markers appear.
        monitor = workdir / "monitor.sock"
        cmd += ["-monitor", f"unix:{monitor},server,nowait"]

    vars_src = find_first(OVMF_VARS_CANDIDATES)
    if vars_src:
        vars_copy = workdir / "OVMF_VARS.fd"
        shutil.copyfile(vars_src, vars_copy)
        cmd += [
            "-drive", f"if=pflash,format=raw,unit=0,readonly=on,file={code}",
            "-drive", f"if=pflash,format=raw,unit=1,file={vars_copy}",
        ]
    else:
        cmd += ["-bios", code]

    if args.usb:
        cmd += [
            "-drive", f"if=none,id=usbstick,format=raw,file={args.iso}",
            "-device", "qemu-xhci,id=xhci",
            "-device", "usb-storage,drive=usbstick,bus=xhci.0",
        ]
    else:
        cmd += ["-drive", f"file={args.iso},format=raw,media=cdrom,readonly=on"]

    if args.persist_image:
        cmd += ["-drive", f"file={args.persist_image},format=raw,if=virtio"]

    return cmd


def wait_for_markers(
    serial_path: Path,
    markers: list[str],
    timeout: float,
    proc,
    ready_pattern: str | None = None,
) -> str:
    """Block until every marker has been printed.

    Returning on the first marker used to kill QEMU before later services could
    log anything, which made the graphical markers unobservable. An optional
    regex can delay termination until a marker's value is complete too (for
    example `PERSONALOS_PERSIST_OK count=<digits>`).
    """
    deadline = time.time() + timeout
    text = ""
    while time.time() < deadline:
        if serial_path.exists():
            text = serial_path.read_text(errors="replace")
            markers_present = all(marker in text for marker in markers)
            pattern_ready = ready_pattern is None or re.search(ready_pattern, text)
            if markers_present and pattern_ready:
                return text
        if proc.poll() is not None:
            # QEMU exited on its own (e.g. reboot); read what we have.
            break
        time.sleep(2)
    if serial_path.exists():
        text = serial_path.read_text(errors="replace")
    return text


def request_screendump(workdir: Path, target: Path, timeout: float = 20) -> bool:
    """Ask QEMU's HMP monitor for a PPM of the guest screen.

    This is the only way to prove "a desktop is visible" from a headless CI
    runner: serial output proves the compositor started, the dump proves it drew
    something.
    """
    monitor = workdir / "monitor.sock"
    deadline = time.time() + timeout
    while time.time() < deadline and not monitor.exists():
        time.sleep(0.2)
    if not monitor.exists():
        print(f"[boot] screendump: monitor socket {monitor} never appeared", flush=True)
        return False

    target.parent.mkdir(parents=True, exist_ok=True)
    try:
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
            sock.settimeout(5)
            sock.connect(str(monitor))
            sock.sendall(f"screendump {target}\n".encode())
            try:
                sock.recv(4096)
            except socket.timeout:
                pass
    except OSError as error:
        print(f"[boot] screendump: {error}", flush=True)
        return False

    deadline = time.time() + timeout
    while time.time() < deadline:
        if target.exists() and target.stat().st_size > 0:
            print(f"[boot] screendump: {target} ({target.stat().st_size} bytes)", flush=True)
            return True
        time.sleep(0.5)
    print(f"[boot] screendump: {target} was not written", flush=True)
    return False


def boot_once(args, expected_mode: str, timeout: float) -> str:
    workdir = Path(tempfile.mkdtemp(prefix="pos-boot-"))
    if args.log_dir:
        workdir = Path(args.log_dir)
        workdir.mkdir(parents=True, exist_ok=True)
    serial = workdir / f"serial-{expected_mode}{'-usb' if args.usb else ''}.log"
    qemu_log = workdir / f"qemu-{expected_mode}{'-usb' if args.usb else ''}.log"
    cmd = build_qemu_command(args, serial, workdir)
    print(f"[boot] {' '.join(cmd)}", flush=True)

    required = [BOOT_MARKER, *args.extra_marker]
    ready_pattern = None
    if args.expect_persist_count is not None:
        # The boot marker prints PERSONALOS_BOOT_OK before it updates the
        # counter and syncs the persistence partition. Without waiting for the
        # persist marker too, the harness killed QEMU in that gap on boot 3 and
        # reported a missing counter that the guest was still writing.
        required.append(PERSIST_MARKER)
        ready_pattern = re.escape(PERSIST_MARKER) + r" count=\d+"
    with qemu_log.open("wb") as errors:
        proc = subprocess.Popen(cmd, stdout=errors, stderr=subprocess.STDOUT)
        text = ""
        try:
            text = wait_for_markers(serial, required, timeout, proc, ready_pattern)
            if args.screendump and all(marker in text for marker in required):
                request_screendump(workdir, Path(args.screendump))
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=15)
                except subprocess.TimeoutExpired:
                    proc.kill()

    qemu_tail = ""
    if qemu_log.exists():
        qemu_tail = "\n".join(
            qemu_log.read_text(errors="replace").splitlines()[-30:]
        )

    missing = [marker for marker in required if marker not in text]
    if missing:
        tail = "\n".join(text.splitlines()[-80:])
        sys.exit(
            f"error: guest missing markers {missing} within {timeout}s\n"
            f"--- serial tail ---\n{tail}\n"
            f"--- qemu output ---\n{qemu_tail}\n--------------------"
        )

    print("[boot] all markers present:", ", ".join(required), flush=True)
    for line in text.splitlines()[-40:]:
        print(f"[serial] {line}", flush=True)

    match = re.search(re.escape(BOOT_MARKER) + r" mode=(\w+)", text)
    found_mode = match.group(1) if match else "unknown"
    if found_mode != expected_mode:
        sys.exit(f"error: boot mode is {found_mode}, expected {expected_mode}")

    print(f"[boot] reached {BOOT_MARKER} mode={found_mode}", flush=True)
    return text


def persist_count(text: str) -> int | None:
    match = re.search(re.escape(PERSIST_MARKER) + r" count=(\d+)", text)
    return int(match.group(1)) if match else None


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--iso", required=True)
    ap.add_argument("--mode", required=True, choices=["normal", "persistent", "fresh"])
    ap.add_argument("--usb", action="store_true", help="boot as a USB mass-storage device instead of a CD-ROM")
    ap.add_argument("--persist-image")
    ap.add_argument("--expect-persist-count", type=int)
    ap.add_argument(
        "--extra-marker",
        action="append",
        default=[],
        help="additional string that must appear on the serial console",
    )
    ap.add_argument(
        "--accel",
        choices=["auto", "kvm", "tcg"],
        default="auto",
        help="virtualisation backend; CI must use tcg",
    )
    ap.add_argument("--vga", default=None, help="QEMU -vga model (e.g. std)")
    ap.add_argument(
        "--memory",
        type=int,
        default=2048,
        help="guest RAM in MiB; the graphical image needs more than the console one",
    )
    ap.add_argument(
        "--screendump",
        default=None,
        help="after all markers appear, save a PPM of the guest screen here",
    )
    ap.add_argument(
        "--log-dir",
        default=None,
        help="keep serial and QEMU logs in this directory",
    )
    ap.add_argument(
        "--expect-no-persist",
        action="store_true",
        help="assert that the guest did not write to a persistence partition",
    )
    ap.add_argument("--timeout", type=float, default=300)
    args = ap.parse_args()

    if not os.path.exists(args.iso):
        sys.exit(f"error: ISO not found: {args.iso}")

    text = boot_once(args, args.mode, args.timeout)

    if args.expect_no_persist and PERSIST_MARKER in text:
        sys.exit("error: guest used a persistence partition although the mode must ignore it")

    if args.expect_persist_count is not None:
        count = persist_count(text)
        if count != args.expect_persist_count:
            sys.exit(
                f"error: persistence counter is {count}, expected {args.expect_persist_count}"
            )
        print(f"[boot] persistence counter = {count}", flush=True)

    print("[boot] PASS", flush=True)


if __name__ == "__main__":
    main()
