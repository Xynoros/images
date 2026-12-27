# The container the repository's Python runs in (scripts/python-container.sh):
# the oldest Python the root project supports (pyproject.toml's
# requires-python), which that script reads and hands here, and uv. This is the
# one place uv's version is written, and the line Dependabot bumps. pyright is
# a Node program, and its Python wrapper runs the node it finds on PATH.
#
# libnss-myhostname has every name that ends in .localhost be this machine's
# own, as RFC 6761 asks. Under Docker and Podman the issuer the end-to-end
# specs sign in at has one.
ARG PYTHON_FLOOR

FROM ghcr.io/astral-sh/uv:0.14.0 AS uv

FROM python:${PYTHON_FLOOR}-bookworm
COPY --from=uv /uv /usr/local/bin/uv
RUN apt-get update -qq && \
    apt-get install -y -qq --no-install-recommends libnss-myhostname nodejs && \
    rm -rf /var/lib/apt/lists/*
