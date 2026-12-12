#!/bin/sh
# Personal OS post-image: assemble the hybrid UEFI ISO.
#
# Called by Buildroot as: post-image.sh $BINARIES_DIR $BR2_EXTERNAL_PERSONALOS_PATH
set -eu

BINARIES_DIR="$1"
EXTERNAL="$2"
ROOT="$(cd "$EXTERNAL/../.." && pwd)"

exec "$ROOT/build/iso/make-iso.sh" "$BINARIES_DIR" "$ROOT"
