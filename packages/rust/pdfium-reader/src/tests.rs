//! What the reader makes of what the program answers, and of a program that
//! does not, held with a shell script in the program's place. It answers each
//! question from a file named for the question, or does what a test says.
//!
//! What the program answers of real documents is held by its own tests.
//!
//! A script is written and then run. A process another test starts while a
//! script is still open for writing would hold it open, and the script would
//! then not run, so each test here holds `STANDING_IN` while it runs.

use super::*;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use tokio::sync::{MutexGuard, Semaphore};
use xynolog_pdf_text::pdf_reader::{Matrix, PdfEncrypted};

static STANDING_IN: Mutex<()> = Mutex::const_new(());

/// A directory of a test's own with a script in it, both removed when it is
/// dropped.
struct StandIn {
    directory: PathBuf,
    _alone: MutexGuard<'static, ()>,
}

impl StandIn {
    /// Which answers its version, and has no other answer yet.
    async fn new(test: &str) -> StandIn {
        let alone = STANDING_IN.lock().await;
        let directory =
            std::env::temp_dir().join(format!("pdfium-reader-{}-{test}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("the test's directory is made");
        let stand_in = StandIn {
            directory,
            _alone: alone,
        };
        let there = stand_in.directory.display();
        stand_in.does(&format!("exec cat \"{there}/$*\""));
        stand_in.answers(Question::Version, &"1+binding-2".to_owned());
        stand_in
    }

    fn path(&self) -> PathBuf {
        self.directory.join("xynolog-pdfium")
    }

    fn does(&self, script: &str) {
        let program = self.path();
        std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).expect("the script is written");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
            .expect("the script is made a program");
    }

    fn answers(&self, question: Question, answer: &impl Carried) {
        let mut bytes = Vec::new();
        answer.write(&mut bytes).expect("an answer is written");
        std::fs::write(self.directory.join(question.arguments().join(" ")), bytes)
            .expect("the answer is kept");
    }

    /// That it answers for `count` pages, and for the words of these from
    /// `from` on.
    fn has_words(&self, count: u64, from: u64, read: &[&str]) {
        let read = read.iter().map(|word| Ok(vec![run(word)])).collect();
        self.answers(
            Question::Words { from },
            &Ok::<_, Refused>(Pages { count, read }),
        );
    }

    fn reader(&self) -> PdfiumReader {
        PdfiumReader::running(self.path(), Arc::new(Semaphore::new(1)))
    }

    async fn opened(&self) -> PdfiumDocument {
        let opened = open(&self.reader(), b"a document").await;
        opened.unwrap_or_else(|why| panic!("the document did not open: {why:?}"))
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

/// Opens a document, with time enough for whatever a test runs.
async fn open(reader: &PdfiumReader, content: &[u8]) -> Result<PdfiumDocument, Unopened> {
    let time = Arc::new(DocumentTime::of(Duration::from_secs(600)));
    let pdf = PdfFile::of(content).await.expect("the PDF is written");
    reader.open(&pdf, time).await
}

fn run(text: &str) -> Run {
    Run {
        text: text.to_owned(),
        x: 72.0,
        y: 700.0,
        width: 20.0,
        height: 12.0,
        ends_line: false,
    }
}

/// Why the reader failed at a part of a document.
fn failure<T: std::fmt::Debug>(read: Result<T, Unread>) -> String {
    match read {
        Err(Unread::Failed(ProgramFailed::Ended(why))) => why,
        other => panic!("the reader did not fail: {other:?}"),
    }
}

#[tokio::test]
async fn its_version_is_what_the_program_says_it_is() {
    let stand_in = StandIn::new("version").await;
    let reader = stand_in.reader();
    let installed = Installed {
        name: "pdfium",
        version: "1+binding-2".to_owned(),
    };
    assert_eq!(reader.installed().await, Ok(installed.clone()));
    // It is asked once.
    stand_in.does("exit 1");
    assert_eq!(reader.installed().await, Ok(installed));
}

#[tokio::test]
async fn a_program_that_is_not_there_is_not_started() {
    let stand_in = StandIn::new("not-there").await;
    let missing = stand_in.directory.join("nowhere");
    let reader = PdfiumReader::running(missing, Arc::new(Semaphore::new(1)));
    let Err(ProgramFailed::Unstarted(why)) = reader.installed().await else {
        panic!("a program that is not there said its version");
    };
    assert!(why.contains("program is not installed"), "{why}");
}

#[tokio::test]
async fn the_document_is_what_the_program_has_on_its_standard_input_for_every_question() {
    let stand_in = StandIn::new("input").await;
    stand_in.has_words(1, 1, &["word"]);
    stand_in.answers(
        Question::Images { page: 1 },
        &Ok::<_, Refused>(Ok::<Vec<PlacedImage>, PdfUnreadable>(Vec::new())),
    );
    let there = stand_in.directory.display();
    stand_in.does(&format!(
        "[ \"$1\" = version ] || read -r line < /proc/self/fd/0\nprintf '%s:%s\\n' \"$*\" \"$line\" >> '{there}/asked'\nexec cat \"{there}/$*\""
    ));
    let document = stand_in.opened().await;
    assert_eq!(document.placed_images(1).await, Ok(Vec::new()));
    let asked = std::fs::read_to_string(stand_in.directory.join("asked")).expect("it was asked");
    assert_eq!(asked, "words 1:a document\nimages 1:a document\n");
}

#[tokio::test]
async fn pages_a_run_did_not_come_to_are_asked_for_and_the_others_are_not() {
    let stand_in = StandIn::new("read-on").await;
    stand_in.has_words(3, 1, &["one", "two"]);
    let document = stand_in.opened().await;
    // Both were answered at the opening: the program has no answer for page 2 alone.
    assert_eq!(document.page_count(), 3);
    assert_eq!(document.runs(1).await, Ok(vec![run("one")]));
    assert_eq!(document.runs(2).await, Ok(vec![run("two")]));
    stand_in.has_words(3, 3, &["three"]);
    assert_eq!(document.runs(3).await, Ok(vec![run("three")]));
    assert_eq!(document.runs(1).await, Ok(vec![run("one")]));
}

#[tokio::test]
async fn a_form_s_fields_are_those_of_every_page_however_many_runs_they_take() {
    let stand_in = StandIn::new("fields").await;
    stand_in.has_words(3, 1, &["word"]);
    let field = |name: &str, page| FormField {
        name: name.to_owned(),
        value: "a value".to_owned(),
        page,
        x: 1.0,
        y: 2.0,
        width: 3.0,
        height: 4.0,
    };
    let pages = |read| Ok::<_, Refused>(Pages { count: 3, read });
    let first = vec![Ok(vec![field("a", 1), field("b", 1)]), Ok(Vec::new())];
    stand_in.answers(Question::Fields { from: 1 }, &pages(first));
    stand_in.answers(
        Question::Fields { from: 3 },
        &pages(vec![Ok(vec![field("c", 3)])]),
    );
    let document = stand_in.opened().await;
    assert_eq!(
        document.form_fields().await,
        Ok(vec![field("a", 1), field("b", 1), field("c", 3)])
    );
    // A page of the form that cannot be read is the document's fault.
    let unreadable = PdfUnreadable("page 3 does not parse".to_owned());
    let third = pages(vec![Err::<Vec<FormField>, _>(unreadable.clone())]);
    stand_in.answers(Question::Fields { from: 3 }, &third);
    assert_eq!(
        document.form_fields().await,
        Err(Unread::Unreadable(unreadable))
    );
}

#[tokio::test]
async fn an_image_is_asked_for_by_its_page_and_its_place_there() {
    let stand_in = StandIn::new("pixels").await;
    stand_in.has_words(2, 1, &["word"]);
    let image = PlacedImage {
        index: 4,
        width: 1,
        height: 1,
        matrix: Matrix {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: 0.0,
            f: 0.0,
        },
    };
    let white = Pixels::new(1, 1, vec![0xFF; 3]).expect("one pixel");
    stand_in.answers(
        Question::Pixels { page: 2, image: 4 },
        &Ok::<_, Refused>(Ok::<_, PdfUnreadable>(Some(white.clone()))),
    );
    let document = stand_in.opened().await;
    assert_eq!(document.decode(2, &image).await, Ok(Some(white)));
}

#[tokio::test]
async fn a_document_the_program_refuses_is_refused_for_what_it_says() {
    let stand_in = StandIn::new("refused").await;
    let encrypted = PdfEncrypted("a password is asked for".to_owned());
    let unreadable = PdfUnreadable("the bytes are no PDF".to_owned());
    for (refused, wanted) in [
        (
            Refused::Encrypted(encrypted.clone()),
            Unopened::Encrypted(encrypted),
        ),
        (
            Refused::Unreadable(unreadable.clone()),
            Unopened::Unreadable(unreadable),
        ),
    ] {
        stand_in.answers(
            Question::Words { from: 1 },
            &Err::<Pages<Run>, Refused>(refused),
        );
        let opened = open(&stand_in.reader(), b"a document").await;
        assert_eq!(opened.map(drop), Err(wanted));
    }
}

/// However a run ends, nothing is said of the document: it is the reader that
/// failed. And the next document is read.
#[tokio::test]
async fn a_program_a_document_ends_fails_that_question_alone() {
    let stand_in = StandIn::new("ended").await;
    stand_in.has_words(1, 1, &["word"]);
    let there = stand_in.directory.display();
    // A document that says what the program does: it ends the program, or it is read.
    stand_in.does(&format!(
        "[ \"$1\" = version ] || {{ read -r line < /proc/self/fd/0; eval \"$line\"; }}\nexec cat \"{there}/$*\""
    ));
    let reader = stand_in.reader();
    for (document, said) in [
        (
            // The system ends it with a signal: a file it writes is larger than it may be. It could send itself none.
            "ulimit -f 0; echo more > large",
            "`xynolog-pdfium words 1` exited with signal: 25",
        ),
        ("echo no memory >&2; exit 3", "exited with 3: no memory"),
        ("exit 0", "printed what is no answer"),
        (
            "printf '\\001\\377\\377'; exit 0",
            "printed what is no answer",
        ),
        (
            "x=0123456789abcdef; while :; do x=$x$x; done",
            "exited with ",
        ),
    ] {
        match open(&reader, document.as_bytes()).await.map(drop) {
            Err(Unopened::Failed(ProgramFailed::Ended(why))) => {
                assert!(why.contains(said), "{document}: {why}");
            }
            other => panic!("{document}: {other:?}"),
        }
        let next = open(&reader, b":").await;
        let next = next.unwrap_or_else(|why| panic!("after {document}: {why:?}"));
        assert_eq!(next.runs(1).await, Ok(vec![run("word")]));
    }
}

#[tokio::test]
async fn an_opened_document_the_program_then_fails_at_is_no_unreadable_one() {
    let stand_in = StandIn::new("fails-later").await;
    stand_in.has_words(3, 1, &["one"]);
    let document = stand_in.opened().await;
    // It answers for no page at all.
    stand_in.has_words(3, 2, &[]);
    assert!(failure(document.runs(2).await).contains("answered for no page"));
    // It says that the document does not open, which it opened.
    let refused = Refused::Unreadable(PdfUnreadable("no PDF".to_owned()));
    let question = Question::Words { from: 3 };
    stand_in.answers(question, &Err::<Pages<Run>, _>(refused));
    assert!(failure(document.runs(3).await).contains("did not open again"));
    // A failure is held as no page's words: it is asked again.
    stand_in.has_words(3, 3, &["three"]);
    assert_eq!(document.runs(3).await, Ok(vec![run("three")]));
    // A form of no page would otherwise be asked for without end.
    let none = Pages::<FormField> {
        count: 3,
        read: Vec::new(),
    };
    stand_in.answers(Question::Fields { from: 1 }, &Ok::<_, Refused>(none));
    assert!(failure(document.form_fields().await).contains("answered for no page"));
}

#[tokio::test]
async fn a_document_with_more_than_one_may_have_is_one_the_program_did_not_answer_for() {
    let stand_in = StandIn::new("too-much").await;
    stand_in.has_words(question::MOST_PAGES, 1, &["one"]);
    assert_eq!(stand_in.opened().await.page_count(), question::MOST_PAGES);
    stand_in.has_words(question::MOST_PAGES + 1, 1, &["one"]);
    let opened = open(&stand_in.reader(), b"a document").await.map(drop);
    let Err(Unopened::Failed(ProgramFailed::Ended(why))) = opened else {
        panic!("a document of too many pages opened");
    };
    assert!(why.contains("1000001 pages"), "{why}");

    // Each answer is within its own limit, and the three together are not within the document's.
    let long = "a".repeat(usize::try_from(question::LARGEST_DOCUMENT / 5).expect("it fits"));
    for page in 1..=6 {
        stand_in.has_words(6, page, &[&long]);
    }
    let document = stand_in.opened().await;
    for page in 1..=4 {
        assert!(document.runs(page).await.is_ok(), "page {page}");
    }
    let why = failure(document.runs(5).await);
    assert!(why.contains("words and widgets"), "{why}");
}
