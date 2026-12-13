#!/usr/bin/env python3
"""Validate every BR2_* symbol used by a defconfig against a Buildroot tree.

Buildroot silently ignores unknown BR2_* entries: a typo means an option is
simply not enabled, which produces an image that boots but is missing a driver
or a package. This checker turns that silent failure into a build failure.

Usage:
    tests/build/check_defconfig_symbols.py \
        --buildroot buildroot-2026.02.3 \
        --defconfig build/buildroot-external/configs/personalos_core_defconfig
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

CONFIG_RE = re.compile(r"^\s*(?:menu)?config\s+([A-Za-z0-9_]+)\s*$")
ASSIGNMENT_RE = re.compile(r"^(BR2_[A-Za-z0-9_]+)=(.*)$")
# $(BR2_EXTERNAL_PERSONALOS_PATH)/board/nova/kernel.fragment and friends
EXTERNAL_PATH_RE = re.compile(r"\$\(BR2_EXTERNAL_[A-Z0-9_]+_PATH\)/([^\s\"']+)")


def kconfig_symbols(buildroot: Path) -> set[str]:
    """Collect every symbol declared by Buildroot's Kconfig files."""
    symbols: set[str] = set()
    for path in buildroot.rglob("Config.in*"):
        if not path.is_file():
            continue
        try:
            text = path.read_text(errors="replace")
        except OSError:
            continue
        for line in text.splitlines():
            match = CONFIG_RE.match(line)
            if match:
                symbols.add(match.group(1))
    return symbols


def defconfig_symbols(defconfig: Path) -> list[str]:
    used: list[str] = []
    for line in defconfig.read_text().splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        match = ASSIGNMENT_RE.match(line)
        if match:
            used.append(match.group(1))
    return used


def referenced_paths(defconfig: Path) -> list[str]:
    """Every path the defconfig points at inside the BR2_EXTERNAL tree.

    Buildroot fails late and cryptically when a referenced file is missing
    ("Kconfig file or fragment ... does not exist"), usually after the expensive
    toolchain build. Catching it here turns an hour into a second.
    """
    paths: list[str] = []
    for line in defconfig.read_text().splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        for match in EXTERNAL_PATH_RE.finditer(line):
            value = match.group(1).rstrip(",")
            if value not in paths:
                paths.append(value)
    return paths


def external_symbols(external_tree: Path) -> set[str]:
    symbols: set[str] = set()
    if not external_tree.exists():
        return symbols
    for path in external_tree.rglob("Config.in*"):
        for line in path.read_text(errors="replace").splitlines():
            match = CONFIG_RE.match(line)
            if match:
                symbols.add(match.group(1))
    return symbols


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--buildroot", required=True, type=Path)
    ap.add_argument(
        "--defconfig",
        default=Path("build/buildroot-external/configs/personalos_core_defconfig"),
        type=Path,
    )
    ap.add_argument(
        "--external",
        default=Path("build/buildroot-external"),
        type=Path,
        help="BR2_EXTERNAL tree that may declare its own symbols",
    )
    args = ap.parse_args()

    if not args.buildroot.is_dir():
        print(f"error: Buildroot tree not found: {args.buildroot}", file=sys.stderr)
        return 2
    if not args.defconfig.is_file():
        print(f"error: defconfig not found: {args.defconfig}", file=sys.stderr)
        return 2

    known = kconfig_symbols(args.buildroot) | external_symbols(args.external)
    used = defconfig_symbols(args.defconfig)

    missing = [symbol for symbol in used if symbol not in known]
    absent = [path for path in referenced_paths(args.defconfig) if not (args.external / path).exists()]

    print(f"checked {len(used)} symbols from {args.defconfig}")
    print(f"Buildroot tree: {args.buildroot} ({len(known)} known symbols)")

    failed = False
    if missing:
        failed = True
        print("", file=sys.stderr)
        print("Unknown symbols (they would be silently ignored):", file=sys.stderr)
        for symbol in missing:
            print(f"  {symbol}", file=sys.stderr)
    if absent:
        failed = True
        print("", file=sys.stderr)
        print(f"Paths referenced by the defconfig but missing from {args.external}:", file=sys.stderr)
        for path in absent:
            print(f"  {path}", file=sys.stderr)
    if failed:
        return 1

    print("all symbols are declared by Buildroot")
    print("all referenced BR2_EXTERNAL paths exist")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
