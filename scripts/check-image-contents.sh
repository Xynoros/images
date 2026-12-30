#!/bin/sh
# check-image-contents.sh <image> <runtime> <tools> — what no service's image
# has, looked for in a built one:
#
#   - source or build output: nothing that is Rust or TypeScript source, a
#     Cargo file, a build tree, node_modules or the spec (the spec is inside
#     the binary);
#   - Node: the image runs a binary, and carries no runtime to run anything
#     else;
#   - a shell, busybox, which is one and most of a system's programs too, or
#     what installs a package.
#
# <tools> is the directory where stage-busybox.sh has put what looks.
# check-gateway-image.sh and check-document-image.sh run it.
set -eu
USAGE="usage: check-image-contents.sh <image> <runtime> <tools>"
IMAGE="${1:?$USAGE}"
RT="${2:?$USAGE}"
TOOLS="${3:?$USAGE}"

# As root: the promise covers the whole image, including what the image's own
# user cannot read.
found=$("$RT" run --rm --user 0 -v "$TOOLS:/tools:ro" --entrypoint /tools/busybox "$IMAGE" sh -euc '
  /tools/busybox find / \( -path /proc -o -path /sys -o -path /dev -o -path /tools \) -prune -o \
    \( -name "*.rs" -o -name "Cargo.toml" -o -name "Cargo.lock" -o -name "*.ts" -o -name "*.js" -o -name "*.mjs" -o -name "*.cjs" \
       -o -name node \
       -o \( ! -type d \( -name busybox -o -name sh -o -name ash -o -name bash -o -name dash -o -name apk -o -name apk.static \) \) \
       -o \( -type d \( -name target -o -name node_modules -o -name specs \) \) \) -print')
if [ -n "$found" ]; then
  echo "✗ $IMAGE carries source, build output, Node, a shell or a package manager:"
  echo "$found" | head -20
  exit 1
fi
echo "✓ $IMAGE carries no source, no Node, no shell and no package manager"
