//! The start of a run's program, and what ties its end to the service's.

#![allow(unsafe_code)]

use std::io::Result;
use std::sync::mpsc;
use tokio::process::{Child, Command};
use tokio::runtime::Handle;
use tokio::sync::oneshot;

use crate::group::Group;
use crate::limits;

/// The thread that started a run's program. It is there until this is
/// dropped, or until the service ends, and the system ends the program with
/// it.
pub(crate) struct Starter {
    _until_dropped: mpsc::Sender<()>,
}

/// Has `command`'s process ended by the system when the thread that starts it
/// ends, and so when the service does, however that ends. It is what a program
/// that is none of ours is ended by: it looks at nothing of the service's.
pub(crate) fn ends_with_its_starter(command: &mut Command) {
    #[cfg(target_os = "linux")]
    {
        use std::io::Error;
        let service = std::process::id();
        let killed = libc::c_ulong::from(libc::SIGKILL.cast_unsigned());
        // SAFETY: what is run makes two calls of the system, with numbers alone.
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, killed) == -1 {
                    return Err(Error::last_os_error());
                }
                // A service that ended before that was asked for ends nothing.
                if libc::getppid().cast_unsigned() != service {
                    return Err(Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = command;
}

/// Starts `command`, on a thread that does nothing else: one of the runtime's
/// may end before the program has, for want of work.
pub(crate) async fn start(mut command: Command) -> Result<(Child, Group, Starter)> {
    let (until_dropped, dropped) = mpsc::channel();
    let (starts, started) = oneshot::channel();
    let runtime = Handle::current();
    std::thread::Builder::new()
        .name("starts-a-program".to_owned())
        .spawn(move || {
            let _entered = runtime.enter();
            let program = command.spawn().and_then(|mut program| {
                let group = Group::of(&program);
                limits::first_to_go(&mut program)?;
                Ok((program, group))
            });
            if starts.send(program).is_ok() {
                // Nothing is ever sent: it is told that the sender is gone.
                let _ = dropped.recv();
            }
        })?;
    let (program, group) = started.await.expect("starting a program does not panic")?;
    let starter = Starter {
        _until_dropped: until_dropped,
    };
    Ok((program, group, starter))
}
