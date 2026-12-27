"""Not for merging. prose.py <directory of Markdown> <out>: its paragraphs as plain prose, an empty line apart."""
import pathlib
import re
import sys

paragraphs = []
for path in sorted(pathlib.Path(sys.argv[1]).glob("*.md")):
    for paragraph in re.split(r"\n\s*\n", path.read_text()):
        if paragraph.lstrip().startswith(("|", "```", "#")):
            continue
        plain = " ".join(re.sub(r"[*`\[\]_>]", "", re.sub(r"\]\([^)]*\)", "", paragraph)).split())
        if len(plain) > 40:
            paragraphs.append(plain)
pathlib.Path(sys.argv[2]).write_text("\n\n".join(paragraphs))
print(sum(len(paragraph.split()) for paragraph in paragraphs), "words of prose")
