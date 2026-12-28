//! The Tesseract engine, with the `tesseract` program that is installed.
//!
//! What is held is what any build of the program reads: which words, in
//! which lines, and that each is inside its image. How sure the program was
//! and where exactly a box lies differ from one build to the next, and are
//! not held.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;
use xynolog_pdf_text::extraction::LARGEST_IMAGE_PIXELS;
use xynolog_pdf_text::ocr_engine::{OcrEngine, OcrRead};
use xynolog_pdf_text::pdf_file::PdfFile;
use xynolog_pdf_text::pdf_reader::{PdfDocument, PdfReader, Pixels};
use xynolog_pdf_text::program::DocumentTime;
use xynolog_pdfium_reader::PdfiumReader;
use xynolog_protocol_data::worker_extraction_cases;
use xynolog_tesseract::TesseractEngine;

/// The image the table's legible scan paints, whose pixels say RECOVERED FROM
/// on one line and THE PIXELS on the next, decoded as the Worker decodes it.
async fn legible() -> Pixels {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
    let table =
        worker_extraction_cases(&protocol).expect("the extraction table is read as its type");
    let scan = protocol
        .join(&table.fixtures)
        .join(&table.held_beside.legible_scan);
    let content = std::fs::read(&scan).expect("the legible scan reads");
    let reader = PdfiumReader::running(
        PathBuf::from("/usr/local/bin/xynolog-pdfium"),
        Arc::new(Semaphore::new(1)),
    );
    let pdf = PdfFile::of(&content).await.expect("the scan is written");
    let Ok(document) = reader.open(&pdf, ample()).await else {
        panic!("{} does not open", scan.display());
    };
    let placed = document
        .placed_images(1)
        .await
        .expect("the scan's images are read");
    let [image] = placed.as_slice() else {
        panic!("the scan paints {} images, and not one", placed.len());
    };
    document
        .decode(1, image)
        .await
        .expect("the scan's image is read")
        .expect("PDFium decoded the scan's image")
}

/// Three dark bars on white: a picture of three lines of text with no
/// character in it.
fn bars() -> Pixels {
    let (width, height) = (240_usize, 140_usize);
    let mut rgb = vec![0xFF; width * height * 3];
    for top in [20, 60, 100] {
        for y in top..top + 14 {
            rgb[(y * width + 20) * 3..(y * width + 220) * 3].fill(0x20);
        }
    }
    Pixels::new(240, 140, rgb).expect("the bars are an image")
}

/// The words of each line that has a word to be seen, in the order read. A
/// word of blank text is not one to be seen.
fn lines(read: &OcrRead) -> Vec<Vec<&str>> {
    read.paragraphs
        .iter()
        .flat_map(|paragraph| &paragraph.lines)
        .map(|line| {
            line.words
                .iter()
                .map(|word| word.text.as_str())
                .filter(|text| !text.trim().is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|line| !line.is_empty())
        .collect()
}

/// Time enough for whatever a test asks of one document.
fn ample() -> Arc<DocumentTime> {
    Arc::new(DocumentTime::of(Duration::from_secs(600)))
}

fn engine() -> TesseractEngine {
    TesseractEngine::running(
        PathBuf::from("/usr/bin/tesseract"),
        Arc::new(Semaphore::new(1)),
    )
}

#[tokio::test]
async fn the_words_of_an_image_are_read_in_their_lines_with_its_spaces_and_each_is_inside_it() {
    let image = legible().await;
    let (width, height) = (f64::from(image.width()), f64::from(image.height()));
    let read = engine().read(image, &ample()).await;
    let read = read.expect("the image is read");
    assert_eq!(lines(&read), [["RECOVERED", "FROM"], ["THE", "PIXELS"]]);
    for line in read
        .paragraphs
        .iter()
        .flat_map(|paragraph| &paragraph.lines)
    {
        assert!(
            line.words.iter().skip(1).all(|word| word.after_space),
            "{line:?}"
        );
        for rect in std::iter::once(&line.rect).chain(line.words.iter().map(|word| &word.rect)) {
            assert!(
                0.0 <= rect.x0 && rect.x0 < rect.x1 && rect.x1 <= width,
                "{rect:?}"
            );
            assert!(
                0.0 <= rect.y0 && rect.y0 < rect.y1 && rect.y1 <= height,
                "{rect:?}"
            );
        }
    }
}

#[tokio::test]
async fn an_image_with_no_character_in_it_is_read_as_no_word() {
    let read = engine().read(bars(), &ample()).await;
    let read = read.expect("the image is read");
    assert!(lines(&read).is_empty(), "{read:?}");
}

#[tokio::test]
async fn the_largest_image_that_is_decoded_is_read_in_the_memory_a_run_may_use() {
    // As many of the legible image as fit, one under another, on a page of as many pixels as any that is decoded.
    let (width, height, gap) = (8000_usize, 6000_usize, 100_usize);
    assert_eq!((width * height) as u64, LARGEST_IMAGE_PIXELS);
    let words = legible().await;
    let (across, down) = (words.width() as usize, words.height() as usize);
    let copies = height / (gap + down);
    let mut rgb = vec![0xFF; width * height * 3];
    for copy in 0..copies {
        let top = copy * (gap + down) + gap;
        for (y, row) in words.rgb().chunks_exact(across * 3).enumerate() {
            rgb[((top + y) * width + gap) * 3..][..row.len()].copy_from_slice(row);
        }
    }
    let page = Pixels::new(width as u32, height as u32, rgb).expect("the page is an image");
    let read = engine().read(page, &ample()).await;
    let read = read.expect("the image is read");
    let one: [&[&str]; 2] = [&["RECOVERED", "FROM"], &["THE", "PIXELS"]];
    assert_eq!(lines(&read), one.repeat(copies));
}

#[tokio::test]
async fn its_version_is_the_program_s_and_its_english_data_s() {
    let engine = engine();
    let program = engine.installed().await.expect("the program answers");
    assert_eq!(program.name, "tesseract");
    let (version, data) = program
        .version
        .split_once("+eng-")
        .unwrap_or_else(|| panic!("{program:?} names no English data"));
    assert!(
        !version.is_empty() && !version.contains(char::is_whitespace),
        "{program:?}"
    );
    assert!(
        data.len() == 8
            && data
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')),
        "{program:?}"
    );
}
