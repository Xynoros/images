#!/bin/sh
# check-service-image.sh <service> <image> [runtime] — what a service's image
# promises, checked against a built image: the gateway's by
# check-gateway-image.sh, and every other's by check-document-image.sh.
#
# CI runs it on every image it builds, and the image publish workflow on each
# before it pushes it. Both run it once their job has built its images, so
# nothing else builds while it times a start.
set -eu

USAGE="usage: check-service-image.sh <service> <image> [runtime]"
SERVICE="${1:?$USAGE}"
IMAGE="${2:?$USAGE}"
RT="${3:-docker}"

if [ "$SERVICE" = gateway ]; then
  exec "$(dirname "$0")/check-gateway-image.sh" "$IMAGE" "$RT"
fi
exec "$(dirname "$0")/check-document-image.sh" "$SERVICE" "$IMAGE" "$RT"
