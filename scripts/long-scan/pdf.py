"""Not for merging. pdf.py <pages> <into>: whole.pdf, the ordinary pages a PDF may weigh, and pages.pdf, some of them and the hard ones."""
import pathlib
import struct
import sys

pages, into = map(pathlib.Path, sys.argv[1:3])
MOST = 195 * 1024 * 1024


def size(jpeg):
    at = 2
    while True:
        marker, length = jpeg[at + 1], struct.unpack(">H", jpeg[at + 2 : at + 4])[0]
        if marker in (0xC0, 0xC1, 0xC2):
            height, width = struct.unpack(">HH", jpeg[at + 5 : at + 9])
            return width, height
        at += 2 + length


def pdf(path, stated):
    with path.open("wb") as out:
        where = {}

        def put(number, body):
            where[number] = out.tell()
            out.write(b"%d 0 obj\n" % number + body + b"\nendobj\n")

        out.write(b"%PDF-1.7\n")
        number, kids = 3, []
        for _, images, across, down in stated:
            page, drawn, number = number, number + 1, number + 2
            kids.append(page)
            names = drawing = b""
            for i, image in enumerate(images):
                jpeg = image.read_bytes()
                width, height = size(jpeg)
                put(number, b"<</Type/XObject/Subtype/Image/Width %d/Height %d/BitsPerComponent 8/ColorSpace/DeviceGray/Filter/DCTDecode/Length %d>>stream\n" % (width, height, len(jpeg)) + jpeg + b"\nendstream")
                names += b"/I%d %d 0 R" % (i, number)
                number += 1
                drawing += b"q %.3f 0 0 %.3f %.3f %.3f cm /I%d Do Q\n" % (612 / across, 792 / down, 612 / across * (i % across), 792 - 792 / down * (i // across + 1), i)
            put(drawn, b"<</Length %d>>stream\n" % len(drawing) + drawing + b"endstream")
            put(page, b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents %d 0 R/Resources<</XObject<<%s>>>>>>" % (drawn, names))
        put(1, b"<</Type/Catalog/Pages 2 0 R>>")
        put(2, b"<</Type/Pages/Count %d/Kids[%s]>>" % (len(kids), b" ".join(b"%d 0 R" % kid for kid in kids)))
        index = out.tell()
        out.write(b"xref\n0 %d\n0000000000 65535 f \n" % number + b"".join(b"%010d 00000 n \n" % where[i] for i in range(1, number)))
        out.write(b"trailer<</Size %d/Root 1 0 R>>\nstartxref\n%d\n%%%%EOF\n" % (number, index))
    print(path.name, len(stated), "pages,", path.stat().st_size // 1_000_000, "MB")


plain, wide = sorted(pages.glob("plain-*.jpg")), sorted(pages.glob("wide-*.jpg"))
ordinary, weight = [], 0
for image in plain + wide:
    weight += image.stat().st_size + 1000
    if weight > MOST:
        break
    ordinary.append((image.stem, [image], 1, 1))
pdf(into / "whole.pdf", ordinary)
some = [(image.stem, [image], 1, 1) for image in plain[:15] + wide[:10]]
some += [(image.stem, [image], 1, 1) for name in ("dense", "fine", "broadsheet", "photo") for image in sorted(pages.glob(name + "*.jpg"))]
some.append(("strips", sorted(pages.glob("strip-*.jpg")), 1, len(list(pages.glob("strip-*.jpg")))))
some.append(("parts", sorted(pages.glob("part-*.jpg")), 5, 10))
pdf(into / "pages.pdf", some)
(into / "names").write_text("\n".join(name for name, *_ in some) + "\n")
