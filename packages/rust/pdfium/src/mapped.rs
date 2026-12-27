//! The document this program is asked about, which is its standard input.

#![allow(unsafe_code)]

use std::fs::File;
use std::io::{Error, ErrorKind};
use std::os::fd::{AsFd, AsRawFd};
use std::ptr::null_mut;

/// Every byte of the file on the standard input, mapped into memory for as
/// long as the process runs. So a document is read from where it is, and only
/// what PDFium looks at of it.
pub(crate) fn input() -> Result<&'static [u8], Error> {
    let file = File::from(std::io::stdin().as_fd().try_clone_to_owned()?);
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "the standard input is no file",
        ));
    }
    let length = usize::try_from(metadata.len()).map_err(Error::other)?;
    if length == 0 {
        // The system maps no file that is empty.
        return Ok(&[]);
    }
    // SAFETY: the file is open and `length` bytes long. The mapping is where
    // the system puts it, in place of nothing.
    let mapped = unsafe {
        libc::mmap(
            null_mut(),
            length,
            libc::PROT_READ,
            libc::MAP_PRIVATE,
            file.as_raw_fd(),
            0,
        )
    };
    if mapped == libc::MAP_FAILED {
        return Err(Error::last_os_error());
    }
    // SAFETY: the mapping is `length` bytes, is read alone and is never taken
    // away. Who hands the file over writes it before that, and never after.
    Ok(unsafe { std::slice::from_raw_parts(mapped.cast(), length) })
}
