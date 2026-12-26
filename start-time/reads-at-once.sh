#!/usr/bin/env bash
# reads-at-once.sh DIRECTORY: how many blocks a second the disk under DIRECTORY
# reads, from anywhere in a file that is not in memory, by how many are asked
# for at once. A disk that serves one at a time gives the same for every number.
set -euo pipefail
mkdir -p "$1/blocks"
sudo apt-get install --yes --quiet fio jq >/dev/null
reads=(--name=blocks --directory="$1/blocks" --filename=blocks --size=2G --rw=randread --bs=4k --direct=1 --ioengine=psync --thread --group_reporting --time_based --runtime=5 --output-format=json)
fio "${reads[@]}" --create_only=1 >/dev/null
for at_once in 1 8 32 64; do
  sync
  sudo sh -c 'echo 3 > /proc/sys/vm/drop_caches'
  fio "${reads[@]}" --numjobs="$at_once" | jq -r --arg at_once "$at_once" '"reads at once: \($at_once), a second: \(.jobs[0].read.iops | round)"'
done
rm -r "$1/blocks"
