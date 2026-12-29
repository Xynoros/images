# xynolog-pdfium

The program that opens a PDF. It links PDFium, the reader Chrome has, and
answers one question about one document: which words its pages have, what its
form is filled with, which images a page paints, or one image's pixels.

**Not published.** It is a crate of this workspace. The
[Worker](../../../worker/README.md)'s image has it at
`/usr/local/bin/xynolog-pdfium`, where
[`xynolog-pdfium-reader`](../pdfium-reader/README.md) runs it.

- **It is a process of its own.** A PDF can crash PDFium, or have it run
  without end. That ends one answer, and no service.
  `scripts/check-dependency-boundaries.sh` holds that nothing links this crate,
  and that it links no OCR engine and no network crate.
- **A question** is its arguments, and the document is the file on its standard
  input, which it maps into memory. The answer is what it prints.
  `xynolog_pdfium_reader::question` states each.
- **A document it cannot open is an answer,** and so is a page it cannot read.
  It exits with a failure only where it has no answer.
- **Its unsafe code** is in `calls`, which makes every call into PDFium, and in
  `mapped`, which maps the document.
- **It starts no process,** which its `clippy.toml` holds.
- **Its version** names the PDFium it has loaded, read from what is installed,
  and the version of pdfium-render.

## Which PDFium

| File | What it is |
|---|---|
| [`pdfium.json`](pdfium.json) | The build, with an archive and its SHA-256 for each architecture, and the PDFium API it pairs with |
| [`fetch.sh`](fetch.sh) | Fetches that archive, checks it and unpacks it. The Worker's image build and `scripts/test-rust.sh` run it |
| [`check-pdfium-api.sh`](check-pdfium-api.sh) | Holds the API that `Cargo.toml` asks pdfium-render for to the one the pin names, and that one to the newest pdfium-render has for the build |

A bump of the build can change what is read. `tests/python_reader.rs` fails on
any text it changes: it holds the program to `tests/python-reader.json`, what
the Smelter's Python reader read of the same documents. The steps are
[the Worker's](../../../worker/README.md#a-newer-reader-of-pdfs).

## Tests

They ask the program through its reader. They need the pinned PDFium and the
`tesseract` program, so `make test-rust` runs them in its Alpine container.
`tests/extraction_cases.rs` runs every case of Protocol's
[`extraction-cases.json`](https://github.com/xynolog/protocol/blob/main/definitions/tables/worker/extraction_cases.ml)
with [`xynolog-tesseract`](../tesseract/README.md)'s engine.

`tests/largest-image.jp2` is the largest image a reader is asked for, 8000 by
6000 pixels in two colours, as JPEG 2000: the kind that takes the most memory
to decode. It is read within the memory a run may use.
