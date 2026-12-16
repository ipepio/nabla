//! Opt-in workspace recall. Only explicitly tagged facts may cross the Pi
//! preflight boundary; no query, conversation or global memory is projected.
use crate::memory::MemoryStore;
use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

fn terms(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| s.chars().count() >= 4 && s.len() <= 64)
        .map(str::to_lowercase)
        .filter(|s| {
            !matches!(
                s.as_str(),
                "this"
                    | "that"
                    | "with"
                    | "from"
                    | "para"
                    | "como"
                    | "este"
                    | "esta"
                    | "sobre"
                    | "quiero"
            )
        })
        .take(64)
        .collect()
}

fn sensitive(text: &str) -> bool {
    let lower = text.to_lowercase();
    [
        "password",
        "contraseña",
        "token",
        "secret",
        "api key",
        "api_key",
        "apikey",
        "bearer ",
        "private key",
        "sk-",
        "ssh-",
        "@",
        "://",
        "credential",
        "credencial",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
        || text.split_whitespace().any(|s| s.len() >= 40)
}

fn select(memory: &MemoryStore, workspace: &str, prompt: &str, now: i64) -> Vec<String> {
    let query = terms(prompt);
    if query.is_empty() || workspace.is_empty() {
        return vec![];
    }
    let scope = format!("workspace:{workspace}");
    let mut ranked = vec![];
    for note in memory.search(None, Some(&scope), 48).unwrap_or_default() {
        if note.scope != scope
            || !(0..=90 * 86400).contains(&now.saturating_sub(note.updated_at))
            || !matches!(
                note.kind.as_str(),
                "preference" | "decision" | "fact" | "project"
            )
            || !note.tags.split(',').any(|tag| tag.trim() == "recall")
        {
            continue;
        }
        let hint = format!("{}: {}", note.title, note.content);
        if hint.chars().count() > 480 || sensitive(&hint) {
            continue;
        }
        let words = terms(&hint);
        let score = words.intersection(&query).count();
        if score >= 2 {
            ranked.push((score, note.updated_at, hint));
        }
    }
    ranked.sort_unstable_by(|a, b| b.cmp(a));
    ranked
        .into_iter()
        .take(2)
        .map(|(_, _, text)| text)
        .collect()
}

/// Held until `prompt` preflight returns. Pi reads it in before_agent_start,
/// before acknowledging the RPC, and only for this exact session and cwd.
pub(super) struct Lease(PathBuf);

impl Drop for Lease {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub(super) fn prepare(
    data: &Path,
    memory: &MemoryStore,
    session: &str,
    workspace: &str,
    prompt: &str,
) -> Option<Lease> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    let hints = select(memory, workspace, prompt, now.as_secs() as i64);
    if hints.is_empty() {
        return None;
    }
    let directory = data.join("recall");
    fs::create_dir_all(&directory).ok()?;
    let name = Path::new(session).file_name()?.to_str()?;
    let path = directory.join(format!("{name}.json"));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(&path).ok()?;
    let lease = Lease(path);
    let payload = serde_json::json!({
        "workspace": workspace, "session": session, "createdMs": now.as_millis(), "hints": hints,
    });
    serde_json::to_writer(file, &payload).ok()?;
    Some(lease)
}

/// The sole desktop owner calls this before starting children after a crash.
pub(crate) fn clear_stale_recall(data: &Path) {
    let dir = data.join("recall");
    if dir.symlink_metadata().is_ok_and(|m| m.is_dir())
        && let Ok(files) = fs::read_dir(dir)
    {
        for entry in files.flatten() {
            if entry.file_name().to_string_lossy().ends_with(".jsonl.json") {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recall_is_scoped_recent_bounded_and_only_for_marked_facts() {
        let dir = super::super::tests::TempSeedDir::new("recall");
        let root = dir.home();
        let memory = MemoryStore::open(&root.join("memory.db")).unwrap();
        let save = |title, scope, tag| {
            memory
                .save(title, "Rust windows build", Some("decision"), tag, scope)
                .unwrap()
        };
        let scope = Some("workspace:/project");
        let tag = Some("recall");
        save("Global", None, tag);
        save("Other", Some("workspace:/other"), tag);
        save("Not marked", scope, None);
        save("password = abc", scope, tag);
        let stamp = save("First", scope, tag).updated_at;
        assert_eq!(
            select(&memory, "/project", "rust build", stamp),
            ["First: Rust windows build"]
        );
        assert!(select(&memory, "/project", "rust unrelated", stamp).is_empty());
        assert!(select(&memory, "/project", "rust build", stamp + 91 * 86400).is_empty());
        save("Second", scope, tag);
        save("Third", scope, tag);
        let lease = prepare(
            &root,
            &memory,
            "/tmp/s.jsonl",
            "/project",
            "rust build PRIVATE",
        )
        .unwrap();
        let raw = fs::read_to_string(&lease.0).unwrap();
        assert!(!raw.contains("PRIVATE"));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&raw).unwrap()["hints"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let path = lease.0.clone();
        drop(lease);
        assert!(!path.exists());
    }
}
