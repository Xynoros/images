//! What deriving a PDF's text comes to, held to Protocol's extraction table
//! (`specs/src/worker/extraction-cases.json`) with the reader and the engine
//! the Worker runs: PDFium, and the `tesseract` program.
//!
//! The table is the one every Worker runs: a document is sorted into the same
//! class, read the same way and declined by the same name, whoever reads it.
//! Nothing is stood in for here, since a table run against a stand-in holds
//! nothing. The documents are the files in the directory the table's
//! `fixtures` names.
//!
//! The table's `heldBeside` names three documents it has no case of: one that
//! asks for a password, and two scans whose pixels have words in them, one in
//! English and one in German. Each has a test here of its own.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;
use xynolog::text_offsets::Offsets;
use xynolog::types::{
    ExtractedText, ExtractionDeclinedReason, ExtractionMethod, ExtractionOutcome, PdfClass,
};
use xynolog_pdf_text::extraction::{Extraction, PdfExtractor, ReadsPdfs};
use xynolog_pdf_text::pdf_file::PdfFile;
use xynolog_pdf_text::scripted::Waiter;
use xynolog_pdfium_reader::PdfiumReader;
use xynolog_protocol_data::{
    WorkerExtractionCases, WorkerExtractionCasesBytes, WorkerExtractionCasesCasesItem,
    WorkerExtractionCasesRead, worker_extraction_cases,
};
use xynolog_tesseract::TesseractEngine;

/// How long deriving one document may take: long enough for the engine to
/// start and to read a page's images.
const WITHIN: Duration = Duration::from_secs(60);

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol")
}

fn table() -> WorkerExtractionCases {
    worker_extraction_cases(&protocol()).expect("the extraction table is read as its type")
}

fn fixtures(table: &WorkerExtractionCases) -> PathBuf {
    protocol().join(&table.fixtures)
}

fn committed(table: &WorkerExtractionCases, name: &str) -> Vec<u8> {
    let path = fixtures(table).join(name);
    std::fs::read(&path).unwrap_or_else(|error| panic!("{} reads: {error}", path.display()))
}

/// A count the table states, as the count it is.
fn count(stated: i64) -> u64 {
    u64::try_from(stated).unwrap_or_else(|_| panic!("{stated} is no count"))
}

/// What the Worker's own reader and engine derive of a document whose resource
/// states the language `tag`, if any.
async fn derived(document: Vec<u8>, tag: Option<&str>) -> ExtractionOutcome {
    let reader = PdfiumReader::running(
        PathBuf::from(env!("CARGO_BIN_EXE_xynolog-pdfium")),
        Arc::new(Semaphore::new(1)),
    );
    let engine = TesseractEngine::running(
        PathBuf::from("/usr/bin/tesseract"),
        Arc::new(Semaphore::new(1)),
    );
    let extractor = PdfExtractor::new(reader, engine);
    let waiter = Waiter::default();
    let pdf = PdfFile::of(&document)
        .await
        .expect("the document is written");
    let read = tokio::time::timeout(WITHIN, extractor.extract(pdf, tag, &waiter))
        .await
        .unwrap_or_else(|_| panic!("the document was not derived within {WITHIN:?}"))
        .expect("neither the reader nor the engine fails");
    assert_eq!(waiter.ended_early(), []);
    match read {
        Extraction::Read { outcome, .. } => outcome,
        Extraction::LeftOff => panic!("the document was waited for"),
    }
}

/// How many items on a page select a stretch of the text that has a word in it.
fn items_having(outcome: &ExtractedText, word: &str, page: u64) -> usize {
    let text = Offsets::of(&outcome.text);
    outcome
        .items
        .iter()
        .filter(|item| item.page == page)
        .filter(|item| {
            let at = |stated| usize::try_from(stated).expect("an item's offset fits in a usize");
            text.between(at(item.start), at(item.end))
                .is_some_and(|stretch| stretch.contains(word))
        })
        .count()
}

/// Whether `line` has every one of `cells`, each after the one before it.
fn in_order(line: &str, cells: &[String]) -> bool {
    let mut rest = line;
    for cell in cells {
        match rest.find(cell.as_str()) {
            Some(at) => rest = &rest[at + cell.len()..],
            None => return false,
        }
    }
    true
}

/// Where a read document's outcome differs from what its case states, each as
/// a line.
fn differences(case: &WorkerExtractionCasesRead, outcome: &ExtractionOutcome) -> Vec<String> {
    let ExtractionOutcome::ExtractedText(read) = outcome else {
        return vec![format!("declined, and not read: {outcome:?}")];
    };
    let mut found = Vec::new();
    let class = read.pdf_class.as_ref().map(PdfClass::as_str);
    if class != Some(case.pdf_class.as_str()) {
        found.push(format!("pdfClass is {class:?}"));
    }
    if read.method.as_str() != case.method.as_str() {
        found.push(format!("method is {}", read.method.as_str()));
    }
    let unread = case
        .unread_pages
        .as_ref()
        .map(|pages| pages.iter().copied().map(count).collect::<Vec<_>>());
    if read.unread_pages != unread {
        found.push(format!("unreadPages is {:?}", read.unread_pages));
    }
    let pages: BTreeSet<u64> = read.items.iter().map(|item| item.page).collect();
    if pages.len() as u64 != count(case.pages_with_items) {
        found.push(format!("the pages with items are {pages:?}"));
    }
    for word in &case.words {
        if !read.text.contains(word.as_str()) {
            found.push(format!("the text has no {word:?}"));
        }
    }
    for unwanted in case.absent.iter().flatten() {
        if read.text.contains(unwanted.as_str()) {
            found.push(format!("the text has the absent {unwanted:?}"));
        }
    }
    let lines: Vec<&str> = read.text.split('\n').collect();
    for row in case.rows.iter().flatten() {
        if !lines.iter().any(|line| in_order(line, row)) {
            found.push(format!("no line has the row {row:?}"));
        }
    }
    for (word, page) in case.on_page.iter().flatten() {
        if items_having(read, word, count(*page)) == 0 {
            found.push(format!("no item on page {page} has the word {word:?}"));
        }
    }
    if !found.is_empty() {
        found.push(format!("the text is {:?}", read.text));
    }
    found
}

#[tokio::test]
async fn every_document_of_the_table_comes_to_what_the_table_states_of_it() {
    let table = table();
    assert!(
        !table.cases.is_empty(),
        "the extraction table has no cases: a gate that runs nothing passes on silence"
    );
    let mut failures = Vec::new();
    for case in &table.cases {
        let (why, found) = match case {
            WorkerExtractionCasesCasesItem::Read(case) => {
                let document = committed(&table, &case.fixture);
                let outcome = derived(document, case.language.as_deref()).await;
                (&case.why, differences(case, &outcome))
            }
            WorkerExtractionCasesCasesItem::FileDeclined(case) => {
                let document = committed(&table, &case.fixture);
                let outcome = derived(document, case.language.as_deref()).await;
                (&case.why, declined_as(case.declined.as_str(), &outcome))
            }
            WorkerExtractionCasesCasesItem::BytesDeclined(case) => {
                let document = match &case.bytes {
                    WorkerExtractionCasesBytes::Utf8(made) => made.utf8.as_bytes().to_vec(),
                    // A document of that many bytes, whatever they are: it is
                    // declined by its size, and no byte of it is read.
                    WorkerExtractionCasesBytes::Length(made) => {
                        vec![0; usize::try_from(made.length).expect("a length is a size")]
                    }
                };
                let outcome = derived(document, None).await;
                (&case.why, declined_as(case.declined.as_str(), &outcome))
            }
        };
        if !found.is_empty() {
            failures.push(format!("{why}:\n    {}", found.join("\n    ")));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} cases came to something else:\n{}",
        failures.len(),
        table.cases.len(),
        failures.join("\n")
    );
}

/// The text of a document that has one.
fn extracted(outcome: ExtractionOutcome) -> ExtractedText {
    match outcome {
        ExtractionOutcome::ExtractedText(read) => read,
        declined => panic!("declined: {declined:?}"),
    }
}

/// Where an outcome is not the document declined by the name `stated`.
fn declined_as(stated: &str, outcome: &ExtractionOutcome) -> Vec<String> {
    match outcome {
        ExtractionOutcome::ExtractionDeclined(declined) if declined.declined.as_str() == stated => {
            Vec::new()
        }
        _ => vec![format!("declined as {stated}, and came to {outcome:?}")],
    }
}

#[test]
fn every_committed_fixture_has_a_case_in_the_table_or_beside_it() {
    let table = table();
    let made: BTreeSet<String> = std::fs::read_dir(fixtures(&table))
        .expect("the fixtures directory reads")
        .map(|entry| {
            entry
                .expect("an entry of the fixtures directory reads")
                .file_name()
                .into_string()
                .expect("a fixture's name is text")
        })
        .filter(|name| name.ends_with(".pdf"))
        .collect();
    // A document has a case for each language it is read in.
    let stated: BTreeSet<String> = table
        .cases
        .iter()
        .filter_map(|case| match case {
            WorkerExtractionCasesCasesItem::Read(case) => Some(case.fixture.clone()),
            WorkerExtractionCasesCasesItem::FileDeclined(case) => Some(case.fixture.clone()),
            WorkerExtractionCasesCasesItem::BytesDeclined(_) => None,
        })
        .chain([
            table.held_beside.encrypted.clone(),
            table.held_beside.legible_scan.clone(),
            table.held_beside.legible_german_scan.clone(),
        ])
        .collect();
    assert_eq!(stated, made);
}

#[tokio::test]
async fn a_document_that_asks_for_a_password_is_declined_as_encrypted() {
    let table = table();
    let outcome = derived(committed(&table, &table.held_beside.encrypted), None).await;
    assert_eq!(
        declined_as(ExtractionDeclinedReason::Encrypted.as_str(), &outcome),
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn a_scan_whose_pixels_have_words_is_read_by_the_engine_and_each_word_is_an_item_on_its_page()
{
    let table = table();
    let scan = committed(&table, &table.held_beside.legible_scan);
    let read = extracted(derived(scan, None).await);
    assert_eq!(read.pdf_class, Some(PdfClass::B));
    assert_eq!(read.method, ExtractionMethod::Ocr);
    assert_eq!(read.unread_pages, None);
    for word in ["RECOVERED", "FROM", "THE", "PIXELS"] {
        assert!(
            read.text.contains(word),
            "the word {word} in {:?}",
            read.text
        );
        assert!(
            items_having(&read, word, 1) > 0,
            "an item on page 1 that has the word {word}"
        );
    }
    // How sure the engine was is stated of every word that is an item, and
    // what it comes to is the engine's build's.
    let confidence = read
        .ocr_confidence
        .as_ref()
        .expect("how sure the engine was is stated");
    assert_eq!(confidence.total_words, read.items.len() as u64);
}

#[tokio::test]
async fn a_scan_in_german_is_read_with_german_s_letters_and_by_a_reader_of_english_is_not() {
    let table = table();
    let scan = committed(&table, &table.held_beside.legible_german_scan);
    let words = ["Grüße", "aus", "Köln", "Die", "Straße", "führt"];
    let read = extracted(derived(scan.clone(), Some("de-CH")).await);
    assert_eq!(read.pdf_class, Some(PdfClass::B));
    assert_eq!(read.text, "Grüße aus Köln\nDie Straße führt");
    for word in words {
        assert_eq!(items_having(&read, word, 1), 1, "{word}");
    }
    // Were the language not gone by, this would read the same.
    let in_english = extracted(derived(scan, None).await);
    assert!(!in_english.text.contains("Straße"), "{:?}", in_english.text);
}

#[tokio::test]
async fn a_scan_in_a_language_that_nobody_here_has_data_for_is_declined() {
    let table = table();
    let scan = committed(&table, &table.held_beside.legible_scan);
    assert_eq!(
        declined_as("language-not-taken", &derived(scan, Some("qaa")).await),
        Vec::<String>::new()
    );
}
