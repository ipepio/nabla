//! An authenticated endpoint is an identity, not authorization. No Pi, Tauri or storage of conversations.
mod events;
mod protocol;
pub use events::Events;
pub use iroh::EndpointId;
mod pairing;
mod store;
use pairing::Gate;
pub use protocol::{Call, MAX_FRAME, Scope, Target, Update};
pub use store::{Config, Peer};
use store::{Store, random};
#[cfg(test)]
mod tests;
