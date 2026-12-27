//! A PDF as a reader is handed it: in a file, so that however large it is, and
//! however long it waits for its turn, it takes none of the service's memory.
//!
//! The file is in the system's directory for temporary files, which has to be
//! on a disk. What is in a directory that is held in memory counts as memory.
//!
//! It has no name. So nobody opens it by one, and it is gone once nothing has
//! it open, however the service ends. Only a program it is handed to can read
//! it, and its mode lets none open it again to write to it.

use std::fs::File;
use std::io::Error;
use std::os::unix::fs::OpenOptionsExt;
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

/// A whole PDF, in a file of its own.
#[derive(Debug)]
pub struct PdfFile {
    /// Open to be read, and not to be written to.
    pub(crate) file: File,
    pub(crate) length: usize,
}

impl PdfFile {
    /// A file that holds `content`.
    pub async fn of(content: &[u8]) -> Result<PdfFile, Error> {
        let mut arriving = ArrivingPdf::begun().await?;
        arriving.add(content).await?;
        arriving.whole().await
    }

    /// How many bytes the PDF is.
    pub fn length(&self) -> usize {
        self.length
    }

    /// The file, for one run of a program.
    pub fn handed_over(&self) -> Result<File, Error> {
        self.file.try_clone()
    }
}

/// A PDF that is written to its file as it comes. Where it is dropped before
/// it is whole, nothing is left of it.
#[derive(Debug)]
pub struct ArrivingPdf {
    writing: tokio::fs::File,
    reading: File,
    length: usize,
}

impl ArrivingPdf {
    /// One nothing has come of yet.
    pub async fn begun() -> Result<ArrivingPdf, Error> {
        let path = std::env::temp_dir().join(format!("pdf-{}", Uuid::new_v4()));
        let begun = move || {
            let writing = File::options()
                .write(true)
                .create_new(true)
                .mode(0o400)
                .open(&path)?;
            // Its name is taken from it before anything is in it, so that nothing leaves it behind.
            let reading = File::open(&path);
            std::fs::remove_file(&path)?;
            Ok::<_, Error>((writing, reading?))
        };
        let (writing, reading) = tokio::task::spawn_blocking(begun)
            .await
            .expect("making a file does not panic")?;
        Ok(ArrivingPdf {
            writing: tokio::fs::File::from_std(writing),
            reading,
            length: 0,
        })
    }

    /// How many bytes of it have come.
    pub fn length(&self) -> usize {
        self.length
    }

    /// Writes `some`, which come after those that have.
    pub async fn add(&mut self, some: &[u8]) -> Result<(), Error> {
        self.writing.write_all(some).await?;
        self.length += some.len();
        Ok(())
    }

    /// The PDF, once all of it has come. Nothing can write to it from then on.
    pub async fn whole(mut self) -> Result<PdfFile, Error> {
        // What was written last may be on its way, and has yet to say whether it failed.
        self.writing.flush().await?;
        Ok(PdfFile {
            file: self.reading,
            length: self.length,
        })
    }
}
