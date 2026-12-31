# Xynolog Images

This repository builds and publishes the container images of Xynolog's services for macOS, Linux, and Windows container hosts.

## Images

| Image | Source | Default port | Purpose |
| --- | --- | ---: | --- |
| `ghcr.io/xynoros/xynolog-gateway` | [gateway](gateway/) | 4000 | Authenticated API and content gateway |
| `ghcr.io/xynoros/xynolog-archivist` | [archivist](archivist/) | 24103 | Record storage and browse operations |
| `ghcr.io/xynoros/xynolog-dispatcher` | [dispatcher](dispatcher/) | 24105 | Job queue and lifecycle operations |
| `ghcr.io/xynoros/xynolog-librarian` | [librarian](librarian/) | 24104 | Search and context assembly |
| `ghcr.io/xynoros/xynolog-smelter` | [smelter](smelter/) | 24101 | Content extraction and embedding |
| `ghcr.io/xynoros/xynolog-weaver` | [weaver](weaver/) | 24102 | Knowledge graph projection |
| `ghcr.io/xynoros/xynolog-worker` | [worker](worker/) | 24100 | Asynchronous detection, generation, and inference |

## Build locally

A root Makefile is the primary build interface. Install Docker, Podman, or Apple Container, then run:

```sh
make help
make build
make gateway
make clean
```

Builds are local and are not pushed. `CONTAINER_RUNTIME` can select an installed runtime explicitly, for example `CONTAINER_RUNTIME=docker make build`.

## Repository layout

Each top-level service directory contains its image source and Dockerfile. `shared/` contains runtime files copied into images. `e2e/`, `tests/`, and `scripts/` hold image integration coverage and tooling.

`packages/` holds the Rust workspace the images build from. `protocol/` is not part of the repository: a build checks Protocol out there, at the commit the SDK bundle of `upstream.lock.json` records (`build-tools/checkout-protocol.sh`).

## Publishing

Images are published to GitHub Container Registry by `.github/workflows/publish-service-images.yml`. Published images are multi-architecture OCI images and use the `xynolog-*` image names.
