#!/bin/sh
# check-gateway-image.sh <image> [runtime] — what the gateway image promises,
# checked against a built image:
#
#   1. No source, no Node, no shell and no package manager
#      (check-image-contents.sh).
#   2. It starts quickly: from spawning the image's command to its first
#      /api/health 200, inside the container, under START_BOUND_MS. The same
#      span the conformance harness records; the runtime's own start is not in it.
#      Its document is mounted where the image says the gateway reads it (the
#      path its CMD passes to --config), as the launcher mounts it.
#   3. Its HEALTHCHECK passes against the serving gateway: the command
#      gateway/Dockerfile declares, read from there (image_command.py), with
#      the variables the image has.
#
# The image has no shell, so what runs in it here is run by a busybox that is
# mounted there (stage-busybox.sh).
#
# Run by the local-build session once every image is built, so nothing else builds
# while it times the start, and by the image publish workflow before it
# pushes, in a job that builds this image alone.
set -eu

IMAGE="${1:?usage: check-gateway-image.sh <image> [runtime]}"
RT="${2:-docker}"
LAUNCHED_WITH=$("$(dirname "$0")/launched-with.sh" "$RT")
HEALTHCHECK=$(python3 "$(dirname "$0")/image_command.py" healthcheck gateway)
DOCUMENT=$(python3 "$(dirname "$0")/image_command.py" document gateway)

# Set from the start times the conformance harness measured for both gateways
# before the cutover: the Rust gateway served within 68 ms of spawning, the
# TypeScript one within 649 ms (367 ms median). Four times the Rust gateway's
# slowest, and under the TypeScript gateway's median. A wall-clock bound:
# timed beside a build, the same image measures three times its quiet start.
# check-document-image.sh reads it from here.
START_BOUND_MS=300

STAGE=$(mktemp -d /tmp/gateway-image-check.XXXXXX)
trap 'rm -rf "$STAGE"' EXIT
mkdir "$STAGE/tools"
"$(dirname "$0")/stage-busybox.sh" "$STAGE/tools" "$RT"
"$(dirname "$0")/check-image-contents.sh" "$IMAGE" "$RT" "$STAGE/tools"

# A document for one gateway on its own plane. Its issuer and Archivist are
# never dialled before the first request that needs them, so none is running.
# Written on the host and readable by the image's user, whatever uid that is.
cat > "$STAGE/gateway.json" <<DOC
{"kb":{"name":"Image check","domain":"image-check.example"},"port":4000,"publicUrl":"http://localhost:4000",
 "identity":{"issuer":"http://127.0.0.1:1","subjectClaim":"sub"},"archivist":{"host":"127.0.0.1","port":1},
 "signal":{"type":"in-process"},"logLevel":"warn","logFormat":"json",
 "capacity":{"queuedBytes":1073741824,"connections":52428}}
DOC
chmod 0755 "$STAGE"
chmod 0644 "$STAGE/gateway.json"

# The script runs, and expands, inside the container.
# shellcheck disable=SC2016,SC2086
set +e
ms=$("$RT" run --rm $LAUNCHED_WITH --entrypoint /tools/busybox \
  -v "$STAGE/tools:/tools:ro" \
  -v "$STAGE/gateway.json:$DOCUMENT:ro" \
  -e JWT_SECRET=image-check-image-check-image-check-image-check \
  -e XYNOLOG_OIDC_CLIENT_ID=xynolog-gateway \
  -e XYNOLOG_OIDC_CLIENT_SECRET=image-check \
  -e HEALTHCHECK="$HEALTHCHECK" \
  -e DOCUMENT="$DOCUMENT" \
  "$IMAGE" sh -c '
  read spawned _ < /proc/uptime
  /usr/local/bin/supervise /usr/local/bin/xynolog-gateway --config "$DOCUMENT" >/tmp/gateway.log 2>&1 &
  tries=0
  until /tools/busybox wget -q -O /dev/null http://127.0.0.1:4000/api/health 2>/dev/null; do
    tries=$((tries + 1))
    if [ "$tries" -gt 200 ]; then /tools/busybox cat /tmp/gateway.log >&2; exit 3; fi
    /tools/busybox sleep 0.05
  done
  read served _ < /proc/uptime
  $HEALTHCHECK >&2 || exit 4
  /tools/busybox awk -v from="$spawned" -v to="$served" "BEGIN { printf \"%d\", (to - from) * 1000 }"')
status=$?
set -e
case $status in
  0) ;;
  4)
    echo "✗ $IMAGE serves /api/health, but its HEALTHCHECK fails: $HEALTHCHECK"
    exit 1
    ;;
  *)
    echo "✗ $IMAGE did not serve /api/health within 10 s"
    exit 1
    ;;
esac
echo "✓ $IMAGE passes its HEALTHCHECK: $HEALTHCHECK"
if [ "$ms" -gt "$START_BOUND_MS" ]; then
  echo "✗ $IMAGE served /api/health ${ms} ms after its command started; the bound is ${START_BOUND_MS} ms"
  exit 1
fi
echo "✓ $IMAGE served /api/health ${ms} ms after its command started (bound ${START_BOUND_MS} ms)"
