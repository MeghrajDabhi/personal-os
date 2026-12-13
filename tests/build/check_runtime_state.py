#!/usr/bin/env python3
"""Guard the runtime state that lives under /run.

Two real boot failures motivated this check:

* `personalos-broker.service` used `RuntimeDirectory=personalos`. systemd
  deletes a runtime directory recursively whenever the unit stops and restarts,
  and the broker restarts on failure. That deleted `/run/personalos/boot.json`
  written by the initramfs, so the boot test saw
  `PERSONALOS_BOOT_OK mode=unknown`.
* The broker's `ReadWritePaths=` listed `/run/media`, which did not exist. The
  sandbox then failed with status 226/NAMESPACE before `ExecStart`.

Both are cheap to detect statically.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path("build/buildroot-external/board")
TMPFILES = ROOT / "personalos/rootfs-overlay/usr/lib/tmpfiles.d/personalos.conf"

# Paths composed by the initramfs or by mounts that services depend on.
PROTECTED = {
    "/run/personalos": "initramfs boot state, persistence and boot-media mounts",
    "/run/nova": "the AI bearer token and the session's Wayland socket",
}

# Directories a sandboxed unit expects to exist at start.
REQUIRED = {"/run/personalos", "/run/media", "/run/nova"}


def unit_files() -> list[Path]:
    return sorted(ROOT.rglob("*.service"))


def runtime_directories(unit: Path) -> list[str]:
    values: list[str] = []
    for line in unit.read_text().splitlines():
        line = line.strip()
        if line.startswith("RuntimeDirectory="):
            values.extend(part for part in line.split("=", 1)[1].split() if part)
    return [value if value.startswith("/") else f"/run/{value}" for value in values]


def as_option(value: str) -> str:
    """Render /run/foo the way a unit would spell it: RuntimeDirectory=foo."""
    return value.removeprefix("/run/")


def declared_tmpfiles() -> set[str]:
    if not TMPFILES.is_file():
        return set()
    declared: set[str] = set()
    for line in TMPFILES.read_text().splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        fields = line.split()
        if len(fields) >= 2 and fields[0].lstrip("!+-") in {"d", "D"}:
            declared.add(fields[1])
    return declared


def main() -> int:
    problems: list[str] = []

    for unit in unit_files():
        for runtime in runtime_directories(unit):
            for protected, why in PROTECTED.items():
                if protected == runtime or protected.startswith(runtime + "/"):
                    problems.append(
                        f"{unit}: RuntimeDirectory={as_option(runtime)} makes systemd "
                        f"delete {protected} on every restart ({why})"
                    )

    declared = declared_tmpfiles()
    for required in sorted(REQUIRED):
        if required not in declared:
            problems.append(
                f"{TMPFILES}: {required} is not declared; sandboxed units and the "
                "boot marker depend on it"
            )

    if problems:
        print("runtime state checks failed:", file=sys.stderr)
        for problem in problems:
            print(f"  {problem}", file=sys.stderr)
        return 1

    print(f"checked {len(unit_files())} units; /run state has a stable owner")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
