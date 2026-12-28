//! How large a message is, as the SDK's transport sends the gateway one.

use serde::Serialize;
use serde_json::Map;
use xynolog::types::BusEmitRequest;

/// How many bytes `value` is, written as a message's JSON is.
pub fn written(value: &impl Serialize) -> usize {
    xynolog::json_number::to_string(value)
        .expect("a message holds only finite numbers")
        .len()
}

/// How many bytes the message is that carries `payload`: the body the SDK's
/// transport sends the gateway, whose client id is a UUID.
pub fn message(channel: &str, payload: &impl Serialize, correlation_id: Option<&str>) -> usize {
    let empty = Map::new();
    let around = written(&BusEmitRequest {
        channel: channel.to_owned(),
        payload: empty.clone(),
        scope: None,
        client_id: Some(uuid::Uuid::nil().to_string()),
        correlation_id: correlation_id.map(str::to_owned),
    }) - written(&empty);
    around + written(payload)
}
