//! What a program's process may use, put on it before the program begins.
//!
//! What is here runs in the new process between its start and its program's, a
//! copy of the service's in which one thread is left and any lock another
//! thread held stays held. So it asks for no memory, and makes the system's
//! calls and no other.

#![allow(unsafe_code)]

use std::io::{Error, Result};
use tokio::process::{Child, Command};

use crate::Limits;

/// Has `command`'s process held to `limits` before its program begins. How long
/// it runs is not among them: whoever waits for it sees to that.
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
            Ok(())
        });
    }
}

/// Marks `program`, and what it starts from then on, as the first that the
/// system ends where memory runs out all the same: it would end the largest
/// otherwise, which is the service. The service does it, and once the program
/// has begun: until then the process is a copy of the service's, and one of a
/// service that is hidden from its own user may not mark itself.
pub(crate) fn first_to_go(program: &Child) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        let number = program.id().expect("nothing has waited for it");
        let its = |file| format!("/proc/{number}/{file}");
        // The system says that a program has begun a moment before the process is no longer hidden as the service is. Whoever
        // opens the map of its memory is kept waiting until then.
        drop(std::fs::File::open(its("maps")));
        let marked = std::fs::write(its("oom_score_adj"), "1000");
        // One that is ending has given its memory up. It has nothing left to mark, and is no longer its user's.
        if marked.is_err() && !std::fs::read_to_string(its("statm"))?.starts_with("0 ") {
            return marked;
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = program;
    Ok(())
}

/// What a call of the system answered, as an error where it is one.
fn done(answered: libc::c_int) -> Result<()> {
    if answered == -1 {
        Err(Error::last_os_error())
    } else {
        Ok(())
    }
}
