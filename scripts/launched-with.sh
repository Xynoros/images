#!/bin/sh
# launched-with.sh <runtime> — the flags xynolog's launcher starts each of our
# own images' containers with on that runtime, on one line: what the checks
# that start one here start it with too. They are read from the launcher's
# source at the commit the cli submodule pins: withoutCapabilities in
# internal/launcher/start.go, which names one runtime and its flags, and gives
# the others none.
#
# On that runtime a container has no capability. Nothing in our images needs
# one, and what the runtime itself starts in the container is then kept from
# the programs that open strangers' files (packages/rust/bounded-program).
#
# A source that is not checked out, or that says it in another way, prints
# nothing and fails.
set -eu
RUNTIME="${1:?usage: launched-with.sh <docker|podman|container>}"
case "$RUNTIME" in
  docker | podman | container) ;;
  *) echo "launched-with.sh knows no runtime $RUNTIME" >&2; exit 2 ;;
esac
cd "$(dirname "$0")/.."

launcher=cli/internal/launcher/start.go
[ -f "$launcher" ] || {
  echo "$launcher is not checked out: git submodule update --init cli" >&2
  exit 1
}
named="$(sed -n '/^func withoutCapabilities(/,/^}$/s/^.*if rt == "\([^"]*\)" {$/\1/p' "$launcher")"
flags="$(sed -n '/^func withoutCapabilities(/,/^}$/s/^.*return \[\]string{\(.*\)}$/\1/p' "$launcher" | tr -d '",')"
lines="$(sed -n '/^func withoutCapabilities(/,/^}$/p' "$launcher" | wc -l)"
[ -n "$named" ] && [ -n "$flags" ] && [ "$lines" -eq 6 ] || {
  echo "$launcher has no withoutCapabilities that names one runtime and its flags" >&2
  exit 1
}
if [ "$RUNTIME" = "$named" ]; then echo "$flags"; else echo; fi
