#!/usr/bin/env bash
# alpine-release.sh <image> — the major and minor version of the Alpine
# release an image is built on: the branch whose packages, musl among them,
# the service suites' harness for it is built from. In Docker, which pulls an
# image its store lacks. The file is copied out, since a service's image has no
# program that prints one.
set -euo pipefail

[[ $# -eq 1 ]] || { echo "Usage: $0 <image>" >&2; exit 2; }
container="$(docker create "$1")"
trap 'docker rm "$container" >/dev/null' EXIT
release="$(docker cp "$container:/etc/alpine-release" - | tar -xO)"
release="${release%.*}"
[[ "$release" =~ ^[0-9]+\.[0-9]+$ ]] || {
  echo "$1's /etc/alpine-release names no Alpine release the harness can be built on: $release" >&2
  exit 1
}
echo "$release"
