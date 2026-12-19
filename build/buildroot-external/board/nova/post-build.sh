#!/bin/sh
# NOVA post-build: the Personal OS base plus the graphical session, the console
# app and the Firefox runtime.
set -eu

TARGET_DIR="$1"
EXTERNAL="$2"

log() { printf '[nova] %s\n' "$*"; }
die() { log "ERROR: $*"; exit 1; }

ROOT="$(cd "$EXTERNAL/../.." && pwd)"
ARTIFACTS="${PERSONALOS_ARTIFACTS:-$ROOT/build/artifacts}"

# Reuse everything the trusted base installs (broker, agent, evolve, manager,
# boot marker, units, permissions, build stamp).
"$EXTERNAL/board/personalos/post-build.sh" "$@"

# --- Console app -----------------------------------------------------------
install -D -m 0755 "$ARTIFACTS/bin/nova-ai" "$TARGET_DIR/usr/bin/nova-ai"
log "installed /usr/bin/nova-ai"

mkdir -p "$TARGET_DIR/usr/share/nova/console"
cp -a "$ROOT/ui/console/." "$TARGET_DIR/usr/share/nova/console/"
chmod 0644 "$TARGET_DIR"/usr/share/nova/console/*
log "installed the console UI"

chmod 0755 "$TARGET_DIR/usr/bin/nova-session" "$TARGET_DIR/usr/bin/nova-open-console" "$TARGET_DIR/usr/bin/nova-bar"
[ -f "$TARGET_DIR/usr/bin/nova-bar" ] || die "the taskbar script /usr/bin/nova-bar is missing from the overlay"

# --- Firefox ---------------------------------------------------------------
# The browser is a runtime the AI can drive (and the console's host). It is
# fetched and checksum-verified by the build, never by the running system.
FIREFOX="$ARTIFACTS/firefox"
[ -x "$FIREFOX/firefox" ] || die "Firefox runtime is missing at $FIREFOX (run build/nova/fetch-firefox.sh before the Buildroot build)"
mkdir -p "$TARGET_DIR/opt/firefox"
cp -a "$FIREFOX/." "$TARGET_DIR/opt/firefox/"

# NOVA boots straight into the terminal and the AI console. An official
# Firefox build opens a fresh profile with a delayed "Welcome to Firefox"
# Terms of Use modal on top of the page, which blocks the console until it is
# dismissed. A defaults/pref file is read on every start, before the profile
# exists, so it skips the Terms of Use modal, the pre-onboarding splash and the
# welcome page, and turns off the default-browser, update and telemetry prompts
# that a live image cannot use. Start the file with a comment so the parser
# accepts it cleanly.
mkdir -p "$TARGET_DIR/opt/firefox/defaults/pref"
cat > "$TARGET_DIR/opt/firefox/defaults/pref/nova.js" <<'EOF'
// NOVA: keep the first window on the console instead of Mozilla's first-run UI.
pref("termsofuse.bypassNotification", true);
pref("browser.preonboarding.enabled", false);
pref("browser.aboutwelcome.enabled", false);
pref("datareporting.policy.dataSubmissionPolicyBypassNotification", true);
pref("datareporting.policy.dataSubmissionEnabled", false);
pref("datareporting.healthreport.uploadEnabled", false);
pref("toolkit.telemetry.enabled", false);
pref("app.shield.optoutstudies.enabled", false);
pref("browser.shell.checkDefaultBrowser", false);
pref("browser.startup.homepage_override.mstone", "ignore");
pref("app.update.enabled", false);
pref("browser.compactmode.auto.threshold", "0");

// Software-rendered graphics (Mesa softpipe/kms_swrast, no GPU): prefer
// Firefox's own software WebRender (SWGL) instead of asking llvmpipe/softpipe
// to compile and run WebRender shaders, and spend fewer cycles on frames.
// These are the conservative software-WebRender settings from QubesOS
// qubes-issues#10801 and Mozilla bug 2084921; GPU-process prefs are left off.
pref("gfx.webrender.software", true);
pref("gfx.webrender.enable-subpixel-aa", false);
pref("gfx.webrender.max-filter-ops-per-chain", 1);
pref("gfx.webrender.multithreading", true);
pref("gfx.webrender.frame-builder-thread-local-arena", true);
pref("gfx.webrender.scene-builder-thread-local-arena", true);
pref("gfx.webrender.worker-thread-local-arena", true);
pref("layout.frame_rate", 15);
pref("layers.offmainthreadcomposition.frame-rate", 15);
pref("webgl.default-antialias", false);
pref("general.smoothScroll", false);
pref("general.smoothScroll.pages", false);
EOF
chmod 0644 "$TARGET_DIR/opt/firefox/defaults/pref/nova.js"
log "installed Firefox first-run preferences"

cat > "$TARGET_DIR/usr/bin/firefox" <<'EOF'
#!/bin/sh
export MOZ_ENABLE_WAYLAND=1
export MOZ_WEBRENDER=1
export MOZ_CRASHREPORTER_DISABLE=1
exec /opt/firefox/firefox "$@"
EOF
chmod 0755 "$TARGET_DIR/usr/bin/firefox"
log "installed Firefox from $(cat "$FIREFOX/SOURCE_URL" 2>/dev/null || echo 'unknown source')"

# --- Units -----------------------------------------------------------------
enable_unit() {
    unit="$1"
    dir="$TARGET_DIR/etc/systemd/system/multi-user.target.wants"
    mkdir -p "$dir"
    ln -sf "/usr/lib/systemd/system/$unit" "$dir/$unit"
    log "enabled $unit"
}

enable_unit nova-ai.service
enable_unit nova-session.service

# The graphical session owns tty1; the serial getty stays for debugging.
rm -f "$TARGET_DIR/etc/systemd/system/getty.target.wants/getty@tty1.service" 2>/dev/null || true

mkdir -p "$TARGET_DIR/var/lib/nova"
log "NOVA image finalised"