//! The Worker's OCR engine: an image read by the `tesseract` program, which
//! is run once for each image. Each run is held to a time, a memory and an
//! output (`xynolog-bounded-program`). It is told nothing of the Worker's
//! environment, but to work on one thread, and reads the language data
//! installed with it.
//!
//! **How it is asked.** `tesseract stdin stdout --oem 1 --psm 3 -c
//! textord_tabfind_vertical_text_ratio=0.9 -c tessedit_create_txt=1 -l eng
//! tsv`, with the image as a PNG on its standard input: the data of the
//! image's language, here English, the neural engine alone (`--oem 1`), and
//! the layout of the page found by the program itself (`--psm 3`). The engine
//! is named because the program's own choice follows the data it finds: given
//! data that holds its older engine as well, it runs the two together, and
//! reads other words out of the same pixels.
//!
//! **Which data it reads with** is what `languages.json` states of the
//! language, in the order it states it: `-l jpn+jpn_vert` for Japanese, whose
//! lines can run down the page. Chinese in traditional characters has data of
//! its own. A language that file has not is read with none.
//!
//! The first setting is of the layout. A page on which more than that part of
//! the lines look as if they run down it is read as one whose lines do. The
//! program's own part is a half, which an ordinary page of Korean can pass.
//! The second has it print a text after the table.
//!
//! **What it prints.** A table, with a tab between two columns and a line feed
//! after each row (TSV). The first row names the columns: `level`,
//! `page_num`, `block_num`, `par_num`, `line_num`, `word_num`, `left`, `top`,
//! `width`, `height`, `conf`, `text`. Then a row for the page (level 1), and
//! for each block (2), paragraph (3), line (4) and word (5) the program found,
//! each before the rows of what is in it. `left`, `top`, `width` and `height`
//! are a box in the image's pixels, from its top left corner. `conf` is how
//! sure the program was of a word, from 0 to 100, and -1 on every other row.
//! `text` is a word's text, and is empty on every other row.
//!
//! After the table comes the text of the image: the same words in the same
//! order, with a space between two where the image has one, and a line feed at
//! the end of a line. It has no tab in it.
//!
//! **What is read of it.** Each line's row gives a line and its box, and each
//! word's row a word of its line. A paragraph is the lines that share a page,
//! a block and a paragraph number, in the order printed. Every word the
//! program printed is handed over, one of blank text too: which words count is
//! not the engine's to say. The table says nothing of spaces, so each word is
//! found again in the text, right after the one before it, and is after a
//! space where white space is between the two. An image with nothing legible in
//! it prints the page's row alone and no text, and is read as nothing.
//!
//! **What fails.** A program that is not installed could not be started. One
//! that exits with a failure, that is not done in [`READER_TIMEOUT`], or
//! that prints anything other than that table and its words' text ended before
//! its answer was whole, and what is said of that names the program and says
//! what it printed. One that asks for more than [`LARGEST_MEMORY`] exits with a
//! failure. What the program says on its standard error is not a failure by
//! itself: it warns there of an image that states no resolution, as these do
//! not. A caller who stops waiting for an image ends the program reading it.
//!
//! **Its version** is the first line `tesseract --version` prints, less the
//! program's name. With the data of a language it is that and, for each file
//! of the data, its name and the first eight characters of its SHA-256:
//! `5.5.1+eng-7d4322bd`. `jpn` is the file `jpn.traineddata` in the directory
//! `tesseract --list-langs` names in the first line it prints (`List of
//! available languages in "..." (2):`). The program is asked each once, and a
//! file is read for its digest once.

#![forbid(unsafe_code)]

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{OnceCell, Semaphore};
use xynolog::timing::READER_TIMEOUT;
use xynolog_bounded_program::{Asked, Input, Limits, Program};
use xynolog_pdf_text::language::Language;
use xynolog_pdf_text::ocr_engine::{OcrEngine, OcrLine, OcrParagraph, OcrRead, OcrWord, Rect};
use xynolog_pdf_text::pdf_reader::Pixels;
use xynolog_pdf_text::png::png;
use xynolog_pdf_text::program::{DocumentTime, Installed, ProgramFailed};

/// The program, as it is named in what fails.
const PROGRAM: &str = "tesseract";

/// Which data each language is read with, by the language's code: see its own
/// `$comment`.
const LANGUAGES: &str = include_str!("../languages.json");

/// What `languages.json` calls Chinese in traditional characters.
const TRADITIONAL_CHINESE: &str = "zh-Hant";

/// What the program is run with to read one image in the language of `data`: see
/// the crate's documentation.
fn read_with(data: &str) -> [&str; 13] {
    [
        "stdin",
        "stdout",
        "--oem",
        "1",
        "--psm",
        "3",
        "-c",
        "textord_tabfind_vertical_text_ratio=0.9",
        "-c",
        "tessedit_create_txt=1",
        "-l",
        data,
        "tsv",
    ]
}

/// The first row of the table the program prints.
const COLUMNS: [&str; 12] = [
    "level",
    "page_num",
    "block_num",
    "par_num",
    "line_num",
    "word_num",
    "left",
    "top",
    "width",
    "height",
    "conf",
    "text",
];

/// The levels of the table's rows.
const PAGE: i64 = 1;
const BLOCK: i64 = 2;
const PARAGRAPH: i64 = 3;
const LINE: i64 = 4;
const WORD: i64 = 5;

/// What the first line `tesseract --list-langs` prints begins and ends with,
/// around the directory of the language data and how many languages it holds.
const LISTED: (&str, &str) = ("List of available languages in \"", "):");

/// The memory one run of the program may name, in bytes. The largest image
/// that is decoded is read in it (`tests/engine.rs`).
pub const LARGEST_MEMORY: u64 = 1536 * 1024 * 1024;

/// The most the program may print of an image, in bytes: a row for each of
/// some half a million words, and their text.
const LARGEST_ANSWER: u64 = 32 * 1024 * 1024;

/// How many characters of what the program printed a failure quotes.
const QUOTED: usize = 400;

/// The numbers of a line's page, block and paragraph, and its own.
type LineKey = (i64, i64, i64, i64);

/// The data that the images in one language are read with.
pub struct LanguageData {
    /// The names of its files, in the order the program is told them.
    names: Vec<String>,
    /// Each of its files, by its name and the start of its SHA-256, once it was
    /// asked for.
    stamp: OnceCell<String>,
}

impl LanguageData {
    /// The names of its files, as the program is told them.
    fn named(&self) -> String {
        self.names.join("+")
    }
}

/// What `languages.json` states of each language, by what it calls it.
fn languages() -> HashMap<String, LanguageData> {
    let mut pin: Value = serde_json::from_str(LANGUAGES).expect("languages.json is JSON");
    let stated: HashMap<String, Vec<String>> = serde_json::from_value(pin["languages"].take())
        .expect("languages.json names each language's data");
    let data = |(language, names)| {
        let stamp = OnceCell::new();
        (language, LanguageData { names, stamp })
    };
    stated.into_iter().map(data).collect()
}

/// Reads images with the `tesseract` program. See the crate's documentation.
pub struct TesseractEngine {
    program: Program,
    languages: HashMap<String, LanguageData>,
    /// The number of the program's version.
    number: OnceCell<String>,
    /// The directory of the language data.
    directory: OnceCell<PathBuf>,
}

impl TesseractEngine {
    /// An engine that runs the `tesseract` program at `path`, its whole path,
    /// each time once it has one of `turns`.
    pub fn running(path: PathBuf, turns: Arc<Semaphore>) -> TesseractEngine {
        TesseractEngine {
            program: program(path, turns),
            languages: languages(),
            number: OnceCell::new(),
            directory: OnceCell::new(),
        }
    }
}

/// Has the program work on one thread. It would start four, which wait for one
/// another without giving their processors up: with fewer processors than four,
/// or other work on them, that takes longer than one thread does, for the same
/// words.
const ON_ONE_THREAD: (&str, &str) = ("OMP_THREAD_LIMIT", "1");

/// The program at `path`, and what each run of it may use.
fn program(path: PathBuf, turns: Arc<Semaphore>) -> Program {
    Program {
        path,
        variables: vec![ON_ONE_THREAD],
        limits: Limits {
            time: READER_TIMEOUT,
            memory: LARGEST_MEMORY,
            output: LARGEST_ANSWER,
        },
        locked_down: true,
        turns,
    }
}

impl OcrEngine for TesseractEngine {
    type Data = LanguageData;

    fn name(&self) -> &'static str {
        PROGRAM
    }

    fn data_for(&self, language: Language) -> Option<&LanguageData> {
        self.languages.get(if language.is_traditional_chinese() {
            TRADITIONAL_CHINESE
        } else {
            language.code()
        })
    }

    async fn installed(&self) -> Result<Installed, ProgramFailed> {
        let number = self.number.get_or_try_init(|| number(&self.program));
        Ok(Installed {
            name: PROGRAM,
            version: number.await?.clone(),
        })
    }

    async fn installed_with(&self, data: &LanguageData) -> Result<Installed, ProgramFailed> {
        let Installed { name, version } = self.installed().await?;
        let directory = self.directory.get_or_try_init(|| directory(&self.program));
        let directory = directory.await?;
        let stamp = data.stamp.get_or_try_init(|| stamp(directory, &data.names));
        Ok(Installed {
            name,
            version: format!("{version}+{}", stamp.await?),
        })
    }

    fn longest_run(&self) -> Duration {
        READER_TIMEOUT
    }

    async fn read(
        &self,
        image: Pixels,
        data: &LanguageData,
        time: &DocumentTime,
    ) -> Result<OcrRead, ProgramFailed> {
        // Deflating an image is work for a processor, and is done off the
        // task's thread.
        let encoded = tokio::task::spawn_blocking(move || png(&image))
            .await
            .expect("deflating an image does not panic");
        let data = data.named();
        read(&printed(&self.program, &read_with(&data), encoded, time).await?)
    }
}

/// What the program prints on its standard output, run with `asked` and with
/// `given` on its standard input, in what is left of `time`.
///
/// Fails where the program is not installed, where it exits with a failure,
/// with what it said on its standard error, where it is ended for what it
/// used, and where what it printed is no text.
async fn printed(
    program: &Program,
    asked: &[&str],
    given: Vec<u8>,
    time: &DocumentTime,
) -> Result<String, ProgramFailed> {
    let turn = program.turn().await;
    let run = turn.answer(Asked {
        arguments: asked,
        input: Input::Bytes(given),
        ..Asked::default()
    });
    let output = time.spent_on(run).await?.map_err(|unanswered| {
        let why = program.told(asked, &unanswered);
        if unanswered.is_unstarted() {
            ProgramFailed::Unstarted(why)
        } else {
            ProgramFailed::Ended(why)
        }
    })?;
    String::from_utf8(output).map_err(|undecoded| {
        ProgramFailed::Ended(format!(
            "{} printed what is no text: {}",
            program.named(asked),
            undecoded.utf8_error()
        ))
    })
}

/// The failure of a program that printed something other than the table of
/// what it read, and its text.
fn unreadable(why: &str, printed: &str) -> ProgramFailed {
    let quoted: String = printed.chars().take(QUOTED).collect();
    ProgramFailed::Ended(format!(
        "the `{PROGRAM}` program printed what is no TSV of what it read, and its text ({why}): {quoted:?}"
    ))
}

/// The rows of the table at the start of what the program printed, and the
/// text after them. Every row has a tab in it and a line feed after it.
fn parted(printed: &str) -> (Vec<&str>, &str) {
    let mut rows = Vec::new();
    let mut rest = printed;
    while let Some((row, after)) = rest.split_once('\n')
        && row.contains('\t')
    {
        rows.push(row);
        rest = after;
    }
    (rows, rest)
}

/// A box of the table, from its left and top edges and its size.
fn rect(left: i64, top: i64, width: i64, height: i64) -> Rect {
    Rect {
        x0: left as f64,
        y0: top as f64,
        x1: (left + width) as f64,
        y1: (top + height) as f64,
    }
}

/// What the program read of one image, from the table and the text it
/// printed. Anything else fails.
fn read(printed: &str) -> Result<OcrRead, ProgramFailed> {
    let (rows, mut unread) = parted(printed);
    let Some((_, body)) = rows
        .split_first()
        .filter(|(columns, _)| **columns == COLUMNS.join("\t"))
    else {
        return Err(unreadable(
            "its first row does not name the columns",
            printed,
        ));
    };
    let mut lines: HashMap<LineKey, (Rect, Vec<OcrWord>)> = HashMap::new();
    // Each paragraph, in the order printed, with its lines in the order
    // printed.
    let mut paragraphs: Vec<((i64, i64, i64), Vec<LineKey>)> = Vec::new();
    for row in body {
        let cells: Vec<&str> = row.split('\t').collect();
        if cells.len() != COLUMNS.len() {
            return Err(unreadable(
                &format!("the row {row:?} has {} columns", cells.len()),
                printed,
            ));
        }
        let numbers: Result<Vec<i64>, _> = cells[..10].iter().map(|cell| cell.parse()).collect();
        let (Ok(numbers), Ok(confidence)) = (numbers, cells[10].parse::<f64>()) else {
            return Err(unreadable(
                &format!("the row {row:?} has something else where a number belongs"),
                printed,
            ));
        };
        let [
            level,
            page,
            block,
            paragraph,
            line,
            _,
            left,
            top,
            width,
            height,
        ] = numbers[..]
        else {
            unreachable!("ten cells were parsed");
        };
        let key = (page, block, paragraph, line);
        match level {
            LINE => {
                if lines.contains_key(&key) {
                    return Err(unreadable(
                        &format!("the row {row:?} is the second of its line"),
                        printed,
                    ));
                }
                lines.insert(key, (rect(left, top, width, height), Vec::new()));
                let of = (page, block, paragraph);
                match paragraphs.iter_mut().find(|(stated, _)| *stated == of) {
                    Some((_, keys)) => keys.push(key),
                    None => paragraphs.push((of, vec![key])),
                }
            }
            WORD => {
                let Some((_, words)) = lines.get_mut(&key) else {
                    return Err(unreadable(
                        &format!("the word of the row {row:?} has no line before it"),
                        printed,
                    ));
                };
                let text = cells[11];
                let ahead = unread.trim_start();
                let after_space = ahead.len() < unread.len();
                unread = ahead.strip_prefix(text.trim()).ok_or_else(|| {
                    unreadable(
                        &format!("the word of the row {row:?} is not next in the text"),
                        printed,
                    )
                })?;
                words.push(OcrWord {
                    text: text.to_owned(),
                    confidence,
                    rect: rect(left, top, width, height),
                    after_space,
                });
            }
            PAGE | BLOCK | PARAGRAPH => {}
            _ => {
                return Err(unreadable(
                    &format!("the row {row:?} is of no level the program has"),
                    printed,
                ));
            }
        }
    }
    if !unread.trim().is_empty() {
        return Err(unreadable(
            "its text has more in it than the table's words",
            printed,
        ));
    }
    Ok(OcrRead {
        paragraphs: paragraphs
            .into_iter()
            .map(|(_, keys)| OcrParagraph {
                lines: keys
                    .into_iter()
                    .map(|key| {
                        let (rect, words) = lines.remove(&key).expect("every key is a line's");
                        OcrLine { rect, words }
                    })
                    .collect(),
            })
            .collect(),
    })
}

/// What a program printed before its first line feed: all of it, where it
/// printed none.
fn first_line(printed: &str) -> &str {
    printed.split_once('\n').map_or(printed, |(first, _)| first)
}

/// What the program prints of itself, asked by `asked`. It is asked of no
/// document, and has no document's time.
async fn said(program: &Program, asked: &str) -> Result<String, ProgramFailed> {
    let time = DocumentTime::of(READER_TIMEOUT);
    printed(program, &[asked], Vec::new(), &time).await
}

/// The number of the version of the program that is installed.
async fn number(program: &Program) -> Result<String, ProgramFailed> {
    let printed = said(program, "--version").await?;
    let named = first_line(&printed);
    match named.split_once(' ') {
        Some((PROGRAM, number)) if !number.is_empty() => Ok(number.to_owned()),
        _ => Err(ProgramFailed::Ended(format!(
            "`{PROGRAM} --version` did not begin with the program's name and its version: {named:?}"
        ))),
    }
}

/// The directory of the program's language data.
async fn directory(program: &Program) -> Result<PathBuf, ProgramFailed> {
    let printed = said(program, "--list-langs").await?;
    let listed = first_line(&printed);
    listed
        .strip_prefix(LISTED.0)
        .and_then(|rest| rest.strip_suffix(LISTED.1))
        .and_then(|rest| rest.rsplit_once("\" ("))
        .filter(|(directory, count)| {
            !directory.is_empty()
                && !count.is_empty()
                && count.bytes().all(|byte| byte.is_ascii_digit())
        })
        .map(|(directory, _)| PathBuf::from(directory))
        .ok_or_else(|| {
            ProgramFailed::Ended(format!(
                "`{PROGRAM} --list-langs` did not begin by naming the directory of its language data: {listed:?}"
            ))
        })
}

/// The data of these `names` that is in `directory`, each by its name and the
/// first eight characters of its SHA-256.
async fn stamp(directory: &Path, names: &[String]) -> Result<String, ProgramFailed> {
    let mut stamped = Vec::new();
    for name in names {
        let file = directory.join(format!("{name}.traineddata"));
        // Hashing the data is reading a file of some megabytes, and is done off
        // the task's thread.
        let digest = tokio::task::spawn_blocking(move || sha256(&file))
            .await
            .expect("hashing the language data does not panic")?;
        stamped.push(format!("{name}-{}", &digest[..8]));
    }
    Ok(stamped.join("+"))
}

fn sha256(data: &Path) -> Result<String, ProgramFailed> {
    let content = std::fs::read(data).map_err(|error| {
        ProgramFailed::Ended(format!(
            "the `{PROGRAM}` program's language data {} does not read: {error}",
            data.display()
        ))
    })?;
    Ok(Sha256::digest(content)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

#[cfg(test)]
mod tests;
