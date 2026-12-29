/**
 * nabla-subagents — the Nabla subagent helpers (odd/tasks/subagent-helpers.md, H2).
 *
 * Five tools that let a session delegate work to an autonomous child session:
 *
 *   run_agent          → create a child pi session, run one task, answer with its
 *                        final message (blocking: the parent waits, like any tool)
 *   run_agents         → launch up to four children at once, wait for all of them
 *                        to settle, and answer with one summary per child (S5 of
 *                        `agent-profiles.md`: dual judgment costs one wait, not two)
 *   agent_status       → this session's children and their state
 *   agent_cancel       → abort a running child
 *   agent_send_message → steer a running child with one more instruction
 *
 * ONE SPAWN PATH (S5): `run_agent` and `run_agents` differ only in how many
 * children they ask for and how they word the answer. Both validate through
 * `prepareDelegation` and create through `spawnChild`, into the same per-session
 * registry, so `agent_status` and `agent_cancel` address a batch's children
 * exactly like a single run's, and a batch child is indistinguishable in the
 * manifest from a `run_agent` child.
 *
 * The child is NOT a second process. `createAgentSession` (pi's own SDK, the
 * pattern H1 verified) builds an in-process agent with its own tool runner, so
 * the child costs no spawn, shares the parent's authentication, and writes a
 * real pi JSONL file that Nabla's existing transcript reader can render. That
 * file is what makes the "open the child like Herdr opens an agent" view cheap
 * (S1, S3): the host only reads a file.
 *
 * WHY THE ALLOWLIST IS THE PERMISSION GATE (H1.1): the parent's `tool_call` hook
 * never sees a child's tool calls — each `createAgentSession` builds a private
 * extension runtime. So the gate cannot be inherited at run time; it is applied
 * here, when the child's tool list is built: the profile's `tools` is
 * intersected with the human's permission mode, read from the same
 * `<NABLA_DATA_DIR>/permissions.json` projection `nabla-permissions.ts` reads, on
 * every run. The child cannot confirm shell commands, so it only receives a
 * shell under `yolo`. In `read` mode file-writing tools are also removed from
 * the list, and a tool that is not in the list does not exist for the child
 * (H1.2). The mode is read per child, so switching the chip affects the next
 * delegation without restarting anything.
 *
 * WHERE THE PROFILES COME FROM (S1 of `agent-profiles.md`): `<NABLA_DATA_DIR>/`
 * `agents.json` — the single file Settings → Subagents writes. Never a markdown
 * file inside the project: `.pi/agents/*.md` is pi's convention, and profiles are
 * Nabla's. The store is read on every tool call, so a profile the human enables,
 * disables or edits reaches the next delegation without a restart. Only profiles
 * with `enabled: true` are offered; when there is none, every tool answers that
 * honestly and points at Settings instead of failing (S3).
 *
 * AN EMPTY STORE IS THE BUILT-IN TEMPLATES (S1 of `agent-profiles-defaults.md`).
 * Master switch on and no profile stored means the five templates Settings offers
 * — explorer, researcher, worker, judge, judge-2 — arrive enabled, so turning the
 * switch on is already a usable configuration instead of four tools that can only
 * answer "nothing to run". The text is NOT copied into this file: the host writes
 * it to `<NABLA_DATA_DIR>/extensions/agent-profile-defaults.json`, from the same
 * asset the Rust mirror embeds, and this file reads it on every tool call. A store
 * with anything in it — even a list of profiles the human turned off — is
 * authoritative, and the defaults never reappear beside it.
 *
 * PER-SESSION RESTRICTIONS are a second, narrower bound on top of that store:
 * `<NABLA_DATA_DIR>/session-agents/<parent JSONL basename>.json`, or the path
 * `NABLA_SESSION_AGENTS` when the host provides it. Read on every delegation and
 * on `session_start`/`before_agent_start`, the file can only disable globally
 * enabled profiles or replace a non-null model/effort; it never adds a profile or
 * a tool. Absence inherits the global store; an unreadable or invalid file denies
 * delegation. When nothing remains, the two delegation-start tools are hidden
 * from the active tool list (restoring only what this extension hid and the
 * session originally allowed); the tools also enforce the same gate when called,
 * and existing children keep running.
 *
 * WHETHER THIS EXTENSION EXISTS AT ALL is the host's decision, not ours (S3):
 * with the master switch off, or with a non-empty list where nothing is enabled,
 * the spawn never passes this file to `-e`, so `run_agent` does not exist for the
 * model. Pi loads an extension only once, so a session started without it
 * needs a fresh spawn to acquire it. Once loaded, both the global master and
 * the per-chat restrictions are checked again before each new delegation.
 *
 * NO RECURSION (S5): our own five tool names — `run_agent`, `run_agents` and the
 * three helpers — are removed from every child's list, so a child can never
 * delegate again, neither one at a time nor in a batch. Children also start
 * clean (H1.4): no extensions are loaded, so there is nothing else to recurse
 * into.
 *
 * NO QUESTIONS TO THE HUMAN (S6): a child is an autonomous worker. It has no ask
 * tools (they come from `nabla-ask`, an extension the child does not load) and
 * no question is ever forwarded; the parent asks through the `ask_*` bridge when a
 * decision is needed.
 *
 * THE HOST CONTRACT (H3) is a manifest, not a protocol:
 * `<NABLA_DATA_DIR>/subagents/<key>.json` is rewritten on every child start, end
 * and cancel, as an array of
 * `{ name, agent, sessionPath, status, startedAt, endedAt, parentSessionPath }`.
 * `parentSessionPath` is the parent's OWN JSONL file, learned from
 * `ctx.sessionManager.getSessionFile()` — it is the join key Rust needs to put a
 * child row under the chat that launched it (`sessions.parent_session_id`). The
 * file name is a hash of that path only so no long or unusual path has to become
 * a file name; the path itself always travels in the entries.
 *
 * The host embeds this file at build time and writes it to
 * `<data_dir>/extensions/nabla-subagents.ts`, which is what `-e` loads at spawn
 * (next to `nabla-ask` and the permission gate). This file is the source of
 * truth; the copy under the data dir is regenerated.
 */
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { createRegistry } from "./subagents/registry.ts";
import { registerSingle } from "./subagents/single.ts";
import { registerBatch } from "./subagents/batch.ts";
import { registerControls } from "./subagents/controls.ts";
import { registerSessionToolVisibility } from "./subagents/profiles.ts";

export default function nablaSubagents(pi: ExtensionAPI) {
  const registry = createRegistry(pi);
  registerSingle(pi, registry);
  registerBatch(pi, registry);
  registerControls(pi, registry);
  registerSessionToolVisibility(pi);
}
