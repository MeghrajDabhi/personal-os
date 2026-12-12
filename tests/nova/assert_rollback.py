#!/usr/bin/env python3
"""Assert the rollback state written by `nova-create rollback`."""

from __future__ import annotations

import json
import sys


def fail(message: str) -> None:
    print(f"FAIL: {message}", file=sys.stderr)
    raise SystemExit(1)


def main() -> int:
    if len(sys.argv) != 3:
        fail("usage: assert_rollback.py STATE.json EXPECTED_ACTIVE_GENERATION")
    with open(sys.argv[1]) as handle:
        state = json.load(handle)
    expected = sys.argv[2]

    if state.get("active") != expected:
        fail(f"active generation is {state.get('active')}, expected {expected}")
    if not state.get("previous"):
        fail("rollback did not record a previous generation")
    if state.get("previous") == expected:
        fail("previous and active point at the same generation")
    history = state.get("history") or []
    if len(history) < 2:
        fail("history does not contain both generations")

    print(
        f"PASS: active={expected} previous={state['previous']} "
        f"history={[g['generation'] for g in history]}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())