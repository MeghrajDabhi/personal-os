#!/bin/sh
# Assemble PersonalOS-Core.iso: a hybrid UEFI image that boots from a CD or from
# a USB stick written with dd / Rufus in DD mode. There is no BIOS/CSM path.
#
# Layout
#   /boot/vmlinuz                 Linux kernel (bzImage)
#   /boot/initramfs.img           Personal OS initramfs (squashfs + overlay)
#   /boot/grub/grub.cfg           boot menu with normal / persistent / fresh modes
#   /NOVA/nova-root.squashfs      read-only root filesystem
#   GPT partition 1               the ISO9660 filesystem itself
#   GPT partition 2 (EFI System)  FAT16 with EFI/BOOT/BOOTX64.EFI (standalone GRUB)
#
# Both boot paths come from the same bytes:
#   CD/DVD  UEFI reads the El Torito EFI entry, which points at the appended ESP
#   USB     UEFI reads the GPT, finds the EFI System Partition, loads BOOTX64.EFI
#
# Environment (used by the automated boot tests, see .github/workflows/iso.yml):
#   PERSONALOS_BOOT_MODE   normal (default) | persistent | fresh | safe
#   PERSONALOS_ISO_NAME    output file name (default PersonalOS-Core.iso)
#   PERSONALOS_INITRAMFS   path to initramfs.img
set -eu

BINARIES_DIR="${1:?usage: make-iso.sh BINARIES_DIR REPO_ROOT}"
ROOT="${2:?usage: make-iso.sh BINARIES_DIR REPO_ROOT}"

VERSION="$(cat "$ROOT/VERSION")"
ISO_NAME="${PERSONALOS_ISO_NAME:-PersonalOS-Core.iso}"
BASENAME="${ISO_NAME%.iso}"
ISO="$BINARIES_DIR/$ISO_NAME"
STAGE="$BINARIES_DIR/iso-staging"
EFI_IMG="$BINARIES_DIR/efi-part.img"
INITRAMFS="${PERSONALOS_INITRAMFS:-$ROOT/build/artifacts/initramfs.img}"

log() { printf '[iso] %s\n' "$*"; }
die() { printf '[iso] ERROR: %s\n' "$*" >&2; exit 1; }

need() { command -v "$1" >/dev/null 2>&1 || die "required tool not found: $1"; }
need xorriso
need mkfs.vfat
need mcopy
need mmd
need sha256sum
need python3

[ -f "$BINARIES_DIR/bzImage" ]              || die "missing $BINARIES_DIR/bzImage (kernel)"
[ -f "$BINARIES_DIR/rootfs.squashfs" ]      || die "missing $BINARIES_DIR/rootfs.squashfs"
[ -f "$BINARIES_DIR/efi-part/EFI/BOOT/bootx64.efi" ] || die "missing EFI GRUB image (BR2_TARGET_GRUB2_X86_64_EFI)"
[ -f "$INITRAMFS" ]                          || die "missing $INITRAMFS (run build/initramfs/build-initramfs.py)"

# Entry indices in board/personalos/grub.cfg.
case "${PERSONALOS_BOOT_MODE:-normal}" in
    normal)     BOOT_ENTRY=0 ;;
    persistent) BOOT_ENTRY=1 ;;
    fresh)      BOOT_ENTRY=2 ;;
    safe)       BOOT_ENTRY=3 ;;
    *) die "unknown PERSONALOS_BOOT_MODE=${PERSONALOS_BOOT_MODE:-}" ;;
esac

rm -rf "$STAGE"
mkdir -p "$STAGE/boot/grub" "$STAGE/NOVA" "$STAGE/.disk"

cp "$BINARIES_DIR/bzImage"                    "$STAGE/boot/vmlinuz"
cp "$INITRAMFS"                               "$STAGE/boot/initramfs.img"
cp "$BINARIES_DIR/rootfs.squashfs"            "$STAGE/NOVA/nova-root.squashfs"

# The menu template always says `set default="0"`; a derived ISO changes exactly
# that one line, so the shipped menu and the tested menu stay the same file.
sed "s/^set default=\"0\"\$/set default=\"$BOOT_ENTRY\"/" \
    "$ROOT/build/buildroot-external/board/personalos/grub.cfg" \
    > "$STAGE/boot/grub/grub.cfg"
grep -q "^set default=\"$BOOT_ENTRY\"\$" "$STAGE/boot/grub/grub.cfg" \
    || die "could not set the default menu entry"

printf 'Personal OS %s | %s\n' "$VERSION" "$(date -u +%Y-%m-%d)" > "$STAGE/.disk/info"
printf '%s\n' "$VERSION" > "$STAGE/.disk/personalos-version"

# --- EFI System Partition ------------------------------------------------
rm -f "$EFI_IMG"
# 24 MiB is comfortably above the standalone GRUB size and FAT16 minimum.
dd if=/dev/zero of="$EFI_IMG" bs=1M count=24 status=none
mkfs.vfat -F 16 -n POS-EFI "$EFI_IMG" >/dev/null
mmd -i "$EFI_IMG" ::/EFI ::/EFI/BOOT
mcopy -i "$EFI_IMG" "$BINARIES_DIR/efi-part/EFI/BOOT/bootx64.efi" ::/EFI/BOOT/BOOTX64.EFI

# --- Hybrid ISO ----------------------------------------------------------
# -append_partition must come before -e, which refers to it by number. This is
# the layout documented by xorriso's author: GPT partition 2 is the real ESP for
# USB boot, and the very same bytes are offered to El Torito for CD boot.
# -isohybrid-gpt-basdat is deliberately NOT used: xorriso documents that it
# conflicts with an appended partition and produces an invalid GPT.
rm -f "$ISO"
log "assembling $ISO_NAME (default menu entry: ${PERSONALOS_BOOT_MODE:-normal})"
xorriso -as mkisofs \
    -iso-level 3 \
    -full-iso9660-filenames \
    -joliet \
    -joliet-long \
    -rational-rock \
    -volid PERSONALOS \
    -appid "Personal OS $VERSION" \
    -publisher "Personal OS Project" \
    -preparer "build/iso/make-iso.sh" \
    -append_partition 2 C12A7328-F81F-11D2-BA4B-00A0C93EC93B "$EFI_IMG" \
    -appended_part_as_gpt \
    -e --interval:appended_partition_2:all:: \
    -no-emul-boot \
    -partition_offset 16 \
    -partition_cyl_align off \
    -o "$ISO" "$STAGE"

# --- Verify the artifact before anyone is told it is bootable -------------
python3 "$ROOT/tests/iso/check_iso_layout.py" --iso "$ISO"

# --- Measurements (never invented: read from the produced files) ----------
iso_bytes=$(wc -c < "$ISO")
sq_bytes=$(wc -c < "$STAGE/NOVA/nova-root.squashfs")
k_bytes=$(wc -c < "$STAGE/boot/vmlinuz")
i_bytes=$(wc -c < "$STAGE/boot/initramfs.img")

cat > "$BINARIES_DIR/$BASENAME.build.json" <<EOF
{
  "product": "Personal OS",
  "version": "$VERSION",
  "artifact": "$ISO_NAME",
  "boot_mode_default": "${PERSONALOS_BOOT_MODE:-normal}",
  "iso_bytes": $iso_bytes,
  "iso_mib": $(awk "BEGIN {printf \"%.1f\", $iso_bytes/1048576}"),
  "rootfs_squashfs_bytes": $sq_bytes,
  "kernel_bytes": $k_bytes,
  "initramfs_bytes": $i_bytes,
  "volume_label": "PERSONALOS",
  "boot_modes": ["normal", "persistent", "fresh"],
  "built_utc": "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
}
EOF

( cd "$BINARIES_DIR" && sha256sum "$ISO_NAME" > "$ISO_NAME.sha256" )

log "ISO:        $ISO"
log "size:       $iso_bytes bytes ($(awk "BEGIN {printf \"%.1f\", $iso_bytes/1048576}") MiB)"
log "squashfs:   $sq_bytes bytes"
log "kernel:     $k_bytes bytes"
log "initramfs:  $i_bytes bytes"
log "sha256:     $(cut -d' ' -f1 "$ISO.sha256")"
