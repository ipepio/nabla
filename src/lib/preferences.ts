/**
 * Chat preferences shared by the whole webview (S2/S3 of
 * `odd/tasks/chat-preferences-and-queue.md`) and the drawer's tool switches
 * (S5 of `odd/tasks/tool-drawer-and-mcp.md`).
 *
 * Same shape as `src/lib/appearance.ts`: the state lives at module scope, so the
 * settings dialog, the chat panel and the session store read one value instead of
 * keeping three copies in sync. "One owner per piece of state" (S4 of
 * `session-lifecycle.md`) is the rule this module exists for.
 *
 * Persistence stays in `settings.json`, as it does for the theme: a setter
 * updates the live ref (the UI must not wait for a file write) and then persists
 * through the existing settings flow — `get_settings` → merge → `save_settings`,
 * which re-reads first so a write cannot clobber a preference another surface
 * changed in the meantime (`save_settings` replaces the file).
 *
 * Both preferences belong to the *chat*, so they are read by non-component code
 * too: `session-store.ts` asks `queueMessages` whether a finished turn should
 * hand the next queued prompt to the session. That is why the refs are exported
 * directly and not only through a `use…()` helper.
 *
 * A failed read or write is swallowed on purpose: a preference is a convenience,
 * and a settings-problem must never break the composer or the transcript. The
 * cached value stays what the UI is already showing.
 */
import { ref } from "vue";
import { getSettings, saveSettings } from "@/contracts/commands";
import type {
  AcpPreferences,
  AppSettings,
  NotificationPreferences,
  ThinkingLevel,
} from "@/contracts/types";

/**
 * S2: the reasoning block is rendered. Default `true` — the Rust default for both
 * a fresh install and a settings file written before this preference existed.
 */
export const showReasoning = ref(true);

/**
 * Opt-in live bash/tool command & output preview in chat turns. Default `false`
 * so turns stay compact chips until explicitly enabled in Settings.
 */
export const showToolDetails = ref(false);
export const nextPromptEnabled = ref(false);

/** Optional `provider/model` used for AI next-prompt suggestions (Pi & ACP). */
export const nextPromptModel = ref<string | null>(null);

/**
 * Local inline predictive text in the composer (offline phrases and recent
 * prompts). Default `true`, matching Rust; AI follow-ups have their own
 * `nextPromptEnabled` opt-in toggle.
 */
export const predictiveTextEnabled = ref(true);

/**
 * Opt-in per-response metrics strip under assistant replies (duration, tokens,
 * tokens/sec, and cost). Default `false` until enabled in Settings.
 */
export const showResponseMetrics = ref(false);

/**
 * S2 of `odd/tasks/chat-artifact-previews.md`: inline previews of the local
 * artifacts an answer mentions (images, PDFs, Mermaid diagrams). Default `true`,
 * matching the Rust default for a fresh install and for a settings file written
 * before the preference existed.
 */
export const showChatPreviews = ref(true);

/** Default behavior controls for external ACP CLIs. */
export const DEFAULT_ACP_PREFERENCES: AcpPreferences = {
  orchestrateViaNabla: true,
  injectMcpTools: true,
};

export const acpPreferences = ref<AcpPreferences>({
  ...DEFAULT_ACP_PREFERENCES,
});

function normalizeAcpPreferences(
  value: AcpPreferences | undefined,
): AcpPreferences {
  if (!value) return { ...DEFAULT_ACP_PREFERENCES };
  return {
    orchestrateViaNabla: value.orchestrateViaNabla ?? true,
    injectMcpTools: value.injectMcpTools ?? true,
  };
}

/**
 * S3: a prompt sent while the agent is working is queued instead of blocked.
 * Default `true`, like pi.
 */
export const queueMessages = ref(true);
export const preventiveCompaction = ref(false);

/** Optional `provider/model` used only for Pi compaction summaries. */
export const compactionModel = ref<string | null>(null);

export const contextOptions = {
  compactSummaries: ref(false),
  deduplicateReads: ref(false),
  recallWorkspaceMemory: ref(false),
};

export async function setPreventiveCompaction(next: boolean): Promise<void> {
  preventiveCompaction.value = next;
  await persist({ preventiveCompaction: next });
}

export async function setCompactionModel(next: string | null): Promise<void> {
  const value = next === null || next.trim() === "" ? null : next.trim();
  if (value === compactionModel.value) return;
  compactionModel.value = value;
  await persist({ compactionModel: value });
}

export async function setNextPromptModel(next: string | null): Promise<void> {
  const value = next === null || next.trim() === "" ? null : next.trim();
  if (value === nextPromptModel.value) return;
  nextPromptModel.value = value;
  await persist({ suggestNextPromptModel: value });
}

/**
 * S2 of `odd/tasks/composer-inputs.md`: the levels pi documents for `--thinking`
 * (pi docs/cli.md:71), in pi's own order. Mirrors `THINKING_LEVELS` in
 * `src-tauri/src/settings.rs`.
 *
 * This is the fallback the effort selector offers when the session cannot say
 * which levels its model accepts (no live process yet): pi clamps whatever it is
 * given to the model, so an option the model does not support degrades to the
 * nearest one instead of becoming an error.
 */
export const THINKING_LEVELS: readonly ThinkingLevel[] = [
  "off",
  "minimal",
  "low",
  "medium",
  "high",
  "xhigh",
  "max",
];

/**
 * S2: the effort a NEW session starts with (the Rust default, pi's documented
 * `defaultThinkingLevel`). An absent field in the file reads as this.
 */
export const DEFAULT_THINKING_LEVEL: ThinkingLevel = "medium";

/**
 * S2: the persisted thinking level, i.e. what the next session starts at. A
 * session that pi already confirmed a level for shows THAT one instead (the
 * selector reads `sessionThinkingLevel` first): pi clamps, so its confirmation
 * wins over this default. Kept at module scope like the other preferences, so a
 * fresh session and the composer cannot disagree about where the agent starts.
 */
export const thinkingLevel = ref<ThinkingLevel>(DEFAULT_THINKING_LEVEL);

/**
 * S5 of `tool-drawer-and-mcp.md`: the tool ids a build knows, in the order the
 * settings pane lists them.
 *
 * This list is the SWITCH catalogue, not the tab registry: `browser` has no
 * component yet (F3), so it is offered here as a preference that no tab consumes
 * today. Keeping the two lists apart is what stops a switch from implying a tab
 * that does not exist.
 */
export const TOOL_IDS = [
  "files",
  "changes",
  "document",
  "terminal",
  "browser",
] as const;
export type ToolPreferenceId = (typeof TOOL_IDS)[number];

/**
 * S5: the tools a fresh install, or a settings file written before this
 * preference existed, offers. Files, Changes and Document ship on; Terminal and
 * Browser execute code, so they are opt-in (F2/F3).
 */
export const DEFAULT_ENABLED_TOOLS: readonly string[] = [
  "files",
  "changes",
  "document",
];

/**
 * S5: the drawer tools the human enabled. A ref at module scope because the
 * registry-backed tab strip and the settings pane must read one value, and a
 * flip in the dialog has to reach an already-open drawer without a reload.
 */
export const enabledTools = ref<string[]>([...DEFAULT_ENABLED_TOOLS]);

/**
 * S1 of `odd/tasks/web-search.md`: the agent's `web_search` tool. Default `false`
 * — the query leaves this machine for a third-party server, so the capability is
 * opt-in, exactly like the Rust default for a fresh install and for a settings
 * file written before the preference existed.
 */
export const webSearchEnabled = ref(false);

/**
 * S1: the SearXNG instance that answers the search, as typed. Empty (the default)
 * means "any public instance", which is the best-effort path: public instances
 * rate-limit or refuse the JSON API, so a configured one is the reliable choice.
 * Kept verbatim — Rust normalizes a bare host when it builds the request.
 */
export const webSearchInstance = ref("");

/**
 * `web-search.md`: the optional credential of that instance, as typed. Empty (the
 * default) sends no `Authorization` header at all. The shape
 * decides the scheme in Rust (`user:password` → Basic, anything else → Bearer), so
 * nothing is interpreted here; it is stored as written and never prefilled with
 * anything Rust did not send.
 *
 * It lives in `settings.json` beside every other preference, unencrypted — the
 * same trust level as the rest of that file, which is the human's own.
 */
export const webSearchCredentials = ref("");

/** Configurable OS notifications: opt-in master switch + per-event triggers. */
export const DEFAULT_NOTIFICATION_PREFERENCES: NotificationPreferences = {
  enabled: false,
  onTurnFinish: false,
  onQuestion: false,
  onSubagentFinish: false,
};

export const notificationPreferences = ref<NotificationPreferences>({
  ...DEFAULT_NOTIFICATION_PREFERENCES,
});

function normalizeNotifications(
  value: NotificationPreferences | undefined,
): NotificationPreferences {
  if (!value) return { ...DEFAULT_NOTIFICATION_PREFERENCES };
  return {
    enabled: Boolean(value.enabled),
    onTurnFinish: Boolean(value.onTurnFinish),
    onQuestion: Boolean(value.onQuestion),
    onSubagentFinish: Boolean(value.onSubagentFinish),
  };
}

/** S5: whether one tool id is enabled right now. Unknown ids read as off. */
export function isToolEnabled(id: string): boolean {
  return enabledTools.value.includes(id);
}

/**
 * S5: normalizes a stored list so the switch rows stay in catalogue order and a
 * duplicate cannot appear.
 *
 * An id this build does not know is KEPT, after the known ones: the Rust side
 * writes such an id back verbatim (`Settings::enabled_tools`), so dropping it here
 * would let one toggle erase a newer build's preference. It simply matches no
 * registry entry, so it renders nothing.
 */
function normalizeEnabledTools(value: readonly string[] | undefined): string[] {
  if (value === undefined) return [...DEFAULT_ENABLED_TOOLS];
  const known = TOOL_IDS.filter((id) => value.includes(id));
  const unknown = [
    ...new Set(value.filter((id) => !(TOOL_IDS as readonly string[]).includes(id))),
  ];
  return [...known, ...unknown];
}

/**
 * Seeds every preference from a settings payload that was just read (the chat
 * panel on startup, the settings dialog on every open, so a hand edit of the file
 * is picked up). A payload from a build that predates a field carries it as
 * `undefined`; that reads as the documented default and never as "off".
 */
export function applyPreferences(settings: AppSettings | null): void {
  showReasoning.value = settings?.showReasoning ?? true;
  showToolDetails.value = settings?.showToolDetails ?? false;
  nextPromptEnabled.value = settings?.suggestNextPrompt ?? false;
  nextPromptModel.value = settings?.suggestNextPromptModel?.trim() || null;
  predictiveTextEnabled.value = settings?.predictiveText ?? true;
  showResponseMetrics.value = settings?.showResponseMetrics ?? false;
  showChatPreviews.value = settings?.showChatPreviews ?? true;
  queueMessages.value = settings?.queueMessages ?? true;
  preventiveCompaction.value = settings?.preventiveCompaction ?? false;
  compactionModel.value = settings?.compactionModel?.trim() || null;
  for (const key of Object.keys(contextOptions) as (keyof typeof contextOptions)[]) {
    contextOptions[key].value = settings?.[key] === true;
  }
  acpPreferences.value = normalizeAcpPreferences(settings?.acp);
  enabledTools.value = normalizeEnabledTools(settings?.enabledTools);
  // S2 of `composer-inputs.md`: an absent field reads as the documented default;
  // a word this build does not know is kept verbatim, because that is what the
  // file holds and what the selector must not quietly rewrite.
  const level = settings?.thinkingLevel?.trim() ?? "";
  thinkingLevel.value = level === "" ? DEFAULT_THINKING_LEVEL : level;
  // S1 of `web-search.md`: an absent field reads as the documented default, which
  // is OFF and no instance — never "on, anywhere" by omission.
  webSearchEnabled.value = settings?.webSearchEnabled ?? false;
  webSearchInstance.value = settings?.webSearchInstance ?? "";
  webSearchCredentials.value = settings?.webSearchCredentials ?? "";
  notificationPreferences.value = normalizeNotifications(settings?.notifications);
  const engine = settings?.browserSearchEngine?.trim() ?? "";
  browserSearchEngine.value = engine === "" ? DEFAULT_BROWSER_SEARCH_ENGINE : engine;
}

/**
 * One write for one preference: re-read the file, merge the new value, save.
 * Never rejects — see the module note on swallowing failures.
 */
async function persist(patch: Partial<AppSettings>): Promise<void> {
  try {
    const current = await getSettings();
    await saveSettings({ ...current, ...patch });
  } catch {
    // A settings write that does not land leaves the live value as the human set
    // it; the next read of the file (opening the dialog, next startup) is the
    // truth. There is no toast layer to report it and a preference is not worth
    // interrupting the chat for.
  }
}

/** S2: shows or hides every reasoning block and persists the choice. */
export async function setShowReasoning(next: boolean): Promise<void> {
  showReasoning.value = next;
  await persist({ showReasoning: next });
}

/** Shows or hides live bash/tool command & streaming output details. */
export async function setShowToolDetails(next: boolean): Promise<void> {
  showToolDetails.value = next;
  await persist({ showToolDetails: next });
}

/** Turns local inline predictive text on or off and persists the choice. */
export async function setPredictiveText(next: boolean): Promise<void> {
  predictiveTextEnabled.value = next;
  await persist({ predictiveText: next });
}

/** Shows or hides per-response telemetry (duration, tokens, tok/s, cost). */
export async function setShowResponseMetrics(next: boolean): Promise<void> {
  showResponseMetrics.value = next;
  await persist({ showResponseMetrics: next });
}

/**
 * S2 of `chat-artifact-previews.md`: turns the inline artifact previews on or
 * off and persists the choice. The live ref changes first, so the transcript
 * reacts without waiting for the file write.
 */
export async function setShowChatPreviews(next: boolean): Promise<void> {
  showChatPreviews.value = next;
  await persist({ showChatPreviews: next });
}

/** Updates ACP behavior preferences and persists them to `settings.json`. */
export async function setAcpPreferences(
  patch: Partial<AcpPreferences>,
): Promise<void> {
  const next: AcpPreferences = {
    ...acpPreferences.value,
    ...patch,
  };
  acpPreferences.value = next;
  await persist({ acp: next });
}

/** S3: turns the per-session prompt queue on or off and persists the choice. */
export async function setQueueMessages(next: boolean): Promise<void> {
  queueMessages.value = next;
  await persist({ queueMessages: next });
}

/**
 * S1 of `web-search.md`: turns the agent's `web_search` tool on or off and
 * persists the choice. Rust re-reads the file on the next tool call, so a flip
 * here reaches the running session without a relaunch.
 */
export async function setWebSearchEnabled(next: boolean): Promise<void> {
  webSearchEnabled.value = next;
  await persist({ webSearchEnabled: next });
}

/**
 * S1: stores the instance the human typed. Trimmed, because a stray space in a
 * url is a typo nobody can see in the field; an empty value is a real choice (any
 * public instance), never "keep the old one".
 */
export async function setWebSearchInstance(next: string): Promise<void> {
  const trimmed = next.trim();
  webSearchInstance.value = trimmed;
  await persist({ webSearchInstance: trimmed });
}

/**
 * Stores the web-search credential the human typed, trimmed and otherwise
 * verbatim.
 *
 * The field is a password input so it is never echoed in full on screen, but
 * nothing here is encrypted on its way to the file: the Rust side keeps the value
 * as written in `settings.json`, the documented trade-off of "plain settings, no
 * new crypto machinery". An empty value is a real choice — it removes the header
 * from every request — never "keep the old one".
 */
export async function setWebSearchCredentials(next: string): Promise<void> {
  const trimmed = next.trim();
  webSearchCredentials.value = trimmed;
  await persist({ webSearchCredentials: trimmed });
}

/**
 * S3 of `web-search.md`: what a text preference draft is worth when it is
 * committed, or `null` when there is nothing to write.
 *
 * The two web-search text fields stay drafts for a whole typing session, so a
 * keystroke never rewrites `settings.json`; the pane asks this function on blur or
 * Enter. Surrounding spaces are dropped (a typo nobody can see in the field), and a
 * draft that is only whitespace away from what the file already holds writes
 * nothing — a save for no change is a write that can only go wrong.
 *
 * An emptied draft is `""`, not `null`: clearing the field is a real choice, the
 * same rule the setters document.
 */
export function preferenceDraftCommit(
  draft: string,
  stored: string,
): string | null {
  const trimmed = draft.trim();
  return trimmed === stored.trim() ? null : trimmed;
}

/**
 * S2 of `composer-inputs.md`: changes the effort a NEW session will start with.
 *
 * Only the composer uses this path when there is no session to change — the
 * default is then the whole effect. A session that exists goes through
 * `set_session_thinking_level` instead, which applies the level to that live
 * child and persists the same default in one call (Rust owns that write, so the
 * two can never disagree about the file).
 *
 * The live ref changes first: the selector must not wait for a file write, and a
 * write that never lands leaves the human looking at what they picked, with the
 * file as the next read's truth.
 */
export async function setThinkingLevel(next: ThinkingLevel): Promise<void> {
  thinkingLevel.value = next;
  await persist({ thinkingLevel: next });
}

/**
 * S5 of `tool-drawer-and-mcp.md`: enables or disables one drawer tool. The live
 * ref changes first — an open drawer drops or gains the tab immediately — and the
 * normalized list is then written through the same read-merge-save path as every
 * other preference.
 *
 * The list is normalized around the toggle, not appended to: the known ids keep
 * catalogue order and any id a newer build wrote is preserved untouched (see
 * `normalizeEnabledTools`).
 */
export async function setToolEnabled(
  id: ToolPreferenceId,
  next: boolean,
): Promise<void> {
  const current = normalizeEnabledTools(enabledTools.value);
  const updated = next
    ? [...current.filter((entry) => entry !== id), id]
    : current.filter((entry) => entry !== id);
  enabledTools.value = normalizeEnabledTools(updated);
  await persist({ enabledTools: enabledTools.value });
}

/**
 * Default search engine used by the embedded browser's address bar when the user
 * types plain search terms instead of a URL.
 */
export const BROWSER_SEARCH_ENGINES = [
  { id: "duckduckgo", label: "DuckDuckGo", template: "https://duckduckgo.com/?q={query}" },
  { id: "google", label: "Google", template: "https://www.google.com/search?q={query}" },
  { id: "bing", label: "Bing", template: "https://www.bing.com/search?q={query}" },
  { id: "brave", label: "Brave Search", template: "https://search.brave.com/search?q={query}" },
  { id: "kagi", label: "Kagi", template: "https://kagi.com/search?q={query}" },
  { id: "none", label: "Disabled (URLs only)", template: "" },
] as const;

export const DEFAULT_BROWSER_SEARCH_ENGINE = "duckduckgo";
export const browserSearchEngine = ref<string>(DEFAULT_BROWSER_SEARCH_ENGINE);

export function buildBrowserSearchUrl(query: string, engineId: string): string | null {
  const trimmed = query.trim();
  if (!trimmed) return null;
  const normalized = engineId.trim().toLowerCase();
  if (normalized === "none") return null;
  const preset = BROWSER_SEARCH_ENGINES.find((e) => e.id === normalized);
  const template = preset
    ? preset.template
    : engineId.startsWith("https://") && engineId.includes("{query}")
      ? engineId
      : BROWSER_SEARCH_ENGINES[0].template;
  if (!template) return null;
  return template.replace("{query}", encodeURIComponent(trimmed));
}

export async function setBrowserSearchEngine(next: string): Promise<void> {
  const trimmed = next.trim() || DEFAULT_BROWSER_SEARCH_ENGINE;
  browserSearchEngine.value = trimmed;
  await persist({ browserSearchEngine: trimmed });
}

/** Updates OS notification preferences and persists them to `settings.json`. */
export async function setNotificationPreferences(
  patch: Partial<NotificationPreferences>,
): Promise<void> {
  const next: NotificationPreferences = {
    ...notificationPreferences.value,
    ...patch,
  };
  notificationPreferences.value = next;
  await persist({ notifications: next });
}

/** The refs plus the seed, for components that want the whole set at once. */
export function usePreferences() {
  return {
    showReasoning,
    showToolDetails,
    showResponseMetrics,
    showChatPreviews,
    queueMessages,
    acpPreferences,
    enabledTools,
    thinkingLevel,
    webSearchEnabled,
    webSearchInstance,
    webSearchCredentials,
    notificationPreferences,
    browserSearchEngine,
    isToolEnabled,
    applyPreferences,
  };
}
