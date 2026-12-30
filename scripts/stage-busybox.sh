#!/bin/sh
# stage-busybox.sh <directory> <runtime> — puts Alpine's busybox in
# <directory>, for a check of a service's image to mount: the image itself has
# no shell. It links musl alone, which every service's image has.
set -eu
USAGE="usage: stage-busybox.sh <directory> <runtime>"
INTO="${1:?$USAGE}"
RT="${2:?$USAGE}"
ROOT="$(cd "$(dirname "$0")/.." && pwd -P)"
ALPINE="$(python3 -B "$ROOT/build-tools/ci-images.py" --root "$ROOT" copy alpine)"
"$RT" run --rm --entrypoint /bin/cat "$ALPINE" /bin/busybox >"$INTO/busybox"
chmod 0755 "$INTO" "$INTO/busybox"
