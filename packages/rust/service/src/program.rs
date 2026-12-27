//! What every service's program is around its own start: how it ends
//! (`exit_with`), what it runs in (`run`), and the client it reaches
//! everything over HTTP with (`http_client`).
//!
//! The order a service starts in is its own, and is its `main.rs`'s to say.

use std::num::NonZeroUsize;
use std::time::Duration;
use xynolog::service_texts::service_environment_boot_refusals_line;
use xynolog::types::KbDid;
use xynolog_observability::telemetry;

/// How long what still runs is given once a service has ended.
const RUNTIME_ENDS_WITHIN: Duration = Duration::from_secs(1);

/// How long the last of what a service exports is given to be sent.
const TELEMETRY_ENDS_WITHIN: Duration = Duration::from_secs(2);

/// The program: `start`, and then the end of the process, with the status it
/// answers. A refusal to start is one line on stderr, and status 1.
pub fn exit_with(start: impl FnOnce() -> Result<i32, String>) -> ! {
    // Only a program that has one already refuses another, and it needs no other.
    let _ = rustls::crypto::ring::default_provider().install_default();
    std::process::exit(start().unwrap_or_else(|refusal| {
        eprintln!("{}", service_environment_boot_refusals_line(&refusal));
        1
    }))
}

/// What `serving` answers, run as `service`, by its one word, with its
/// telemetry under way. `kb` is the knowledge base it serves, and none for a
/// service of several.
///
/// It runs one thread for each CPU the process may use, by its cgroup's quota
/// and its affinity. That is stated, so that the runtime reads no variable for
/// it: what a service is given is all that sizes it.
pub fn run<T>(
    service: &'static str,
    kb: Option<&KbDid>,
    serving: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    telemetry::initialize(
        service,
        xynolog_core::spec::version(),
        kb.map(|kb| kb.as_str()),
    )?;
    let threads = std::thread::available_parallelism().map_or(1, NonZeroUsize::get);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(threads)
        .enable_all()
        .build()
        .map_err(|e| format!("cannot start the runtime: {e}"))?;
    let outcome = runtime.block_on(async {
        telemetry::register_supervisor_restarts();
        telemetry::sample_lag();
        serving.await
    });
    runtime.shutdown_timeout(RUNTIME_ENDS_WITHIN);
    telemetry::shutdown(TELEMETRY_ENDS_WITHIN);
    outcome
}

/// The client a service reaches everything over HTTP with: one, so that what
/// it reaches twice is reached on a connection it has.
pub fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .build()
        .map_err(|e| format!("cannot build the HTTP client: {e}"))
}
