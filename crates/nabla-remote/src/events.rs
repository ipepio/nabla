//! Broadcast only projected events. Producers never await network consumers.
use crate::{Update, store::lock};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast::{self, error::RecvError};

#[derive(Clone)]
pub struct Events {
    seq: Arc<Mutex<u64>>,
    tx: broadcast::Sender<Arc<Update>>,
}
impl Default for Events {
    fn default() -> Self {
        Self {
            seq: Arc::default(),
            tx: broadcast::channel(128).0,
        }
    }
}
impl Events {
    pub fn has_listeners(&self) -> bool {
        self.tx.receiver_count() > 0
    }
    pub fn publish(&self, session: &str, event: Value) {
        if !self.has_listeners() {
            return;
        }
        let mut seq = lock(&self.seq);
        *seq = seq.wrapping_add(1);
        let _ = self.tx.send(Arc::new(Update {
            seq: *seq,
            session_id: session.to_owned(),
            event,
        }));
    }
    pub(crate) fn listen(&self) -> Subscription {
        Subscription {
            rx: self.tx.subscribe(),
            seq: self.seq.clone(),
        }
    }
}
pub(crate) struct Subscription {
    rx: broadcast::Receiver<Arc<Update>>,
    seq: Arc<Mutex<u64>>,
}
impl Subscription {
    pub async fn next(&mut self) -> Option<Arc<Update>> {
        match self.rx.recv().await {
            Ok(v) => Some(v),
            Err(RecvError::Lagged(_)) => {
                let seq = lock(&self.seq);
                self.rx = self.rx.resubscribe();
                Some(Arc::new(Update::resync(*seq)))
            }
            Err(RecvError::Closed) => None,
        }
    }
}
impl Update {
    pub(crate) fn resync(seq: u64) -> Self {
        Self {
            seq,
            session_id: String::new(),
            event: json!({"type":"resync_required"}),
        }
    }
}
