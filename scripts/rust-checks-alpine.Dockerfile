# The container scripts/test-rust.sh tests the crates in that run where the
# Worker's image and the supervisor do: the toolchain's on Alpine, with the
# `tesseract` program and the English data the Worker's image installs, and curl
# and jq, which fetch the Worker's PDFium and its other languages' data. ci-images.json builds it once for each change of the toolchain.
ARG RUST_ALPINE_IMAGE
FROM ${RUST_ALPINE_IMAGE}
RUN apk add --no-cache curl jq tesseract-ocr tesseract-ocr-data-eng
