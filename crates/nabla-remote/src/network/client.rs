//! One reconnect loop per workstation. Never retry a mutation after an uncertain delivery.
use super::*;
use tokio::time::sleep;

impl Network {
    pub fn watch(self: &Arc<Self>, address: EndpointAddr) {
        let net = self.clone();
        let id = address.id;
        let mut workers = lock(&self.workers);
        if let Some(old) = workers.remove(&id) {
            old.abort();
        }
        workers.insert(
            id,
            tokio::spawn(async move {
                let mut failures = 0;
                while !net.endpoint.is_closed() {
                    lock(&net.retrying).insert(id, failures < 3);
                    if let Ok((conn, welcome)) =
                        net.handshake(address.clone(), Hello::Connect).await
                    {
                        if net.connected(&conn, &welcome).await.is_ok() {
                            failures = 0;
                        }
                        disconnect(&conn);
                        lock(&net.outgoing).remove(&id);
                        (net.sink)(id, Update::resync(0));
                    }
                    failures = (failures + 1).min(5);
                    tokio::select! {
                        _ = sleep(Duration::from_secs(1 << (failures - 1))) => {},
                        _ = net.wake.notified() => failures = 0,
                    }
                }
            }),
        );
    }
    pub(crate) async fn link(
        self: &Arc<Self>,
        address: EndpointAddr,
        token: String,
        name: String,
    ) -> Result<(), String> {
        if address.id == self.endpoint.id() || !label(&name) {
            return Err("Invalid pairing request".into());
        }
        let _slot = self.pairing.try_acquire().map_err(|_| "Already pairing")?;
        let id = address.id;
        let (conn, w) = self
            .handshake(
                address.clone(),
                Hello::Pair {
                    token,
                    name,
                    platform: PLATFORM.into(),
                },
            )
            .await?;
        disconnect(&conn);
        if self.endpoint.is_closed() {
            return Err("Disconnected".into());
        }
        self.store
            .change(|cfg| {
                cfg.outbound_peers.retain(|p| p.peer_id != id);
                cfg.outbound_peers
                    .push(Peer::new(id, w.name, w.platform, w.scope));
            })
            .map_err(failure)?;
        self.watch(address);
        Ok(())
    }
    pub(crate) async fn handshake(
        &self,
        address: EndpointAddr,
        hello: Hello,
    ) -> Result<(Connection, Welcome), String> {
        let wait = if matches!(hello, Hello::Connect) {
            DIAL
        } else {
            pairing::TTL
        };
        let id = address.id;
        let conn = timeout(DIAL, self.endpoint.connect(address, ALPN))
            .await
            .map_err(failure)?
            .map_err(failure)?;
        if conn.remote_id() != id {
            disconnect(&conn);
            return Err("Identity mismatch".into());
        }
        let (mut tx, mut rx) = timeout(DIAL, conn.open_bi())
            .await
            .map_err(failure)?
            .map_err(failure)?;
        timeout(DIAL, write(&mut tx, &hello))
            .await
            .map_err(failure)?
            .map_err(failure)?;
        tx.finish().map_err(failure)?;
        let w = timeout(wait, read_bounded::<Welcome>(&mut rx, 2048))
            .await
            .map_err(failure)?
            .map_err(failure)?;
        if !label(&w.name) || !label(&w.platform) {
            return Err("Invalid device details".into());
        }
        Ok((conn, w))
    }
    async fn connected(&self, conn: &Connection, w: &Welcome) -> Result<(), String> {
        let id = conn.remote_id();
        self.rpc(conn, Call::Subscribe).await?;
        let mut rx = timeout(DIAL, conn.accept_uni())
            .await
            .map_err(failure)?
            .map_err(failure)?;
        {
            let mut outgoing = lock(&self.outgoing);
            if !self
                .store
                .snapshot()
                .outbound_peers
                .iter()
                .any(|p| p.peer_id == id)
            {
                return Err("Unlinked".into());
            }
            self.store
                .change(|cfg| {
                    if let Some(p) = cfg.outbound_peers.iter_mut().find(|p| p.peer_id == id) {
                        p.last_seen_at = now();
                        p.scope = w.scope;
                        p.name = w.name.clone();
                    }
                })
                .map_err(failure)?;
            outgoing.insert(id, conn.clone());
            lock(&self.retrying).remove(&id);
        }
        let pump = async {
            loop {
                let item = read_bounded::<Update>(&mut rx, 512 * 1024)
                    .await
                    .map_err(failure)?;
                if conn.close_reason().is_some() {
                    break;
                }
                (self.sink)(id, item);
            }
            Ok::<_, String>(())
        };
        let heartbeat = async {
            loop {
                tokio::select! {
                    _ = sleep(Duration::from_secs(8)) => {},
                    _ = self.wake.notified() => {},
                }
                timeout(DIAL, self.rpc(conn, Call::Info))
                    .await
                    .map_err(failure)??;
                self.store.touch(id, false);
            }
        };
        tokio::select! {r=pump=>r, r=heartbeat=>r, _=conn.closed()=>Ok(())}
    }
    pub async fn call(&self, id: EndpointId, call: Call) -> Result<Value, String> {
        let _slot = self.calls.try_acquire().map_err(|_| "Too many requests")?;
        let conn = lock(&self.outgoing).get(&id).cloned().ok_or("Offline")?;
        self.rpc(&conn, call).await
    }
    async fn rpc(&self, conn: &Connection, call: Call) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        timeout(RPC, async {
            let (mut tx, mut rx) = conn.open_bi().await.map_err(failure)?;
            write(&mut tx, &Request { id, call })
                .await
                .map_err(failure)?;
            tx.finish().map_err(failure)?;
            let reply = read::<Reply>(&mut rx).await.map_err(failure)?;
            if reply.id != id {
                return Err("Mismatched reply".into());
            }
            reply.result
        })
        .await
        .map_err(|_| "Timeout; check the session before retrying")?
    }
}
