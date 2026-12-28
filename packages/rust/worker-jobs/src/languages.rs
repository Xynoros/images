//! What a model is told a language is called. A job names a language by its
//! tag, and a prompt says it by its English name.

use std::borrow::Cow;

use xynolog_pdf_text::language::{ENGLISH, Language};

/// Whether `tag` names English, whatever more it says.
pub fn is_english(tag: &str) -> bool {
    Language::named(tag).is_some_and(|language| language.code() == ENGLISH)
}

/// What a prompt calls the language `tag` names: its English name, with the
/// tag after it where that is not the language's code alone, as in `Portuguese
/// (pt-BR)`. A tag that names no language Xynolog supports is said as it is.
pub fn language_name(tag: &str) -> Cow<'_, str> {
    match Language::named(tag) {
        Some(language) if language.code().eq_ignore_ascii_case(tag) => {
            language.english_name().into()
        }
        Some(language) => format!("{} ({tag})", language.english_name()).into(),
        None => tag.into(),
    }
}
