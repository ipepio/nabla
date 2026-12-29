import type { ExtensionAPI, ExtensionContext } from "@earendil-works/pi-coding-agent";
import { readFileSync } from "node:fs";
import { basename, join } from "node:path";
import { type SessionModel, type AgentProfile, type ProfileStore } from "./types.ts";
import { dataDir } from "./manifest.ts";

/** The five tools this extension registers. Also the recursion strip list (S5). */
export const OWN_TOOLS: readonly string[] = [
  "run_agent",
  "run_agents",
  "agent_status",
  "agent_cancel",
  "agent_send_message",
];

/**
 * The only tools a per-session restriction may hide: delegation starts, never
 * the controls that inspect or stop children already running.
 */
const DELEGATION_START_TOOLS: readonly string[] = ["run_agent", "run_agents"];

/**
 * S5: how many children one session may have running at the same time. The cap
 * is per parent session, not global: a child never delegates, so only the human's
 * chat can saturate it.
 */
export const MAX_CHILDREN = 4;

/**
 * L3 of `permission-modes.md`: the tool families the gate knows by name. `read`
 * mode strips the shell and file-writing ones from a child's allowlist, the same
 * way the gate blocks them in the parent.
 */
const SHELL_TOOLS: readonly string[] = ["bash", "powershell"];
const FILE_TOOLS: readonly string[] = ["edit", "write"];

/** pi's own word for a thinking level; a definition's `effort` must be one. */
const EFFORTS: readonly string[] = [
  "off",
  "minimal",
  "low",
  "medium",
  "high",
  "xhigh",
  "max",
];

// ── the profile store (S1, S3, S6 of `agent-profiles.md`) ────────────────────

/**
 * S1 of `agent-profiles-defaults.md`: where the host writes the built-in templates,
 * beside this extension (`process::materialize_subagents_extension`). One name, one
 * file, and the same bytes `agents.rs` embeds.
 */
const DEFAULTS_FILE = "agent-profile-defaults.json";

type SessionContext = {
  sessionManager?: { getSessionFile?: () => string | undefined };
};

interface SessionProfileOverride {
  name: string;
  disabled: boolean;
  model: string | null;
  effort: string | null;
}

interface SessionAgentsConfig {
  disabled: boolean;
  profiles: SessionProfileOverride[];
}

type SessionAgentsRead =
  | { status: "absent" }
  | { status: "invalid" }
  | { status: "valid"; config: SessionAgentsConfig };

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function hasExactKeys(value: Record<string, unknown>, keys: readonly string[]): boolean {
  const actual = Object.keys(value);
  return (
    actual.length === keys.length &&
    keys.every((key) => Object.prototype.hasOwnProperty.call(value, key))
  );
}

/** One session model override: null inherits, otherwise a real provider/model. */
function validateSessionModel(
  value: unknown,
): { ok: true; value: string | null } | { ok: false } {
  if (value === null) return { ok: true, value: null };
  if (typeof value !== "string") return { ok: false };
  const model = value.trim();
  if (model === "" || /\s/.test(model)) return { ok: false };
  const slash = model.indexOf("/");
  if (slash <= 0 || slash === model.length - 1) return { ok: false };
  const provider = model.slice(0, slash);
  const id = model.slice(slash + 1);
  if (provider === "" || id === "") return { ok: false };
  // ACP runtimes are not pi child sessions and can never be a subagent model.
  if (provider.toLowerCase().startsWith("acp:")) return { ok: false };
  return { ok: true, value: model };
}

/** One session effort override: null inherits, otherwise one of pi's levels. */
function validateSessionEffort(
  value: unknown,
): { ok: true; value: string | null } | { ok: false } {
  if (value === null) return { ok: true, value: null };
  if (typeof value !== "string") return { ok: false };
  const effort = value.trim().toLowerCase();
  if (!EFFORTS.includes(effort)) return { ok: false };
  return { ok: true, value: effort };
}

function parseSessionAgents(parsed: unknown): SessionAgentsConfig | undefined {
  if (!isRecord(parsed) || !hasExactKeys(parsed, ["disabled", "profiles"])) {
    return undefined;
  }
  if (typeof parsed.disabled !== "boolean" || !Array.isArray(parsed.profiles)) {
    return undefined;
  }
  const profiles: SessionProfileOverride[] = [];
  const names = new Set<string>();
  for (const raw of parsed.profiles) {
    if (
      !isRecord(raw) ||
      !hasExactKeys(raw, ["name", "disabled", "model", "effort"])
    ) {
      return undefined;
    }
    if (
      typeof raw.name !== "string" ||
      raw.name.trim() === "" ||
      typeof raw.disabled !== "boolean"
    ) {
      return undefined;
    }
    const name = raw.name.trim().toLowerCase();
    if (names.has(name)) return undefined;
    names.add(name);
    const model = validateSessionModel(raw.model);
    if (!model.ok) return undefined;
    const effort = validateSessionEffort(raw.effort);
    if (!effort.ok) return undefined;
    profiles.push({
      name: raw.name.trim(),
      disabled: raw.disabled,
      model: model.value,
      effort: effort.value,
    });
  }
  return { disabled: parsed.disabled, profiles };
}

/**
 * Reads the optional per-session restriction file. Precedence is the explicit
 * `NABLA_SESSION_AGENTS` path from the host, then the fallback derived from the
 * session's own JSONL name (`<data dir>/session-agents/<name>.json`) for tests.
 * A missing file is inherit; any read error or invalid body denies delegation.
 */
function readSessionAgents(ctx: SessionContext | undefined): SessionAgentsRead {
  let path: string | undefined;
  const fromEnv = process.env.NABLA_SESSION_AGENTS;
  if (typeof fromEnv === "string" && fromEnv.trim() !== "") {
    path = fromEnv;
  } else {
    const dir = dataDir();
    if (!dir) return { status: "absent" };
    const sessionFile = ctx?.sessionManager?.getSessionFile?.();
    if (typeof sessionFile !== "string" || sessionFile.trim() === "") {
      return { status: "absent" };
    }
    const name = basename(sessionFile);
    if (name === "" || name === "." || name === "..") return { status: "absent" };
    path = join(dir, "session-agents", `${name}.json`);
  }
  let raw: string;
  try {
    raw = readFileSync(path, "utf8");
  } catch (error) {
    if ((error as { code?: unknown } | undefined)?.code === "ENOENT") {
      return { status: "absent" };
    }
    return { status: "invalid" };
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return { status: "invalid" };
  }
  const config = parseSessionAgents(parsed);
  return config ? { status: "valid", config } : { status: "invalid" };
}

/**
 * Applies the session's restrictions to the globally enabled profiles. The
 * global store is the absolute ceiling: this can only disable, never add a
 * profile or a tool, and a non-null model/effort replaces the profile's own
 * value before the usual run-time resolution. An all-disabled result stays
 * empty; the built-in defaults are never reintroduced here.
 */
function applySessionAgents(
  profiles: AgentProfile[],
  session: SessionAgentsRead,
): AgentProfile[] {
  if (session.status === "absent") return profiles;
  if (session.status === "invalid") return [];
  if (session.config.disabled) return [];
  const overrides = new Map<string, SessionProfileOverride>();
  for (const entry of session.config.profiles) {
    overrides.set(entry.name.trim().toLowerCase(), entry);
  }
  const allowed: AgentProfile[] = [];
  for (const profile of profiles) {
    const override = overrides.get(profile.name.trim().toLowerCase());
    if (!override) {
      allowed.push(profile);
      continue;
    }
    if (override.disabled) continue;
    allowed.push({
      ...profile,
      model: override.model !== null ? override.model : profile.model,
      effort: override.effort !== null ? override.effort : profile.effort,
    });
  }
  return allowed;
}

/**
 * Reads `<NABLA_DATA_DIR>/agents.json` — the one file Settings → Subagents writes
 * — and answers the profiles this session may actually use.
 *
 * Read on every tool call, so an edit or a switch change reaches the next
 * delegation without restarting anything. A missing file, an unreadable one or a
 * body that does not parse is an empty store, never an exception: the tools then
 * answer honestly that there is nothing to delegate to (S3), which is what a
 * fresh install with the master switch off looks like.
 *
 * The master switch and the globally enabled profiles are the absolute upper
 * bound; the optional per-session file can only narrow them further.
 */
export function loadProfiles(ctx?: SessionContext): ProfileStore {
  const dir = dataDir();
  if (!dir) return { profiles: [] };
  let raw: string;
  try {
    raw = readFileSync(join(dir, "agents.json"), "utf8");
  } catch {
    return { profiles: [] };
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return { profiles: [] };
  }
  if (typeof parsed !== "object" || parsed === null) return { profiles: [] };
  const config = parsed as {
    enabled?: unknown;
    modelDefault?: unknown;
    profiles?: unknown;
  };
  const entries: unknown[] = Array.isArray(config.profiles) ? config.profiles : [];
  const defaultModel =
    typeof config.modelDefault === "string" && config.modelDefault.trim() !== ""
      ? config.modelDefault.trim()
      : undefined;
  // The master switch is the first absolute bound, read fresh on every call.
  if (config.enabled !== true) return { profiles: [] };
  // S1 of `agent-profiles-defaults.md`: no profile stored AND the master switch on
  // is the built-in templates, enabled. The empty LIST is the whole condition: a
  // list with anything in it is what the human wrote — including a list of
  // profiles they turned off on purpose, which must stay off — so the defaults
  // never inject themselves beside it.
  const base: AgentProfile[] =
    entries.length === 0
      ? builtInProfiles(dir)
      : entries
          .map(normalizeProfile)
          .filter((profile): profile is AgentProfile => Boolean(profile?.enabled));
  const session = readSessionAgents(ctx);
  return { defaultModel, profiles: applySessionAgents(base, session) };
}

/**
 * S1: the built-in templates, read from the file the host materializes beside this
 * extension. An unreadable or malformed file is no defaults at all, not an
 * exception: the tools then say honestly that there is nothing to delegate to,
 * instead of pretending a profile exists. The drift test in `tests/` is what keeps
 * this file and the Settings templates identical.
 */
function builtInProfiles(dir: string): AgentProfile[] {
  let parsed: unknown;
  try {
    parsed = JSON.parse(
      readFileSync(join(dir, "extensions", DEFAULTS_FILE), "utf8"),
    );
  } catch {
    return [];
  }
  if (!Array.isArray(parsed)) return [];
  const profiles: AgentProfile[] = [];
  for (const entry of parsed) {
    const profile = normalizeProfile(entry);
    if (profile) profiles.push(profile);
  }
  return profiles;
}

/**
 * One entry of the store, or `undefined` when it is not a profile at all (not an
 * object, no usable name). A field of the wrong type is dropped instead of
 * coerced: a profile is configuration, and guessing it would run a child with
 * settings the human never wrote.
 */
function normalizeProfile(entry: unknown): AgentProfile | undefined {
  if (typeof entry !== "object" || entry === null) return undefined;
  const raw = entry as Record<string, unknown>;
  const name = typeof raw.name === "string" ? raw.name.trim() : "";
  if (name === "") return undefined;
  const tools = Array.isArray(raw.tools)
    ? raw.tools
        .filter((tool): tool is string => typeof tool === "string")
        .map((tool) => tool.trim())
        .filter((tool) => tool !== "")
    : [];
  return {
    name,
    description: typeof raw.description === "string" ? raw.description.trim() : "",
    tools,
    model: typeof raw.model === "string" ? raw.model.trim() : undefined,
    effort: typeof raw.effort === "string" ? raw.effort.trim().toLowerCase() : undefined,
    instructions: typeof raw.instructions === "string" ? raw.instructions.trim() : "",
    enabled: raw.enabled === true,
  };
}

/**
 * The list `run_agent` prints when the name does not match (like
 * `resolve_view`): the profiles the human enabled, with what each is for.
 */
/**
 * A name free in this session, following the same suffix rule for both spawning
 * tools: `review`, then `review-2`, … so one session can run the same profile
 * twice without `agent_cancel` becoming a guess. `taken` carries the caller's own
 * claims too, which is what keeps a batch's names apart before any of them is
 * registered.
 */
export function pickName(base: string, taken: (candidate: string) => boolean): string {
  const clean = base.trim() === "" ? "agent" : base.trim();
  if (!taken(clean)) return clean;
  for (let suffix = 2; ; suffix += 1) {
    const candidate = `${clean}-${suffix}`;
    if (!taken(candidate)) return candidate;
  }
}

export function describeProfiles(profiles: AgentProfile[]): string {
  return profiles
    .map((profile) =>
      profile.description
        ? `${profile.name} (${profile.description})`
        : profile.name,
    )
    .join(", ");
}

/**
 * S3: what every tool answers when nothing is enabled. It names the place the
 * human fixes it instead of failing silently or pretending the feature exists.
 */
export function noProfilesText(): string {
  return (
    "No subagent profile is enabled for this session. Respect the session's " +
    "restrictions and Settings → Subagents. Do not retry through other tools."
  );
}

/**
 * Keeps the two delegation-start tools out of the model's active tool list when
 * this session's restrictions leave nothing to delegate to, and restores them
 * only if this extension hid them and they were active originally. Never adds a
 * tool the session did not already allow. Execution-time gating remains in the
 * tools themselves; this is only the visible capability.
 */
export function registerSessionToolVisibility(pi: ExtensionAPI) {
  let baseline: string[] | undefined;
  const hiddenByUs = new Set<string>();

  const nextActive = (active: string[], canDelegate: boolean): string[] | undefined => {
    if (baseline === undefined) baseline = active.slice();
    const next = active.slice();
    let changed = false;
    if (!canDelegate) {
      for (const tool of DELEGATION_START_TOOLS) {
        const index = next.indexOf(tool);
        if (index >= 0) {
          next.splice(index, 1);
          hiddenByUs.add(tool);
          changed = true;
        }
      }
    } else {
      const restore = DELEGATION_START_TOOLS.filter(
        (tool) => hiddenByUs.has(tool) && baseline!.includes(tool) && !next.includes(tool),
      );
      for (const tool of restore) {
        const originalIndex = baseline!.indexOf(tool);
        let insertAt = next.length;
        for (let index = originalIndex + 1; index < baseline!.length; index += 1) {
          const following = next.indexOf(baseline![index]);
          if (following >= 0) {
            insertAt = following;
            break;
          }
        }
        next.splice(insertAt, 0, tool);
        changed = true;
      }
      for (const tool of DELEGATION_START_TOOLS) hiddenByUs.delete(tool);
    }
    return changed ? next : undefined;
  };

  const sync = (
    ctx: ExtensionContext,
    event?: { systemPromptOptions?: { selectedTools?: string[] } },
  ) => {
    const canDelegate = loadProfiles(ctx).profiles.length > 0;
    const getActiveTools = (pi as { getActiveTools?: () => string[] }).getActiveTools;
    const setActiveTools = (pi as {
      setActiveTools?: (names: string[]) => void;
    }).setActiveTools;
    if (typeof getActiveTools === "function" && typeof setActiveTools === "function") {
      const next = nextActive(getActiveTools.call(pi), canDelegate);
      if (next) setActiveTools.call(pi, next);
      return;
    }
    const selected = event?.systemPromptOptions?.selectedTools;
    if (Array.isArray(selected)) {
      const next = nextActive(selected, canDelegate);
      if (next) selected.splice(0, selected.length, ...next);
    }
  };

  pi.on("session_start", (_event, ctx) => {
    sync(ctx);
  });
  pi.on("before_agent_start", (event, ctx) => {
    sync(ctx, event);
  });
}

// ── the permission gate, applied to the allowlist (H1.1, H1.2, S5) ──────────

/**
 * The human's current mode, read from the same projection the gate reads on every
 * tool call. Fail-safe towards `write`, exactly like `nabla-permissions.ts`: a
 * missing dir, a missing file, a body that does not parse or a word this build
 * does not know must never read as `yolo`.
 */
function currentMode(): "read" | "write" | "yolo" {
  const dir = process.env.NABLA_DATA_DIR;
  if (typeof dir !== "string" || dir.trim() === "") return "write";
  try {
    const raw = readFileSync(join(dir, "permissions.json"), "utf8");
    const parsed = JSON.parse(raw) as { mode?: unknown };
    const mode = parsed?.mode;
    if (mode === "read" || mode === "write" || mode === "yolo") return mode;
    return "write";
  } catch {
    return "write";
  }
}

/**
 * The child's real allowlist: the profile's tools, minus our own five (no
 * recursion), minus the shell and file-writing families when the human is in
 * `read` mode. An empty result is refused by the caller — a profile that lists no
 * tool (or only ones the mode blocks) would give the child nothing to work with,
 * so spawning it would be a lie.
 */
function childAllowlist(definition: AgentProfile): string[] {
  // An autonomous child cannot ask for the shell approval required in write mode.
  const mode = currentMode();
  const blocked = mode === "read" ? [...SHELL_TOOLS, ...FILE_TOOLS] : mode === "write" ? SHELL_TOOLS : [];
  return definition.tools.filter(
    (tool) => !OWN_TOOLS.includes(tool) && !blocked.includes(tool),
  );
}

/**
 * The checks every delegation runs before a child exists: the profile's real
 * allowlist under the human's permission mode, the three-level model resolution
 * (S6 of `agent-profiles.md`) and its effort. A refusal is a sentence the model
 * reads, never an exception — nothing has been created, and the fix is in
 * Settings.
 *
 * Shared by `run_agent` and `run_agents` so the same profile cannot be validated
 * two different ways depending on which tool asked for it.
 */
export function prepareDelegation(
  ctx: Pick<ExtensionContext, "modelRegistry">,
  store: ProfileStore,
  definition: AgentProfile,
): { refusal: string } | { allowlist: string[]; model: SessionModel | undefined } {
  const allowlist = childAllowlist(definition);
  if (allowlist.length === 0) {
    const mode = currentMode();
    return {
      refusal:
        `The profile \`${definition.name}\` would give the child no tools ` +
        `under the current "${mode}" permission mode` +
        (definition.tools.length === 0
          ? " (it lists none)"
          : ` (it lists ${definition.tools.join(", ")})`) +
        `, so the child was not started. Give it at least one tool the ` +
        `mode allows, in Settings → Subagents.`,
    };
  }

  // S6: the model resolution order is the profile's own model, then the store's
  // default, then this session's model (`undefined` below).
  const askedModel = definition.model || store.defaultModel;
  const model = resolveModel(ctx, askedModel);
  if (askedModel && !model) {
    return {
      refusal:
        `The profile \`${definition.name}\` asks for model ` +
        `\`${askedModel}\`, which this session cannot reach. Fix that ` +
        `profile's model in Settings → Subagents (or leave it empty to ` +
        `use this session's model) and try again.`,
    };
  }
  if (definition.effort && !EFFORTS.includes(definition.effort.toLowerCase())) {
    return {
      refusal:
        `The profile \`${definition.name}\` asks for effort ` +
        `\`${definition.effort}\`, which is not a thinking level pi has ` +
        `(${EFFORTS.join(", ")}). Fix that profile's effort in Settings → ` +
        `Subagents and try again.`,
    };
  }
  return { allowlist, model };
}

/**
 * Resolves a definition's `model` (`provider/model`, or a bare id) against the
 * models this session can actually use. An unreachable model is refused by the
 * caller: silently running on another model would change what the definition
 * asked for.
 */
function resolveModel(
  ctx: Pick<ExtensionContext, "modelRegistry">,
  wanted: string | undefined,
): SessionModel | undefined {
  if (!wanted) return undefined;
  const asked = wanted.trim();
  const slash = asked.indexOf("/");
  if (slash > 0) {
    const provider = asked.slice(0, slash).trim();
    const id = asked.slice(slash + 1).trim();
    if (provider === "" || id === "") return undefined;
    return ctx.modelRegistry.find(provider, id) ?? undefined;
  }
  // A bare id: the definition named a model, not a provider, so the first one
  // this session knows wins. Ambiguity is the author's to fix, not ours to hide.
  const bare = asked.toLowerCase();
  return (
    ctx.modelRegistry
      .getAll()
      .find((model) => model.id.toLowerCase() === bare) ?? undefined
  );
}
