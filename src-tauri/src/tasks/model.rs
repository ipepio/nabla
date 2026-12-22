//! Core domain models and input validation for Nabla Tasks.
//!
//! Payloads serialize camelCase to mirror TypeScript contracts. Session
//! transcripts stay in Pi's JSONL files (`sessions/task-{run.id}.jsonl`).

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const MIN_TIMEOUT_MINUTES: u32 = 1;
pub const MAX_TIMEOUT_MINUTES: u32 = 120;
pub const DEFAULT_WAIT_MINUTES: u32 = 24 * 60;
const MAX_WAIT_MINUTES: u32 = 7 * DEFAULT_WAIT_MINUTES;

fn default_wait_minutes() -> u32 {
    DEFAULT_WAIT_MINUTES
}
const MAX_ID_LEN: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    Interactive,
    Assisted,
    Autonomous,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Queued,
    Running,
    WaitingForUser,
    Completed,
    Failed,
    Blocked,
    Cancelled,
    Interrupted,
}

impl Status {
    pub const fn terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Blocked | Self::Cancelled | Self::Interrupted
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    pub name: String,
    pub instructions: String,
    pub provider: String,
    pub model: String,
    pub effort: Option<String>,
    pub mode: Mode,
    #[serde(default)]
    pub access: Option<super::access::TaskAccess>,
    pub schedule: Option<super::schedule::Schedule>,
    pub automatic: bool,
    pub timeout_minutes: u32,
    #[serde(default = "default_wait_minutes")]
    pub wait_timeout_minutes: u32,
    pub required_file: Option<String>,
    #[serde(default)]
    pub automation: Option<super::automation::Automation>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Definition {
    pub id: String,
    pub workspace_id: i64,
    pub workspace_path: String,
    pub revision: u64,
    pub draft: Draft,
    pub paused: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub id: String,
    pub request_id: String,
    pub task: Definition,
    pub session_id: Option<i64>,
    pub status: Status,
    pub reason: Option<String>,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub due_at: Option<i64>,
}

impl Run {
    pub fn session_rel_path(&self) -> String {
        format!("sessions/task-{}.jsonl", self.id)
    }

    pub fn session_path(&self, data_dir: &Path) -> PathBuf {
        data_dir.join(self.session_rel_path())
    }
}

pub(crate) fn check(cond: bool, msg: &str) -> Result<(), String> {
    if cond { Ok(()) } else { Err(msg.to_string()) }
}

pub(crate) fn validate_id(value: &str, label: &str) -> Result<(), String> {
    if value.is_empty() || value.len() > MAX_ID_LEN {
        return Err(format!("{label} must be 1..={MAX_ID_LEN} characters"));
    }
    if !value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(format!("{label} contains invalid characters"));
    }
    Ok(())
}

/// Validates caller-supplied request IDs (UUIDs and safe ordinary tokens).
pub(crate) fn validate_request_id(value: &str) -> Result<(), String> {
    check(
        !value.is_empty() && value.len() <= MAX_ID_LEN,
        "requestId length out of range",
    )?;
    check(
        value != "." && !value.contains(".."),
        "requestId must not contain traversal segments",
    )?;
    let valid_chars = value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'));
    check(valid_chars, "requestId contains unsupported characters")
}

pub(crate) fn validate_workspace(workspace_id: i64, workspace_path: &str) -> Result<(), String> {
    check(workspace_id > 0, "workspaceId must be positive")?;
    check(
        !workspace_path.trim().is_empty()
            && workspace_path == workspace_path.trim()
            && !workspace_path.chars().any(char::is_control),
        "workspacePath is blank or contains control characters",
    )?;
    let path = Path::new(workspace_path);
    check(
        path.is_absolute()
            && !path.components().any(|c| matches!(c, Component::ParentDir))
            && !workspace_path.split(['/', '\\']).any(|seg| seg == ".."),
        "workspacePath must be an absolute path without parent traversal",
    )
}

fn validate_required_file(path: &str) -> Result<(), String> {
    check(
        !path.trim().is_empty() && path == path.trim() && !path.chars().any(char::is_control),
        "requiredFile is blank or contains control characters",
    )?;
    let b = path.as_bytes();
    let has_drive = b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':';
    check(
        !Path::new(path).is_absolute() && !path.starts_with(['/', '\\']) && !has_drive,
        "requiredFile must be a relative workspace path",
    )?;
    let unsafe_seg = path == "."
        || Path::new(path).components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
        || path
            .split(['/', '\\'])
            .any(|seg| seg == ".." || seg.is_empty());
    check(!unsafe_seg, "requiredFile contains unsafe path segments")
}

fn validate_provider(provider: &str) -> Result<(), String> {
    check(
        !provider.trim().is_empty() && provider == provider.trim(),
        "provider must not be blank",
    )?;
    check(
        !provider
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
            && !provider.contains('/'),
        "provider contains invalid characters",
    )?;
    let lower = provider.to_ascii_lowercase();
    check(
        lower != "acp" && !lower.starts_with("acp:"),
        "ACP providers are not supported for tasks",
    )
}

fn validate_token_field(value: &str, msg: &str) -> Result<(), String> {
    check(
        !value.trim().is_empty() && value == value.trim() && !value.chars().any(char::is_control),
        msg,
    )
}

/// Normalizes text fields and validates the draft; schedule validation stays caller-owned.
pub(crate) fn normalize_and_validate_draft(mut draft: Draft) -> Result<Draft, String> {
    draft.name = draft.name.trim().to_string();
    draft.provider = draft.provider.trim().to_string();
    draft.model = draft.model.trim().to_string();
    if let Some(effort) = draft.effort.take() {
        draft.effort = Some(effort.trim().to_string());
    }
    validate_draft(&draft)?;
    Ok(draft)
}

pub(crate) fn validate_draft(draft: &Draft) -> Result<(), String> {
    check(
        !draft.name.trim().is_empty() && !draft.name.chars().any(char::is_control),
        "task name must not be blank or contain control characters",
    )?;
    check(
        !draft.instructions.trim().is_empty() && !draft.instructions.contains('\0'),
        "task instructions must not be blank or contain NUL",
    )?;
    if let Some(access) = &draft.access {
        access.validate()?;
    }
    validate_provider(&draft.provider)?;
    validate_token_field(
        &draft.model,
        "model must not be blank or contain control characters",
    )?;
    if let Some(effort) = &draft.effort {
        validate_token_field(
            effort,
            "effort must not be blank or contain control characters",
        )?;
    }
    check(
        (MIN_TIMEOUT_MINUTES..=MAX_TIMEOUT_MINUTES).contains(&draft.timeout_minutes),
        "timeoutMinutes must be between 1 and 120",
    )?;
    check(
        (1..=MAX_WAIT_MINUTES).contains(&draft.wait_timeout_minutes),
        "waitTimeoutMinutes must be between 1 and 10080",
    )?;
    if let Some(required_file) = &draft.required_file {
        validate_required_file(required_file)?;
    }
    Ok(())
}

pub(crate) fn validate_definition(def: &Definition) -> Result<(), String> {
    validate_id(&def.id, "task id")?;
    validate_workspace(def.workspace_id, &def.workspace_path)?;
    check(def.revision > 0, "task revision must be >= 1")?;
    validate_draft(&def.draft)
}

pub(crate) fn normalize_reason(reason: Option<String>) -> Result<Option<String>, String> {
    let Some(raw) = reason else { return Ok(None) };
    check(!raw.contains('\0'), "reason must not contain NUL")?;
    let trimmed = raw.trim();
    check(!trimmed.is_empty(), "reason must not be blank")?;
    Ok(Some(trimmed.to_string()))
}
