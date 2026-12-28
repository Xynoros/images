//! What a model is told each language is called, held to the registry's own
//! file (Protocol's `specs/src/locales/registry.json`).

use std::path::Path;

use xynolog_protocol_data::locales_registry;
use xynolog_worker_jobs::languages::{is_english, language_name};

#[test]
fn a_language_is_said_by_its_english_name_in_whatever_case_its_code_is_written() {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
    let registry = locales_registry(&protocol).expect("the registry is read as its type");
    assert!(registry.locales.len() >= 29);
    for locale in &registry.locales {
        assert_eq!(language_name(&locale.code), locale.english_name);
        assert_eq!(
            language_name(&locale.code.to_uppercase()),
            locale.english_name
        );
    }
}

#[test]
fn a_tag_that_is_not_the_code_alone_is_said_after_the_language_s_name() {
    for (tag, said) in [
        ("pt-BR", "Portuguese (pt-BR)"),
        ("de-CH", "German (de-CH)"),
        ("EN-us", "English (EN-us)"),
        ("zh-Hant-TW", "Chinese (zh-Hant-TW)"),
        ("nb", "Norwegian (nb)"),
        ("nn-NO", "Norwegian (nn-NO)"),
    ] {
        assert_eq!(language_name(tag), said);
    }
}

#[test]
fn a_tag_that_names_no_language_of_the_registry_is_said_as_it_is() {
    for tag in ["tlh", "eng", "deu-DE", "iw", "-en", ""] {
        assert_eq!(language_name(tag), tag);
    }
}

#[test]
fn a_tag_names_english_whatever_more_it_says() {
    for tag in ["en", "EN", "en-US", "en-GB-oxendict"] {
        assert!(is_english(tag), "{tag}");
    }
    for tag in ["eng", "de-EN", "enm", ""] {
        assert!(!is_english(tag), "{tag}");
    }
}
