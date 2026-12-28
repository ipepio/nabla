//! Local workstation policy. Neither the directory path nor the operation used
//! to grant it is deserializable as a peer RPC. Re-sharing issues a new ID.
use crate::{EndpointId, Scope, Store, random};
use serde::{Deserialize, Serialize};
use std::{fs::Metadata, path::PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceRoot {
    pub id: String,
    pub path: PathBuf,
    identity: String,
}

// A different folder moved to the same pathname must not inherit the grant.
// Include creation time where supported to catch re-used Unix inode numbers.
pub fn directory_identity(meta: &Metadata) -> Result<String, String> {
    if !meta.is_dir() || meta.is_symlink() {
        return Err("Not a directory".into());
    }
    let birth = meta
        .created()
        .ok()
        .and_then(|v| v.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|v| v.as_nanos());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(format!(
            "{}:{}:{}",
            meta.dev(),
            meta.ino(),
            birth.unwrap_or_default()
        ))
    }
    #[cfg(not(unix))]
    {
        birth
            .map(|v| v.to_string())
            .ok_or_else(|| "No folder identity".into())
    }
}
impl WorkspaceRoot {
    pub fn select(path: PathBuf) -> Result<Self, String> {
        if !path.is_absolute() || path.is_symlink() {
            return Err("Select an absolute folder".into());
        }
        let path = path.canonicalize().map_err(|_| "Folder not available")?;
        if path.file_name().and_then(|v| v.to_str()).is_none() || path.to_str().is_none() {
            return Err("Select a named directory, not a volume".into());
        }
        let identity =
            directory_identity(&path.symlink_metadata().map_err(|_| "Folder unavailable")?)?;
        let id = format!(
            "{:032x}",
            u128::from_le_bytes(random().map_err(|_| "No system entropy")?)
        );
        Ok(Self { id, path, identity })
    }
    pub fn matches(&self, meta: &Metadata) -> bool {
        directory_identity(meta).is_ok_and(|id| id == self.identity)
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum FolderChange {
    Share { path: PathBuf },
    Remove { id: String },
}

pub(crate) enum Prepared {
    Add(WorkspaceRoot),
    Remove(String),
}
impl FolderChange {
    pub(crate) fn prepare(self) -> Result<Prepared, String> {
        match self {
            Self::Share { path } => WorkspaceRoot::select(path).map(Prepared::Add),
            Self::Remove { id } => Ok(Prepared::Remove(id)),
        }
    }
}

impl Store {
    pub(crate) fn apply_folder(&self, peer: EndpointId, change: Prepared) -> Result<(), String> {
        let mut applied = false;
        self.change(|cfg| {
            let Some(p) = cfg.inbound_peers.iter_mut().find(|p| p.peer_id == peer) else {
                return;
            };
            let roots = &mut p.workspace_roots;
            match change {
                Prepared::Add(root) => {
                    if !cfg.host_enabled
                        || p.scope != Scope::Control
                        || roots.len() >= 8
                        || roots.iter().any(|r| r.path == root.path)
                    {
                        return;
                    }
                    roots.push(root);
                }
                Prepared::Remove(id) => roots.retain(|r| r.id != id),
            }
            applied = true;
        })
        .map_err(|e| e.to_string())?;
        applied
            .then_some(())
            .ok_or_else(|| "Folder grant unavailable".into())
    }
}
