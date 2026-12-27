//! The Worker's PDF reader: it asks PDFium, which is linked by a program of
//! its own, `xynolog-pdfium`.
//!
//! A PDF can crash the library that opens it, or have it run without end. So
//! no service links PDFium. [`PdfiumReader`] runs the program once for each
//! question about a document, within the bounds `xynolog_bounded_program`
//! holds it to, and a program that a document ends is a question with no
//! answer: `ProgramFailed`, and never a document that is unreadable.
//!
//! **The document** is one file, which has no name and which every run is
//! handed open to be read. So a large document is not copied for each question,
//! nor held in this process at all.
//!
//! **The pages** are asked for from one on, and a run answers for that page
//! and for those after it that it comes to. What it read of the words is held
//! until a page is asked for that is not among it.
//!
//! **What is answered** may be what a document had the program say. It is read
//! as that: bytes that are no answer are a reader that failed, and so is more
//! than one document may have.
//!
//! A document is asked one question at a time, and each run waits for one of
//! the turns the reader was made with.

#![forbid(unsafe_code)]

pub mod carried;
pub mod question;

use carried::Carried;
use question::{LARGEST_DOCUMENT, MOST_PAGES, Pages, Question, Refused};
use std::fs::File;
use std::io::Error;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::{Mutex, OnceCell, Semaphore};
use xynolog_bounded_program::{Asked, Input, Limits, Program};
use xynolog_pdf_text::pdf_file::PdfFile;
use xynolog_pdf_text::pdf_reader::{
    FormField, PdfDocument, PdfReader, PdfUnreadable, Pixels, PlacedImage, Run, Unopened, Unread,
};
use xynolog_pdf_text::program::{DocumentTime, Installed, ProgramFailed};

/// The memory one run of the program may name, in bytes: the document, the
/// largest image that is decoded, and what decoding one takes, which for JPEG
/// 2000 is some 16 bytes for each pixel.
///
/// PDFium also answers that an image has no pixels when it has no memory for
/// them, and says no more. So a limit that is too low loses a page and tells
/// nobody. The largest image is decoded within this one by a test of the
/// program's.
const LARGEST_MEMORY: u64 = 1536 * 1024 * 1024;

/// What the program reads a PDF with, by which it is named.
const PDFIUM: &str = "pdfium";

/// Reads PDFs with the `xynolog-pdfium` program. See the crate's
/// documentation.
pub struct PdfiumReader {
    runs: Runs,
    installed: OnceCell<Installed>,
}

impl PdfiumReader {
    /// A reader that runs the program at `path`, its whole path, each time
    /// once it has one of `turns`.
    pub fn running(path: PathBuf, turns: Arc<Semaphore>) -> PdfiumReader {
        PdfiumReader {
            runs: Runs { path, turns },
            installed: OnceCell::new(),
        }
    }
}

/// Where the program is, and the turns its runs wait for.
#[derive(Clone)]
struct Runs {
    path: PathBuf,
    turns: Arc<Semaphore>,
}

/// What the program answers `question` with, about the document it is handed
/// as its input, in what is left of `time`; and of how many bytes that was.
async fn answered<T: Carried + Send + 'static>(
    runs: &Runs,
    question: Question,
    input: Input,
    time: &DocumentTime,
) -> Result<(T, u64), ProgramFailed> {
    let program = Program {
        path: runs.path.clone(),
        variables: Vec::new(),
        limits: Limits {
            time: question.time(),
            memory: LARGEST_MEMORY,
            output: question.largest_answer(),
        },
        locked_down: true,
        turns: runs.turns.clone(),
    };
    let arguments = question.arguments();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let turn = program.turn().await;
    let run = turn.answer(Asked {
        arguments: &arguments,
        input,
        ..Asked::default()
    });
    let answer = time.spent_on(run).await?.map_err(|unanswered| {
        let why = program.told(&arguments, &unanswered);
        if unanswered.is_unstarted() {
            ProgramFailed::Unstarted(why)
        } else {
            ProgramFailed::Ended(why)
        }
    })?;
    let bytes = answer.len() as u64;
    // An answer can be megabytes, and is read off the task's thread.
    tokio::task::spawn_blocking(move || carried::whole(&answer))
        .await
        .expect("reading an answer does not panic")
        .map(|whole| (whole, bytes))
        .ok_or_else(|| {
            ProgramFailed::Ended(format!(
                "{} printed what is no answer",
                program.named(&arguments)
            ))
        })
}

impl PdfReader for PdfiumReader {
    type Document = PdfiumDocument;

    fn name(&self) -> &'static str {
        PDFIUM
    }

    async fn installed(&self) -> Result<Installed, ProgramFailed> {
        let asked = self.installed.get_or_try_init(async || {
            // It is asked of no document, and has no document's time.
            let time = DocumentTime::of(Question::Version.time());
            let answered = answered(&self.runs, Question::Version, Input::Nothing, &time);
            let (version, _) = answered.await?;
            Ok(Installed {
                name: PDFIUM,
                version,
            })
        });
        asked.await.cloned()
    }

    fn longest_run(&self) -> Duration {
        Question::Words { from: 1 }.time()
    }

    async fn open(
        &self,
        content: &PdfFile,
        time: Arc<DocumentTime>,
    ) -> Result<PdfiumDocument, Unopened> {
        let content = content.handed_over().map_err(not_handed_over);
        let content = content.map_err(Unopened::Failed)?;
        let mut document = PdfiumDocument {
            runs: self.runs.clone(),
            content,
            time,
            answered: AtomicU64::new(0),
            pages: 0,
            words: Mutex::new(Held {
                from: 1,
                pages: Vec::new(),
            }),
        };
        let first = document.asked::<Result<Pages<Run>, Refused>>(Question::Words { from: 1 });
        let first = first.await.map_err(Unopened::Failed)??;
        if first.count > MOST_PAGES {
            return Err(Unopened::Failed(ProgramFailed::Ended(format!(
                "the program said the document has {} pages",
                first.count
            ))));
        }
        document.pages = first.count;
        document.words.get_mut().pages = first.read;
        Ok(document)
    }
}

/// A document the program has opened, and opens again for each question.
pub struct PdfiumDocument {
    runs: Runs,
    content: File,
    time: Arc<DocumentTime>,
    /// How many bytes its words and widgets were answered with.
    answered: AtomicU64,
    pages: u64,
    words: Mutex<Held>,
}

/// The words of some pages, one after another, the first of them `from`.
struct Held {
    from: u64,
    pages: Vec<Result<Vec<Run>, PdfUnreadable>>,
}

impl Held {
    fn page(&self, page: u64) -> Option<&Result<Vec<Run>, PdfUnreadable>> {
        self.pages
            .get(usize::try_from(page.checked_sub(self.from)?).ok()?)
    }
}

impl PdfiumDocument {
    /// A page the document does not have is a caller's mistake, as an index
    /// past a slice's end is.
    fn has(&self, page: u64) {
        if !(1..=self.pages).contains(&page) {
            panic!("the document has no page {page}");
        }
    }

    async fn asked<T: Carried + Send + 'static>(
        &self,
        question: Question,
    ) -> Result<T, ProgramFailed> {
        let content = self.content.try_clone().map_err(not_handed_over)?;
        let input = Input::File(content);
        let (answer, bytes) = answered(&self.runs, question, input, &self.time).await?;
        if matches!(question, Question::Words { .. } | Question::Fields { .. }) {
            let before = self.answered.fetch_add(bytes, Ordering::Relaxed);
            if before + bytes > LARGEST_DOCUMENT {
                return Err(ProgramFailed::Ended(format!(
                    "the program answered more than {LARGEST_DOCUMENT} bytes of the document's words and widgets"
                )));
            }
        }
        Ok(answer)
    }

    /// What the program answers of the document once it has opened it, which it
    /// has done before.
    async fn asked_of<T: Carried + Send + 'static>(&self, question: Question) -> Result<T, Unread> {
        self.asked::<Result<T, Refused>>(question)
            .await
            .map_err(Unread::Failed)?
            .map_err(|refused| {
                Unread::Failed(ProgramFailed::Ended(format!(
                    "a document that was opened did not open again: {refused:?}"
                )))
            })
    }
}

/// What a run comes to that was to have the document open, and did not get it.
fn not_handed_over(error: Error) -> ProgramFailed {
    ProgramFailed::Unstarted(format!("the document was not handed over: {error}"))
}

/// What a run that was asked for a page and answered for none came to.
fn none_of(page: u64) -> Unread {
    Unread::Failed(ProgramFailed::Ended(format!(
        "the program was asked for page {page}, and answered for no page"
    )))
}

impl PdfDocument for PdfiumDocument {
    fn page_count(&self) -> u64 {
        self.pages
    }

    async fn runs(&self, page: u64) -> Result<Vec<Run>, Unread> {
        self.has(page);
        // Held while the program is asked, so that who asks for the pages after this one waits for them.
        let mut words = self.words.lock().await;
        if words.page(page).is_none() {
            let read: Pages<Run> = self.asked_of(Question::Words { from: page }).await?;
            *words = Held {
                from: page,
                pages: read.read,
            };
        }
        let read = words.page(page).ok_or_else(|| none_of(page))?;
        read.clone().map_err(Unread::Unreadable)
    }

    async fn form_fields(&self) -> Result<Vec<FormField>, Unread> {
        let mut fields = Vec::new();
        let mut page = 1;
        while page <= self.pages {
            let read: Pages<FormField> = self.asked_of(Question::Fields { from: page }).await?;
            if read.read.is_empty() {
                return Err(none_of(page));
            }
            for of_page in read.read {
                fields.extend(of_page.map_err(Unread::Unreadable)?);
                page += 1;
            }
        }
        Ok(fields)
    }

    async fn placed_images(&self, page: u64) -> Result<Vec<PlacedImage>, Unread> {
        self.has(page);
        self.asked_of::<Result<_, PdfUnreadable>>(Question::Images { page })
            .await?
            .map_err(Unread::Unreadable)
    }

    async fn decode(&self, page: u64, image: &PlacedImage) -> Result<Option<Pixels>, Unread> {
        self.has(page);
        let image = image.index;
        self.asked_of::<Result<_, PdfUnreadable>>(Question::Pixels { page, image })
            .await?
            .map_err(Unread::Unreadable)
    }
}

#[cfg(test)]
mod tests;
