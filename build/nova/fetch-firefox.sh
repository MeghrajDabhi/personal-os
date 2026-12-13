#!/bin/sh
# Fetch the Firefox runtime for the NOVA image and verify it against Mozilla's
# own SHA256SUMS before it is allowed into the image.
#
# Usage: build/nova/fetch-firefox.sh [OUTPUT_DIR]
set -eu

OUT="${1:-build/artifacts/firefox}"
PRODUCT_URL="https://download.mozilla.org/?product=firefox-latest&os=linux64&lang=en-US"

log() { printf '[firefox] %s\n' "$*"; }
die() { log "ERROR: $*" >&2; exit 1; }

need() { command -v "$1" >/dev/null 2>&1 || die "required tool not found: $1"; }
need curl
need sha256sum
need tar

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

log "resolving the current release"
final="$(curl -fsSIL -o /dev/null -w '%{url_effective}' "$PRODUCT_URL")"
case "$final" in
    *firefox-*.tar.*) ;;
    *) die "unexpected download location: $final" ;;
esac
file="$(basename "$final")"
dir="$(dirname "$final")"
log "release: $file"
log "source:  $final"

curl -fsSL "$(dirname "$(dirname "$dir")")/SHA256SUMS" -o "$tmp/SHA256SUMS" \
    || die "could not fetch SHA256SUMS"
expected="$(awk -v name="$file" '$2 ~ ("(^|/)" name "$") { print $1 }' "$tmp/SHA256SUMS" | head -n 1)"
[ -n "$expected" ] || die "no checksum for $file in SHA256SUMS"

curl -fsSL "$final" -o "$tmp/$file" || die "download failed"
printf '%s  %s\n' "$expected" "$tmp/$file" | sha256sum -c - || die "checksum mismatch"

rm -rf "$OUT"
mkdir -p "$OUT"
tar -xf "$tmp/$file" -C "$OUT" --strip-components=1
[ -x "$OUT/firefox" ] || die "the archive did not contain a firefox binary"

printf '%s\n' "$final" > "$OUT/SOURCE_URL"
printf '%s  %s\n' "$expected" "$file" > "$OUT/SHA256SUMS"
log "installed to $OUT (sha256 $expected)"