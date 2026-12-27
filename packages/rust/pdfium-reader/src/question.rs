//! What the program is asked, and what it answers each question with.
//!
//! A question is the program's arguments, the document is its standard input,
//! and the answer is all it prints, written as [`Carried`](crate::carried::Carried).

use std::time::Duration;
use xynolog::timing::READER_TIMEOUT;
use xynolog_pdf_text::extraction::LARGEST_IMAGE_PIXELS;
use xynolog_pdf_text::pdf_reader::{PdfEncrypted, PdfUnreadable, Unopened};

/// One question. A page is counted from 1, and an image of a page from 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Question {
    /// The version of the PDFium the program has: a `String`. It is asked with
    /// no document.
    Version,
    /// The words of the page `from`, and of the pages after it as far as the
    /// program reads on: `Result<Pages<Run>, Refused>`.
    Words { from: u64 },
    /// The form's widgets, page by page as its words are:
    /// `Result<Pages<FormField>, Refused>`.
    Fields { from: u64 },
    /// The images `page` paints:
    /// `Result<Result<Vec<PlacedImage>, PdfUnreadable>, Refused>`.
    Images { page: u64 },
    /// One of them as pixels:
    /// `Result<Result<Option<Pixels>, PdfUnreadable>, Refused>`.
    Pixels { page: u64, image: usize },
}

/// How long the program reads on for, from page to page, in one run. A page
/// it has begun is read to its end.
///
/// A document is opened anew for every question, which can take longer than
/// to read a page of it. So a run answers for as many pages as it comes to.
pub const READS_ON_FOR: Duration = Duration::from_secs(5);

/// How many words, or widgets, end a run's reading on. Their places are some
/// five megabytes.
pub const READS_ON_UNTIL: usize = 100_000;

/// How many bytes of text end a run's reading on, however few words it is: a
/// document of long words is then counted page by page, and is not a run that
/// answered with too much.
pub const READS_ON_UNTIL_BYTES: usize = 16 * 1024 * 1024;

/// The most bytes the program may answer with where it is asked for no
/// pixels: a page's words and those of the pages before it, which are fewer
/// than [`READS_ON_UNTIL`] and [`READS_ON_UNTIL_BYTES`].
const LARGEST_WORDS: u64 = 64 * 1024 * 1024;

/// The most bytes the program may answer with of one document's words and
/// widgets together, over every run: what is made of them is held until the
/// document is read.
pub(crate) const LARGEST_DOCUMENT: u64 = 256 * 1024 * 1024;

/// The most pages a document may be said to have. Something is held of each.
pub(crate) const MOST_PAGES: u64 = 1_000_000;

/// The most bytes an image may be answered with: every pixel of the largest
/// that is asked for, and what is said of its size.
const LARGEST_PIXELS: u64 = LARGEST_IMAGE_PIXELS * 3 + 1024;

/// Pages of a document, from the one that was asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Pages<T> {
    /// How many pages the document has.
    pub count: u64,
    /// What each page has, one after another. The last may be one that could
    /// not be read.
    pub read: Vec<Result<Vec<T>, PdfUnreadable>>,
}

/// Why the program did not open a document. This is an answer: the program
/// ends well with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    Encrypted(PdfEncrypted),
    Unreadable(PdfUnreadable),
}

impl From<Refused> for Unopened {
    fn from(refused: Refused) -> Unopened {
        match refused {
            Refused::Encrypted(why) => Unopened::Encrypted(why),
            Refused::Unreadable(why) => Unopened::Unreadable(why),
        }
    }
}

impl Question {
    /// The program's arguments for this question.
    pub fn arguments(&self) -> Vec<String> {
        let (named, numbers) = match *self {
            Question::Version => ("version", vec![]),
            Question::Words { from } => ("words", vec![from]),
            Question::Fields { from } => ("fields", vec![from]),
            Question::Images { page } => ("images", vec![page]),
            Question::Pixels { page, image } => ("pixels", vec![page, image as u64]),
        };
        let numbers = numbers.iter().map(u64::to_string);
        std::iter::once(named.to_owned()).chain(numbers).collect()
    }

    /// The question these arguments are, or `None` where they are none.
    pub fn asked(arguments: &[String]) -> Option<Question> {
        let (named, numbers) = arguments.split_first()?;
        let numbers: Vec<u64> = numbers
            .iter()
            .map(|number| number.parse().ok())
            .collect::<Option<_>>()?;
        Some(match (named.as_str(), numbers.as_slice()) {
            ("version", []) => Question::Version,
            ("words", &[from]) => Question::Words { from },
            ("fields", &[from]) => Question::Fields { from },
            ("images", &[page]) => Question::Images { page },
            ("pixels", &[page, image]) => Question::Pixels {
                page,
                image: image.try_into().ok()?,
            },
            _ => return None,
        })
    }

    /// How long a run may take. One that reads on begins its last page before
    /// [`READS_ON_FOR`] is over, so no page has less than its own time.
    pub(crate) fn time(&self) -> Duration {
        match self {
            Question::Words { .. } | Question::Fields { .. } => READER_TIMEOUT + READS_ON_FOR,
            Question::Version | Question::Images { .. } | Question::Pixels { .. } => READER_TIMEOUT,
        }
    }

    /// The most bytes it may be answered with.
    pub(crate) fn largest_answer(&self) -> u64 {
        match self {
            Question::Pixels { .. } => LARGEST_PIXELS,
            Question::Version
            | Question::Words { .. }
            | Question::Fields { .. }
            | Question::Images { .. } => LARGEST_WORDS,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_is_its_arguments_and_they_are_no_other_question() {
        for (question, arguments) in [
            (Question::Version, &["version"][..]),
            (Question::Words { from: 1 }, &["words", "1"]),
            (Question::Fields { from: 21 }, &["fields", "21"]),
            (Question::Images { page: 3 }, &["images", "3"]),
            (
                Question::Pixels { page: 3, image: 0 },
                &["pixels", "3", "0"],
            ),
        ] {
            assert_eq!(question.arguments(), arguments);
            assert_eq!(Question::asked(&question.arguments()), Some(question));
        }
    }

    #[test]
    fn arguments_that_are_no_question_are_none() {
        for arguments in [
            &[][..],
            &["pages"],
            &["version", "1"],
            &["words"],
            &["words", "one"],
            &["words", "-1"],
            &["pixels", "1"],
            &["pixels", "1", "2", "3"],
        ] {
            let given: Vec<String> = arguments.iter().map(|&word| word.to_owned()).collect();
            assert_eq!(Question::asked(&given), None, "{arguments:?}");
        }
    }
}
