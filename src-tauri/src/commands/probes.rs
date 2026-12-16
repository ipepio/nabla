use super::composer::{SessionCommand, session_commands_for};
use super::lifecycle::SessionSpawn;
use super::session_index::{SESSIONS_DIR, probe_key};
use super::workspaces::workspace_by_id;
use super::{AppState, lock, settings_file};
use crate::process::ProcessManager;
use crate::settings;
use crate::store::{Store, Workspace};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use tauri::State;

// ── the on-demand command probe (a workspace, no session) ────────────────
//
// `/` needs a command list before any session exists, and a list kept from a
// previous launch is a snapshot that can already be wrong. Instead of storing
// one, the app now asks pi directly: a short-lived child boots, answers
// `get_commands` and is killed. Nothing is indexed and nothing is remembered, so
// the list is always this workspace's current answer.

/// Name of the scratch transcript a probe is pointed at, inside the sessions
/// directory. The leading dot keeps it out of anything that lists transcripts by
/// name, and the word `probe` says plainly that it is not a session.
pub(super) fn probe_file_name(workspace_id: i64) -> String {
    format!(".probe-{workspace_id}.jsonl")
}

/// The answer of one running probe, and the wait everyone else joins.
///
/// A slot lives exactly as long as its leader's [`ProbeTurn`]: the first answer
/// published wins, so a leader that published and then unwound cannot replace it.
struct ProbeSlot {
    answer: Mutex<Option<Vec<SessionCommand>>>,
    done: Condvar,
}

impl ProbeSlot {
    fn new() -> ProbeSlot {
        ProbeSlot {
            answer: Mutex::new(None),
            done: Condvar::new(),
        }
    }

    /// Publishes the first answer and wakes every waiter. A later call changes
    /// nothing — the first answer is the one every caller adopts.
    fn settle(&self, commands: Vec<SessionCommand>) {
        {
            let mut answer = lock(&self.answer);
            if answer.is_none() {
                *answer = Some(commands);
            }
        }
        self.done.notify_all();
    }

    /// Waits for the leader's answer instead of spawning a second child.
    fn wait(&self) -> Vec<SessionCommand> {
        let mut answer = lock(&self.answer);
        while answer.is_none() {
            answer = self
                .done
                .wait(answer)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        answer.clone().unwrap_or_default()
    }
}

/// What a caller found when it asked for its turn at a workspace's probe.
enum ProbeStart {
    /// Nobody was probing this workspace: this caller spawns the child, owns the
    /// cleanup and publishes its answer for whoever joins late.
    Leader(ProbeTurn),
    /// A probe was already running: no second child is spawned, and this caller
    /// waits for that one's answer instead.
    Follower(Arc<ProbeSlot>),
}

/// The leader's claim on one workspace's probe slot.
///
/// Dropping it always publishes an answer — an empty one when the leader never
/// got that far — and always releases the slot, so a waiter can never hang and a
/// later call never inherits a slot nobody will ever settle.
struct ProbeTurn {
    probes: Arc<CommandProbes>,
    workspace_id: i64,
    slot: Arc<ProbeSlot>,
}

impl ProbeTurn {
    /// Publishes the answer every waiter adopts, then releases the slot.
    fn settle(self, commands: Vec<SessionCommand>) -> Vec<SessionCommand> {
        self.slot.settle(commands.clone());
        commands
    }
}

impl Drop for ProbeTurn {
    fn drop(&mut self) {
        // A no-op once `settle` ran: only the first answer is published.
        self.slot.settle(Vec::new());
        lock(&self.probes.slots).remove(&self.workspace_id);
    }
}

/// The in-flight probes, one slot per workspace.
///
/// Held by `AppState` as an `Arc` so the leader's claim can travel with the work
/// onto a worker thread and still release the slot on the way out.
#[derive(Default)]
pub struct CommandProbes {
    slots: Mutex<HashMap<i64, Arc<ProbeSlot>>>,
}

impl CommandProbes {
    pub fn new() -> CommandProbes {
        CommandProbes::default()
    }

    /// Claims this workspace's slot, or finds the probe already running there.
    /// The check and the insert happen under one lock, so two callers can never
    /// both believe they are the leader.
    fn begin(self: &Arc<Self>, workspace_id: i64) -> ProbeStart {
        let mut slots = lock(&self.slots);
        if let Some(slot) = slots.get(&workspace_id) {
            return ProbeStart::Follower(Arc::clone(slot));
        }
        let slot = Arc::new(ProbeSlot::new());
        slots.insert(workspace_id, Arc::clone(&slot));
        ProbeStart::Leader(ProbeTurn {
            probes: Arc::clone(self),
            workspace_id,
            slot,
        })
    }
}

/// One probe, start to finish: spawn a child, ask it for its commands, stop it,
/// and remove the scratch transcript it was given.
///
/// A failure is an empty list, never an error: the composer asks this while
/// someone is typing, so the only honest answer to "pi is not installed" or "the
/// child died" is "no list right now". Nothing here writes the index — a probe is
/// not a session, and a ghost row in the sidebar would be a defect.
///
/// The boot-time MCP registration is deliberately not awaited: the probe never
/// prompts the agent, so the `nabla-browser` tools are irrelevant to a
/// `get_commands` answer, and waiting would delay the `/` list by a round trip of
/// `pi mcp` for nothing.
fn probe_workspace_commands(
    workspace: &Workspace,
    config_dir: &Path,
    data_dir: &Path,
    runtime: &ProcessManager,
) -> Vec<SessionCommand> {
    let settings = match settings::load(&settings_file(config_dir)) {
        Ok(settings) => settings,
        // A preferences file this build cannot read is the app's problem, not a
        // command list's: no list, never a dialog in front of a keystroke.
        Err(_) => return Vec::new(),
    };
    let sessions_dir = data_dir.join(SESSIONS_DIR);
    if std::fs::create_dir_all(&sessions_dir).is_err() {
        return Vec::new();
    }
    let scratch = sessions_dir.join(probe_file_name(workspace.id));
    // The file belongs to this probe alone. A previous attempt that died mid-way
    // may have left one behind, so the probe always starts from nothing.
    let _ = std::fs::remove_file(&scratch);

    let key = probe_key(workspace.id);
    // Read before the fields are moved into the spawn below.
    let thinking = settings.thinking().map(str::to_string);
    let spawn = SessionSpawn {
        runtime: runtime.clone(),
        key: key.clone(),
        pi_binary: settings.pi_binary,
        provider: settings.provider,
        model: settings.model,
        // The level is irrelevant to a command list, but it is what a session
        // start passes, and the probe is a session start in everything but bookkeeping.
        thinking,
        pi_session_path: scratch.clone(),
        workspace_path: PathBuf::from(&workspace.path),
        store: None,
        acp: None,
        mcp: None,
    };
    // Runs to readiness inside `spawn`; a missing binary or a child that never
    // gets there leaves the query below with nothing to ask, which is empty.
    spawn.run();
    let answer = session_commands_for(runtime, &key);
    // The child must not outlive the question, and neither must its transcript.
    let _ = runtime.stop_and_wait(&key);
    let _ = std::fs::remove_file(&scratch);
    answer.unwrap_or_default()
}

/// One workspace's command list, behind the in-flight guard.
///
/// Concurrent calls for the same workspace share ONE outcome: the leader spawns
/// and publishes, every follower waits and returns exactly what the leader
/// answered. That is what makes a keystroke-per-request `/` list cost one child
/// per workspace, not one per character.
pub(super) fn workspace_commands_core(
    probes: &Arc<CommandProbes>,
    store: &Store,
    config_dir: &Path,
    data_dir: &Path,
    runtime: &ProcessManager,
    workspace_id: i64,
) -> Result<Vec<SessionCommand>, String> {
    // An id that is not indexed is a contract violation, not a probe failure, so
    // it is reported instead of pretending the workspace has no commands. It also
    // costs no child, which is why the guard is only claimed afterwards.
    let workspace = workspace_by_id(store, workspace_id)?;
    match probes.begin(workspace_id) {
        ProbeStart::Follower(slot) => Ok(slot.wait()),
        ProbeStart::Leader(turn) => {
            let answer = probe_workspace_commands(&workspace, config_dir, data_dir, runtime);
            Ok(turn.settle(answer))
        }
    }
}

/// The commands this workspace offers, asked of a short-lived pi that exists only
/// for this question (S3 of `composer-inputs.md`, no session needed).
///
/// Nothing is persisted and no session row is created: the answer is this
/// workspace's current list, or an empty one when pi could not be asked. `async`
/// because the spawn's readiness probe is a blocking wait — it belongs on a
/// worker thread, never on the IPC thread.
#[tauri::command]
pub async fn workspace_commands(
    state: State<'_, AppState>,
    workspace_id: i64,
) -> Result<Vec<SessionCommand>, String> {
    let probes = Arc::clone(&state.probes);
    let store = state.store.clone();
    let config_dir = state.config_dir.clone();
    let data_dir = state.data_dir.clone();
    let runtime = state.runtime.clone();
    tauri::async_runtime::spawn_blocking(move || {
        workspace_commands_core(
            &probes,
            &store,
            &config_dir,
            &data_dir,
            &runtime,
            workspace_id,
        )
    })
    .await
    .map_err(|err| format!("the command probe could not run: {err}"))?
}
