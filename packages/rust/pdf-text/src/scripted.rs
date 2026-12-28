//! A reader and an engine that read nothing: each answers what a test said,
//! and keeps what it was asked. And one who waits for a document, and keeps
//! what they are told. For tests.
//!
//! Each is the second implementation of its trait, and what this crate's own
//! rules are tested on: a class, a table, a form, where a word read from
//! pixels lands. What the real reader and the real engine make of a real file
//! is held by their own tests.

use crate::extraction::{Awaiting, Extraction, ExtractionFailed, ReadsPdfs, Unready};
use crate::language::Language;
use crate::ocr_engine::{OcrEngine, OcrRead};
use crate::pdf_file::PdfFile;
use crate::pdf_reader::{
    FormField, Matrix, PdfDocument, PdfReader, PdfUnreadable, Pixels, PlacedImage, Run, Unopened,
    Unread,
};
use crate::program::{DocumentTime, Installed, ProgramFailed};
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use xynolog::transport::BoxFuture;
use xynolog::types::ExtractionOutcome;

/// The most time one run of either takes.
pub const LONGEST_RUN: Duration = Duration::from_secs(100);

/// What the scripted reader's program is, and the scripted engine's.
pub const READER: &str = "scripted-reader";
pub const ENGINE: &str = "scripted-engine";

/// Either, as it says it is.
pub fn installed(name: &'static str) -> Installed {
    Installed {
        name,
        version: "1.0".to_owned(),
    }
}

/// The scripted engine with its data for `language`, as it says it is.
pub fn installed_with(language: Language) -> Installed {
    Installed {
        name: ENGINE,
        version: format!("1.0+{}", language.code()),
    }
}

/// A PDF of `length` bytes, none of which are written: for what goes by how
/// many there are, and reads none.
pub fn pdf_of(length: usize) -> std::io::Result<PdfFile> {
    let path = std::env::temp_dir().join(format!("pdf-of-{}", uuid::Uuid::new_v4()));
    let file = File::create_new(&path)?;
    std::fs::remove_file(&path)?;
    file.set_len(length as u64)?;
    Ok(PdfFile { file, length })
}

/// The bytes of a PDF, read without moving where a program would read on.
fn bytes_of(pdf: &PdfFile) -> Vec<u8> {
    let mut bytes = vec![0; pdf.length];
    let read = pdf.file.read_exact_at(&mut bytes, 0);
    read.expect("a PDF's file has all of it");
    bytes
}

/// An image a scripted page paints. `pixels` is what it decodes to, and `None`
/// for one the reader does not decode.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptedImage {
    pub width: u32,
    pub height: u32,
    pub matrix: Matrix,
    pub pixels: Option<Pixels>,
}

/// One page of a scripted document: the words drawn on it and the images it
/// paints.
///
/// A page with `unread` stated is one nothing is handed over of: whatever is
/// asked of it is answered with that.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptedPage {
    pub runs: Vec<Run>,
    pub images: Vec<ScriptedImage>,
    pub unread: Option<Unread>,
}

/// A document as a test states it: its pages from the first, and its form's
/// fields.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptedDocument {
    pub pages: Vec<ScriptedPage>,
    pub fields: Vec<FormField>,
}

/// What a reader and the documents it opened were asked.
#[derive(Default)]
struct Asked {
    /// What the questions to come fail with: each entry, once so many have
    /// been answered since the entry before it.
    failing: VecDeque<(usize, ProgramFailed)>,
    opened: Vec<Vec<u8>>,
    closed: Vec<ScriptedDocument>,
    decoded: Vec<(u64, usize)>,
}

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .expect("no test panicked while it held what was asked")
}

/// A scripted document that was opened. It is let go of when it is dropped,
/// and the reader then counts it among those closed.
pub struct ScriptedOpened {
    document: ScriptedDocument,
    asked: Arc<Mutex<Asked>>,
}

impl Asked {
    fn answers(&mut self) -> Result<(), ProgramFailed> {
        if let Some((answers, _)) = self.failing.front_mut()
            && *answers > 0
        {
            *answers -= 1;
            return Ok(());
        }
        match self.failing.pop_front() {
            Some((_, failed)) => Err(failed),
            None => Ok(()),
        }
    }
}

impl ScriptedOpened {
    fn answers(&self) -> Result<(), Unread> {
        held(&self.asked).answers().map_err(Unread::Failed)
    }

    fn page(&self, page: u64) -> Result<&ScriptedPage, Unread> {
        self.answers()?;
        let stated = usize::try_from(page)
            .ok()
            .and_then(|page| page.checked_sub(1))
            .and_then(|index| self.document.pages.get(index))
            .unwrap_or_else(|| panic!("the document has no page {page}"));
        match &stated.unread {
            Some(unread) => Err(unread.clone()),
            None => Ok(stated),
        }
    }
}

impl Drop for ScriptedOpened {
    fn drop(&mut self) {
        held(&self.asked).closed.push(self.document.clone());
    }
}

impl PdfDocument for ScriptedOpened {
    fn page_count(&self) -> u64 {
        self.document.pages.len() as u64
    }

    async fn runs(&self, page: u64) -> Result<Vec<Run>, Unread> {
        Ok(self.page(page)?.runs.clone())
    }

    async fn form_fields(&self) -> Result<Vec<FormField>, Unread> {
        self.answers()?;
        Ok(self.document.fields.clone())
    }

    async fn placed_images(&self, page: u64) -> Result<Vec<PlacedImage>, Unread> {
        Ok(self
            .page(page)?
            .images
            .iter()
            .enumerate()
            .map(|(index, image)| PlacedImage {
                index,
                width: image.width,
                height: image.height,
                matrix: image.matrix,
            })
            .collect())
    }

    async fn decode(&self, page: u64, image: &PlacedImage) -> Result<Option<Pixels>, Unread> {
        held(&self.asked).decoded.push((page, image.index));
        Ok(self.page(page)?.images[image.index].pixels.clone())
    }
}

/// Opens the documents a test stated, by their bytes. Bytes it was told
/// nothing of are unreadable.
///
/// `documents` gives, for some bytes, the document they are, or why opening
/// them fails. `opened` is the bytes of every document asked for, in order;
/// `closed` every document that was let go of; and `decoded` every image that
/// was decoded, as its page and its place among the page's images. A clone is
/// the same reader.
#[derive(Clone)]
pub struct ScriptedPdfReader {
    documents: HashMap<Vec<u8>, Result<ScriptedDocument, Unopened>>,
    asked: Arc<Mutex<Asked>>,
}

impl ScriptedPdfReader {
    pub fn new(
        documents: impl IntoIterator<Item = (Vec<u8>, Result<ScriptedDocument, Unopened>)>,
    ) -> ScriptedPdfReader {
        ScriptedPdfReader {
            documents: documents.into_iter().collect(),
            asked: Arc::default(),
        }
    }

    /// A question fails with `failed`: the one after `answers` that are
    /// answered, counted from the last failure stated before this one.
    pub fn fails_after(&self, answers: usize, failed: ProgramFailed) {
        held(&self.asked).failing.push_back((answers, failed));
    }

    pub fn opened(&self) -> Vec<Vec<u8>> {
        held(&self.asked).opened.clone()
    }

    pub fn closed(&self) -> Vec<ScriptedDocument> {
        held(&self.asked).closed.clone()
    }

    pub fn decoded(&self) -> Vec<(u64, usize)> {
        held(&self.asked).decoded.clone()
    }
}

impl PdfReader for ScriptedPdfReader {
    type Document = ScriptedOpened;

    fn name(&self) -> &'static str {
        READER
    }

    async fn installed(&self) -> Result<Installed, ProgramFailed> {
        Ok(installed(READER))
    }

    fn longest_run(&self) -> Duration {
        LONGEST_RUN
    }

    async fn open(
        &self,
        content: &PdfFile,
        _: Arc<DocumentTime>,
    ) -> Result<ScriptedOpened, Unopened> {
        let content = bytes_of(content);
        {
            let mut asked = held(&self.asked);
            asked.opened.push(content.clone());
            asked.answers().map_err(Unopened::Failed)?;
        }
        match self.documents.get(&content).cloned() {
            None => Err(Unopened::Unreadable(PdfUnreadable(
                "bytes no test said anything of".to_owned(),
            ))),
            Some(Ok(document)) => Ok(ScriptedOpened {
                document,
                asked: Arc::clone(&self.asked),
            }),
            Some(Err(unopened)) => Err(unopened),
        }
    }
}

/// Reads of each image what a test stated for its pixels, and nothing of any
/// other image.
///
/// `reads` gives, for the bytes of some images' pixels, what is read of them.
/// `asked` is the image of every call, in order, and `asked_in` the language it
/// was asked to read each in. It has data for English, and for the languages it
/// is told it has.
pub struct ScriptedOcrEngine {
    data: Vec<Language>,
    reads: HashMap<Vec<u8>, OcrRead>,
    /// How long it takes over an image.
    takes: Duration,
    /// What the next images fail with, one each.
    failing: Mutex<VecDeque<ProgramFailed>>,
    asked: Mutex<Vec<(Pixels, Language)>>,
}

impl ScriptedOcrEngine {
    pub fn new(reads: impl IntoIterator<Item = (Vec<u8>, OcrRead)>) -> ScriptedOcrEngine {
        ScriptedOcrEngine {
            data: vec![Language::english()],
            reads: reads.into_iter().collect(),
            takes: Duration::ZERO,
            failing: Mutex::default(),
            asked: Mutex::default(),
        }
    }

    /// The same engine, which takes `takes` over each image.
    pub fn taking(self, takes: Duration) -> ScriptedOcrEngine {
        ScriptedOcrEngine { takes, ..self }
    }

    /// The same engine, which has data for the language `tag` names too.
    pub fn knowing(mut self, tag: &str) -> ScriptedOcrEngine {
        let language = Language::named(tag);
        self.data
            .push(language.unwrap_or_else(|| panic!("{tag} names no language")));
        self
    }

    /// The next image that has not been told to fail fails with `failed`.
    pub fn fails(&self, failed: ProgramFailed) {
        held(&self.failing).push_back(failed);
    }

    pub fn asked(&self) -> Vec<Pixels> {
        let asked = held(&self.asked);
        asked.iter().map(|(image, _)| image.clone()).collect()
    }

    pub fn asked_in(&self) -> Vec<Language> {
        let asked = held(&self.asked);
        asked.iter().map(|(_, language)| *language).collect()
    }
}

impl OcrEngine for ScriptedOcrEngine {
    type Data = Language;

    fn name(&self) -> &'static str {
        ENGINE
    }

    fn data_for(&self, language: Language) -> Option<&Language> {
        self.data.iter().find(|data| **data == language)
    }

    async fn installed(&self) -> Result<Installed, ProgramFailed> {
        Ok(installed(ENGINE))
    }

    async fn installed_with(&self, language: &Language) -> Result<Installed, ProgramFailed> {
        Ok(installed_with(*language))
    }

    fn longest_run(&self) -> Duration {
        LONGEST_RUN
    }

    async fn read(
        &self,
        image: Pixels,
        language: &Language,
        time: &DocumentTime,
    ) -> Result<OcrRead, ProgramFailed> {
        let read = self.reads.get(image.rgb()).cloned().unwrap_or_default();
        held(&self.asked).push((image, *language));
        time.spent_on(tokio::time::sleep(self.takes)).await?;
        match held(&self.failing).pop_front() {
            Some(failed) => Err(failed),
            None => Ok(read),
        }
    }
}

/// Reads PDFs with neither: each it is handed comes to what a test stated
/// next, whatever its bytes are.
#[derive(Default)]
pub struct ScriptedTexts {
    outcomes: Mutex<VecDeque<Result<Extraction, ExtractionFailed>>>,
    /// How long it takes over a PDF.
    takes: Duration,
    handed: Mutex<Vec<(PdfFile, Option<String>)>>,
    unready: Option<Unready>,
}

impl ScriptedTexts {
    pub fn new(
        outcomes: impl IntoIterator<Item = Result<Extraction, ExtractionFailed>>,
    ) -> ScriptedTexts {
        ScriptedTexts {
            outcomes: Mutex::new(outcomes.into_iter().collect()),
            ..ScriptedTexts::default()
        }
    }

    /// One whose PDFs come to `outcomes`, each read with the scripted reader
    /// alone.
    pub fn of(outcomes: impl IntoIterator<Item = ExtractionOutcome>) -> ScriptedTexts {
        ScriptedTexts::new(outcomes.into_iter().map(|outcome| {
            Ok(Extraction::Read {
                outcome,
                read_with: vec![installed(READER)],
            })
        }))
    }

    /// The same, which takes `takes` over each PDF.
    pub fn taking(self, takes: Duration) -> ScriptedTexts {
        ScriptedTexts { takes, ..self }
    }

    /// The same, whose `program` cannot be asked what it is, for `why`.
    pub fn unready(self, program: &'static str, why: ProgramFailed) -> ScriptedTexts {
        ScriptedTexts {
            unready: Some(Unready { program, why }),
            ..self
        }
    }

    /// The bytes of each PDF it was handed, in order.
    pub fn handed(&self) -> Vec<Vec<u8>> {
        let handed = held(&self.handed);
        handed.iter().map(|(pdf, _)| bytes_of(pdf)).collect()
    }

    /// How many bytes each PDF it was handed is, in order.
    pub fn lengths(&self) -> Vec<usize> {
        let handed = held(&self.handed);
        handed.iter().map(|(pdf, _)| pdf.length()).collect()
    }

    /// The language that was stated of each PDF it was handed, in order.
    pub fn languages(&self) -> Vec<Option<String>> {
        let handed = held(&self.handed);
        handed
            .iter()
            .map(|(_, language)| language.clone())
            .collect()
    }
}

impl ReadsPdfs for ScriptedTexts {
    fn reader(&self) -> &'static str {
        READER
    }

    fn extract<'a>(
        &'a self,
        content: PdfFile,
        language: Option<&'a str>,
        _: &'a dyn Awaiting,
    ) -> BoxFuture<'a, Result<Extraction, ExtractionFailed>> {
        Box::pin(async move {
            held(&self.handed).push((content, language.map(str::to_owned)));
            tokio::time::sleep(self.takes).await;
            held(&self.outcomes)
                .pop_front()
                .expect("the test said what this PDF comes to")
        })
    }

    fn programs(&self) -> BoxFuture<'_, Result<Vec<Installed>, Unready>> {
        Box::pin(async {
            match &self.unready {
                Some(unready) => Err(unready.clone()),
                None => Ok(vec![installed(READER), installed(ENGINE)]),
            }
        })
    }
}

/// One who waits for a document: until it is read, or until so many of its
/// pages are.
#[derive(Default)]
pub struct Waiter {
    until: Option<u64>,
    told: Mutex<Told>,
}

#[derive(Default)]
struct Told {
    pages: Vec<(u64, u64)>,
    ended_early: Vec<(String, String)>,
}

impl Waiter {
    /// Who waits until `pages` pages are read.
    pub fn until(pages: u64) -> Waiter {
        Waiter {
            until: Some(pages),
            ..Waiter::default()
        }
    }

    /// How many pages were read, and of how many, each time a page was.
    pub fn pages_read(&self) -> Vec<(u64, u64)> {
        held(&self.told).pages.clone()
    }

    /// Each program that ended early, by its name, and what was said of it.
    pub fn ended_early(&self) -> Vec<(String, String)> {
        held(&self.told).ended_early.clone()
    }
}

impl Awaiting for Waiter {
    fn still_waits(&self) -> bool {
        self.until
            .is_none_or(|until| (held(&self.told).pages.len() as u64) < until)
    }

    fn page_read(&self, read: u64, pages: u64) {
        held(&self.told).pages.push((read, pages));
    }

    fn ended_early(&self, program: &str, why: &str) {
        let ended = (program.to_owned(), why.to_owned());
        held(&self.told).ended_early.push(ended);
    }
}
