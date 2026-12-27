# xynolog-pdfium-reader

[`xynolog-pdf-text`](../pdf-text/README.md)'s `PdfReader`, on PDFium. It links
no PDFium: it runs the [`xynolog-pdfium`](../pdfium/README.md) program, once
for each question about a document.

**Not published.** It is a crate of this workspace, built into the
[Worker](../../../worker/README.md). `scripts/check-dependency-boundaries.sh`
holds that it links no PDFium crate and no network crate.

- **A document that ends the program** ends one question. The reader says that
  it failed, which is not that the document is unreadable: a program also ends
  for want of memory or time. So a document is never declined for it.
- **A run is held to** 1.5 GB of memory and Protocol's `readerTimeoutMs` for a
  page, by
  [`xynolog-bounded-program`](../bounded-program/README.md), which also has it
  locked down: a document that takes the program over gets at none of the
  service's keys and at no network.
- **The document** is written once, to a file with no name, and every run is
  handed that file open. Nothing is copied for a question, and nothing is left
  behind.
- **Pages are read several to a run,** since opening a long document can take
  longer than reading a page of it. A run reads on for 5 seconds, or 100,000
  words.
- **An image that is not decoded** is a kind PDFium does not have, or one it had
  no memory for: PDFium does not say which. The program's tests hold that the
  largest image fits.

| Module | What it holds |
|---|---|
| `question` | What the program is asked, and what it answers each question with |
| `carried` | How an answer is written, and read back. Every number comes back bit for bit, and bytes that are no answer are none |

The program links this crate for those two. The tests here have a shell script
in its place. What it reads of real documents is held by its own tests.
