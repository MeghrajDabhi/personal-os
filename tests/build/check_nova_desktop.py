#!/usr/bin/env python3
"""Static regression checks for the NOVA desktop shell and console.

The graphical session is assembled from files that only meet on the booted
image: the sway config, the swaybar status command, the bundled console UI and
Firefox's defaults/pref file. These checks catch the failure classes that cost
whole ISO builds:

* a failed build marker if the taskbar package/script disappears;
* software-rendering CSS regressions (backdrop blur, animations, shadows);
* missing Firefox software-WebRender preferences;
* swaybar/taskbar config drift that would remove the window controls again.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

FORBIDDEN_CSS = {
    "backdrop-filter": r"backdrop-filter\s*:",
    "filter": r"(?<![-\w])filter\s*:",
    "box-shadow": r"box-shadow\s*:",
    "animation": r"animation(?:-name)?\s*:",
    "keyframes": r"@keyframes",
    "transition": r"transition(?:-property)?\s*:",
    "will-change": r"will-change\s*:",
}

REQUIRED_PREFS = [
    'pref("termsofuse.bypassNotification", true);',
    'pref("gfx.webrender.software", true);',
    'pref("gfx.webrender.enable-subpixel-aa", false);',
    'pref("gfx.webrender.max-filter-ops-per-chain", 1);',
    'pref("gfx.webrender.multithreading", true);',
    'pref("gfx.webrender.frame-builder-thread-local-arena", true);',
    'pref("gfx.webrender.scene-builder-thread-local-arena", true);',
    'pref("gfx.webrender.worker-thread-local-arena", true);',
    'pref("layout.frame_rate", 15);',
    'pref("layers.offmainthreadcomposition.frame-rate", 15);',
    'pref("webgl.default-antialias", false);',
    'pref("general.smoothScroll", false);',
    'pref("general.smoothScroll.pages", false);',
]

REQUIRED_SWAY = [
    "default_floating_border pixel 1",
    "bar {",
    "status_command /usr/bin/nova-bar serve",
    "workspace_buttons no",
    "bindsym $mod+m exec /usr/bin/nova-bar minimize",
    "bindsym $mod+Shift+m exec /usr/bin/nova-bar unminimize",
    "bindsym $mod+f exec /usr/bin/nova-bar maximize",
]

REQUIRED_BAR = [
    "#!/bin/bash",
    '"version":1',
    '"click_events":true',
    "__nova_min",
    "__nova_max",
    "__nova_saved_float",
    "scratchpad show",
    "floating enable",
    "resize set 100 ppt 100 ppt",
    "move position 0 0",
    "NOVA_BAR_STATUS_STARTED",
    "NOVA_BAR_RENDERED",
]


def fail(message: str) -> None:
    print(f"check_nova_desktop: {message}", file=sys.stderr)
    raise SystemExit(1)


def require(path: Path) -> str:
    if not path.is_file():
        fail(f"missing required file {path.relative_to(ROOT)}")
    return path.read_text(encoding="utf-8")


def main() -> int:
    css = require(ROOT / "ui/console/style.css")
    html = require(ROOT / "ui/console/index.html")
    stripped = re.sub(r"/\*.*?\*/", "", css, flags=re.S)
    bad = [name for name, pattern in FORBIDDEN_CSS.items() if re.search(pattern, stripped)]
    if bad:
        fail(f"software-rendering CSS regressions in style.css: {', '.join(bad)}")
    if "aurora" in css.lower() or "aurora" in html.lower():
        fail("the animated aurora layer must stay removed from the console")
    if 'id="composer"' not in html or 'id="input"' not in html:
        fail("console composer markup is missing")

    sway = require(ROOT / "build/buildroot-external/board/nova/overlay/etc/sway/config")
    for line in REQUIRED_SWAY:
        if line not in sway:
            fail(f"sway config is missing: {line}")

    bar = require(ROOT / "build/buildroot-external/board/nova/overlay/usr/bin/nova-bar")
    for token in REQUIRED_BAR:
        if token not in bar:
            fail(f"nova-bar is missing: {token}")
    if "fullscreen toggle" in bar:
        fail("maximize must not use compositor fullscreen (it hides the taskbar)")

    post_build = require(ROOT / "build/buildroot-external/board/nova/post-build.sh")
    for line in REQUIRED_PREFS:
        if line not in post_build:
            fail(f"Firefox preference is missing from post-build.sh: {line}")
    if "layers.gpu-process.enabled" in post_build or "layers.gpu-process.allow-software" in post_build:
        fail("untested GPU-process prefs must not be enabled in post-build.sh")
    if '"$TARGET_DIR/usr/bin/nova-bar"' not in post_build:
        fail("post-build.sh must make /usr/bin/nova-bar executable")

    defconfig = require(ROOT / "build/buildroot-external/configs/nova_defconfig")
    for symbol in ("BR2_PACKAGE_SWAY_SWAYBAR=y", "BR2_PACKAGE_JQ=y"):
        if symbol not in defconfig:
            fail(f"nova_defconfig is missing: {symbol}")
    required = require(ROOT / "tests/build/nova_required_config.txt")
    for symbol in ("BR2_PACKAGE_SWAY_SWAYBAR", "BR2_PACKAGE_JQ"):
        if not re.search(rf"^{re.escape(symbol)}$", required, re.M):
            fail(f"nova_required_config.txt is missing: {symbol}")

    print("NOVA desktop shell checks passed (flat CSS, taskbar, window controls, Firefox prefs)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
