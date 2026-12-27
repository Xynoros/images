//! What the dispatcher says on the bus, and how it answers what it hears
//! there: each announcement its queue has it send, and the reply the handlers
//! owe a request. One that the gateway does not take is logged, and what comes
//! after it is sent. Both run until what they read from has ended.

use crate::archivist::Archivist;
use crate::handlers::{Handlers, Reply};
use crate::queue::{Announcement, JobQueue};
use futures::StreamExt;
use serde_json::json;
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedReceiver;
use xynolog::transport::{Frames, Transport};
use xynolog::types::{Envelope, JobId};

/// Tell everyone each of `announcements`, one after another, and answer
/// whether that is done. A message may be `largest` bytes.
pub async fn announce_each(
    transport: Arc<dyn Transport>,
    mut announcements: UnboundedReceiver<Announcement>,
    largest: usize,
) {
    while let Some(Announcement { said, is_done }) = announcements.recv().await {
        let done = announce(transport.as_ref(), Reply::announcing(&said), largest).await;
        let _ = is_done.send(done);
    }
}

/// Take each frame of `commands` as it comes, and answer it on a task of its
/// own, so none waits for the gateway to have taken the answer before.
pub async fn answer_each<Q: JobQueue, A: Archivist>(
    transport: Arc<dyn Transport>,
    commands: Vec<Frames>,
    handlers: Arc<Handlers<Q, A>>,
) {
    let mut frames = futures::stream::select_all(commands);
    while let Some(delivered) = frames.next().await {
        let frame = match delivered {
            Ok(Ok(frame)) => frame,
            Ok(Err(refusal)) => {
                xynolog_logging::error(
                    "A frame refused",
                    json!({ "component": "dispatcher", "channel": refusal.channel, "member": refusal.member, "reason": refusal.reason.as_str() }),
                );
                continue;
            }
            Err(lagged) => {
                xynolog_logging::error(
                    "Frames missed",
                    json!({ "component": "dispatcher", "missed": lagged.0 }),
                );
                continue;
            }
        };
        let trace = frame.trace.clone();
        let owed = handlers.take_in(frame);
        let transport = transport.clone();
        // In the trace the frame arrived in, so the reply is too.
        tokio::spawn(async move {
            xynolog::trace::continuing(trace.as_ref(), async {
                if let Some(reply) = owed.await {
                    send(transport.as_ref(), reply).await;
                }
            })
            .await
        });
    }
}

/// Tell everyone how a job stands, and answer whether that is done: the
/// gateway took it, or no message of `largest` bytes can carry it.
async fn announce(transport: &dyn Transport, announcement: Reply, largest: usize) -> bool {
    let unsaid = |job_id: Option<JobId>, why: String| {
        xynolog_logging::warn(
            "A job was not announced",
            json!({ "component": "dispatcher", "jobId": job_id, "error": why }),
        );
    };
    if !announcement.fits(largest) {
        let why = format!("it is larger than the {largest} bytes a message may be");
        unsaid(announcement.job_id, why);
        return true;
    }
    let sent = transport
        .emit(
            announcement.channel,
            announcement.payload,
            Envelope::default(),
        )
        .await;
    if let Err(error) = &sent {
        unsaid(announcement.job_id, error.to_string());
    }
    sent.is_ok()
}

/// Send `reply`, or, where it cannot be, what is sent in its place.
async fn send(transport: &dyn Transport, reply: Reply) {
    let mut unsent = Some(reply);
    while let Some(mut reply) = unsent {
        let envelope = Envelope {
            correlation_id: reply.correlation_id.clone(),
            scope: None,
        };
        let payload = std::mem::take(&mut reply.payload);
        let Err(error) = transport.emit(reply.channel, payload, envelope).await else {
            return;
        };
        let why = error.to_string();
        xynolog_logging::error(
            "A reply was not sent",
            json!({
                "component": "dispatcher",
                "channel": reply.channel,
                "correlationId": reply.correlation_id,
                "jobId": reply.job_id,
                "error": why,
            }),
        );
        unsent = reply.unsent(&why);
    }
}
