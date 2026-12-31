#!/bin/bash
set -euo pipefail

# Audit: every service image is supervision-CAPABLE and orchestrator-native.
#
# The image half of a split gate. Supervision is decided per RUN by the
# launcher (XYNOLOG_SUPERVISE), so this gate can only prove an image is
# CAPABLE of it: tini as PID 1, which starts the supervisor
# (packages/rust/supervisor, which becomes the CMD where the flag is not set),
# and a conventional exec-form CMD (the service's binary) — the single
# statement of what the image runs, in both modes. The launcher half
# (launcher_test.go) proves local runs actually pass the flag; landing one half
# without the other is silent unsupervised operation.
#
# The supervisor is at one path in every image, /usr/local/bin/supervise,
# copied there from each image's `supervisor` stage, which is built alike in
# every Rust image (lint:rust-images). The image's user may run it and not read
# it. It checks the service's health too: the HEALTHCHECK runs it, with
# `--probe`, and the address it asks is stated once, in SUPERVISE_PROBE.
#
# No image has a shell: its last stage, and that of the runtime image it is
# FROM, copies files and runs nothing, and the runtime image's is FROM scratch
# (scripts/image_arguments.py refuses another; lint:notice refuses a RUN).
#
# Also fails on: a file named supervise*.sh or boot*.sh (two supervisors is two
# policies), a CMD that runs the supervisor directly (it defeats every
# orchestrator's restart policy), and any mention of SUPERVISE_ENTRY (the entry
# path lives in CMD alone).
#
# Exit code: 0 if clean, 1 if violations found.

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

SUPERVISE="/usr/local/bin/supervise"
BINARY_COPY="COPY --from=supervisor --chmod=0711 /xynolog-supervisor $SUPERVISE"
# No exemption list, deliberately. Every service image is supervised; an
# exemption list is where the next one would hide.

FAIL=0
scripts=$(git ls-files ':(glob)**/supervise*.sh' ':(glob)**/boot*.sh')
if [ -n "$scripts" ]; then
  echo "❌ supervision: $(echo "$scripts" | wc -l | tr -d ' ') file(s) named supervise*.sh or boot*.sh — the Rust supervisor is the only one, and is what tini starts; two supervisors is two policies"
  echo "$scripts" | sed 's/^/     /'
  FAIL=1
fi

checked=0
for df in */Dockerfile; do
  checked=$((checked + 1))

  grep -qxF "$BINARY_COPY" "$df" || { echo "❌ supervision: $df does not $BINARY_COPY"; FAIL=1; }
  # tini is among the packages the image it is FROM is filled with.
  recipe=$(python3 scripts/image_arguments.py recipe "$(dirname "$df")")
  runtime=$(echo "$recipe" | jq -r '.installs[1]')
  tr '\n' ' ' <"$runtime" | grep -qE 'RUN sh /fill\.sh /image ([^&;]* )?tini ' || { echo "❌ supervision: $runtime, which $df is FROM, is not filled with tini"; FAIL=1; }

  # PID 1 is tini, exec'ing the supervisor.
  if ! grep -qxF "ENTRYPOINT [\"/sbin/tini\", \"--\", \"$SUPERVISE\"]" "$df"; then
    echo "❌ supervision: $df has no tini→supervisor ENTRYPOINT"
    FAIL=1
  fi

  # The health check is the supervisor's, and states no address of its own.
  checks=$(python3 scripts/image_command.py healthcheck "$(dirname "$df")") || FAIL=1
  if [ "$checks" != "$SUPERVISE --probe" ]; then
    echo "❌ supervision: $df's HEALTHCHECK is not [\"$SUPERVISE\", \"--probe\"]"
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

  grep -qE '^(ENV | +)SUPERVISE_NAME=[a-z-]+( \\)?$' "$df" || { echo "❌ supervision: $df sets no SUPERVISE_NAME"; FAIL=1; }
  [ "$(grep -cE '^(ENV | +)SUPERVISE_PROBE=http://localhost:[0-9]+/[a-z/]+( \\)?$' "$df")" -eq 1 ] || { echo "❌ supervision: $df does not set SUPERVISE_PROBE once, to an address on localhost"; FAIL=1; }
  [ "$(grep -c 'localhost:' "$df")" -eq 1 ] || { echo "❌ supervision: $df states an address on localhost besides SUPERVISE_PROBE"; FAIL=1; }
done

if [ "$FAIL" -eq 0 ]; then
  echo "✅ supervision clean ($checked service images: tini→supervisor ENTRYPOINT, exec-form CMD, the supervisor's HEALTHCHECK)"
fi
exit "$FAIL"
