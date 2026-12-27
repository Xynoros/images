//! The processes of one run: its program, and whatever that started.

#![allow(unsafe_code)]

use tokio::process::Child;

/// The processes of one run, which the system knows by the program's own
/// number. All that are left are ended when this is dropped.
///
/// A process can leave its group, and is then none of these: what keeps one
/// that was taken over from doing so is not here.
pub(crate) struct Group(libc::pid_t);

impl Group {
    /// The group that `program` was started as the first of, before anything
    /// has waited for it.
    pub(crate) fn of(program: &Child) -> Group {
        let number = program.id().expect("nothing has waited for it");
        Group(number.try_into().expect("a process's number is a pid_t"))
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        // SAFETY: it hands the system two numbers. A group of which nobody is left is one the system says it has not.
        unsafe {
            libc::killpg(self.0, libc::SIGKILL);
        }
    }
}
