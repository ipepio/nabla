//! A listener grants inbound access only. Linking a host as a client never grants the reverse direction.
use crate::{
    protocol::*,
    store::{lock, now},
    *,
};
use iroh::{
    Endpoint, EndpointAddr, EndpointId, RelayMap, RelayMode,
    endpoint::{Connection, presets},
};
use iroh_mdns_address_lookup::MdnsAddressLookup;
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::HashMap,
    io,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    sync::{Semaphore, oneshot},
    task::JoinHandle,
    time::timeout,
};

mod client;
mod server;
pub use server::FolderGrant;
const DIAL: Duration = Duration::from_secs(15);
const RPC: Duration = Duration::from_secs(45);
const PLATFORM: &str = std::env::consts::OS;
fn failure(_: impl std::fmt::Display) -> String {
    "Remote connection failed".into()
}
fn label(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 80 && !s.chars().any(char::is_control)
}
fn disconnect(c: &Connection) {
    c.close(0u32.into(), b"closed");
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    pub code: String,
    pub expires_at: u64,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pending {
    pub request_id: String,
    pub peer_id: EndpointId,
    pub name: String,
    pub platform: String,
    pub expires_at: u64,
}
#[derive(Default)]
struct Approval {
    gate: Gate,
    request: Option<(Pending, oneshot::Sender<Scope>)>,
}
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub node_id: Option<EndpointId>,
    pub config: Config,
    pub pending: Option<Pending>,
    pub connected: Vec<EndpointId>,
    pub accepting: Vec<EndpointId>,
    pub reconnecting: Vec<EndpointId>,
    pub error: Option<String>,
}

pub(crate) struct Network {
    pub(crate) endpoint: Endpoint,
    pub(crate) store: Store,
    handler: Option<Arc<dyn Handler>>,
    events: Events,
    sink: Sink,
    approval: Mutex<Approval>,
    incoming: Mutex<HashMap<EndpointId, Connection>>,
    outgoing: Mutex<HashMap<EndpointId, Connection>>,
    workers: Mutex<HashMap<EndpointId, JoinHandle<()>>>,
    retrying: Mutex<HashMap<EndpointId, bool>>,
    next_id: AtomicU64,
    calls: Semaphore,
    pairing: Semaphore,
    wake: tokio::sync::Notify,
}

impl Network {
    pub(crate) fn unused(&self) -> bool {
        let cfg = self.store.snapshot();
        !cfg.host_enabled && cfg.outbound_peers.is_empty() && self.pairing.available_permits() > 0
    }
    pub(crate) fn validate(cfg: &Config) -> Result<(), String> {
        if !cfg.name.is_empty() && !label(&cfg.name) {
            return Err("Invalid device name".into());
        }
        if let Some(relay) = &cfg.relay {
            let u = url::Url::parse(relay).map_err(|_| "Invalid HTTPS relay")?;
            if u.scheme() != "https"
                || !u.username().is_empty()
                || u.password().is_some()
                || u.query().is_some()
                || u.fragment().is_some()
                || u.path() != "/"
            {
                return Err("Invalid HTTPS relay".into());
            }
            relay
                .parse::<iroh::RelayUrl>()
                .map_err(|_| "Invalid HTTPS relay")?;
        }
        Ok(())
    }
    pub(crate) async fn bind(
        dir: &Path,
        handler: Option<Arc<dyn Handler>>,
        events: Events,
        sink: Sink,
        local: bool,
        settings: Option<Config>,
    ) -> Result<Arc<Self>, String> {
        let store = Store::load(dir).map_err(|e| e.to_string())?;
        let mut cfg = settings.unwrap_or_else(|| store.snapshot());
        if local {
            cfg.host_enabled = handler.is_some();
        }
        if cfg.name.is_empty() {
            cfg.name = format!("Nabla ({PLATFORM})");
        }
        Self::validate(&cfg)?;
        let hosting = handler.is_some() && cfg.host_enabled;
        let mut builder = if local {
            Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled)
        } else {
            // Clients resolve host records but do not publish their own identity to DNS.
            let mut builder = if hosting {
                Endpoint::builder(presets::N0)
            } else {
                Endpoint::builder(presets::Minimal)
                    .relay_mode(RelayMode::Default)
                    .address_lookup(iroh::address_lookup::PkarrResolver::n0_dns())
                    .address_lookup(iroh::address_lookup::DnsAddressLookup::n0_dns())
            };
            if let Some(relay) = &cfg.relay {
                let url = relay
                    .parse::<iroh::RelayUrl>()
                    .map_err(|_| "Invalid HTTPS relay")?;
                builder = builder.relay_mode(RelayMode::Custom(RelayMap::from_iter([url])));
            }
            builder
        };
        if hosting {
            builder = builder.alpns(vec![ALPN.to_vec()]);
        }
        let endpoint = builder
            .secret_key(store.key.clone())
            .bind()
            .await
            .map_err(failure)?;
        // Missing multicast support (e.g. restricted Wi-Fi) must not prevent relay use.
        if !local
            && let Ok(mdns) = MdnsAddressLookup::builder()
                .service_name("nabla-v1")
                .advertise(hosting)
                .build(endpoint.id())
            && let Ok(lookup) = endpoint.address_lookup()
        {
            lookup.add(mdns);
        }
        store
            .change(|current| *current = cfg.clone())
            .map_err(|e| e.to_string())?;
        let net = Arc::new(Self {
            endpoint,
            store,
            handler,
            events,
            sink,
            approval: Mutex::default(),
            incoming: Mutex::default(),
            outgoing: Mutex::default(),
            workers: Mutex::default(),
            retrying: Mutex::default(),
            next_id: AtomicU64::new(1),
            calls: Semaphore::new(16),
            pairing: Semaphore::new(1),
            wake: tokio::sync::Notify::new(),
        });
        if hosting {
            tokio::spawn(net.clone().serve());
        }
        for p in cfg.outbound_peers {
            net.watch(p.peer_id.into());
        }
        Ok(net)
    }
    pub fn status(&self) -> Snapshot {
        let pending = lock(&self.approval)
            .request
            .as_ref()
            .filter(|(p, tx)| !tx.is_closed() && p.expires_at > now())
            .map(|(p, _)| p.clone());
        let live = |m: &Mutex<HashMap<EndpointId, Connection>>| {
            lock(m)
                .iter()
                .filter_map(|(id, c)| c.close_reason().is_none().then_some(*id))
                .collect()
        };
        Snapshot {
            node_id: Some(self.endpoint.id()),
            config: self.store.snapshot(),
            pending,
            connected: live(&self.outgoing),
            accepting: live(&self.incoming),
            reconnecting: lock(&self.retrying)
                .iter()
                .filter_map(|(id, r)| r.then_some(*id))
                .collect(),
            error: None,
        }
    }
    pub fn offer(&self) -> Result<Offer, String> {
        let cfg = self.store.snapshot();
        if self.handler.is_none() || !cfg.host_enabled || self.endpoint.is_closed() {
            return Err("Host disabled".into());
        }
        let mut approval = lock(&self.approval);
        approval.request = None;
        let token = approval.gate.issue(Instant::now()).map_err(failure)?;
        Ok(Offer {
            code: pairing::code(self.endpoint.id(), &token, &cfg.name),
            expires_at: now() + pairing::TTL.as_secs(),
        })
    }
    pub fn decide(&self, request_id: &str, scope: Option<Scope>) -> Result<(), String> {
        let mut state = lock(&self.approval);
        let Some((p, _)) = &state.request else {
            return Err("No pending request".into());
        };
        if p.request_id != request_id || !state.gate.pending(p.peer_id, Instant::now()) {
            return Err("Expired request".into());
        }
        if let Some((p, tx)) = state.request.take() {
            state.gate = Gate::default();
            if let Some(scope) = scope {
                if tx.is_closed() {
                    return Err("Device disconnected".into());
                }
                // Commit before reporting success. A later revocation cannot be undone by a late waiter.
                let mut live = lock(&self.incoming);
                self.store
                    .change(|cfg| {
                        cfg.inbound_peers.retain(|d| d.peer_id != p.peer_id);
                        cfg.inbound_peers
                            .push(Peer::new(p.peer_id, p.name, p.platform, scope));
                    })
                    .map_err(|e| e.to_string())?;
                if let Some(old) = live.remove(&p.peer_id) {
                    disconnect(&old);
                }
                tx.send(scope)
                    .map_err(|_| "Device disconnected after approval; review linked devices")?;
            }
        }
        Ok(())
    }
    pub fn grant(&self, id: EndpointId, scope: Option<Scope>) -> Result<(), String> {
        // Serialize ACL changes with connection admission, including approved pairings.
        let mut incoming = lock(&self.incoming);
        self.store
            .change(|cfg| {
                if let Some(s) = scope {
                    if let Some(p) = cfg.inbound_peers.iter_mut().find(|p| p.peer_id == id) {
                        p.scope = s;
                        if s == Scope::Read {
                            p.workspace_roots.clear();
                        }
                    }
                } else {
                    cfg.inbound_peers.retain(|p| p.peer_id != id)
                }
            })
            .map_err(|e| e.to_string())?;
        if let Some(conn) = incoming.remove(&id) {
            disconnect(&conn);
        }
        Ok(())
    }
    pub fn unlink(&self, id: EndpointId) -> Result<(), String> {
        let mut outgoing = lock(&self.outgoing);
        self.store
            .change(|cfg| cfg.outbound_peers.retain(|p| p.peer_id != id))
            .map_err(|e| e.to_string())?;
        if let Some(task) = lock(&self.workers).remove(&id) {
            task.abort();
        }
        lock(&self.retrying).remove(&id);
        if let Some(c) = outgoing.remove(&id) {
            disconnect(&c);
        }
        Ok(())
    }
    pub async fn resume(&self) {
        self.wake.notify_waiters();
        self.endpoint.network_change().await;
    }
    pub async fn shutdown(&self) {
        self.store.seal();
        *lock(&self.approval) = Approval::default();
        for (_, worker) in lock(&self.workers).drain() {
            worker.abort();
        }
        for side in [&self.incoming, &self.outgoing] {
            for (_, conn) in lock(side).drain() {
                disconnect(&conn);
            }
        }
        self.endpoint.close().await;
    }
}
