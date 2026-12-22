//! Persistent missed-work queue for scheduled Tasks.
//!
//! Rules protected by this module:
//! - Persists small, atomic JSON state in `<data_dir>/task-queue.json` using
//!   temp-file + rename so a crash never leaves a half-written queue.
//! - Re-anchors per definition on creation, revision change, or pause/resume
//!   without backfilling past occurrences, and prunes stale or unscheduled IDs.
//! - Keeps a monotonic per-definition checkpoint so backward clock steps across
//!   restarts cannot requeue already-consumed or skipped occurrences.
//! - Coalesces unconsumed occurrences to the latest due instant, preserves
//!   `Missed::OnStartup` across delayed wakes while awake so relaunch catches
//!   up once, and avoids disk writes on idle ticks.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::model::Definition;
use super::schedule::{Missed, Schedule};

const QUEUE_FILE: &str = "task-queue.json";
const FORMAT_VERSION: u32 = 1;

fn default_version() -> u32 {
    FORMAT_VERSION
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueueFile {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    suspended: bool,
    #[serde(default)]
    entries: BTreeMap<String, Entry>,
}

impl Default for QueueFile {
    fn default() -> Self {
        Self {
            version: FORMAT_VERSION,
            suspended: false,
            entries: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    revision: u64,
    paused: bool,
    /// Exclusive lower bound (UTC Unix seconds) for future occurrence checks.
    after: i64,
    /// Pending due occurrence (UTC Unix seconds), awaiting manual start,
    /// dismissal, or durable claim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    due: Option<i64>,
}

/// Durable due-work tracker owned by the host scheduler.
#[derive(Debug)]
pub struct Queue {
    path: PathBuf,
    state: QueueFile,
}

impl Queue {
    /// Opens `<data>/task-queue.json`, starting empty when the file does not
    /// yet exist. Corrupt files and I/O errors fail loudly.
    pub fn open(data: &Path) -> Result<Self, String> {
        let path = data.join(QUEUE_FILE);
        let state = load_state(&path)?;
        Ok(Self { path, state })
    }

    /// Reconciles definitions against `now` (UTC Unix seconds) and records any
    /// newly due occurrences. Writes to disk only when persisted state changes.
    pub fn refresh(
        &mut self,
        definitions: &[Definition],
        now: i64,
        startup: bool,
    ) -> Result<(), String> {
        let mut next = self.state.clone();
        let mut live_ids = BTreeSet::new();

        for def in definitions {
            let Some(schedule) = def.draft.schedule.as_ref() else {
                continue;
            };
            live_ids.insert(def.id.as_str());
            refresh_entry(&mut next.entries, def, schedule, now, startup)?;
        }

        next.entries.retain(|id, _| live_ids.contains(id.as_str()));
        self.commit(next)
    }

    /// Returns the pending due occurrence for `id`, if any.
    pub fn due(&self, id: &str) -> Option<i64> {
        self.state.entries.get(id).and_then(|entry| entry.due)
    }

    /// Marks `instant` as handled (dismissed or durably claimed) for `id`,
    /// advancing its checkpoint so repeats cannot be requeued.
    pub fn consume(&mut self, id: &str, instant: i64) -> Result<(), String> {
        let Some(current) = self.state.entries.get(id) else {
            return Ok(());
        };
        let next_after = current.after.max(instant);
        let next_due = match current.due {
            Some(due) if instant >= due => None,
            other => other,
        };
        if next_after == current.after && next_due == current.due {
            return Ok(());
        }

        let mut next = self.state.clone();
        if let Some(entry) = next.entries.get_mut(id) {
            entry.after = next_after;
            entry.due = next_due;
        }
        self.commit(next)
    }

    /// Returns whether profile-wide automatic dispatch is suspended.
    pub fn suspended(&self) -> bool {
        self.state.suspended
    }

    /// Persists the profile-wide suspension switch when its value changes.
    pub fn suspend(&mut self, value: bool) -> Result<(), String> {
        if self.state.suspended == value {
            return Ok(());
        }
        let mut next = self.state.clone();
        next.suspended = value;
        self.commit(next)
    }

    fn commit(&mut self, next: QueueFile) -> Result<(), String> {
        if next != self.state {
            write_state(&self.path, &next)?;
            self.state = next;
        }
        Ok(())
    }
}

fn refresh_entry(
    entries: &mut BTreeMap<String, Entry>,
    def: &Definition,
    schedule: &Schedule,
    now: i64,
    startup: bool,
) -> Result<(), String> {
    match entries.get_mut(&def.id) {
        None => {
            if !def.paused {
                schedule.validate()?;
            }
            entries.insert(
                def.id.clone(),
                Entry {
                    revision: def.revision,
                    paused: def.paused,
                    after: now,
                    due: None,
                },
            );
        }
        Some(entry) if entry.revision != def.revision => {
            if !def.paused {
                schedule.validate()?;
            }
            entry.revision = def.revision;
            entry.paused = def.paused;
            entry.after = now;
            entry.due = None;
        }
        Some(entry) if entry.paused != def.paused => {
            if !def.paused {
                schedule.validate()?;
            }
            entry.paused = def.paused;
            entry.after = entry.after.max(now);
            entry.due = None;
        }
        Some(entry) if def.paused => {
            entry.due = None;
        }
        Some(entry) => {
            evaluate_active(entry, schedule, now, startup)?;
        }
    }
    Ok(())
}

fn evaluate_active(
    entry: &mut Entry,
    schedule: &Schedule,
    now: i64,
    startup: bool,
) -> Result<(), String> {
    if now <= entry.after {
        return Ok(());
    }

    let catchup = startup || matches!(schedule.missed, Missed::Latest);
    if let Some(due_at) = schedule.due(entry.after, now, catchup)? {
        if due_at > entry.after {
            if entry.due.is_none_or(|prev| due_at > prev) {
                entry.due = Some(due_at);
            }
            entry.after = entry.after.max(due_at);
        }
        return Ok(());
    }

    // Advance the checkpoint once an occurrence is permanently skipped so a
    // backward clock step cannot make it appear on-time later. Leave
    // `Missed::OnStartup` un-advanced while awake so relaunch catches up once.
    if matches!(schedule.missed, Missed::Skip)
        && schedule
            .next(entry.after, 1)?
            .first()
            .is_some_and(|&next_at| next_at <= now)
    {
        entry.after = entry.after.max(now);
    }
    Ok(())
}

fn load_state(path: &Path) -> Result<QueueFile, String> {
    match fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str(&raw)
            .map_err(|err| format!("failed to parse task queue file: {err}")),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(QueueFile::default()),
        Err(err) => Err(format!("failed to read task queue file: {err}")),
    }
}

fn write_state(path: &Path, state: &QueueFile) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("failed to create task queue directory: {err}"))?;
    }
    let body = serde_json::to_string_pretty(state)
        .map_err(|err| format!("failed to serialize task queue: {err}"))?;
    let tmp = path.with_extension("json.tmp");
    if let Err(err) = fs::write(&tmp, body) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("failed to write temporary task queue file: {err}"));
    }
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("failed to replace task queue file: {err}"));
    }
    Ok(())
}
