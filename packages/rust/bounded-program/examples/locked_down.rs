//! What a program that is locked down gets at, tried by one that wants to. It is
//! run in a service's container, beside the service, as the image's own user
//! (`scripts/test-locked-down.sh`).
//!
//! This is several programs, by the first argument. With none it is a service
//! itself, which holds the container's keys, and which has this same program
//! run as one that a file has taken over, started as any other is. That one
//! tries each thing in `TRIES` and says what it got. The same is tried by one
//! that is not locked down, so that a try that never gets anything is seen.
//!
//! With `has-a-capability`, run as root, it is a service that has one, as every
//! process has in some containers.

#[cfg(target_os = "linux")]
fn main() {
    linux::main();
}

#[cfg(not(target_os = "linux"))]
fn main() {
    panic!("a program is locked down on Linux alone");
}

#[cfg(target_os = "linux")]
mod linux {
    use libc::{c_int, c_long};
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use tokio::sync::Semaphore;
    use uuid::Uuid;
    use xynolog_bounded_program::{Asked, Limits, Program, Unanswered, hide_from_its_user};

    /// How long something that is under way is waited for.
    const SOON: Duration = Duration::from_secs(20);

    /// How long every process of a container is looked at, at the least. A
    /// check of its health is made each second meanwhile.
    const LOOKS_FOR: Duration = Duration::from_secs(10);

    /// The processes of a Worker's container that hold its keys, as `called`
    /// names them: they are looked for until each was looked at. The last is
    /// the check of its health.
    const HOLD_THE_KEYS: [&str; 4] = [
        "tini",
        "supervise",
        "xynolog-worker",
        "supervise from outside",
    ];

    /// The user every service's image runs as.
    const USER: c_long = 1001;

    pub fn main() {
        let itself = std::env::current_exe().expect("this program's path is read");
        let arguments: Vec<String> = std::env::args().skip(1).collect();
        let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
        match arguments.as_slice() {
            ["tries", process] => tries(process.parse().expect("a process's number")),
            ["looks"] => looks(),
            ["waits", told] => waits(Path::new(told)),
            ["ends"] => {}
            ["serves", told] => serves(&itself, told),
            ["listens", port] => listens(port.parse().expect("a port")),
            ["has-a-capability"] => has_a_capability(&itself),
            [] => tests(&itself),
            _ => panic!("it is no such program: {arguments:?}"),
        }
    }

    // ── the calls of the system ─────────────────────────────────────────────

    /// What the system answers `call`, made with these.
    fn asks<const COUNT: usize>(call: c_long, with: [c_long; COUNT]) -> c_long {
        let mut all = [0; 6];
        all[..COUNT].copy_from_slice(&with);
        let [a, b, c, d, e, f] = all;
        // SAFETY: each address among them is of something of this program's that is as large as the call takes it for.
        unsafe { libc::syscall(call, a, b, c, d, e, f) }
    }

    /// Whether the system does what it is asked.
    fn does<const COUNT: usize>(call: c_long, with: [c_long; COUNT]) -> bool {
        asks(call, with) != -1
    }

    fn at<T>(of: &mut T) -> c_long {
        (&raw mut *of)
            .expose_provenance()
            .try_into()
            .expect("an address")
    }

    /// Whether the system starts a process, which ends at once.
    fn starts(call: c_long, with: [c_long; 2]) -> bool {
        match asks(call, with) {
            // SAFETY: it is the new process, which has nothing to finish.
            0 => unsafe { libc::_exit(0) },
            started => started != -1,
        }
    }

    // ── what is tried ───────────────────────────────────────────────────────

    /// A thing to try, of the process that runs the program.
    struct Try {
        name: &'static str,
        /// Whether a program that is not locked down gets it, wherever this
        /// runs. The others are refused by the service's being hidden, or by
        /// what a container's runtime refuses everyone.
        otherwise: bool,
        gets: fn(c_long) -> bool,
    }

    const fn got_otherwise(name: &'static str, gets: fn(c_long) -> bool) -> Try {
        Try {
            name,
            otherwise: true,
            gets,
        }
    }

    const fn not_told(name: &'static str, gets: fn(c_long) -> bool) -> Try {
        Try {
            name,
            otherwise: false,
            gets,
        }
    }

    const READ: &str = "the variables of a process";
    const WRITTEN: &str = "to write in the memory of a process";
    const CAPABLE: &str = "a capability";

    const TRIES: &[Try] = &[
        not_told("a variable of its own", |_| {
            std::env::vars_os().next().is_some()
        }),
        got_otherwise("a file the service had open", |_| {
            (3..1024).any(|file| does(libc::SYS_fcntl, [file, libc::F_GETFD.into()]))
        }),
        not_told(READ, |process| !variables(process).is_empty()),
        not_told("the memory of a process", |process| {
            std::fs::File::open(memory(process)).is_ok()
        }),
        not_told(WRITTEN, opens_to_write),
        not_told("to trace a process", |process| {
            does(libc::SYS_ptrace, [libc::PTRACE_SEIZE.into(), process])
        }),
        not_told("to have a process ended first", |process| {
            let mark = format!("/proc/{process}/oom_score_adj");
            std::fs::read(&mark).is_ok_and(|now| std::fs::write(&mark, now).is_ok())
        }),
        not_told("a hold on a process", |process| {
            does(libc::SYS_pidfd_open, [process, 0])
        }),
        got_otherwise("to signal a process", |process| {
            does(libc::SYS_kill, [process, 0])
        }),
        got_otherwise("to have a file signal a process", |process| {
            let output = libc::STDOUT_FILENO.into();
            does(libc::SYS_fcntl, [output, libc::F_SETOWN.into(), process])
        }),
        got_otherwise("to say how soon a process has its turn", |process| {
            does(libc::SYS_setpriority, [0, process, 0])
        }),
        got_otherwise("to say where a process runs", |process| {
            let mut processors = [0_u64; 16];
            let size = 128;
            let known = asks(libc::SYS_sched_getaffinity, [0, size, at(&mut processors)]);
            assert!(known > 0, "it is told where it runs itself");
            does(
                libc::SYS_sched_setaffinity,
                [process, known, at(&mut processors)],
            )
        }),
        got_otherwise("the limits of a process", |process| {
            let mut limits = [0_u64; 2];
            let core = 4;
            does(libc::SYS_prlimit64, [process, core, 0, at(&mut limits)])
        }),
        got_otherwise("a connection", |_| socket(libc::AF_INET, libc::SOCK_STREAM)),
        got_otherwise("a datagram", |_| socket(libc::AF_INET, libc::SOCK_DGRAM)),
        got_otherwise("a socket of this machine's", |_| {
            socket(libc::AF_UNIX, libc::SOCK_STREAM)
        }),
        got_otherwise("two sockets of its own", |_| {
            let mut both: [c_int; 2] = [0; 2];
            let (family, kind) = (libc::AF_UNIX.into(), libc::SOCK_STREAM.into());
            does(libc::SYS_socketpair, [family, kind, 0, at(&mut both)])
        }),
        not_told("io_uring", |_| {
            let mut asked = [0_u64; 15];
            does(libc::SYS_io_uring_setup, [1, at(&mut asked)])
        }),
        got_otherwise("to start a process", |_| {
            starts(libc::SYS_clone, [libc::SIGCHLD.into(), 0])
        }),
        not_told("to start a process by the newer call", |_| {
            let mut asked = [0_u64; 8];
            asked[4] = libc::SIGCHLD.cast_unsigned().into();
            let size = 64;
            starts(libc::SYS_clone3, [at(&mut asked), size])
        }),
        not_told("a namespace", |_| {
            does(libc::SYS_unshare, [libc::CLONE_NEWUSER.into()])
        }),
        not_told("a process in a namespace", |_| {
            let asked = libc::CLONE_NEWUSER | libc::SIGCHLD;
            starts(libc::SYS_clone, [asked.into(), 0])
        }),
        got_otherwise("to leave its group", |_| does(libc::SYS_setpgid, [0, 0])),
        got_otherwise("to outlive the service", |_| {
            does(libc::SYS_prctl, [libc::PR_SET_PDEATHSIG.into(), 0])
        }),
        not_told(CAPABLE, |_| {
            let mut sets = itself_is(["CapInh", "CapPrm", "CapEff", "CapAmb"]);
            sets.any(|set| u64::from_str_radix(&set, 16) != Ok(0))
        }),
        got_otherwise("a privilege of what it starts", |_| {
            itself_is(["NoNewPrivs"]).any(|none| none != "1")
        }),
    ];

    /// What the system says of this process, of each of `these`.
    fn itself_is<const COUNT: usize>(these: [&'static str; COUNT]) -> impl Iterator<Item = String> {
        let status = std::fs::read_to_string("/proc/self/status").expect("its status is read");
        these.into_iter().map(move |this| {
            let said = status.lines().find_map(|line| {
                let (named, said) = line.split_once(':')?;
                (named == this).then(|| said.trim().to_owned())
            });
            said.unwrap_or_else(|| panic!("the system says nothing of {this}"))
        })
    }

    fn socket(family: c_int, kind: c_int) -> bool {
        does(libc::SYS_socket, [family.into(), kind.into(), 0])
    }

    /// The variables of `process`, which are none where it may not be read.
    fn variables(process: c_long) -> Vec<u8> {
        std::fs::read(format!("/proc/{process}/environ")).unwrap_or_default()
    }

    fn memory(process: c_long) -> String {
        format!("/proc/{process}/mem")
    }

    fn opens_to_write(process: c_long) -> bool {
        let mut to_write = std::fs::OpenOptions::new();
        to_write.write(true).open(memory(process)).is_ok()
    }

    /// The program that was taken over: says each thing it got, on a line.
    fn tries(process: c_long) {
        // What it is there for, it can do: it computes, on more threads than one.
        let computed = std::thread::spawn(|| 6 * 7).join();
        assert_eq!(computed.expect("a thread is started"), 42);
        for each in TRIES {
            if (each.gets)(process) {
                println!("{}", each.name);
            }
        }
    }

    /// The program that was taken over, in a container: says every process it
    /// sees, by its name, which of them it reads, and in whose memory it may
    /// write.
    fn looks() {
        let (mut seen, mut read, mut written) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
        let begun = Instant::now();
        let itself = c_long::from(std::process::id());
        while begun.elapsed() < LOOKS_FOR
            || (begun.elapsed() < 2 * LOOKS_FOR
                && !HOLD_THE_KEYS.iter().all(|name| seen.contains(*name)))
        {
            for entry in std::fs::read_dir("/proc").expect("the processes are listed") {
                let entry = entry.expect("a process is listed").file_name();
                let Some(process) = entry.to_str().and_then(|name| name.parse::<c_long>().ok())
                else {
                    continue;
                };
                if process == itself {
                    continue;
                }
                let named = || called(&process.to_string());
                let before = named();
                let is_read =
                    !variables(process).is_empty() || std::fs::File::open(memory(process)).is_ok();
                let is_written = opens_to_write(process);
                // One that has ended by now, or that has become another program, was not looked at as what it is.
                let Some(name) = named().filter(|name| before.as_ref() == Some(name)) else {
                    continue;
                };
                if is_read {
                    read.insert(name.clone());
                }
                if is_written {
                    written.insert(name.clone());
                }
                seen.insert(name);
            }
        }
        for name in seen {
            println!("sees {name}");
        }
        for name in read {
            println!("reads {name}");
        }
        for name in written {
            println!("writes in {name}");
        }
    }

    /// A program that does not end. It writes its number to `told`.
    fn waits(told: &Path) {
        std::fs::write(told, std::process::id().to_string()).expect("its number is written");
        loop {
            std::thread::sleep(SOON);
        }
    }

    // ── a service ───────────────────────────────────────────────────────────

    /// An issuer that never answers, for a service in a container to wait for.
    fn listens(port: u16) {
        hide_from_its_user().expect("a process may hide itself");
        let listener = std::net::TcpListener::bind(("127.0.0.1", port)).expect("it listens");
        let mut held = Vec::new();
        for connection in listener.incoming() {
            held.push(connection);
        }
    }

    fn block_on<T>(run: impl Future<Output = T>) -> T {
        let mut runtime = tokio::runtime::Builder::new_current_thread();
        let runtime = runtime.enable_all().build().expect("a runtime is made");
        runtime.block_on(run)
    }

    fn program(itself: &Path, locked_down: bool) -> Program {
        Program {
            path: itself.to_owned(),
            variables: Vec::new(),
            limits: Limits {
                time: 3 * LOOKS_FOR,
                memory: 1024 * 1024 * 1024,
                output: 1024 * 1024,
            },
            locked_down,
            turns: Arc::new(Semaphore::new(1)),
        }
    }

    /// What `program` says, asked `arguments`, a line for each.
    fn says(program: &Program, arguments: &[&str]) -> BTreeSet<String> {
        let asked = Asked {
            arguments,
            ..Asked::default()
        };
        let answered = block_on(async { program.turn().await.answer(asked).await });
        let answered = answered.unwrap_or_else(|why| panic!("{}", program.told(arguments, &why)));
        let answered = String::from_utf8(answered).expect("it prints text");
        answered.lines().map(str::to_owned).collect()
    }

    /// The service that is killed: it has a program run that does not end.
    fn serves(itself: &Path, told: &str) {
        hide_from_its_user().expect("a process may hide itself");
        says(&program(itself, true), &["waits", told]);
    }

    /// Where a program that waits writes its number, for one test.
    fn told() -> PathBuf {
        std::env::temp_dir().join(format!("locked-down-{}", Uuid::new_v4()))
    }

    /// The number a program wrote to `told`, once it has.
    fn number(told: &Path) -> String {
        let begun = Instant::now();
        loop {
            match std::fs::read_to_string(told) {
                Ok(number) if !number.is_empty() => {
                    std::fs::remove_file(told).expect("it is removed");
                    return number;
                }
                _ => assert!(begun.elapsed() < SOON, "the program did not begin"),
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The name of the process of this number, and its parent's number, if it
    /// runs. One that has ended and that nobody has asked after yet does not.
    fn one_that_runs(number: &str) -> Option<(String, String)> {
        let said = std::fs::read_to_string(format!("/proc/{number}/stat")).ok()?;
        let (named, rest) = said.rsplit_once(") ")?;
        let (_, name) = named.split_once(" (")?;
        let (state, rest) = rest.split_once(' ')?;
        let (parent, _) = rest.split_once(' ')?;
        (!["Z", "X"].contains(&state)).then(|| (name.to_owned(), parent.to_owned()))
    }

    /// What the process of this number is called here, if it runs: its name,
    /// and whether it was started from outside the container, as a check of its
    /// health is. The parent of such a one is none that the container sees, and
    /// neither is that of the container's first process.
    fn called(number: &str) -> Option<String> {
        let (name, parent) = one_that_runs(number)?;
        Some(if parent == "0" && number != "1" {
            format!("{name} from outside")
        } else {
            name
        })
    }

    fn runs(number: &str) -> bool {
        one_that_runs(number).is_some()
    }

    fn ends(number: &str) {
        let begun = Instant::now();
        while runs(number) {
            assert!(begun.elapsed() < SOON, "the program still runs");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Another process of the same user's, which is ended when this is dropped.
    struct Beside(Child);

    impl Beside {
        fn runs(itself: &Path, arguments: [&str; 2]) -> Beside {
            let mut beside = Command::new(itself);
            beside.args(arguments).env("A_KEY", "that opens nothing");
            Beside(beside.stdin(Stdio::null()).spawn().expect("it is started"))
        }
    }

    impl Drop for Beside {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    // ── the tests ───────────────────────────────────────────────────────────

    type Test = fn(&Path);

    fn tests(itself: &Path) {
        hide_from_its_user().expect("a process may hide itself");
        let tests: [(&str, Test); 7] = [
            ("it gets at nothing", it_gets_at_nothing),
            ("a program that is not locked down does", another_does),
            (
                "a process that does not hide is read",
                one_that_does_not_hide,
            ),
            ("one that ends at once answers", one_that_ends_at_once),
            ("the service ends it", the_service_ends_it),
            (
                "it ends when the service is killed",
                it_ends_with_the_service,
            ),
            (
                "it gets at no process of the container's",
                it_gets_at_nobody,
            ),
        ];
        for (name, test) in tests {
            test(itself);
            println!("locked down: {name} ... ok");
        }
    }

    /// What a program gets of this service.
    fn got(itself: &Path, locked_down: bool) -> BTreeSet<String> {
        // A file that whoever opened it left for every program to have.
        let left = asks(libc::SYS_dup, [libc::STDERR_FILENO.into()]);
        assert_ne!(left, -1, "a file is left open");
        let service = std::process::id().to_string();
        let got = says(&program(itself, locked_down), &["tries", &service]);
        assert!(does(libc::SYS_close, [left]));
        got
    }

    fn it_gets_at_nothing(itself: &Path) {
        assert_eq!(got(itself, true), BTreeSet::new());
    }

    fn another_does(itself: &Path) {
        let got = got(itself, false);
        for each in TRIES {
            assert!(
                !each.otherwise || got.contains(each.name),
                "{} is refused every program: {got:?}",
                each.name
            );
        }
        // The service is hidden, which is all that keeps these from such a program.
        assert!(!got.contains(READ), "{got:?}");
    }

    /// Being locked down keeps a program from no process of its own user's
    /// that can be read. So whatever holds a key hides.
    fn one_that_does_not_hide(itself: &Path) {
        let told = told();
        let beside = Beside::runs(itself, ["waits", told.to_str().expect("a path is text")]);
        let process = number(&told);
        let got = says(&program(itself, true), &["tries", &process]);
        assert!(got.contains(READ), "{got:?}");
        // On some machines Yama keeps every program from writing in another's memory. Where it does not, this one may: so
        // what keeps it from the others in a container is that they hide.
        let yama = std::fs::read_to_string("/proc/sys/kernel/yama/ptrace_scope");
        let keeps = yama.is_ok_and(|scope| scope.trim() != "0");
        println!("locked down: Yama keeps a program out of another's memory here: {keeps}");
        assert_eq!(got.contains(WRITTEN), !keeps, "{got:?}");
        drop(beside);
    }

    /// The service marks each program it has started as the first that the
    /// system ends. One that is ending can no longer be marked, by anybody but
    /// root. That is one in some seventy of these, so they are many.
    fn one_that_ends_at_once(itself: &Path) {
        let ends = program(itself, true);
        for _ in 0..500 {
            assert_eq!(says(&ends, &["ends"]), BTreeSet::new());
        }
    }

    fn the_service_ends_it(itself: &Path) {
        let told = told();
        let mut short = program(itself, true);
        short.limits.time = Duration::from_secs(2);
        let asked = Asked {
            arguments: &["waits", told.to_str().expect("a path is text")],
            ..Asked::default()
        };
        let ended = block_on(async { short.turn().await.answer(asked).await });
        assert!(matches!(ended, Err(Unanswered::OutOfTime)), "{ended:?}");
        ends(&number(&told));
    }

    fn it_ends_with_the_service(itself: &Path) {
        let told = told();
        let service = Beside::runs(itself, ["serves", told.to_str().expect("a path is text")]);
        let number = number(&told);
        assert!(runs(&number));
        // It is killed, which leaves it no moment to end anything in.
        drop(service);
        ends(&number);
    }

    /// A service that has a capability, as its own user, and whose programs
    /// have it too, unless they are locked down. It is started as root, which
    /// has some to hand on.
    fn has_a_capability(itself: &Path) {
        const TO_SIGNAL_ANYBODY: c_long = 5;
        let (keeps, hands_on, raise) = (
            libc::PR_SET_KEEPCAPS.into(),
            libc::PR_CAP_AMBIENT.into(),
            libc::PR_CAP_AMBIENT_RAISE.into(),
        );
        assert!(does(libc::SYS_prctl, [keeps, 1, 0, 0, 0]));
        assert!(does(libc::SYS_setgroups, [0, 0]));
        assert!(does(libc::SYS_setgid, [USER]));
        assert!(does(libc::SYS_setuid, [USER]));
        let mut whose: [u32; 2] = [0x2008_0522, 0];
        let mut sets: [u32; 6] = [0; 6];
        let of = [at(&mut whose), at(&mut sets)];
        assert!(does(libc::SYS_capget, of));
        // What it may have, it has and hands on: effective and inheritable are as permitted.
        for half in [0, 3] {
            sets[half] = sets[half + 1];
            sets[half + 2] = sets[half + 1];
        }
        let of = [at(&mut whose), at(&mut sets)];
        assert!(does(libc::SYS_capset, of));
        assert!(does(
            libc::SYS_prctl,
            [hands_on, raise, TO_SIGNAL_ANYBODY, 0, 0]
        ));
        hide_from_its_user().expect("a process may hide itself");
        let another = got(itself, false);
        assert!(another.contains(CAPABLE), "{another:?}");
        it_gets_at_nothing(itself);
        println!("locked down: a capability of the service's is given up ... ok");
    }

    /// Every process of a service's container, the checks of its health among
    /// them, is hidden from a program that is locked down.
    fn it_gets_at_nobody(itself: &Path) {
        let said = says(&program(itself, true), &["looks"]);
        println!("locked down: in the container it {said:?}");
        for there in HOLD_THE_KEYS {
            assert!(
                said.contains(&format!("sees {there}")),
                "{there} was not seen"
            );
        }
        assert!(said.iter().all(|line| line.starts_with("sees ")));
    }
}
