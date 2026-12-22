use super::*;
use serde_json::{Value, json};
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
fn policy_is_closed_and_read_never_controls() {
    for name in [
        "admin_sudo",
        "admin_action",
        "save_settings",
        "set_provider_key",
        "mcp_add",
        "write_shell",
        "sessions.delete",
        "connect",
    ] {
        assert!(serde_json::from_value::<Call>(json!({"method":name})).is_err());
    }
    let send: Call = serde_json::from_value(json!({"method":"sessions.sendPrompt","params":{"workspaceId":1,"sessionId":3,"text":"hello"}})).unwrap();
    assert!(!Scope::Read.allows(&send));
    assert!(Scope::Control.allows(&send));
    assert!(Scope::Read.allows(&Call::Workspaces));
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
