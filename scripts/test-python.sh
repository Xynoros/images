#!/usr/bin/env bash
# test-python.sh [<project>...] — each Python project's checks
# (`make test-python`): its type checks (mypy and pyright, as its
# pyproject.toml configures them), its lints and format (ruff), and its tests
# (pytest). The projects are the directories that hold a pyproject.toml, or
# those named.
#
# They run in the container of scripts/python-container.sh: the oldest Python
# the root project supports, and uv. Each runs on a copy of the checkout, with
# Protocol checked out at `protocol/` from the SDK bundle, whose tables the
# tests read.
# Each project's environment is exactly its uv.lock (`--locked`), or what a
# sync.sh of its own makes of that lock and the SDK bundle: the end-to-end
# suite's has the Python SDK in it. Every check of every project runs, and the
# run fails if any did.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"

if (( $# )); then
  projects=("$@")
else
  projects=()
  while IFS= read -r manifest; do
    projects+=("$(dirname "$manifest")")
  done < <(git ls-files '*pyproject.toml')
fi
for project in "${projects[@]}"; do
  [[ -f "$project/pyproject.toml" && -f "$project/uv.lock" ]] || {
    echo "test-python.sh: $project has no pyproject.toml and uv.lock" >&2
    exit 2
  }
done

bundle="$(bash build-tools/prepare-sdk-artifacts.sh python)"
bash build-tools/checkout-protocol.sh "$bundle" protocol

scripts/python-container.sh --memory 6g \
  --volume "$ROOT:/source:ro" \
  --volume "$bundle:/sdk-bundle:ro" \
  -- bash -euc '
    mkdir /tmp/images
    tar -C /source --exclude=.git --exclude=.claude --exclude=.local --exclude=.venv --exclude=node_modules -cf - . \
      | tar -C /tmp/images -xf -
    status=0
    for project in "$@"; do
      echo "==> $project"
      cd "/tmp/images/$project"
      sync=(uv sync --locked --quiet)
      if [[ -f sync.sh ]]; then sync=(./sync.sh /sdk-bundle); fi
      if "${sync[@]}"; then
        uv run --no-sync mypy || status=1
        uv run --no-sync pyright || status=1
        uv run --no-sync ruff check || status=1
        uv run --no-sync ruff format --check || status=1
        uv run --no-sync pytest || status=1
      else
        status=1
      fi
    done
    exit "$status"' bash "${projects[@]}"
