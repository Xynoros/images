#!/usr/bin/env bash
# shared-folder.sh DIRECTORY one|several: a folder at DIRECTORY that another
# process serves over FUSE, by one thread or by several. A folder that a virtual
# machine shares with its host is served over the same protocol, but each such
# server has its own ways and speed: this stands in for one, and is none.
set -euo pipefail
directory="$1" threads="$2"
sudo apt-get install --yes --quiet bindfs >/dev/null
bindfs --version
mkdir -p "$directory" "$RUNNER_TEMP/served"
options=(-o allow_other)
if [[ "$threads" == several ]]; then options+=(--multithreaded); fi
sudo bindfs "${options[@]}" "$RUNNER_TEMP/served" "$directory"
findmnt -T "$directory"
