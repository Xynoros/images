# What the gateway's, the dispatcher's, the Weaver's and the Librarian's images
# are built FROM: Alpine, with its fixes, and tini.
#
# ci-images.json builds it once for each change of what it is made from, the
# base's digest and alpine-packages.date among them, and CI's suites and the
# releases both start from the one image. So no other build asks Alpine's
# mirror, and what ships is what the suites ran. To take a fix Alpine has made
# since, write today's date in alpine-packages.date: every runtime image is
# then built again.
#
# The Archivist's, the Smelter's and the Worker's images have runtime images of
# their own (archivist/runtime.Dockerfile, smelter/runtime.Dockerfile,
# worker/runtime.Dockerfile).
#
# tini, and busybox, which is the shell and the `wget` that check a service's
# health, are started with every variable the service is, its keys among them.
# So the image's user may run their files and not read them: in a container that
# is started with no capability (scripts/launched-with.sh), Linux then lets no
# other process of that user's read theirs. A program that opens a stranger's
# file runs as that user (packages/rust/bounded-program, which says what does it
# where a container gives that user capabilities).
ARG ALPINE_IMAGE
FROM ${ALPINE_IMAGE}
RUN apk upgrade --no-cache && apk add --no-cache tini && \
    chmod 0711 /sbin/tini "$(readlink -f /bin/busybox)"
