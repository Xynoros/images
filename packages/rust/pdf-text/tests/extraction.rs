//! A PDF's text by its class, or the name it is declined by: this crate's own
//! rules, on a reader and an engine that read nothing.
//!
//! A document is stated here as what a reader hands over of it (the words
//! drawn on each page, one run for each word; its form's widgets; the images
//! each page paints) and an image as what an engine reads of it. So what is
//! held is what is made of those: a document's class and method, its
//! text, where each item is and which stretch of the text it selects, the
//! pages nothing was read from, and what is never asked of a reader or an
//! engine. What the real reader and the real engine make of a real file is
//! held by their own tests.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::task::{Context, Waker};
use std::time::Duration;
use tokio::time::Instant;
use xynolog::text_offsets::Offsets;
use xynolog::types::{
    ExtractedText, ExtractionDeclined, ExtractionDeclinedReason, ExtractionMethod,
    ExtractionOutcome, OcrConfidence, PdfClass, PdfTextItem,
};
use xynolog_pdf_text::anchoring::anchor_runs;
use xynolog_pdf_text::extraction::{
    Extraction, ExtractionFailed, LARGEST_PDF_BYTES, LARGEST_TEXT_CHARACTERS, LARGEST_TEXT_WORDS,
    PdfExtractor, ReadsPdfs, Unready,
};
use xynolog_pdf_text::language::Language;
use xynolog_pdf_text::ocr_engine::{OcrEngine, OcrLine, OcrParagraph, OcrRead, OcrWord, Rect};
use xynolog_pdf_text::pdf_file::PdfFile;
use xynolog_pdf_text::pdf_reader::{
    FormField, Matrix, PdfEncrypted, PdfReader, PdfUnreadable, Pixels, Run, Unopened, Unread,
};
use xynolog_pdf_text::program::{DocumentTime, Installed, ProgramFailed};
use xynolog_pdf_text::scripted::{
    ENGINE, LONGEST_RUN, READER, ScriptedDocument, ScriptedImage, ScriptedOcrEngine,
    ScriptedOpened, ScriptedPage, ScriptedPdfReader, Waiter, installed, installed_with, pdf_of,
};
use xynolog_protocol_data::worker_extraction_cases;

const CONTENT: &[u8] = b"%PDF the bytes of the document a test states";

/// The matrix that places an image over the whole of a US Letter page.
const WHOLE_PAGE: Matrix = Matrix {
    a: 612.0,
    b: 0.0,
    c: 0.0,
    d: 792.0,
    e: 0.0,
    f: 0.0,
};

fn declined(reason: ExtractionDeclinedReason) -> ExtractionOutcome {
    ExtractionOutcome::ExtractionDeclined(ExtractionDeclined::new(reason))
}

fn no_text_layer() -> ExtractionOutcome {
    declined(ExtractionDeclinedReason::NoTextLayer)
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Rect {
    Rect { x0, y0, x1, y1 }
}

fn item(start: u64, end: u64, page: u64, x: f64, y: f64, width: f64, height: f64) -> PdfTextItem {
    PdfTextItem {
        start,
        end,
        page,
        x,
        y,
        width,
        height,
    }
}

// ── Stating a document ─────────────────────────────────────────────────

/// A word drawn at a place, 30 points wide and 12 high.
fn word(text: &str, x: f64, y: f64) -> Run {
    Run {
        text: text.to_owned(),
        x,
        y,
        width: 30.0,
        height: 12.0,
        ends_line: false,
    }
}

/// A word drawn at a place, 30 points wide and 12 high, which ends its line.
fn last_word(text: &str, x: f64, y: f64) -> Run {
    Run {
        ends_line: true,
        ..word(text, x, y)
    }
}

/// The words of one line of 12-point text drawn from `x`.
fn line(text: &str, x: f64, y: f64) -> Vec<Run> {
    line_sized(text, x, y, 12.0)
}

/// The words of one line drawn from `x`: each half its size wide for each of
/// its characters and a quarter of its size from the last.
///
/// The last word ends the line.
fn line_sized(text: &str, x: f64, y: f64, size: f64) -> Vec<Run> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut runs = Vec::new();
    let mut at = x;
    for (index, each) in words.iter().enumerate() {
        let width = size / 2.0 * Offsets::of(each).len() as f64;
        runs.push(Run {
            text: (*each).to_owned(),
            x: at,
            y,
            width,
            height: size,
            ends_line: index == words.len() - 1,
        });
        at += width + size / 4.0;
    }
    runs
}

/// A page that draws these runs and paints no image.
fn drawing(runs: Vec<Run>) -> ScriptedPage {
    ScriptedPage {
        runs,
        ..ScriptedPage::default()
    }
}

/// A page that draws no text and paints these images.
fn painting(images: Vec<ScriptedImage>) -> ScriptedPage {
    ScriptedPage {
        images,
        ..ScriptedPage::default()
    }
}

/// A page nothing is handed over of, for this.
fn unread(unread: Unread) -> ScriptedPage {
    ScriptedPage {
        unread: Some(unread),
        ..ScriptedPage::default()
    }
}

/// A page its reader cannot read.
fn unreadable() -> ScriptedPage {
    unread(Unread::Unreadable(PdfUnreadable(
        "the page does not parse".to_owned(),
    )))
}

/// A page that draws these lines from its top left, 20 points apart.
fn page_of(lines: &[&str]) -> ScriptedPage {
    drawing(
        lines
            .iter()
            .enumerate()
            .flat_map(|(down, stated)| line(stated, 72.0, 720.0 - 20.0 * down as f64))
            .collect(),
    )
}

/// A document of these pages, with no form.
fn document(pages: Vec<ScriptedPage>) -> ScriptedDocument {
    ScriptedDocument {
        pages,
        ..ScriptedDocument::default()
    }
}

/// A grid drawn row by row, 24 points apart, each row's cells at the columns'
/// places.
fn grid(rows: &[[&str; 3]], columns: &[f64; 3]) -> Vec<Run> {
    let mut runs = Vec::new();
    for (down, row) in rows.iter().enumerate() {
        for (stated, x) in row.iter().zip(columns) {
            runs.extend(line(stated, *x, 720.0 - 24.0 * down as f64));
        }
    }
    runs
}

/// A widget of a form on the first page, 80 points by 14 from 100 across and
/// 600 up.
fn field(name: &str, value: &str) -> FormField {
    field_at(name, value, 600.0)
}

/// A widget of a form on the first page, 80 points by 14 from 100 across and
/// `y` up.
fn field_at(name: &str, value: &str, y: f64) -> FormField {
    FormField {
        name: name.to_owned(),
        value: value.to_owned(),
        page: 1,
        x: 100.0,
        y,
        width: 80.0,
        height: 14.0,
    }
}

/// The pixels of an image 100 by 100, every byte of them `mark`: images of
/// two marks are two images to an engine.
fn pixels(mark: u8) -> Pixels {
    Pixels::new(100, 100, vec![mark; 30_000]).expect("three bytes for each pixel")
}

/// An image 100 by 100 that a page paints over the whole of itself, which
/// decodes to `pixels(mark)`.
fn scan(mark: u8) -> ScriptedImage {
    scan_placed(mark, WHOLE_PAGE)
}

/// An image 100 by 100 that a page paints where `matrix` places it, which
/// decodes to `pixels(mark)`.
fn scan_placed(mark: u8, matrix: Matrix) -> ScriptedImage {
    ScriptedImage {
        width: 100,
        height: 100,
        matrix,
        pixels: Some(pixels(mark)),
    }
}

/// An image its page states as `width` by `height`, which decodes to
/// `pixels(1)` whatever is stated.
fn stating(width: u32, height: u32) -> ScriptedImage {
    stating_marked(width, height, 1)
}

/// An image its page states as `width` by `height`, which decodes to
/// `pixels(mark)` whatever is stated.
fn stating_marked(width: u32, height: u32, mark: u8) -> ScriptedImage {
    ScriptedImage {
        width,
        height,
        matrix: WHOLE_PAGE,
        pixels: Some(pixels(mark)),
    }
}

/// A document of one page, which draws no text and paints these images.
fn scanned(images: Vec<ScriptedImage>) -> ScriptedDocument {
    document(vec![painting(images)])
}

// ── Stating what an engine reads ───────────────────────────────────────

/// What an engine reads of an image: one paragraph of these lines, 25 pixels
/// apart, the engine 90 sure of each word.
fn read_of(lines: &[&str]) -> OcrRead {
    let made = lines
        .iter()
        .enumerate()
        .map(|(down, stated)| {
            let top = 25.0 * down as f64;
            let words = stated
                .split_whitespace()
                .enumerate()
                .map(|(at, each)| OcrWord {
                    text: each.to_owned(),
                    confidence: 90.0,
                    rect: rect(
                        10.0 * at as f64,
                        top + 5.0,
                        10.0 * at as f64 + 8.0,
                        top + 20.0,
                    ),
                    after_space: true,
                })
                .collect();
            OcrLine {
                rect: rect(0.0, top, 100.0, top + 25.0),
                words,
            }
        })
        .collect();
    OcrRead {
        paragraphs: vec![OcrParagraph { lines: made }],
    }
}

/// What an engine reads of an image with one word in it, alone on its line.
fn one_word(text: &str, at: Rect) -> OcrRead {
    OcrRead {
        paragraphs: vec![OcrParagraph {
            lines: vec![OcrLine {
                rect: at,
                words: vec![OcrWord {
                    text: text.to_owned(),
                    confidence: 90.0,
                    rect: at,
                    after_space: false,
                }],
            }],
        }],
    }
}

/// What an engine reads of an image: one line with a word for each of
/// `confidences`, the engine that sure of it.
fn sure(confidences: &[f64]) -> OcrRead {
    let at = rect(0.0, 0.0, 100.0, 10.0);
    let words = confidences
        .iter()
        .enumerate()
        .map(|(index, each)| OcrWord {
            text: format!("w{index}"),
            confidence: *each,
            rect: at,
            after_space: true,
        })
        .collect();
    OcrRead {
        paragraphs: vec![OcrParagraph {
            lines: vec![OcrLine { rect: at, words }],
        }],
    }
}

// ── Deriving, and reading what came of it ──────────────────────────────

/// The document a reader was told `CONTENT` is.
async fn content() -> PdfFile {
    PdfFile::of(CONTENT).await.expect("the PDF is written")
}

/// What the document a reader was told `CONTENT` is comes to, for somebody
/// who waits until it is read.
async fn read<R: PdfReader, E: OcrEngine>(
    extractor: &PdfExtractor<R, E>,
) -> Result<ExtractionOutcome, ExtractionFailed> {
    read_for(extractor, &Waiter::default()).await
}

async fn read_for<R: PdfReader, E: OcrEngine>(
    extractor: &PdfExtractor<R, E>,
    waiter: &Waiter,
) -> Result<ExtractionOutcome, ExtractionFailed> {
    match extractor.extract(content().await, None, waiter).await? {
        Extraction::Read { outcome, .. } => Ok(outcome),
        Extraction::LeftOff => panic!("somebody waited for the document"),
    }
}

/// What came of deriving one document, with the reader and the engine it was
/// derived with.
struct Derived {
    outcome: ExtractionOutcome,
    extractor: PdfExtractor<ScriptedPdfReader, ScriptedOcrEngine>,
}

impl Derived {
    fn opened(&self) -> Vec<Vec<u8>> {
        self.extractor.reader().opened()
    }

    fn closed(&self) -> Vec<ScriptedDocument> {
        self.extractor.reader().closed()
    }

    fn decoded(&self) -> Vec<(u64, usize)> {
        self.extractor.reader().decoded()
    }

    fn asked(&self) -> Vec<Pixels> {
        self.extractor.engine().asked()
    }
}

fn reader_of(stated: Result<ScriptedDocument, Unopened>) -> ScriptedPdfReader {
    ScriptedPdfReader::new([(CONTENT.to_vec(), stated)])
}

/// An engine that reads, of the image of each mark, what is stated for it.
fn engine_reading(reads: &[(u8, OcrRead)]) -> ScriptedOcrEngine {
    ScriptedOcrEngine::new(
        reads
            .iter()
            .map(|(mark, read)| (pixels(*mark).rgb().to_vec(), read.clone())),
    )
}

/// Derive the document a reader was told `CONTENT` is, with an engine that
/// reads `reads` of the images of those marks.
async fn derive(stated: Result<ScriptedDocument, Unopened>, reads: &[(u8, OcrRead)]) -> Derived {
    let extractor = PdfExtractor::new(reader_of(stated), engine_reading(reads));
    let outcome = read(&extractor)
        .await
        .expect("the scripted engine does not fail");
    Derived { outcome, extractor }
}

/// What is derived of a document that is not declined.
async fn extracted(stated: ScriptedDocument, reads: &[(u8, OcrRead)]) -> ExtractedText {
    match derive(Ok(stated), reads).await.outcome {
        ExtractionOutcome::ExtractedText(out) => out,
        ExtractionOutcome::ExtractionDeclined(declined) => panic!("declined: {declined:?}"),
    }
}

/// The stretch of the text each item's offsets select.
fn quoted(out: &ExtractedText) -> Vec<&str> {
    let offsets = Offsets::of(&out.text);
    out.items
        .iter()
        .map(|item| {
            let at = |stated| usize::try_from(stated).expect("an item's offset fits in a usize");
            offsets
                .between(at(item.start), at(item.end))
                .expect("an item's offsets are into the text")
        })
        .collect()
}

/// Each item's offsets.
fn spans(out: &ExtractedText) -> Vec<(u64, u64)> {
    out.items
        .iter()
        .map(|item| (item.start, item.end))
        .collect()
}

/// The page each item is on.
fn pages(out: &ExtractedText) -> Vec<u64> {
    out.items.iter().map(|item| item.page).collect()
}

// ── Class A: text of its own ───────────────────────────────────────────

#[tokio::test]
async fn a_document_whose_pages_have_text_is_read_as_that_text_with_an_item_for_each_word() {
    let runs = line("known phrase from fixture", 72.0, 720.0);
    let out = extracted(document(vec![drawing(runs.clone())]), &[]).await;
    assert_eq!(
        out,
        ExtractedText {
            pdf_class: Some(PdfClass::A),
            ..ExtractedText::new(
                "known phrase from fixture\n\n".to_owned(),
                anchor_runs(&runs, 1).items,
                ExtractionMethod::PdfTextLayer,
            )
        }
    );
    assert_eq!(quoted(&out), ["known", "phrase", "from", "fixture"]);
}

#[tokio::test]
async fn a_documents_text_is_its_pages_in_order_each_ended_by_a_line_feed_and_no_page_is_named_unread()
 {
    let out = extracted(
        document(vec![
            page_of(&["content on page one"]),
            page_of(&["content on page two"]),
        ]),
        &[],
    )
    .await;
    assert_eq!(out.text, "content on page one\n\ncontent on page two\n\n");
    assert_eq!(out.pdf_class, Some(PdfClass::A));
    assert_eq!(out.unread_pages, None);
    assert_eq!(pages(&out), [1, 1, 1, 1, 2, 2, 2, 2]);
    assert_eq!(
        quoted(&out),
        [
            "content", "on", "page", "one", "content", "on", "page", "two"
        ]
    );
    // The second page's words are 21 code points on: the first page's 20, and the line feed that
    // ends the page.
    assert_eq!(spans(&out)[4..], [(21, 28), (29, 31), (32, 36), (37, 40)]);
}

#[tokio::test]
async fn a_document_whose_pages_all_have_text_has_none_of_its_images_decoded_and_the_engine_is_not_asked()
 {
    let pictured = ScriptedPage {
        runs: line("a page with a picture", 72.0, 720.0),
        images: vec![scan(1)],
        unread: None,
    };
    let derived = derive(
        Ok(document(vec![pictured])),
        &[(1, read_of(&["NEVER READ"]))],
    )
    .await;
    assert!(derived.decoded().is_empty());
    assert!(derived.asked().is_empty());
}

#[tokio::test]
async fn lines_of_prose_stay_prose() {
    let out = extracted(
        document(vec![page_of(&[
            "first line of text",
            "second line of text",
            "third line of text",
        ])]),
        &[],
    )
    .await;
    assert_eq!(out.pdf_class, Some(PdfClass::A));
    assert_eq!(
        out.text,
        "first line of text\nsecond line of text\nthird line of text\n\n"
    );
}

#[tokio::test]
async fn two_columns_of_prose_two_lines_long_stay_prose() {
    let columns = [
        line("left column line one", 72.0, 720.0),
        line("left column line two", 72.0, 700.0),
        line("right column line one", 320.0, 720.0),
        line("right column line two", 320.0, 700.0),
    ]
    .concat();
    let out = extracted(document(vec![drawing(columns)]), &[]).await;
    assert_eq!(out.pdf_class, Some(PdfClass::A));
    assert!(!out.text.contains('|'));
    assert!(!out.text.contains("oneleft"));
}

// ── Class B: no text of its own ────────────────────────────────────────

#[tokio::test]
async fn a_document_with_no_text_and_no_image_is_declined_and_the_engine_is_not_asked() {
    let derived = derive(Ok(scanned(vec![])), &[]).await;
    assert_eq!(derived.outcome, no_text_layer());
    assert!(derived.asked().is_empty());
}

#[tokio::test]
async fn a_document_of_no_pages_is_declined_the_same_way() {
    assert_eq!(
        derive(Ok(document(vec![])), &[]).await.outcome,
        no_text_layer()
    );
}

#[tokio::test]
async fn a_scan_the_engine_reads_nothing_from_is_declined_and_the_engine_was_handed_its_image() {
    // The name says that reading was tried and came to nothing: so the image reached the engine.
    let derived = derive(Ok(scanned(vec![scan(1)])), &[]).await;
    assert_eq!(derived.outcome, no_text_layer());
    assert_eq!(derived.decoded(), [(1, 0)]);
    assert_eq!(derived.asked(), [pixels(1)]);
}

#[tokio::test]
async fn a_scan_is_read_by_the_engine_and_every_word_is_an_item_that_selects_it() {
    let out = extracted(
        scanned(vec![scan(1)]),
        &[(1, read_of(&["RECOVERED FROM", "THE SCAN"]))],
    )
    .await;
    assert_eq!(out.text, "RECOVERED FROM\nTHE SCAN");
    assert_eq!(out.pdf_class, Some(PdfClass::B));
    assert_eq!(out.method, ExtractionMethod::Ocr);
    assert_eq!(out.unread_pages, None);
    assert_eq!(quoted(&out), ["RECOVERED", "FROM", "THE", "SCAN"]);
    assert_eq!(pages(&out), [1, 1, 1, 1]);
    assert_eq!(
        out.ocr_confidence,
        Some(OcrConfidence {
            mean: 90.0,
            low_confidence_words: 0,
            total_words: 4
        })
    );
}

#[tokio::test]
async fn a_word_read_from_pixels_is_placed_on_its_page_by_the_matrix_that_placed_its_image() {
    // The image is drawn 300 by 400 points from (100, 200). The word is the middle half of its
    // width, from a quarter to a half of the way down it.
    let placed = Matrix {
        a: 300.0,
        b: 0.0,
        c: 0.0,
        d: 400.0,
        e: 100.0,
        f: 200.0,
    };
    let out = extracted(
        scanned(vec![scan_placed(1, placed)]),
        &[(1, one_word("SCANNED", rect(25.0, 25.0, 75.0, 50.0)))],
    )
    .await;
    assert_eq!(out.items, [item(0, 7, 1, 175.0, 400.0, 150.0, 100.0)]);
}

#[tokio::test]
async fn a_word_is_placed_by_the_size_its_image_decodes_to_and_not_by_the_size_its_page_states() {
    // Stated 400 by 200, decoded 100 by 100: the word is the top left quarter of what was decoded.
    let out = extracted(
        scanned(vec![stating(400, 200)]),
        &[(1, one_word("HALF", rect(0.0, 0.0, 50.0, 50.0)))],
    )
    .await;
    assert_eq!(out.items, [item(0, 4, 1, 0.0, 396.0, 306.0, 396.0)]);
}

#[tokio::test]
async fn the_texts_of_one_pages_images_are_a_line_feed_apart_and_two_pages_an_empty_line_apart() {
    let stated = document(vec![
        painting(vec![scan(1), scan(2), scan(3)]),
        painting(vec![scan(4)]),
    ]);
    let reads = [
        (1, read_of(&["one"])),
        (3, read_of(&["three"])),
        (4, read_of(&["four"])),
    ];
    let derived = derive(Ok(stated), &reads).await;
    let ExtractionOutcome::ExtractedText(out) = &derived.outcome else {
        panic!("declined: {:?}", derived.outcome);
    };
    // The second image has nothing legible in it, and leaves no line of its own.
    assert_eq!(out.text, "one\nthree\n\nfour");
    assert_eq!(quoted(out), ["one", "three", "four"]);
    assert_eq!(pages(out), [1, 1, 2]);
    // The engine is asked once for each image, in the order of the pages.
    assert_eq!(
        derived.asked(),
        [pixels(1), pixels(2), pixels(3), pixels(4)]
    );
}

/// An engine that notes how many images `reader` had decoded each time it was
/// asked.
struct Watching {
    reader: ScriptedPdfReader,
    decoded: Mutex<Vec<usize>>,
}

impl OcrEngine for Watching {
    type Data = ();

    fn name(&self) -> &'static str {
        "watching"
    }

    async fn installed(&self) -> Result<Installed, ProgramFailed> {
        Ok(installed(self.name()))
    }

    fn data_for(&self, _: Language) -> Option<&()> {
        Some(&())
    }

    async fn installed_with(&self, _: &()) -> Result<Installed, ProgramFailed> {
        self.installed().await
    }

    fn longest_run(&self) -> Duration {
        LONGEST_RUN
    }

    async fn read(&self, _: Pixels, _: &(), _: &DocumentTime) -> Result<OcrRead, ProgramFailed> {
        let decoded = self.reader.decoded().len();
        self.decoded.lock().expect("no test panicked").push(decoded);
        Ok(OcrRead::default())
    }
}

#[tokio::test]
async fn an_image_is_read_before_the_next_is_decoded_however_often_its_page_places_it() {
    let reader = reader_of(Ok(scanned(vec![scan(1); 40])));
    let engine = Watching {
        reader: reader.clone(),
        decoded: Mutex::default(),
    };
    let extractor = PdfExtractor::new(reader, engine);
    assert_eq!(read(&extractor).await, Ok(no_text_layer()));
    let decoded = extractor.engine().decoded.lock().expect("no test panicked");
    assert_eq!(*decoded, (1..=40).collect::<Vec<_>>());
}

#[tokio::test]
async fn a_scan_whose_only_word_is_an_information_separator_is_read_and_not_declined() {
    // U+001C is no white space, so the engine read a word. Python's `strip` took it, and declined
    // the document as no-text-layer.
    let out = extracted(scanned(vec![scan(1)]), &[(1, read_of(&["\u{1c}"]))]).await;
    assert_eq!(out.text, "\u{1c}");
    assert_eq!(out.pdf_class, Some(PdfClass::B));
    assert_eq!(quoted(&out), ["\u{1c}"]);
}

#[tokio::test]
async fn how_sure_the_engine_was_is_summed_up_over_every_word_it_read() {
    let out = extracted(
        scanned(vec![scan(1)]),
        &[(1, sure(&[30.0, 59.0, 60.0, 95.0]))],
    )
    .await;
    // Two words are under 60, and one at 60 is not.
    assert_eq!(
        out.ocr_confidence,
        Some(OcrConfidence {
            mean: 61.0,
            low_confidence_words: 2,
            total_words: 4
        })
    );
}

#[tokio::test]
async fn the_mean_is_stated_to_a_tenth_and_a_half_of_a_tenth_goes_up() {
    let out = extracted(
        scanned(vec![scan(1)]),
        &[(1, sure(&[90.0, 90.0, 90.0, 91.0]))],
    )
    .await;
    // 90.25, which rounding to the nearest even tenth would make 90.2.
    assert_eq!(out.ocr_confidence.map(|summed| summed.mean), Some(90.3));
}

#[tokio::test]
async fn the_confidences_are_summed_as_pythons_sum_sums_them_losing_nothing_a_plain_sum_loses() {
    // Each 2^-47 is half of the least step at 64, so a plain sum rounds both away and comes to
    // 65 - 2^-46: a mean of 16.2499..., stated 16.2. Summed with what each addition lost, as
    // Python's `sum` does from 3.12, the four come to 65: a mean of 16.25, stated 16.3.
    let tiny = 2f64.powi(-47);
    let out = extracted(
        scanned(vec![scan(1)]),
        &[(1, sure(&[64.0, tiny, tiny, 1.0 - 2.0 * tiny]))],
    )
    .await;
    assert_eq!(
        out.ocr_confidence,
        Some(OcrConfidence {
            mean: 16.3,
            low_confidence_words: 3,
            total_words: 4
        })
    );
}

// ── The pixel budget ───────────────────────────────────────────────────

#[tokio::test]
async fn an_image_of_48_million_pixels_is_decoded_and_read() {
    let derived = derive(
        Ok(scanned(vec![stating(8000, 6000)])),
        &[(1, read_of(&["READ"]))],
    )
    .await;
    assert_eq!(derived.decoded(), [(1, 0)]);
    assert!(matches!(
        derived.outcome,
        ExtractionOutcome::ExtractedText(_)
    ));
}

#[tokio::test]
async fn an_image_of_one_row_more_is_never_decoded_and_nothing_is_read_from_its_page() {
    let derived = derive(
        Ok(scanned(vec![stating(8000, 6001)])),
        &[(1, read_of(&["NEVER READ"]))],
    )
    .await;
    assert!(derived.decoded().is_empty());
    assert!(derived.asked().is_empty());
    assert_eq!(derived.outcome, no_text_layer());
}

#[tokio::test]
async fn an_image_stated_with_no_width_or_no_height_is_never_decoded() {
    for (width, height) in [(0, 100), (100, 0)] {
        let derived = derive(
            Ok(scanned(vec![stating(width, height)])),
            &[(1, read_of(&["NEVER READ"]))],
        )
        .await;
        assert!(derived.decoded().is_empty(), "stated {width} by {height}");
        assert_eq!(
            derived.outcome,
            no_text_layer(),
            "stated {width} by {height}"
        );
    }
}

#[tokio::test]
async fn an_image_over_the_budget_is_passed_over_and_the_image_after_it_is_read() {
    // A page of US Letter scanned at 300 dots to the inch, after an image that states 400 million
    // pixels.
    let derived = derive(
        Ok(scanned(vec![
            stating_marked(20_000, 20_000, 2),
            stating(2550, 3300),
        ])),
        &[(1, read_of(&["READ"]))],
    )
    .await;
    assert_eq!(derived.decoded(), [(1, 1)]);
    assert_eq!(derived.asked(), [pixels(1)]);
    assert!(matches!(
        derived.outcome,
        ExtractionOutcome::ExtractedText(_)
    ));
}

#[tokio::test]
async fn an_image_its_reader_does_not_decode_is_passed_over_and_the_engine_is_not_asked() {
    let undecoded = ScriptedImage {
        width: 100,
        height: 100,
        matrix: WHOLE_PAGE,
        pixels: None,
    };
    let derived = derive(Ok(scanned(vec![undecoded])), &[]).await;
    assert_eq!(derived.decoded(), [(1, 0)]);
    assert!(derived.asked().is_empty());
    assert_eq!(derived.outcome, no_text_layer());
}

// ── Class C: some pages with text and some without ─────────────────────

fn mixed() -> ScriptedDocument {
    document(vec![
        page_of(&["native page text"]),
        painting(vec![scan(1)]),
    ])
}

#[tokio::test]
async fn a_page_nothing_was_read_from_is_named_and_the_method_stays_that_of_the_pages_with_text() {
    let derived = derive(Ok(mixed()), &[]).await;
    let ExtractionOutcome::ExtractedText(out) = &derived.outcome else {
        panic!("declined: {:?}", derived.outcome);
    };
    assert_eq!(out.text, "native page text\n\n\n");
    assert_eq!(out.pdf_class, Some(PdfClass::C));
    assert_eq!(out.method, ExtractionMethod::PdfTextLayer);
    assert_eq!(out.unread_pages, Some(vec![2]));
    assert_eq!(out.ocr_confidence, None);
    assert_eq!(quoted(out), ["native", "page", "text"]);
    assert_eq!(derived.asked(), [pixels(1)]);
}

#[tokio::test]
async fn what_the_engine_reads_of_a_page_with_no_text_follows_the_documents_own_text() {
    let out = extracted(mixed(), &[(1, read_of(&["TEXT FROM THE", "SCANNED PAGE"]))]).await;
    assert_eq!(
        out.text,
        "native page text\n\n\nTEXT FROM THE\nSCANNED PAGE\n"
    );
    assert_eq!(out.pdf_class, Some(PdfClass::C));
    assert_eq!(out.method, ExtractionMethod::Ocr);
    assert_eq!(out.unread_pages, None);
    assert_eq!(pages(&out), [1, 1, 1, 2, 2, 2, 2, 2]);
    // The words of the page with text select what they did, and the engine's are past all 19 code
    // points of that text.
    assert_eq!(
        quoted(&out),
        [
            "native", "page", "text", "TEXT", "FROM", "THE", "SCANNED", "PAGE"
        ]
    );
    assert_eq!(
        spans(&out)[3..],
        [(19, 23), (24, 28), (29, 32), (33, 40), (41, 45)]
    );
    assert_eq!(
        out.ocr_confidence,
        Some(OcrConfidence {
            mean: 90.0,
            low_confidence_words: 0,
            total_words: 5
        })
    );
}

#[tokio::test]
async fn only_the_images_of_pages_with_no_text_are_decoded() {
    let pictured = ScriptedPage {
        runs: line("a page with a picture", 72.0, 720.0),
        images: vec![scan(1)],
        unread: None,
    };
    let derived = derive(Ok(document(vec![pictured, painting(vec![scan(2)])])), &[]).await;
    assert_eq!(derived.decoded(), [(2, 0)]);
    assert_eq!(derived.asked(), [pixels(2)]);
}

#[tokio::test]
async fn of_the_pages_with_no_text_those_nothing_was_read_from_are_named() {
    let stated = document(vec![
        page_of(&["native"]),
        painting(vec![scan(1)]),
        painting(vec![scan(2)]),
        ScriptedPage::default(),
    ]);
    let out = extracted(stated, &[(1, read_of(&["READ"]))]).await;
    assert_eq!(out.text, "native\n\n\n\n\nREAD\n");
    assert_eq!(out.pdf_class, Some(PdfClass::C));
    assert_eq!(out.method, ExtractionMethod::Ocr);
    assert_eq!(out.unread_pages, Some(vec![3, 4]));
}

#[tokio::test]
async fn recovered_words_follow_the_documents_text_in_code_points_image_after_image_and_page_after_page()
 {
    let stated = document(vec![
        page_of(&["\u{1d538} native"]),
        painting(vec![scan(1), scan(2)]),
        painting(vec![scan(3)]),
    ]);
    let reads = [
        (1, read_of(&["\u{1f600} scan"])),
        (2, read_of(&["more"])),
        (3, read_of(&["\u{1d49c} last"])),
    ];
    let out = extracted(stated, &reads).await;
    assert_eq!(
        out.text,
        "\u{1d538} native\n\n\n\n\u{1f600} scan\nmore\n\n\u{1d49c} last\n"
    );
    assert_eq!(pages(&out), [1, 1, 2, 2, 2, 3, 3]);
    assert_eq!(
        spans(&out),
        [
            (0, 1),
            (2, 8),
            (12, 13),
            (14, 18),
            (19, 23),
            (25, 26),
            (27, 31)
        ]
    );
    assert_eq!(
        quoted(&out),
        [
            "\u{1d538}",
            "native",
            "\u{1f600}",
            "scan",
            "more",
            "\u{1d49c}",
            "last"
        ]
    );
}

// ── Class D: a grid ────────────────────────────────────────────────────

const OUTCOMES: [[&str; 3]; 4] = [
    ["Treatment", "Responders", "p-value"],
    ["Drug A", "12%", "0.03"],
    ["Drug B", "9%", "0.21"],
    ["Placebo", "4%", "0.88"],
];

const ROWS: &str = "| Treatment | Responders | p-value |\n| --- | --- | --- |\n| Drug A | 12% | 0.03 |\n| Drug B | 9% | 0.21 |\n| Placebo | 4% | 0.88 |\n";

fn gridded() -> ScriptedDocument {
    document(vec![drawing(grid(&OUTCOMES, &[72.0, 250.0, 420.0]))])
}

#[tokio::test]
async fn a_page_that_is_a_grid_is_written_as_rows_and_each_cell_is_an_item() {
    let out = extracted(gridded(), &[]).await;
    assert_eq!(out.text, ROWS);
    assert_eq!(out.pdf_class, Some(PdfClass::D));
    assert_eq!(out.method, ExtractionMethod::Table);
    assert_eq!(quoted(&out), OUTCOMES.concat());
}

#[tokio::test]
async fn a_cell_of_two_words_is_one_item_at_the_rectangle_around_both() {
    // "Drug" is 24 points from 72 and "A" is 6 points from 99, on the second row, 24 points under
    // the first.
    assert_eq!(
        extracted(gridded(), &[]).await.items[3],
        item(59, 65, 1, 72.0, 696.0, 33.0, 12.0)
    );
}

#[tokio::test]
async fn a_grid_between_two_pages_of_prose_is_written_as_rows_and_the_pages_around_it_as_they_are()
{
    let table = vec![
        word("Arm", 72.0, 700.0),
        last_word("Dose", 200.0, 700.0),
        word("\u{1d538}x", 72.0, 680.0),
        last_word("5mg", 200.0, 680.0),
        word("B", 72.0, 660.0),
        last_word("7mg", 200.0, 660.0),
    ];
    let stated = document(vec![
        drawing(vec![
            word("\u{1f600}", 72.0, 700.0),
            word("intro", 110.0, 700.0),
        ]),
        drawing(table),
        drawing(vec![word("after", 72.0, 700.0)]),
    ]);
    let out = extracted(stated, &[]).await;
    assert_eq!(out.pdf_class, Some(PdfClass::D));
    assert_eq!(out.method, ExtractionMethod::Table);
    assert_eq!(
        out.text,
        "\u{1f600} intro \n| Arm | Dose |\n| --- | --- |\n| \u{1d538}x | 5mg |\n| B | 7mg |\nafter \n"
    );
    assert_eq!(pages(&out), [1, 1, 2, 2, 2, 2, 2, 2, 3]);
    assert_eq!(
        spans(&out),
        [
            (0, 1),
            (2, 7),
            (11, 14),
            (17, 21),
            (40, 42),
            (45, 48),
            (53, 54),
            (57, 60),
            (63, 68)
        ]
    );
    assert_eq!(
        quoted(&out),
        [
            "\u{1f600}",
            "intro",
            "Arm",
            "Dose",
            "\u{1d538}x",
            "5mg",
            "B",
            "7mg",
            "after"
        ]
    );
}

// ── Class E: a filled form ─────────────────────────────────────────────

fn widget(name: &str, value: &str, y: f64, width: f64) -> FormField {
    FormField {
        name: name.to_owned(),
        value: value.to_owned(),
        page: 1,
        x: 72.0,
        y,
        width,
        height: 20.0,
    }
}

fn form() -> ScriptedDocument {
    ScriptedDocument {
        pages: vec![drawing(line_sized("Policy Application", 72.0, 740.0, 14.0))],
        fields: vec![
            widget("policy.holderName", "Ada Lovelace", 700.0, 200.0),
            widget("policy.coverageAmount", "$250,000", 660.0, 200.0),
            widget("policy.state", "NY", 620.0, 100.0),
            widget("policy.notes", "", 580.0, 200.0),
        ],
    }
}

/// A document of one page that draws "Form", and these widgets.
fn form_with(fields: Vec<FormField>) -> ScriptedDocument {
    ScriptedDocument {
        pages: vec![page_of(&["Form"])],
        fields,
    }
}

#[tokio::test]
async fn a_filled_forms_values_are_lines_of_the_text_after_the_words_drawn_on_its_pages() {
    let out = extracted(form(), &[]).await;
    assert_eq!(
        out.text,
        "Policy Application\n\npolicy.holderName: Ada Lovelace\npolicy.coverageAmount: $250,000\npolicy.state: NY\n"
    );
    assert_eq!(out.pdf_class, Some(PdfClass::E));
    assert_eq!(out.method, ExtractionMethod::Form);
    assert_eq!(
        quoted(&out),
        ["Policy", "Application", "Ada Lovelace", "$250,000", "NY"]
    );
}

#[tokio::test]
async fn a_field_with_no_value_adds_nothing_and_its_name_is_not_in_the_text() {
    assert!(!extracted(form(), &[]).await.text.contains("policy.notes"));
}

#[tokio::test]
async fn a_value_is_one_item_at_its_fields_widget() {
    assert_eq!(
        extracted(form(), &[]).await.items[2],
        item(39, 51, 1, 72.0, 700.0, 200.0, 20.0)
    );
}

#[tokio::test]
async fn a_value_is_written_without_the_white_space_at_its_ends_and_one_of_white_space_alone_does_not_count()
 {
    let out = extracted(
        form_with(vec![field("city", "  Paris \n"), field("blank", " \t ")]),
        &[],
    )
    .await;
    assert_eq!(out.text, "Form\n\ncity: Paris\n");
    assert_eq!(quoted(&out), ["Form", "Paris"]);
}

#[tokio::test]
async fn white_space_is_unicodes_property_which_takes_no_information_separator_from_a_value() {
    // A no-break space is taken from a value's end; U+001C to U+001F, which Python's `strip` takes
    // too, are kept, and a value of one alone counts.
    let out = extracted(
        form_with(vec![
            field("city", "\u{1c}Paris\u{a0}"),
            field("mark", "\u{1f}"),
        ]),
        &[],
    )
    .await;
    assert_eq!(out.text, "Form\n\ncity: \u{1c}Paris\nmark: \u{1f}\n");
    assert_eq!(quoted(&out), ["Form", "\u{1c}Paris", "\u{1f}"]);
}

#[tokio::test]
async fn of_the_widgets_of_one_name_the_first_that_has_a_value_is_the_field() {
    let widgets = vec![
        field_at("choice", "", 640.0),
        field_at("choice", "yes", 600.0),
        field_at("choice", "no", 560.0),
    ];
    let out = extracted(form_with(widgets), &[]).await;
    assert_eq!(out.text, "Form\n\nchoice: yes\n");
    assert_eq!(
        out.items.last(),
        Some(&item(14, 17, 1, 100.0, 600.0, 80.0, 14.0))
    );
}

#[tokio::test]
async fn a_forms_values_are_anchored_in_code_points() {
    let drawn = drawing(vec![
        word("\u{1f600}", 72.0, 700.0),
        word("Form", 110.0, 700.0),
    ]);
    let stated = ScriptedDocument {
        pages: vec![drawn],
        fields: vec![
            field("n\u{1d538}me", "\u{1d49c}da"),
            field_at("city", "Paris", 580.0),
        ],
    };
    let out = extracted(stated, &[]).await;
    assert_eq!(
        out.text,
        "\u{1f600} Form \nn\u{1d538}me: \u{1d49c}da\ncity: Paris\n"
    );
    assert_eq!(spans(&out), [(0, 1), (2, 6), (14, 17), (24, 29)]);
    assert_eq!(quoted(&out), ["\u{1f600}", "Form", "\u{1d49c}da", "Paris"]);
}

#[tokio::test]
async fn a_filled_form_with_a_grid_on_its_page_is_a_form() {
    let stated = ScriptedDocument {
        pages: gridded().pages,
        fields: vec![field("city", "Paris")],
    };
    let out = extracted(stated, &[]).await;
    assert_eq!(out.pdf_class, Some(PdfClass::E));
    assert_eq!(out.method, ExtractionMethod::Form);
    assert!(!out.text.contains('|'));
}

#[tokio::test]
async fn a_form_with_a_page_nothing_was_read_from_stays_a_form_and_names_the_page() {
    let stated = ScriptedDocument {
        pages: vec![page_of(&["Form"]), ScriptedPage::default()],
        fields: vec![field("city", "Paris")],
    };
    let out = extracted(stated, &[]).await;
    assert_eq!(out.text, "Form\n\n\ncity: Paris\n");
    assert_eq!(out.pdf_class, Some(PdfClass::E));
    assert_eq!(out.method, ExtractionMethod::Form);
    assert_eq!(out.unread_pages, Some(vec![2]));
}

#[tokio::test]
async fn a_form_whose_pages_draw_no_text_is_a_scan_and_its_values_are_no_text_of_its_own() {
    let stated = ScriptedDocument {
        pages: vec![ScriptedPage::default()],
        fields: vec![field("city", "Paris")],
    };
    assert_eq!(derive(Ok(stated), &[]).await.outcome, no_text_layer());
}

// ── Declined before anything is read ──────────────────────────────────

/// A reader that opens nothing, and keeps how long each document it was
/// handed is. It reads no byte of one.
#[derive(Default)]
struct Unopening {
    lengths: Mutex<Vec<usize>>,
}

impl Unopening {
    fn lengths(&self) -> Vec<usize> {
        self.lengths
            .lock()
            .expect("no test panicked while it held the lengths")
            .clone()
    }
}

impl PdfReader for Unopening {
    type Document = ScriptedOpened;

    fn name(&self) -> &'static str {
        "unopening"
    }

    async fn installed(&self) -> Result<Installed, ProgramFailed> {
        Ok(installed(self.name()))
    }

    fn longest_run(&self) -> Duration {
        LONGEST_RUN
    }

    async fn open(
        &self,
        content: &PdfFile,
        _: Arc<DocumentTime>,
    ) -> Result<ScriptedOpened, Unopened> {
        self.lengths
            .lock()
            .expect("no test panicked while it held the lengths")
            .push(content.length());
        Err(Unopened::Unreadable(PdfUnreadable(
            "this reader opens nothing".to_owned(),
        )))
    }
}

#[tokio::test]
async fn a_document_at_the_bound_is_handed_to_the_reader_and_one_a_byte_over_is_declined_before_it_is()
 {
    // Neither document's bytes are read: the reader here takes a document's length and nothing
    // else.
    let extractor = PdfExtractor::new(Unopening::default(), engine_reading(&[]));
    let of = async |length| {
        let content = pdf_of(length).expect("a file is made");
        extractor.extract(content, None, &Waiter::default()).await
    };
    let read = |reason, read_with| {
        Ok(Extraction::Read {
            outcome: declined(reason),
            read_with,
        })
    };
    assert_eq!(
        of(LARGEST_PDF_BYTES).await,
        read(
            ExtractionDeclinedReason::Corrupt,
            vec![installed("unopening")]
        )
    );
    assert_eq!(extractor.reader().lengths(), [LARGEST_PDF_BYTES]);
    assert_eq!(
        of(LARGEST_PDF_BYTES + 1).await,
        read(ExtractionDeclinedReason::TooLarge, Vec::new())
    );
    assert_eq!(extractor.reader().lengths(), [LARGEST_PDF_BYTES]);
}

#[test]
fn the_largest_pdf_that_is_opened_and_the_longest_text_are_the_tables() {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
    let table =
        worker_extraction_cases(&protocol).expect("the extraction table is read as its type");
    assert_eq!(
        usize::try_from(table.largest_pdf_bytes).ok(),
        Some(LARGEST_PDF_BYTES)
    );
    assert_eq!(
        usize::try_from(table.largest_text_words).ok(),
        Some(LARGEST_TEXT_WORDS)
    );
    assert_eq!(
        usize::try_from(table.largest_text_characters).ok(),
        Some(LARGEST_TEXT_CHARACTERS)
    );
}

#[tokio::test]
async fn a_document_that_asks_for_a_password_is_declined_as_encrypted() {
    let derived = derive(
        Err(Unopened::Encrypted(PdfEncrypted(
            "the document asks for a password".to_owned(),
        ))),
        &[],
    )
    .await;
    assert_eq!(
        derived.outcome,
        declined(ExtractionDeclinedReason::Encrypted)
    );
    assert_eq!(derived.opened(), [CONTENT]);
    assert!(derived.closed().is_empty());
}

#[tokio::test]
async fn bytes_that_do_not_open_are_declined_as_corrupt() {
    let derived = derive(
        Err(Unopened::Unreadable(PdfUnreadable(
            "the bytes are no PDF".to_owned(),
        ))),
        &[],
    )
    .await;
    assert_eq!(derived.outcome, declined(ExtractionDeclinedReason::Corrupt));
    assert!(derived.closed().is_empty());
}

#[tokio::test]
async fn a_document_that_opens_and_has_a_page_its_reader_cannot_read_is_declined_as_corrupt_and_let_go_of()
 {
    for broken in [
        document(vec![page_of(&["a line of text"]), unreadable()]),
        document(vec![unreadable()]),
    ] {
        let derived = derive(Ok(broken.clone()), &[]).await;
        assert_eq!(derived.outcome, declined(ExtractionDeclinedReason::Corrupt));
        assert_eq!(derived.closed(), [broken]);
    }
}

// ── The language an image is read in ─────────────────────────────

/// What a document of a resource that states `tag` comes to, what it was read
/// with, and what read it: an engine with data for English, German and Chinese
/// in traditional characters, which reads one word of the image marked 1.
async fn derived_in(tag: Option<&str>, stated: ScriptedDocument) -> (Derived, Vec<Installed>) {
    let engine = engine_reading(&[(1, read_of(&["word"]))])
        .knowing("de")
        .knowing("zh-Hant");
    let extractor = PdfExtractor::new(reader_of(Ok(stated)), engine);
    let waiter = Waiter::default();
    let read = extractor.extract(content().await, tag, &waiter).await;
    let Ok(Extraction::Read { outcome, read_with }) = read else {
        panic!("the document is read: {read:?}");
    };
    (Derived { outcome, extractor }, read_with)
}

#[tokio::test]
async fn a_scan_is_read_in_the_language_its_resource_states_and_in_english_where_it_states_none() {
    for (tag, named) in [
        (None, "en"),
        (Some(""), "en"),
        (Some("en-US"), "en"),
        (Some("de"), "de"),
        (Some("DE-ch"), "de"),
        (Some("zh-TW"), "zh-Hant"),
    ] {
        let (derived, read_with) = derived_in(tag, scanned(vec![scan(1)])).await;
        let language = Language::named(named).expect("a language");
        assert!(
            matches!(&derived.outcome, ExtractionOutcome::ExtractedText(out) if out.text == "word"),
            "{tag:?}: {:?}",
            derived.outcome
        );
        assert_eq!(derived.extractor.engine().asked_in(), [language], "{tag:?}");
        // Which data it was read with is said, and not the engine alone.
        assert_eq!(read_with, [installed(READER), installed_with(language)]);
    }
}

/// Tags of languages that engine has no data for: one Xynolog supports, other
/// Chinese than the one it has data for, and two that name none Xynolog does.
const NOT_TAKEN: [&str; 4] = ["fr", "zh-CN", "qaa", "en_US"];

#[tokio::test]
async fn a_scan_in_a_language_the_engine_has_no_data_for_is_declined_and_no_image_is_decoded() {
    for tag in NOT_TAKEN {
        let stated = document(vec![painting(vec![scan(1)]), painting(vec![])]);
        let (derived, read_with) = derived_in(Some(tag), stated).await;
        assert_eq!(
            derived.outcome,
            declined(ExtractionDeclinedReason::LanguageNotTaken),
            "{tag}"
        );
        assert!(derived.decoded().is_empty(), "{tag}");
        assert!(derived.asked().is_empty(), "{tag}");
        assert_eq!(read_with, [installed(READER)], "{tag}");
    }
}

#[tokio::test]
async fn a_document_no_image_of_which_would_be_read_is_declined_for_that_whatever_its_language() {
    for images in [vec![], vec![stating(8000, 6001)]] {
        let (derived, _) = derived_in(Some("fr"), scanned(images)).await;
        assert_eq!(derived.outcome, no_text_layer());
    }
}

#[tokio::test]
async fn pages_with_text_are_read_whatever_the_language_and_the_scans_beside_them_are_named_unread()
{
    for tag in NOT_TAKEN {
        let (derived, read_with) = derived_in(Some(tag), mixed()).await;
        let ExtractionOutcome::ExtractedText(out) = &derived.outcome else {
            panic!("{tag} declined: {:?}", derived.outcome);
        };
        assert_eq!(out.text, "native page text\n\n\n", "{tag}");
        assert_eq!(out.pdf_class, Some(PdfClass::C), "{tag}");
        assert_eq!(out.method, ExtractionMethod::PdfTextLayer, "{tag}");
        assert_eq!(out.unread_pages, Some(vec![2]), "{tag}");
        assert!(derived.decoded().is_empty(), "{tag}");
        assert_eq!(read_with, [installed(READER)], "{tag}");

        let (derived, _) = derived_in(Some(tag), document(vec![page_of(&["text"])])).await;
        assert!(
            matches!(&derived.outcome, ExtractionOutcome::ExtractedText(out)
                if out.pdf_class == Some(PdfClass::A) && out.unread_pages.is_none()),
            "{tag}: {:?}",
            derived.outcome
        );
    }
}

// ── Letting go of a document ───────────────────────────────────────────

/// An engine that never answers.
struct Unanswering;

impl OcrEngine for Unanswering {
    type Data = ();

    fn name(&self) -> &'static str {
        "unanswering"
    }

    async fn installed(&self) -> Result<Installed, ProgramFailed> {
        Ok(installed(self.name()))
    }

    fn data_for(&self, _: Language) -> Option<&()> {
        Some(&())
    }

    async fn installed_with(&self, _: &()) -> Result<Installed, ProgramFailed> {
        self.installed().await
    }

    fn longest_run(&self) -> Duration {
        LONGEST_RUN
    }

    async fn read(&self, _: Pixels, _: &(), _: &DocumentTime) -> Result<OcrRead, ProgramFailed> {
        std::future::pending().await
    }
}

#[tokio::test]
async fn a_document_is_let_go_of_once_it_is_read_and_once_it_is_declined() {
    assert_eq!(derive(Ok(mixed()), &[]).await.closed(), [mixed()]);
    assert_eq!(
        derive(Ok(scanned(vec![])), &[]).await.closed(),
        [scanned(vec![])]
    );
}

#[tokio::test]
async fn a_derivation_given_up_while_the_engine_reads_lets_the_document_go() {
    let extractor = PdfExtractor::new(reader_of(Ok(scanned(vec![scan(1)]))), Unanswering);
    let waiter = Waiter::default();
    let mut derivation = Box::pin(extractor.extract(content().await, None, &waiter));
    let mut context = Context::from_waker(Waker::noop());
    assert!(derivation.as_mut().poll(&mut context).is_pending());
    assert!(extractor.reader().closed().is_empty());
    drop(derivation);
    assert_eq!(extractor.reader().closed(), [scanned(vec![scan(1)])]);
}

// ── A program that fails ───────────────────────────────────────────────

fn ended() -> ProgramFailed {
    ProgramFailed::Ended("ended by signal 9".to_owned())
}

fn unstarted() -> ProgramFailed {
    ProgramFailed::Unstarted("no such file".to_owned())
}

fn early(program: &str) -> (String, String) {
    (program.to_owned(), "ended by signal 9".to_owned())
}

fn ended_again(program: &'static str) -> ExtractionFailed {
    ExtractionFailed::EndedAgain {
        program,
        why: "ended by signal 9".to_owned(),
    }
}

/// A page with text, a scan, and a form.
fn of_each() -> ScriptedDocument {
    ScriptedDocument {
        pages: vec![page_of(&["a line of text"]), painting(vec![scan(1)])],
        fields: vec![field("city", "Paris")],
    }
}

#[tokio::test]
async fn a_reader_that_ends_early_is_asked_the_same_once_more_whatever_it_was_asked() {
    let reads = [(1, read_of(&["read"]))];
    let whole = derive(Ok(of_each()), &reads).await.outcome;
    // It is asked for the document, two pages' words, the form, a page's images and an image. Each
    // is what it ends at first, in turn.
    for answered in 0..6 {
        let extractor = PdfExtractor::new(reader_of(Ok(of_each())), engine_reading(&reads));
        extractor.reader().fails_after(answered, ended());
        let waiter = Waiter::default();
        assert_eq!(
            read_for(&extractor, &waiter).await.as_ref(),
            Ok(&whole),
            "after {answered} answers"
        );
        assert_eq!(
            waiter.ended_early(),
            [early(READER)],
            "after {answered} answers"
        );
    }
}

#[tokio::test]
async fn a_reader_that_ends_early_twice_at_one_thing_leaves_the_document_without_an_outcome() {
    let reads = [(1, read_of(&["read"]))];
    for answered in 0..6 {
        let extractor = PdfExtractor::new(reader_of(Ok(of_each())), engine_reading(&reads));
        extractor.reader().fails_after(answered, ended());
        extractor.reader().fails_after(0, ended());
        let waiter = Waiter::default();
        assert_eq!(
            read_for(&extractor, &waiter).await,
            Err(ended_again(READER)),
            "after {answered} answers"
        );
        assert_eq!(
            waiter.ended_early(),
            [early(READER)],
            "after {answered} answers"
        );
        assert_eq!(extractor.reader().closed().len(), usize::from(answered > 0));
    }
}

#[tokio::test]
async fn a_program_that_cannot_be_started_is_not_asked_again() {
    let failed = |program| {
        Err(ExtractionFailed::Unstarted {
            program,
            why: "no such file".to_owned(),
        })
    };
    let extractor = PdfExtractor::new(reader_of(Ok(of_each())), engine_reading(&[]));
    extractor.reader().fails_after(0, unstarted());
    let waiter = Waiter::default();
    assert_eq!(read_for(&extractor, &waiter).await, failed(READER));
    assert_eq!(extractor.reader().opened().len(), 1);

    let extractor = PdfExtractor::new(reader_of(Ok(of_each())), engine_reading(&[]));
    extractor.engine().fails(unstarted());
    assert_eq!(read_for(&extractor, &waiter).await, failed(ENGINE));
    assert_eq!(extractor.engine().asked().len(), 1);
    assert!(waiter.ended_early().is_empty());
}

#[tokio::test]
async fn an_engine_that_ends_early_is_handed_the_image_once_more() {
    let extractor = PdfExtractor::new(
        reader_of(Ok(scanned(vec![scan(1), scan(2)]))),
        engine_reading(&[(1, read_of(&["one"])), (2, read_of(&["two"]))]),
    );
    extractor.engine().fails(ended());
    let waiter = Waiter::default();
    let Ok(ExtractionOutcome::ExtractedText(out)) = read_for(&extractor, &waiter).await else {
        panic!("the scan is read");
    };
    assert_eq!(out.text, "one\ntwo");
    assert_eq!(waiter.ended_early(), [early(ENGINE)]);
    assert_eq!(
        extractor.engine().asked(),
        [pixels(1), pixels(1), pixels(2)]
    );
}

#[tokio::test]
async fn an_image_the_engine_ends_early_on_twice_is_one_nothing_was_read_from() {
    let extractor = PdfExtractor::new(
        reader_of(Ok(document(vec![
            painting(vec![scan(1)]),
            painting(vec![scan(2)]),
        ]))),
        engine_reading(&[(1, read_of(&["one"])), (2, read_of(&["two"]))]),
    );
    extractor.engine().fails(ended());
    extractor.engine().fails(ended());
    let waiter = Waiter::default();
    let Ok(ExtractionOutcome::ExtractedText(out)) = read_for(&extractor, &waiter).await else {
        panic!("the rest of the scan is read");
    };
    assert_eq!(out.text, "two");
    assert_eq!(waiter.ended_early(), [early(ENGINE)]);
    assert_eq!(waiter.pages_read(), [(1, 2), (2, 2)]);
}

#[tokio::test]
async fn a_page_the_engine_ends_early_on_twice_is_named_unread_beside_the_documents_own_text() {
    let extractor = PdfExtractor::new(
        reader_of(Ok(document(vec![
            page_of(&["a line of text"]),
            painting(vec![scan(1)]),
        ]))),
        engine_reading(&[(1, read_of(&["one"]))]),
    );
    extractor.engine().fails(ended());
    extractor.engine().fails(ended());
    let Ok(ExtractionOutcome::ExtractedText(out)) = read(&extractor).await else {
        panic!("the document has text of its own");
    };
    assert_eq!(out.unread_pages, Some(vec![2]));
}

#[tokio::test]
async fn a_scan_nothing_is_read_from_for_an_engine_that_ended_early_is_not_declined() {
    let extractor = PdfExtractor::new(
        reader_of(Ok(scanned(vec![scan(1), scan(2)]))),
        engine_reading(&[(1, read_of(&["one"]))]),
    );
    extractor.engine().fails(ended());
    extractor.engine().fails(ended());
    assert_eq!(read(&extractor).await, Err(ended_again(ENGINE)));
}

// ── Whom a document is read for ────────────────────────────────────────

#[tokio::test]
async fn each_page_is_told_of_once_it_is_read_one_with_text_before_those_an_engine_reads() {
    let extractor = PdfExtractor::new(
        reader_of(Ok(document(vec![
            painting(vec![scan(1)]),
            page_of(&["a line of text"]),
            ScriptedPage::default(),
        ]))),
        engine_reading(&[]),
    );
    let waiter = Waiter::default();
    read_for(&extractor, &waiter)
        .await
        .expect("the document is read");
    assert_eq!(waiter.pages_read(), [(1, 3), (2, 3), (3, 3)]);
}

#[tokio::test]
async fn a_document_nobody_waits_for_any_longer_is_left_off_at_the_next_page() {
    let stated = document(vec![
        page_of(&["the first page"]),
        painting(vec![scan(1)]),
        painting(vec![scan(2)]),
    ]);
    // The pages with text are read first, then the images of those without.
    for (until, asked) in [(0, vec![]), (1, vec![]), (2, vec![pixels(1)])] {
        let extractor = PdfExtractor::new(reader_of(Ok(stated.clone())), engine_reading(&[]));
        let waiter = Waiter::until(until);
        assert_eq!(
            extractor.extract(content().await, None, &waiter).await,
            Ok(Extraction::LeftOff),
            "after {until} pages"
        );
        assert_eq!(extractor.engine().asked(), asked, "after {until} pages");
        assert_eq!(extractor.reader().opened().len(), usize::from(until > 0));
    }
}

#[tokio::test]
async fn the_programs_a_document_was_read_with_are_said_beside_the_outcome() {
    // The engine is one of them where it read an image, whatever it read of it.
    for (stated, expected) in [
        (
            document(vec![page_of(&["a line of text"])]),
            vec![installed(READER)],
        ),
        (
            scanned(vec![scan(1)]),
            vec![installed(READER), installed_with(Language::english())],
        ),
    ] {
        let extractor = PdfExtractor::new(reader_of(Ok(stated)), engine_reading(&[]));
        let read = extractor
            .extract(content().await, None, &Waiter::default())
            .await;
        let Ok(Extraction::Read { read_with, .. }) = read else {
            panic!("the document is read: {read:?}");
        };
        assert_eq!(read_with, expected);
    }
}

/// A reader that opens nothing, and is asked what it is.
#[derive(Default)]
struct Asked(Mutex<VecDeque<ProgramFailed>>);

impl PdfReader for Asked {
    type Document = ScriptedOpened;

    fn name(&self) -> &'static str {
        "asked"
    }

    async fn installed(&self) -> Result<Installed, ProgramFailed> {
        let failed = self.0.lock().expect("no test panicked").pop_front();
        failed.map_or_else(|| Ok(installed(self.name())), Err)
    }

    fn longest_run(&self) -> Duration {
        LONGEST_RUN
    }

    async fn open(&self, _: &PdfFile, _: Arc<DocumentTime>) -> Result<ScriptedOpened, Unopened> {
        Err(Unopened::Encrypted(PdfEncrypted("no password".to_owned())))
    }
}

#[tokio::test]
async fn a_program_that_ends_before_it_says_what_it_is_is_asked_once_more() {
    let ended = |why: &str| ProgramFailed::Ended(why.to_owned());
    let unstarted = ProgramFailed::Unstarted("no such file".to_owned());
    let program = "asked";
    for (failing, expected, ended_early) in [
        (
            vec![ended("once")],
            Ok(Extraction::Read {
                outcome: declined(ExtractionDeclinedReason::Encrypted),
                read_with: vec![installed(program)],
            }),
            1,
        ),
        (
            vec![ended("once"), ended("twice")],
            Err(ExtractionFailed::EndedAgain {
                program,
                why: "twice".to_owned(),
            }),
            1,
        ),
        (
            vec![unstarted.clone()],
            Err(ExtractionFailed::Unstarted {
                program,
                why: "no such file".to_owned(),
            }),
            0,
        ),
    ] {
        let reader = Asked(Mutex::new(failing.into()));
        let extractor = PdfExtractor::new(reader, engine_reading(&[]));
        let waiter = Waiter::default();
        let read = extractor.extract(content().await, None, &waiter);
        assert_eq!(read.await, expected);
        assert_eq!(waiter.ended_early().len(), ended_early);
    }
    // Whoever asks for the programs alone asks each once.
    let reader = Asked(Mutex::new([ended("once")].into()));
    let extractor = PdfExtractor::new(reader, engine_reading(&[]));
    let why = ended("once");
    assert_eq!(extractor.programs().await, Err(Unready { program, why }));
    let both = vec![installed(program), installed(ENGINE)];
    assert_eq!(extractor.programs().await, Ok(both));
}

// ── How much is held, how much is read, and for how long ───────────────

#[tokio::test(start_paused = true)]
async fn one_image_is_held_at_a_time_whichever_document_it_is_of() {
    // W7. The second is not so much as decoded until the first has been read.
    let page = painting(vec![scan(1)]);
    let engine = engine_reading(&[(1, read_of(&["one"]))]).taking(Duration::from_secs(10));
    let extractor = PdfExtractor::new(reader_of(Ok(document(vec![page]))), engine);
    let reads = async { tokio::join!(read(&extractor), read(&extractor)) };
    tokio::pin!(reads);
    for (images, later) in [(1, 5), (2, 10)] {
        tokio::select! {
            _ = &mut reads => panic!("both documents were read at once"),
            () = tokio::time::sleep(Duration::from_secs(later)) => {}
        }
        assert_eq!(extractor.reader().decoded().len(), images);
        assert_eq!(extractor.engine().asked().len(), images);
    }
    let (first, second) = reads.await;
    assert!(first.is_ok() && second.is_ok());
}

/// A page of `words` words.
fn of_words(words: usize) -> ScriptedPage {
    drawing((0..words).map(|_| last_word("a", 72.0, 700.0)).collect())
}

#[tokio::test]
async fn a_text_of_more_words_than_one_may_have_is_declined() {
    let whole = vec![of_words(LARGEST_TEXT_WORDS)];
    let outcome = derive(Ok(document(whole.clone())), &[]).await.outcome;
    assert!(matches!(outcome, ExtractionOutcome::ExtractedText(_)));

    let too_large = declined(ExtractionDeclinedReason::TooLarge);
    let mut over = whole.clone();
    over.push(of_words(1));
    assert_eq!(derive(Ok(document(over)), &[]).await.outcome, too_large);

    // A word an engine reads counts as one that is drawn does.
    let mut over = whole;
    over.push(painting(vec![scan(1)]));
    let derived = derive(Ok(document(over)), &[(1, read_of(&["one"]))]).await;
    assert_eq!(derived.outcome, too_large);
}

#[tokio::test]
async fn a_text_of_more_characters_than_one_may_have_is_declined_however_few_its_words() {
    // A character is a code point, and this one is three bytes.
    let of = |characters| drawing(vec![last_word(&"字".repeat(characters), 72.0, 700.0)]);
    // A line feed ends each line, and one more each page.
    let first = LARGEST_TEXT_CHARACTERS - 1_000_000;
    let whole = vec![of(first), of(1_000_000 - 4)];
    let outcome = derive(Ok(document(whole)), &[]).await.outcome;
    let ExtractionOutcome::ExtractedText(read) = outcome else {
        panic!("a text of the most characters was declined");
    };
    assert_eq!(read.text.chars().count(), LARGEST_TEXT_CHARACTERS);
    assert_eq!(read.items.len(), 2);

    let too_large = declined(ExtractionDeclinedReason::TooLarge);
    let over = vec![of(first), of(1_000_000 - 3)];
    assert_eq!(derive(Ok(document(over)), &[]).await.outcome, too_large);

    // A character an engine reads counts as one that is drawn does, and so do the line feeds around it: the one that ends the
    // line, the two that end the pages, and the one that ends what was read.
    for (drawn, fits) in [
        (LARGEST_TEXT_CHARACTERS - 7, true),
        (LARGEST_TEXT_CHARACTERS - 6, false),
    ] {
        let pages = vec![of(drawn), painting(vec![scan(1)])];
        let derived = derive(Ok(document(pages)), &[(1, read_of(&["one"]))]).await;
        match derived.outcome {
            ExtractionOutcome::ExtractedText(read) => {
                assert_eq!(read.text.chars().count(), LARGEST_TEXT_CHARACTERS);
                assert!(fits, "a text a character too long was read");
            }
            outcome => assert!(!fits && outcome == too_large, "{drawn}: {outcome:?}"),
        }
    }
}

/// What comes of `pages` pages, each a scan of `megapixels` million pixels
/// that the engine takes `takes` over.
async fn read_taking(
    pages: u64,
    megapixels: u32,
    takes: Duration,
) -> Result<ExtractionOutcome, ExtractionFailed> {
    let page = painting(vec![stating(1000, megapixels * 1000)]);
    let stated = document((0..pages).map(|_| page.clone()).collect());
    let engine = engine_reading(&[(1, read_of(&["one"]))]).taking(takes);
    read(&PdfExtractor::new(reader_of(Ok(stated)), engine)).await
}

#[tokio::test(start_paused = true)]
async fn a_document_has_two_runs_time_and_more_for_each_page_and_each_million_pixels() {
    let of = |pages: u32, megapixels: u32| {
        LONGEST_RUN * 2 + Duration::from_secs(10) * pages + Duration::from_secs(3) * megapixels
    };
    for (pages, megapixels) in [(1, 1), (1, 40), (30, 8)] {
        let time = of(pages, megapixels * pages);
        // The engine takes the same over each page, and the last page ends as the time does.
        let each = time / pages;
        let within = read_taking(
            u64::from(pages),
            megapixels,
            each - Duration::from_millis(1),
        );
        assert!(within.await.is_ok(), "{pages} pages of {megapixels}");
        let began = Instant::now();
        assert_eq!(
            read_taking(u64::from(pages), megapixels, each + Duration::from_secs(1)).await,
            Err(ExtractionFailed::Overdue {
                pages: u64::from(pages)
            }),
            "{pages} pages of {megapixels}"
        );
        // A run is ended when the document's time is over, and not when the run is done.
        assert!(began.elapsed() <= time + Duration::from_millis(50));
    }
}

#[tokio::test(start_paused = true)]
async fn a_documents_time_stands_still_while_nothing_is_run_for_it() {
    let time = DocumentTime::of(Duration::from_secs(10));
    let spend = |seconds| time.spent_on(tokio::time::sleep(Duration::from_secs(seconds)));
    assert_eq!(spend(6).await, Ok(()));
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(spend(3).await, Ok(()));
    assert_eq!(spend(2).await, Err(ProgramFailed::Overdue));
}
