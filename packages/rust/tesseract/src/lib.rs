//! The Smelter's OCR engine: an image read by the `tesseract` program, which
//! is run once for each image. Each run is held to a time, a memory and an
//! output (`xynolog-bounded-program`). It is told nothing of the Smelter's
//! environment, and reads the language data installed with it.
//!
//! **How it is asked.** `tesseract stdin stdout --oem 1 --psm 3 -l eng tsv`,
//! with the image as a PNG on its standard input: the English data, the
//! neural engine alone (`--oem 1`), and the layout of the page found by the
//! program itself (`--psm 3`). The engine is named because the program's own
//! choice follows the data it finds: given data that holds its older engine
//! as well, it runs the two together, and reads other words out of the same
//! pixels.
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
//! **What is read of it.** Each line's row gives a line and its box, and each
//! word's row a word of its line. A paragraph is the lines that share a page,
//! a block and a paragraph number, in the order printed. Every word the
//! program printed is handed over, one of blank text too: which words count is
//! not the engine's to say. An image with nothing legible in it prints the
//! page's row alone, and is read as nothing.
//!
//! **What fails.** A program that is not installed, that exits with a failure,
//! that is not done in [`PAGE_READ_TIMEOUT`], or that prints anything other
//! than that table is `OcrFailed`, which names the program and says what it
//! printed. One that asks for more than [`LARGEST_MEMORY`] exits with a
//! failure. What the program says on its standard error is not a failure by
//! itself: it warns there of an image that states no resolution, as these do
//! not. A caller who stops waiting for an image ends the program reading it.
//!
//! **The stamp** is the program's version, which is the first line
//! `tesseract --version` prints, less the program's name, and the first eight
//! characters of the SHA-256 of the English data it reads. The data is the
//! file `eng.traineddata` in the directory `tesseract --list-langs` names in
//! the first line it prints (`List of available languages in "..." (2):`). It
//! is measured when an engine is made.

#![forbid(unsafe_code)]

use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use xynolog_bounded_program::{Asked, Limits, Program, Unanswered};
use xynolog_pdf_text::PAGE_READ_TIMEOUT;
use xynolog_pdf_text::ocr_engine::{
    OcrEngine, OcrFailed, OcrLine, OcrParagraph, OcrRead, OcrWord, Rect,
};
use xynolog_pdf_text::pdf_reader::Pixels;
use xynolog_pdf_text::png::png;

/// The program, as it is named in what fails.
const PROGRAM: &str = "tesseract";
const LANGUAGE: &str = "eng";

/// What the program is run with to read one image: see the crate's
/// documentation.
const READ: [&str; 9] = [
    "stdin", "stdout", "--oem", "1", "--psm", "3", "-l", LANGUAGE, "tsv",
];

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

/// The largest table the program may print, in bytes: a row for each of half a
/// million words.
const LARGEST_TABLE: u64 = 32 * 1024 * 1024;

/// How many characters of what the program printed a failure quotes.
const QUOTED: usize = 400;

/// The numbers of a line's page, block and paragraph, and its own.
type LineKey = (i64, i64, i64, i64);

/// Reads images with the `tesseract` program. See the crate's documentation.
pub struct TesseractEngine {
    program: Program,
    stamp: String,
}

impl TesseractEngine {
    /// An engine that runs the `tesseract` program at `path`, its whole path,
    /// with its stamp measured from it.
    pub async fn running(path: PathBuf) -> Result<TesseractEngine, OcrFailed> {
        let program = program(path);
        let stamp = measured(&program).await?;
        Ok(TesseractEngine { program, stamp })
    }
}

/// The program at `path`, and what each run of it may use.
fn program(path: PathBuf) -> Program {
    Program {
        path,
        variables: Vec::new(),
        limits: Limits {
            time: PAGE_READ_TIMEOUT,
            memory: LARGEST_MEMORY,
            output: LARGEST_TABLE,
        },
    }
}

impl OcrEngine for TesseractEngine {
    fn stamp(&self) -> &str {
        &self.stamp
    }

    async fn read(&self, images: &[Pixels]) -> Result<Vec<OcrRead>, OcrFailed> {
        let mut reads = Vec::with_capacity(images.len());
        for image in images {
            // Deflating an image is work for a processor, and is done off the
            // task's thread.
            let image = image.clone();
            let encoded = tokio::task::spawn_blocking(move || png(&image))
                .await
                .expect("deflating an image does not panic");
            reads.push(read(&printed(&self.program, &READ, encoded).await?)?);
        }
        Ok(reads)
    }
}

/// How a run of the program is named in what fails.
fn run_of(asked: &[&str]) -> String {
    format!("`{PROGRAM} {}`", asked.join(" "))
}

/// What the program prints on its standard output, run with `asked` and with
/// `given` on its standard input.
///
/// Fails where the program is not installed, where it exits with a failure,
/// with what it said on its standard error, where it is ended for what it
/// used, and where what it printed is no text.
async fn printed(program: &Program, asked: &[&str], given: Vec<u8>) -> Result<String, OcrFailed> {
    let ran = program
        .answer(Asked {
            arguments: asked,
            input: given,
            ..Asked::default()
        })
        .await;
    let run = run_of(asked);
    let output = ran.map_err(|unanswered| {
        OcrFailed(match unanswered {
            Unanswered::Failed { status, said } => {
                let code = status
                    .code()
                    .map_or_else(|| status.to_string(), |code| code.to_string());
                let said = String::from_utf8_lossy(&said);
                format!("{run} exited with {code}: {}", said.trim())
            }
            Unanswered::OutOfTime => format!(
                "{run} was not done in {} seconds, and was ended",
                PAGE_READ_TIMEOUT.as_secs()
            ),
            Unanswered::TooMuchOutput => {
                format!("{run} printed more than {LARGEST_TABLE} bytes")
            }
            Unanswered::NotStarted(error) if error.kind() == ErrorKind::NotFound => format!(
                "the `{PROGRAM}` program is not installed: {} was not found",
                program.path.display()
            ),
            Unanswered::NotStarted(error) => {
                format!("the `{PROGRAM}` program did not start: {error}")
            }
            Unanswered::NoDirectory(error) => {
                format!("{run} was given no directory of its own: {error}")
            }
            Unanswered::Lost(error) => format!("{run} was not followed to its end: {error}"),
        })
    })?;
    String::from_utf8(output).map_err(|undecoded| {
        OcrFailed(format!(
            "{run} printed what is no text: {}",
            undecoded.utf8_error()
        ))
    })
}

/// The failure of a program that printed something other than the table of
/// what it read.
fn no_table(why: &str, printed: &str) -> OcrFailed {
    let quoted: String = printed.chars().take(QUOTED).collect();
    OcrFailed(format!(
        "the `{PROGRAM}` program printed what is no TSV of what it read ({why}): {quoted:?}"
    ))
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

/// What the program read of one image, from the table it printed. Anything
/// that is no such table fails.
fn read(printed: &str) -> Result<OcrRead, OcrFailed> {
    let rows: Vec<&str> = printed.split('\n').collect();
    if rows[0] != COLUMNS.join("\t") {
        return Err(no_table("its first row does not name the columns", printed));
    }
    let [_, body @ .., last] = rows.as_slice() else {
        return Err(no_table("its last row has no end", printed));
    };
    if !last.is_empty() {
        return Err(no_table("its last row has no end", printed));
    }
    let mut lines: HashMap<LineKey, (Rect, Vec<OcrWord>)> = HashMap::new();
    // Each paragraph, in the order printed, with its lines in the order
    // printed.
    let mut paragraphs: Vec<((i64, i64, i64), Vec<LineKey>)> = Vec::new();
    for row in body {
        let cells: Vec<&str> = row.split('\t').collect();
        if cells.len() != COLUMNS.len() {
            return Err(no_table(
                &format!("the row {row:?} has {} columns", cells.len()),
                printed,
            ));
        }
        let numbers: Result<Vec<i64>, _> = cells[..10].iter().map(|cell| cell.parse()).collect();
        let (Ok(numbers), Ok(confidence)) = (numbers, cells[10].parse::<f64>()) else {
            return Err(no_table(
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
                    return Err(no_table(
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
                    return Err(no_table(
                        &format!("the word of the row {row:?} has no line before it"),
                        printed,
                    ));
                };
                words.push(OcrWord {
                    text: cells[11].to_owned(),
                    confidence,
                    rect: rect(left, top, width, height),
                });
            }
            PAGE | BLOCK | PARAGRAPH => {}
            _ => {
                return Err(no_table(
                    &format!("the row {row:?} is of no level the program has"),
                    printed,
                ));
            }
        }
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

/// The stamp, from the program that is installed and the data it reads.
async fn measured(program: &Program) -> Result<String, OcrFailed> {
    let printed_version = printed(program, &["--version"], Vec::new()).await?;
    let version = first_line(&printed_version);
    let number = match version.split_once(' ') {
        Some((PROGRAM, number)) if !number.is_empty() => number,
        _ => {
            return Err(OcrFailed(format!(
                "`{PROGRAM} --version` did not begin with the program's name and its version: {version:?}"
            )));
        }
    };
    let printed_languages = printed(program, &["--list-langs"], Vec::new()).await?;
    let listed = first_line(&printed_languages);
    let data = listed
        .strip_prefix(LISTED.0)
        .and_then(|rest| rest.strip_suffix(LISTED.1))
        .and_then(|rest| rest.rsplit_once("\" ("))
        .filter(|(directory, count)| {
            !directory.is_empty()
                && !count.is_empty()
                && count.bytes().all(|byte| byte.is_ascii_digit())
        })
        .map(|(directory, _)| Path::new(directory).join(format!("{LANGUAGE}.traineddata")))
        .ok_or_else(|| {
            OcrFailed(format!(
                "`{PROGRAM} --list-langs` did not begin by naming the directory of its language data: {listed:?}"
            ))
        })?;
    // Hashing the data is reading a file of some twenty megabytes, and is done
    // off the task's thread.
    let digest = tokio::task::spawn_blocking(move || sha256(&data))
        .await
        .expect("hashing the language data does not panic")?;
    Ok(format!("{PROGRAM}-{number}+{LANGUAGE}-{}", &digest[..8]))
}

fn sha256(data: &Path) -> Result<String, OcrFailed> {
    let content = std::fs::read(data).map_err(|error| {
        OcrFailed(format!(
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
