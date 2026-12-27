#!/usr/bin/env bash
# sync.sh <SDK bundle> — makes the suite's environment, at .venv or where
# UV_PROJECT_ENVIRONMENT says: what uv.lock locks, and the Python SDK of an SDK
# artifact bundle, which `build-tools/prepare-sdk-artifacts.sh python` prints.
#
# The SDK is not in the lock: each commit of it is another wheel, and the one
# wanted is the one the images are built with. It is installed without what it
# requires, and `uv pip check` holds the lock to that, so it fails when an SDK
# requires a package pyproject.toml doesn't name, or a version the lock doesn't
# have. Name the package there, or not, and run `uv lock --upgrade`.
#
# A plain `uv sync` or `uv run` takes the SDK out again: run what is in .venv
# by its own path (`.venv/bin/pytest`), or with `uv run --no-sync`.
set -euo pipefail

[[ $# -eq 1 && -d "$1/python" ]] || {
  echo "usage: sync.sh <SDK artifact bundle with the Python SDK in it>" >&2
  exit 2
}
wheels=("$(cd "$1/python" && pwd -P)"/xynolog-*.whl)

cd "$(dirname "${BASH_SOURCE[0]}")"
# Named to `uv pip`, which otherwise takes whichever environment is active.
environment="${UV_PROJECT_ENVIRONMENT:-.venv}"
uv sync --locked --quiet
uv pip install --quiet --python "$environment" --no-deps "${wheels[@]}"
uv pip check --quiet --python "$environment"
