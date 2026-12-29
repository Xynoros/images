#!/bin/sh
# fetch.sh <kept> <into> — the language data languages.json (beside this
# script) pins, each file held to its sha256 and put at
# <into>/<name>.traineddata, with the LICENSE it comes under. Each is kept in
# <kept>, named for its sha256, and is fetched only when it is not there.
#
# The Worker's image build runs it, and so does the Alpine leg of
# scripts/test-rust.sh. It needs curl, jq and sha256sum.
set -eu
USAGE="usage: fetch.sh <kept> <into>"
KEPT="${1:?$USAGE}"
INTO="${2:?$USAGE}"
PIN="$(dirname "$0")/languages.json"

from="https://raw.githubusercontent.com/$(jq -er .repository "$PIN")/$(jq -er .commit "$PIN")"
files="$(jq -er '"LICENSE \(.license)", (.files | to_entries[] | "\(.key).traineddata \(.value)")' "$PIN")"

mkdir -p "$INTO"
echo "$files" | while read -r name sha256; do
  kept="$KEPT/$sha256"
  if [ ! -f "$kept" ]; then
    curl --fail --silent --show-error --location --retry 3 --output "$kept.part" "$from/$name"
    echo "$sha256  $kept.part" | sha256sum -c -s -
    mv "$kept.part" "$kept"
  fi
  echo "$sha256  $kept" | sha256sum -c -s -
  cp "$kept" "$INTO/$name"
done
