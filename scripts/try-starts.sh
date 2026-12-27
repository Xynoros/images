#!/usr/bin/env bash
# Not for merging: how Podman starts the image, as root and without, by what it is given.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
source "$ROOT/scripts/ci-image.sh"
image="$(ci_image built runtime-smelter)"
docker image inspect "$image" >/dev/null 2>&1 || docker pull --quiet "$image" >/dev/null
docker tag "$image" localhost/try:it
echo "RESULT $(uname -mr), $(podman --version), dumpable $(cat /proc/sys/fs/suid_dumpable)"
try() {
  local as="$1"; shift
  local podman=(podman); [[ "$as" == root ]] && podman=(sudo podman)
  local said="RESULT podman $as, $which"
  "${podman[@]}" run --detach --name try --network none --user 1001 "$@" --env A_KEY=one \
    --entrypoint /sbin/tini "localhost/try:$which" -- sleep 600 >/dev/null
  "${podman[@]}" exec --user 1001 try sh -c 'grep Cap /proc/1/status; echo; grep Cap /proc/self/status' | tr '\n\t' '  ' | sed "s/^/$said /"; echo
  (for _ in 1 2 3 4 5 6 7 8; do "${podman[@]}" exec --user 1001 try sh -c 'sleep 1; exit 0'; done) >/dev/null 2>&1 &
  "${podman[@]}" exec --interactive --user 1001 --env A_KEY=two try sh -s <<'LOOK' | sort | uniq -c | sed "s/^/$said /"
i=0
while [ $i -lt 60 ]; do
  i=$((i+1))
  for p in /proc/[0-9]*; do
    read -r before < $p/comm || continue
    if grep -q A_KEY=one $p/environ; then said=1; else said=0; fi
    read -r after < $p/comm || continue
    grep -q '^State:.*Z' $p/status && continue
    [ "$before" = "$after" ] && [ -d $p ] && case $before in tini|sleep|sh) grep -q A_KEY=two $p/environ || echo "$before $said";; esac
  done
  sleep 0.1
done 2>/dev/null
LOOK
  wait
  "${podman[@]}" rm --force --time 0 try >/dev/null
}
docker build --quiet --tag localhost/try:control - >/dev/null <<'IMAGE'
FROM localhost/try:it
USER root
RUN chmod 0755 /sbin/tini "$(readlink -f /bin/busybox)"
USER xynolog
IMAGE
for which in it control; do
  docker save "localhost/try:$which" | podman load --quiet
  docker save "localhost/try:$which" | sudo podman load --quiet
  for as in user root; do try "$as"; done
done
