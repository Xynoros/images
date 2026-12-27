//! Not for merging. Times a long scan, and measures what a long text takes.
//!
//! long_scan whole <pdf>: one document from start to end, as the Smelter reads it, with each image's time
//! long_scan pages <pdf> <names>: each page, with Tesseract as it is run now and held to one thread, and the packing apart
//! long_scan words <pdf>: the memory a document's text takes, up to the JSON that is uploaded

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::Semaphore;
use xynolog::types::ExtractionOutcome;
use xynolog_pdf_text::extraction::PdfExtractor;
use xynolog_pdf_text::ocr_engine::{OcrEngine, OcrFailed, OcrRead};
use xynolog_pdf_text::pdf_reader::{PdfDocument, PdfReader, Pixels};
use xynolog_pdf_text::png::png;
use xynolog_pdfium_reader::PdfiumReader;
use xynolog_smelter_follow::anchored::entry_of;
use xynolog_tesseract::TesseractEngine;

#[global_allocator]
static ALLOCATOR: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

/// The engine, with when each image was begun and done.
struct Timed {
    engine: TesseractEngine,
    images: Arc<Mutex<Vec<(f64, f64)>>>,
    began: Instant,
}

impl OcrEngine for Timed {
    fn stamp(&self) -> &str {
        self.engine.stamp()
    }

    async fn read(&self, image: Pixels) -> Result<OcrRead, OcrFailed> {
        let begun = self.began.elapsed().as_secs_f64();
        let read = self.engine.read(image).await;
        let done = self.began.elapsed().as_secs_f64();
        self.images.lock().expect("held").push((begun, done));
        read
    }
}

fn turn() -> Arc<Semaphore> {
    Arc::new(Semaphore::new(1))
}

async fn reader() -> PdfiumReader {
    let made = PdfiumReader::running(PathBuf::from("/usr/local/bin/xynolog-pdfium"), turn());
    made.await.expect("the reader is made")
}

async fn engine(path: &str) -> TesseractEngine {
    let made = TesseractEngine::running(PathBuf::from(path), turn());
    made.await.expect("the engine is made")
}

/// A number of this process's, in megabytes.
fn megabytes(what: &str) -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").expect("its status is read");
    let line = status.lines().find(|line| line.starts_with(what));
    let number = line.and_then(|line| line.split_whitespace().nth(1));
    number
        .and_then(|number| number.parse::<u64>().ok())
        .expect("a number")
        / 1024
}

fn told(outcome: &ExtractionOutcome) -> String {
    match outcome {
        ExtractionOutcome::ExtractedText(text) => format!(
            "{} words, {} MB of text, unread pages {:?}",
            text.items.len(),
            text.text.len() / 1_000_000,
            text.unread_pages
        ),
        ExtractionOutcome::ExtractionDeclined(declined) => {
            format!("declined: {:?}", declined.declined)
        }
    }
}

async fn whole(content: Vec<u8>) {
    let images = Arc::new(Mutex::new(Vec::new()));
    let (reader, engine) = (reader().await, engine("/usr/bin/tesseract").await);
    let began = Instant::now();
    let timed = Timed {
        engine,
        images: images.clone(),
        began,
    };
    let extracted = PdfExtractor::new(reader, timed).extract(content).await;
    let took = began.elapsed().as_secs_f64();
    let extracted = extracted.expect("the scan is read");
    let images = images.lock().expect("held");
    let mut before = images.first().map_or(0.0, |first| first.0);
    let mut each = Vec::new();
    for (at, (begun, done)) in images.iter().enumerate() {
        println!(
            "whole\timage {}\tdecoded in {:.2} s\tread in {:.2} s",
            at + 1,
            begun - before,
            done - begun
        );
        each.push(done - before);
        before = *done;
    }
    each.sort_by(f64::total_cmp);
    println!(
        "RESULT whole: {} images in {took:.0} s, {:.2} s each; middle {:.2}, nine in ten under {:.2}, slowest {:.2}. {}",
        each.len(),
        took / each.len() as f64,
        each[each.len() / 2],
        each[each.len() * 9 / 10],
        each[each.len() - 1],
        told(&extracted)
    );
}

async fn pages(content: Vec<u8>, names: &str) {
    let (as_it_is, one_thread) = (
        engine("/usr/bin/tesseract").await,
        engine("/tmp/tesseract-one").await,
    );
    let Ok(document) = reader().await.open(content).await else {
        panic!("the scan does not open");
    };
    println!(
        "RESULT pages: name, images, decoding, packed at 9, packed at 1, read as it is, read by one thread (both with packing at 9), words, the same text"
    );
    for (at, name) in names.lines().enumerate() {
        let page = at as u64 + 1;
        let mut took = [0.0; 5];
        let (mut words, mut same, mut ended) = (0, true, String::new());
        let images = document
            .placed_images(page)
            .await
            .expect("its images are read");
        for image in &images {
            let began = Instant::now();
            let decoded = document.decode(page, image).await.expect("it is decoded");
            let pixels = decoded.expect("PDFium decodes it");
            took[0] += began.elapsed().as_secs_f64();
            let began = Instant::now();
            std::hint::black_box(png(&pixels));
            took[1] += began.elapsed().as_secs_f64();
            let began = Instant::now();
            std::hint::black_box(miniz_oxide::deflate::compress_to_vec_zlib(pixels.rgb(), 1));
            took[2] += began.elapsed().as_secs_f64();
            let again = Pixels::new(pixels.width(), pixels.height(), pixels.rgb().to_vec());
            let began = Instant::now();
            let first = as_it_is.read(pixels).await;
            took[3] += began.elapsed().as_secs_f64();
            let began = Instant::now();
            let second = one_thread.read(again.expect("an image")).await;
            took[4] += began.elapsed().as_secs_f64();
            same &= format!("{first:?}") == format!("{second:?}");
            match first {
                Ok(read) => {
                    let lines = read
                        .paragraphs
                        .iter()
                        .flat_map(|paragraph| &paragraph.lines);
                    words += lines.map(|line| line.words.len()).sum::<usize>();
                }
                Err(failed) => ended = format!("{failed:?}").chars().take(200).collect(),
            }
        }
        let took = took.map(|took| format!("{took:.2}")).join("\t");
        println!(
            "RESULT page\t{name}\t{}\t{took}\t{words}\t{same}\t{ended}",
            images.len()
        );
    }
}

async fn words(content: Vec<u8>) {
    let extractor = PdfExtractor::new(reader().await, engine("/usr/bin/tesseract").await);
    let (weight, before) = (content.len() / 1_000_000, megabytes("VmRSS"));
    let began = Instant::now();
    let extracted = extractor.extract(content).await.expect("the text is read");
    let read_in = began.elapsed().as_secs_f64();
    let (held, most) = (megabytes("VmRSS"), megabytes("VmHWM"));
    let entry = entry_of(&extracted, "a stamp");
    let with_entry = megabytes("VmRSS");
    let json = serde_json::to_vec(&entry).expect("it is written");
    println!(
        "RESULT words: {}. The file {weight} MB. Memory: {before} MB before, {held} held after reading (most {most}), {with_entry} with the entry, {} with its JSON of {} MB (most {}). Read in {read_in:.1} s",
        told(&extracted),
        megabytes("VmRSS"),
        json.len() / 1_000_000,
        megabytes("VmHWM")
    );
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    let content = std::fs::read(&arguments[2]).expect("the document is read");
    match arguments[1].as_str() {
        "whole" => whole(content).await,
        "pages" => {
            pages(
                content,
                &std::fs::read_to_string(&arguments[3]).expect("the names are read"),
            )
            .await
        }
        "words" => words(content).await,
        other => panic!("no {other}"),
    }
}
