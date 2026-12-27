//! The program that alone links PDFium, the reader Chrome has. It answers one
//! question about one PDF, and ends.
//!
//! What it is asked is its arguments, and the PDF is the file on its standard
//! input: see `xynolog_pdfium_reader::question`. What it answers is all it
//! prints. A document it cannot open, or a page it cannot read, is an answer,
//! and the program ends well. Where it has no answer it says why on its
//! standard error, and exits with a failure.
//!
//! It calls PDFium through pdfium-render's raw bindings, and has nothing else
//! of that crate. PDFium is not safe on more than one thread: this program has
//! one.
//!
//! **What is handed over** is what `xynolog_pdf_text::pdf_reader` asks, read
//! as tests/python-reader.json records it, number for number:
//!
//! - A run is a word, and a word ends where PDFium judges it to: at white
//!   space (Unicode's White_Space property), a NUL or a line end of its own
//!   text of the page. Its place is its baseline's: from the origin of its
//!   first glyph to where the advance of its last one ends, and as high as
//!   its font's size, scaled by its text matrix.
//! - PDFium joins a word hyphenated over a line end, and leaves a mark
//!   (U+0002) where the hyphen was. The mark is handed over as the hyphen the
//!   page draws, and ends its run and its line.
//! - PDFium counts characters in UTF-16. A character outside the basic plane
//!   is two of its, and is put back together. Half of one with no other half,
//!   and a code that is no character, are U+FFFD.
//! - A form's widgets are read in the order of the pages, each with its
//!   field's whole name and its value as it is. The form is started when the
//!   document is opened, before any page is loaded: a widget's value reads
//!   empty otherwise.
//! - A page's images are the image objects it paints, and those of the forms
//!   it paints, to a depth of 15. An image inside a form is handed over with
//!   its own matrix, which places it in its form and not on the page.
//! - An image is decoded as PDFium holds it, and neither its mask nor its
//!   matrix is applied. PDFium's bitmap is grey (one byte for a pixel), or
//!   blue, green and red (three), or those and a fourth byte (four), each row
//!   from the top and as many bytes long as the bitmap's stride. It is handed
//!   over as red, green and blue with no bytes between rows: a grey is the
//!   same in all three, and a fourth byte is left out, so an alpha is not
//!   applied.
//!
//! **Its version** is the one in the `VERSION` file of the archive the
//! PDFium this process is linked against was unpacked from, and the version
//! of pdfium-render: see `version`.
//!
//! Its unsafe code is the calls into PDFium, every one in `calls`, and the
//! mapping of the document, in `mapped`.

#![deny(unsafe_code)]

mod calls;
mod headers;
mod mapped;
mod version;

use pdfium_render::prelude::{Pdfium, PdfiumLibraryBindingsAccessor, PdfiumLibraryConfig};
use std::error::Error;
use std::io::{BufWriter, Write};
use std::os::raw::c_int;
use std::process::ExitCode;
use std::time::{Duration, Instant};
use xynolog_pdf_text::pdf_reader::{FormField, PdfUnreadable, Run};
use xynolog_pdfium_reader::carried::Carried;
use xynolog_pdfium_reader::question::{
    Pages, Question, READS_ON_FOR, READS_ON_UNTIL, READS_ON_UNTIL_BYTES,
};

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let Some(question) = Question::asked(&arguments) else {
        eprintln!("`{}` is no question", arguments.join(" "));
        return ExitCode::FAILURE;
    };
    let mut printed = BufWriter::new(std::io::stdout().lock());
    match answer(question, &mut printed).and_then(|()| Ok(printed.flush()?)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}

/// Answers `question` on `to`.
fn answer(question: Question, to: &mut impl Write) -> Result<(), Box<dyn Error>> {
    if question == Question::Version {
        return Ok(version::installed()?.write(to)?);
    }
    let bindings = Pdfium::bind_to_statically_linked_library()
        .map_err(|error| format!("PDFium was not bound: {error:?}"))?;
    let library = Pdfium::new_with_config(bindings, PdfiumLibraryConfig::new());
    let pdfium = library.bindings();
    // A document that does not open is answered as that, whatever was asked of it.
    let document = calls::open(pdfium, mapped::input()?);
    let written = match question {
        Question::Version => unreachable!("the version was answered"),
        Question::Words { from } => {
            let from = index(from)?;
            document
                .map(|document| read_on(&document, from, |at| calls::runs(pdfium, &document, at)))
                .write(to)
        }
        Question::Fields { from } => {
            let from = index(from)?;
            document
                .map(|document| read_on(&document, from, |at| calls::fields(pdfium, &document, at)))
                .write(to)
        }
        Question::Images { page } => {
            let page = index(page)?;
            document
                .map(|document| calls::placed(pdfium, &document, page))
                .write(to)
        }
        Question::Pixels { page, image } => {
            let page = index(page)?;
            document
                .map(|document| calls::decoded(pdfium, &document, page, image))
                .write(to)
        }
    };
    Ok(written?)
}

/// Where PDFium counts a page, which is from 0.
fn index(page: u64) -> Result<c_int, String> {
    page.checked_sub(1)
        .and_then(|index| index.try_into().ok())
        .ok_or_else(|| format!("PDFium counts no page {page}"))
}

/// What is read of a page, and has a text.
trait OfAPage {
    /// How many bytes its text is.
    fn bytes(&self) -> usize;
}

impl OfAPage for Run {
    fn bytes(&self) -> usize {
        self.text.len()
    }
}

impl OfAPage for FormField {
    fn bytes(&self) -> usize {
        self.name.len() + self.value.len()
    }
}

/// What `read` reads of the page at `from`, and of each page after it until
/// one cannot be read, or enough was.
fn read_on<T: OfAPage>(
    document: &calls::Opened,
    from: c_int,
    read: impl Fn(c_int) -> Result<Vec<T>, PdfUnreadable>,
) -> Pages<T> {
    let begun = Instant::now();
    let mut pages = Pages {
        count: document.pages(),
        read: Vec::new(),
    };
    let (mut things, mut bytes) = (0, 0);
    for index in from.. {
        if index as u64 >= pages.count {
            break;
        }
        let page = read(index);
        for thing in page.iter().flatten() {
            things += 1;
            bytes += thing.bytes();
        }
        let unreadable = page.is_err();
        pages.read.push(page);
        if unreadable || enough(begun.elapsed(), things, bytes) {
            break;
        }
    }
    pages
}

/// Whether a run that has read for so long, and so many words or widgets of so
/// many bytes, is to read no page more.
fn enough(read_for: Duration, things: usize, bytes: usize) -> bool {
    read_for >= READS_ON_FOR || things >= READS_ON_UNTIL || bytes >= READS_ON_UNTIL_BYTES
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_reads_on_until_its_time_is_over_or_it_has_read_enough() {
        let short = READS_ON_FOR - Duration::from_nanos(1);
        assert!(!enough(short, READS_ON_UNTIL - 1, READS_ON_UNTIL_BYTES - 1));
        assert!(enough(READS_ON_FOR, 0, 0));
        assert!(enough(Duration::ZERO, READS_ON_UNTIL, 0));
        assert!(enough(Duration::ZERO, 0, READS_ON_UNTIL_BYTES));
    }
}
