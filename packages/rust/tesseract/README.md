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

- **What it asks for** is the English data, the neural engine alone, and a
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
- **Its version** is the program's, and the first eight characters of the
  SHA-256 of the English data it reads. The program is asked when it is first
  wanted, and once.

`src/tests.rs` holds how the program is run, with a stand-in for it.
`tests/engine.rs` runs the real one, so `make test-rust` runs both in its
Alpine container.
