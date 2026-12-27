//! What a program's process may use, put on it before the program begins.
//!
//! What is here runs in the new process between its start and its program's, a
//! copy of the service's in which one thread is left and any lock another
//! thread held stays held. So it asks for no memory, and makes the system's
//! calls and no other.

#![allow(unsafe_code)]

use std::io::{Error, Result};
use tokio::process::Command;

use crate::Limits;

/// Has `command`'s process held to `limits` before its program begins, and
/// marked as the first the system ends where it runs out of memory all the
/// same: it would end the largest otherwise, which is the service. How long it
/// runs is not among them: whoever waits for it sees to that.
pub(crate) fn on(command: &mut Command, limits: &Limits) {
    let ceilings = [
        (libc::RLIMIT_AS, limits.memory),
        (libc::RLIMIT_FSIZE, limits.output),
    ];
    // SAFETY: what is run asks for no memory and takes no lock. It makes calls of the system, on structures of its own.
    unsafe {
        command.pre_exec(move || {
            for (what, most) in ceilings {
                let mut limit = libc::rlimit {
                    rlim_cur: 0,
                    rlim_max: 0,
                };
                done(libc::getrlimit(what, &mut limit))?;
                // One that is lower already is not this process's to raise.
                let most = most.min(limit.rlim_max);
                limit = libc::rlimit {
                    rlim_cur: most,
                    rlim_max: most,
                };
                done(libc::setrlimit(what, &limit))?;
            }
            #[cfg(target_os = "linux")]
            first_to_go()?;
            Ok(())
        });
    }
}

/// Marks this process, and what it becomes and starts, as the first to end
/// for want of memory. Any process may mark itself so.
///
/// # Safety
///
/// It asks for no memory and takes no lock, so it is one to call between a
/// process's start and its program's.
#[cfg(target_os = "linux")]
unsafe fn first_to_go() -> Result<()> {
    const MOST: &[u8] = b"1000";
    // SAFETY: the path ends in a NUL, what is written is as long as it is said to be, and the file is this function's.
    unsafe {
        let mark = libc::open(
            c"/proc/self/oom_score_adj".as_ptr(),
            libc::O_WRONLY | libc::O_CLOEXEC,
        );
        done(mark)?;
        let written = libc::write(mark, MOST.as_ptr().cast(), MOST.len());
        let marked = if written == -1 {
            Err(Error::last_os_error())
        } else {
            Ok(())
        };
        libc::close(mark);
        marked
    }
}

/// What a call of the system answered, as an error where it is one.
fn done(answered: libc::c_int) -> Result<()> {
    if answered == -1 {
        Err(Error::last_os_error())
    } else {
        Ok(())
    }
}
