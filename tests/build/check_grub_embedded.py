#!/usr/bin/env python3
"""Guard the GRUB embedded configuration against unsupported syntax.

`grub-embedded.cfg` is embedded with `grub-mkimage -c` and, on the standalone
EFI image this project ships, GRUB executes it one command at a time: comments
(`#`) and control flow (`if`, `for`, `fi`, `done`, `then`) are not interpreted.
The serial console of a real boot showed exactly that:

    Unknown command `#'.
    Unknown command `if'.

The result was a machine that only booted from CD by accident and dropped to a
`grub>` prompt from USB. This test fails fast instead.
"""

from __future__ import annotations

import sys
from pathlib import Path

CONFIG = Path("build/buildroot-external/board/personalos/grub-embedded.cfg")

# Commands that only exist inside GRUB's script interpreter.
SCRIPT_ONLY = {"if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "function"}


def main() -> int:
    if not CONFIG.is_file():
        print(f"error: {CONFIG} is missing", file=sys.stderr)
        return 2

    problems: list[str] = []
    for number, raw in enumerate(CONFIG.read_text().splitlines(), start=1):
        line = raw.strip()
        if not line:
            continue
        if line.startswith("#"):
            problems.append(f"{number}: comment ({line})")
            continue
        first = line.split()[0].rstrip(";")
        if first in SCRIPT_ONLY:
            problems.append(f"{number}: script keyword ({first})")
        if "&&" in line or "||" in line:
            problems.append(f"{number}: shell operator in a plain-command config ({line})")

    if problems:
        print(f"{CONFIG} uses syntax the embedded config cannot execute:", file=sys.stderr)
        for problem in problems:
            print(f"  {problem}", file=sys.stderr)
        return 1

    print(f"{CONFIG}: plain commands only")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
