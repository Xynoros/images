//! One run of a program for one document, within bounds.
//!
//! A file somebody else made can crash the program that opens it, or have it
//! run without end. So a service opens no such file itself: it has a program
//! do it, once for each question about a document, and what becomes of that
//! program is an answer here and nothing else. [`Program`] is the program and
//! what each run of it may use. [`Asked`] is one question.
//! [`Program::answer`] is what the program printed, or how the run ended
//! ([`Unanswered`]).
//!
//! What the question means, how its answer is read, and what is made of a run
//! that ended badly are the caller's: nothing here knows of any document.
//!
//! **What a run is given.** A directory of its own, which holds the files the
//! question comes with and is removed however the run ends. Its input, on its
//! standard input. The variables its [`Program`] states, and none of the
//! service's.
//!
//! **What a run is held to.** Its [`Limits`]. A run over its time or its
//! output is ended. The memory a program asks for over its limit is refused
//! it, and most programs end themselves for that. A caller who stops waiting
//! for a run ends it.
//!
//! **How many there are at once.** The runs of a service have its memory
//! between them, whatever program each is of. How many it holds is the
//! service's to know, so it makes that many turns and hands the same ones to
//! each [`Program`]. A run waits for one, in the order they are asked for, and
//! the wait is none of the run's time.
//!
//! Whatever the program started is ended with it, however it ended, and the
//! program is ended with the service, however that ends. The memory is each
//! process's own limit, though: what another process of the run takes, or what
//! is kept in a file that is held in memory, is not counted. So a run is also
//! marked as the first that the system ends where memory runs out.
//!
//! **What a run is kept from.** A program that opens somebody else's file can
//! be taken over by it. One that is [locked down](Program::locked_down) can
//! then read none of the service's keys, reach no network, start no process,
//! and end or slow none. It runs as the service's own user, so the service has
//! to do its part: it [hides from its own user](hide_from_its_user) before
//! anything else, and so does whatever else holds a key. What its user may read
//! or write among the files, such a program may too.
//!
//! The limits and the locks are Linux's to hold. Where a system does not take
//! them the program is not started, which is [`Unanswered::NotStarted`].

#![deny(unsafe_code)]

mod group;
mod limits;
mod lockdown;
mod start;

use std::borrow::Cow;
use std::ffi::OsString;
use std::fs::{DirBuilder, File};
use std::io::{Error, ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Semaphore, SemaphorePermit};
use uuid::Uuid;

pub use lockdown::hide_from_its_user;

/// A program that is run for one document at a time, and what each run of it
/// may use.
#[derive(Debug, Clone)]
pub struct Program {
    /// Where it is, as a whole path: it is looked for nowhere else, and is
    /// told of no path to look on.
    pub path: PathBuf,
    /// Every variable it is told, by name.
    pub variables: Vec<(&'static str, &'static str)>,
    pub limits: Limits,
    /// Whether it is kept from the service's keys, from the network and from
    /// every other process, and starts none of its own. So is every program
    /// that opens a file somebody else made.
    pub locked_down: bool,
    /// As many as the runs that may be under way at once, of this program and
    /// of every other that has the same ones. A run holds one until it has
    /// ended.
    pub turns: Arc<Semaphore>,
}

/// What one run may use.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// From when the program is started to when it has ended.
    pub time: Duration,
    /// Every byte of memory it can name, in bytes: what it holds, its own
    /// code and the libraries it loads included.
    pub memory: u64,
    /// What it prints, in bytes, on its standard output and on its standard
    /// error each. No file it writes is larger either.
    pub output: u64,
}

/// One question about one document.
#[derive(Debug, Default)]
pub struct Asked<'a> {
    pub arguments: &'a [&'a str],
    /// The files in the run's directory when it begins, by name. The program
    /// begins in that directory.
    pub files: Vec<(&'static str, Vec<u8>)>,
    pub input: Input,
}

/// What a program reads on its standard input.
#[derive(Debug, Default)]
pub enum Input {
    #[default]
    Nothing,
    /// A program that ends without having read all of it has said, by how it
    /// ended, all it will.
    Bytes(Vec<u8>),
    /// A file that is open. The program is handed the file itself and no copy
    /// of what is in it, so a large one costs each question nothing. How far a
    /// file has been read is the file's, and one for all who have it: a
    /// program that is handed it after another maps it, or opens it anew.
    File(File),
}

/// Why a run has no answer.
#[derive(Debug)]
pub enum Unanswered {
    /// No directory was made for it, or the question's files were not written
    /// there.
    NoDirectory(Error),
    /// The program was not started: [`ErrorKind::NotFound`] is that there is
    /// none where it is said to be. It is not started either where it cannot
    /// be held to its limits, or locked down.
    NotStarted(Error),
    /// It ended with a failure, by itself or by a signal, having said `said`
    /// on its standard error.
    Failed { status: ExitStatus, said: Vec<u8> },
    /// It had not ended in its time, and was ended.
    OutOfTime,
    /// It printed more than it may, and was ended.
    TooMuchOutput,
    /// It was started, and what it was given or printed was lost on the way.
    /// It was ended.
    Lost(Error),
}

impl Unanswered {
    /// Whether the program never began.
    pub fn is_unstarted(&self) -> bool {
        matches!(self, Unanswered::NoDirectory(_) | Unanswered::NotStarted(_))
    }
}

/// A program's turn to be run, once.
pub struct Turn<'a> {
    program: &'a Program,
    held: SemaphorePermit<'a>,
}

impl Turn<'_> {
    /// What the program prints on its standard output, asked `asked`, where it
    /// ends well.
    pub async fn answer(self, asked: Asked<'_>) -> Result<Vec<u8>, Unanswered> {
        // Let go of last, once the program has ended. Where the caller stops waiting the program has only been told to end by
        // then, and the system may still be taking its memory back as the next one starts.
        let Turn {
            program: this,
            held: _held,
        } = self;
        let mut named = this.path.file_name().unwrap_or_default().to_owned();
        named.push(format!("-{}", Uuid::new_v4()));
        // Let go of after the program, which is dropped first and ended by it.
        let directory = Directory::holding(named, asked.files)
            .await
            .map_err(Unanswered::NoDirectory)?;
        let (stdin, input) = match asked.input {
            Input::Nothing => (Stdio::null(), Vec::new()),
            Input::Bytes(input) => (Stdio::piped(), input),
            Input::File(file) => (file.into(), Vec::new()),
        };
        let mut command = Command::new(&this.path);
        command
            .args(asked.arguments)
            .current_dir(&directory.0)
            .env_clear()
            .envs(this.variables.iter().copied())
            .stdin(stdin)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true);
        limits::on(&mut command, &this.limits);
        start::ends_with_its_starter(&mut command);
        if this.locked_down {
            lockdown::on(&mut command).map_err(Unanswered::NotStarted)?;
        }
        let started = start::start(command).await;
        let (mut program, group, _starter) = started.map_err(Unanswered::NotStarted)?;
        let run = follow(&mut program, input, this.limits.output);
        let ended = match tokio::time::timeout(this.limits.time, run).await {
            Ok(ended) => ended,
            Err(_) => Err(Unanswered::OutOfTime),
        };
        drop(group);
        if ended.is_err() {
            program.kill().await.map_err(Unanswered::Lost)?;
        }
        let Printed {
            status,
            output,
            said,
        } = ended?;
        if status.success() {
            Ok(output)
        } else {
            Err(Unanswered::Failed { status, said })
        }
    }
}

impl Program {
    /// The program's next turn, once it comes.
    pub async fn turn(&self) -> Turn<'_> {
        let held = self
            .turns
            .acquire()
            .await
            .expect("the turns are not closed");
        Turn {
            program: self,
            held,
        }
    }

    /// The program's own name, which is its file's.
    fn name(&self) -> Cow<'_, str> {
        self.path.file_name().unwrap_or_default().to_string_lossy()
    }

    /// How a run asked `arguments` is named in what is said of it.
    pub fn named(&self, arguments: &[&str]) -> String {
        format!("`{} {}`", self.name(), arguments.join(" "))
    }

    /// How a run asked `arguments` ended with no answer, in words, for a
    /// caller that makes nothing else of it.
    pub fn told(&self, arguments: &[&str], unanswered: &Unanswered) -> String {
        let (named, run) = (self.name(), self.named(arguments));
        match unanswered {
            Unanswered::NoDirectory(error) => {
                format!("{run} was given no directory of its own: {error}")
            }
            Unanswered::NotStarted(error) if error.kind() == ErrorKind::NotFound => format!(
                "the `{named}` program is not installed: {} was not found",
                self.path.display()
            ),
            Unanswered::NotStarted(error) => {
                format!("the `{named}` program did not start: {error}")
            }
            Unanswered::Failed { status, said } => {
                let code = status
                    .code()
                    .map_or_else(|| status.to_string(), |code| code.to_string());
                let said = String::from_utf8_lossy(said);
                format!("{run} exited with {code}: {}", said.trim())
            }
            Unanswered::OutOfTime => format!(
                "{run} was not done in {} seconds, and was ended",
                self.limits.time.as_secs()
            ),
            Unanswered::TooMuchOutput => {
                format!("{run} printed more than {} bytes", self.limits.output)
            }
            Unanswered::Lost(error) => format!("{run} was not followed to its end: {error}"),
        }
    }
}

/// How a program that ended by itself did, and all it printed.
struct Printed {
    status: ExitStatus,
    output: Vec<u8>,
    said: Vec<u8>,
}

/// Hands `program` its input and reads what it prints, until it has ended. It
/// is written to while it is read, so a program that prints before it has
/// read all of its input waits for neither. The first thing to go wrong ends
/// the following, and not the program.
async fn follow(program: &mut Child, input: Vec<u8>, most: u64) -> Result<Printed, Unanswered> {
    let stdin = program.stdin.take();
    let stdout = program.stdout.take().expect("its output is a pipe");
    let stderr = program.stderr.take().expect("its error is a pipe");
    let ended = async { program.wait().await.map_err(Unanswered::Lost) };
    let ((), output, said, status) = tokio::try_join!(
        hand(stdin, input),
        printed(stdout, most),
        printed(stderr, most),
        ended
    )?;
    Ok(Printed {
        status,
        output,
        said,
    })
}

/// Writes all of `input` to `stdin`, where the program has its input from here,
/// and ends it.
async fn hand(stdin: Option<ChildStdin>, input: Vec<u8>) -> Result<(), Unanswered> {
    let Some(mut stdin) = stdin else {
        return Ok(());
    };
    match stdin.write_all(&input).await {
        Err(error) if error.kind() != ErrorKind::BrokenPipe => Err(Unanswered::Lost(error)),
        _ => Ok(()),
    }
}

/// All that is printed on `from`, which is at most `most` bytes.
async fn printed(from: impl AsyncRead + Unpin, most: u64) -> Result<Vec<u8>, Unanswered> {
    let mut all = Vec::new();
    from.take(most.saturating_add(1))
        .read_to_end(&mut all)
        .await
        .map_err(Unanswered::Lost)?;
    if all.len() as u64 > most {
        return Err(Unanswered::TooMuchOutput);
    }
    Ok(all)
}

/// A file that holds `content` and has no name, open to be read: for
/// [`Input::File`], where several runs are handed the same input. It is gone
/// once nothing has it open.
pub async fn unnamed(content: impl AsRef<[u8]> + Send + 'static) -> Result<File, Error> {
    let path = std::env::temp_dir().join(format!("handed-over-{}", Uuid::new_v4()));
    tokio::task::spawn_blocking(move || {
        let mut writing = File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        // Its name is taken from it before anything is in it, so that nothing leaves it behind.
        let reading = File::open(&path);
        std::fs::remove_file(&path)?;
        writing.write_all(content.as_ref())?;
        reading
    })
    .await
    .expect("writing a file does not panic")
}

/// A directory made for one run. It is removed when this is dropped, and so
/// however the run ends.
struct Directory(PathBuf);

impl Directory {
    /// A new directory named `named`, that nobody but its user can look into
    /// and that holds `files`.
    async fn holding(
        named: OsString,
        files: Vec<(&'static str, Vec<u8>)>,
    ) -> Result<Directory, Error> {
        let path = std::env::temp_dir().join(named);
        // Made and written in one piece of work off the task's thread. A caller who stops waiting for it leaves the directory
        // to be dropped with the work's answer.
        tokio::task::spawn_blocking(move || {
            DirBuilder::new().mode(0o700).create(&path)?;
            let directory = Directory(path);
            for (name, content) in files {
                std::fs::write(directory.0.join(name), content)?;
            }
            Ok(directory)
        })
        .await
        .expect("writing a run's files does not panic")
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests;
