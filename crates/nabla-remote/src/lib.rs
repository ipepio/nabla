//! An authenticated endpoint is an identity, not authorization. No Pi, Tauri or storage of conversations.
mod service;
pub use service::{ClientAction, Remote};
mod events;
mod folders;
pub use folders::{FolderChange, WorkspaceRoot, directory_identity};
mod network;
pub use network::FolderGrant;
mod protocol;
pub use events::Events;
pub use iroh::EndpointId;
use network::Network;
pub use network::{Offer, Pending, Snapshot};
use serde_json::Value;
use std::{pin::Pin, sync::Arc};
pub type ResponseFuture = Pin<Box<dyn Future<Output = Result<Value, String>> + Send>>;
pub trait Handler: Send + Sync {
    fn supports_tasks(&self) -> bool {
        false
    }
    fn supports_model_switch(&self) -> bool {
        false
    }
    fn supports_folders(&self) -> bool {
        false
    }
    fn folders(&self, _: FolderGrant, _: Call) -> ResponseFuture {
        Box::pin(async { Err("Permission denied".into()) })
    }
    /// Host-derived scope, not a wire field. Read and control may share a method
    /// without sharing the contents of a pending approval.
    fn handle(&self, scope: Scope, call: Call) -> ResponseFuture;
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
