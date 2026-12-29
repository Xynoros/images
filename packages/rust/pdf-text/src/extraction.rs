//! A PDF's text, and where each word of it is on its pages; or the name the
//! document is declined by.
//!
//! A document is sorted into one class, and read that class's way:
//!
//! - **A**: its pages have text of their own, which is read.
//! - **B**: no page has text of its own. The images its pages paint are read
//!   by the OCR engine.
//! - **C**: some pages have text of their own and some have none. The first
//!   are read, the images of the others are read by the engine, and what the
//!   engine read follows the document's own text. `unread_pages` names each
//!   page nothing was read from.
//! - **D**: a page is a grid of cells, and is written as rows.
//! - **E**: a filled form. Each field's value is a line of the text, anchored
//!   to the field's widget.
//!
//! A document has one class. A filled form is E whatever else it is: a value
//! is nowhere else in the document, where a grid's cells are at worst read in
//! the order they were drawn. C is said of a document that would be A. A form
//! or a grid with pages that have no text keeps its class, and its pages are
//! read by the engine and named all the same.
//!
//! A document with no text to give is declined, by name: one of more than
//! `LARGEST_PDF_BYTES` bytes, or whose text has more than
//! `LARGEST_TEXT_WORDS` words or `LARGEST_TEXT_CHARACTERS` characters, as
//! `too-large`, one that asks for a password as `encrypted`, one that does not
//! open as `corrupt`, one with no text of its own whose images the engine
//! reads nothing from as `no-text-layer`, and one with no text of its own whose
//! images are in a language the engine has no data for as `language-not-taken`.
//!
//! The engine reads an image in the language the document's resource is in, and
//! in no other in its place. A page with text of its own is read whatever the
//! language, and where the engine has no data for it, the pages without are
//! among those nothing was read from.
//!
//! A program that ends before its answer is whole is asked once more. Where
//! the reader ends so again, the document has no outcome. Where the engine
//! does, its image is one nothing was read from, and the document has no
//! outcome only where nothing was read from the rest of it either.
//!
//! A document has a time for all that is run for it, which grows with its
//! pages and with the images that are read.
//!
//! White space is Unicode's White_Space property.

use crate::anchoring::anchor_runs;
use crate::floats::sum;
use crate::language::Language;
use crate::ocr_engine::{OcrEngine, OcrRead};
use crate::ocr_text::{assemble, place};
use crate::pdf_file::PdfFile;
use crate::pdf_reader::{FormField, PdfDocument, PdfReader, PlacedImage, Unopened, Unread};
use crate::program::{DocumentTime, Installed, ProgramFailed};
use crate::tables::{detect_table, render_table};
use crate::wire;
use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use xynolog::text_offsets::Offsets;
use xynolog::transport::BoxFuture;
use xynolog::types::{
    ExtractedText, ExtractionDeclined, ExtractionDeclinedReason, ExtractionMethod,
    ExtractionOutcome, OcrConfidence, PdfClass, PdfTextItem,
};

/// The largest PDF that is opened, in bytes.
///
/// A PDF is packed, so its size bounds nothing of what it opens to. It is the
/// one number known before a reader is handed the file, though, and a
/// document over it is declined by it, before any byte is read. What a page's
/// images open to is bounded apart, image by image.
pub const LARGEST_PDF_BYTES: usize = 500 * 1024 * 1024;

/// The largest image that is decoded, in pixels.
///
/// A page of US Letter scanned at 600 dots to the inch is about 34 million
/// pixels, and an A0 sheet at 300 about 35 million: both are read. An ordinary
/// page at 300 is about 8 million. A decoded image is three bytes for each
/// pixel, 144 MB at the bound, beside what its reader holds while it decodes.
/// One is held at a time, and until the engine has read it: a page of a few
/// kilobytes can place one large image a thousand times.
pub const LARGEST_IMAGE_PIXELS: u64 = 48_000_000;

/// A word the engine was less sure of than this, of 100, is counted among
/// those it was unsure of.
const LOW_CONFIDENCE: f64 = 60.0;

/// The most words a text may have: the place of each is held until the text is
/// whole.
pub const LARGEST_TEXT_WORDS: usize = 1_500_000;

/// The most characters a text may have, as its offsets count them. A few words
/// can be as long as a book.
pub const LARGEST_TEXT_CHARACTERS: usize = 15_000_000;

/// How much longer a document may take for each page it has.
const TIME_OF_A_PAGE: Duration = Duration::from_secs(10);

/// How much longer it may take for each million pixels of an image that is
/// read. The largest image is given some 144 seconds more, and an ordinary
/// page at 300 dots to the inch some 24.
const TIME_OF_A_MEGAPIXEL: Duration = Duration::from_secs(3);

/// Whom a document is read for.
pub trait Awaiting: Send + Sync {
    /// Whether anybody waits for its text still. Asked before each page.
    fn still_waits(&self) -> bool;

    /// `read` of its `pages` are read.
    fn page_read(&self, read: u64, pages: u64);

    /// `program` ended before its answer was whole, as `why` says, and is
    /// started again.
    fn ended_early(&self, program: &str, why: &str);
}

/// What came of reading a document.
#[derive(Debug, Clone, PartialEq)]
pub enum Extraction {
    Read {
        outcome: ExtractionOutcome,
        /// What it was read with: the program that opened it, and the engine
        /// where that read an image of it. None where it was too large to be
        /// opened.
        read_with: Vec<Installed>,
    },
    /// Nobody waited for it any longer.
    LeftOff,
}

/// Why a document has no outcome. None of it says anything of the document:
/// it is not declined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtractionFailed {
    /// A program that reads it could not be started.
    Unstarted { program: &'static str, why: String },
    /// A program that reads it ended before its answer was whole, twice.
    EndedAgain { program: &'static str, why: String },
    /// It was not read in the time that a document of so many pages has.
    Overdue { pages: u64 },
}

impl fmt::Display for ExtractionFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExtractionFailed::Unstarted { program, why } => {
                write!(f, "`{program}` could not be started: {why}")
            }
            ExtractionFailed::EndedAgain { program, why } => {
                write!(
                    f,
                    "`{program}` ended before its answer was whole, twice: {why}"
                )
            }
            ExtractionFailed::Overdue { pages } => {
                write!(f, "a document of {pages} pages was not read in its time")
            }
        }
    }
}

impl std::error::Error for ExtractionFailed {}

/// A program that does not say what it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unready {
    pub program: &'static str,
    pub why: ProgramFailed,
}

/// What reads PDFs, whichever programs it does so with.
pub trait ReadsPdfs: Send + Sync {
    /// What the program that opens a PDF is called.
    fn reader(&self) -> &'static str;

    /// The text of the PDF, with an item for each word of it; or the name it
    /// is declined by. `language` is the tag its resource states: English is
    /// meant by none, and by an empty one.
    fn extract<'a>(
        &'a self,
        content: PdfFile,
        language: Option<&'a str>,
        awaiting: &'a dyn Awaiting,
    ) -> BoxFuture<'a, Result<Extraction, ExtractionFailed>>;

    /// Each program it may use, whichever of them a PDF needs.
    fn programs(&self) -> BoxFuture<'_, Result<Vec<Installed>, Unready>>;
}

/// What stops a document's derivation before it is whole.
enum Stopped {
    Declined(ExtractionDeclinedReason),
    LeftOff,
    Failed(ExtractionFailed),
}

/// The language of a resource that states `tag`. None where that names none
/// that Xynolog supports.
fn language_of(tag: Option<&str>) -> Option<Language> {
    match tag {
        None | Some("") => Some(Language::english()),
        Some(tag) => Language::named(tag),
    }
}

/// A document being read, and for whom.
struct Reading<'a, Document, Data> {
    document: &'a Document,
    /// What the engine reads its images with. None where the engine has no data
    /// for the document's language.
    data: Option<&'a Data>,
    time: &'a DocumentTime,
    awaiting: &'a dyn Awaiting,
    /// How many of its pages are read.
    read: u64,
    /// Whether the engine read an image of it.
    by_engine: &'a mut bool,
}

impl<Document: PdfDocument, Data> Reading<'_, Document, Data> {
    /// Stops where nobody waits for the document any longer.
    fn goes_on(&self) -> Result<(), Stopped> {
        if self.awaiting.still_waits() {
            Ok(())
        } else {
            Err(Stopped::LeftOff)
        }
    }

    fn page_is_read(&mut self) {
        self.read += 1;
        self.awaiting
            .page_read(self.read, self.document.page_count());
    }
}

/// One page's part of the text a document has of its own.
struct Page {
    number: u64,
    start: usize,
    /// Past the line feed that ends the page.
    end: usize,
    /// The page's words, their offsets into the document's text. None for a
    /// page that draws no text.
    items: Vec<PdfTextItem>,
}

/// The text a document has of its own: each page's, in order, and a line
/// feed after each.
struct Layer {
    text: String,
    pages: Vec<Page>,
}

impl Layer {
    /// Every word of the document's own text, page after page.
    fn items(&self) -> Vec<PdfTextItem> {
        self.pages
            .iter()
            .flat_map(|page| page.items.iter().cloned())
            .collect()
    }
}

/// What the engine read of some pages: the text, an item for each word, and
/// how sure the engine was of each word.
struct Recovered {
    text: String,
    items: Vec<PdfTextItem>,
    confidences: Vec<f64>,
    /// Why the last image that the engine did not read was not, where there is
    /// one: nothing is known of what is in it.
    unread: Option<Unseen>,
}

/// Why the engine did not read an image.
enum Unseen {
    /// It ended on it twice, the second time as this says.
    EndedOn(String),
    /// It has no data for the document's language.
    NoData,
}

/// `item`, whose text began at `from`, in a text where that begins at `to`:
/// the same word at the same place.
fn moved(item: &PdfTextItem, from: usize, to: usize) -> PdfTextItem {
    PdfTextItem {
        start: wire::stated(wire::offset(item.start) - from + to),
        end: wire::stated(wire::offset(item.end) - from + to),
        ..item.clone()
    }
}

fn extracted(
    text: String,
    items: Vec<PdfTextItem>,
    method: ExtractionMethod,
    pdf_class: PdfClass,
) -> ExtractedText {
    ExtractedText {
        pdf_class: Some(pdf_class),
        ..ExtractedText::new(text, items, method)
    }
}

/// The fields of a form that count, in the order they were handed over, each
/// with its value's white space taken from its two ends.
///
/// A widget counts where its value has more than white space in it, and the
/// first such widget of a name is the field: the buttons of one choice are one
/// answer.
fn filled(fields: Vec<FormField>) -> Vec<FormField> {
    let mut named = HashSet::new();
    let mut counted = Vec::new();
    for field in fields {
        let value = field.value.trim();
        if !value.is_empty() && !named.contains(&field.name) {
            named.insert(field.name.clone());
            counted.push(FormField {
                value: value.to_owned(),
                ..field
            });
        }
    }
    counted
}

/// Class E: the document's own text, then a line `name: value` for each
/// field, the value anchored to the field's widget.
///
/// A form's answers are in its fields and are not drawn on the page, so the
/// page's own text has the labels and none of the values.
fn folded(layer: &Layer, fields: &[FormField]) -> ExtractedText {
    let mut text = layer.text.clone();
    let mut length = Offsets::of(&layer.text).len();
    let mut items = layer.items();
    for field in fields {
        let label = format!("{}: ", field.name);
        let start = length + Offsets::of(&label).len();
        let end = start + Offsets::of(&field.value).len();
        text.push_str(&label);
        text.push_str(&field.value);
        text.push('\n');
        length = end + 1;
        items.push(PdfTextItem {
            start: wire::stated(start),
            end: wire::stated(end),
            page: field.page,
            x: field.x,
            y: field.y,
            width: field.width,
            height: field.height,
        });
    }
    extracted(text, items, ExtractionMethod::Form, PdfClass::E)
}

/// Class D: each page that is a grid written as rows, and every other page as
/// it is. `None` where no page is a grid.
fn as_rows(layer: &Layer) -> Option<ExtractedText> {
    let offsets = Offsets::of(&layer.text);
    let grids: Vec<_> = layer
        .pages
        .iter()
        .map(|page| detect_table(&page.items, &offsets))
        .collect();
    if grids.iter().all(Option::is_none) {
        return None;
    }
    let mut text = String::new();
    let mut length = 0;
    let mut items = Vec::new();
    for (page, grid) in layer.pages.iter().zip(&grids) {
        match grid {
            None => {
                // The page as it is: its stretch of the text, and its words
                // moved to where that stretch now lies.
                text.push_str(
                    offsets
                        .between(page.start, page.end)
                        .expect("a page's stretch is of the document's text"),
                );
                items.extend(
                    page.items
                        .iter()
                        .map(|item| moved(item, page.start, length)),
                );
                length += page.end - page.start;
            }
            Some(grid) => {
                let (rows, cells) = render_table(grid, page.number, length);
                length += Offsets::of(&rows).len();
                text.push_str(&rows);
                items.extend(cells);
            }
        }
    }
    Some(extracted(text, items, ExtractionMethod::Table, PdfClass::D))
}

/// A document's own text in the shape of its class: a filled form's (E), or
/// else a grid's (D), or else as it is (A).
fn shaped(layer: &Layer, fields: &[FormField]) -> ExtractedText {
    if !fields.is_empty() {
        return folded(layer, fields);
    }
    if let Some(rows) = as_rows(layer) {
        return rows;
    }
    extracted(
        layer.text.clone(),
        layer.items(),
        ExtractionMethod::PdfTextLayer,
        PdfClass::A,
    )
}

/// How well the engine read, over every word it read. `None` where it read no
/// word.
fn summary(confidences: &[f64]) -> Option<OcrConfidence> {
    if confidences.is_empty() {
        return None;
    }
    let mean = sum(confidences) / confidences.len() as f64;
    Some(OcrConfidence {
        // To a tenth, and a half of a tenth goes up.
        mean: (mean * 10.0 + 0.5).floor() / 10.0,
        low_confidence_words: confidences
            .iter()
            .filter(|confidence| **confidence < LOW_CONFIDENCE)
            .count() as u64,
        total_words: confidences.len() as u64,
    })
}

/// Whether an image is one to decode, by the size its page states for it:
/// nothing of it is decoded to find out.
fn within_budget(image: &PlacedImage) -> bool {
    image.width > 0
        && image.height > 0
        && u64::from(image.width) * u64::from(image.height) <= LARGEST_IMAGE_PIXELS
}

/// What the engine made of one image.
enum Seen {
    Read {
        read: OcrRead,
        width: u32,
        height: u32,
    },
    /// The reader does not decode it.
    Undecoded,
    /// The engine ended on it twice, the second time as this says.
    EndedOn(String),
}

/// Refuses a text of more words, or more characters, than one may have.
fn within_a_text(words: usize, characters: usize) -> Result<(), Stopped> {
    if words > LARGEST_TEXT_WORDS || characters > LARGEST_TEXT_CHARACTERS {
        return Err(Stopped::Declined(ExtractionDeclinedReason::TooLarge));
    }
    Ok(())
}

/// Derives a PDF's text with one reader and one engine. It keeps nothing of a
/// document it has derived.
pub struct PdfExtractor<R, E> {
    reader: R,
    engine: E,
    /// Held from before an image is decoded until it has been read, so that
    /// one image is held at a time, of all the documents being read. Its
    /// pixels are the most that is held of a document.
    one_image: Mutex<()>,
}

impl<R: PdfReader, E: OcrEngine> ReadsPdfs for PdfExtractor<R, E> {
    fn reader(&self) -> &'static str {
        self.reader.name()
    }

    /// A document over `LARGEST_PDF_BYTES` is declined before the reader is
    /// handed it. A document that opened and has a part its reader cannot
    /// read is declined as `corrupt`, as bytes that do not open are. A
    /// document that was opened is let go of whatever comes of reading it,
    /// when it is dropped.
    fn extract<'a>(
        &'a self,
        content: PdfFile,
        language: Option<&'a str>,
        awaiting: &'a dyn Awaiting,
    ) -> BoxFuture<'a, Result<Extraction, ExtractionFailed>> {
        Box::pin(async move {
            let declined =
                |reason| ExtractionOutcome::ExtractionDeclined(ExtractionDeclined::new(reason));
            if content.length() > LARGEST_PDF_BYTES {
                return Ok(Extraction::Read {
                    outcome: declined(ExtractionDeclinedReason::TooLarge),
                    read_with: Vec::new(),
                });
            }
            let data = language_of(language).and_then(|language| self.engine.data_for(language));
            let mut by_engine = false;
            let outcome = match self.read(content, data, awaiting, &mut by_engine).await {
                Ok(outcome) => outcome,
                Err(Stopped::Declined(reason)) => declined(reason),
                Err(Stopped::LeftOff) => return Ok(Extraction::LeftOff),
                Err(Stopped::Failed(failed)) => return Err(failed),
            };
            let (reader, engine) = (&self.reader, &self.engine);
            let mut read_with =
                vec![said_by(reader.name(), awaiting, || reader.installed()).await?];
            if let Some(data) = data.filter(|_| by_engine) {
                let said = said_by(engine.name(), awaiting, || engine.installed_with(data));
                read_with.push(said.await?);
            }
            Ok(Extraction::Read { outcome, read_with })
        })
    }

    fn programs(&self) -> BoxFuture<'_, Result<Vec<Installed>, Unready>> {
        Box::pin(async move {
            let unready = |program| move |why| Unready { program, why };
            Ok(vec![
                self.reader
                    .installed()
                    .await
                    .map_err(unready(self.reader.name()))?,
                self.engine
                    .installed()
                    .await
                    .map_err(unready(self.engine.name()))?,
            ])
        })
    }
}

impl<R: PdfReader, E: OcrEngine> PdfExtractor<R, E> {
    pub fn new(reader: R, engine: E) -> PdfExtractor<R, E> {
        PdfExtractor {
            reader,
            engine,
            one_image: Mutex::new(()),
        }
    }

    pub fn reader(&self) -> &R {
        &self.reader
    }

    pub fn engine(&self) -> &E {
        &self.engine
    }

    async fn read(
        &self,
        content: PdfFile,
        data: Option<&E::Data>,
        awaiting: &dyn Awaiting,
        by_engine: &mut bool,
    ) -> Result<ExtractionOutcome, Stopped> {
        if !awaiting.still_waits() {
            return Err(Stopped::LeftOff);
        }
        // Never less than one run may take, twice; and a document has at least one page.
        let longest_run = self.reader.longest_run().max(self.engine.longest_run());
        let time = Arc::new(DocumentTime::of(longest_run * 2 + TIME_OF_A_PAGE));
        let document = {
            let open = || {
                let (content, time) = (&content, time.clone());
                async move {
                    let opened = self.reader.open(content, time).await;
                    Ok(match opened {
                        Ok(document) => Ok(document),
                        Err(Unopened::Encrypted(_)) => Err(ExtractionDeclinedReason::Encrypted),
                        Err(Unopened::Unreadable(_)) => Err(ExtractionDeclinedReason::Corrupt),
                        Err(Unopened::Failed(failed)) => return Err(Unread::Failed(failed)),
                    })
                }
            };
            let opened = self.asked(1, awaiting, open).await?;
            opened.map_err(Stopped::Declined)?
        };
        let pages = u32::try_from(document.page_count()).unwrap_or(u32::MAX);
        time.add(TIME_OF_A_PAGE.saturating_mul(pages.saturating_sub(1)));
        let mut reading = Reading {
            document: &document,
            data,
            time: &time,
            awaiting,
            read: 0,
            by_engine,
        };
        self.derived(&mut reading).await
    }

    /// What the reader answers `ask` with, of a document of `pages` pages. It
    /// is asked once more where its program ended before its answer was whole.
    async fn asked<Answer, Asking>(
        &self,
        pages: u64,
        awaiting: &dyn Awaiting,
        ask: impl Fn() -> Asking,
    ) -> Result<Answer, Stopped>
    where
        Asking: Future<Output = Result<Answer, Unread>>,
    {
        let program = self.reader.name();
        let first = ask().await;
        let answered = match first {
            Err(Unread::Failed(ProgramFailed::Ended(why))) => {
                awaiting.ended_early(program, &why);
                ask().await
            }
            answered => answered,
        };
        answered.map_err(|unread| match unread {
            Unread::Unreadable(_) => Stopped::Declined(ExtractionDeclinedReason::Corrupt),
            Unread::Failed(failed) => stopped_by(program, failed, pages),
        })
    }

    /// What an opened document comes to.
    async fn derived(
        &self,
        reading: &mut Reading<'_, R::Document, E::Data>,
    ) -> Result<ExtractionOutcome, Stopped> {
        let document = reading.document;
        let pages = document.page_count();
        let layer = self.layer(reading).await?;
        let without_text: Vec<u64> = layer
            .pages
            .iter()
            .filter(|page| page.items.is_empty())
            .map(|page| page.number)
            .collect();

        // Class B: no page draws text, so the characters are in pixels alone.
        // Its form, if it has one, is not asked for: a form's values add to a
        // document's text, and are none of their own.
        if without_text.len() == layer.pages.len() {
            let scanned = self.recovered(reading, &without_text, (0, 0)).await?;
            if scanned.text.is_empty() {
                return Err(match scanned.unread {
                    Some(Unseen::EndedOn(why)) => Stopped::Failed(ExtractionFailed::EndedAgain {
                        program: self.engine.name(),
                        why,
                    }),
                    Some(Unseen::NoData) => {
                        Stopped::Declined(ExtractionDeclinedReason::LanguageNotTaken)
                    }
                    None => Stopped::Declined(ExtractionDeclinedReason::NoTextLayer),
                });
            }
            return Ok(ExtractionOutcome::ExtractedText(ExtractedText {
                ocr_confidence: summary(&scanned.confidences),
                ..extracted(
                    scanned.text,
                    scanned.items,
                    ExtractionMethod::Ocr,
                    PdfClass::B,
                )
            }));
        }

        let fields = self
            .asked(pages, reading.awaiting, || document.form_fields())
            .await?;
        let shaped = shaped(&layer, &filled(fields));
        let characters = Offsets::of(&shaped.text).len();
        within_a_text(shaped.items.len(), characters)?;
        if without_text.is_empty() {
            return Ok(ExtractionOutcome::ExtractedText(shaped));
        }

        // A line feed ends what the engine read, and is a character of the text too.
        let before = (shaped.items.len(), characters + 1);
        let recovered = self.recovered(reading, &without_text, before).await?;
        let read_from: HashSet<u64> = recovered.items.iter().map(|item| item.page).collect();
        let unread: Vec<u64> = without_text
            .into_iter()
            .filter(|page| !read_from.contains(page))
            .collect();
        // C is said in place of A alone: a form and a grid keep their class.
        let pdf_class = match shaped.pdf_class {
            Some(PdfClass::A) => Some(PdfClass::C),
            kept => kept,
        };
        if recovered.text.is_empty() {
            return Ok(ExtractionOutcome::ExtractedText(ExtractedText {
                pdf_class,
                unread_pages: Some(unread),
                ..shaped
            }));
        }
        // What the engine read follows the document's own text, and is not put
        // between its pages: the items of the pages that have text keep their
        // offsets, and the engine's words are moved past them.
        let mut items = shaped.items;
        items.extend(
            recovered
                .items
                .iter()
                .map(|item| moved(item, 0, characters)),
        );
        Ok(ExtractionOutcome::ExtractedText(ExtractedText {
            pdf_class,
            ocr_confidence: summary(&recovered.confidences),
            unread_pages: if unread.is_empty() {
                None
            } else {
                Some(unread)
            },
            ..ExtractedText::new(
                format!("{}{}\n", shaped.text, recovered.text),
                items,
                ExtractionMethod::Ocr,
            )
        }))
    }

    /// The text a document has of its own, page after page. A page that draws
    /// none is not read yet.
    async fn layer(
        &self,
        reading: &mut Reading<'_, R::Document, E::Data>,
    ) -> Result<Layer, Stopped> {
        let document = reading.document;
        let count = document.page_count();
        let mut pages = Vec::new();
        let mut text = String::new();
        let mut length = 0;
        let mut words = 0;
        for number in 1..=count {
            reading.goes_on()?;
            let runs = self
                .asked(count, reading.awaiting, || document.runs(number))
                .await?;
            let anchored = anchor_runs(&runs, number);
            words += anchored.items.len();
            let start = length;
            length += Offsets::of(&anchored.text).len() + 1;
            within_a_text(words, length)?;
            text.push_str(&anchored.text);
            text.push('\n');
            if !anchored.items.is_empty() {
                reading.page_is_read();
            }
            pages.push(Page {
                number,
                start,
                end: length,
                items: anchored
                    .items
                    .iter()
                    .map(|item| moved(item, 0, start))
                    .collect(),
            });
        }
        Ok(Layer { text, pages })
    }

    /// What the engine reads of the images some pages paint: the text, with
    /// each word placed on its page. The document has so many words, and
    /// characters, before it.
    ///
    /// The engine is asked once for each image, and an image's pixels are let
    /// go of before the next one is decoded. An image over the pixel budget is
    /// not decoded, nor is any where the engine has no data for the document's
    /// language, and one its reader does not decode is passed over. The
    /// texts of one page's images are a line feed apart, and two pages' an
    /// empty line apart. A page nothing was read from has no item.
    async fn recovered(
        &self,
        reading: &mut Reading<'_, R::Document, E::Data>,
        pages: &[u64],
        (words_before, characters_before): (usize, usize),
    ) -> Result<Recovered, Stopped> {
        let document = reading.document;
        let mut text = String::new();
        let mut length = 0;
        let mut items = Vec::new();
        let mut confidences = Vec::new();
        let mut unread = None;
        let mut last = None;
        for &page in pages {
            reading.goes_on()?;
            let images = self
                .asked(document.page_count(), reading.awaiting, || {
                    document.placed_images(page)
                })
                .await?;
            for image in images.iter().filter(|image| within_budget(image)) {
                let Some(data) = reading.data else {
                    unread = Some(Unseen::NoData);
                    continue;
                };
                let (read, width, height) = match self.seen(reading, data, page, image).await? {
                    Seen::Read {
                        read,
                        width,
                        height,
                    } => (read, width, height),
                    Seen::Undecoded => continue,
                    Seen::EndedOn(why) => {
                        unread = Some(Unseen::EndedOn(why));
                        continue;
                    }
                };
                let found = assemble(&read);
                if found.text.trim().is_empty() {
                    continue;
                }
                if let Some(before) = last {
                    let between = if before == page { "\n" } else { "\n\n" };
                    text.push_str(between);
                    length += Offsets::of(between).len();
                }
                items.extend(place(
                    &found.words,
                    width,
                    height,
                    &image.matrix,
                    page,
                    length,
                ));
                length += Offsets::of(&found.text).len();
                within_a_text(words_before + items.len(), characters_before + length)?;
                confidences.extend(found.words.iter().map(|word| word.confidence));
                text.push_str(&found.text);
                last = Some(page);
            }
            reading.page_is_read();
        }
        Ok(Recovered {
            text,
            items,
            confidences,
            unread,
        })
    }

    /// What the engine makes of one image of a page with `data`, once no other
    /// image is held. Its pixels are held by the engine alone while it reads
    /// them, so they are decoded again where it is asked once more.
    async fn seen(
        &self,
        reading: &mut Reading<'_, R::Document, E::Data>,
        data: &E::Data,
        page: u64,
        image: &PlacedImage,
    ) -> Result<Seen, Stopped> {
        let (document, awaiting) = (reading.document, reading.awaiting);
        let pages = document.page_count();
        let megapixels = f64::from(image.width) * f64::from(image.height) / 1e6;
        reading.time.add(TIME_OF_A_MEGAPIXEL.mul_f64(megapixels));
        let mut ended = None;
        let _only_this_image = self.one_image.lock().await;
        loop {
            let decode = || document.decode(page, image);
            let Some(pixels) = self.asked(pages, awaiting, decode).await? else {
                return Ok(Seen::Undecoded);
            };
            let (width, height) = (pixels.width(), pixels.height());
            let program = self.engine.name();
            match self.engine.read(pixels, data, reading.time).await {
                Ok(read) => {
                    *reading.by_engine = true;
                    return Ok(Seen::Read {
                        read,
                        width,
                        height,
                    });
                }
                Err(ProgramFailed::Ended(why)) if ended.is_none() => {
                    awaiting.ended_early(program, &why);
                    ended = Some(why);
                }
                Err(ProgramFailed::Ended(why)) => return Ok(Seen::EndedOn(why)),
                Err(failed) => return Err(stopped_by(program, failed, pages)),
            }
        }
    }
}

/// What `program` says it is, which `ask` asks. It is asked once more where it
/// ended before it had said so.
async fn said_by<Asking>(
    program: &'static str,
    awaiting: &dyn Awaiting,
    ask: impl Fn() -> Asking,
) -> Result<Installed, ExtractionFailed>
where
    Asking: Future<Output = Result<Installed, ProgramFailed>>,
{
    let said = match ask().await {
        Err(ProgramFailed::Ended(why)) => {
            awaiting.ended_early(program, &why);
            ask().await
        }
        said => said,
    };
    said.map_err(|failed| match failed {
        ProgramFailed::Unstarted(why) => ExtractionFailed::Unstarted { program, why },
        failed => ExtractionFailed::EndedAgain {
            program,
            why: failed.to_string(),
        },
    })
}

/// What a document of `pages` pages comes to where `program` failed it, and is
/// not asked again.
fn stopped_by(program: &'static str, failed: ProgramFailed, pages: u64) -> Stopped {
    Stopped::Failed(match failed {
        ProgramFailed::Unstarted(why) => ExtractionFailed::Unstarted { program, why },
        ProgramFailed::Ended(why) => ExtractionFailed::EndedAgain { program, why },
        ProgramFailed::Overdue => ExtractionFailed::Overdue { pages },
    })
}
