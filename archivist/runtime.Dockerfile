# What the Archivist's image is built FROM: shared/runtime/Dockerfile's, and
# the program `git` with the two libraries it links, the Archivist's staging
# driver's: a knowledge base that syncs git has its changes staged with it, and
# this is the one image that runs it. Built once, as that file says.
ARG ALPINE_IMAGE
FROM ${ALPINE_IMAGE} AS filled
COPY shared/runtime/fill.sh /
RUN sh /fill.sh /image musl tini ca-certificates-bundle \
      alpine-release:/etc/alpine-release,/etc/os-release,/usr/lib/os-release \
      git:/usr/bin/git pcre2 zlib
# The knowledge base is mounted at /kb. It is owned by a host uid that need not
# be this image's user, and git refuses a tree whose owner is not the caller's
# (CVE-2022-24765) unless told to trust it; /etc/gitconfig applies to every
# user.
RUN install -d -o 1001 -g 1001 /image/kb && \
    printf '[safe]\n\tdirectory = /kb\n' >/image/etc/gitconfig

FROM scratch
COPY --from=filled /image /
