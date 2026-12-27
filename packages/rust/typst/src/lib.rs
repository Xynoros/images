//! Typst source compiled to a PDF by the `typst` program. For a PDF the
//! model writes Typst source, and not Markdown converted to it, and this
//! crate turns the source into the PDF's bytes.
//!
//! **How it is asked.** `typst compile --creation-timestamp <time> doc.typ -`,
//! the time always [`PINNED_CREATION_TIMESTAMP`], in a run of its own
//! (`xynolog-bounded-program`) whose directory holds the source as it was
//! given. The compiler prints the PDF. It names the source `doc.typ` in what
//! it says, and no path of the Worker's.
//!
//! **A source the compiler refuses** is an answer and no failure:
//! [`Refused`], with what the compiler said. Typst's diagnostics name the
//! line and the column and point at the fault, and they are what the model
//! is handed to repair its source by.
//!
//! **What a source is held to.** It is a model's, written from whatever the
//! model read, and Typst is a language with loops. So each run of the
//! compiler has [`PDF_COMPILE_TIMEOUT`], after which it is ended and the
//! source is as one refused: a source of 64000 tokens of prose compiles in
//! under a fifth of a second, so one that reaches it is at fault, and is not
//! only long. One that has the compiler ask for more than [`LARGEST_MEMORY`]
//! is refused too, in what the compiler said as it ended. And a source
//! reaches nothing but itself: the compiler reads no file outside the
//! source's directory, is told nothing of the Worker's environment, and is
//! given a proxy that refuses every fetch of a package.
//!
//! **What fails.** A compiler that can't be run, and one that exits well and
//! prints no PDF, more than [`LARGEST_PDF`], or anything other than what it
//! was asked, is [`CompilerFailed`]: the source is not at fault, and no
//! repair of it would help. A caller who stops waiting for a compile ends the
//! program making it.
//!
//! **Where a cited claim ended.** A PDF that cites is compiled with the end
//! of each claim marked, and the compiler is then asked where each mark
//! landed: `typst eval 'query(<xynolog-citation>).map(it => it.value)' --in
//! doc.typ --format json --creation-timestamp <time>`. The Worker wrote the
//! claim, so the compiler can say where it is, and nothing need search the
//! PDF's text for it. The asking is of the source that was compiled, with the
//! same time, so the PDF and the points are of one layout: a mark nudges the
//! letters beside it by a fraction of a point, and a point from any other
//! compile would be off.

#![forbid(unsafe_code)]

use serde::Deserialize;
use std::fmt;
use std::io::ErrorKind;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::ExitStatus;
use std::sync::Arc;
use tokio::sync::Semaphore;
use xynolog::service_texts::worker_messages_said_compile_timed_out;
use xynolog::text_offsets::Offsets;
use xynolog::timing::PDF_COMPILE_TIMEOUT;
use xynolog_bounded_program::{Asked, Limits, Program, Unanswered};

/// The program, as it is named in what fails.
const PROGRAM: &str = "typst";

/// The creation time every compile states, in seconds since the start of
/// 1970.
///
/// Left to the clock, two compiles of one source differ in their bytes. The
/// content's checksum then moves, and the document is embedded again though
/// nothing in it changed. Which instant this is does not matter. That it is
/// always the same one does.
pub const PINNED_CREATION_TIMESTAMP: i64 = 1_700_000_000;

/// The proxy the compiler is told to fetch packages through. No program can
/// listen there, so every fetch is refused at once. The compiler fetches a
/// package a source names from packages.typst.org, and has no option not to.
const CLOSED_PROXY: &str = "http://127.0.0.1:0";

/// The memory one run of the compiler may name, in bytes. A source of 256
/// kilobytes, some 64000 tokens of prose, compiles in an eighth of it.
pub const LARGEST_MEMORY: u64 = 1024 * 1024 * 1024;

/// The largest PDF the compiler may print, in bytes. It is over what the
/// Worker lets a generation weigh, which is the Worker's to refuse, in its
/// own words.
pub const LARGEST_PDF: u64 = 256 * 1024 * 1024;

/// The source, as it is named in the directory it is compiled in and in what
/// the compiler says of it.
const SOURCE: &str = "doc.typ";

/// The label every mark carries, and the one the compiler is asked about.
const LABEL: &str = "xynolog-citation";

/// How many characters of what the compiler printed a failure quotes.
const QUOTED: usize = 400;

/// A source the compiler refused, by what the compiler said: its standard
/// error as it said it, or where it said nothing there, the status it exited
/// with. Of a source still compiling after [`PDF_COMPILE_TIMEOUT`], it says so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused(pub String);

/// The compiler failed, and not the source: this says how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompilerFailed(pub String);

impl fmt::Display for CompilerFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CompilerFailed {}

/// Where the compiler says a cited claim ended: on which page, and the point
/// on the baseline just after its last character.
///
/// In PDF points, measured as the PDF's text is: from the bottom left corner
/// of the page, `y` growing upward.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Landed {
    /// The page, the first being 1.
    pub page: u64,
    pub x: f64,
    pub y: f64,
}

/// A marked source that compiled.
#[derive(Debug, Clone, PartialEq)]
pub struct LandedCompile {
    pub pdf: Vec<u8>,
    /// One for each end marked, in the order they were given. `None` where
    /// the compiler gave no point a page's text is measured by.
    pub landed: Vec<Option<Landed>>,
}

/// Compiles with the `typst` program. See the crate's documentation.
pub struct TypstCompiler {
    program: Program,
}

impl TypstCompiler {
    /// A compiler that runs the `typst` program at `path`, its whole path, each
    /// time once it has one of `turns`.
    pub fn running(path: PathBuf, turns: Arc<Semaphore>) -> TypstCompiler {
        TypstCompiler {
            program: Program {
                path,
                variables: vec![("HTTPS_PROXY", CLOSED_PROXY)],
                limits: Limits {
                    time: PDF_COMPILE_TIMEOUT,
                    memory: LARGEST_MEMORY,
                    output: LARGEST_PDF,
                },
                locked_down: false,
                turns,
            },
        }
    }

    /// The PDF `source` compiles to, or what the compiler said of a source
    /// it refused.
    pub async fn compile(&self, source: &str) -> Result<Result<Vec<u8>, Refused>, CompilerFailed> {
        let ran = self
            .run(
                source,
                &[
                    "compile",
                    "--creation-timestamp",
                    &PINNED_CREATION_TIMESTAMP.to_string(),
                    SOURCE,
                    "-",
                ],
            )
            .await?;
        match ran {
            Ok(pdf) if pdf.is_empty() => Err(CompilerFailed(format!(
                "`{PROGRAM} compile` exited well and printed no PDF"
            ))),
            answered => Ok(answered),
        }
    }

    /// The PDF `source` compiles to with each of `ends` marked, and where
    /// each mark landed; or what the compiler said, where it refused the
    /// marked source or the asking. An end is an offset of `source`, and so
    /// counts code points. One that is no offset of it panics.
    pub async fn compile_landing(
        &self,
        source: &str,
        ends: &[usize],
    ) -> Result<Result<LandedCompile, Refused>, CompilerFailed> {
        let marked = mark_ends(source, ends);
        let pdf = match self.compile(&marked).await? {
            Ok(pdf) => pdf,
            Err(refused) => return Ok(Err(refused)),
        };
        let asked = self
            .run(
                &marked,
                &[
                    "eval",
                    &format!("query(<{LABEL}>).map(it => it.value)"),
                    "--in",
                    SOURCE,
                    "--format",
                    "json",
                    "--creation-timestamp",
                    &PINNED_CREATION_TIMESTAMP.to_string(),
                ],
            )
            .await?;
        let points = match asked {
            Ok(printed) => points(&printed)?,
            Err(refused) => return Ok(Err(refused)),
        };
        let landed = (0..ends.len())
            .map(|citation| {
                // The compiler names a mark once for each time it laid it out, and the last is the one kept.
                points
                    .iter()
                    .rfind(|point| point.citation == citation)
                    .and_then(Point::turned_over)
            })
            .collect();
        Ok(Ok(LandedCompile { pdf, landed }))
    }

    /// What the program prints on its standard output, asked `arguments`
    /// where `source` is, or what it said where it exited with a failure.
    async fn run(
        &self,
        source: &str,
        arguments: &[&str],
    ) -> Result<Result<Vec<u8>, Refused>, CompilerFailed> {
        let ran = self
            .program
            .answer(Asked {
                arguments,
                files: vec![(SOURCE, source.as_bytes().to_vec())],
                ..Asked::default()
            })
            .await;
        let refused = match ran {
            Ok(printed) => return Ok(Ok(printed)),
            Err(Unanswered::Failed { status, said }) if said.is_empty() => format!(
                "{PROGRAM} exited with status {} and said nothing",
                number_of(status)
            ),
            Err(Unanswered::Failed { said, .. }) => String::from_utf8_lossy(&said).into_owned(),
            Err(Unanswered::OutOfTime) => {
                worker_messages_said_compile_timed_out(&PDF_COMPILE_TIMEOUT.as_secs().to_string())
            }
            Err(Unanswered::TooMuchOutput) => {
                return Err(CompilerFailed(format!(
                    "`{PROGRAM} {}` printed more than {LARGEST_PDF} bytes",
                    arguments[0]
                )));
            }
            Err(Unanswered::NoDirectory(error)) => {
                return Err(CompilerFailed(format!(
                    "the source was not written to a directory of its own in {}: {error}",
                    std::env::temp_dir().display()
                )));
            }
            Err(Unanswered::NotStarted(error)) if error.kind() == ErrorKind::NotFound => {
                return Err(CompilerFailed(format!(
                    "the `{PROGRAM}` program is not installed: {} was not found",
                    self.program.path.display()
                )));
            }
            Err(Unanswered::NotStarted(error)) => {
                return Err(CompilerFailed(format!(
                    "the `{PROGRAM}` program was not run: {error}"
                )));
            }
            Err(Unanswered::Lost(error)) => {
                return Err(CompilerFailed(format!(
                    "the `{PROGRAM}` program was not followed to its end: {error}"
                )));
            }
        };
        Ok(Err(Refused(refused)))
    }
}

/// The status a program exited with; of one that a signal ended, the signal's
/// number, negated.
fn number_of(status: ExitStatus) -> i32 {
    status.code().unwrap_or_else(|| {
        -status
            .signal()
            .expect("a program that exited with no status was ended by a signal")
    })
}

/// The mark of the end numbered `citation`: a point the compiler records
/// where it lays it out, and draws nothing of.
///
/// The point is read in context, where the compiler knows it. The page's
/// height is read with it, since the compiler measures from the top of the
/// page and a PDF's text from the bottom. The `;` closes the mark, so that
/// what follows it in the model's prose is never read as more of it.
fn mark(citation: usize) -> String {
    format!(
        "#context [#metadata((citation: {citation}, page: here().position().page, \
         x: here().position().x.pt(), y: here().position().y.pt(), \
         height: if type(page.height) == length {{ page.height.pt() }} else {{ none }}))<{LABEL}>];"
    )
}

/// `source` with a mark at each of `ends`, the first of them numbered 0.
/// Marks at one end stand in the order of their numbers.
fn mark_ends(source: &str, ends: &[usize]) -> String {
    let offsets = Offsets::of(source);
    let between = |start, end| {
        offsets
            .between(start, end)
            .expect("the end of a claim is an offset of its source")
    };
    let mut numbered: Vec<(usize, usize)> = ends
        .iter()
        .enumerate()
        .map(|(citation, end)| (*end, citation))
        .collect();
    numbered.sort_unstable();
    let mut marked = String::new();
    let mut from = 0;
    for (end, citation) in numbered {
        marked.push_str(between(from, end));
        marked.push_str(&mark(citation));
        from = end;
    }
    marked.push_str(between(from, offsets.len()));
    marked
}

/// A mark's point, as the compiler reports it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Point {
    citation: usize,
    page: u64,
    x: f64,
    y: f64,
    /// The page's height, or `None` where it is `auto`, which is no length.
    /// It is always stated.
    #[serde(deserialize_with = "Option::deserialize")]
    height: Option<f64>,
}

impl Point {
    /// The point measured from the bottom of its page, where the compiler
    /// measured it from the top: `None` where it has no page height to turn
    /// it by.
    fn turned_over(&self) -> Option<Landed> {
        self.height.map(|height| Landed {
            page: self.page,
            x: self.x,
            y: height - self.y,
        })
    }
}

/// The marks' points, from what the compiler printed of them.
fn points(printed: &[u8]) -> Result<Vec<Point>, CompilerFailed> {
    serde_json::from_slice(printed).map_err(|error| {
        let quoted: String = String::from_utf8_lossy(printed)
            .chars()
            .take(QUOTED)
            .collect();
        CompilerFailed(format!(
            "`{PROGRAM} eval` printed what is no list of the marks' points ({error}): {quoted:?}"
        ))
    })
}

/// Words of Typst markup with each escape of an ASCII punctuation character
/// read: the backslash dropped, and the character kept.
///
/// These are the escapes the Worker writes in a name it puts in a PDF's
/// source, and the ones a model writes most. Typst's other escapes, a code
/// point written `\u{…}` and a backslash before white space, which breaks the
/// line, the Worker never writes, and they are left as they are.
pub fn read_escapes(source: &str) -> String {
    let mut read = String::with_capacity(source.len());
    let mut characters = source.chars().peekable();
    while let Some(character) = characters.next() {
        let escaped = match character {
            '\\' => characters.next_if(char::is_ascii_punctuation),
            _ => None,
        };
        read.push(escaped.unwrap_or(character));
    }
    read
}

#[cfg(test)]
mod tests;
