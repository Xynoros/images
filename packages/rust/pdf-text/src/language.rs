//! Which language a tag names (BCP 47), of those Xynolog supports: the SDK's
//! [`LOCALES`]. A resource, a job and a person's computer each state a language
//! as a tag, and a tag may say more than the language: `de-CH` is the German of
//! Switzerland. Every tag is looked up here, by the one rule that Protocol's
//! `definitions/tables/locales/tag_cases.ml` states.

use xynolog::locales::{LOCALES, LocaleInfo};

/// The code of English, which is a tag that names it.
pub const ENGLISH: &str = "en";

const CHINESE: &str = "zh";

/// A language Xynolog supports. Chinese in traditional characters is told from
/// other Chinese, which is written in other characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Language {
    locale: &'static LocaleInfo,
    traditional_chinese: bool,
}

impl Language {
    /// The language `tag` names, in whatever case its letters are: the one whose
    /// code is its first subtag. `nb` and `nn`, the two ways Norwegian is
    /// written, are `no`. None for a tag that begins with no language's code: no
    /// other code is taken for one, and no tag is mended.
    pub fn named(tag: &str) -> Option<Language> {
        let tag = tag.to_ascii_lowercase();
        let mut subtags = tag.split('-');
        let code = match subtags.next()? {
            "nb" | "nn" => "no",
            code => code,
        };
        let locale = LOCALES.iter().find(|locale| locale.code == code)?;
        Some(Language {
            locale,
            traditional_chinese: code == CHINESE && states_traditional_characters(subtags),
        })
    }

    /// The language that is meant where none is stated.
    pub fn english() -> Language {
        Language::named(ENGLISH).expect("English is a language Xynolog supports")
    }

    pub fn code(&self) -> &'static str {
        self.locale.code
    }

    /// What it is called in English.
    pub fn english_name(&self) -> &'static str {
        self.locale.english_name
    }

    pub fn is_traditional_chinese(&self) -> bool {
        self.traditional_chinese
    }
}

/// Whether the subtags after a tag's language, in lower case, say that its
/// characters are the traditional ones: by its script, or where it states none,
/// by its region. What follows a subtag of one character is private, or an
/// extension's.
fn states_traditional_characters<'a>(subtags: impl Iterator<Item = &'a str>) -> bool {
    let read: Vec<&str> = subtags.take_while(|subtag| subtag.len() != 1).collect();
    let first_of = |letters: usize| {
        read.iter().copied().find(|subtag| {
            subtag.len() == letters && subtag.bytes().all(|byte| byte.is_ascii_lowercase())
        })
    };
    match (first_of(4), first_of(2)) {
        (Some(script), _) => script == "hant",
        (None, region) => matches!(region, Some("tw" | "hk" | "mo")),
    }
}
