//! An authenticated endpoint is an identity, not authorization. No Pi, Tauri or storage of conversations.
mod service;
pub use service::{ClientAction, Remote};
mod events;
mod network;
mod protocol;
pub use events::Events;
pub use iroh::EndpointId;
use network::Network;
pub use network::{Offer, Pending, Snapshot};
use serde_json::Value;
use std::{pin::Pin, sync::Arc};
pub type ResponseFuture = Pin<Box<dyn Future<Output = Result<Value, String>> + Send>>;
pub trait Handler: Send + Sync {
    fn handle(&self, call: Call) -> ResponseFuture;
}
pub type Sink = Arc<dyn Fn(EndpointId, Update) + Send + Sync>;
mod pairing;
mod store;
use pairing::Gate;
pub use protocol::{Call, MAX_FRAME, Scope, Target, Update};
pub use store::{Config, Peer};
use store::{Store, random};
#[cfg(test)]
mod tests;
