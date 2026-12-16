//! File-change evidence shared by the document editor, JSONL cursors and usage cache.

use std::fs::{File, Metadata};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Read, Seek, SeekFrom};

/// A hint, not a content hash: the editor periodically requests an unconditional
/// read as well. Include file identity on Unix to detect atomic replacements.
pub(crate) fn file_revision(meta: &std::fs::Metadata) -> Option<String> {
    let modified = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    let stamp = format!("{}:{}", meta.len(), modified.as_nanos());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(format!(
            "{stamp}:{}:{}:{}:{}",
            meta.dev(),
            meta.ino(),
            meta.ctime(),
            meta.ctime_nsec()
        ))
    }
    #[cfg(not(unix))]
    {
        Some(stamp)
    }
}

pub(crate) fn identity(meta: &Metadata, session_id: i64) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        format!("{session_id}:{}:{}", meta.dev(), meta.ino())
    }
    #[cfg(not(unix))]
    {
        format!("{session_id}:{:?}", meta.created().ok())
    }
}

// A truncate followed by rapid regrowth can look like an append. Check a small
// window at the old EOF before trusting the cursor. No file bytes travel in it.
pub(crate) fn anchor(file: &mut File, end: u64) -> io::Result<String> {
    let mut bytes = [0; 128];
    let n = end.min(bytes.len() as u64);
    file.seek(SeekFrom::Start(end - n))?;
    file.read_exact(&mut bytes[..n as usize])?;
    let mut hash = DefaultHasher::new();
    bytes[..n as usize].hash(&mut hash);
    Ok(format!("{:x}", hash.finish()))
}
