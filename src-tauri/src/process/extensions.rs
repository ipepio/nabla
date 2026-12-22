//! Content-idempotent deployment of first-party Pi resources.

use std::path::{Path, PathBuf};

/// The first-party pi extension that gives the agent its three ask tools (S1,
/// S2), embedded at build time like the identity above.
pub(super) const ASK_EXTENSION_SOURCE: &str = include_str!("../../../resources/nabla-ask.ts");

/// The first-party pi extension that gates every tool call by the human's
/// permission mode (`permission-modes.md`, M2), embedded the same way.
pub(super) const PERMISSIONS_EXTENSION_SOURCE: &str =
    include_str!("../../../resources/nabla-permissions.ts");

/// The first-party pi extension that lets a session delegate to subagent
/// sessions (`subagent-helpers.md`, H2), embedded the same way: `-e` must always
/// point at a file that matches this build.
pub(super) const SUBAGENTS_EXTENSION_SOURCE: &str =
    include_str!("../../../resources/nabla-subagents.ts");

/// Pi checkpoint telemetry and opt-in request projections. The entry and
/// its helper are materialized together before spawning the session.
pub(super) const COMPACTION_EXTENSION_SOURCE: &str =
    include_str!("../../../resources/nabla-compaction.ts");

// Ship private modules alongside the single -e entry, not as separate extensions.
macro_rules! subagent_modules {
    ($($name:literal),+ $(,)?) => {
        &[$((
            concat!("subagents/", $name),
            include_str!(concat!("../../../resources/subagents/", $name)),
        )),+]
    };
}
pub(super) const SUBAGENT_MODULES: &[(&str, &str)] = subagent_modules!(
    "types.ts",
    "profiles.ts",
    "manifest.ts",
    "registry.ts",
    "execution.ts",
    "single.ts",
    "batch.ts",
    "controls.ts",
);

use super::AGENT_DEFAULTS_FILE;

/// Writes the embedded extension into `<data_dir>/extensions/nabla-ask.ts` and
/// answers its absolute path, which is what `-e` receives at spawn.
///
/// Idempotent by content: the file is only rewritten when it differs from the
/// source embedded in this binary, so an app update replaces a stale copy and a
/// plain restart touches nothing. The returned path always exists when this
/// succeeds.
pub fn materialize_ask_extension(data_dir: &Path) -> std::io::Result<PathBuf> {
    materialize_extension(data_dir, "nabla-ask.ts", ASK_EXTENSION_SOURCE)
}

/// Loads a model-context budget without touching Pi's saved session files.
pub fn materialize_tool_image_context_extension(data_dir: &Path) -> std::io::Result<PathBuf> {
    materialize_extension(
        data_dir,
        "nabla-tool-image-context.ts",
        include_str!("../../../resources/nabla-tool-image-context.ts"),
    )
}

/// Writes the permission gate into `<data_dir>/extensions/nabla-permissions.ts`
/// and answers its absolute path, with the same content-idempotent rule as the
/// question extension above. On failure the session's tools are UNGATED (there
/// is no gate to load), so the caller must report it rather than ignore it.
pub fn materialize_permissions_extension(data_dir: &Path) -> std::io::Result<PathBuf> {
    materialize_extension(
        data_dir,
        "nabla-permissions.ts",
        PERMISSIONS_EXTENSION_SOURCE,
    )
}

/// Only a Task that explicitly grants tools loads this entry. Its sibling is
/// the same live policy reader and graphical admin gate used by normal chats.
pub(super) fn task_permissions(data_dir: &Path) -> std::io::Result<PathBuf> {
    materialize_permissions_extension(data_dir)?;
    materialize_extension(
        data_dir,
        "nabla-task-permissions.ts",
        include_str!("../../../resources/nabla-task-permissions.ts"),
    )
}

/// Writes the optional-compaction-model extension into
/// `<data_dir>/extensions/nabla-compaction.ts`. Not fatal when missing: Pi keeps
/// using the session's model for every compaction.
pub fn materialize_compaction_extension(data_dir: &Path) -> std::io::Result<PathBuf> {
    materialize_extension(
        data_dir,
        "nabla-context.ts",
        include_str!("../../../resources/nabla-context.ts"),
    )?;
    materialize_extension(data_dir, "nabla-compaction.ts", COMPACTION_EXTENSION_SOURCE)
}

/// Writes the subagent helpers into `<data_dir>/extensions/nabla-subagents.ts`
/// and answers its absolute path, with the same content-idempotent rule as the
/// two extensions above. On failure sessions run the same, without delegation.
///
/// S1 of `agent-profiles-defaults.md`: the five built-in templates travel with it,
/// as `<data_dir>/extensions/agent-profile-defaults.json` — the same bytes
/// `agents.rs` embeds, never a second copy of the prose. The extension reads that
/// file on every tool call, which is how an empty store offers the defaults to
/// `run_agent`/`run_agents`. Writing the extension first is deliberate: a data dir
/// that cannot hold the JSON still gets the helpers, and the empty-store case then
/// answers honestly instead of offering profiles it cannot describe.
pub fn materialize_subagents_extension(data_dir: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(data_dir.join("extensions/subagents"))?;
    for (name, source) in SUBAGENT_MODULES {
        materialize_extension(data_dir, name, source)?;
    }
    let extension =
        materialize_extension(data_dir, "nabla-subagents.ts", SUBAGENTS_EXTENSION_SOURCE)?;
    materialize_extension(
        data_dir,
        AGENT_DEFAULTS_FILE,
        crate::agents::defaults_source(),
    )?;
    Ok(extension)
}

/// The one materializer both extensions use: `extensions/<name>` under the data
/// dir, rewritten only when the embedded bytes differ.
fn materialize_extension(data_dir: &Path, name: &str, source: &str) -> std::io::Result<PathBuf> {
    let dir = data_dir.join("extensions");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(name);
    let current = std::fs::read_to_string(&path).ok();
    if current.as_deref() != Some(source) {
        std::fs::write(&path, source)?;
    }
    Ok(path)
}
