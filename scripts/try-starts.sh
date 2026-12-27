#!/usr/bin/env bash
# Not for merging: whether a program file that may be run and not read hides what Docker starts, by how the container is started.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
source "$ROOT/scripts/ci-image.sh"
image="$(ci_image built runtime-smelter)"
docker version --format 'RESULT Docker {{.Server.Version}}'
echo "RESULT $(uname -mr), fs.suid_dumpable $(cat /proc/sys/fs/suid_dumpable)"
docker run --rm --entrypoint /bin/ls "$image" -lL /sbin/tini /bin/busybox | sed 's/^/RESULT /'
try() {
  docker run --detach --name try --network none --user 1001 "$@" --env A_KEY=secret \
    --health-cmd 'sleep 2; exit 0' --health-interval 1s --entrypoint /sbin/tini "$image" -- sleep 600 >/dev/null
  sleep 2
  docker exec --interactive --user 1001 --env A_KEY=other try sh -s <<'LOOK' | sort | uniq -c | sed "s/^/RESULT [${*:-as it comes}] /"
i=0
while [ $i -lt 60 ]; do
  i=$((i+1))
  for p in /proc/[0-9]*; do
    read -r before < $p/comm || continue
    if grep -q A_KEY=secret $p/environ; then said=read; else said=hidden; fi
    read -r after < $p/comm || continue
    grep -q '^State:.*Z' $p/status && continue
    [ "$before" = "$after" ] && [ -d $p ] && case $before in tini|sleep|sh) grep -q A_KEY=other $p/environ || echo "$before $said";; esac
  done
  sleep 0.1
done 2>/dev/null
LOOK
  docker rm --force try >/dev/null
}
try
try --cap-drop DAC_OVERRIDE
try --cap-drop ALL
try --security-opt no-new-privileges
