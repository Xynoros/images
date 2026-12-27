//! What keeps the service's keys from a program its own user runs. The
//! supervisor is started with every variable the service is, and holds them for
//! as long as it runs.
#![allow(unsafe_code)]

/// Hides this process from every other of its own user's: none of them may
/// read its variables or its memory. Starting a program ends it, so the service
/// does the same for itself.
pub fn from_its_user() -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        let not: libc::c_ulong = 0;
        // SAFETY: it hands the system numbers.
        if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, not) } == -1 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}
