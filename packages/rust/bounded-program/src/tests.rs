//! What a run is given and held to, and how it ends, with a shell in the place
//! of the program, which does as its test says. `exec` puts another program in
//! the shell's own place.

use super::*;
use std::collections::BTreeSet;
use std::io::Read;
use std::os::fd::OwnedFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::ExitStatusExt;
use tokio::sync::oneshot;
use tokio::time::sleep;

const MEGABYTE: u64 = 1024 * 1024;

/// What every run here may use where its test says nothing else. The time is
/// one no run is to reach.
const AMPLE: Limits = Limits {
    time: Duration::from_secs(60),
    memory: 256 * MEGABYTE,
    output: MEGABYTE,
};

fn shell(limits: Limits) -> Program {
    Program {
        path: PathBuf::from("/bin/sh"),
        variables: Vec::new(),
        limits,
    }
}

/// What the shell answers, told to run `script`.
async fn run(limits: Limits, script: &str) -> Result<Vec<u8>, Unanswered> {
    shell(limits)
        .answer(Asked {
            arguments: &["-c", script],
            ..Asked::default()
        })
        .await
}

/// What the shell prints, run with `script` and ample limits.
async fn said(script: &str) -> String {
    let answered = run(AMPLE, script).await.expect("the shell ends well");
    String::from_utf8(answered).expect("the shell prints text")
}

/// The status a run failed with, and what it said.
fn failed(answered: Result<Vec<u8>, Unanswered>) -> (ExitStatus, String) {
    match answered {
        Err(Unanswered::Failed { status, said }) => {
            (status, String::from_utf8_lossy(&said).into_owned())
        }
        other => panic!("the program did not fail: {other:?}"),
    }
}

/// The directories there are of runs of a program named `named`.
fn directories(named: &str) -> BTreeSet<PathBuf> {
    std::fs::read_dir(std::env::temp_dir())
        .expect("the directory for temporary files is read")
        .map(|entry| entry.expect("its entry is read").path())
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(named))
        })
        .collect()
}

// ── what a run is given, and what it answers ────────────────────────────

#[tokio::test]
async fn a_run_is_asked_by_its_arguments_its_files_and_its_input_and_answers_what_it_prints() {
    let answered = shell(AMPLE)
        .answer(Asked {
            arguments: &[
                "-c",
                r#"printf '%s\n' "$@"; read -r line < document; echo "$line"; read -r line; echo "$line"; printf '\000\377'"#,
                "itself",
                "one",
                "and two",
            ],
            files: vec![("document", b"a document\n".to_vec())],
            input: Input::Bytes(b"an input\n".to_vec()),
        })
        .await
        .expect("the shell ends well");
    // The last bytes are no text: a PDF is not.
    assert_eq!(answered, b"one\nand two\na document\nan input\n\x00\xff");
}

#[tokio::test]
async fn a_run_reads_an_input_larger_than_a_pipe_holds_while_it_prints_as_much() {
    let input: Vec<u8> = (0..MEGABYTE).map(|at| (at % 251) as u8).collect();
    let cat = Program {
        path: PathBuf::from("/bin/cat"),
        ..shell(AMPLE)
    };
    let answered = cat
        .answer(Asked {
            input: Input::Bytes(input.clone()),
            ..Asked::default()
        })
        .await
        .expect("cat ends well");
    assert!(answered == input);
}

#[tokio::test]
async fn a_file_with_no_name_is_handed_to_one_run_after_another() {
    let file = unnamed(b"what it holds".to_vec())
        .await
        .expect("the file is written");
    assert_eq!(file.metadata().expect("the file is there").nlink(), 0);
    for _ in 0..2 {
        let answered = shell(AMPLE)
            .answer(Asked {
                arguments: &["-c", "exec cat /proc/self/fd/0"],
                input: Input::File(file.try_clone().expect("the file is handed on")),
                ..Asked::default()
            })
            .await;
        assert_eq!(answered.expect("the shell ends well"), b"what it holds");
    }
}

#[tokio::test]
async fn a_run_that_is_asked_with_no_input_finds_its_input_at_its_end() {
    let cat = Program {
        path: PathBuf::from("/bin/cat"),
        ..shell(AMPLE)
    };
    let answered = cat.answer(Asked::default()).await;
    assert_eq!(answered.expect("cat ends well"), b"");
}

#[tokio::test]
async fn an_input_that_is_not_read_is_no_failure() {
    let answered = shell(AMPLE)
        .answer(Asked {
            arguments: &["-c", "echo done"],
            input: Input::Bytes(vec![0; MEGABYTE as usize]),
            ..Asked::default()
        })
        .await;
    assert_eq!(answered.expect("the shell ends well"), b"done\n");
}

#[tokio::test]
async fn a_run_begins_in_a_directory_of_its_own_with_the_question_s_files_and_no_other() {
    let printed = shell(AMPLE)
        .answer(Asked {
            arguments: &["-c", "pwd -P; exec ls -lnd . *"],
            files: vec![("one", b"1".to_vec()), ("two", b"22".to_vec())],
            ..Asked::default()
        })
        .await
        .expect("the shell ends well");
    let printed = String::from_utf8(printed).expect("text");
    let lines: Vec<&str> = printed.lines().collect();
    let [directory, itself, one, two] = lines[..] else {
        panic!("{printed}");
    };
    let directory = PathBuf::from(directory);
    let within = std::env::temp_dir()
        .canonicalize()
        .expect("the directory for temporary files");
    assert_eq!(directory.parent(), Some(within.as_path()));
    let name = directory.file_name().expect("it has a name");
    assert!(name.to_string_lossy().starts_with("sh-"), "{directory:?}");
    assert!(itself.starts_with("drwx------"), "{itself}");
    assert!(one.ends_with(" one") && two.ends_with(" two"), "{printed}");
    assert!(!directory.exists(), "{directory:?} is left");
}

#[tokio::test]
async fn a_run_is_given_the_variables_its_program_states_and_no_other() {
    // Cargo sets variables of its own for a test, and a program that is run is told them unless it is kept from them.
    let told = Command::new("/usr/bin/env").output().await;
    assert!(!told.expect("env runs").stdout.is_empty());
    let env = Program {
        path: PathBuf::from("/usr/bin/env"),
        ..shell(AMPLE)
    };
    let told = env.answer(Asked::default()).await;
    assert_eq!(told.expect("env ends well"), b"");
    let env = Program {
        variables: vec![("STATED", "one and two")],
        ..env
    };
    let told = env.answer(Asked::default()).await;
    assert_eq!(told.expect("env ends well"), b"STATED=one and two\n");
}

// ── how a run ends ──────────────────────────────────────────────────────

#[tokio::test]
async fn a_program_that_ends_badly_answers_its_status_and_what_it_said() {
    let (status, said) = failed(run(AMPLE, "echo printed; echo 'said' >&2; exit 3").await);
    assert_eq!((status.code(), said.as_str()), (Some(3), "said\n"));
}

#[tokio::test]
async fn a_program_that_crashes_answers_the_signal_that_ended_it() {
    let (status, _) = failed(run(AMPLE, "kill -SEGV $$").await);
    assert_eq!(status.signal(), Some(11));
    let (status, _) = failed(run(AMPLE, "kill -KILL $$").await);
    assert_eq!(status.signal(), Some(9));
}

#[tokio::test]
async fn a_program_that_does_not_end_is_ended_when_its_time_is_over() {
    let short = Limits {
        time: Duration::from_millis(300),
        ..AMPLE
    };
    for script in [
        "while :; do :; done",
        "exec sleep 600",
        // It has printed all it will, and goes on.
        "exec sleep 600 >&- 2>&-",
        // It will not be asked to end.
        "trap '' TERM INT HUP; while :; do :; done",
    ] {
        let began = std::time::Instant::now();
        let answered = run(short, script).await;
        assert!(matches!(answered, Err(Unanswered::OutOfTime)), "{script}");
        assert!(began.elapsed() < AMPLE.time, "{script}");
    }
}

#[tokio::test]
async fn a_program_that_takes_memory_without_end_is_refused_it_and_ends() {
    let (status, _) = failed(run(AMPLE, TAKES_MEMORY).await);
    // A system that has run out of memory ends a process by this signal, and it may be another's.
    assert_ne!(status.signal(), Some(9));
}

/// It doubles what it holds, for as long as it is let.
const TAKES_MEMORY: &str = "held=0123456789abcdef; while :; do held=$held$held; done";

#[tokio::test]
async fn a_program_that_prints_without_end_is_ended_on_either_output() {
    for script in [
        "while :; do echo more; done",
        "while :; do echo more >&2; done",
    ] {
        let answered = run(AMPLE, script).await;
        assert!(
            matches!(answered, Err(Unanswered::TooMuchOutput)),
            "{script}: {answered:?}"
        );
    }
}

#[tokio::test]
async fn a_program_may_print_as_much_as_its_limit_and_not_a_byte_more() {
    let five = Limits { output: 5, ..AMPLE };
    assert_eq!(
        run(five, "printf 12345").await.expect("it is within it"),
        b"12345"
    );
    let answered = run(five, "printf 123456").await;
    assert!(matches!(answered, Err(Unanswered::TooMuchOutput)));
}

#[tokio::test]
async fn a_program_that_is_not_there_is_not_started() {
    let nowhere = Program {
        path: PathBuf::from("/nowhere/at-all"),
        ..shell(AMPLE)
    };
    let answered = nowhere.answer(Asked::default()).await;
    let Err(Unanswered::NotStarted(error)) = answered else {
        panic!("{answered:?}");
    };
    assert_eq!(error.kind(), ErrorKind::NotFound);
    // It is looked for where it is said to be, and on no path.
    let bare = Program {
        path: PathBuf::from("no-such-program"),
        ..shell(AMPLE)
    };
    assert!(matches!(
        bare.answer(Asked::default()).await,
        Err(Unanswered::NotStarted(_))
    ));
}

/// However one run ends, the process that started it goes on, with the runs
/// it has beside that one.
#[tokio::test]
async fn one_run_s_end_is_no_other_s() {
    let itself = std::process::id();
    let short = Limits {
        time: Duration::from_millis(300),
        ..AMPLE
    };
    let (beside, crashed, endless, hungry, loud, dropped) = tokio::join!(
        run(AMPLE, "exec sleep 1"),
        run(AMPLE, "kill -SEGV $$"),
        run(short, "while :; do :; done"),
        run(AMPLE, TAKES_MEMORY),
        run(AMPLE, "while :; do echo more; done"),
        tokio::time::timeout(short.time, run(AMPLE, "exec sleep 600")),
    );
    assert_eq!(beside.expect("it ends well"), b"");
    failed(crashed);
    assert!(matches!(endless, Err(Unanswered::OutOfTime)));
    failed(hungry);
    assert!(matches!(loud, Err(Unanswered::TooMuchOutput)));
    assert!(dropped.is_err());
    assert_eq!(said("echo $PPID").await.trim(), itself.to_string());
}

#[tokio::test]
async fn whatever_a_program_started_ends_with_it_however_it_ended() {
    let short = Limits {
        time: Duration::from_millis(300),
        ..AMPLE
    };
    for (limits, then) in [
        (AMPLE, "exit 0"),
        (AMPLE, "exit 1"),
        (AMPLE, "kill -SEGV $$"),
        (AMPLE, "while :; do echo more; done"),
        (short, "exec sleep 600"),
        // The caller stops waiting for this one.
        (AMPLE, "exec sleep 600"),
    ] {
        // What the shell starts holds the end of a pipe that is written to, and nothing else does once the shell is gone. A
        // shell takes its input from what it starts beside itself, so the pipe is given another number first.
        let (mut reading, writing) = std::io::pipe().expect("a pipe is made");
        let script = format!("exec 3>&0; sleep 600 >/dev/null 2>&1 & {then}");
        let (shell, arguments) = (shell(limits), ["-c", script.as_str()]);
        let run = shell.answer(Asked {
            arguments: &arguments,
            input: Input::File(File::from(OwnedFd::from(writing))),
            ..Asked::default()
        });
        let _ = tokio::time::timeout(Duration::from_secs(2), run).await;
        // On a thread of its own, which nothing waits for where it never ends.
        let (tell, told) = oneshot::channel();
        std::thread::spawn(move || tell.send(reading.read_to_end(&mut Vec::new())));
        tokio::time::timeout(Duration::from_secs(10), told)
            .await
            .unwrap_or_else(|_| panic!("something is left of `{script}`"))
            .expect("the thread answers")
            .expect("the pipe is read to its end");
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_run_is_the_first_that_the_system_ends_when_memory_runs_out() {
    assert_eq!(said("exec cat /proc/self/oom_score_adj").await, "1000\n");
    // What it starts is marked too.
    assert_eq!(said("cat /proc/self/oom_score_adj; :").await, "1000\n");
}

#[tokio::test]
async fn nothing_is_left_of_a_run_s_directory_however_it_ended() {
    // Links to the shell by names of this test's own, so that no other test's runs are seen.
    let named = format!("left-nothing-{}", std::process::id());
    let kept = std::env::temp_dir().join(format!("of-{named}"));
    std::fs::create_dir_all(&kept).expect("the test's directory is made");
    let path = kept.join(&named);
    std::os::unix::fs::symlink("/bin/bash", &path).expect("a link to the shell");
    let short = Limits {
        time: Duration::from_millis(300),
        ..AMPLE
    };
    for (limits, script) in [
        (AMPLE, "echo done > made"),
        (AMPLE, "echo done > made; exit 1"),
        (AMPLE, "echo done > made; kill -KILL $$"),
        (AMPLE, "echo done > made; while :; do echo more; done"),
        (short, "echo done > made; while :; do :; done"),
    ] {
        let program = Program {
            path: path.clone(),
            ..shell(limits)
        };
        let _ = program
            .answer(Asked {
                arguments: &["-c", script],
                files: vec![("given", b"a document".to_vec())],
                ..Asked::default()
            })
            .await;
        assert_eq!(directories(&named), BTreeSet::new(), "{script}");
    }
    std::fs::remove_dir_all(&kept).expect("the test's directory is removed");
}

#[tokio::test]
async fn a_run_nobody_waits_for_any_longer_is_ended_and_leaves_nothing() {
    let named = format!("dropped-{}", std::process::id());
    let kept = std::env::temp_dir().join(format!("of-{named}"));
    std::fs::create_dir_all(&kept).expect("the test's directory is made");
    let path = kept.join(&named);
    std::os::unix::fs::symlink("/bin/sh", &path).expect("a link to the shell");
    let program = Program {
        path,
        ..shell(AMPLE)
    };
    // Its number is in its own directory, once all of it is.
    let pid = async {
        loop {
            for directory in directories(&named) {
                if let Ok(pid) = std::fs::read_to_string(directory.join("pid"))
                    && let Some(pid) = pid.strip_suffix('\n')
                {
                    return pid.to_owned();
                }
            }
            sleep(Duration::from_millis(5)).await;
        }
    };
    let pid = tokio::select! {
        answered = program.answer(Asked {
            arguments: &["-c", "echo $$ > pid; exec sleep 600"],
            ..Asked::default()
        }) => panic!("it answered {answered:?}"),
        pid = pid => pid,
    };
    assert_eq!(directories(&named), BTreeSet::new());
    let process = PathBuf::from(format!("/proc/{pid}"));
    let ended = async {
        while process.exists() {
            sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), ended)
        .await
        .expect("the program is ended");
    std::fs::remove_dir_all(&kept).expect("the test's directory is removed");
}

#[tokio::test]
async fn a_run_can_raise_none_of_its_limits_and_writes_no_file_larger_than_it_may_print() {
    // The shell counts memory in pieces of 1024 bytes, and a file in pieces of 512.
    assert_eq!(said("ulimit -Hv; ulimit -Hf").await, "262144\n2048\n");
    let five = Limits { output: 5, ..AMPLE };
    let (status, _) = failed(run(five, "echo 1234567890 > large").await);
    assert!(!status.success());
}
