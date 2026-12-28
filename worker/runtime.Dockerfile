# What the Worker's image is built FROM: shared/runtime/Dockerfile's packages,
# and what the programs that read a file run with, each as Alpine packages it.
# Built once, as that file says.
#
#   libgcc                  the GCC runtime (libgcc_s.so.1), which a binary
#                           linked against musl dynamically unwinds through:
#                           the program that opens a PDF (packages/rust/pdfium).
#   tesseract-ocr           the `tesseract` program, which the Worker runs once
#                           for each image of a page that has no text of its own
#                           (packages/rust/tesseract).
#   tesseract-ocr-data-eng  the English data the program is run with. The
#                           program finds it where Alpine installs it, and
#                           reading a page reaches no network. The data of
#                           every other language is put beside it
#                           (packages/rust/tesseract/languages.json).
#
# tini and busybox may be run by the image's user and not read, as
# shared/runtime/Dockerfile says.
ARG ALPINE_IMAGE
FROM ${ALPINE_IMAGE}
RUN apk upgrade --no-cache && apk add --no-cache tini libgcc tesseract-ocr tesseract-ocr-data-eng && \
    chmod 0711 /sbin/tini "$(readlink -f /bin/busybox)"
