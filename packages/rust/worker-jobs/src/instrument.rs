//! What a job is done with, as its start, what it makes, and its completion or
//! its work's failure state it: the job's `instrument` (WORKER-SERVICE.md G6).
//!
//! It is one thing, the model of the engine that claimed the job, with those
//! of the job's settings that a request to the model carries; or, for an
//! engine that reads files, its programs. Who does the job is no part of it:
//! the token each message is sent under says that.

use std::collections::BTreeMap;

use xynolog::claims::HeldJob;
use xynolog::types::{Instrument, InstrumentSettingsValue, YieldJobParams};
use xynolog_inference::client::InferenceClient;
use xynolog_pdf_text::program::Installed;

use crate::generation::document::{temperature_asked, tokens_asked};
use crate::mark::unit::DETECTION_TEMPERATURE;

/// What `job` is done with, where `model` is asked.
///
/// The length asked for is stated of a document alone. A detection asks for
/// another with each piece, so it is no setting of the job. A job for a text
/// asks a model for nothing, and one handed to a model's engine is not done.
pub fn instrument(model: &impl InferenceClient, job: &HeldJob) -> Vec<Instrument> {
    let (temperature, max_tokens) = match job {
        HeldJob::Mark(_) => (Some(DETECTION_TEMPERATURE), None),
        HeldJob::Yield(job) => match job.description() {
            YieldJobParams::GenerationJobParams(params) => {
                (Some(temperature_asked(params)), Some(tokens_asked(params)))
            }
            YieldJobParams::AnchoredTextJobParams(_) => (None, None),
        },
    };
    let carried = [
        (
            "temperature",
            temperature.filter(|_| model.sends_temperature()),
        ),
        ("maxTokens", max_tokens.map(|tokens| tokens as f64)),
    ];
    let settings: BTreeMap<String, InstrumentSettingsValue> = carried
        .into_iter()
        .filter_map(|(name, set)| Some((name.to_owned(), InstrumentSettingsValue::Number(set?))))
        .collect();
    vec![Instrument {
        provider: Some(model.provider().as_str().to_owned()),
        settings: (!settings.is_empty()).then_some(settings),
        ..Instrument::new(model.model_id())
    }]
}

/// The programs a text was, or may be, read with.
pub fn of_programs(programs: Vec<Installed>) -> Vec<Instrument> {
    programs
        .into_iter()
        .map(|Installed { name, version }| Instrument {
            version: Some(version),
            ..Instrument::new(name)
        })
        .collect()
}
