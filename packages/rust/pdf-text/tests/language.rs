//! Which language a tag names, held to Protocol's table of tags
//! (`specs/src/locales/tag-cases.json`).

use std::path::Path;
use xynolog::locales::LOCALES;
use xynolog_pdf_text::language::{ENGLISH, Language};
use xynolog_protocol_data::locales_tag_cases;

#[test]
fn every_tag_of_the_table_names_what_the_table_states() {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
    let table = locales_tag_cases(&protocol).expect("the table of tags is read as its type");
    assert!(!table.cases.is_empty(), "the table of tags has no cases");
    for case in &table.cases {
        let named = Language::named(&case.tag);
        assert_eq!(
            named.map(|language| language.code()),
            case.language.as_deref(),
            "{}: {}",
            case.tag,
            case.why
        );
        assert_eq!(
            named.is_some_and(|language| language.is_traditional_chinese()),
            case.traditional_chinese,
            "{}: {}",
            case.tag,
            case.why
        );
    }
}

#[test]
fn every_language_is_named_by_its_code_and_by_its_code_with_a_country() {
    for locale in LOCALES {
        for tag in [locale.code.to_owned(), format!("{}-XX", locale.code)] {
            let named = Language::named(&tag).unwrap_or_else(|| panic!("{tag} names none"));
            assert_eq!(
                (named.code(), named.english_name()),
                (locale.code, locale.english_name)
            );
        }
    }
    assert_eq!(Language::english().code(), ENGLISH);
}
