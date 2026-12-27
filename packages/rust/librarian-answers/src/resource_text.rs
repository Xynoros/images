//! A resource's text, read where its media type says the text is, and the
//! preview a search gives of it.

use std::fmt;

use xynolog::client::XynologClient;
use xynolog::media_types::{TextSource, text_source_of};
use xynolog::prelude::BrowseNamespace;
use xynolog::resources::{decode_representation, primary_representation};
use xynolog::types::{AnchoredTextAbsentKind, AnchoredTextAnswer, ResourceDescriptor};
use xynolog_service::content::ContentReads;

use crate::cut::first;
use crate::reads::{SmeltWaits, Unsignalled};
use crate::said;
use crate::settling::{Settling, decided_checksum};

/// How much of a resource's text a preview is, at most.
const PREVIEW_LENGTH: usize = 200;

/// A resource's text could not be read: its bytes, or its anchored text,
/// were not answered, its bytes are not the text they were served as, or the
/// wait for its anchored text failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextUnread(pub String);

impl fmt::Display for TextUnread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TextUnread {}

/// The media type of a resource's stored bytes. `None` where its description
/// does not say where they are stored.
fn stored_media_type(resource: &ResourceDescriptor) -> Option<&str> {
    let primary = primary_representation(resource)?;
    let stored = primary
        .storage_uri
        .as_ref()
        .is_some_and(|uri| !uri.is_empty());
    stored.then_some(primary.media_type.as_str())
}

/// Whether a resource's description says where its bytes are stored.
pub fn has_stored_bytes(resource: &ResourceDescriptor) -> bool {
    stored_media_type(resource).is_some()
}

/// The bytes of a resource, read once and decoded as the content type they
/// were served with says.
async fn decoded(
    resource: &ResourceDescriptor,
    content: &impl ContentReads,
) -> Result<String, TextUnread> {
    let served = content
        .read(&resource.id, None)
        .await
        .map_err(|unread| TextUnread(unread.to_string()))?;
    decode_representation(&served.data, &served.content_type)
        .map_err(|undecoded| TextUnread(undecoded.to_string()))
}

async fn asked(
    resource: &ResourceDescriptor,
    client: &XynologClient,
) -> Result<AnchoredTextAnswer, TextUnread> {
    client
        .browse
        .resource_anchored_text(&resource.id)
        .await
        .map_err(|unanswered| TextUnread(unanswered.to_string()))
}

/// The text of a resource's anchored text. Where the resource has none that
/// was read from the bytes it has, the Smelter's decision of exactly those
/// bytes is waited for, and the text asked for again, once: the Smelter
/// decides when the text is there. `None` where it still is not, and where
/// the resource can have none or the text says why there is none.
async fn derived(
    resource: &ResourceDescriptor,
    client: &XynologClient,
    settling: &mut Settling<'_, impl SmeltWaits>,
) -> Result<Option<String>, TextUnread> {
    let mut answer = asked(resource, client).await?;
    if let AnchoredTextAnswer::AnchoredTextAbsent(absent) = &answer
        && absent.kind == AnchoredTextAbsentKind::NotYet
        && let Some(checksum) = decided_checksum(resource)
    {
        match settling.decision(&resource.id, checksum).await {
            Ok(Some(_)) => answer = asked(resource, client).await?,
            Ok(None) | Err(Unsignalled::TimedOut) => {}
            Err(Unsignalled::Failed(said)) => return Err(TextUnread(said)),
        }
    }
    Ok(match answer {
        AnchoredTextAnswer::ExtractedText(extracted) => Some(extracted.text),
        AnchoredTextAnswer::ExtractionDeclined(_) | AnchoredTextAnswer::AnchoredTextAbsent(_) => {
            None
        }
    })
}

/// A resource's text: its bytes, where its media type says they are its
/// text, and its anchored text, where its text is derived. One that was just
/// added is waited for, out of what is left of `settling`.
///
/// `None` where its media type has no text, where it has no stored bytes,
/// and where its anchored text is not there. That is never the empty text.
pub async fn text_of(
    resource: &ResourceDescriptor,
    content: &impl ContentReads,
    client: &XynologClient,
    settling: &mut Settling<'_, impl SmeltWaits>,
) -> Result<Option<String>, TextUnread> {
    match stored_media_type(resource).map(text_source_of) {
        Some(TextSource::Decode) => decoded(resource, content).await.map(Some),
        Some(TextSource::Derived) => derived(resource, client, settling).await,
        Some(TextSource::None) | None => Ok(None),
    }
}

/// The start of the text of a resource whose bytes are its text, which are
/// read once.
///
/// The empty string for every other resource, whose bytes are not read.
/// `None` where the read or the decoding fails, which is logged: a preview
/// is beside an answer, and the resource is still found.
pub async fn preview_of(
    resource: &ResourceDescriptor,
    content: &impl ContentReads,
) -> Option<String> {
    match stored_media_type(resource).map(text_source_of) {
        Some(TextSource::Decode) => {}
        Some(TextSource::Derived | TextSource::None) | None => return Some(String::new()),
    }
    match decoded(resource, content).await {
        Ok(text) => Some(first(&text, PREVIEW_LENGTH).to_owned()),
        Err(unread) => {
            said::preview_unread(&resource.id, &unread).write();
            None
        }
    }
}
