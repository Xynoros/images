//! The language data this crate's languages.json pins: some for every
//! language the SDK knows, and all of it installed.

use serde_json::Value;
use std::collections::BTreeSet;
use std::process::Command;
use xynolog::locales::LOCALES;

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
