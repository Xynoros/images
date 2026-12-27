#!/usr/bin/env bash
# python-container.sh [<run option>...] -- <command> [<argument>...] — runs a
# command in the container the repository's Python runs in, which it builds
# first (scripts/python-checks.Dockerfile). The options are the container
# runtime's own, for its `run`.
#
# What runs there runs through this, so that its image is built, and uv's
# cache kept, in one way: the checks of make test-python
# (scripts/test-python.sh), and the end-to-end specs (e2e/run.sh).
#
# Its Python is derived, never defaulted: the oldest the root project
# supports, its `requires-python` floor, which must be written as
# `>=<major>.<minor>`.
#
# uv's cache outlives the container, under the XDG cache's
# xynolog-images/python, so a run downloads only what changed since the last
# one. CI's python job caches that directory.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
source "$ROOT/build-tools/container-runtime.sh"
RT="$(detect_container_runtime)"

options=()
while [[ $# -gt 0 && "$1" != -- ]]; do
  options+=("$1")
  shift
done
[[ $# -ge 2 ]] || {
  echo "usage: python-container.sh [<run option>...] -- <command> [<argument>...]" >&2
  exit 2
}
shift

python_floor="$(sed -n 's/^requires-python = ">=\([0-9][0-9]*\.[0-9][0-9]*\)"$/\1/p' "$ROOT/pyproject.toml")"
case "$python_floor" in
  '' | *"
"*)
    echo "python-container.sh: pyproject.toml states no one requires-python of the form >=<major>.<minor>" >&2
    exit 1
    ;;
esac

# What the build says goes where its caller reads no answer.
"$RT" build \
  --build-arg "PYTHON_FLOOR=$python_floor" \
  --tag xynolog-images-python-checks \
  --file "$ROOT/scripts/python-checks.Dockerfile" "$ROOT/scripts" >&2

cache="${XDG_CACHE_HOME:-$HOME/.cache}/xynolog-images/python"
mkdir -p "$cache"

exec "$RT" run --rm ${options[@]+"${options[@]}"} \
  --volume "$cache:/uv-cache" \
  --env UV_CACHE_DIR=/uv-cache \
  --env UV_PYTHON_DOWNLOADS=never \
  xynolog-images-python-checks "$@"
