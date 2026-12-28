//! What a model is told a language is called. A job names a language by its
//! tag, and a prompt says it by its English name, which the SDK's
//! [`LOCALES`] states of each language Xynolog supports.

use std::borrow::Cow;

use xynolog::locales::{LOCALES, LocaleInfo};

/// The language a model writes in where it is told nothing.
pub(crate) const ENGLISH: &str = "en";

/// The language `tag` names, of those Xynolog supports: the one whose code it
/// begins with, in whatever case that is written. `nb` and `nn`, the two ways
/// Norwegian is written, are `no`.
fn named(tag: &str) -> Option<&'static LocaleInfo> {
    let first = tag.split_once('-').map_or(tag, |(first, _)| first);
    let first = first.to_lowercase();
    let code = match first.as_str() {
        "nb" | "nn" => "no",
        code => code,
    };
    LOCALES.iter().find(|locale| locale.code == code)
}

/// Whether `tag` names English, whatever more it says.
pub fn is_english(tag: &str) -> bool {
    named(tag).is_some_and(|locale| locale.code == ENGLISH)
}

/// What a prompt calls the language `tag` names: its English name, with the
/// tag after it where that is not the language's code alone, as in `Portuguese
/// (pt-BR)`. A tag that names no language Xynolog supports is said as it is.
pub fn language_name(tag: &str) -> Cow<'_, str> {
    match named(tag) {
        Some(locale) if locale.code.eq_ignore_ascii_case(tag) => locale.english_name.into(),
        Some(locale) => format!("{} ({tag})", locale.english_name).into(),
        None => tag.into(),
    }
}
