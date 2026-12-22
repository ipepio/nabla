//! Transactional JSON ledger for Nabla Tasks.
//!
//! Stores human-configured definitions in `<config>/tasks.json` (atomic writes on
//! explicit user changes only) and run metadata in `<data>/tasks-journal.jsonl`
//! (durable append-only journal). Fails closed on corruption or external edits,
//! rolls back memory on errors, and marks crashed non-terminal runs `Interrupted`.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::model::{
    Definition, Draft, Run, Status, check, normalize_and_validate_draft, normalize_reason,
    validate_definition, validate_id, validate_request_id, validate_workspace,
};

const CONFIG_FILE_NAME: &str = "tasks.json";
const JOURNAL_FILE_NAME: &str = "tasks-journal.jsonl";
const FORMAT_VERSION: u32 = 1;
const INTERRUPTED_REASON: &str = "interrupted by restart or crash";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConfigFile {
    version: u32,
    definitions: Vec<Definition>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum JournalEntry {
    Begin {
        version: u32,
        run: Box<Run>,
    },
    Bind {
        version: u32,
        #[serde(rename = "runId")]
        run_id: String,
        #[serde(rename = "sessionId")]
        session_id: i64,
    },
    Transition {
        version: u32,
        #[serde(rename = "runId")]
        run_id: String,
        status: Status,
        reason: Option<String>,
        now: i64,
    },
}

#[derive(Debug, Clone)]
pub struct Ledger {
    config_path: PathBuf,
    journal_path: PathBuf,
    definitions: Vec<Definition>,
    runs: Vec<Run>,
    config_snapshot: Option<Vec<u8>>,
    journal_snapshot: Option<Vec<u8>>,
}

impl Ledger {
    pub fn open(config: &Path, data: &Path) -> Result<Self, String> {
        validate_dir_arg(config, "config")?;
        validate_dir_arg(data, "data")?;
        let config_path = config.join(CONFIG_FILE_NAME);
        let journal_path = data.join(JOURNAL_FILE_NAME);
        let config_snapshot = read_snapshot(&config_path)?;
        let definitions = config_snapshot
            .as_deref()
            .map(parse_config)
            .transpose()?
            .unwrap_or_default();
        let journal_snapshot = read_snapshot(&journal_path)?;
        let runs = journal_snapshot
            .as_deref()
            .map(replay_journal)
            .transpose()?
            .unwrap_or_default();

        let mut ledger = Self {
            config_path,
            journal_path,
            definitions,
            runs,
            config_snapshot,
            journal_snapshot,
        };
        ledger.interrupt_stale_runs()?;
        Ok(ledger)
    }

    pub fn definitions(&self) -> &[Definition] {
        &self.definitions
    }

    pub fn runs(&self) -> &[Run] {
        &self.runs
    }

    pub fn save(
        &mut self,
        workspace_id: i64,
        path: &str,
        id: Option<&str>,
        revision: Option<u64>,
        draft: Draft,
    ) -> Result<Definition, String> {
        self.verify()?;
        validate_workspace(workspace_id, path)?;
        let draft = normalize_and_validate_draft(draft)?;
        let mut next_defs = self.definitions.clone();

        let saved = match (id, revision) {
            (None, None) => {
                let def = Definition {
                    id: self.unique_id()?,
                    workspace_id,
                    workspace_path: path.to_string(),
                    revision: 1,
                    draft,
                    paused: false,
                };
                next_defs.push(def.clone());
                def
            }
            (None, Some(_)) => return Err("revision must be omitted when creating a task".into()),
            (Some(_), None) => return Err("revision is required when updating a task".into()),
            (Some(task_id), Some(expected_rev)) => {
                let idx = self.checked_def_index(workspace_id, task_id, expected_rev)?;
                check(
                    next_defs[idx].workspace_path == path,
                    "task belongs to a different workspace path",
                )?;
                next_defs[idx].revision = next_rev(next_defs[idx].revision)?;
                next_defs[idx].draft = draft;
                next_defs[idx].clone()
            }
        };

        self.commit_definitions(next_defs)?;
        Ok(saved)
    }

    pub fn pause(
        &mut self,
        workspace_id: i64,
        id: &str,
        revision: u64,
        paused: bool,
    ) -> Result<(), String> {
        self.verify()?;
        let idx = self.checked_def_index(workspace_id, id, revision)?;
        if self.definitions[idx].paused == paused {
            return Ok(());
        }
        let mut next_defs = self.definitions.clone();
        next_defs[idx].paused = paused;
        next_defs[idx].revision = next_rev(next_defs[idx].revision)?;
        self.commit_definitions(next_defs)
    }

    pub fn delete(&mut self, workspace_id: i64, id: &str, revision: u64) -> Result<(), String> {
        self.verify()?;
        let idx = self.checked_def_index(workspace_id, id, revision)?;
        let mut next_defs = self.definitions.clone();
        next_defs.remove(idx);
        self.commit_definitions(next_defs)
    }

    pub fn begin(
        &mut self,
        task: &Definition,
        request_id: &str,
        due_at: Option<i64>,
        now: i64,
    ) -> Result<(Run, bool), String> {
        self.verify()?;
        validate_request_id(request_id)?;
        check(now >= 0, "now must be a non-negative Unix timestamp")?;
        check(
            due_at.is_none_or(|d| d >= 0),
            "dueAt must be a non-negative Unix timestamp",
        )?;

        let idx = find_index(&self.definitions, |d| d.id == task.id, "task", &task.id)?;
        let approved = &self.definitions[idx];
        check(
            approved.workspace_id == task.workspace_id
                && approved.workspace_path == task.workspace_path,
            "task workspace does not match approved definition",
        )?;
        check(!approved.paused, "cannot begin a paused task")?;
        check(
            approved == task,
            "task does not match approved ledger revision",
        )?;

        if let Some(existing) = self.runs.iter().find(|r| r.request_id == request_id) {
            check(
                existing.task.id == task.id && existing.due_at == due_at,
                "requestId already used by another task or occurrence",
            )?;
            return Ok((existing.clone(), false));
        }
        if let Some(existing) = due_at.and_then(|due| {
            self.runs
                .iter()
                .find(|r| r.task.id == task.id && r.due_at == Some(due))
        }) {
            return Ok((existing.clone(), false));
        }
        check(
            !self
                .runs
                .iter()
                .any(|r| r.task.id == task.id && !r.status.terminal()),
            "task already has an active run",
        )?;

        let run = Run {
            id: self.unique_id()?,
            request_id: request_id.to_string(),
            task: approved.clone(),
            session_id: None,
            status: Status::Queued,
            reason: None,
            started_at: now,
            ended_at: None,
            due_at,
        };
        self.append_entry(&JournalEntry::Begin {
            version: FORMAT_VERSION,
            run: Box::new(run.clone()),
        })?;
        self.runs.push(run.clone());
        Ok((run, true))
    }

    pub fn bind(&mut self, run_id: &str, session_id: i64) -> Result<(), String> {
        self.verify()?;
        validate_id(run_id, "run id")?;
        check(session_id > 0, "sessionId must be positive")?;
        let idx = find_index(&self.runs, |r| r.id == run_id, "run", run_id)?;
        if self.runs[idx].session_id == Some(session_id) {
            return Ok(());
        }
        self.append_entry(&JournalEntry::Bind {
            version: FORMAT_VERSION,
            run_id: run_id.to_string(),
            session_id,
        })?;
        self.runs[idx].session_id = Some(session_id);
        Ok(())
    }

    pub fn transition(
        &mut self,
        run_id: &str,
        status: Status,
        reason: Option<String>,
        now: i64,
    ) -> Result<(), String> {
        // A definition edit stops admission but cannot prevent cleanup of a
        // previously admitted run. Its snapshot lives in the journal.
        if status.terminal() {
            self.verify_journal()?;
        } else {
            self.verify()?;
        }
        validate_id(run_id, "run id")?;
        check(now >= 0, "now must be a non-negative Unix timestamp")?;
        let reason = normalize_reason(reason)?;
        let idx = find_index(&self.runs, |r| r.id == run_id, "run", run_id)?;
        let mut candidate = self.runs[idx].clone();
        apply_transition(&mut candidate, status, reason.clone(), now)?;
        self.append_entry(&JournalEntry::Transition {
            version: FORMAT_VERSION,
            run_id: run_id.to_string(),
            status,
            reason,
            now,
        })?;
        self.runs[idx] = candidate;
        Ok(())
    }

    pub fn verify(&self) -> Result<(), String> {
        self.verify_config()?;
        self.verify_journal()
    }

    pub fn verify_config(&self) -> Result<(), String> {
        check(
            read_snapshot(&self.config_path)? == self.config_snapshot,
            "Task configuration changed on disk. Restart and review it to resume scheduling.",
        )
    }

    fn verify_journal(&self) -> Result<(), String> {
        check(
            read_snapshot(&self.journal_path)? == self.journal_snapshot,
            "task journal file changed externally on disk",
        )
    }

    fn checked_def_index(
        &self,
        workspace_id: i64,
        id: &str,
        revision: u64,
    ) -> Result<usize, String> {
        check(workspace_id > 0, "workspaceId must be positive")?;
        validate_id(id, "task id")?;
        let idx = find_index(&self.definitions, |d| d.id == id, "task", id)?;
        check(
            self.definitions[idx].workspace_id == workspace_id,
            "task belongs to a different workspace",
        )?;
        check(
            self.definitions[idx].revision == revision,
            "stale task revision",
        )?;
        Ok(idx)
    }

    fn interrupt_stale_runs(&mut self) -> Result<(), String> {
        let wall_now = unix_now();
        let pending: Vec<(usize, String, i64)> = self
            .runs
            .iter()
            .enumerate()
            .filter(|(_, r)| !r.status.terminal())
            .map(|(i, r)| (i, r.id.clone(), wall_now.max(r.started_at)))
            .collect();
        if pending.is_empty() {
            return Ok(());
        }
        let mut payload = Vec::new();
        for (_, run_id, ts) in &pending {
            encode_journal_line(
                &JournalEntry::Transition {
                    version: FORMAT_VERSION,
                    run_id: run_id.clone(),
                    status: Status::Interrupted,
                    reason: Some(INTERRUPTED_REASON.to_string()),
                    now: *ts,
                },
                &mut payload,
            )?;
        }
        self.append_journal_bytes(&payload)?;
        for (idx, _, ts) in pending {
            self.runs[idx].status = Status::Interrupted;
            self.runs[idx].reason = Some(INTERRUPTED_REASON.to_string());
            self.runs[idx].ended_at = Some(ts);
        }
        Ok(())
    }

    fn commit_definitions(&mut self, next_defs: Vec<Definition>) -> Result<(), String> {
        let body = ConfigFile {
            version: FORMAT_VERSION,
            definitions: next_defs,
        };
        let bytes = serde_json::to_vec_pretty(&body)
            .map_err(|e| format!("failed to serialize task config: {e}"))?;
        write_atomic(&self.config_path, &bytes)?;
        self.definitions = body.definitions;
        self.config_snapshot = Some(bytes);
        Ok(())
    }

    fn append_entry(&mut self, entry: &JournalEntry) -> Result<(), String> {
        let mut line = Vec::new();
        encode_journal_line(entry, &mut line)?;
        self.append_journal_bytes(&line)
    }

    fn append_journal_bytes(&mut self, bytes: &[u8]) -> Result<(), String> {
        let prev_len = self.journal_snapshot.as_ref().map(|b| b.len() as u64);
        append_durable(&self.journal_path, bytes, prev_len)?;
        match &mut self.journal_snapshot {
            Some(existing) => existing.extend_from_slice(bytes),
            None => self.journal_snapshot = Some(bytes.to_vec()),
        }
        Ok(())
    }

    fn unique_id(&self) -> Result<String, String> {
        for _ in 0..8 {
            let id = random_hex::<16>()?;
            let clash = self.definitions.iter().any(|d| d.id == id)
                || self.runs.iter().any(|r| r.id == id || r.task.id == id);
            if !clash {
                return Ok(id);
            }
        }
        Err("failed to generate unique identifier".to_string())
    }
}

fn next_rev(rev: u64) -> Result<u64, String> {
    rev.checked_add(1)
        .ok_or_else(|| "task revision overflow".to_string())
}

fn validate_dir_arg(dir: &Path, label: &str) -> Result<(), String> {
    let raw = dir.to_string_lossy();
    if raw.is_empty() || raw.contains('\0') {
        return Err(format!("{label} directory path is invalid"));
    }
    match fs::metadata(dir) {
        Ok(meta) if !meta.is_dir() => Err(format!("{label} path is not a directory")),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("cannot inspect {label} directory: {e}")),
    }
}

fn find_index<T>(
    items: &[T],
    pred: impl Fn(&T) -> bool,
    kind: &str,
    id: &str,
) -> Result<usize, String> {
    items
        .iter()
        .position(pred)
        .ok_or_else(|| format!("{kind} not found: {id}"))
}

fn parse_config(bytes: &[u8]) -> Result<Vec<Definition>, String> {
    let cfg: ConfigFile =
        serde_json::from_slice(bytes).map_err(|e| format!("corrupt task config: {e}"))?;
    check(
        cfg.version == FORMAT_VERSION,
        "unsupported task config version",
    )?;
    let mut seen = HashSet::with_capacity(cfg.definitions.len());
    for def in &cfg.definitions {
        validate_definition(def)?;
        check(seen.insert(def.id.as_str()), "duplicate task id in config")?;
    }
    Ok(cfg.definitions)
}

fn replay_journal(bytes: &[u8]) -> Result<Vec<Run>, String> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let text = std::str::from_utf8(bytes).map_err(|e| format!("corrupt journal utf-8: {e}"))?;
    let mut runs: Vec<Run> = Vec::new();
    let (mut run_ids, mut req_ids, mut due_claims) =
        (HashSet::new(), HashSet::new(), HashSet::new());

    for (i, raw_line) in text
        .strip_suffix('\n')
        .unwrap_or(text)
        .split('\n')
        .enumerate()
    {
        let entry: JournalEntry =
            serde_json::from_str(raw_line.strip_suffix('\r').unwrap_or(raw_line))
                .map_err(|e| format!("corrupt journal entry at line {}: {e}", i + 1))?;
        match entry {
            JournalEntry::Begin { version, run } => {
                let run = *run;
                check(version == FORMAT_VERSION, "unsupported journal version")?;
                validate_id(&run.id, "run id")?;
                validate_request_id(&run.request_id)?;
                validate_definition(&run.task)?;
                check(
                    run.started_at >= 0 && run.due_at.is_none_or(|d| d >= 0),
                    "invalid journal timestamp",
                )?;
                check(
                    run.status == Status::Queued
                        && run.ended_at.is_none()
                        && run.session_id.is_none(),
                    "journal begin entry must start queued and unbound",
                )?;
                check(
                    run_ids.insert(run.id.clone()) && req_ids.insert(run.request_id.clone()),
                    "duplicate run or request id in journal",
                )?;
                if let Some(due) = run.due_at {
                    check(
                        due_claims.insert((run.task.id.clone(), due)),
                        "duplicate dueAt in journal",
                    )?;
                }
                check(
                    !runs
                        .iter()
                        .any(|r| r.task.id == run.task.id && !r.status.terminal()),
                    "journal contains overlapping live runs for task",
                )?;
                runs.push(run);
            }
            JournalEntry::Bind {
                version,
                run_id,
                session_id,
            } => {
                check(version == FORMAT_VERSION, "unsupported journal version")?;
                check(session_id > 0, "journal bind sessionId must be positive")?;
                let idx = find_index(&runs, |r| r.id == run_id, "run", &run_id)?;
                runs[idx].session_id = Some(session_id);
            }
            JournalEntry::Transition {
                version,
                run_id,
                status,
                reason,
                now,
            } => {
                check(version == FORMAT_VERSION, "unsupported journal version")?;
                check(now >= 0, "invalid journal timestamp")?;
                let idx = find_index(&runs, |r| r.id == run_id, "run", &run_id)?;
                apply_transition(&mut runs[idx], status, normalize_reason(reason)?, now)?;
            }
        }
    }
    Ok(runs)
}

fn apply_transition(
    run: &mut Run,
    next: Status,
    reason: Option<String>,
    now: i64,
) -> Result<(), String> {
    check(!run.status.terminal(), "cannot transition a finalized run")?;
    check(
        now >= run.started_at,
        "transition timestamp precedes run start",
    )?;
    let valid = matches!(
        (run.status, next),
        (
            Status::Queued,
            Status::Running
                | Status::Failed
                | Status::Blocked
                | Status::Cancelled
                | Status::Interrupted
        ) | (
            Status::Running,
            Status::WaitingForUser
                | Status::Completed
                | Status::Failed
                | Status::Blocked
                | Status::Cancelled
                | Status::Interrupted
        ) | (
            Status::WaitingForUser,
            Status::Running
                | Status::Failed
                | Status::Blocked
                | Status::Cancelled
                | Status::Interrupted
        )
    );
    if !valid {
        return Err(format!(
            "invalid run transition from {:?} to {:?}",
            run.status, next
        ));
    }
    run.status = next;
    run.reason = reason;
    if next.terminal() {
        run.ended_at = Some(now);
    }
    Ok(())
}

fn encode_journal_line(entry: &JournalEntry, out: &mut Vec<u8>) -> Result<(), String> {
    serde_json::to_writer(&mut *out, entry).map_err(|e| format!("serialize journal entry: {e}"))?;
    out.push(b'\n');
    Ok(())
}

fn read_snapshot(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.file_type().is_file() => {
            Err(format!("expected regular file at {}", path.display()))
        }
        Ok(_) => fs::read(path)
            .map(Some)
            .map_err(|e| format!("read {}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("inspect {}: {e}", path.display())),
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "missing parent directory".to_string())?;
    fs::create_dir_all(parent).map_err(|e| format!("create dir failed: {e}"))?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("tasks");
    let tmp = parent.join(format!(".{name}.{}.tmp", random_hex::<8>()?));
    let write_res = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if let Err(err) = write_res.and_then(|()| fs::rename(&tmp, path)) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("atomic write failed: {err}"));
    }
    sync_dir(parent);
    Ok(())
}

fn append_durable(path: &Path, bytes: &[u8], prev_len: Option<u64>) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "missing parent directory".to_string())?;
    fs::create_dir_all(parent).map_err(|e| format!("create dir failed: {e}"))?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("open journal failed: {e}"))?;
    if let Err(err) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        match prev_len {
            Some(len) => {
                if let Ok(f) = OpenOptions::new().write(true).open(path) {
                    let _ = f.set_len(len);
                    let _ = f.sync_all();
                }
            }
            None => {
                let _ = fs::remove_file(path);
            }
        }
        return Err(format!("append journal failed: {err}"));
    }
    if prev_len.is_none() {
        sync_dir(parent);
    }
    Ok(())
}

fn sync_dir(_dir: &Path) {
    #[cfg(unix)]
    if let Ok(handle) = fs::File::open(_dir) {
        let _ = handle.sync_all();
    }
}

fn random_hex<const N: usize>() -> Result<String, String> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).map_err(|e| format!("entropy error: {e}"))?;
    let mut out = String::with_capacity(N * 2);
    for b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs().min(i64::MAX as u64) as i64)
        .unwrap_or(0)
}

#[cfg(test)]
#[path = "ledger_tests.rs"]
mod ledger_tests;
