#!/usr/bin/env bash
# test-locked-down.sh — what a program that opens somebody else's file gets at
# once the file has taken it over (`make test-locked-down`), in the image that
# has those programs, the Smelter's, as `make smelter` built it.
#
# 1. The tests are built in the container of scripts/rust-checks-alpine.Dockerfile,
#    as scripts/test-rust.sh builds them for the same C library:
#    packages/rust/bounded-program/examples/locked_down.rs, which tries, and the
#    tests of packages/rust/pdfium and packages/rust/tesseract, which read
#    documents.
# 2. The image is run as the launcher runs it (scripts/launched-with.sh), under
#    its supervisor, with keys that open nothing and a check of its health each
#    second. Its issuer never answers, so the Smelter waits, or is started again.
# 3. In that container, as the image's own user: what tries runs, and may neither
#    read a process there nor write in its memory. Then the tests that read
#    documents do, with the image's own PDFium, Tesseract and xynolog-pdfium.
# 4. What tries runs once more in a container of its own, which has the
#    capabilities Docker gives one, as a service that has one to hand on.
# 5. The containers are removed by name when the run ends, however it ends.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"
source "$ROOT/build-tools/container-runtime.sh"
source "$ROOT/scripts/ci-image.sh"
RT="$(detect_container_runtime)"
[[ "$RT" == docker ]] || {
  echo "test-locked-down.sh runs on Docker, as CI does, which checks a container's health; here it is $RT" >&2
  exit 2
}
smelter_image="$(scripts/local-image.sh smelter)"
docker image inspect "$smelter_image" >/dev/null || {
  echo "There is no $smelter_image: \`make smelter\` builds it" >&2
  exit 2
}
checks_image="$(ci_image built rust-checks-alpine)"

bundle="$(bash "$ROOT/build-tools/prepare-sdk-artifacts.sh" rust)"
bash "$ROOT/build-tools/checkout-protocol.sh" "$bundle" "$ROOT/protocol"

cargo="xynolog-locked-down-cargo-$$"
smelter="xynolog-locked-down-smelter-$$"
capable="xynolog-locked-down-capable-$$"
work="$(mktemp -d "${TMPDIR:-/tmp}/xynolog-locked-down.XXXXXX")"
remove() {
  docker rm --force "$cargo" "$smelter" "$capable" >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap remove EXIT
mkdir "$work/cargo-local"
python3 "$ROOT/scripts/prepare-rust-sdk-artifacts.py" "$bundle" "$work/cargo-local"

cache="${XDG_CACHE_HOME:-$HOME/.cache}/xynolog-images/rust"
mkdir -p "$cache/registry" "$cache/target-alpine" "$cache/pdfium"

# Cargo names each test it has built on a line of its own.
docker run --rm --name "$cargo" --memory 6g \
  --volume "$ROOT:/source:ro" \
  --volume "$work/cargo-local:/sdk/cargo-local:ro" \
  --volume "$cache/registry:/usr/local/cargo/registry" \
  --volume "$cache/target-alpine:/target" \
  --volume "$cache/pdfium:/pdfium" \
  --env CARGO_TARGET_DIR=/target \
  --env CARGO_INCREMENTAL=0 \
  "$checks_image" \
  sh -euc '
    mkdir /tmp/images
    tar -C /source --exclude=.git --exclude=target --exclude=.claude --exclude=.local --exclude=node_modules -cf - . \
      | tar -C /tmp/images -xf -
    cp /sdk/cargo-local/config.toml /usr/local/cargo/config.toml
    sh /tmp/images/packages/rust/pdfium/fetch.sh /pdfium /opt/pdfium >&2
    ln -s /opt/pdfium/lib/libpdfium.so /usr/lib/libpdfium.so
    export RUSTFLAGS="-C target-feature=-crt-static" PDFIUM_DYNAMIC_LIB_PATH=/opt/pdfium/lib
    cd /tmp/images/packages/rust
    mkdir -p /target/tmp
    chmod 0777 /target/tmp
    cargo build --locked -p xynolog-bounded-program --example locked_down
    cargo test --locked --no-run -p xynolog-pdfium -p xynolog-tesseract --test "*" 2>&1' \
  | tee "$work/built"
mapfile -t tests < <(sed -n 's/^ *Executable .*(\(\/target\/.*\))$/\1/p' "$work/built")
[[ "${tests[*]}" == *extraction_cases* && "${tests[*]}" == *engine* ]] || {
  echo "Cargo named no tests that read documents: ${tests[*]}" >&2
  exit 1
}

# The program that the tests of PDFium run is the image's own.
docker run --rm --entrypoint cat "$smelter_image" /usr/local/bin/xynolog-pdfium >"$work/xynolog-pdfium"
chmod 0755 "$work/xynolog-pdfium"

port=9999
nobody="http://127.0.0.1:$port"
python3 - "$nobody" >"$work/smelter.json" <<'PYTHON'
import json
import sys

nobody = sys.argv[1]
print(
    json.dumps(
        {
            "kb": {"name": "example-kb", "domain": "example.github.io:example-kb"},
            "gatewayUrl": nobody,
            "identity": {"issuer": f"{nobody}/realms/xynolog"},
            "archivist": {"host": "127.0.0.1", "port": 1},
            "embedding": {"type": "ollama", "model": "nomic-embed-text", "baseUrl": nobody},
            "vectors": {"type": "qdrant", "host": "127.0.0.1", "port": 1, "tokenEnv": "QDRANT_TOKEN"},
            "chunking": {"chunkSize": 512, "overlap": 64},
            "pdfsAtOnce": 1,
            "cursorsPath": "/tmp/xynolog/smelter-cursors.json",
            "port": 24101,
            "logLevel": "info",
            "logFormat": "simple",
        }
    )
)
PYTHON
chmod 0644 "$work/smelter.json"

flags="$(scripts/launched-with.sh "$RT")"
read -r -a launched_with <<< "$flags"
docker run --detach --name "$smelter" "${launched_with[@]}" --network none --memory 4g --health-interval 1s \
  --env XYNOLOG_SUPERVISE=1 \
  --env XYNOLOG_OIDC_CLIENT_ID=xynolog-smelter \
  --env XYNOLOG_OIDC_CLIENT_SECRET=opens-nothing \
  --env QDRANT_TOKEN=opens-nothing \
  --volume "$work/smelter.json:/etc/xynolog/smelter.json:ro" \
  --volume "$ROOT:/tmp/images:ro" \
  --volume "$cache/target-alpine:/target:ro" \
  --volume "$cache/target-alpine/tmp:/target/tmp" \
  --volume "$work/xynolog-pdfium:/target/debug/xynolog-pdfium:ro" \
  "$smelter_image" >/dev/null
docker exec --detach "$smelter" /target/debug/examples/locked_down listens "$port"
status=0
docker exec "$smelter" /target/debug/examples/locked_down || status=1
for test in "${tests[@]}"; do
  docker exec "$smelter" "$test" || { echo "Failed in the Smelter's image: $test" >&2; status=1; }
done
docker run --rm --name "$capable" --network none --user 0 --volume "$cache/target-alpine:/target:ro" \
  --entrypoint /target/debug/examples/locked_down "$smelter_image" has-a-capability || status=1
# Whatever was tried, its supervisor is still there.
[[ "$(docker inspect --format '{{.State.Running}}' "$smelter")" == true ]] || status=1
if ((status)); then docker logs "$smelter" 2>&1 | tail -n 60 >&2; fi
exit "$status"
