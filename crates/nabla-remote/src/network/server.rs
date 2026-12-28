//! Never trust a peerId claimed in JSON. Authenticate with QUIC and recheck the grant on every stream.
use super::*;
use serde_json::json;

/// Only the authenticated, currently admitted stream can construct this grant.
/// Recheck it after directory I/O, immediately before indexing or disclosing names.
pub struct FolderGrant {
    net: Arc<Network>,
    connection: Connection,
    roots: Vec<WorkspaceRoot>,
}
impl FolderGrant {
    pub fn roots(&self) -> &[WorkspaceRoot] {
        &self.roots
    }
    pub fn with_current<T>(&self, action: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        let peer = self.connection.remote_id();
        let live = lock(&self.net.incoming);
        if self.roots.is_empty()
            || self.connection.close_reason().is_some()
            || !live
                .get(&peer)
                .is_some_and(|c| c.stable_id() == self.connection.stable_id())
            || self.net.store.folder_roots(peer) != self.roots
        {
            return Err("Permission denied".into());
        }
        action()
    }
}

impl Network {
    pub(crate) fn change_folder(&self, id: EndpointId, change: FolderChange) -> Result<(), String> {
        let prepared = change.prepare()?;
        let _admission = lock(&self.incoming);
        self.store.apply_folder(id, prepared)
    }
    pub(super) async fn serve(self: Arc<Self>) {
        let slots = Arc::new(Semaphore::new(40));
        while let Some(incoming) = self.endpoint.accept().await {
            let Ok(slot) = slots.clone().try_acquire_owned() else {
                incoming.refuse();
                continue;
            };
            let net = self.clone();
            tokio::spawn(async move {
                let _slot = slot;
                if let Ok(Ok(conn)) = timeout(DIAL, async { incoming.await }).await {
                    let _ = net.session(&conn).await;
                    disconnect(&conn);
                    let id = conn.remote_id();
                    let mut live = lock(&net.incoming);
                    if live
                        .get(&id)
                        .is_some_and(|c| c.stable_id() == conn.stable_id())
                    {
                        live.remove(&id);
                    }
                }
            });
        }
    }
    async fn approve(
        &self,
        id: EndpointId,
        token: &str,
        name: String,
        platform: String,
        conn: &Connection,
    ) -> io::Result<()> {
        if !label(&name) || !label(&platform) || token.len() > 32 {
            return Err(io::Error::other("bad request"));
        }
        let (tx, rx) = oneshot::channel();
        let left = {
            let mut a = lock(&self.approval);
            let left = a.gate.claim(token, id, Instant::now())?;
            let request_id = format!("{:032x}", u128::from_le_bytes(random()?));
            a.request = Some((
                Pending {
                    request_id,
                    peer_id: id,
                    name,
                    platform,
                    expires_at: now() + left.as_secs(),
                },
                tx,
            ));
            left
        };
        tokio::select! {
            _ = conn.closed() => Err(io::Error::other("disconnected")),
            result = timeout(left,rx) => result.map_err(io::Error::other)?.map(|_|()).map_err(io::Error::other),
        }
    }
    async fn session(self: &Arc<Self>, conn: &Connection) -> io::Result<()> {
        let id = conn.remote_id();
        let (mut tx, hello) = timeout(DIAL, async {
            let (tx, mut rx) = conn.accept_bi().await.map_err(io::Error::other)?;
            read_bounded::<Hello>(&mut rx, 2048).await.map(|h| (tx, h))
        })
        .await
        .map_err(io::Error::other)??;
        if let Hello::Pair {
            token,
            name,
            platform,
        } = hello
        {
            self.approve(id, &token, name, platform, conn).await?;
        }
        let welcome = {
            let mut live = lock(&self.incoming);
            let Some(scope) = self.store.scope(id) else {
                return Err(io::Error::other("denied"));
            };
            let cfg = self.store.snapshot();
            if !cfg.host_enabled || self.endpoint.is_closed() {
                return Err(io::Error::other("closed"));
            }
            if let Some(old) = live.insert(id, conn.clone()) {
                disconnect(&old);
            }
            Welcome {
                name: cfg.name,
                platform: PLATFORM.into(),
                scope,
            }
        };
        timeout(DIAL, write(&mut tx, &welcome))
            .await
            .map_err(io::Error::other)??;
        tx.finish().map_err(io::Error::other)?;
        let mut subscribed = false;
        let mut work = tokio::task::JoinSet::new();
        loop {
            // Four concurrent RPCs plus one persistent subscription. Dropping this set
            // on disconnect cancels only the network waits, not a supervised agent.
            let (mut tx, mut rx) = tokio::select! {
                _ = conn.closed() => return Ok(()),
                Some(result) = work.join_next() => { result.map_err(io::Error::other)??; continue; },
                streams = conn.accept_bi(), if work.len()<5 => streams.map_err(io::Error::other)?,
            };
            let Request { id, call } = timeout(DIAL, read::<Request>(&mut rx))
                .await
                .map_err(io::Error::other)??;
            let scope = self.authorized(conn)?;
            let mut receiver = None;
            let result: ResponseFuture = match call {
                Call::Info => {
                    let tasks = self.handler.as_ref().is_some_and(|h| h.supports_tasks());
                    let picker = self.handler.as_ref().is_some_and(|h| h.supports_folders());
                    let models = self
                        .handler
                        .as_ref()
                        .is_some_and(|h| h.supports_model_switch());
                    let access = picker
                        && scope == Scope::Control
                        && !self.store.folder_roots(conn.remote_id()).is_empty();
                    let info = json!({"name":welcome.name,"scope":scope,"version":1,"tasks":tasks,
                        "workspacePicker":picker,"workspaceAccess":access,"modelSwitch":models});
                    Box::pin(async move { Ok(info) })
                }
                Call::Subscribe if !subscribed => {
                    subscribed = true;
                    receiver = Some(self.events.listen());
                    Box::pin(async { Ok(Value::Null) })
                }
                Call::Subscribe => Box::pin(async { Err("Already subscribed".into()) }),
                call @ (Call::Folders { .. } | Call::OpenFolder { .. }) => {
                    let roots = self.store.folder_roots(conn.remote_id());
                    match &self.handler {
                        Some(h)
                            if scope.allows(&call) && h.supports_folders() && !roots.is_empty() =>
                        {
                            h.folders(
                                FolderGrant {
                                    net: self.clone(),
                                    connection: conn.clone(),
                                    roots,
                                },
                                call,
                            )
                        }
                        _ => Box::pin(async { Err("Permission denied".into()) }),
                    }
                }
                call if scope.allows(&call) => self
                    .handler
                    .as_ref()
                    .ok_or_else(|| io::Error::other("no host"))?
                    .handle(scope, call),
                _ => Box::pin(async { Err("Permission denied".into()) }),
            };
            let stream = conn.clone();
            work.spawn(async move {
                let result = timeout(RPC, result).await.map_err(io::Error::other)?;
                timeout(DIAL, write_reply(&mut tx, Reply { id, result }))
                    .await
                    .map_err(io::Error::other)??;
                tx.finish().map_err(io::Error::other)?;
                if let Some(mut events) = receiver {
                    let mut push = timeout(DIAL, stream.open_uni())
                        .await
                        .map_err(io::Error::other)?
                        .map_err(io::Error::other)?;
                    // Also forces the unidirectional stream to become visible to the client.
                    timeout(DIAL, write(&mut push, &Update::resync(0)))
                        .await
                        .map_err(io::Error::other)??;
                    while let Some(event) = events.next().await {
                        timeout(DIAL, write(&mut push, event.as_ref()))
                            .await
                            .map_err(io::Error::other)??;
                    }
                }
                Ok::<_, io::Error>(())
            });
        }
    }
    fn authorized(&self, conn: &Connection) -> io::Result<Scope> {
        let id = conn.remote_id();
        let live = lock(&self.incoming);
        if live
            .get(&id)
            .is_some_and(|c| c.stable_id() == conn.stable_id() && c.close_reason().is_none())
        {
            let scope = self
                .store
                .scope(id)
                .ok_or_else(|| io::Error::other("revoked"))?;
            self.store.touch(id, true);
            return Ok(scope);
        }
        Err(io::Error::other("no connection"))
    }
}
