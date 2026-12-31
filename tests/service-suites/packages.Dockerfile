# What the service suites take of Alpine: GMP, which their harness links, and
# Alpine's own shell. The suites' test images copy each from here (Dockerfile,
# beside this one), since no service's image has anything to install a package
# with, and run-service-suites.sh asks from here whether a store is ready.
#
# ci-images.json builds it once for each change of the base's digest or of
# shared/runtime/alpine-packages.date, as it does the runtime images the
# services' are built on, so both are of one day.
ARG ALPINE_IMAGE
FROM ${ALPINE_IMAGE}
RUN apk add --no-cache gmp
