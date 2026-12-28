//! What a driver learns once for every caller: its model's limits, and
//! whatever it learns with them.

use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};

use futures::FutureExt;
use futures::future::{BoxFuture, Shared};
use tokio::sync::watch;

use crate::error::InferenceError;

/// An asking, which every caller that asks meanwhile shares.
type Asking<T> = Shared<BoxFuture<'static, Result<T, InferenceError>>>;

/// One thing learned by asking, at the first call, and kept.
///
/// Callers that ask while it is being learned share the one asking. A
/// failure is not kept: the next call asks again, so an outage that passes
/// does not go on failing every later call.
///
/// The asking is no caller's own. A caller dropped while it waits leaves at
/// once, and the asking goes on for the others and for the next call.
pub struct Once<T> {
    learning: Arc<Learning<T>>,
}

struct Learning<T> {
    /// What was learned, once it is.
    known: watch::Sender<Option<T>>,
    /// The asking under way, if any. It is looked for, begun and ended, and
    /// what it learned is kept, while this is held.
    asking: Mutex<Option<Asking<T>>>,
}

impl<T> Default for Once<T> {
    fn default() -> Once<T> {
        Once {
            learning: Arc::new(Learning {
                known: watch::Sender::new(None),
                asking: Mutex::new(None),
            }),
        }
    }
}

impl<T> Learning<T> {
    fn asking(&self) -> MutexGuard<'_, Option<Asking<T>>> {
        self.asking
            .lock()
            .expect("no holder of what is learned panicked holding it")
    }
}

impl<T: Clone + Send + Sync + 'static> Once<T> {
    /// What was learned; or, where nothing is, what `learn` learns, asked
    /// once for every caller that asks while it is being learned.
    pub async fn get<F>(&self, learn: impl FnOnce() -> F) -> Result<T, InferenceError>
    where
        F: Future<Output = Result<T, InferenceError>> + Send + 'static,
    {
        let learned = {
            let mut asking = self.learning.asking();
            if let Some(known) = &*self.learning.known.borrow() {
                return Ok(known.clone());
            }
            let begin = || {
                let (learning, asked) = (Arc::clone(&self.learning), learn());
                // The asking ends in its own task, which keeps what it learned or forgets that it asked, whoever waits.
                let asked = tokio::spawn(async move {
                    let answered = asked.await;
                    let mut asking = learning.asking();
                    if let Ok(known) = &answered {
                        learning.known.send_replace(Some(known.clone()));
                    }
                    *asking = None;
                    drop(asking);
                    answered
                });
                async move { asked.await.expect("the asking runs to its end") }
                    .boxed()
                    .shared()
            };
            asking.get_or_insert_with(begin).clone()
        };
        learned.await
    }

    /// What was learned, once somebody has asked and it was. It asks nothing
    /// itself, and waits for as long as nobody learns it.
    pub async fn known(&self) -> T {
        let mut known = self.learning.known.subscribe();
        let known = known.wait_for(Option::is_some).await;
        let known = known.expect("what is learned is told by this").clone();
        known.expect("it was waited for")
    }
}
