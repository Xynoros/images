# check=skip=InvalidDefaultArgInFrom
# The Worker's image, built from the repository root. worker/README.md says what
# it carries. scripts/image_arguments.py prints the images it is built from,
# each an argument with no default.
ARG RUST_BUILDER_IMAGE
ARG RUNTIME_WORKER_IMAGE
ARG TYPST_IMAGE
ARG SDK_ARTIFACT_BUNDLE

# The toolchain (chef), the workspace's source with cargo-chef's recipe of it
# (planner), and the supervisor (supervisor) are the same in each Rust
# service's Dockerfile; so is the builder of each image whose builder builds
# the same binaries (lint:rust-images). All seven build the seven binaries, in
# one compile.
# An image built after, or beside, another reuses what they share instead of
# compiling it again.
# The toolchain is packages/rust/builder.Dockerfile's, at the channel
# rust-toolchain.toml names.
FROM ${RUST_BUILDER_IMAGE} AS chef
WORKDIR /build

# The workspace's source, and the recipe cargo-chef reads from it: its members'
# manifests and the lockfile. A change to the source alone leaves the recipe as
# it was.
FROM chef AS planner
COPY version.json ./
# The workspace (packages/rust/Cargo.toml): cargo loads every member
# to build any one of them, so each member's crate is copied.
COPY packages/rust/Cargo.toml packages/rust/Cargo.lock packages/rust/
COPY archivist/Cargo.toml archivist/
COPY archivist/src archivist/src
COPY gateway/Cargo.toml gateway/
COPY gateway/src gateway/src
COPY dispatcher/Cargo.toml dispatcher/
COPY dispatcher/src dispatcher/src
COPY smelter/Cargo.toml smelter/
COPY smelter/src smelter/src
COPY librarian/Cargo.toml librarian/
COPY librarian/src librarian/src
COPY weaver/Cargo.toml weaver/
COPY weaver/src weaver/src
COPY worker/Cargo.toml worker/
COPY worker/src worker/src
COPY packages/rust/archivist-answers/Cargo.toml packages/rust/archivist-answers/
COPY packages/rust/archivist-answers/src packages/rust/archivist-answers/src
COPY packages/rust/archivist-record/Cargo.toml packages/rust/archivist-record/
COPY packages/rust/archivist-record/src packages/rust/archivist-record/src
COPY packages/rust/archivist-staging/Cargo.toml packages/rust/archivist-staging/
COPY packages/rust/archivist-staging/src packages/rust/archivist-staging/src
COPY packages/rust/bolt/Cargo.toml packages/rust/bolt/
COPY packages/rust/bolt/src packages/rust/bolt/src
COPY packages/rust/bounded-program/Cargo.toml packages/rust/bounded-program/
COPY packages/rust/bounded-program/src packages/rust/bounded-program/src
COPY packages/rust/core/Cargo.toml packages/rust/core/
COPY packages/rust/core/src packages/rust/core/src
COPY packages/rust/dispatcher-handlers/Cargo.toml packages/rust/dispatcher-handlers/
COPY packages/rust/dispatcher-handlers/src packages/rust/dispatcher-handlers/src
COPY packages/rust/dispatcher-jetstream/Cargo.toml packages/rust/dispatcher-jetstream/
COPY packages/rust/dispatcher-jetstream/src packages/rust/dispatcher-jetstream/src
COPY packages/rust/gateway-nats/Cargo.toml packages/rust/gateway-nats/
COPY packages/rust/gateway-nats/src packages/rust/gateway-nats/src
COPY packages/rust/gateway-routes/Cargo.toml packages/rust/gateway-routes/
COPY packages/rust/gateway-routes/src packages/rust/gateway-routes/src
COPY packages/rust/gateway-signal/Cargo.toml packages/rust/gateway-signal/
COPY packages/rust/gateway-signal/src packages/rust/gateway-signal/src
COPY packages/rust/graph/Cargo.toml packages/rust/graph/
COPY packages/rust/graph/src packages/rust/graph/src
COPY packages/rust/graph-drivers/Cargo.toml packages/rust/graph-drivers/
COPY packages/rust/graph-drivers/src packages/rust/graph-drivers/src
COPY packages/rust/http-service/Cargo.toml packages/rust/http-service/
COPY packages/rust/http-service/src packages/rust/http-service/src
COPY packages/rust/inference/Cargo.toml packages/rust/inference/
COPY packages/rust/inference/src packages/rust/inference/src
COPY packages/rust/inference-drivers/Cargo.toml packages/rust/inference-drivers/
COPY packages/rust/inference-drivers/src packages/rust/inference-drivers/src
COPY packages/rust/librarian-answers/Cargo.toml packages/rust/librarian-answers/
COPY packages/rust/librarian-answers/src packages/rust/librarian-answers/src
COPY packages/rust/logging/Cargo.toml packages/rust/logging/
COPY packages/rust/logging/src packages/rust/logging/src
COPY packages/rust/observability/Cargo.toml packages/rust/observability/
COPY packages/rust/observability/src packages/rust/observability/src
COPY packages/rust/pdf-text/Cargo.toml packages/rust/pdf-text/
COPY packages/rust/pdf-text/src packages/rust/pdf-text/src
COPY packages/rust/pdfium/Cargo.toml packages/rust/pdfium/
COPY packages/rust/pdfium/src packages/rust/pdfium/src
COPY packages/rust/pdfium-reader/Cargo.toml packages/rust/pdfium-reader/
COPY packages/rust/pdfium-reader/src packages/rust/pdfium-reader/src
COPY packages/rust/service/Cargo.toml packages/rust/service/
COPY packages/rust/service/src packages/rust/service/src
COPY packages/rust/service-account/Cargo.toml packages/rust/service-account/
COPY packages/rust/service-account/src packages/rust/service-account/src
COPY packages/rust/smelter-follow/Cargo.toml packages/rust/smelter-follow/
COPY packages/rust/smelter-follow/src packages/rust/smelter-follow/src
COPY packages/rust/steward/Cargo.toml packages/rust/steward/
COPY packages/rust/steward/src packages/rust/steward/src
COPY packages/rust/supervisor/Cargo.toml packages/rust/supervisor/
COPY packages/rust/supervisor/src packages/rust/supervisor/src
COPY packages/rust/tesseract/Cargo.toml packages/rust/tesseract/languages.json packages/rust/tesseract/
COPY packages/rust/tesseract/src packages/rust/tesseract/src
COPY packages/rust/text/Cargo.toml packages/rust/text/
COPY packages/rust/text/src packages/rust/text/src
COPY packages/rust/typst/Cargo.toml packages/rust/typst/
COPY packages/rust/typst/src packages/rust/typst/src
COPY packages/rust/vectors/Cargo.toml packages/rust/vectors/
COPY packages/rust/vectors/src packages/rust/vectors/src
COPY packages/rust/vectors-drivers/Cargo.toml packages/rust/vectors-drivers/
COPY packages/rust/vectors-drivers/src packages/rust/vectors-drivers/src
COPY packages/rust/weaver-follow/Cargo.toml packages/rust/weaver-follow/
COPY packages/rust/weaver-follow/src packages/rust/weaver-follow/src
COPY packages/rust/worker-agent/Cargo.toml packages/rust/worker-agent/
COPY packages/rust/worker-agent/src packages/rust/worker-agent/src
COPY packages/rust/worker-jobs/Cargo.toml packages/rust/worker-jobs/
COPY packages/rust/worker-jobs/src packages/rust/worker-jobs/src
WORKDIR /build/packages/rust
RUN cargo chef prepare --recipe-path /recipe.json

# The supervisor (packages/rust/supervisor), which boot.sh runs the service
# under when the launcher sets XYNOLOG_SUPERVISE: built here alone, static, so
# every Rust image carries the same program, whatever its own builder links.
# Its dependencies compile first, from the recipe, and the binary after, from
# the source. No --locked on the cook, for the reason the builder gives; the
# build is --locked against the repository's Cargo.lock.
FROM chef AS supervisor
ARG SDK_ARTIFACT_BUNDLE
COPY .local/sdk-artifacts/${SDK_ARTIFACT_BUNDLE}/cargo-local /sdk/cargo-local
COPY .local/sdk-artifacts/${SDK_ARTIFACT_BUNDLE}/cargo-local/config.toml /usr/local/cargo/config.toml
COPY --from=planner /recipe.json /recipe.json
WORKDIR /build/packages/rust
RUN cargo chef cook --release -p xynolog-supervisor --recipe-path /recipe.json
COPY --from=planner /build /build
RUN cargo auditable build --release --locked -p xynolog-supervisor && \
    cp target/release/xynolog-supervisor / && \
    rm -rf target

# The dependencies compile first, from the recipe, and the binaries after,
# from the source. The registry and target/ stay in the layers, which is what
# a build cache keeps; the last step removes target/ once the binaries are out
# of it.
FROM chef AS builder
ARG SDK_ARTIFACT_BUNDLE
COPY .local/sdk-artifacts/${SDK_ARTIFACT_BUNDLE}/cargo-local /sdk/cargo-local
COPY .local/sdk-artifacts/${SDK_ARTIFACT_BUNDLE}/cargo-local/config.toml /usr/local/cargo/config.toml
COPY --from=planner /recipe.json /recipe.json
WORKDIR /build/packages/rust
# No --locked: cargo-chef 0.1.78 writes each member's lockfile entry as 0.0.1
# and leaves its manifest, which names no version, at cargo's 0.0.0, so the
# skeleton's lockfile is never current. The build below is --locked against
# the repository's Cargo.lock.
RUN cargo chef cook --release -p xynolog-archivist -p xynolog-dispatcher -p xynolog-gateway -p xynolog-librarian -p xynolog-smelter -p xynolog-weaver -p xynolog-worker --recipe-path /recipe.json
COPY --from=planner /build /build
RUN cargo auditable build --release --locked -p xynolog-archivist -p xynolog-dispatcher -p xynolog-gateway -p xynolog-librarian -p xynolog-smelter -p xynolog-weaver -p xynolog-worker && \
    cp target/release/xynolog-archivist target/release/xynolog-dispatcher target/release/xynolog-gateway target/release/xynolog-librarian target/release/xynolog-smelter target/release/xynolog-weaver target/release/xynolog-worker / && \
    rm -rf target

# PDFium whole, as packages/rust/pdfium/pdfium.json pins it. The program below
# links it, and the image ships it.
FROM chef AS pdfium
COPY packages/rust/pdfium/pdfium.json packages/rust/pdfium/fetch.sh /pdfium/
RUN sh /pdfium/fetch.sh /tmp /opt/pdfium

# The language data `tesseract` reads with, and its LICENSE, as
# packages/rust/tesseract/languages.json pins them.
FROM chef AS tessdata-fast
COPY packages/rust/tesseract/languages.json packages/rust/tesseract/fetch.sh /tesseract/
RUN sh /tesseract/fetch.sh /tmp /opt/tessdata

# The program the Worker runs to open a PDF (packages/rust/pdfium). It loads
# PDFium, a shared library, so it is linked against musl dynamically, where
# every other binary here is static, and is built apart from them. Both steps
# have crt-static off, so what the first compiled is what the second links.
# PDFIUM_DYNAMIC_LIB_PATH is where pdfium-render's link finds PDFium. No
# --locked on the cook, for the reason the builder gives.
FROM chef AS pdf-program
ARG SDK_ARTIFACT_BUNDLE
COPY .local/sdk-artifacts/${SDK_ARTIFACT_BUNDLE}/cargo-local /sdk/cargo-local
COPY .local/sdk-artifacts/${SDK_ARTIFACT_BUNDLE}/cargo-local/config.toml /usr/local/cargo/config.toml
COPY --from=pdfium /opt/pdfium /opt/pdfium
COPY --from=planner /recipe.json /recipe.json
WORKDIR /build/packages/rust
ENV RUSTFLAGS="-C target-feature=-crt-static" \
    PDFIUM_DYNAMIC_LIB_PATH=/opt/pdfium/lib
RUN cargo chef cook --release -p xynolog-pdfium --recipe-path /recipe.json
COPY --from=planner /build /build
RUN cargo auditable build --release --locked -p xynolog-pdfium && \
    cp target/release/xynolog-pdfium / && \
    rm -rf target

FROM ${TYPST_IMAGE} AS typst

FROM ${RUNTIME_WORKER_IMAGE}
# Alpine, with its fixes, and the packages the image has of it
# (worker/runtime.Dockerfile).

# The uid every service image runs as. The Worker mounts nothing: it reads a
# resource's bytes, and hands what it makes over, through the gateway.
RUN addgroup --system --gid 1001 xynolog && \
    adduser --system --uid 1001 --ingroup xynolog --home /home/xynolog xynolog

# The image's user may run the service and its supervisor and not read them, so
# Linux hides what they are started with from that user's other processes from
# their first moment on.
COPY --from=builder --chmod=0711 /xynolog-worker /usr/local/bin/xynolog-worker

# PDFium, its VERSION and its license texts, and its library where musl's
# loader finds it.
COPY --from=pdfium /opt/pdfium /opt/pdfium
RUN ln -s /opt/pdfium/lib/libpdfium.so /usr/lib/libpdfium.so
COPY --from=pdf-program /xynolog-pdfium /usr/local/bin/xynolog-pdfium

# Where Alpine puts the English data: the one directory `tesseract` looks in,
# also for the file that tells it how to print what it read.
COPY --from=tessdata-fast /opt/tessdata /usr/share/tessdata

# Typst's version is pinned for its layout, and NOTICE names it too
# (worker/README.md, What the image carries).
COPY --from=typst /bin/typst /usr/local/bin/typst

COPY LICENSE shared/GPL-2.0.txt worker/GPL-3.0.txt worker/LGPL-2.1.txt worker/NOTICE /home/xynolog/

# The model catalogue (packages/rust/inference/README.md), at the path that the
# service's document names (modelCatalogue), and its licence notice.
COPY packages/rust/inference/catalogue/model-catalogue.json /usr/share/xynolog/model-catalogue.json
COPY packages/rust/inference/catalogue/model-catalogue.LICENSE /usr/share/xynolog/model-catalogue.LICENSE
COPY --from=supervisor --chmod=0711 /xynolog-supervisor /usr/local/bin/supervise
COPY shared/boot.sh /usr/local/bin/boot.sh

USER xynolog

EXPOSE 24100

HEALTHCHECK --interval=15s --timeout=5s --start-period=10s --retries=3 \
  CMD wget -q -O /dev/null http://localhost:24100/health || exit 1

# PATH is where the Worker finds `tesseract`. It finds no other program by it.
ENV PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
    SUPERVISE_NAME=worker \
    SUPERVISE_PROBE=http://localhost:24100/health
ENTRYPOINT ["/sbin/tini", "--", "/usr/local/bin/boot.sh"]
# --config names where the launcher mounts the Worker's document; the
# launcher's census (TestConfigDocumentsAreWhereTheImagesLook) reads it here.
CMD ["/usr/local/bin/xynolog-worker", "--config", "/etc/xynolog/worker.json"]
