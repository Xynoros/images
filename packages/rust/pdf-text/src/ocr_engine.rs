//! What reads the characters in an image, as this crate asks it: the words
//! it found, and where in the image each is.
//!
//! An engine hands over what it read as paragraphs of lines of words, each
//! word with its rectangle and how sure the engine was of it, and each line
//! with its rectangle. The text of a page, where a word is on the page and
//! which words count are this crate's own.
//!
//! Rectangles are in the image's own pixels, measured from its top left
//! corner, with y downward.
//!
//! No type of an engine's library appears here, and no engine reaches the
//! network: its language data is installed with it.

use crate::language::Language;
use crate::pdf_reader::Pixels;
use crate::program::{DocumentTime, Installed, ProgramFailed};
use std::time::Duration;

/// A rectangle of an image, from its left and top edges to its right and
/// bottom ones.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

/// One word an engine read.
#[derive(Debug, Clone, PartialEq)]
pub struct OcrWord {
    pub text: String,
    /// How sure the engine was of it, from 0 to 100.
    pub confidence: f64,
    pub rect: Rect,
    /// Whether the image has a space before it, in its line. Many scripts have
    /// none between two words, and an engine may hand over a single character
    /// as a word. Of a line's first word it says nothing.
    pub after_space: bool,
}

/// One line of words, in the order they are read, and the rectangle of the
/// line as a whole.
#[derive(Debug, Clone, PartialEq)]
pub struct OcrLine {
    pub rect: Rect,
    pub words: Vec<OcrWord>,
}

/// The lines of one paragraph, from the top.
#[derive(Debug, Clone, PartialEq)]
pub struct OcrParagraph {
    pub lines: Vec<OcrLine>,
}

/// What an engine read of one image: its paragraphs, in the order they are
/// read. None for an image with nothing legible in it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OcrRead {
    pub paragraphs: Vec<OcrParagraph>,
}

/// What reads images. Every engine has these members and no others.
pub trait OcrEngine: Send + Sync {
    /// What it reads the images of one language with.
    type Data: Send + Sync;

    /// What its program is called.
    fn name(&self) -> &'static str;

    /// What it reads an image in `language` with. None where it has no data for
    /// that: with another language's it would read other characters.
    fn data_for(&self, language: Language) -> Option<&Self::Data>;

    /// Its program, as it says it is, asked the first time this is. It says
    /// nothing of any language's data.
    fn installed(&self) -> impl Future<Output = Result<Installed, ProgramFailed>> + Send;

    /// Its program and `data`, asked the first time this is. The version is that
    /// of both: other data reads other text out of the same pixels.
    fn installed_with(
        &self,
        data: &Self::Data,
    ) -> impl Future<Output = Result<Installed, ProgramFailed>> + Send;

    /// The most time one run of it takes.
    fn longest_run(&self) -> Duration;

    /// What is read of one image with `data`, in the document's `time`. Decoded,
    /// an image can be 144 MB, so an engine is never handed two at once.
    fn read(
        &self,
        image: Pixels,
        data: &Self::Data,
        time: &DocumentTime,
    ) -> impl Future<Output = Result<OcrRead, ProgramFailed>> + Send;
}
