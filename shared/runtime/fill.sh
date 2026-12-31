#!/bin/sh
# fill.sh <root> <package>[:<path>[,<path> ...]] ... — fills the empty <root>
# with what a service's image has beside the service: what it has of Alpine,
# the user it runs as, and /tmp. The runtime images' Dockerfiles run it in a
# stage FROM Alpine, and are FROM scratch themselves.
#
# A package named alone is there whole. A package named with paths, each a
# pattern, is there in part: the files they match. What a package depends on,
# or a file links, has to be named too, or the build fails: so a Dockerfile
# names every package its image has, and none brings a shell unseen.
#
# /lib/apk/db/installed is Alpine's record of the packages, from which Trivy
# knows them. It lists what <root> has: a package that is there in part keeps
# its name, version, license and commit, and is listed with those of its files,
# programs and dependencies that are there. /etc/alpine-release, from which
# Trivy knows Alpine, is a file of the package alpine-release.
set -eu
root="${1:?usage: fill.sh <root> <package>[:<path>[,<path> ...]] ...}"
shift
work="$(mktemp -d)"
whole="$work/whole"
installed=lib/apk/db/installed

# into <root> <package> ...: installs them there, from the stage's own
# repositories and by its own keys. No script of a package's is run.
into() {
  at="$1"
  shift
  mkdir -p "$at/etc/apk"
  cp -R /etc/apk/keys /etc/apk/repositories "$at/etc/apk/"
  apk add --no-cache --no-scripts --initdb --root "$at" "$@"
}

for named; do
  case "$named" in
    *:*) echo "${named%%:*}" >>"$work/in-part" ;;
    *) echo "$named" >>"$work/wanted" ;;
  esac
done
# shellcheck disable=SC2046 # a package a word
into "$whole" $(cat "$work/in-part")

# Each file of a package that is there in part, as "<package> <path>".
for named; do
  case "$named" in *:*) ;; *) continue ;; esac
  for pattern in $(echo "${named#*:}" | tr , ' '); do
    # shellcheck disable=SC2086 # a pattern
    for file in "$whole"$pattern; do
      [ -e "$file" ] || { echo "fill.sh: ${named%%:*} has no $pattern" >&2; exit 1; }
      echo "${named%%:*} ${file#"$whole/"}" >>"$work/kept"
    done
  done
done

# The libraries those files link, but for the ones among them, each by the name
# its package provides it under.
while read -r _ file; do
  scanelf --nobanner --needed --format '%n#p' "$whole/$file" | tr , '\n'
done <"$work/kept" | sort -u | while read -r library; do
  grep -q "/$library\$" "$work/kept" || echo "so:$library"
done >>"$work/wanted"
# shellcheck disable=SC2046 # a package a word
into "$root" $(cat "$work/wanted")

while read -r _ file; do
  mkdir -p "$root/$(dirname "$file")"
  cp -a "$whole/$file" "$root/$file"
done <"$work/kept"

# The entry of each package that is there in part. I: is the size of the whole
# package installed, and r: what it replaces.
while read -r package; do
  awk -v package="$package" '
    NR == FNR {
      if ($1 != package) next
      kept[$2]
      sub(/.*\//, "", $2)
      name[$2]
      next
    }
    $2 != "P:" package { next }
    {
      for (i = 1; i <= NF; i++) {
        tag = substr($i, 1, 2)
        value = substr($i, 3)
        if (tag == "F:") {
          directory = value
          listed = 0
        } else if (tag == "R:") {
          is_kept = (directory "/" value) in kept
          if (is_kept && !listed++) print "F:" directory
          if (is_kept) print $i
        } else if (tag == "a:" || tag == "Z:") {
          if (is_kept) print $i
        } else if (tag == "p:") {
          provided = ""
          count = split(value, words, " ")
          for (w = 1; w <= count; w++) {
            split(words[w], of, /[:=]/)
            if (of[2] in name) provided = provided " " words[w]
          }
          if (provided) print "p:" substr(provided, 2)
        } else if (tag !~ /^[IMr]:$/) print $i
      }
      print ""
    }' "$work/kept" RS= FS='\n' "$whole/$installed"
done <"$work/in-part" >>"$root/$installed"

# Of each entry, the dependencies that are there.
awk '
  function named(word) { sub(/[<>=~].*/, "", word); return word }
  NR == FNR {
    if (/^P:/) there[substr($0, 3)]
    if (/^p:/) {
      count = split(substr($0, 3), words, " ")
      for (w = 1; w <= count; w++) there[named(words[w])]
    }
    next
  }
  /^D:/ {
    met = ""
    count = split(substr($0, 3), words, " ")
    for (w = 1; w <= count; w++) if (named(words[w]) in there) met = met " " words[w]
    if (met) print "D:" substr(met, 2)
    next
  }
  { print }' "$root/$installed" "$root/$installed" >"$work/installed"
cat "$work/installed" >"$root/$installed"

# Of apk, the image has the record alone.
rm -r "$root/etc/apk" "$root/var/log/apk.log"
rmdir "$root/var/log" "$root/var"
find "$root/lib/apk" -type f ! -name installed -delete

# tini is started with every variable the service is, its keys among them. So
# the image's user may run its file and not read it: in a container that is
# started with no capability (scripts/launched-with.sh), Linux then lets no
# other process of that user's read them. A program that opens a stranger's file
# runs as that user (packages/rust/bounded-program, which says what does it
# where a container gives that user capabilities).
chmod 0711 "$root/sbin/tini"

# The user every service runs as, by the uid that the launcher's mounts are
# written as.
printf '%s\n' root:x:0:0:root:/root:/sbin/nologin xynolog:x:1001:1001:xynolog:/home/xynolog:/sbin/nologin >"$root/etc/passwd"
printf '%s\n' root:x:0: xynolog:x:1001: >"$root/etc/group"
install -d -o 1001 -g 1001 "$root/home" "$root/home/xynolog"
chown 0:0 "$root/home"
install -d -m 1777 "$root/tmp"

# The packages that are there are the ones that were named.
for named; do echo "${named%%:*}"; done | sort >"$work/named"
sed -n 's/^P://p' "$root/$installed" | sort >"$work/there"
diff "$work/named" "$work/there" || {
  echo "fill.sh: the packages named (-) are not the ones that are there (+)" >&2
  exit 1
}
cat "$root/$installed"
