//! What of the worker's configuration is the Worker's own: which fault an
//! engine is refused for, that it serves a knowledge base once, that no model
//! is to give a text, its key, and what each engine does its jobs with
//! (WORKER-SERVICE.md § Configuration).
//!
//! A secret is never in the document, which names the variable that holds
//! one. `main` alone reads the environment: what asks for a variable here is
//! handed the reading of one. A refusal names a member by its place in the
//! document, and never what a variable is named or holds.

use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;
use xynolog::Held;
use xynolog::service_texts::{
    worker_messages_boot_api_key_unnamed, worker_messages_boot_api_key_unset,
    worker_messages_boot_catalogue_refused, worker_messages_boot_domain_twice,
    worker_messages_boot_key_not_rsa, worker_messages_boot_key_unreadable,
    worker_messages_boot_key_unset, worker_messages_boot_provider_unmade,
    worker_messages_boot_reader_unready, worker_messages_boot_text_by_a_model,
};
use xynolog::types::{
    Fault, JobFilter, JobYield, WorkerConfig, WorkerEngineConfig, WorkerKnowledgeBaseConfig,
    WorkerKnowledgeBaseConfigIdentity, WorkerModelEngineConfig, WorkerReaderEngineConfig,
};
use xynolog_http_transport::service_account::{
    Credential, KeyCredential, KeyError, private_key_from_pem,
};
use xynolog_inference_drivers::factory::{FactoryError, InferenceDriver, create_inference_client};
use xynolog_pdf_text::extraction::{ReadsPdfs, Unready};
use xynolog_pdf_text::program::Installed;
use xynolog_worker_agent::engine::DoesWith;
use xynolog_worker_jobs::instrument::of_programs;

/// The document, as it is read. One that is at fault in an engine has the
/// fault of that engine's kind: an entry that states `reads` reads files, and
/// any other has a model (B2). The schema says so in words alone, and by it an
/// entry that is neither kind has the first one's fault.
#[derive(Deserialize)]
#[serde(transparent)]
pub(crate) struct StatedDocument(pub(crate) WorkerConfig);

impl Held for StatedDocument {
    fn fault_in(document: &mut Value) -> Option<Fault> {
        let fault = WorkerConfig::fault_in(document)?;
        let of_an_engine = fault.member.starts_with(ENGINES);
        let of_its_kind = of_an_engine.then(|| fault_of_an_engine(document));
        Some(of_its_kind.flatten().unwrap_or(fault))
    }
}

/// The way to the engines of a knowledge base.
const ENGINES: &str = "knowledgeBases.engines";

/// The first fault an engine of `document` has as one of its kind, in the
/// first knowledge base that has any. None where the engines themselves are
/// at fault, as where there are none.
fn fault_of_an_engine(document: &mut Value) -> Option<Fault> {
    let served = document.get_mut("knowledgeBases")?.as_array_mut()?;
    let at_fault = served
        .iter_mut()
        .find_map(|served| WorkerKnowledgeBaseConfig::fault_in(served).map(|_| served))?;
    let engines = at_fault.get_mut("engines")?.as_array_mut()?;
    let fault = engines.iter_mut().find_map(|engine| {
        if engine.get("reads").is_some() {
            WorkerReaderEngineConfig::fault_in(engine)
        } else {
            WorkerModelEngineConfig::fault_in(engine)
        }
    })?;
    let member = match fault.member.as_str() {
        "" => ENGINES.to_owned(),
        within => format!("{ENGINES}.{within}"),
    };
    Some(Fault { member, ..fault })
}

/// Refuse a document in which two knowledge bases name one domain.
pub(crate) fn each_served_once(document: &WorkerConfig) -> Result<(), String> {
    let domains = || document.knowledge_bases.iter().map(|named| &named.domain);
    for (later, domain) in domains().enumerate() {
        let earlier = domains().position(|named| named == domain);
        if let Some(earlier) = earlier.filter(|earlier| *earlier < later) {
            return Err(worker_messages_boot_domain_twice(
                &later.to_string(),
                &earlier.to_string(),
            ));
        }
    }
    Ok(())
}

/// Refuse a document in which an engine that has a model is to give a file
/// its text. That is read, and no model is asked for it.
pub(crate) fn no_text_by_a_model(document: &WorkerConfig) -> Result<(), String> {
    for (knowledge_base, served) in document.knowledge_bases.iter().enumerate() {
        for (engine, stated) in served.engines.iter().enumerate() {
            let WorkerEngineConfig::WorkerModelEngineConfig(stated) = stated else {
                continue;
            };
            if let Some(filter) = stated.jobs.iter().position(is_for_a_text) {
                return Err(worker_messages_boot_text_by_a_model(
                    &knowledge_base.to_string(),
                    &engine.to_string(),
                    &filter.to_string(),
                ));
            }
        }
    }
    Ok(())
}

fn is_for_a_text(filter: &JobFilter) -> bool {
    match filter {
        JobFilter::YieldJobFilter(filter) => filter.params.yields == JobYield::AnchoredText,
        JobFilter::MarkJobFilter(_) => false,
    }
}

/// The key the service signs in with at every knowledge base: an RSA key, as
/// the PEM it was read from.
pub(crate) struct SigningKey(String);

impl SigningKey {
    /// The key `pem` holds, where it was set.
    pub(crate) fn of(pem: Option<String>) -> Result<SigningKey, String> {
        let pem = pem.ok_or_else(worker_messages_boot_key_unset)?;
        match private_key_from_pem(&pem) {
            Ok(_) => Ok(SigningKey(pem)),
            Err(KeyError::NotPkcs8Pem) => Err(worker_messages_boot_key_unreadable()),
            Err(KeyError::NotRsa(_)) => Err(worker_messages_boot_key_not_rsa()),
        }
    }

    /// The account `identity` names, which the key proves the service to be.
    /// A key cannot be copied, so each account's is read again.
    pub(crate) fn account(&self, identity: &WorkerKnowledgeBaseConfigIdentity) -> Credential {
        let Ok(private_key) = private_key_from_pem(&self.0) else {
            unreachable!("it was read as a key before");
        };
        Credential::Key(Box::new(KeyCredential {
            issuer: identity.issuer.clone(),
            client_id: identity.client_id.clone(),
            private_key,
        }))
    }
}

/// For each knowledge base, in the document's order, what each of its engines
/// does its jobs with, in its own. An engine is refused by the first member
/// that names it.
///
/// Entries that state one model share its client. Those that read files do so
/// with `readers`, whose programs are run to say which they are (B9).
pub(crate) async fn engines(
    document: &WorkerConfig,
    set_to: impl Fn(&str) -> Option<String>,
    readers: &dyn ReadsPdfs,
) -> Result<Vec<Vec<Arc<DoesWith<InferenceDriver>>>>, String> {
    let catalogue = Path::new(&document.model_catalogue);
    let mut made: Vec<(&WorkerModelEngineConfig, Arc<InferenceDriver>)> = Vec::new();
    let mut of_each = Vec::new();
    for (knowledge_base, served) in document.knowledge_bases.iter().enumerate() {
        let mut engines = Vec::new();
        for (engine, stated) in served.engines.iter().enumerate() {
            let member = [knowledge_base.to_string(), engine.to_string()];
            engines.push(Arc::new(match stated {
                WorkerEngineConfig::WorkerModelEngineConfig(stated) => {
                    let known = made.iter().find(|(known, _)| one_engine(known, stated));
                    let model = match known {
                        Some((_, model)) => model.clone(),
                        None => {
                            let model = Arc::new(model_of(stated, &member, catalogue, &set_to)?);
                            made.push((stated, model.clone()));
                            model
                        }
                    };
                    DoesWith::Model {
                        engine: stated.engine.clone(),
                        model,
                    }
                }
                WorkerEngineConfig::WorkerReaderEngineConfig(_) => {
                    DoesWith::Programs(of_programs(ready(readers, &member).await?))
                }
            }));
        }
        of_each.push(engines);
    }
    Ok(of_each)
}

/// The programs of `readers`, for the engine that `[knowledge_base, engine]`
/// places in the document.
async fn ready(
    readers: &dyn ReadsPdfs,
    [knowledge_base, engine]: &[String; 2],
) -> Result<Vec<Installed>, String> {
    readers
        .programs()
        .await
        .map_err(|Unready { program, why }| {
            worker_messages_boot_reader_unready(knowledge_base, engine, program, &why.to_string())
        })
}

/// Whether two entries state one engine: everything but the jobs each is used
/// for is the same.
fn one_engine(one: &WorkerModelEngineConfig, other: &WorkerModelEngineConfig) -> bool {
    let WorkerModelEngineConfig {
        engine,
        jobs: _,
        base_url,
        api_key_env,
    } = one;
    (engine, base_url, api_key_env) == (&other.engine, &other.base_url, &other.api_key_env)
}

/// The client of the engine `stated`, which `[knowledge_base, engine]` places
/// in the document.
fn model_of(
    stated: &WorkerModelEngineConfig,
    [knowledge_base, engine]: &[String; 2],
    catalogue: &Path,
    set_to: impl Fn(&str) -> Option<String>,
) -> Result<InferenceDriver, String> {
    let api_key = stated
        .api_key_env
        .as_ref()
        .map(|name| {
            set_to(name).ok_or_else(|| worker_messages_boot_api_key_unset(knowledge_base, engine))
        })
        .transpose()?;
    create_inference_client(
        &stated.engine,
        &stated.base_url,
        api_key.as_deref(),
        catalogue,
    )
    .map_err(|refused| {
        let provider = stated.engine.provider.as_str();
        let why = xynolog_logging::chain(&refused);
        match refused {
            FactoryError::KeyRequired(_) => {
                worker_messages_boot_api_key_unnamed(knowledge_base, engine, provider, &why)
            }
            FactoryError::CatalogueRequired { .. } => worker_messages_boot_catalogue_refused(
                &catalogue.display().to_string(),
                knowledge_base,
                engine,
                &why,
            ),
            FactoryError::FeatureOff(_)
            | FactoryError::NotMade(_)
            | FactoryError::Unready { .. } => {
                worker_messages_boot_provider_unmade(knowledge_base, engine, provider, &why)
            }
        }
    })
}
