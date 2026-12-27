//! The Smelter: what follows the record, keeps the vector index in step with it,
//! and repairs what the index lost.
//!
//! protocol/contract/SMELTER.md states what it does, rule by rule. It follows
//! the record from `start` to `close`, by the rule every follower of the
//! record keeps (`xynolog_service::follower`): it starts once its stream
//! first opens, and sweeps the record each time the stream opens after a
//! drop. A resource the record holds and no cursor names at its start is
//! started by a reconcile. It answers no command.
//!
//! It reaches what it is handed (`Parts`): the index and the embedding
//! provider (`xynolog_vectors`), the Archivist's surface for a resource's
//! bytes and its anchored text's, its annotations and the record by position
//! (`xynolog_service::archivist`), the file its cursors are kept in, and
//! everything else through the transport. It knows no address.
//!
//! **It makes no text.** The text of a PDF, or of another file whose text is
//! not its bytes, is that resource's anchored text, which somebody adds. The
//! Smelter indexes the one that was read from the bytes the resource has, and
//! until there is one it decides nothing and leaves what the index holds.
//!
//! **The order it works in.** A resource's events are taken one run at a
//! time, in the order of the record, in a lane of the resource's own, and the
//! lanes work beside each other. Within a run, the `mark:added` events that
//! follow one another have one turn, so that the texts they quote are
//! embedded in one batch, and every other event has a turn of its own.
//! Nothing waits for more of them to arrive. The work a start plans takes its
//! turn in the same lanes.
//!
//! **What a start plans is looked at again where the record has moved.** A
//! reconcile plans from what it read, and does the work afterwards. A piece
//! of that work whose resource an event has arrived for since is not done as
//! it was planned: it asks the record again, and does what the record wants
//! now. One the record no longer wants is not done, and a line of the log
//! says so.
//!
//! **One resource is declined in one place.** `concluded::conclude` is the
//! only way a resource that has a text or never will is not indexed, and it
//! does what every such decision owes: a line of the log, always; and for a
//! decline, the points taken out and the decision signalled. Nothing outside
//! that module can make a `Concluded`.
//!
//! **A checksum is the SHA-256 of the bytes, in lower-case hex**, as the
//! Archivist writes the checksum of a representation. The points carry it,
//! and `smelt:settled` states it.

mod annotations;
mod concluded;
mod following;
mod indexing;
mod planned;
mod reconciling;

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, Weak};

use futures::FutureExt;
use serde_json::json;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use xynolog::bus::Bus;
use xynolog::channels::PERSISTED_EVENT_TYPES;
use xynolog::event_bus::EventBus;
use xynolog::timing::ClientTiming;
use xynolog::transport::Transport;
use xynolog::types::{
    ConnectionState, FollowerFollowing, KbDid, ResourceId, SmeltSettledReason, SmelterHealth,
    SmelterHealthIndex, SmelterHealthReconcile, SmelterHealthReconcilePhase,
    SmelterReconcileSummary, StoredEventResponse,
};
use xynolog_core::streams::StreamName;
use xynolog_service::archivist::AnnotationReads;
use xynolog_service::content::{ContentReads, ContentUnread};
use xynolog_service::follower::{
    Cursors, Failure, Follower, OwnStart, Projection, Record, Unfinished, WithNoCursor,
};
use xynolog_text::Chunking;
use xynolog_vectors::embedding::EmbeddingProvider;
use xynolog_vectors::store::VectorStore;

use crate::applied::FOLLOWS;
use crate::failed::Failed;
use crate::record::{Reads, read_replies};
use crate::said;

/// How many pieces of planned work are under way at once: a start that finds
/// an empty index must not ask everything of the provider at once
/// (protocol/contract/SMELTER.md § Reconcile, "at most eight items at a
/// time").
pub const WAVE: usize = 8;

/// What a Smelter is made of, by kind: the index, the embedding provider and
/// the Archivist's surface. The binary names the drivers its configuration
/// asks for; a test names its own.
pub trait Kit: Send + Sync + 'static {
    type Index: VectorStore + 'static;
    type Provider: EmbeddingProvider + 'static;
    type Archivist: ContentReads + AnnotationReads + Record + 'static;
}

/// What a Smelter is handed. The index is connected, and the transport's
/// stream names what a Smelter reads (`channels`), before it starts. Nothing
/// it is handed is closed by it: each is whoever made it's to close.
pub struct Parts<K: Kit> {
    pub index: Arc<K::Index>,
    /// Shared with whatever else asks it: the index asks it how wide a vector
    /// is when the index is made.
    pub provider: Arc<K::Provider>,
    pub archivist: Arc<K::Archivist>,
    pub transport: Arc<dyn Transport>,
    /// How long a request it makes on the bus waits.
    pub timing: ClientTiming,
    pub cursors: Cursors,
    pub chunking: Chunking,
}

/// The channels a Smelter's stream names: every event of the record, whose
/// frames it reads, and the replies to what it asks of the record, which the
/// bus routes to the request that awaits each.
pub fn channels() -> Vec<&'static str> {
    let mut named: Vec<&'static str> = PERSISTED_EVENT_TYPES.to_vec();
    named.extend(read_replies());
    named
}

/// What a resource's text was read from.
struct Source {
    /// The checksum of the resource's bytes, and what they were read as.
    checksum: String,
    media_type: String,
    /// The checksum of its anchored text; `None` where the text is the bytes,
    /// decoded.
    anchored_text_checksum: Option<String>,
}

/// Bytes that were read and give no text to index, and why.
struct Declined {
    source: Source,
    reason: SmeltSettledReason,
}

/// What a resource that was to be indexed and was not came to.
enum Unindexed {
    Declined(Declined),
    Unread(ContentUnread),
}

/// How far a start's reconcile has got, and what it came to, beside the
/// count of events applied and the resources an event has been taken of since
/// the reconcile under way began to read (`None` while none is under way).
struct State {
    events_processed: u64,
    reconcile: SmelterHealthReconcile,
    moved: Option<BTreeSet<ResourceId>>,
}

struct Inner<K: Kit> {
    index: Arc<K::Index>,
    provider: Arc<K::Provider>,
    archivist: Arc<K::Archivist>,
    reads: Reads<K::Archivist>,
    chunking: Chunking,
    following: Follower<K::Archivist, Projector<K>>,
    /// Held by a reconcile from its first read to its summary: one asked for
    /// while another runs waits for it.
    reconciling: tokio::sync::Mutex<()>,
    state: Mutex<State>,
}

/// What the follower takes each run of a resource's log with: the Smelter,
/// as long as there is one.
struct Projector<K: Kit> {
    smelter: Weak<Inner<K>>,
}

impl<K: Kit> Projection for Projector<K> {
    async fn take(&self, run: &[StoredEventResponse]) -> Result<u64, Unfinished> {
        let Some(smelter) = self.smelter.upgrade() else {
            return Err(Unfinished {
                taken: 0,
                refused: 0,
                cause: Box::new(Failed::Stopping),
            });
        };
        smelter.take(run).await
    }

    async fn forget(&self, log: &StreamName) -> Result<(), Failure> {
        let smelter = self
            .smelter
            .upgrade()
            .ok_or_else(|| Box::new(Failed::Stopping) as Failure)?;
        smelter
            .forget(log)
            .await
            .map_err(|failed| Box::new(failed) as Failure)
    }
}

/// A Smelter, following from `start` until `close`.
pub struct Smelter<K: Kit> {
    inner: Arc<Inner<K>>,
    transport: Arc<dyn Transport>,
    stopping: CancellationToken,
    doing: Vec<JoinHandle<()>>,
}

impl<K: Kit> Smelter<K> {
    /// Start a Smelter of `parts`: every frame its transport delivers from
    /// now on is handed to it, in the order of delivery, and it starts
    /// following once its stream first opens.
    pub fn start(parts: Parts<K>) -> Smelter<K> {
        let Parts {
            index,
            provider,
            archivist,
            transport,
            timing,
            cursors,
            chunking,
        } = parts;
        let stopping = CancellationToken::new();
        let bus = Bus::new(transport.clone(), timing);
        let reads = Reads::new(bus, archivist.clone(), stopping.clone());
        let inner = Arc::new_cyclic(|smelter: &Weak<Inner<K>>| {
            let starting = smelter.clone();
            let own_start: OwnStart = Box::new(move |logs: BTreeSet<StreamName>| {
                let starting = starting.clone();
                async move {
                    let smelter = starting
                        .upgrade()
                        .ok_or_else(|| Box::new(Failed::Stopping) as Failure)?;
                    xynolog_logging::info(
                        "Starting by a reconcile the resources the record holds and no cursor names",
                        json!({"resources": logs.len()}),
                    );
                    // A reconcile that fails is a failure, and the follower starts them again.
                    smelter
                        .reconcile()
                        .await
                        .map(drop)
                        .map_err(|failed| Box::new(failed) as Failure)
                }
                .boxed()
            });
            let projector = Arc::new(Projector {
                smelter: smelter.clone(),
            });
            Inner {
                index,
                provider,
                archivist: archivist.clone(),
                reads,
                chunking,
                following: Follower::new(
                    archivist,
                    projector,
                    BTreeSet::from(FOLLOWS),
                    WithNoCursor::OwnStart(own_start),
                    cursors,
                ),
                reconciling: tokio::sync::Mutex::new(()),
                state: Mutex::new(State {
                    events_processed: 0,
                    reconcile: SmelterHealthReconcile::new(SmelterHealthReconcilePhase::Pending),
                    moved: None,
                }),
            }
        });

        // Every frame the transport delivers from here on is handed over as it is delivered, whatever its
        // channel: one stream, in the order of delivery.
        let delivered = Arc::new(EventBus::new());
        let mut frames = delivered.frames_among(PERSISTED_EVENT_TYPES);
        transport.bridge_into(delivered.clone());
        let mut doing = Vec::new();

        let hearing = inner.clone();
        doing.push(tokio::spawn(async move {
            // The bus frames are relayed into lives as long as its reader does.
            let _relayed = delivered;
            while let Some(carried) = frames.next().await {
                match carried {
                    Ok(Ok(frame)) => hearing.delivered(&frame),
                    Ok(Err(refusal)) => {
                        Inner::<K>::unrecorded(&refusal.channel, &refusal.to_string());
                    }
                    Err(lagged) => {
                        // Frames were let go of before they were read: the events among them are taken by a
                        // sweep. The stream did not drop, so no drop is counted.
                        xynolog_logging::warn(
                            "The Smelter fell behind its stream and frames were lost: the record is swept again",
                            json!({"error": format!("{lagged:?}")}),
                        );
                        hearing.following.reopened();
                    }
                }
            }
        }));

        let watching = inner.clone();
        let states = transport.state();
        doing.push(tokio::spawn(async move {
            // It starts following once its stream first opens, and sweeps the record each time the stream
            // opens after a drop.
            watching.following.watch(states).await;
        }));

        Smelter {
            inner,
            transport,
            stopping,
            doing,
        }
    }

    /// Stop: what it follows and what its lanes are doing ends, and its
    /// cursors are written. A reconcile under way is ended with them.
    pub async fn close(self) {
        self.stopping.cancel();
        for task in &self.doing {
            task.abort();
        }
        for task in self.doing {
            // Given up on purpose: its end says nothing.
            let _ = task.await;
        }
        self.inner.following.aclose().await;
    }

    /// How many events of the record it has applied since it started: of the
    /// kinds it does something with, and not refused. Planned work is not
    /// counted.
    pub fn events_processed(&self) -> u64 {
        self.inner.state().events_processed
    }

    /// How it follows the record, as its health answers it.
    pub fn following(&self) -> FollowerFollowing {
        self.inner.following.said()
    }

    /// How far the latest reconcile has got: `pending` until one begins.
    pub fn reconcile_state(&self) -> SmelterHealthReconcile {
        self.inner.state().reconcile.clone()
    }

    /// Its health, as the endpoint answers it, asked afresh each time it is
    /// called, for as long as whoever asks holds it: of the knowledge base
    /// `kb`, and with the index as it was held to its stamp when it started.
    /// What it answers is what the Smelter holds; nothing is asked of anything
    /// else to answer it.
    pub fn health(
        &self,
        kb: KbDid,
        index: SmelterHealthIndex,
    ) -> impl Fn() -> SmelterHealth + Send + Sync + 'static {
        let inner = self.inner.clone();
        let transport = self.transport.clone();
        move || {
            let stream: ConnectionState = *transport.state().borrow();
            let following = inner.following.said();
            let (events_processed, reconcile) = {
                let state = inner.state();
                (state.events_processed, state.reconcile.clone())
            };
            SmelterHealth::new(
                kb.clone(),
                stream,
                following,
                events_processed,
                reconcile,
                index.clone(),
            )
        }
    }

    /// Find where the index differs from the catalog, and mend it
    /// (protocol/contract/SMELTER.md § Reconcile): how a resource with no
    /// cursor starts. One asked for while another runs waits for it.
    pub async fn reconcile(&self) -> Result<SmelterReconcileSummary, Failed> {
        self.inner.reconcile().await
    }

    /// Wait until a sweep of the record has taken each resource up to what
    /// the record held: its start's reconcile among it.
    pub async fn swept(&self) {
        self.inner.following.swept().await;
    }

    /// Wait until every event it was handed is taken. What a test waits on: a
    /// Smelter that is following is never done.
    pub async fn settled(&self) {
        self.inner.following.settled().await;
    }
}

impl<K: Kit> Inner<K> {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .expect("no Smelter's state is left half-changed")
    }
}

/// How many points the index holds, for the gauge that reports it
/// (`xynolog.vector.index.size`). A count that fails is logged, and no
/// number is answered.
pub async fn points_held<S: VectorStore>(index: &S) -> Option<u64> {
    match index.count().await {
        Ok(count) => Some(count),
        Err(failure) => {
            xynolog_logging::warn(
                "Could not count the points of the vector index",
                json!({"error": said::words_of(&failure)}),
            );
            None
        }
    }
}
