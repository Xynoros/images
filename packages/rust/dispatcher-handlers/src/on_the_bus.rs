//! What the dispatcher says on the bus, and how it answers what it hears
//! there: each announcement and each notice its queue has it send, and the
//! replies the handlers owe a command. One that the gateway does not take is
//! logged, and what comes after it is sent. Each of the three runs until what
//! it reads from has ended.

use crate::admission::Vocabulary;
use crate::handlers::{Handlers, Reply};
use crate::queue::{Announcement, JobQueue, Notice};
use futures::StreamExt;
use serde_json::json;
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedReceiver;
use xynolog::bus::payload_of;
use xynolog::channels::{Channel, JobQueued};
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

/// Send each of `notices`, one after another.
pub async fn notify_each(transport: Arc<dyn Transport>, mut notices: UnboundedReceiver<Notice>) {
    while let Some(notice) = notices.recv().await {
        let event = match notice {
            Notice::Queued(event) => event,
            Notice::Concluded(conclusion) => {
                send(transport.as_ref(), Reply::concluding(&conclusion)).await;
                continue;
            }
        };
        let sent = match payload_of(&event) {
            Ok(payload) => {
                let job_id = payload.get("jobId").cloned();
                transport
                    .emit(JobQueued::NAME, payload, Envelope::default())
                    .await
                    .map_err(|error| (job_id, error))
            }
            Err(error) => Err((None, error)),
        };
        if let Err((job_id, error)) = sent {
            xynolog_logging::warn(
                "job:queued not sent",
                json!({ "component": "dispatcher", "jobId": job_id, "error": error.to_string() }),
            );
        }
    }
}

/// Answer each frame of `commands` as it comes, on a task of its own.
pub async fn answer_each<Q: JobQueue, V: Vocabulary>(
    transport: Arc<dyn Transport>,
    commands: Vec<Frames>,
    handlers: Arc<Handlers<Q, V>>,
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
        let handlers = handlers.clone();
        let transport = transport.clone();
        // In the trace the frame arrived in, so the replies are too.
        tokio::spawn(async move {
            let trace = frame.trace.clone();
            xynolog::trace::continuing(trace.as_ref(), async {
                for reply in handlers.handle(frame).await {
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
