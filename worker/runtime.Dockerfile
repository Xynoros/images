# What the Worker's image is built FROM: shared/runtime/Dockerfile's, and what
# the programs that read a file run with. Built once, as that file says.
#
#   libgcc                  the GCC runtime (libgcc_s.so.1), which a binary
#                           linked against musl dynamically unwinds through:
#                           the program that opens a PDF (packages/rust/pdfium).
#   tesseract-ocr           the `tesseract` program, which the Worker runs once
#                           for each image of a page that has no text of its own
#                           (packages/rust/tesseract), its library, and the file
#                           that tells it to print a table.
#   tesseract-ocr-data-eng  the English data the program is run with. The
#                           program finds it where Alpine installs it, and
#                           reading a page reaches no network. The data of
#                           every other language is put beside it
#                           (packages/rust/tesseract/languages.json).
#   leptonica               the library `tesseract` opens an image with.
#
# The others are the libraries that `tesseract` and leptonica link.
ARG ALPINE_IMAGE
FROM ${ALPINE_IMAGE} AS filled
COPY shared/runtime/fill.sh /
RUN sh /fill.sh /image musl tini ca-certificates-bundle \
      alpine-release:/etc/alpine-release,/etc/os-release,/usr/lib/os-release \
      libgcc \
      'tesseract-ocr:/usr/bin/tesseract,/usr/lib/libtesseract.so.*,/usr/share/tessdata/configs/tsv' \
      tesseract-ocr-data-eng:/usr/share/tessdata/eng.traineddata \
      'leptonica:/usr/lib/libleptonica.so.*' \
      giflib libgomp libjpeg-turbo libpng libsharpyuv libstdc++ libwebp libwebpmux tiff zlib zstd-libs

FROM scratch
COPY --from=filled /image /
