//! What of the document and the environment is the Worker's own to settle. The
//! whole of each refusal, and their order, is `tests/boot.rs`'s.

use std::sync::Arc;

use serde_json::{Value, json};
use xynolog::read_as;
use xynolog::service_tables::inference_provider_keys;
use xynolog::service_texts::{
    worker_messages_boot_api_key_unnamed, worker_messages_boot_api_key_unset,
    worker_messages_boot_domain_twice, worker_messages_boot_key_not_rsa,
    worker_messages_boot_key_unreadable, worker_messages_boot_key_unset,
    worker_messages_boot_provider_unmade, worker_messages_boot_reader_unready,
    worker_messages_boot_text_by_a_model, worker_messages_factory_key_required,
    worker_messages_factory_not_made,
};
use xynolog::types::{Fault, FrameRefusalReason, InferenceProvider, WorkerConfig};
use xynolog_http_transport::service_account::Credential;
use xynolog_inference::client::InferenceClient;
use xynolog_inference_drivers::factory::InferenceDriver;
use xynolog_pdf_text::program::ProgramFailed;
use xynolog_pdf_text::scripted::ScriptedTexts;
use xynolog_worker_agent::engine::DoesWith;
use xynolog_worker_agent::testing::{both_programs, generations, texts};

use crate::config::{SigningKey, StatedDocument, each_served_once, engines, no_text_by_a_model};
use crate::tests::{able_to_ask, made};

const SECRET: &str = "sk-a-secret";

fn engine(provider: &str, model: &str) -> Value {
    json!({
        "engine": { "provider": provider, "model": model },
        "jobs": [generations()],
        "baseUrl": "http://127.0.0.1:1",
    })
}

/// An engine that reads files.
fn reading() -> Value {
    json!({ "reads": ["application/pdf"] })
}

fn keyed(mut engine: Value, variable: &str) -> Value {
    engine["apiKeyEnv"] = json!(variable);
    engine
}

fn at(domain: &str, engines: &[Value]) -> Value {
    json!({
        "domain": domain,
        "gatewayUrl": "http://gateway:4000",
        "identity": { "issuer": "http://issuer:8080/realms/xynolog", "clientId": "xynolog-worker" },
        "engines": engines,
    })
}

fn stated(knowledge_bases: &[Value]) -> Value {
    json!({
        "knowledgeBases": knowledge_bases,
        "modelCatalogue": "/there/is/no/catalogue.json",
        "port": 24100,
        "logLevel": "info",
        "logFormat": "json",
    })
}

fn document(knowledge_bases: &[Value]) -> WorkerConfig {
    serde_json::from_value(stated(knowledge_bases)).expect("a document")
}

/// What each engine of `document` does its jobs with, where each of `set` is
/// set and every program that reads a file is there.
async fn engines_of(
    document: &WorkerConfig,
    set: &'static [&'static str],
) -> Result<Vec<Vec<Arc<DoesWith<InferenceDriver>>>>, String> {
    engines(document, holding(set), &ScriptedTexts::default()).await
}

fn model_of(with: &DoesWith<InferenceDriver>) -> Arc<InferenceDriver> {
    match with {
        DoesWith::Model { model, .. } => model.clone(),
        DoesWith::Programs(_) => panic!("it has a model"),
    }
}

/// An environment in which each of `set` is set to the secret.
fn holding(set: &'static [&'static str]) -> impl Fn(&str) -> Option<String> {
    move |name| set.contains(&name).then(|| SECRET.to_owned())
}

#[test]
fn an_engine_at_fault_is_refused_for_the_fault_of_its_own_kind() {
    let said = |knowledge_bases: &[Value]| {
        read_as::<StatedDocument>(stated(knowledge_bases))
            .err()
            .expect("it is refused")
    };
    let of = |engine: Value| said(&[at("a.example", &[reading(), engine])]);
    let mut addressed = reading();
    addressed["baseUrl"] = json!("http://provider");
    let mut idle = engine("ollama", "m");
    idle["jobs"] = json!([]);
    let malformed = |member: &str| fault(member, FrameRefusalReason::Malformed);
    for (engine, expected) in [
        (addressed, malformed("knowledgeBases.engines.baseUrl")),
        (
            json!({ "reads": ["text/markdown"] }),
            malformed("knowledgeBases.engines.reads"),
        ),
        (
            json!({ "reads": [] }),
            malformed("knowledgeBases.engines.reads"),
        ),
        (idle, malformed("knowledgeBases.engines.jobs")),
        (
            json!({}),
            fault("knowledgeBases.engines.engine", FrameRefusalReason::Lacks),
        ),
        (json!("ollama"), malformed("knowledgeBases.engines")),
    ] {
        assert_eq!(of(engine), expected);
    }
    // A fault that is met before an engine's is the document's, whatever its engines have.
    let wrong = json!({ "reads": [] });
    let mut nowhere = at("b.example", std::slice::from_ref(&wrong));
    nowhere["gatewayUrl"] = json!(null);
    assert_eq!(
        said(&[nowhere]),
        fault("knowledgeBases.gatewayUrl", FrameRefusalReason::Lacks)
    );
    assert_eq!(
        said(&[at("a.example", &[]), at("b.example", &[wrong])]),
        malformed("knowledgeBases.engines")
    );
}

/// What a document is said to be refused for.
fn fault(member: &str, reason: FrameRefusalReason) -> String {
    let member = member.to_owned();
    Fault { member, reason }.to_string()
}

#[test]
fn two_knowledge_bases_that_name_one_domain_are_refused_by_their_places() {
    let of = |domains: &[&str]| {
        let each: Vec<Value> = domains
            .iter()
            .map(|domain| at(domain, &[engine("ollama", "m")]))
            .collect();
        each_served_once(&document(&each))
    };
    assert_eq!(of(&["first.example", "second.example"]), Ok(()));
    for (domains, later, earlier) in [
        (["a.example", "a.example", "b.example"], "1", "0"),
        (["a.example", "b.example", "a.example"], "2", "0"),
        (["a.example", "b.example", "b.example"], "2", "1"),
    ] {
        assert_eq!(
            of(&domains),
            Err(worker_messages_boot_domain_twice(later, earlier))
        );
    }
}

#[test]
fn a_model_that_is_to_give_a_text_is_refused_by_its_filter_s_place() {
    let mut for_a_text = engine("ollama", "m");
    for_a_text["jobs"] = json!([generations(), texts()]);
    let stated = document(&[
        at("a.example", &[engine("ollama", "m")]),
        at("b.example", &[engine("ollama", "m"), reading(), for_a_text]),
    ]);
    assert_eq!(
        no_text_by_a_model(&stated),
        Err(worker_messages_boot_text_by_a_model("1", "2", "1"))
    );
    let without = document(&[at("a.example", &[engine("ollama", "m"), reading()])]);
    assert_eq!(no_text_by_a_model(&without), Ok(()));
}

/// Its programs are asked where an entry reads files, and then alone: a Worker
/// that reads none needs none (B9).
#[tokio::test]
async fn an_engine_that_reads_files_does_so_with_programs_that_say_which_they_are() {
    able_to_ask();
    let entries = [at("a.example", &[engine("ollama", "m"), reading()])];
    let made = engines_of(&document(&entries), &[]).await;
    let made = made.unwrap_or_else(|refusal| panic!("{refusal}"));
    let [asks, reads] = &made[0][..] else {
        panic!("one for each entry")
    };
    assert!(matches!(&**asks, DoesWith::Model { .. }));
    let DoesWith::Programs(programs) = &**reads else {
        panic!("it has no model")
    };
    assert_eq!(json!(programs), both_programs());

    let unready = |document: WorkerConfig| async move {
        let readers = ScriptedTexts::default().unready(
            "tesseract",
            ProgramFailed::Unstarted("it is not there".to_owned()),
        );
        engines(&document, holding(&[]), &readers).await.map(|_| ())
    };
    let why = ProgramFailed::Unstarted("it is not there".to_owned());
    assert_eq!(
        unready(document(&entries)).await,
        Err(worker_messages_boot_reader_unready(
            "0",
            "1",
            "tesseract",
            &why.to_string()
        ))
    );
    let none_reads = document(&[at("a.example", &[engine("ollama", "m")])]);
    assert_eq!(unready(none_reads).await, Ok(()));
}

#[tokio::test]
async fn each_engine_has_a_client_in_its_entry_s_order_and_entries_that_state_one_engine_share_it()
{
    able_to_ask();
    let mut reached_elsewhere = engine("ollama", "gemma2:27b");
    reached_elsewhere["baseUrl"] = json!("http://127.0.0.1:3");
    let mut for_other_jobs = engine("ollama", "gemma2:27b");
    for_other_jobs["jobs"] =
        json!([{ "jobType": "mark", "params": { "motivation": "commenting" } }]);
    let document = document(&[
        at(
            "a.example",
            &[
                keyed(engine("anthropic", "claude-test"), "FIRST_KEY"),
                engine("ollama", "gemma2:27b"),
            ],
        ),
        at(
            "b.example",
            &[
                // The same model, asked with another key: another engine.
                keyed(engine("anthropic", "claude-test"), "SECOND_KEY"),
                for_other_jobs,
                reached_elsewhere,
            ],
        ),
    ]);
    let made = engines_of(&document, &["FIRST_KEY", "SECOND_KEY"]).await;
    let made: Vec<Vec<Arc<InferenceDriver>>> = made
        .unwrap_or_else(|refusal| panic!("{refusal}"))
        .iter()
        .map(|each| each.iter().map(|with| model_of(with)).collect())
        .collect();
    let named: Vec<Vec<(InferenceProvider, &str)>> = made
        .iter()
        .map(|each| {
            each.iter()
                .map(|model| (model.provider(), model.model_id()))
                .collect()
        })
        .collect();
    let (claude, gemma) = (
        (InferenceProvider::Anthropic, "claude-test"),
        (InferenceProvider::Ollama, "gemma2:27b"),
    );
    assert_eq!(named, [vec![claude, gemma], vec![claude, gemma, gemma]]);
    assert!(Arc::ptr_eq(&made[0][1], &made[1][1]));
    assert!(!Arc::ptr_eq(&made[0][0], &made[1][0]));
    assert!(!Arc::ptr_eq(&made[0][1], &made[1][2]));
}

#[tokio::test]
async fn an_engine_s_key_that_is_not_set_is_refused_by_the_member_that_named_it_and_its_name_is_not_said()
 {
    able_to_ask();
    let document = document(&[
        at(
            "a.example",
            &[
                engine("ollama", "m"),
                keyed(engine("anthropic", "c"), "FIRST_KEY"),
            ],
        ),
        at(
            "b.example",
            &[keyed(engine("anthropic", "d"), "SECOND_KEY")],
        ),
    ]);
    let refused = async |set| engines_of(&document, set).await.map(|_| ());
    assert_eq!(
        refused(&[]).await,
        Err(worker_messages_boot_api_key_unset("0", "1"))
    );
    let second = refused(&["FIRST_KEY"])
        .await
        .expect_err("its key is not set");
    assert_eq!(second, worker_messages_boot_api_key_unset("1", "0"));
    assert!(!second.contains("SECOND_KEY"), "{second}");
}

#[tokio::test]
async fn a_provider_that_takes_a_key_is_refused_where_its_engine_names_no_variable_for_one() {
    able_to_ask();
    let document = document(&[at("a.example", &[engine("anthropic", "claude-test")])]);
    let keys = inference_provider_keys().expect("Protocol's table of them");
    let mut providers = keys.providers.iter();
    let anthropic = providers.find(|(named, _)| named.as_str() == "anthropic");
    let called = &anthropic.expect("its row").1.called;
    assert_eq!(
        engines_of(&document, &[]).await.map(|_| ()),
        Err(worker_messages_boot_api_key_unnamed(
            "0",
            "0",
            "anthropic",
            &worker_messages_factory_key_required(called)
        ))
    );
}

/// Every provider of Protocol's but those whose drivers the Worker is built
/// with, each with a key: what is refused is the provider.
#[tokio::test]
async fn a_provider_no_client_is_made_of_is_refused_by_its_name() {
    able_to_ask();
    let keys = inference_provider_keys().expect("Protocol's table of them");
    let mut unmade: Vec<&str> = keys.providers.keys().map(|named| named.as_str()).collect();
    unmade.retain(|provider| {
        !["anthropic", "google", "ollama", "openai", "together"].contains(provider)
    });
    assert!(!unmade.is_empty());
    for provider in unmade {
        let refused = keyed(engine(provider, "a-model"), "FIRST_KEY");
        let document = document(&[at("a.example", &[engine("ollama", "m"), refused])]);
        assert_eq!(
            engines_of(&document, &["FIRST_KEY"]).await.map(|_| ()),
            Err(worker_messages_boot_provider_unmade(
                "0",
                "1",
                provider,
                &worker_messages_factory_not_made(provider)
            ))
        );
    }
}

#[test]
fn the_key_is_an_rsa_key_and_anything_else_is_refused_for_what_it_is() {
    let refused = |pem: Option<&str>| SigningKey::of(pem.map(str::to_owned)).map(|_| ());
    assert_eq!(refused(None), Err(worker_messages_boot_key_unset()));
    assert_eq!(
        refused(Some("not a key at all")),
        Err(worker_messages_boot_key_unreadable())
    );
    let elliptic = made(&["EC", "-pkeyopt", "ec_paramgen_curve:P-256"]);
    assert_eq!(
        refused(Some(&elliptic)),
        Err(worker_messages_boot_key_not_rsa())
    );
    let rsa = made(&["RSA", "-pkeyopt", "rsa_keygen_bits:2048"]);
    assert_eq!(refused(Some(&rsa)), Ok(()));
}

#[test]
fn the_account_at_each_knowledge_base_is_the_client_its_entry_names_at_the_issuer_it_names() {
    let pem = made(&["RSA", "-pkeyopt", "rsa_keygen_bits:2048"]);
    let key = SigningKey::of(Some(pem)).unwrap_or_else(|refusal| panic!("{refusal}"));
    let stated = document(&[at("a.example", &[engine("ollama", "m")])]);
    let identity = &stated.knowledge_bases[0].identity;
    // Each life of the agent signs in with an account of its own.
    for _ in 0..2 {
        let Credential::Key(account) = key.account(identity) else {
            panic!("an account a key proves")
        };
        assert_eq!(
            (account.issuer.as_str(), account.client_id.as_str()),
            ("http://issuer:8080/realms/xynolog", "xynolog-worker")
        );
    }
}
