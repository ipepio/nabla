//! One writer for both directions of trust. A failed disk write cannot become an in-memory grant.
use super::Scope;
use iroh::{EndpointId, SecretKey};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};
use tempfile::NamedTempFile;

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
pub(crate) fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| io::Error::other("no system entropy"))?;
    Ok(bytes)
}
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Peer {
    pub peer_id: EndpointId,
    pub name: String,
    pub platform: String,
    pub scope: Scope,
    // Inbound only. Never include paths in Welcome, host.info or events.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspace_roots: Vec<crate::WorkspaceRoot>,
    pub paired_at: u64,
    pub last_seen_at: u64,
}
impl Peer {
    pub(crate) fn new(peer_id: EndpointId, name: String, platform: String, scope: Scope) -> Self {
        let t = now();
        Self {
            peer_id,
            name,
            platform,
            scope,
            workspace_roots: Vec::new(),
            paired_at: t,
            last_seen_at: t,
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
    pub host_enabled: bool,
    pub name: String,
    pub relay: Option<String>,
    pub inbound_peers: Vec<Peer>,
    pub outbound_peers: Vec<Peer>,
}

impl Config {
    pub fn read(dir: &Path) -> io::Result<Self> {
        match fs::read(dir.join("paired-devices.json")) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }
}

pub(crate) struct Store {
    pub key: SecretKey,
    dir: PathBuf,
    config: Mutex<Config>,
    sealed: std::sync::atomic::AtomicBool,
}
fn temporary(dir: &Path, bytes: &[u8]) -> io::Result<NamedTempFile> {
    let mut file = NamedTempFile::new_in(dir)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    Ok(file)
}
impl Store {
    pub fn load(dir: &Path) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let config = Config::read(dir)?;
        let path = dir.join("remote-identity.key");
        if !path.try_exists()? {
            if !config.inbound_peers.is_empty() || !config.outbound_peers.is_empty() {
                return Err(io::Error::other("missing identity for linked devices"));
            }
            temporary(dir, &random::<32>()?)?
                .persist_noclobber(&path)
                .map_err(|e| e.error)?;
        }
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_file() || meta.len() != 32 {
            return Err(io::Error::other("invalid device identity"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o077 != 0 {
                return Err(io::Error::other("insecure device identity permissions"));
            }
        }
        let bytes: [u8; 32] = fs::read(path)?
            .try_into()
            .map_err(|_| io::Error::other("bad key"))?;
        Ok(Self {
            dir: dir.into(),
            key: SecretKey::from_bytes(&bytes),
            config: Mutex::new(config),
            sealed: false.into(),
        })
    }
    pub fn snapshot(&self) -> Config {
        lock(&self.config).clone()
    }
    pub fn scope(&self, id: EndpointId) -> Option<Scope> {
        lock(&self.config)
            .inbound_peers
            .iter()
            .find(|p| p.peer_id == id)
            .map(|p| p.scope)
    }
    pub fn folder_roots(&self, id: EndpointId) -> Vec<crate::WorkspaceRoot> {
        let cfg = lock(&self.config);
        if !cfg.host_enabled || self.sealed.load(std::sync::atomic::Ordering::Acquire) {
            return vec![];
        }
        cfg.inbound_peers
            .iter()
            .find(|p| p.peer_id == id && p.scope == Scope::Control)
            .map(|p| p.workspace_roots.clone())
            .unwrap_or_default()
    }
    pub fn touch(&self, id: EndpointId, inbound: bool) {
        let due = {
            let cfg = lock(&self.config);
            let peers = if inbound {
                &cfg.inbound_peers
            } else {
                &cfg.outbound_peers
            };
            peers
                .iter()
                .any(|p| p.peer_id == id && now().saturating_sub(p.last_seen_at) >= 60)
        };
        if due {
            let _ = self.change(|cfg| {
                let peers = if inbound {
                    &mut cfg.inbound_peers
                } else {
                    &mut cfg.outbound_peers
                };
                if let Some(p) = peers.iter_mut().find(|p| p.peer_id == id) {
                    p.last_seen_at = now();
                }
            });
        }
    }
    /// Wait for the last atomic replace before another generation reads this profile.
    pub fn seal(&self) {
        let _guard = lock(&self.config);
        self.sealed
            .store(true, std::sync::atomic::Ordering::Release);
    }
    pub fn change(&self, f: impl FnOnce(&mut Config)) -> io::Result<()> {
        let mut current = lock(&self.config);
        if self.sealed.load(std::sync::atomic::Ordering::Acquire) {
            return Err(io::Error::other("profile closed"));
        }
        let mut next = current.clone();
        f(&mut next);
        if next.inbound_peers.len() > 32 || next.outbound_peers.len() > 32 {
            return Err(io::Error::other("device limit reached"));
        }
        let bytes = serde_json::to_vec_pretty(&next)?;
        temporary(&self.dir, &bytes)?
            .persist(self.dir.join("paired-devices.json"))
            .map_err(|e| e.error)?;
        *current = next;
        Ok(())
    }
}
