#!/usr/bin/env python3
"""Verify that a configured Linux tree really enabled the Personal OS fragment.

Kconfig silently drops options whose dependencies are unmet: a fragment line for
a driver that cannot be built in becomes "not set" and the resulting image boots
until the moment it needs that driver. This script turns that silent failure into
a build failure by comparing the *configured* .config with the fragment.

Symbols whose value is `m` are checked leniently: `y` also satisfies `m`
(built-in is strictly more available than a module). Symbols set to a value are
checked exactly, because an integer or string option that silently defaulted is
also a bug.

Usage:
    tests/build/check_kernel_config.py \
        --fragment build/buildroot-external/board/personalos/kernel.fragment \
        --config build/output/build/linux-*/.config
"""

from __future__ import annotations

import argparse
import glob
import re
import sys
from pathlib import Path

ASSIGNMENT = re.compile(r"^(CONFIG_[A-Za-z0-9_]+)=(.*)$")
VALID_VALUES = {"y", "m"}


def parse_fragment(path: Path) -> dict[str, str]:
    wanted: dict[str, str] = {}
    for raw in path.read_text().splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        match = ASSIGNMENT.match(line)
        if not match:
            print(f"error: {path}: not a CONFIG_ assignment: {raw}", file=sys.stderr)
            raise SystemExit(2)
        wanted[match.group(1)] = match.group(2).strip().strip('"')
    return wanted


def parse_config(path: Path) -> dict[str, str]:
    values: dict[str, str] = {}
    for raw in path.read_text(errors="replace").splitlines():
        line = raw.strip()
        if line.startswith("# CONFIG_"):
            # "# CONFIG_FOO is not set"
            symbol = line.split()[1]
            values[symbol] = "n"
            continue
        match = ASSIGNMENT.match(line)
        if match:
            values[match.group(1)] = match.group(2).strip().strip('"')
    return values


def find_config(pattern: str) -> Path:
    matches = sorted(glob.glob(pattern))
    if not matches:
        print(f"error: no kernel .config matching {pattern}", file=sys.stderr)
        raise SystemExit(2)
    return Path(matches[0])


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument(
        "--fragment",
        type=Path,
        default=Path("build/buildroot-external/board/personalos/kernel.fragment"),
    )
    ap.add_argument("--config", required=True, help="path or glob to the kernel .config")
    args = ap.parse_args()

    config_path = find_config(args.config)
    wanted = parse_fragment(args.fragment)
    actual = parse_config(config_path)

    problems: list[str] = []
    for symbol, value in sorted(wanted.items()):
        have = actual.get(symbol, "n")
        if value in VALID_VALUES:
            if value == "m":
                ok = have in ("m", "y")
            else:
                ok = have == "y"
        else:
            ok = have == value
        if not ok:
            problems.append(f"{symbol}: wanted {value}, kernel .config has {have}")

    print(f"checked {len(wanted)} fragment symbols against {config_path}")
    if problems:
        print("", file=sys.stderr)
        print(
            "The kernel silently dropped these options (unmet dependency or a "
            "symbol that no longer exists):",
            file=sys.stderr,
        )
        for problem in problems:
            print(f"  {problem}", file=sys.stderr)
        return 1

    print("every fragment symbol is present in the configured kernel")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
