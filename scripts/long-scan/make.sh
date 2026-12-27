#!/bin/bash
# Not for merging. make.sh <Protocol's tree> <into>: pages printed with typst, made to look scanned, and put in PDFs; and long texts.
# Runs in the toolchain's container, which has typst, ImageMagick and Python.
set -euo pipefail
protocol="$1"; into="$2"; here="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d)"; mkdir -p "$into" "$work/png" "$work/jpg"
# ImageMagick's own limits are too low for a page of 48 million pixels.
sed -i -E 's/(name="memory" value=)"[^"]*"/\1"2GiB"/; s/(name="map" value=)"[^"]*"/\1"3GiB"/; s/(name="disk" value=)"[^"]*"/\1"8GiB"/' /etc/ImageMagick-6/policy.xml
python3 -I "$here/prose.py" "$protocol/contract" "$work/t.txt"
page() { # <name> <page settings> <font> <size> <leading> <pages> <pixels an inch>
  printf '#set page(%s)\n#set text(font: "%s", size: %s)\n#set par(justify: true, leading: %s, spacing: 1em)\n#for p in read("t.txt").split("\\n\\n") { par(p) }\n' "$2" "$3" "$4" "$5" > "$work/$1.typ"
  typst compile --ppi "$7" --pages "$6" "$work/$1.typ" "$work/png/$1-{0p}.png"
}
page plain 'paper: "us-letter", margin: 1in' "Libertinus Serif" 11pt 0.6em 1-130 300
page wide 'paper: "us-letter", margin: 1in' "DejaVu Serif" 10pt 0.6em 1-70 300
page dense 'paper: "us-letter", margin: 0.5in, columns: 3' "Libertinus Serif" 7.5pt 0.45em 1-2 300
page broadsheet 'width: 1920pt, height: 1440pt, margin: 0.5in, columns: 9' "Libertinus Serif" 9pt 0.5em 1 300
page fine 'paper: "us-letter", margin: 1in' "Libertinus Serif" 11pt 0.6em 3 700
cat > "$work/scan.sh" <<'I'
set -eu
b="$(basename "$1" .png)"; n="$(echo "$b" | tr -dc 0-9 | sed 's/^0*//')"; size="$(identify -format '%wx%h' "$1")"
convert "$1" -colorspace Gray -background white -rotate "0.$(( ${n:-0} * 37 % 7 ))" -gravity center -extent "$size" -level-colors '#282420,#f4f2ec' \
  -blur 0x0.8 -attenuate 0.35 +noise Gaussian -colorspace Gray -quality 70 "$2/$b.jpg"
I
printf '%s\0' "$work"/png/*.png | xargs -0 -P"$(nproc)" -I{} sh "$work/scan.sh" {} "$work/jpg"
convert -seed 7 -size 2550x3300 plasma:gray20-gray80 -colorspace Gray -attenuate 0.8 +noise Gaussian -quality 80 "$work/jpg/photo.jpg"
first="$(find "$work/jpg" -name 'plain-*.jpg' | sort | sed -n 5p)"; second="$(find "$work/jpg" -name 'plain-*.jpg' | sort | sed -n 6p)"
convert "$first" -crop 2550x83 +repage "$work/jpg/strip-%02d.jpg"
convert "$second" -crop 5x10@ +repage "$work/jpg/part-%02d.jpg"
python3 -I "$here/pdf.py" "$work/jpg" "$into"
for paragraphs in 40000 51725 68966; do
  awk -v n="$paragraphs" 'BEGIN { for (i = 1; i <= n; i++) printf "Paragraph %d of a long text, with the words that such a text has in it, *some* of them set apart, and a number or two: %d and %d.\n\n", i, i * 7919 % 10007, i * 31 % 977 }' > "$work/long.typ"
  typst compile "$work/long.typ" "$into/words-$paragraphs.pdf"
done
ls -la "$into"
