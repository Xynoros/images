#!/bin/sh
# launched-with.sh <runtime> — the flags xynolog's launcher starts each of our
# own images' containers with on that runtime, on one line: what the checks
# that start one here start it with too.
#
# On Docker it is given no capability. The images' user has none there once its
# program has begun, so nothing in them needs one, and what Docker itself
# starts in the container is then kept from the programs that open strangers'
# files (packages/rust/bounded-program). Apple's `container` is given nothing.
set -eu
case "${1:?usage: launched-with.sh <runtime>}" in
  docker) echo "--cap-drop ALL" ;;
  podman | container) ;;
  *) echo "launched-with.sh knows no runtime $1" >&2; exit 2 ;;
esac
