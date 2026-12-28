//! Traverse from an already approved directory descriptor, never by reopening
//! a path supplied by a peer. No-follow applies to every individual component.
use super::{DENIED, MAX_ENTRIES, component};
use nabla_remote::WorkspaceRoot;
use std::{
    ffi::{CStr, CString},
    fs::{File, OpenOptions},
    os::{
        fd::{AsRawFd, FromRawFd, IntoRawFd},
        unix::fs::OpenOptionsExt,
    },
};
const FLAGS: libc::c_int = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;

fn child(parent: &File, name: &CStr) -> Result<File, String> {
    // SAFETY: parent stays open for this call and name is NUL terminated. No
    // O_CREAT; the returned descriptor, if any, is exclusively owned here.
    let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), FLAGS) };
    if fd < 0 {
        return Err(DENIED.into());
    }
    // SAFETY: openat returned a new descriptor and we transfer it once.
    Ok(unsafe { File::from_raw_fd(fd) })
}

pub(super) fn pin(root: &WorkspaceRoot, parts: &[String]) -> Result<File, String> {
    let mut current = OpenOptions::new()
        .read(true)
        .custom_flags(FLAGS)
        .open(&root.path)
        .map_err(|_| DENIED)?;
    if !root.matches(&current.metadata().map_err(|_| DENIED)?) {
        return Err(DENIED.into());
    }
    for name in parts {
        if !component(name) {
            return Err(DENIED.into());
        }
        current = child(&current, &CString::new(name.as_str()).map_err(|_| DENIED)?)?;
    }
    Ok(current)
}

struct Entries(*mut libc::DIR);
impl Drop for Entries {
    fn drop(&mut self) {
        // SAFETY: constructed once from a successful fdopendir, never shared.
        unsafe {
            libc::closedir(self.0);
        }
    }
}

pub(super) fn list(dir: &File) -> Result<(Vec<String>, bool), String> {
    let fd = dir.try_clone().map_err(|_| DENIED)?.into_raw_fd();
    // SAFETY: ownership of the duplicated fd transfers to DIR on success only.
    let raw = unsafe { libc::fdopendir(fd) };
    if raw.is_null() {
        // SAFETY: fdopendir failed, so we still own the descriptor.
        unsafe {
            libc::close(fd);
        }
        return Err(DENIED.into());
    }
    let entries = Entries(raw);
    let mut names = Vec::new();
    let mut scanned = 0;
    loop {
        // SAFETY: this cursor is local; each name is copied before the next call.
        let entry = unsafe { libc::readdir(entries.0) };
        if entry.is_null() {
            return Ok((names, false));
        }
        // SAFETY: readdir returned a valid dirent with a NUL-terminated d_name.
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
        if matches!(name.to_bytes(), b"." | b"..") {
            continue;
        }
        if scanned == MAX_ENTRIES {
            return Ok((names, true));
        }
        scanned += 1;
        if let Ok(label) = name.to_str()
            && component(label)
            && child(dir, name).is_ok()
        {
            names.push(label.to_owned());
        }
    }
}
