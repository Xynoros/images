#!/usr/bin/env bash
# run.sh [<pytest's argument>...] — runs the end-to-end specs, in a container,
# against the stack whose gateway E2E_GATEWAY_URL names, signed in there as
# E2E_EMAIL with E2E_PASSWORD. They write to that knowledge base, and what they
# write stays in it.
#
#   e2e/run.sh                                  # every spec but the slow ones and those for two workers
#   e2e/run.sh specs/test_02_open_resource.py   # one of them
#   e2e/run.sh -m slow                          # the slow ones
#
# The container is the one the repository's Python runs in
# (scripts/python-container.sh). The suite's environment is made there for the
# run (sync.sh), with the SDK of the artifact bundle `make build` builds the
# images with: the one SDK_ARTIFACTS names, or the one the checkout SDK_REPO
# names resolves.
#
# The stack is at the container's localhost, as it is at this machine's: the
# container is on the host's network, or, under Apple's `container`, which has
# no such network, behind suite/localhost_bridge.py.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
source "$ROOT/build-tools/container-runtime.sh"
CONTAINER_RUNTIME="$(detect_container_runtime)"
export CONTAINER_RUNTIME
bundle="$(bash "$ROOT/build-tools/prepare-sdk-artifacts.sh" python)"

# testpaths gives way to a path among the arguments.
suite=(/venv/bin/pytest -o testpaths=specs --junit-xml=test-results/report.xml "$@")
network=(--network host)
if [[ "$CONTAINER_RUNTIME" == container ]]; then
  suite=(/venv/bin/python -m suite.localhost_bridge "${suite[@]}")
  network=()
fi

exec "$ROOT/scripts/python-container.sh" --memory 2g ${network[@]+"${network[@]}"} \
  --volume "$ROOT/e2e:/e2e" \
  --volume "$bundle:/sdk-bundle:ro" \
  --workdir /e2e \
  --env UV_PROJECT_ENVIRONMENT=/venv \
  --env E2E_GATEWAY_URL --env E2E_EMAIL --env E2E_PASSWORD \
  --env XYNOLOG_BUS_LOG \
  --env JAEGER_QUERY_URL --env JAEGER_SERVICES --env JAEGER_ATTACH \
  -- bash -euc './sync.sh /sdk-bundle; exec "$@"' bash "${suite[@]}"
