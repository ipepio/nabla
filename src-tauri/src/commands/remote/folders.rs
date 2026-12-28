//! The host indexes an existing directory. Never create a directory, accept a
//! path, launch a process or return file contents/path metadata to the caller.
use super::AppState;
use crate::store::{Store, Workspace};
use nabla_remote::{Call, FolderGrant, WorkspaceRoot, directory_identity};
#[cfg(unix)]
mod unix;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};
use tauri::{AppHandle, Emitter, Manager};

const MAX_DEPTH: usize = 16;
const MAX_ENTRIES: usize = 4096;
const PAGE: usize = 64;
const DENIED: &str = "Folder unavailable";

fn component(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && !s.starts_with('.')
        && s.trim() == s
        && !s.ends_with('.')
        && !s.contains(['/', '\\', ':'])
        && !s.chars().any(char::is_control)
}

fn directory(path: &Path) -> bool {
    let Ok(meta) = path.symlink_metadata() else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Do not follow junctions, mount points or any other reparse type.
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    meta.is_dir() && !meta.is_symlink()
}

struct CheckedFolder {
    path: PathBuf,
    identity: String,
    #[cfg(unix)]
    dir: fs::File,
}
impl CheckedFolder {
    fn verify(&self) -> Result<(), String> {
        let meta = self.path.symlink_metadata().map_err(|_| DENIED)?;
        if directory_identity(&meta)? != self.identity
            || self.path.canonicalize().ok().as_ref() != Some(&self.path)
        {
            return Err(DENIED.into());
        }
        Ok(())
    }
}

fn resolve(roots: &[WorkspaceRoot], id: &str, parts: &[String]) -> Result<CheckedFolder, String> {
    if parts.len() > MAX_DEPTH || parts.iter().any(|s| !component(s)) {
        return Err(DENIED.into());
    }
    let allowed = roots.iter().find(|r| r.id == id).ok_or(DENIED)?;
    let root = &allowed.path;
    // Re-check the saved canonical root too: it may have been moved or replaced.
    let mut path = root.clone();
    if !path.is_absolute()
        || path.parent().is_none()
        || !directory(&path)
        || !allowed.matches(&path.symlink_metadata().map_err(|_| DENIED)?)
        || path.canonicalize().ok().as_ref() != Some(root)
    {
        return Err(DENIED.into());
    }
    for name in parts {
        path.push(name);
        if !directory(&path) {
            return Err(DENIED.into());
        }
    }
    if !path.starts_with(root) {
        return Err(DENIED.into());
    }
    #[cfg(unix)]
    let dir = unix::pin(allowed, parts)?;
    #[cfg(unix)]
    let identity = directory_identity(&dir.metadata().map_err(|_| DENIED)?)?;
    #[cfg(not(unix))]
    let identity = directory_identity(&path.symlink_metadata().map_err(|_| DENIED)?)?;
    let folder = CheckedFolder {
        path,
        identity,
        #[cfg(unix)]
        dir,
    };
    folder.verify()?;
    Ok(folder)
}

fn folders(
    roots: &[WorkspaceRoot],
    id: Option<&str>,
    parts: &[String],
    offset: usize,
) -> Result<Value, String> {
    let Some(id) = id else {
        if !parts.is_empty() || offset != 0 {
            return Err(DENIED.into());
        }
        let rows: Vec<_> = roots
            .iter()
            .filter_map(|r| {
                let name = r.path.file_name()?.to_str()?;
                Some(json!({"id":r.id,"name":name}))
            })
            .collect();
        return Ok(json!({"folders":rows,"nextOffset":null,"truncated":false}));
    };
    if offset >= MAX_ENTRIES {
        return Err(DENIED.into());
    }
    let folder = resolve(roots, id, parts)?;
    if parts.len() == MAX_DEPTH {
        return Ok(json!({"folders":[],"nextOffset":null,"truncated":true}));
    }
    #[cfg(unix)]
    let (mut names, truncated) = unix::list(&folder.dir)?;
    #[cfg(not(unix))]
    let (mut names, truncated) = {
        let mut listing = fs::read_dir(&folder.path).map_err(|_| DENIED)?;
        let names: Vec<_> = listing
            .by_ref()
            .take(MAX_ENTRIES)
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                (component(&name) && directory(&entry.path())).then_some(name)
            })
            .collect();
        (names, listing.next().is_some())
    };
    folder.verify()?;
    names.sort_unstable();
    let next = (offset + PAGE < names.len()).then_some(offset + PAGE);
    let rows: Vec<_> = names
        .into_iter()
        .skip(offset)
        .take(PAGE)
        .map(|name| json!({"name":name}))
        .collect();
    Ok(json!({"folders":rows,"nextOffset":next,"truncated":truncated}))
}

// A retry after a lost reply must not duplicate a workspace or change its alias.
fn register(store: &Store, folder: &CheckedFolder) -> Result<Workspace, String> {
    folder.verify()?;
    let path = &folder.path;
    let name = path.file_name().and_then(|n| n.to_str()).ok_or(DENIED)?;
    let path = path.to_str().ok_or(DENIED)?;
    store.add_workspace(path, Some(name)).or_else(|_| {
        store
            .list_workspaces()
            .ok()
            .and_then(|rows| rows.into_iter().find(|w| w.path == path))
            .ok_or_else(|| DENIED.to_string())
    })
}

pub(crate) async fn dispatch(
    app: AppHandle,
    grant: FolderGrant,
    call: Call,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || match call {
        Call::Folders {
            root_id,
            parts,
            offset,
        } => {
            let page = folders(grant.roots(), root_id.as_deref(), &parts, offset as usize)?;
            grant.with_current(|| Ok(page))
        }
        Call::OpenFolder { root_id, parts } => {
            let path = resolve(grant.roots(), &root_id, &parts)?;
            let ws = grant.with_current(|| register(&app.state::<AppState>().store, &path))?;
            let _ = app.emit_to("main", "workspaces-changed", json!({}));
            Ok(json!({"id":ws.id,"name":ws.name}))
        }
        _ => Err(DENIED.into()),
    })
    .await
    .map_err(|_| DENIED.to_string())?
}

#[cfg(test)]
mod tests;
