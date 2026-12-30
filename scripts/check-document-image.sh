#!/bin/sh
# check-document-image.sh <service> <image> [runtime] — what the image of a
# Rust service that only reads a configuration document promises (the
# dispatcher's, the Archivist's, the Smelter's, the Weaver's, the Librarian's,
# the Worker's), checked against a built image:
#
#   1. No source, no Node, no shell and no package manager
#      (check-image-contents.sh).
#   2. Run as the image says, with no document mounted where its CMD tells it
#      to read one, it refuses promptly and by name — exit 1, naming the
#      document it cannot read — rather than waiting on a broker or a gateway.
#      Prompt is START_BOUND_MS, from spawning its command to its exit,
#      measured inside the container.
#   3. The Archivist's alone: it has the `git` program, which stages a file in
#      the knowledge base's directory, and trusts that directory whoever owns
#      it.
#   4. The Worker's alone: it has the `xynolog-pdfium` program, which loads
#      PDFium and says which one it is; and the `tesseract` program, with the
#      data of every language packages/rust/tesseract/languages.json names.
#
# The image has no shell, so what is measured in it here is run by a busybox
# that is mounted there (stage-busybox.sh).
#
# Run by the local-build session once every image is built, so nothing else builds
# while it times the refusal, and by the image publish workflow before it
# pushes.
set -eu

SERVICE="${1:?usage: check-document-image.sh <service> <image> [runtime]}"
IMAGE="${2:?usage: check-document-image.sh <service> <image> [runtime]}"
RT="${3:-docker}"
COMMAND=$(python3 "$(dirname "$0")/image_command.py" command "$SERVICE")
LAUNCHED_WITH=$("$(dirname "$0")/launched-with.sh" "$RT")

# The gateway image's start bound, read from check-gateway-image.sh, which
# states it and why: a refusal reads one file and exits, and takes no longer
# than a start.
START_BOUND_MS=$(sed -n 's/^START_BOUND_MS=\([0-9][0-9]*\)$/\1/p' "$(dirname "$0")/check-gateway-image.sh")
if [ -z "$START_BOUND_MS" ]; then
  echo "✗ $(dirname "$0")/check-gateway-image.sh states no START_BOUND_MS"
  exit 1
fi

TOOLS=$(mktemp -d /tmp/document-image-check.XXXXXX)
trap 'rm -rf "$TOOLS"' EXIT
"$(dirname "$0")/stage-busybox.sh" "$TOOLS" "$RT"
"$(dirname "$0")/check-image-contents.sh" "$IMAGE" "$RT" "$TOOLS"

# The script runs, and expands, inside the container: the command's output,
# then a last line of its exit status and how long it ran.
# shellcheck disable=SC2016,SC2086
out=$("$RT" run --rm $LAUNCHED_WITH -v "$TOOLS:/tools:ro" --entrypoint /tools/busybox -e COMMAND="$COMMAND" "$IMAGE" sh -c '
  read spawned _ < /proc/uptime
  # shellcheck disable=SC2086
  /usr/local/bin/supervise $COMMAND 2>&1
  status=$?
  read exited _ < /proc/uptime
  /tools/busybox awk -v from="$spawned" -v to="$exited" -v status="$status" "BEGIN { printf \"\\n%d %d\", status, (to - from) * 1000 }"')
log=$(echo "$out" | sed '$d')
last=$(echo "$out" | tail -1)
status=${last% *}
ms=${last#* }
if [ "$status" != 1 ]; then
  echo "✗ $IMAGE with no document exited $status, not 1:"
  echo "$log"
  exit 1
fi
if ! echo "$log" | grep -qF "Cannot read the $SERVICE's configuration document"; then
  echo "✗ $IMAGE with no document did not refuse by name:"
  echo "$log"
  exit 1
fi
echo "✓ $IMAGE with no document refuses by name: $(echo "$log" | head -1)"
if [ "$ms" -gt "$START_BOUND_MS" ]; then
  echo "✗ $IMAGE refused ${ms} ms after its command started; the bound is ${START_BOUND_MS} ms"
  exit 1
fi
echo "✓ $IMAGE refused ${ms} ms after its command started (bound ${START_BOUND_MS} ms)"

# As the image's own user, in the directory the image keeps for the knowledge
# base.
if [ "$SERVICE" = archivist ]; then
  # shellcheck disable=SC2016,SC2086
  if ! answer=$("$RT" run --rm $LAUNCHED_WITH -v "$TOOLS:/tools:ro" --entrypoint /tools/busybox "$IMAGE" sh -euc '
    git init --quiet
    echo text >file
    git add file
    git rev-parse --git-dir
    git rm --quiet --cached file
    git config --get safe.directory
    git --version' 2>&1); then
    echo "✗ $IMAGE has no git program that stages a file in a knowledge base whoever owns it:"
    echo "$answer"
    exit 1
  fi
  echo "✓ $IMAGE has the git program, and it stages a file: $(echo "$answer" | tail -1)"
fi

# What follows is promised of the worker's image alone.
if [ "$SERVICE" != worker ]; then
  exit 0
fi

# The program's version names the PDFium it has loaded. It is run as the Worker
# runs it, with no variable set. An answer begins with its length, in bytes
# that are no text.
# shellcheck disable=SC2086
answer=$("$RT" run --rm $LAUNCHED_WITH -v "$TOOLS:/tools:ro" --entrypoint /tools/busybox "$IMAGE" env -i /usr/local/bin/xynolog-pdfium version 2>&1 | tr -d '\000') || true
version=$(echo "$answer" | grep -ao '[0-9][0-9.]*+pdfium-render-[0-9.]*') || true
if [ -z "$version" ]; then
  echo "✗ $IMAGE has no xynolog-pdfium program that says which PDFium it has:"
  echo "$answer"
  exit 1
fi
echo "✓ $IMAGE has the xynolog-pdfium program, with PDFium $version"

# The program names the directory of its data, and then each language it has
# data for, on a line of its own.
# shellcheck disable=SC2086
if ! listed=$("$RT" run --rm $LAUNCHED_WITH --entrypoint tesseract "$IMAGE" --list-langs 2>&1); then
  echo "✗ $IMAGE has no tesseract program that lists its data:"
  echo "$listed"
  exit 1
fi
languages=$(python3 -c '
import json, sys
languages = json.load(open(sys.argv[1]))["languages"]
print("\n".join(name for data in languages.values() for name in data))
' "$(dirname "$0")/../packages/rust/tesseract/languages.json")
for name in $languages; do
  if ! echo "$listed" | grep -qx "$name"; then
    echo "✗ $IMAGE has the tesseract program, and no $name data for it:"
    echo "$listed"
    exit 1
  fi
done
echo "✓ $IMAGE has the tesseract program with the data of every language: $(echo "$listed" | head -1)"
