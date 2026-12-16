import type { ExtensionContext } from "@earendil-works/pi-coding-agent";
import type { createAgentSession } from "@earendil-works/pi-coding-agent";

/**
 * One model this session can use, as the session's own registry holds it. Named
 * through the registry instead of importing pi-ai's `Model` here: the child is
 * built with exactly the object the parent's registry resolved, so a definition
 * cannot point the SDK at a model this process cannot authenticate.
 */
export type SessionModel = ReturnType<ExtensionContext["modelRegistry"]["getAll"]>[number];

/** The four states the host reads out of the manifest (H3.3). */
type ChildStatus = "queued" | "running" | "done" | "failed";

/**
 * One profile of `<NABLA_DATA_DIR>/agents.json`, as the Settings dialog stores it
 * (S1, S2 of `agent-profiles.md`). Mirrors `AgentProfile` in
 * `src-tauri/src/agents.rs` field by field; Rust validates before it writes, so
 * this is a reader only.
 */
export interface AgentProfile {
  name: string;
  description: string;
  /** The child's allowlist, before the permission gate. Empty means no tools. */
  tools: string[];
  /** `provider/model` or a bare id, resolved against this session's models. */
  model?: string | null;
  /** A thinking level, when the profile asks for one. */
  effort?: string | null;
  /** The child's whole system prompt. */
  instructions: string;
  enabled: boolean;
}

/** The profile store, filtered down to what a delegation may use. */
export interface ProfileStore {
  /** S6, second level of the model resolution order. */
  defaultModel?: string;
  /**
   * Only the profiles with `enabled: true`, in file order — or the built-in
   * templates when the store is empty and the master switch is on (S1 of
   * `agent-profiles-defaults.md`).
   */
  profiles: AgentProfile[];
}

/** One child of this session, as the tools and the manifest report it. */
export interface Child {
  name: string;
  agent: string;
  sessionPath: string;
  status: ChildStatus;
  /** ISO-8601, stamped when the child starts; `endedAt` when it settles. */
  startedAt: string | null;
  endedAt: string | null;
  /** The in-process session; absent once it settled (it is disposed then). */
  session?: Awaited<ReturnType<typeof createAgentSession>>["session"];
}

/**
 * How one child ended, as the shared spawn path reports it. `status` is the
 * child's own state; `failure` says how a failed child failed, so each caller can
 * word it honestly: `spawn` the session could not even be built, `run` its last
 * turn ended in an error, `empty` it finished without saying anything.
 */
export interface ChildResult {
  child: Child;
  status: "done" | "failed";
  failure?: "spawn" | "run" | "empty";
  /** The child's final message; empty when it produced none. */
  text: string;
  /** The technical reason of a failed child. */
  reason?: string;
}

/** Everything one spawn needs: what the caller already validated, nothing else. */
export interface SpawnRequest {
  ctx: ExtensionContext;
  parent: ParentRef;
  definition: AgentProfile;
  model: SessionModel | undefined;
  allowlist: string[];
  /** Already unique in this session; the caller allocates it. */
  name: string;
  task: string;
  /** The parent's abort: when it fires, the child stops too. */
  signal: AbortSignal | undefined;
  /** Progress while the child runs, throttled by the spawn path itself. */
  onTool: ((child: Child, lastTool: string) => void) | undefined;
}

/** One entry of `run_agents`' `agents` array, after validation. */
export interface BatchEntry {
  agent: string;
  task: string;
}

/** The parent's identity, as far as the host needs it (H2, the manifest key). */
export interface ParentRef {
  /** The parent's own JSONL path, or `null` when this session has no file. */
  path: string | null;
  /** Stable key for the in-memory registry and the manifest file name. */
  key: string;
}

/** One manifest line. The host reads these; `parentSessionPath` is the join key. */
export interface ManifestEntry {
  name: string;
  agent: string;
  sessionPath: string;
  status: ChildStatus;
  startedAt: string | null;
  endedAt: string | null;
  parentSessionPath: string | null;
}
