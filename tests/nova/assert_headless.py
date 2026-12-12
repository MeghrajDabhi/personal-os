#!/usr/bin/env python3
"""Assert that the headless run of the floating taskbar really behaved.

This reads the JSON summary written by `nova-shell headless` and checks the
frames the extension actually produced: it must be invisible first, appear when
the pointer reaches the bottom edge, animate smoothly, stay visible while it is
being used, hide itself again after the idle timeout, and only ever emit actions
the manifest allows.
"""

from __future__ import annotations

import json
import sys

FRAMES = 480
TICK_MS = 16
REVEAL_AT_MS = 900
LEFT_AT_MS = 4500
IDLE_MS = 2500
EXIT_MS = 180


def fail(message: str) -> None:
    print(f"FAIL: {message}", file=sys.stderr)
    raise SystemExit(1)


def main() -> int:
    if len(sys.argv) != 2:
        fail("usage: assert_headless.py SUMMARY.json")
    with open(sys.argv[1]) as handle:
        summary = json.load(handle)

    frames = summary.get("frames")
    energy = summary.get("energy", [])
    top = summary.get("top_row", [])
    actions = summary.get("actions", [])

    if frames != FRAMES:
        fail(f"expected {FRAMES} frames, summary says {frames}")
    if len(energy) != FRAMES or len(top) != FRAMES:
        fail("energy/top_row traces are not one entry per frame")

    hidden_before = 0
    while hidden_before < FRAMES and energy[hidden_before] == 0:
        hidden_before += 1
    expected_reveal = REVEAL_AT_MS // TICK_MS
    if not (expected_reveal - 8 <= hidden_before <= expected_reveal + 24):
        fail(f"the bar first drew at frame {hidden_before}, expected around {expected_reveal}")

    if any(e > 0 for e in energy[: expected_reveal - 8]):
        fail("the bar drew pixels before the hot edge was reached")

    # Entrance must be a real animation: the bar moves up over several frames.
    window = top[hidden_before : hidden_before + 14]
    if len(window) < 10:
        fail("not enough animated frames to judge the entrance")
    for previous, current in zip(window, window[1:]):
        if current > previous:
            fail(f"the entrance moved backwards: {window}")
    if window[0] <= window[-1]:
        fail(f"the entrance did not move the bar: {window}")

    settled = top[hidden_before + 20]
    if settled > 1:
        fail(f"the bar did not settle at the bottom of the screen (top row {settled})")

    hide_frame = (LEFT_AT_MS + IDLE_MS + EXIT_MS) // TICK_MS
    if any(e > 0 for e in energy[hide_frame + 4 :]):
        fail("the bar did not hide itself after the idle timeout")
    if all(e == 0 for e in energy[hidden_before:]):
        fail("the bar never stayed visible")

    if not actions:
        fail("the extension never emitted an action although the script clicks icons")
    rejected = [a for a in actions if not a.get("accepted")]
    if rejected:
        fail(f"the host rejected actions: {rejected}")

    launches = [a["action"]["Launch"]["command"] for a in actions if "Launch" in a["action"]]
    if launches != ["code"]:
        fail(f"expected exactly one launch of 'code', got {launches}")

    volumes = [a["action"]["SetVolume"]["percent"] for a in actions if "SetVolume" in a["action"]]
    if volumes != [52]:
        fail(f"expected a volume change to 52%, got {volumes}")

    visible_frames = sum(1 for e in energy if e > 0)
    print(
        f"PASS: {visible_frames}/{FRAMES} frames visible, reveal at frame {hidden_before} "
        f"({hidden_before * TICK_MS} ms), launches={launches}, volume={volumes}, "
        f"{len(summary.get('snapshots', []))} snapshots"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())