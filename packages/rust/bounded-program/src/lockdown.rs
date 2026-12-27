//! What a program that opens somebody else's file is kept from, for when the
//! file has taken it over.
//!
//! It runs as the service's own user, so nothing that goes by the user is
//! between the two. Four things are, and each needs the others:
//!
//! - what holds the service's keys is hidden from its own user
//!   ([`hide_from_its_user`]), and the system then lets nobody but one with a
//!   capability for it read that process's variables or its memory;
//! - the program has no capability, and gains none by what it starts;
//! - it has no file open but its standard three;
//! - it is let make the calls of the system in [`ALLOWED`], and no other.

#![allow(unsafe_code)]

use std::io::{Error, Result};
use tokio::process::Command;

/// Hides this process from every other of its own user's: none of them may
/// read its variables or its memory, or trace it, unless it has a capability
/// for that. A service does so before anything else. Starting a program ends
/// it, so each program that holds a key does so for itself.
///
/// What a process says of itself in its own directory of /proc is then the
/// system's and not its user's: it may be read there, and not written.
pub fn hide_from_its_user() -> Result<()> {
    system::hide_from_its_user()
}

/// Has `command`'s process locked down before its program begins. It is the
/// last thing done to the process: what is done to it after makes the calls
/// that a program is let make, and no other.
pub(crate) fn on(command: &mut Command) -> Result<()> {
    system::on(command)
}

#[cfg(target_os = "linux")]
mod system {
    use super::*;
    use libc::{c_int, c_long};
    use seccompiler::{
        BackendError, BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition,
        SeccompFilter, SeccompRule, apply_filter,
    };

    pub(super) fn hide_from_its_user() -> Result<()> {
        let not: libc::c_ulong = 0;
        // SAFETY: it hands the system numbers.
        done(unsafe { libc::prctl(libc::PR_SET_DUMPABLE, not) }.into())
    }

    pub(super) fn on(command: &mut Command) -> Result<()> {
        let filter = filter().map_err(Error::other)?;
        // SAFETY: what is run asks for no memory and takes no lock. It makes calls of the system, on structures of its own and on
        // the filter, which was made before.
        unsafe {
            command.pre_exec(move || {
                close_every_other_file()?;
                give_up_every_capability()?;
                // It has the process gain no privilege first, which the system asks of one that has none.
                apply_filter(&filter).map_err(|_| Error::last_os_error())
            });
        }
        Ok(())
    }

    /// Has every file but the standard three closed when the program begins,
    /// whoever opened it and however.
    fn close_every_other_file() -> Result<()> {
        // SAFETY: it hands the system numbers.
        done(unsafe {
            libc::syscall(
                libc::SYS_close_range,
                libc::STDERR_FILENO + 1,
                u32::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            )
        })
    }

    /// The third form of what capset(2) is handed, which every system has that
    /// this runs on: whose capabilities, and the first and the last 32 of each
    /// set.
    const THIRD_FORM: u32 = 0x2008_0522;

    #[repr(C)]
    struct Whose {
        form: u32,
        process: c_int,
    }

    #[repr(C)]
    struct Capabilities {
        effective: u32,
        permitted: u32,
        inheritable: u32,
    }

    fn give_up_every_capability() -> Result<()> {
        const NONE: Capabilities = Capabilities {
            effective: 0,
            permitted: 0,
            inheritable: 0,
        };
        let its_own = Whose {
            form: THIRD_FORM,
            process: 0,
        };
        let none = [NONE, NONE];
        // SAFETY: both are laid out as the system reads them, and it writes to neither.
        done(unsafe { libc::syscall(libc::SYS_capset, &raw const its_own, none.as_ptr()) })
    }

    /// What a call of the system answered, as an error where it is one.
    fn done(answered: c_long) -> Result<()> {
        if answered == -1 {
            Err(Error::last_os_error())
        } else {
            Ok(())
        }
    }

    /// What the C library, a dynamic loader, an allocator and a pool of
    /// threads ask of the system, to start a program, to read files and to
    /// compute. It was found by what PDFium and Tesseract do. A call that is
    /// not here is answered as one the system does not have, which libraries
    /// are written for: they do without.
    ///
    /// So it has nothing of the network, of io_uring, of another process, of a
    /// namespace, or that starts a process. What it lets a program do with a
    /// file is what the program's user may.
    const ALLOWED: &[c_long] = &[
        // To begin, and to end.
        libc::SYS_execve,
        libc::SYS_exit,
        libc::SYS_exit_group,
        // Memory.
        libc::SYS_brk,
        libc::SYS_mmap,
        libc::SYS_munmap,
        libc::SYS_mprotect,
        libc::SYS_mremap,
        libc::SYS_madvise,
        // Files.
        libc::SYS_openat,
        libc::SYS_close,
        libc::SYS_read,
        libc::SYS_readv,
        libc::SYS_pread64,
        libc::SYS_write,
        libc::SYS_writev,
        libc::SYS_pwrite64,
        libc::SYS_lseek,
        libc::SYS_fstat,
        libc::SYS_newfstatat,
        libc::SYS_statx,
        libc::SYS_faccessat,
        libc::SYS_faccessat2,
        libc::SYS_readlinkat,
        libc::SYS_getdents64,
        libc::SYS_getcwd,
        libc::SYS_dup,
        libc::SYS_dup3,
        libc::SYS_pipe2,
        libc::SYS_ppoll,
        // Threads, which `clone` starts.
        libc::SYS_futex,
        libc::SYS_set_tid_address,
        libc::SYS_set_robust_list,
        libc::SYS_rseq,
        libc::SYS_membarrier,
        libc::SYS_sched_yield,
        libc::SYS_sched_getaffinity,
        // How it takes a signal. It sends none.
        libc::SYS_rt_sigaction,
        libc::SYS_rt_sigprocmask,
        libc::SYS_rt_sigreturn,
        libc::SYS_sigaltstack,
        libc::SYS_restart_syscall,
        // Time.
        libc::SYS_clock_gettime,
        libc::SYS_clock_getres,
        libc::SYS_gettimeofday,
        libc::SYS_nanosleep,
        libc::SYS_clock_nanosleep,
        // What it is, and what it runs on.
        libc::SYS_getpid,
        libc::SYS_getppid,
        libc::SYS_gettid,
        libc::SYS_getuid,
        libc::SYS_geteuid,
        libc::SYS_getgid,
        libc::SYS_getegid,
        libc::SYS_getrusage,
        libc::SYS_sysinfo,
        libc::SYS_uname,
        libc::SYS_getrandom,
    ];

    /// The same, by the older names that only this machine has.
    #[cfg(target_arch = "x86_64")]
    const ALLOWED_BY_OLDER_NAMES: &[c_long] = &[
        libc::SYS_open,
        libc::SYS_stat,
        libc::SYS_lstat,
        libc::SYS_access,
        libc::SYS_readlink,
        libc::SYS_dup2,
        libc::SYS_pipe,
        libc::SYS_poll,
        libc::SYS_time,
        libc::SYS_getrlimit,
        // Where a thread keeps what is its own.
        libc::SYS_arch_prctl,
    ];
    #[cfg(not(target_arch = "x86_64"))]
    const ALLOWED_BY_OLDER_NAMES: &[c_long] = &[];

    /// What `fcntl` may be asked. The others have the system send a signal,
    /// and to any process.
    const ALLOWED_OF_A_FILE: [c_int; 6] = [
        libc::F_DUPFD,
        libc::F_DUPFD_CLOEXEC,
        libc::F_GETFD,
        libc::F_SETFD,
        libc::F_GETFL,
        libc::F_SETFL,
    ];

    /// What `clone` is told that starts a process, or that has what it starts
    /// see a system of its own. `clone3` is told it in memory, where no filter
    /// looks, so it is not allowed at all.
    const NAMESPACES: c_int = libc::CLONE_NEWNS
        | libc::CLONE_NEWCGROUP
        | libc::CLONE_NEWUTS
        | libc::CLONE_NEWIPC
        | libc::CLONE_NEWUSER
        | libc::CLONE_NEWPID
        | libc::CLONE_NEWNET;

    /// The filter, as the system runs it. It looks first at which machine's
    /// numbers a call is made by, and ends a program that uses another's.
    fn filter() -> std::result::Result<BpfProgram, BackendError> {
        // The number at `place` among what a call is asked with, of which these calls read the lower half.
        let where_it_is = |place, how, number: c_int| {
            let number = number.cast_unsigned().into();
            let condition = SeccompCondition::new(place, SeccompCmpArgLen::Dword, how, number)?;
            SeccompRule::new(vec![condition])
        };
        let always = ALLOWED.iter().chain(ALLOWED_BY_OLDER_NAMES);
        let mut rules: std::collections::BTreeMap<_, _> =
            always.map(|call| (*call, Vec::new())).collect();
        let of_a_file = ALLOWED_OF_A_FILE.map(|asked| where_it_is(1, SeccompCmpOp::Eq, asked));
        rules.insert(
            libc::SYS_fcntl,
            of_a_file
                .into_iter()
                .collect::<std::result::Result<_, _>>()?,
        );
        let told = SeccompCmpOp::MaskedEq((libc::CLONE_THREAD | NAMESPACES).cast_unsigned().into());
        rules.insert(
            libc::SYS_clone,
            vec![where_it_is(0, told, libc::CLONE_THREAD)?],
        );
        // Of its own limits alone, which nobody raises.
        rules.insert(
            libc::SYS_prlimit64,
            vec![where_it_is(0, SeccompCmpOp::Eq, 0)?],
        );
        let has_no_such_call = SeccompAction::Errno(libc::ENOSYS.cast_unsigned());
        SeccompFilter::new(
            rules,
            has_no_such_call,
            SeccompAction::Allow,
            std::env::consts::ARCH.try_into()?,
        )?
        .try_into()
    }
}

#[cfg(not(target_os = "linux"))]
mod system {
    use super::*;
    use std::io::ErrorKind;

    pub(super) fn hide_from_its_user() -> Result<()> {
        Err(Error::from(ErrorKind::Unsupported))
    }

    pub(super) fn on(_: &mut Command) -> Result<()> {
        Err(Error::from(ErrorKind::Unsupported))
    }
}
