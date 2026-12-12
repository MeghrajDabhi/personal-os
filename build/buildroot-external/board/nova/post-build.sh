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

chmod 0755 "$TARGET_DIR/usr/bin/nova-session" "$TARGET_DIR/usr/bin/nova-open-console"

# --- Firefox ---------------------------------------------------------------
# The browser is a runtime the AI can drive (and the console's host). It is
# fetched and checksum-verified by the build, never by the running system.
FIREFOX="$ARTIFACTS/firefox"
[ -x "$FIREFOX/firefox" ] || die "Firefox runtime is missing at $FIREFOX (run build/nova/fetch-firefox.sh before the Buildroot build)"
mkdir -p "$TARGET_DIR/opt/firefox"
cp -a "$FIREFOX/." "$TARGET_DIR/opt/firefox/"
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