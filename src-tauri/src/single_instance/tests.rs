use super::*;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Barrier, mpsc};
use std::time::Duration;

struct Profile(PathBuf);

impl Profile {
    fn new() -> Self {
        let id = getrandom::u64().unwrap();
        let path = std::env::temp_dir().join(format!("nabla-instance-{id:x}"));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_second_process_activates_the_owner_without_becoming_one() {
    const CHILD: &str = "NABLA_TEST_SECOND_LAUNCH";
    if let Some(profile) = std::env::var_os(CHILD) {
        assert!(Instance::acquire(Path::new(&profile)).unwrap().is_none());
        return;
    }
    let profile = Profile::new();
    let mut owner = Instance::acquire(&profile.0).unwrap().unwrap();
    let (tx, rx) = mpsc::channel();
    owner.listen(move || tx.send(()).unwrap());
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "single_instance::tests::a_second_process_activates_the_owner_without_becoming_one",
        ])
        .env(CHILD, &profile.0)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(rx.try_recv().is_err());
}

#[test]
fn stale_metadata_and_invalid_packets_cannot_grant_access_or_trigger_focus() {
    let profile = Profile::new();
    let path = profile.0.join("desktop-activation.json");
    fs::write(&path, "stale").unwrap();
    let mut owner = Instance::acquire(&profile.0).unwrap().unwrap();
    let target: Activation = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let (tx, rx) = mpsc::channel();
    owner.listen(move || tx.send(()).unwrap());
    let sender = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    sender.connect((Ipv4Addr::LOCALHOST, target.port)).unwrap();
    sender
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut wrong = target.nonce;
    wrong[0] ^= 1;
    sender.send(&wrong).unwrap();
    let mut overlong = target.nonce.to_vec();
    overlong.extend_from_slice(b"ignored");
    sender.send(&overlong).unwrap();
    sender.send(&target.nonce).unwrap();
    let mut ack = [0; 2];
    sender.recv(&mut ack).unwrap();
    assert_eq!(&ack, b"ok");
    rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(matches!(
        rx.recv_timeout(Duration::from_millis(100)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
}

#[test]
fn concurrent_launches_admit_only_one_owner_for_the_profile() {
    let profile = Profile::new();
    let barrier = Arc::new(Barrier::new(6));
    let launches: Vec<_> = (0..6)
        .map(|_| {
            let barrier = barrier.clone();
            let path = profile.0.clone();
            std::thread::spawn(move || {
                barrier.wait();
                Instance::acquire(&path).unwrap()
            })
        })
        .collect();
    let owners: Vec<_> = launches
        .into_iter()
        .filter_map(|t| t.join().unwrap())
        .collect();
    assert_eq!(owners.len(), 1);
}

#[test]
fn an_early_activation_survives_startup_and_profiles_are_independent() {
    let a = Profile::new();
    let b = Profile::new();
    let mut owner = Instance::acquire(&a.0).unwrap().unwrap();
    let _other = Instance::acquire(&b.0).unwrap().unwrap();
    assert!(Instance::acquire(&a.0).unwrap().is_none());
    // Tauri has not emitted Ready yet; the main window now becomes available.
    let (tx, rx) = mpsc::channel();
    owner.listen(move || tx.send(()).unwrap());
    rx.recv_timeout(Duration::from_secs(3)).unwrap();
    drop(owner);
    assert!(Instance::acquire(&a.0).unwrap().is_some());
}
