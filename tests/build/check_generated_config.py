#!/usr/bin/env python3
"""Assert that the graphics stack is really enabled in a generated .config.

Writing `BR2_PACKAGE_FOO=y` in a defconfig is not enough: Kconfig silently drops
an entry whose dependencies are not met. A real case in this repository:
`BR2_PACKAGE_MESA3D_GALLIUM_DRIVER_LLVMPIPE=y` was dropped because it depends on
`BR2_PACKAGE_MESA3D_LLVM`, which nobody selected. The build still succeeded and
produced a Mesa with no software driver at all.

This check reads the .config Buildroot actually generated and fails if any
required symbol is not `y`. It therefore checks the configured image, not the
intent written in the defconfig.
"""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
DEFAULT_REQUIREMENTS = HERE / "nova_required_config.txt"


def parse_config(path: Path) -> dict[str, str]:
    values: dict[str, str] = {}
    for line in path.read_text(errors="replace").splitlines():
        line = line.strip()
        if line.startswith("# ") and line.endswith(" is not set"):
            values[line[2 : -len(" is not set")]] = "n"
            continue
        if line.startswith("#") or "=" not in line:
            continue
        key, value = line.split("=", 1)
        values[key] = value
    return values


def requirements(path: Path) -> list[tuple[str, str]]:
    """Return (symbol, expected) pairs.

    A bare symbol must equal `y`. `SYMBOL=value` asserts an exact string value
    (outer quotes are optional), so a string option Kconfig silently drops is
    caught just like a dropped boolean.
    """
    wanted: list[tuple[str, str]] = []
    for line in path.read_text().splitlines():
        line = line.split("#", 1)[0].strip()
        if not line:
            continue
        if "=" in line:
            symbol, value = line.split("=", 1)
            wanted.append((symbol.strip(), value.strip().strip('"')))
        else:
            wanted.append((line, "y"))
    return wanted


def unquote(value: str) -> str:
    if len(value) >= 2 and value[0] == value[-1] == '"':
        return value[1:-1]
    return value


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--config", required=True, type=Path)
    ap.add_argument("--requirements", type=Path, default=DEFAULT_REQUIREMENTS)
    args = ap.parse_args()

    if not args.config.is_file():
        print(f"error: {args.config} does not exist (did `make defconfig` run?)", file=sys.stderr)
        return 2
    if not args.requirements.is_file():
        print(f"error: {args.requirements} is missing", file=sys.stderr)
        return 2

    actual = parse_config(args.config)
    required = requirements(args.requirements)
    missing: list[str] = []
    for symbol, expected in required:
        value = actual.get(symbol)
        if expected == "y":
            if value != "y":
                missing.append(f"  {symbol} = {value or 'missing'}")
        elif value is None or unquote(value) != expected:
            missing.append(f"  {symbol} = {value or 'missing'} (required {expected})")

    print(f"checked {len(required)} required symbols in {args.config}")
    if missing:
        print("", file=sys.stderr)
        print("Required options that Kconfig dropped or disabled:", file=sys.stderr)
        for entry in missing:
            print(entry, file=sys.stderr)
        print(
            "\nA symbol is dropped when its `depends on` are not met; enabling the\n"
            "missing dependency is usually the fix. Do not remove the requirement.",
            file=sys.stderr,
        )
        return 1

    print("the configured image enables the required graphical stack")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
