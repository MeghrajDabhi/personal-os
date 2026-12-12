#!/bin/sh
# Personal OS post-build: install the Rust services and finalise the rootfs.
#
# Called by Buildroot as: post-build.sh $TARGET_DIR $BR2_EXTERNAL_PERSONALOS_PATH
set -eu

TARGET_DIR="$1"
EXTERNAL="$2"

log() { printf '[personalos] %s\n' "$*"; }
die() { log "ERROR: $*"; exit 1; }

ROOT="$(cd "$EXTERNAL/../.." && pwd)"
ARTIFACTS="${PERSONALOS_ARTIFACTS:-$ROOT/build/artifacts}"
BIN="$ARTIFACTS/bin"

# ---------------------------------------------------------------- services ---
# These binaries are built by CI with cargo --target x86_64-unknown-linux-musl
# and are therefore static: the image works without a matching host loader.
for b in personal personalos-broker personalos-agent personalos-evolve personalos-manager; do
    [ -f "$BIN/$b" ] || die "missing prebuilt binary $BIN/$b (see the cargo build step in .github/workflows/iso.yml)"
    if command -v file >/dev/null 2>&1; then
        file -b "$BIN/$b" | grep -Eq 'statically linked|static-pie linked' \
            || die "$b is not statically linked; refusing to ship a dynamic service"
    fi
    install -D -m 0755 "$BIN/$b" "$TARGET_DIR/usr/bin/$b"
    log "installed /usr/bin/$b"
done

# ------------------------------------------------------------------ layout ---
mkdir -p "$TARGET_DIR/etc/personalos/config"
mkdir -p "$TARGET_DIR/etc/personalos/ai"
mkdir -p "$TARGET_DIR/etc/personalos/modules-enabled"
mkdir -p "$TARGET_DIR/var/lib/personalos/modules"
mkdir -p "$TARGET_DIR/var/lib/personalos/snapshots"
mkdir -p "$TARGET_DIR/var/lib/personalos/journal"
mkdir -p "$TARGET_DIR/var/lib/personalos/secrets"
mkdir -p "$TARGET_DIR/var/log/personalos"
mkdir -p "$TARGET_DIR/run/personalos"

chmod 0700 "$TARGET_DIR/var/lib/personalos/secrets"
chmod 0750 "$TARGET_DIR/var/lib/personalos/modules" "$TARGET_DIR/var/lib/personalos/snapshots"
# The marker script comes from the git tree; on a Windows checkout the
# executable bit is not preserved, so set it explicitly.
chmod 0755 "$TARGET_DIR/usr/bin/personalos-boot-marker"

# systemd wants an existing (possibly empty) machine-id; it is populated on
# first boot in the writable overlay layer.
: > "$TARGET_DIR/etc/machine-id"

# DNS through systemd-resolved
ln -sf /run/systemd/resolve/stub-resolv.conf "$TARGET_DIR/etc/resolv.conf"

# -------------------------------------------------------------- unit links ---
enable_unit() {
    unit="$1"
    dir="$TARGET_DIR/etc/systemd/system/multi-user.target.wants"
    mkdir -p "$dir"
    ln -sf "/usr/lib/systemd/system/$unit" "$dir/$unit"
    log "enabled $unit"
}

enable_unit personalos-broker.service
enable_unit personalos-boot-ok.service
enable_unit systemd-networkd.service
enable_unit systemd-resolved.service
enable_unit systemd-timesyncd.service

# Console + serial logins (serial is used by the automated boot tests)
mkdir -p "$TARGET_DIR/etc/systemd/system/getty.target.wants"
ln -sf /usr/lib/systemd/system/getty@.service \
    "$TARGET_DIR/etc/systemd/system/getty.target.wants/getty@tty1.service"
mkdir -p "$TARGET_DIR/etc/systemd/system/serial-getty@ttyS0.service.d"

cat > "$TARGET_DIR/etc/systemd/system/serial-getty@ttyS0.service.d/override.conf" <<'EOF'
[Service]
ExecStart=
ExecStart=-/sbin/agetty --autologin root --keep-baud 115200,38400,9600 %I $TERM
EOF

# --------------------------------------------------------------- integrity ---
if [ ! -x "$TARGET_DIR/usr/lib/systemd/systemd" ]; then
    die "systemd is missing from the target rootfs"
fi

# Keep the image small: documentation and static archives are not needed.
rm -rf "$TARGET_DIR"/usr/share/doc "$TARGET_DIR"/usr/share/man "$TARGET_DIR"/usr/share/info
rm -rf "$TARGET_DIR"/usr/share/gettext "$TARGET_DIR"/usr/share/locale

# ------------------------------------------------------------- build stamp ---
BUILD_DATE="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
GIT_COMMIT="${PERSONALOS_GIT_COMMIT:-unknown}"
VERSION="$(cat "$ROOT/VERSION" 2>/dev/null || echo 0.1.0-dev)"

cat > "$TARGET_DIR/etc/personalos/build-info" <<EOF
version=$VERSION
commit=$GIT_COMMIT
build_date=$BUILD_DATE
init=systemd
rootfs=squashfs+zstd
EOF

log "rootfs finalised (version $VERSION, commit $GIT_COMMIT)"
