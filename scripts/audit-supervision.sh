#!/bin/bash
set -euo pipefail

# Audit: every service image is supervision-CAPABLE and orchestrator-native.
#
# The image half of a split gate. Supervision is decided per RUN by the
# launcher (XYNOLOG_SUPERVISE), so this gate can only prove an image is
# CAPABLE of it: tini as PID 1, a boot entrypoint that branches on the flag,
# the shared supervisor on board, and a conventional exec-form CMD (the
# service's binary) — the single statement of what the image runs, in both
# modes. The launcher half (launcher_test.go) proves local runs actually pass
# the flag; landing one half without the other is silent unsupervised operation.
#
# The supervisor is at one path in every image, /usr/local/bin/supervise,
# which boot.sh execs: the Rust supervisor, copied there from each image's
# `supervisor` stage (packages/rust/supervisor, built alike in every Rust
# image: lint:rust-images). An image whose service opens strangers' files lets
# its user run the supervisor and not read it (`--chmod=0711`).
#
# Also fails on: a file named supervise*.sh, or a second copy of boot.sh (two
# supervisors is two policies), a CMD that runs the supervisor directly (it
# defeats every orchestrator's restart policy), and any mention of
# SUPERVISE_ENTRY (the entry path lives in CMD alone).
#
# Exit code: 0 if clean, 1 if violations found.

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

BOOT="shared/boot.sh"
SUPERVISE="/usr/local/bin/supervise"
BINARY_COPY="COPY --from=supervisor( --chmod=0711)? /xynolog-supervisor $SUPERVISE"
# No exemption list, deliberately. Every service image is supervised; an
# exemption list is where the next one would hide.

FAIL=0
[ -f "$BOOT" ]   || { echo "❌ supervision: $BOOT is missing"; FAIL=1; }

# boot.sh execs the one path, and names no shell before it.
if ! sed 's/^[[:space:]]*//' "$BOOT" | grep -qxF "exec $SUPERVISE \"\$@\""; then
  echo "❌ supervision: $BOOT does not exec $SUPERVISE \"\$@\""
  FAIL=1
fi

scripts=$(git ls-files ':(glob)**/supervise*.sh')
if [ -n "$scripts" ]; then
  echo "❌ supervision: $(echo "$scripts" | wc -l | tr -d ' ') file(s) named supervise*.sh — the Rust supervisor is the only one; two supervisors is two policies"
  echo "$scripts" | sed 's/^/     /'
  FAIL=1
fi
boots=$(git ls-files ':(glob)**/boot*.sh' | grep -vxF "$BOOT" || true)
if [ -n "$boots" ]; then
  echo "❌ supervision: $(echo "$boots" | wc -l | tr -d ' ') copy/copies of boot.sh outside shared/ — two supervisors is two policies"
  echo "$boots" | sed 's/^/     /'
  FAIL=1
fi

checked=0
for df in */Dockerfile; do
  checked=$((checked + 1))

  grep -qxE "$BINARY_COPY" "$df" || { echo "❌ supervision: $df does not $BINARY_COPY"; FAIL=1; }
  grep -qxF "COPY $BOOT /usr/local/bin/boot.sh" "$df" || { echo "❌ supervision: $df does not COPY $BOOT /usr/local/bin/boot.sh"; FAIL=1; }
  # Its own Dockerfile installs tini, or the one its last stage is FROM does.
  installs=$(python3 scripts/image_arguments.py recipe "$(dirname "$df")" | jq -r '.installs[]')
  # shellcheck disable=SC2086 # a path a word
  grep -qE '^RUN .*apk add [^&|;]*tini' $installs || { echo "❌ supervision: neither $df nor what it is FROM installs tini"; FAIL=1; }

  # PID 1 is tini, exec'ing the shared boot script.
  if ! grep -qE '^ENTRYPOINT \["/sbin/tini", "--", "/usr/local/bin/boot\.sh"\]$' "$df"; then
    echo "❌ supervision: $df has no tini→boot ENTRYPOINT"
    FAIL=1
  fi

  # CMD is the conventional exec form a Kubernetes user expects to see, and
  # the ONLY statement of the entry path.
  if ! grep -qE '^CMD \["/usr/local/bin/[a-z-]+"(, "[^"]+")*\]$' "$df"; then
    echo "❌ supervision: $df has no exec-form CMD [\"/usr/local/bin/<binary>\", <args>...]"
    FAIL=1
  fi
  if sed -n '/^CMD/,$p' "$df" | grep -qF "$SUPERVISE\""; then
    echo "❌ supervision: $df runs the supervisor from CMD; supervision is the launcher's per-run decision"
    FAIL=1
  fi
  if grep -q "SUPERVISE_ENTRY" "$df"; then
    echo "❌ supervision: $df mentions SUPERVISE_ENTRY; the entry path is stated once, in CMD"
    FAIL=1
  fi

  for var in SUPERVISE_NAME SUPERVISE_PROBE; do
    grep -q "$var" "$df" || { echo "❌ supervision: $df sets no $var"; FAIL=1; }
  done
done

if [ "$FAIL" -eq 0 ]; then
  echo "✅ supervision clean ($checked service images: tini→boot ENTRYPOINT, exec-form CMD, the Rust supervisor at $SUPERVISE)"
fi
exit "$FAIL"
