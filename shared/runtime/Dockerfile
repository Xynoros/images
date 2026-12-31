# What the gateway's, the dispatcher's, the Smelter's, the Weaver's and the
# Librarian's images are built FROM: tini, musl, which it links, the
# certificates a service trusts, and Alpine's own files that say which release
# this is. It has no shell, and nothing to install a package with (fill.sh,
# beside this file).
#
# ci-images.json builds it once for each change of what it is made from, the
# base's digest and alpine-packages.date among them, and CI's suites and the
# releases both start from the one image. So no other build asks Alpine's
# mirror, and what ships is what the suites ran. To take a fix Alpine has made
# since, write today's date in alpine-packages.date: every runtime image is
# then built again.
#
# The Archivist's and the Worker's images have runtime images of their own
# (archivist/runtime.Dockerfile, worker/runtime.Dockerfile).
ARG ALPINE_IMAGE
FROM ${ALPINE_IMAGE} AS filled
COPY shared/runtime/fill.sh /
RUN sh /fill.sh /image musl tini ca-certificates-bundle \
      alpine-release:/etc/alpine-release,/etc/os-release,/usr/lib/os-release

FROM scratch
COPY --from=filled /image /
