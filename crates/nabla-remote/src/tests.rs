use super::*;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::time::{sleep, timeout};

struct Echo;
impl Handler for Echo {
    fn supports_folders(&self) -> bool {
        true
    }
    fn folders(&self, grant: FolderGrant, _: Call) -> ResponseFuture {
        Box::pin(async move { grant.with_current(|| Ok(json!(grant.roots().len()))) })
    }
    fn handle(&self, _: Scope, _: Call) -> ResponseFuture {
        Box::pin(async { Ok(json!("ok")) })
    }
}

#[tokio::test]
async fn encrypted_pairing_scope_fanout_reconnect_and_revocation() {
    timeout(Duration::from_secs(15), async {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let events = Events::default();
        let host = Network::bind(
            a.path(),
            Some(Arc::new(Echo)),
            events.clone(),
            Arc::new(|_, _| {}),
            true,
            None,
        )
        .await
        .unwrap();
        let client = Network::bind(
            b.path(),
            None,
            Events::default(),
            Arc::new(move |_, v| {
                let _ = tx.send(v);
            }),
            true,
            None,
        )
        .await
        .unwrap();
        let id = host.endpoint.id();
        let remote = client.endpoint.id();
        let address = iroh::EndpointAddr::new(id).with_ip_addr(
            (
                [127, 0, 0, 1],
                host.endpoint
                    .bound_sockets()
                    .iter()
                    .find(|s| s.is_ipv4())
                    .unwrap()
                    .port(),
            )
                .into(),
        );
        // Knowing the address alone must not establish a session or make the invite reusable.
        assert!(
            client
                .handshake(address.clone(), protocol::Hello::Connect)
                .await
                .is_err()
        );
        let denied = host.offer().unwrap();
        let (_, spent) = pairing::parse(&denied.code).unwrap();
        let attempt = tokio::spawn({
            let client = client.clone();
            let address = address.clone();
            let token = spent.clone();
            async move { client.link(address, token, "Denied".into()).await }
        });
        loop {
            if let Some(p) = host.status().pending {
                assert!(host.decide("other-request", Some(Scope::Control)).is_err());
                host.decide(&p.request_id, None).unwrap();
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        assert!(attempt.await.unwrap().is_err());
        assert!(
            client
                .link(address.clone(), spent, "Replay".into())
                .await
                .is_err()
        );
        assert!(host.status().config.inbound_peers.is_empty());
        let offer = host.offer().unwrap();
        let (_, token) = pairing::parse(&offer.code).unwrap();
        let pair = tokio::spawn({
            let address = address.clone();
            let client = client.clone();
            async move { client.link(address, token, "Phone".into()).await }
        });
        loop {
            if let Some(p) = host.status().pending {
                assert_eq!(p.peer_id, remote);
                host.decide(&p.request_id, Some(Scope::Read)).unwrap();
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        pair.await.unwrap().unwrap();
        let wait_connected = || async {
            while client.call(id, Call::Workspaces).await.is_err() {
                sleep(Duration::from_millis(15)).await
            }
        };
        wait_connected().await;
        assert!(
            client
                .call(id, Call::Start { workspace_id: 1 })
                .await
                .is_err()
        );
        let browse = || Call::Folders {
            root_id: None,
            parts: vec![],
            offset: 0,
        };
        let open = || Call::OpenFolder {
            root_id: "untrusted".into(),
            parts: vec![],
        };
        assert!(client.call(id, browse()).await.is_err());
        assert!(client.call(id, open()).await.is_err());
        assert!(
            host.change_folder(
                remote,
                FolderChange::Share {
                    path: a.path().to_owned()
                }
            )
            .is_err()
        );
        events.publish("3", json!({"type":"agent_start"}));
        loop {
            if rx.recv().await.unwrap().session_id == "3" {
                break;
            }
        }
        host.grant(remote, Some(Scope::Control)).unwrap();
        while client.call(id, Call::Start { workspace_id: 1 }).await != Ok(Value::from("ok")) {
            sleep(Duration::from_millis(15)).await;
        }
        // Control alone cannot enumerate the disk or add workspaces. Revoke without unlinking.
        assert!(client.call(id, browse()).await.is_err());
        assert!(client.call(id, open()).await.is_err());
        let share = || {
            host.change_folder(
                remote,
                FolderChange::Share {
                    path: a.path().to_owned(),
                },
            )
            .unwrap()
        };
        share();
        let info = client.call(id, Call::Info).await.unwrap();
        assert_eq!(info["workspaceAccess"], true);
        assert!(!info.to_string().contains(a.path().to_str().unwrap()));
        assert_eq!(client.call(id, browse()).await.unwrap(), json!(1));
        let roots = host.store.folder_roots(remote);
        assert_eq!(
            Config::read(a.path()).unwrap().inbound_peers[0].workspace_roots,
            roots
        );
        assert!(host.store.folder_roots(id).is_empty());
        host.change_folder(
            remote,
            FolderChange::Remove {
                id: roots[0].id.clone(),
            },
        )
        .unwrap();
        assert!(client.call(id, open()).await.is_err());
        assert_eq!(
            client.call(id, Call::Info).await.unwrap()["workspaceAccess"],
            false
        );
        share();
        assert_ne!(host.store.folder_roots(remote), roots);
        host.grant(remote, Some(Scope::Read)).unwrap();
        assert!(host.store.folder_roots(remote).is_empty());
        assert!(
            host.store.snapshot().inbound_peers[0]
                .workspace_roots
                .is_empty()
        );
        loop {
            if let Ok(info) = client.call(id, Call::Info).await
                && info["scope"] == "read"
            {
                break;
            }
            sleep(Duration::from_millis(15)).await;
        }
        assert_eq!(
            client.call(id, Call::Start { workspace_id: 1 }).await,
            Err("Permission denied".into())
        );
        host.grant(remote, None).unwrap();
        assert!(client.call(id, Call::Workspaces).await.is_err());
        assert_eq!(host.store.scope(remote), None);
        assert!(
            client
                .handshake(address, protocol::Hello::Connect)
                .await
                .is_err()
        );
        assert!(Config::read(a.path()).unwrap().inbound_peers.is_empty());
        assert!(host.status().config.outbound_peers.is_empty());
        client.shutdown().await;
        host.shutdown().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn default_is_off_and_untrusted_pairing_codes_cannot_configure_networks() {
    let tmp = tempfile::tempdir().unwrap();
    let service = Remote::new(
        tmp.path().into(),
        None,
        Events::default(),
        Arc::new(|_, _| {}),
    );
    service.restore().await.unwrap();
    assert!(service.offer().await.is_err());
    assert!(service.configure(true, "Host".into(), None).await.is_err());
    let call = ClientAction::Link {
        code: "https://example.com".into(),
        name: "phone".into(),
    };
    assert!(service.client(call).await.is_err());
    assert_eq!(tmp.path().read_dir().unwrap().count(), 0);
    let code = pairing::code(test_key().public(), &"0".repeat(32), "PC + tablet");
    assert!(pairing::parse(&code).is_some());
    assert!(pairing::parse(&format!("{code}&relay=http://localhost")).is_none());
    for url in [
        "http://local",
        "https://user:pw@example.com",
        "https://example.com/?token=x",
    ] {
        assert!(
            Network::validate(&Config {
                relay: Some(url.into()),
                ..Config::default()
            })
            .is_err()
        );
    }
}

#[test]
fn a_closed_writer_cannot_overwrite_a_newer_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let previous = Store::load(dir.path()).unwrap();
    let id = test_key().public();
    previous
        .change(|s| {
            s.inbound_peers
                .push(Peer::new(id, "old".into(), "ios".into(), Scope::Control))
        })
        .unwrap();
    previous.seal();
    let current = Store::load(dir.path()).unwrap();
    current.change(|s| s.inbound_peers.clear()).unwrap();
    assert!(previous.change(|s| s.name = "late".into()).is_err());
    assert!(Store::load(dir.path()).unwrap().scope(id).is_none());
}

#[tokio::test]
async fn overflow_resyncs_without_blocking_a_fast_reader() {
    let bus = Events::default();
    let mut slow = bus.listen();
    let mut fast = bus.listen();
    for i in 1..=512 {
        bus.publish("7", json!(i));
        assert_eq!(fast.next().await.unwrap().seq, i);
    }
    assert_eq!(slow.next().await.unwrap().event["type"], "resync_required");
    bus.publish("7", json!(true));
    assert_eq!(slow.next().await.unwrap().seq, 513);
}

#[test]
fn task_controls_are_distinct_from_observation_and_never_grant_configuration() {
    for (name, params, control) in [
        ("tasks.list", json!({"workspaceId":1}), false),
        (
            "tasks.historyPage",
            json!({"workspaceId":1,"runId":"run"}),
            false,
        ),
        (
            "tasks.run",
            json!({"workspaceId":1,"taskId":"a","revision":1,"requestId":"n"}),
            true,
        ),
        (
            "tasks.pause",
            json!({"workspaceId":1,"taskId":"a","revision":1}),
            true,
        ),
        ("tasks.cancel", json!({"workspaceId":1,"runId":"run"}), true),
        (
            "tasks.answer",
            json!({"workspaceId":1,"runId":"run","requestId":"q","answer":{"confirmed":true}}),
            true,
        ),
    ] {
        let call: Call = serde_json::from_value(json!({"method":name,"params":params})).unwrap();
        assert_eq!(Scope::Read.allows(&call), !control, "{name}");
        assert!(Scope::Control.allows(&call));
    }
    for method in [
        "tasks.save",
        "tasks.resume",
        "tasks.delete",
        "tasks.suspend",
        "tasks.export",
        "tasks.setDesktop",
    ] {
        assert!(serde_json::from_value::<Call>(json!({"method":method})).is_err());
    }
    assert!(serde_json::from_value::<Call>(json!({"method":"tasks.pause","params":{"workspaceId":1,"taskId":"a","revision":1,"paused":false}})).is_err());
    assert!(serde_json::from_value::<Call>(json!({"method":"tasks.run","params":{"workspaceId":1,"taskId":"a","revision":1,"requestId":"r","automatic":true,"access":{"mode":"yolo"}}})).is_err());
}

#[test]
fn policy_is_closed_and_read_never_controls() {
    for name in [
        "admin_sudo",
        "admin_action",
        "save_settings",
        "set_provider_key",
        "mcp_add",
        "write_shell",
        "sessions.delete",
        "add_workspace",
        "workspaces.add",
        "workspaces.remove",
        "remote_workspace_folder",
        "connect",
    ] {
        assert!(serde_json::from_value::<Call>(json!({"method":name})).is_err());
    }
    let send: Call = serde_json::from_value(json!({"method":"sessions.sendPrompt","params":{"workspaceId":1,"sessionId":3,"text":"hello"}})).unwrap();
    assert!(!Scope::Read.allows(&send));
    assert!(Scope::Control.allows(&send));
    assert!(Scope::Read.allows(&Call::Workspaces));
    for (name, params) in [
        (
            "workspaces.folders",
            json!({"rootId":null,"parts":[],"offset":0}),
        ),
        (
            "workspaces.openFolder",
            json!({"rootId":"x","parts":["test"]}),
        ),
        (
            "sessions.setModel",
            json!({"target":{"workspaceId":1,"sessionId":3},"modelId":"b","provider":"demo"}),
        ),
    ] {
        let mut wire = json!({"method":name,"params":params});
        let call: Call = serde_json::from_value(wire.clone()).unwrap();
        assert!(!Scope::Read.allows(&call));
        assert!(Scope::Control.allows(&call));
        wire["params"]["path"] = json!("/tmp");
        assert!(serde_json::from_value::<Call>(wire).is_err());
    }
    assert!(serde_json::from_value::<Call>(json!({"method":"sessions.open","params":{"workspaceId":1,"sessionId":3,"path":"anything"}})).is_err());
}

#[test]
fn identity_is_stable_and_corruption_never_silently_resets_trust() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::load(dir.path()).unwrap();
    let first = store.key.public();
    let peer = test_key().public();
    store
        .change(|cfg| {
            cfg.inbound_peers
                .push(Peer::new(peer, "phone".into(), "ios".into(), Scope::Read));
        })
        .unwrap();
    let reopened = Store::load(dir.path()).unwrap();
    assert_eq!(first, reopened.key.public());
    assert_eq!(reopened.scope(peer), Some(Scope::Read));
    let key = dir.path().join("remote-identity.key");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&key).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    std::fs::write(&key, [0; 31]).unwrap();
    assert!(Store::load(dir.path()).is_err());
}

#[test]
fn malformed_and_oversized_frames_are_rejected_before_body_allocation() {
    assert!(protocol::length(0, MAX_FRAME).is_err());
    assert!(protocol::length(u32::MAX, MAX_FRAME).is_err());
    assert!(protocol::length(2049, 2048).is_err());
    assert_eq!(protocol::length(2048, 2048).unwrap(), 2048);
}

fn test_key() -> iroh::SecretKey {
    iroh::SecretKey::from_bytes(&random().unwrap())
}

#[test]
fn offers_are_one_use_rate_limited_and_expire_even_after_a_claim() {
    use std::time::{Duration, Instant};
    let now = Instant::now();
    let peer = test_key().public();
    let mut gate = Gate::default();
    let token = gate.issue(now).unwrap();
    for _ in 0..5 {
        assert!(gate.claim("bad", peer, now).is_err());
    }
    assert!(gate.claim(&token, peer, now).is_err());
    let token = gate.issue(now).unwrap();
    assert!(
        gate.claim(&token, peer, now + Duration::from_secs(300))
            .is_err()
    );
    let token = gate.issue(now).unwrap();
    gate.claim(&token, peer, now).unwrap();
    assert!(gate.claim(&token, peer, now).is_err());
    assert!(!gate.pending(peer, now + Duration::from_secs(300)));
}
