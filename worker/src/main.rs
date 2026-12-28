//! The Xynolog Worker: it claims the jobs of each knowledge base its document
//! names, to annotate a resource, to write one and to give one its text, and
//! does each with a model or with the programs that read files, as
//! protocol/contract/WORKER-SERVICE.md states it.
//!
//! It is started with the path of its configuration document (`--config`),
//! the key it signs in with at every knowledge base
//! (`XYNOLOG_OIDC_CLIENT_KEY`), and the variable each engine's `apiKeyEnv`
//! names. Everything it is started with is read, each program that is to read
//! a file has said which it is, and its health port is taken, before anything
//! is dialled, so a Worker that cannot start says so while an operator is
//! watching it boot: one refusal on stderr, and status 1. Once it has started,
//! everything it writes is its log, on stdout.
//!
//! It works at every knowledge base at once, apart from every other
//! (`knowledge_base`), and answers for its health once one is confirmed. Told
//! to stop, each engine gives back the job it holds, and the status is 0. Refused
//! by every knowledge base, it has nothing left to do, and the status is 1,
//! for whatever supervises it to start it again with a document or a grant
//! that has changed.

#![forbid(unsafe_code)]

mod agent;
mod config;
mod engine;
mod held_job;
mod interruptions;
mod knowledge_base;
mod said;
mod telemetry;
#[cfg(test)]
mod tests;
mod unserved;

use std::env::{self, VarError};
use std::io;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::Arc;

use futures::future::join_all;
use serde_json::{Value, json};
use tokio::sync::{Semaphore, watch};
use tokio_util::sync::CancellationToken;
use xynolog::client::{ClientOptions, XynologClient};
use xynolog::identity::kb_did;
use xynolog::service_texts::{
    worker_messages_boot_cannot_listen, worker_messages_boot_none_admits,
};
use xynolog::timing::{ClientTiming, TransportTiming};
use xynolog::transport::Transport;
use xynolog::types::{
    KbDid, WorkerConfig, WorkerEngineConfig, WorkerHealth, WorkerKnowledgeBaseConfig,
};
use xynolog_core::config::{Document, path_from_args, read};
use xynolog_http_transport::agent::AgentToken;
use xynolog_http_transport::content::HttpContentTransport;
use xynolog_http_transport::service_account::ServiceToken;
use xynolog_inference_drivers::factory::InferenceDriver;
use xynolog_pdf_text::extraction::{PdfExtractor, ReadsPdfs};
use xynolog_pdfium_reader::PdfiumReader;
use xynolog_service::health::bind_health;
use xynolog_service::knowledge_base::{Unconfirmed, confirmed_at_the_gateway};
use xynolog_service::program;
use xynolog_service::stopping::told_to_stop;
use xynolog_service::stream;
use xynolog_tesseract::TesseractEngine;
use xynolog_typst::TypstCompiler;

use crate::config::{SigningKey, StatedDocument};
use crate::engine::{ListedEngine, There};
use crate::knowledge_base::KnowledgeBase;
use crate::unserved::Unserved;

// jemalloc, whose count of what is in use the heap gauge reads.
#[global_allocator]
static ALLOCATOR: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

const DOCUMENT: Document = Document {
    service: "worker",
    schema: "WorkerConfig",
};

/// Where the image has the compiler a generation's PDF is made with.
const TYPST: &str = "/usr/local/bin/typst";

/// Where the image has the program that opens a PDF.
const PDFIUM: &str = "/usr/local/bin/xynolog-pdfium";

/// The program that reads the pixels of an image, which is found on the path
/// the Worker is started with (W5).
const TESSERACT: &str = "tesseract";

/// How many programs are under way at once that open a document or compile
/// one, whichever engine or knowledge base each is for. One may use three
/// quarters of the memory a Worker is given, and the rest is the Worker's own.
const PROGRAMS_AT_ONCE: usize = 1;

/// A knowledge base of the document, as the service is started for it.
struct Entry {
    stated: WorkerKnowledgeBaseConfig,
    kb: KbDid,
    /// Its engines, in its order.
    engines: Vec<ListedEngine<InferenceDriver>>,
}

/// Everything the Worker is started with, read and refused before anything is
/// dialled.
struct Started {
    document: WorkerConfig,
    key: SigningKey,
    entries: Vec<Entry>,
    compiler: Arc<TypstCompiler>,
    readers: Arc<dyn ReadsPdfs>,
}

fn main() {
    xynolog_bounded_program::hide_from_its_user().expect("a process may hide itself");
    program::exit_with(boot);
}

/// What a variable was set to: nothing is not a value.
fn set(read: Result<String, VarError>) -> Option<String> {
    read.ok().filter(|value| !value.is_empty())
}

/// Where `program` is, by the path this process was started with: in the first
/// of its directories that has it. Where none has, starting what this answers
/// fails, and says that it is not there.
fn on_the_path(program: &str) -> PathBuf {
    let path = env::var_os(xynolog::service_environment::PATH).unwrap_or_default();
    let places: Vec<PathBuf> = env::split_paths(&path)
        .map(|directory| directory.join(program))
        .collect();
    let there = places.iter().find(|place| place.is_file());
    there
        .or(places.last())
        .expect("a path has a directory, though it be empty")
        .clone()
}

/// Read what the Worker is started with, in the order its refusals are
/// settled: the document, the key, and each engine, by its client or by the
/// programs it reads with.
async fn started() -> Result<Started, String> {
    let path = path_from_args(env::args().skip(1), &DOCUMENT).map_err(|e| e.to_string())?;
    let StatedDocument(document) = read(&path, &DOCUMENT).map_err(|e| e.to_string())?;
    config::each_served_once(&document)?;
    config::no_text_by_a_model(&document)?;
    let key = env::var(xynolog::service_environment::XYNOLOG_OIDC_CLIENT_KEY);
    let key = SigningKey::of(set(key))?;
    let turns = Arc::new(Semaphore::new(PROGRAMS_AT_ONCE));
    let compiler = TypstCompiler::running(PathBuf::from(TYPST), turns.clone());
    let readers = PdfExtractor::new(
        PdfiumReader::running(PathBuf::from(PDFIUM), turns.clone()),
        TesseractEngine::running(on_the_path(TESSERACT), turns),
    );
    let engines = config::engines(&document, |name| set(env::var(name)), &readers).await?;
    let stated = document.knowledge_bases.iter().cloned();
    let entries = stated
        .zip(engines)
        .map(|(stated, engines)| {
            let kb = kb_did(&stated.domain).map_err(|e| e.to_string())?;
            let engines = stated.engines.iter().zip(engines);
            let engines = engines.map(|(stated, with)| ListedEngine::new(stated, with));
            let engines = engines.collect();
            Ok(Entry {
                stated,
                kb,
                engines,
            })
        })
        .collect::<Result<_, String>>()?;
    Ok(Started {
        document,
        key,
        entries,
        compiler: Arc::new(compiler),
        readers: Arc::new(readers),
    })
}

fn boot() -> Result<i32, String> {
    // Its programs are asked which they are before anything of the service runs, so that a refusal is all there is of it.
    let started = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("cannot start the runtime: {e}"))?
        .block_on(started())?;
    xynolog_logging::initialize(started.document.log_level, started.document.log_format);
    // It serves several knowledge bases, so what it exports is under none: each signal of a job names that job's.
    program::run(DOCUMENT.service, None, serve(started))
}

/// What each life of the agent, at any knowledge base, is lived with.
struct Means {
    key: SigningKey,
    http: reqwest::Client,
    timing: TransportTiming,
    client_timing: ClientTiming,
    compiler: Arc<TypstCompiler>,
    readers: Arc<dyn ReadsPdfs>,
}

/// Work at every knowledge base until the process is told to stop, or every
/// one has refused it: the status it exits with.
async fn serve(started: Started) -> Result<i32, String> {
    let Started {
        document,
        key,
        entries,
        compiler,
        readers,
    } = started;
    let stopping = told_to_stop().map_err(|e| e.to_string())?;

    let (confirming, mut first_confirmed) = watch::channel(false);
    let served: Arc<[KnowledgeBase<InferenceDriver>]> = entries
        .iter()
        .map(|entry| KnowledgeBase::new(entry.stated.domain.clone(), confirming.clone()))
        .collect();

    // Taken before anything is dialled: a Worker that cannot listen on it has signed in nowhere.
    let cannot_listen = |e: io::Error| {
        worker_messages_boot_cannot_listen(&document.port.to_string(), &e.to_string())
    };
    let health = {
        let served = served.clone();
        bind_health(document.port, move || health_of(&served)).map_err(cannot_listen)?
    };

    let means = Means {
        key,
        http: program::http_client()?,
        timing: TransportTiming::default(),
        client_timing: ClientTiming::default(),
        compiler,
        readers,
    };
    let working = join_all(entries.iter().zip(&*served).map(|(entry, knowledge_base)| {
        knowledge_base.served(means.timing.reconnect, &stopping, || {
            life(entry, knowledge_base, &means, &stopping)
        })
    }));
    let saying_it_stops = async {
        stopping.cancelled().await;
        xynolog_logging::info("Shutting down", json!({}));
        std::future::pending::<()>().await;
    };
    let mut working = pin!(async {
        tokio::select! {
            biased;
            () = saying_it_stops => {}
            _ = working => {}
        }
    });

    let serving = tokio::select! {
        biased;
        () = working.as_mut() => None,
        first = first_confirmed.wait_for(|confirmed| *confirmed) => {
            first.expect("each knowledge base holds the sender");
            Some(health.serve().map_err(cannot_listen))
        }
    };
    match serving {
        None => {}
        Some(Ok(serving)) => {
            xynolog_logging::info("Health endpoint ready", json!({ "port": document.port }));
            working.await;
            serving.close().await;
        }
        Some(Err(refusal)) => {
            // Each knowledge base is stopped as for a signal, before the Worker says why it ends.
            stopping.cancel();
            working.await;
            return Err(refusal);
        }
    }
    if stopping.is_cancelled() {
        Ok(0)
    } else if *confirming.borrow() {
        Ok(1)
    } else {
        Err(worker_messages_boot_none_admits())
    }
}

/// What the health endpoint answers: each knowledge base, in the document's
/// order.
fn health_of(served: &[KnowledgeBase<InferenceDriver>]) -> Value {
    let each = served.iter().map(KnowledgeBase::health).collect();
    let health = WorkerHealth::new(each);
    serde_json::to_value(health).expect("a health reply is written")
}

/// One life of the agent at the knowledge base `entry` names: it signs in
/// afresh, asks which knowledge base it is at, and works there over a stream
/// of its own, until `stopping` is cancelled.
async fn life(
    entry: &Entry,
    knowledge_base: &KnowledgeBase<InferenceDriver>,
    means: &Means,
    stopping: &CancellationToken,
) -> Result<(), Unserved> {
    let Entry {
        stated,
        kb,
        engines: listed,
    } = entry;
    let engines: Vec<Value> = stated
        .engines
        .iter()
        .map(|stated| match stated {
            WorkerEngineConfig::WorkerModelEngineConfig(stated) => json!({
                "provider": stated.engine.provider,
                "model": stated.engine.model,
                "jobs": stated.jobs,
            }),
            WorkerEngineConfig::WorkerReaderEngineConfig(stated) => json!({
                "reads": stated.reads,
            }),
        })
        .collect();
    xynolog_logging::info(
        "Starting the agent",
        json!({ "domain": stated.domain, "baseUrl": stated.gateway_url, "engines": engines }),
    );

    let account = means.key.account(&stated.identity);
    let account = Arc::new(ServiceToken::new(
        account,
        means.http.clone(),
        &means.timing,
    ));
    let signing_in = AgentToken::sign_in(
        &stated.gateway_url,
        account,
        means.http.clone(),
        &means.timing,
        None,
    );
    let Some(signed_in) = stopping.run_until_cancelled(signing_in).await else {
        return Ok(());
    };
    let agent = signed_in.map_err(|failure| agent::unsigned(&failure))?;

    // Asked on a stream that names no request: nothing is claimed of a knowledge base that is another.
    let answered = confirmed_at_the_gateway(
        &agent,
        &means.http,
        &means.timing,
        means.client_timing,
        &stated.domain,
        stopping,
    );
    match answered.await {
        Ok(true) => {}
        Ok(false) => return Ok(()),
        Err(Unconfirmed::Refused(said)) => return Err(Unserved::Refused(said)),
        Err(Unconfirmed::Unanswered(said)) => return Err(Unserved::Trouble(said)),
    }

    let transport = stream::naming(agent::channels(), &agent, &means.http, &means.timing);
    let there = Arc::new(There {
        client: Arc::new(XynologClient::new(
            transport.clone(),
            Arc::new(HttpContentTransport::new(&transport)),
            None,
            ClientOptions {
                timing: means.client_timing,
                cache_persistence: None,
            },
        )),
        kb: kb.clone(),
        domain: stated.domain.clone(),
        compiler: means.compiler.clone(),
        readers: means.readers.clone(),
        trouble: watch::Sender::new(None),
    });
    let engines: Vec<_> = listed
        .iter()
        .map(|engine| Arc::new(engine.at_work(&there.client)))
        .collect();
    knowledge_base.confirmed(agent.did(), engines.clone());
    let ended = agent::work(&there, &engines, stopping).await;
    transport.close().await;
    ended
}
