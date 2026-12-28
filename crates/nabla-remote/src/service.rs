//! Local control plane, never part of `Call`. Reading Settings alone neither binds a socket nor creates a key.
use crate::{
    Call, Config, EndpointId, Events, Handler, Network, Offer, Scope, Sink, Snapshot, Store,
    pairing,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc};
use tokio::sync::RwLock;

pub struct Remote {
    dir: PathBuf,
    handler: Option<Arc<dyn Handler>>,
    events: Events,
    sink: Sink,
    net: RwLock<Option<Arc<Network>>>,
}

/// Desktop and mobile both implement these local IPC operations. A remote peer cannot call them.
#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ClientAction {
    Status,
    Resume,
    Link { code: String, name: String },
    Unlink { peer_id: EndpointId },
    Call { peer_id: EndpointId, call: Call },
}
impl Remote {
    pub fn new(
        dir: PathBuf,
        handler: Option<Arc<dyn Handler>>,
        events: Events,
        sink: Sink,
    ) -> Self {
        Self {
            dir,
            handler,
            events,
            sink,
            net: RwLock::new(None),
        }
    }
    fn settings(&self) -> Result<Config, String> {
        Config::read(&self.dir).map_err(|e| e.to_string())
    }
    async fn network(&self) -> Result<Arc<Network>, String> {
        self.net
            .read()
            .await
            .clone()
            .ok_or_else(|| "No active connection".into())
    }
    async fn ensure(&self, link: bool) -> Result<Option<Arc<Network>>, String> {
        let mut slot = self.net.write().await;
        if slot.is_none() {
            let cfg = self.settings()?;
            if link
                || (cfg.host_enabled && self.handler.is_some())
                || !cfg.outbound_peers.is_empty()
            {
                *slot = Some(
                    Network::bind(
                        &self.dir,
                        self.handler.clone(),
                        self.events.clone(),
                        self.sink.clone(),
                        false,
                        None,
                    )
                    .await?,
                );
            }
        }
        Ok(slot.clone())
    }
    pub async fn restore(&self) -> Result<(), String> {
        self.ensure(false).await.map(|_| ())
    }
    pub async fn shutdown(&self) {
        if let Some(net) = self.net.write().await.take() {
            net.shutdown().await;
        }
    }
    pub async fn configure(
        &self,
        enabled: bool,
        name: String,
        relay: Option<String>,
    ) -> Result<(), String> {
        if self.handler.is_none() {
            return Err("This device is client-only".into());
        }
        let mut slot = self.net.write().await;
        let mut cfg = self.settings()?;
        cfg.host_enabled = enabled;
        cfg.name = name.trim().to_owned();
        cfg.relay = relay.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        Network::validate(&cfg)?;
        if let Some(old) = slot.take() {
            old.shutdown().await;
            let final_snapshot = old.store.snapshot();
            cfg.inbound_peers = final_snapshot.inbound_peers;
            cfg.outbound_peers = final_snapshot.outbound_peers;
        }
        if !enabled && cfg.outbound_peers.is_empty() {
            Store::load(&self.dir)
                .map_err(|e| e.to_string())?
                .change(|s| *s = cfg)
                .map_err(|e| e.to_string())?;
        } else {
            *slot = Some(
                Network::bind(
                    &self.dir,
                    self.handler.clone(),
                    self.events.clone(),
                    self.sink.clone(),
                    false,
                    Some(cfg),
                )
                .await?,
            );
        }
        Ok(())
    }
    pub async fn offer(&self) -> Result<Offer, String> {
        self.network().await?.offer()
    }
    pub async fn decide(&self, request_id: String, scope: Option<Scope>) -> Result<(), String> {
        self.network().await?.decide(&request_id, scope)
    }
    pub async fn grant(&self, peer_id: EndpointId, scope: Option<Scope>) -> Result<(), String> {
        let slot = self.net.write().await;
        if let Some(net) = slot.as_ref() {
            return net.grant(peer_id, scope);
        }
        if scope.is_some() {
            return Err("Host disabled".into());
        }
        Store::load(&self.dir)
            .map_err(|e| e.to_string())?
            .change(|cfg| cfg.inbound_peers.retain(|p| p.peer_id != peer_id))
            .map_err(|e| e.to_string())
    }
    // Serialize local edits with profile replacement. Allow removal even when
    // hosting is off. Directory resolution and disk I/O run off the UI thread.
    pub async fn change_folder(
        &self,
        peer: EndpointId,
        change: crate::FolderChange,
    ) -> Result<(), String> {
        if self.handler.is_none() {
            return Err("This device is client-only".into());
        }
        let slot = self.net.write().await;
        if let Some(net) = slot.as_ref() {
            let net = net.clone();
            return tokio::task::spawn_blocking(move || net.change_folder(peer, change))
                .await
                .map_err(|e| e.to_string())?;
        }
        if !matches!(change, crate::FolderChange::Remove { .. }) {
            return Err("Host disabled".into());
        }
        Store::load(&self.dir)
            .map_err(|e| e.to_string())?
            .apply_folder(peer, change.prepare()?)
    }
    pub async fn client(&self, action: ClientAction) -> Result<Value, String> {
        match action {
            ClientAction::Status => {
                let slot = self.net.read().await;
                let snapshot = if let Some(net) = slot.as_ref() {
                    net.status()
                } else {
                    let config = self.settings()?;
                    let error = (config.host_enabled || !config.outbound_peers.is_empty())
                        .then(|| "Network unavailable".into());
                    Snapshot {
                        config,
                        error,
                        ..Default::default()
                    }
                };
                Ok(json!(snapshot))
            }
            ClientAction::Resume => {
                if let Some(net) = self.ensure(false).await? {
                    net.resume().await;
                }
                Ok(Value::Null)
            }
            ClientAction::Call { peer_id, call } => self.network().await?.call(peer_id, call).await,
            ClientAction::Link { code, name } => {
                let (id, token) = pairing::parse(code.trim()).ok_or("Invalid pairing code")?;
                let net = self.ensure(true).await?.ok_or("Unavailable")?;
                let result = net.link(id.into(), token, name).await;
                self.stop_unused().await;
                result.map(|_| json!(id))
            }
            ClientAction::Unlink { peer_id } => {
                let mut slot = self.net.write().await;
                if let Some(net) = slot.as_ref() {
                    net.unlink(peer_id)?;
                } else {
                    Store::load(&self.dir)
                        .map_err(|e| e.to_string())?
                        .change(|s| s.outbound_peers.retain(|p| p.peer_id != peer_id))
                        .map_err(|e| e.to_string())?;
                }
                if slot.as_ref().is_some_and(|net| net.unused())
                    && let Some(net) = slot.take()
                {
                    net.shutdown().await;
                }
                Ok(Value::Null)
            }
        }
    }
    async fn stop_unused(&self) {
        let mut slot = self.net.write().await;
        if slot.as_ref().is_some_and(|net| net.unused())
            && let Some(net) = slot.take()
        {
            net.shutdown().await;
        }
    }
}
