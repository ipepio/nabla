//! Workspace-owned task runs share Pi's supervisor but never own the selected chat.

pub(crate) mod access;
mod approval;
mod automation;
mod clock;
pub(crate) mod desktop;
mod host;
pub(crate) mod isolated;
mod ledger;
mod login;
pub(crate) mod model;
mod queue;
pub(crate) mod remote;
mod runner;
pub(crate) mod schedule;

pub(crate) use host::{Host, Service, Snapshot};
pub(crate) use runner::artifact;

#[cfg(test)]
mod queue_tests;
#[cfg(all(test, target_os = "linux"))]
mod runtime_tests;

/// Only the host chooses a transcript path. The reserved namespace survives a
/// rebuilt session index and is also used to choose the restricted Pi launch.
pub(crate) fn is_task_path(path: &std::path::Path) -> bool {
    path.file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.starts_with("task-") && s.ends_with(".jsonl"))
}

#[cfg(test)]
mod tests;
