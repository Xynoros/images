//! A PDF's text, and where each word of it is on its pages: the document
//! sorted into one class and read that class's way, or declined by name
//! (protocol/contract/WORKER-SERVICE.md § Giving a resource its text).
//!
//! What reads the file (`PdfReader`) and what reads an image (`OcrEngine`)
//! are each behind a trait, and each has a scripted implementation that reads
//! nothing, which the rules here are tested on. Everything else is worked out
//! from what they hand over, so it is the same whichever reads. PDFium's
//! reader and the `tesseract` program's engine are crates of their own: this
//! one links no reader's or engine's library, starts no process and has no
//! unsafe code.
//!
//! Every offset counts Unicode code points, by the SDK's
//! `xynolog::text_offsets::Offsets`, and white space is Unicode's White_Space
//! property, which is what `str::trim` takes.

#![forbid(unsafe_code)]

pub mod anchoring;
pub mod extraction;
mod floats;
pub mod language;
pub mod ocr_engine;
pub mod ocr_text;
pub mod packed;
pub mod pdf_file;
pub mod pdf_reader;
pub mod png;
pub mod program;
pub mod scripted;
pub mod tables;
mod wire;
