#!/bin/sh
# The `typst` program, with each source it is told to compile kept beside it,
# in order. A test runs this through a link of its own, in a directory that has
# a link named `typst` to the program itself. The compile of a source whose
# number a pipe named `held-<number>` has does not end before something has
# opened the pipe to write. The PDF of one whose number a file named
# `weight-<number>` has is that many bytes, each of them 0, and no document.
#
# The limits of a run of the compiler are one process's. So this keeps the
# source with what the shell has, and then ends as the program.
kept="${0%/*}"
if [ "$1" != compile ]; then
  exec "$kept/typst" "$@"
fi
nth=0
while [ -e "$kept/source-$nth" ]; do nth="$((nth + 1))"; done
while IFS= read -r line; do printf '%s\n' "$line"; done < "$4" > "$kept/source-$nth"
# The last line, where nothing ends it.
printf '%s' "$line" >> "$kept/source-$nth"
if [ -p "$kept/held-$nth" ]; then read -r _ < "$kept/held-$nth"; fi
if [ -e "$kept/weight-$nth" ]; then
  read -r weight < "$kept/weight-$nth"
  exec head -c "$weight" /dev/zero
fi
exec "$kept/typst" "$@"
