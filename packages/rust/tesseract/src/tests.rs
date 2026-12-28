//! How the engine reads what the program prints, what it makes of a program
//! that fails, and how it reads its version, held with a program of this
//! file's own in the place of the one that is installed: a shell script that
//! prints what a test states. The limits of a run are one process's, so a
//! script does with what the shell has.
//!
//! A script is written and then run. A process another test starts while one
//! test's script is still open for writing would hold it open, and the
//! script would then not run, so each test here holds `STANDING_IN` for as
//! long as it writes and runs its scripts.

use super::*;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, MutexGuard, Semaphore};

static STANDING_IN: Mutex<()> = Mutex::const_new(());

/// The first row the program prints, with `|` where it prints a tab.
const HEADER: &str =
    "level|page_num|block_num|par_num|line_num|word_num|left|top|width|height|conf|text";

/// A directory of a test's own, removed when it is dropped, with this test
/// holding `STANDING_IN` for as long.
struct StandIn {
    directory: PathBuf,
    _alone: MutexGuard<'static, ()>,
}

impl StandIn {
    async fn new(test: &str) -> StandIn {
        let alone = STANDING_IN.lock().await;
        let directory =
            std::env::temp_dir().join(format!("xynolog-tesseract-{}-{test}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("the test's directory is made");
        StandIn {
            directory,
            _alone: alone,
        }
    }

    /// A program named `tesseract` here that runs `script`, a shell script.
    fn installed(&self, script: &str) -> PathBuf {
        let program = self.directory.join(PROGRAM);
        std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).expect("the script is written");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
            .expect("the script is made a program");
        program
    }

    /// An engine that runs `script`: what is held
    /// with it is how it reads images.
    fn engine(&self, script: &str) -> TesseractEngine {
        TesseractEngine::running(self.installed(script), Arc::new(Semaphore::new(1)))
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

/// What a script takes all it is given by.
const TAKES_ALL: &str = "while read -r _; do :; done";

/// A shell script that takes what it is given and prints `rows` as the
/// program prints its table, and `text` after it. `|` stands for a tab.
fn printing(rows: &[&str], text: &str) -> String {
    let table: String = rows
        .iter()
        .map(|row| format!("{}\\n", row.replace('|', "\\t")))
        .collect();
    let text = text.replace('\n', "\\n");
    format!("{TAKES_ALL}\nprintf '{table}{text}'")
}

/// An image of one white pixel, which no stand-in looks at.
fn image() -> Pixels {
    Pixels::new(1, 1, vec![0xFF; 3]).expect("one pixel")
}

/// The data an image in the language `tag` names is read with.
fn data<'a>(engine: &'a TesseractEngine, tag: &str) -> &'a LanguageData {
    let language = Language::named(tag).unwrap_or_else(|| panic!("{tag} names no language"));
    let data = engine.data_for(language);
    data.unwrap_or_else(|| panic!("{tag} has no data"))
}

fn english(engine: &TesseractEngine) -> &LanguageData {
    data(engine, "en")
}

/// Time enough for whatever a test runs.
fn ample() -> DocumentTime {
    DocumentTime::of(Duration::from_secs(600))
}

/// Why a program that was started came to no answer.
fn failure<T>(result: Result<T, ProgramFailed>) -> String {
    match result {
        Err(ProgramFailed::Ended(why)) => why,
        Err(other) => panic!("it failed otherwise: {other:?}"),
        Ok(_) => panic!("it did not fail"),
    }
}

/// Why a program was not started.
fn unstarted<T>(result: Result<T, ProgramFailed>) -> String {
    match result {
        Err(ProgramFailed::Unstarted(why)) => why,
        Err(other) => panic!("it failed otherwise: {other:?}"),
        Ok(_) => panic!("it did not fail"),
    }
}

#[tokio::test]
async fn a_program_that_is_not_installed_fails_by_its_name() {
    let stand_in = StandIn::new("not-installed").await;
    let missing = stand_in.directory.join(PROGRAM);
    let engine = TesseractEngine::running(missing, Arc::new(Semaphore::new(1)));
    let why = unstarted(engine.installed().await);
    assert!(
        why.contains("`tesseract` program is not installed"),
        "{why}"
    );
    let why = unstarted(engine.read(image(), english(&engine), &ample()).await);
    assert!(
        why.contains("`tesseract` program is not installed"),
        "{why}"
    );
}

#[tokio::test]
async fn a_program_that_exits_with_a_failure_fails_with_what_it_said() {
    let stand_in = StandIn::new("exits").await;
    let engine = stand_in.engine(&format!("{TAKES_ALL}\necho 'no such language' >&2\nexit 3"));
    let why = failure(engine.read(image(), english(&engine), &ample()).await);
    assert_eq!(
        why,
        "`tesseract stdin stdout --oem 1 --psm 3 -c textord_tabfind_vertical_text_ratio=0.9 \
         -c tessedit_create_txt=1 -l eng tsv` exited with 3: no such language"
    );
}

#[tokio::test]
async fn the_program_is_told_to_work_on_one_thread() {
    let stand_in = StandIn::new("one-thread").await;
    let says = "echo \"its threads: $OMP_THREAD_LIMIT\" >&2\nexit 3";
    let engine = stand_in.engine(&format!("{TAKES_ALL}\n{says}"));
    let why = failure(engine.read(image(), english(&engine), &ample()).await);
    assert!(why.ends_with("exited with 3: its threads: 1"), "{why}");
}

#[tokio::test]
async fn a_program_that_prints_what_is_no_table_with_its_text_fails_by_its_name() {
    let stand_in = StandIn::new("no-table").await;
    let line = "4|1|1|1|1|0|10|10|180|30|-1|";
    let hello = "5|1|1|1|1|1|10|10|80|30|96.5|Hello";
    for (what, script) in [
        ("no table", format!("{TAKES_ALL}\necho 'Hello world'")),
        ("a word with no line", printing(&[HEADER, hello], "Hello\n")),
        (
            "a row a column short",
            printing(&[HEADER, "4|1|1|1|1|0|10|10|180|30|-1"], ""),
        ),
        (
            "a word where a number belongs",
            printing(&[HEADER, "4|1|1|1|1|0|ten|10|180|30|-1|"], ""),
        ),
        (
            "a level the program has not",
            printing(&[HEADER, "6|1|1|1|1|0|10|10|180|30|-1|"], ""),
        ),
        ("a line twice", printing(&[HEADER, line, line], "")),
        (
            "no text after its words",
            printing(&[HEADER, line, hello], ""),
        ),
        (
            "a text of another word",
            printing(&[HEADER, line, hello], "Hallo\n"),
        ),
        (
            "a text with a word before the table's",
            printing(&[HEADER, line, hello], "Oh Hello\n"),
        ),
        (
            "a text with a word after the table's",
            printing(&[HEADER, line, hello], "Hello world\n"),
        ),
        ("a text and no word", printing(&[HEADER, line], "Hello\n")),
        (
            "a last row with no end",
            printing(&[HEADER], "4\t1\t1\t1\t1\t0\t10\t10\t180\t30\t-1\t"),
        ),
        (
            "a first row with no end",
            TAKES_ALL.to_owned()
                + "\nprintf 'level\\tpage_num\\tblock_num\\tpar_num\\tline_num\\tword_num\\tleft\\ttop\\twidth\\theight\\tconf\\ttext'",
        ),
    ] {
        let engine = stand_in.engine(&script);
        let why = failure(engine.read(image(), english(&engine), &ample()).await);
        assert!(
            why.contains("`tesseract` program printed what is no TSV"),
            "{what}: {why}"
        );
    }
}

#[tokio::test]
async fn a_table_is_read_as_its_paragraphs_of_lines_of_words() {
    let stand_in = StandIn::new("table").await;
    let rows = [
        HEADER,
        "1|1|0|0|0|0|0|0|240|140|-1|",
        "2|1|1|0|0|0|10|10|180|30|-1|",
        "3|1|1|1|0|0|10|10|180|30|-1|",
        "4|1|1|1|1|0|10|10|180|30|-1|",
        "5|1|1|1|1|1|10|10|80|30|96.5|Hello",
        "5|1|1|1|1|2|100|12|90|28|91.25|world",
        "2|1|2|0|0|0|10|60|50|20|-1|",
        "3|1|2|1|0|0|10|60|50|20|-1|",
        "4|1|2|1|1|0|10|60|50|20|-1|",
        "5|1|2|1|1|1|10|60|50|20|95| ",
    ];
    let engine = stand_in.engine(&printing(&rows, "Hello world\n\n \n"));
    let boxed = |x0: f64, y0: f64, x1: f64, y1: f64| Rect { x0, y0, x1, y1 };
    let hello = OcrWord {
        text: "Hello".to_owned(),
        confidence: 96.5,
        rect: boxed(10.0, 10.0, 90.0, 40.0),
        after_space: false,
    };
    let world = OcrWord {
        text: "world".to_owned(),
        confidence: 91.25,
        rect: boxed(100.0, 12.0, 190.0, 40.0),
        after_space: true,
    };
    // A word of blank text is handed over: which words count is not the
    // engine's to say.
    let blank = OcrWord {
        text: " ".to_owned(),
        confidence: 95.0,
        rect: boxed(10.0, 60.0, 60.0, 80.0),
        after_space: true,
    };
    let first = OcrParagraph {
        lines: vec![OcrLine {
            rect: boxed(10.0, 10.0, 190.0, 40.0),
            words: vec![hello, world],
        }],
    };
    let second = OcrParagraph {
        lines: vec![OcrLine {
            rect: boxed(10.0, 60.0, 60.0, 80.0),
            words: vec![blank],
        }],
    };
    assert_eq!(
        engine.read(image(), english(&engine), &ample()).await,
        Ok(OcrRead {
            paragraphs: vec![first, second]
        })
    );
}

/// The start of what Tesseract 5.5.5 printed of a page of Korean: it hands over
/// one character at a time, and only its text says where a word ends.
#[tokio::test]
async fn characters_the_program_hands_over_one_by_one_are_after_a_space_where_its_text_has_one() {
    let stand_in = StandIn::new("korean").await;
    let rows = [
        HEADER,
        "1|1|0|0|0|0|0|0|2480|3508|-1|",
        "2|1|1|0|0|0|283|307|1880|1386|-1|",
        "3|1|1|1|0|0|286|307|1684|57|-1|",
        "4|1|1|1|1|0|286|307|1684|57|-1|",
        "5|1|1|1|1|1|286|318|40|46|93.215935|대",
        "5|1|1|1|1|2|334|318|43|45|93.300201|한",
        "5|1|1|1|1|3|386|317|38|45|93.171356|민",
        "5|1|1|1|1|4|433|319|45|43|93.097404|국",
        "5|1|1|1|1|5|485|319|30|42|93.306244|은",
        "5|1|1|1|1|6|552|316|38|45|93.297981|민",
        "5|1|1|1|1|7|599|317|44|45|93.289734|주",
        "5|1|1|1|1|8|648|318|46|43|93.273582|공",
        "5|1|1|1|1|9|700|315|44|46|93.173195|화",
        "5|1|1|1|1|10|752|317|42|43|93.183319|국",
        "5|1|1|1|1|11|801|314|106|47|93.306252|이다.",
    ];
    let engine = stand_in.engine(&printing(&rows, "대한민국은 민주공화국이다.\n"));
    let read = engine
        .read(image(), english(&engine), &ample())
        .await
        .expect("the image is read");
    let words = &read.paragraphs[0].lines[0].words;
    let after_space: Vec<&str> = words
        .iter()
        .filter(|word| word.after_space)
        .map(|word| word.text.as_str())
        .collect();
    assert_eq!((words.len(), after_space), (11, vec!["민"]));
    assert!(words[5].after_space);
}

/// A stand-in that answers `--version` and `--list-langs` as the program
/// does, with these files of data in the test's directory, each by its name.
fn installed(stand_in: &StandIn, version: &str, listed: &str, files: &[(&str, &str)]) -> PathBuf {
    for (name, content) in files {
        let file = stand_in.directory.join(format!("{name}.traineddata"));
        std::fs::write(file, content).expect("the data is written");
    }
    stand_in.installed(&format!(
        "case \"$1\" in\n--version) printf '{version}\\n leptonica-1.85.0\\n' ;;\n--list-langs) printf '{listed}\\neng\\n' ;;\nesac"
    ))
}

/// What the program prints first of the languages in the test's directory.
fn listing(stand_in: &StandIn) -> String {
    format!(
        "List of available languages in \"{}/\" (3):",
        stand_in.directory.display()
    )
}

#[tokio::test]
async fn its_version_is_the_program_s_and_of_a_language_the_first_of_each_file_s_sha256_too() {
    let stand_in = StandIn::new("version").await;
    let files = [
        ("eng", "english"),
        ("jpn", "across"),
        ("jpn_vert", "down the page"),
    ];
    let program = installed(&stand_in, "tesseract 5.5.1", &listing(&stand_in), &files);
    let engine = TesseractEngine::running(program, Arc::new(Semaphore::new(1)));
    let of = |version: &str| {
        Ok(Installed {
            name: "tesseract",
            version: version.to_owned(),
        })
    };
    // Whoever asks for the program alone is told of no data, and none has to be there.
    assert_eq!(engine.installed().await, of("5.5.1"));
    assert_eq!(
        engine.installed_with(english(&engine)).await,
        of("5.5.1+eng-b6234d2e")
    );
    assert_eq!(
        engine.installed_with(data(&engine, "ja-JP")).await,
        of("5.5.1+jpn-deb538b5+jpn_vert-e2e2e03a")
    );
}

#[tokio::test]
async fn an_image_is_read_with_the_data_of_its_language() {
    let stand_in = StandIn::new("told").await;
    let engine = stand_in.engine(&format!("{TAKES_ALL}\necho \"$*\" >&2\nexit 3"));
    for (tag, told) in [
        ("en-US", "-l eng tsv"),
        ("de-CH", "-l deu tsv"),
        ("nb", "-l nor tsv"),
        ("ja", "-l jpn+jpn_vert tsv"),
        ("zh", "-l chi_sim+chi_sim_vert tsv"),
        ("zh-TW", "-l chi_tra+chi_tra_vert tsv"),
    ] {
        let why = failure(engine.read(image(), data(&engine, tag), &ample()).await);
        assert!(why.ends_with(told), "{tag}: {why}");
    }
}

#[tokio::test]
async fn a_program_that_does_not_say_its_version_or_where_its_data_is_fails() {
    let stand_in = StandIn::new("unversioned").await;
    let listed = listing(&stand_in);
    let with_english = async |version: &str, listed: &str| {
        let program = installed(&stand_in, version, listed, &[("eng", "english")]);
        let engine = TesseractEngine::running(program, Arc::new(Semaphore::new(1)));
        failure(engine.installed_with(english(&engine)).await)
    };
    for (version, listed, said) in [
        (
            "Tesseract Open Source OCR Engine",
            listed.as_str(),
            "--version` did not begin",
        ),
        ("tesseract ", listed.as_str(), "--version` did not begin"),
        ("tesseract 5.5.1", "eng", "--list-langs` did not begin"),
        (
            "tesseract 5.5.1",
            "List of available languages in \"\" (1):",
            "--list-langs` did not begin",
        ),
    ] {
        let why = with_english(version, listed).await;
        assert!(why.contains(said), "{version} {listed}: {why}");
    }
    // The data is not where the program says it is.
    let nowhere = "List of available languages in \"/nowhere/\" (1):";
    let why = with_english("tesseract 5.5.1", nowhere).await;
    assert!(
        why.contains("/nowhere/eng.traineddata does not read"),
        "{why}"
    );
}

/// Whatever an image has the program do, the service that runs it goes on,
/// with the images that wait behind that one.
#[tokio::test]
async fn a_run_that_ends_badly_ends_itself_alone() {
    let stand_in = StandIn::new("ends-badly").await;
    // One script, written before any run begins: its first argument is what it does.
    let tesseract = program(
        stand_in.installed("eval \"$1\""),
        Arc::new(Semaphore::new(1)),
    );
    // The others have their whole time, so that none ends for it on a slow machine.
    let mut hurried = tesseract.clone();
    hurried.limits.time = Duration::from_secs(2);
    let itself = std::process::id();
    let time = ample();
    let does =
        async |what: &str| printed(&tesseract, &[what], b"an image".to_vec(), &ample()).await;
    let doubled = "x=0123456789abcdef; x=$x$x$x$x; x=$x$x$x$x; x=$x$x$x$x; x=$x$x$x$x";
    let prints = format!("{doubled}; while :; do echo $x; done");
    let (crashed, endless, hungry, loud, behind) = tokio::join!(
        // The system ends it with a signal: a file it writes is larger than it may be. It could send itself none.
        does("ulimit -f 0; echo more > large"),
        printed(
            &hurried,
            &["while :; do :; done"],
            b"an image".to_vec(),
            &time
        ),
        does("x=0123456789abcdef; while :; do x=$x$x; done"),
        does(&prints),
        does("echo behind"),
    );
    assert_eq!(behind, Ok("behind\n".to_owned()));
    let crashed = failure(crashed);
    assert!(
        crashed.starts_with("`tesseract ulimit -f 0; echo more > large` exited with signal: 25"),
        "{crashed}"
    );
    let endless = failure(endless);
    assert!(
        endless.ends_with("was not done in 2 seconds, and was ended"),
        "{endless}"
    );
    let hungry = failure(hungry);
    assert!(
        hungry.contains("` exited with ") && !hungry.contains("signal: 9"),
        "{hungry}"
    );
    let loud = failure(loud);
    assert!(loud.ends_with("printed more than 33554432 bytes"), "{loud}");
    assert_eq!(std::process::id(), itself);
}
