//! The language data this crate's languages.json pins: some for every
//! language the SDK knows, all of it installed, and each file credited.

use serde_json::Value;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use tokio::sync::Semaphore;
use xynolog::locales::LOCALES;
use xynolog_pdf_text::language::Language;
use xynolog_pdf_text::ocr_engine::OcrEngine;
use xynolog_tesseract::TesseractEngine;

/// Chinese in traditional characters: the one language with data of its own
/// that is no language of the SDK's.
const TRADITIONAL_CHINESE: &str = "zh-Hant";

/// The English data, which Alpine installs and languages.json does not pin.
const ENGLISH: &str = "eng";

fn pin() -> Value {
    serde_json::from_str(include_str!("../languages.json")).expect("languages.json is JSON")
}

fn keys(of: &Value) -> BTreeSet<String> {
    let of = of.as_object().expect("languages.json has an object here");
    of.keys().cloned().collect()
}

/// Every name of data that some language is read with.
fn named(pin: &Value) -> BTreeSet<String> {
    let languages = pin["languages"].as_object().expect("it names languages");
    languages
        .values()
        .flat_map(|data| data.as_array().expect("a language names its data"))
        .map(|name| name.as_str().expect("data has a name").to_owned())
        .collect()
}

#[test]
fn every_language_the_sdk_knows_has_data_and_no_other_has() {
    let mut known: BTreeSet<String> = LOCALES
        .iter()
        .map(|locale| locale.code.to_owned())
        .collect();
    known.insert(TRADITIONAL_CHINESE.to_owned());
    assert_eq!(keys(&pin()["languages"]), known);
    // And the engine finds it by a tag that names the language.
    let turns = Arc::new(Semaphore::new(1));
    let engine = TesseractEngine::running(PathBuf::from("/usr/bin/tesseract"), turns);
    for tag in &known {
        let language = Language::named(tag).unwrap_or_else(|| panic!("{tag} names none"));
        assert!(engine.data_for(language).is_some(), "{tag}");
    }
}

#[test]
fn every_file_is_some_language_s_and_only_the_english_one_is_not_pinned() {
    let pin = pin();
    let mut data = keys(&pin["files"]);
    assert!(
        data.insert(ENGLISH.to_owned()),
        "the English data is pinned"
    );
    assert_eq!(data, named(&pin));
}

#[test]
fn the_worker_s_notice_credits_every_file_and_no_other() {
    let notice = include_str!("../../../../worker/NOTICE");
    let (_, entry) = notice
        .split_once("\n  tessdata-fast ")
        .expect("NOTICE has an entry for the files");
    let (_, listed) = entry
        .split_once("LICENSE):\n")
        .expect("the entry lists them after their license");
    let (listed, _) = listed.split_once("\n\n").expect("the entry ends");
    let credited: BTreeSet<String> = listed
        .split('(')
        .skip(1)
        .filter_map(|rest| rest.split_once(')'))
        .flat_map(|(names, _)| names.split(','))
        .map(|name| name.trim().to_owned())
        .collect();
    assert_eq!(credited, keys(&pin()["files"]));
}

#[test]
fn the_program_has_all_of_it() {
    let listed = Command::new("/usr/bin/tesseract")
        .arg("--list-langs")
        .output()
        .expect("the program runs");
    let listed = String::from_utf8(listed.stdout).expect("it lists its data as text");
    let has: BTreeSet<&str> = listed.lines().skip(1).collect();
    let pin = pin();
    let missing: Vec<String> = named(&pin)
        .into_iter()
        .filter(|name| !has.contains(name.as_str()))
        .collect();
    assert!(missing.is_empty(), "no data for {missing:?}: {listed}");
}
