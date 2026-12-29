# xynolog-tesseract

[`xynolog-pdf-text`](../pdf-text/README.md)'s `OcrEngine`: an image read by
the `tesseract` program, run once for each image and held to a time, a memory
and an output. It is locked down: an image that takes the program over gets at
none of the service's keys and at no network
([`xynolog-bounded-program`](../bounded-program/README.md)).

**Not published.** It is a crate of this workspace, built into the
[Worker](../../../worker/README.md), whose binary alone links it.
`scripts/check-dependency-boundaries.sh` holds that, and that this crate links
no library of Tesseract's, no PDF reader and no network crate.

- **What it asks for** is the data of the image's language, as
  [`languages.json`](languages.json) names it, the neural engine alone, and a
  table of the words found, each with its box and how sure the program was. It
  asks for their text as well, which alone says where the image has a space.
- **How a page is laid out** the program finds by itself, with one setting that
  is not its own: a page is read as one whose lines run down it only where more
  than nine in ten of them seem to. By the program's own setting, a half, an
  ordinary page in Korean can be read so, and comes out as other characters.
- **It works on one thread** (`OMP_THREAD_LIMIT`), which its runs are told and
  nothing else is. With the four it would start, it takes longer wherever it has
  fewer processors than that to itself, and reads the same words.
- **An image with nothing legible** is read as nothing. A program that is not
  installed, exits with a failure or prints anything else is a `ProgramFailed`.
- **A run has** Protocol's `readerTimeoutMs`, or what the document has left of
  its own time, and `LARGEST_MEMORY`. One that uses more, or crashes, is a
  `ProgramFailed` too, and ends nothing but itself.
- **A caller who stops waiting** ends the program reading its image.
- **A language it has no data for** is read with none: `data_for` answers so
  before any image is decoded, and an image can't be read without what it answers.
- **Its version** is the program's. With a language's data it is that and, for each
  file of the data, its name and the first eight characters of its SHA-256:
  `5.5.5+jpn-1f5de923+jpn_vert-bf1e2640`. Each is asked for when it is first
  wanted, and once. A start asks for the program's alone.

## The language data

| File | What it is |
|---|---|
| [`languages.json`](languages.json) | For each language of the SDK's, the data an image in it is read with; and the commit and SHA-256 of each file |
| [`fetch.sh`](fetch.sh) | Fetches those files, checks them and puts them where `tesseract` looks. The Worker's image build and `scripts/test-rust.sh` run it |

- **English is Alpine's**, from the package `tesseract-ocr-data-eng`, and is not
  fetched.
- **Every other language's is from
  [tessdata_fast](https://github.com/tesseract-ocr/tessdata_fast)**, the small
  set: 81 MB for all of them, `LICENSE` included.
- **Japanese, Korean and Chinese have a second file each**, `…_vert`, for lines
  that run down the page. Without it such a page is read as other characters
  altogether. The program does not look for it by itself, whatever that
  repository's README says: it is named beside the first.
- **`tests/languages.rs`** fails when the SDK gains a language that has no data
  here, when a file is missing where the program looks, and when the Worker's
  `NOTICE` does not name each file.

**Where it comes from.** Google trained the files
([Tesseract's documentation](https://tesseract-ocr.github.io/tessdoc/Data-Files))
and gave them out under the Apache License 2.0, which
[Debian records](https://metadata.ftp-master.debian.org/changelogs/main/t/tesseract-lang/unstable_copyright)
for the same files. [The repository's README](https://github.com/tesseract-ocr/tessdata_fast#readme)
says that the languages in Latin letters were trained with some 4,500 fonts, and
of Japanese, its one example, that the text was what the web has in that
language. Neither page says which texts or which fonts those were, or under what
terms Google had them.
Somebody else has since added settings to six of them, in the same repository
(Hindi, Japanese, Korean, Thai and both Chinese). We found nothing there that
puts any file the image has under other terms.

[How the data moves to a newer version](../../../worker/README.md#a-newer-reader-of-pdfs)
is in the Worker's README.

## Tests

`src/tests.rs` holds how the program is run, with a stand-in for it.
`tests/engine.rs` runs the real one, so `make test-rust` runs both in its
Alpine container.
