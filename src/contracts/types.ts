// Contracts between Vue and Rust (spec S4).
// These interfaces mirror the Rust DTOs exactly (camelCase) and are the only
// channel between the Vue layer and Rust: Vue never talks to pi directly.

import type { RuntimeStatus } from "./agent-events";

export type RemoteScope = 'read' | 'control';
export interface RemotePeer {
  peerId: string; name: string; platform: string; scope: RemoteScope;
  pairedAt: number; lastSeenAt: number;
  /** Local inbound configuration only, never part of a remote response. */
  workspaceRoots?: {id:string; path:string; identity:string}[];
}
export interface RemoteStatus {
  nodeId: string | null;
  config: { hostEnabled: boolean; name: string; relay: string | null; inboundPeers: RemotePeer[]; outboundPeers: RemotePeer[] };
  pending: { requestId: string; peerId: string; platform: string; name: string; expiresAt: number } | null;
  connected: string[]; accepting: string[]; reconnecting: string[]; error: string | null;
}
export interface RemoteOffer { code: string; expiresAt: number; qr: string }
export interface RemoteTarget { workspaceId: number; sessionId: number }
export interface RemoteQuestion {
  allowCustom?: boolean;
  id: string; method: string; title: string; message: string | null; options: string[]; placeholder: string | null;
}
export interface RemoteJob {
  target: RemoteTarget;
  task: {kind:'state'|'created'|'stopped'} | {kind:'send';text:string;images:PromptImage[]}
    | {kind:'answer'; question:RemoteQuestion;answer:UiAnswer} | {kind:'cancel';itemId:string};
}
export interface RemoteEvent {
  peerId: string;
  update: { seq: number; sessionId: string; event: {type: string; delta?: string; toolName?: string; status?: RuntimeStatus; workspaceId?: number} };
}
export interface RemoteState {
  status: RuntimeStatus; busy: boolean; text: string; thinking: string; level: string | null;
  questions: RemoteQuestion[]; queued: {id:string;text:string}[]; tools: string[];
}
// Positive projections, never the editable TaskDefinition or its automation context.
export interface RemoteTask {
  id: string;
  name: string;
  revision: number;
  paused: boolean;
  mode: TaskDraft['mode'];
  access: PermissionMode | null;
  mcpCount: number;
  nextAt: number | null;
  dueAt: number | null;
}
export interface RemoteRun {
  id: string;
  taskId: string;
  name: string;
  mode: TaskDraft['mode'];
  startedAt: number;
  endedAt: number | null;
  status: TaskRun['status'];
  hasSession: boolean;
}
export interface RemoteBoard {
  definitions: RemoteTask[];
  runs: RemoteRun[];
  before: string | null;
  suspended: boolean;
}
export interface RemoteRunDetail {
  run: RemoteRun;
  page: HistoryPage;
  questions: RemoteQuestion[];
  expiresAt: number | null;
}
export type RemoteFolderChange = {kind:'share';path:string} | {kind:'remove';id:string};
export interface RemoteFolderPage {
  folders: {name:string;id?:string}[];
  nextOffset: number | null;
  truncated: boolean;
}
export interface RemoteMethods {
  'host.info': [null, {name:string; scope:RemoteScope; version:number; tasks?:boolean; modelSwitch?:boolean; workspacePicker?:boolean; workspaceAccess?:boolean}];
  'workspaces.folders': [{rootId:string|null;parts:string[];offset:number}, RemoteFolderPage];
  'workspaces.openFolder': [{rootId:string;parts:string[]}, {id:number;name:string}];
  'tasks.list': [{workspaceId:number; before:string|null}, RemoteBoard];
  'tasks.historyPage': [{workspaceId:number; runId:string; before:HistoryCursor|null}, RemoteRunDetail];
  'tasks.run': [{workspaceId:number;taskId:string;revision:number;requestId:string}, RemoteRun];
  'tasks.pause': [{workspaceId:number;taskId:string;revision:number}, boolean];
  'tasks.cancel': [{workspaceId:number;runId:string}, boolean];
  'tasks.answer': [{workspaceId:number;runId:string;requestId:string;answer:UiAnswer}, boolean];
  'workspaces.list': [null, {id:number;name:string}[]];
  'sessions.list': [{workspaceId:number}, {id:number;title:string|null;live:boolean}[]];
  'sessions.historyPage': [{target:RemoteTarget;before:HistoryCursor|null}, HistoryPage];
  'sessions.state': [RemoteTarget, RemoteState];
  'sessions.subagents': [RemoteTarget, {name:string;status:string}[]];
  'sessions.model': [RemoteTarget, {model:SessionModelInfo;levels:string[]}];
  'models.list': [null, SessionModelInfo[]];
  'sessions.start': [{workspaceId:number},RemoteTarget];
  'sessions.open': [RemoteTarget,RuntimeStatus];
  'sessions.stop': [RemoteTarget,boolean];
  'sessions.sendPrompt': [RemoteTarget & {text:string;images:PromptImage[]},boolean];
  'sessions.cancelQueued': [{target:RemoteTarget;itemId:string},boolean];
  'sessions.setModel': [{target:RemoteTarget;provider:string;modelId:string},SessionModelInfo];
  'sessions.setThinkingLevel': [{target:RemoteTarget;level:string},string];
  'sessions.answerUiRequest': [{target:RemoteTarget;requestId:string;answer:UiAnswer},boolean];
}

/** Snapshot for the Markdown editor. The revision is opaque and path-local. */
export interface DocumentRead {
  content: string;
  revision: string | null;
}

/** A workspace owned by the app store (SQLite). */
export interface WorkspaceInfo {
  id: number;
  path: string;
  name: string;
  createdAt: string;
  /** S8: pins the space to the top of the list and drives the "Pinned" filter. */
  pinned: boolean;
  /**
   * S8: ISO-8601 timestamp of the last time the space was used, `null` until the
   * first touch. It is the recency source for the "Recent" filter.
   */
  lastUsedAt: string | null;
  /**
   * Absolute slot in the default workspace list for pinned workspaces, or
   * `null` for unpinned rows. A pinned space keeps this slot when selected and
   * can be reordered manually.
   */
  pinOrder: number | null;
}

/**
 * One model of the flat `list_models` answer (S7): pi's own list is a Rust
 * constant. Since S2 of `odd/tasks/models-by-provider.md` the composer no longer
 * reads it — it groups `list_provider_models()` instead — but the command and its
 * DTO stay in the seam, so this mirror stays next to them.
 */
export interface ModelInfo {
  id: string;
  name: string;
}

/**
 * One provider pi knows, as `list_providers` summarizes it (S1 of
 * `odd/tasks/providers-pane.md`). The api key never crosses the seam: the DTO
 * carries only `hasApiKey` (S4), so the webview cannot read or leak it.
 * `set_provider_key` answers with this same shape after writing a key, so the
 * pane refreshes one row from what the file holds instead of guessing.
 * Mirrors `ProviderSummary` in `src-tauri/src/providers.rs`.
 */
export interface ProviderSummary {
  id: string;
  name: string;
  baseUrl: string;
  api: string;
  modelCount: number;
  hasApiKey: boolean;
}

/**
 * One model a provider offers, as `discover_models` reads it from
 * `GET {baseUrl}/models` (S2). Mirrors `ModelOption` in
 * `src-tauri/src/providers.rs`.
 */
export interface ModelOption {
  id: string;
  name: string;
  contextWindow?: number | null;
  maxTokens?: number | null;
  inputCost?: number | null;
  outputCost?: number | null;
  modalities?: string[];
  reasoning?: boolean;
  reasoningEffortLevels?: string[];
}

/**
 * What `save_provider` writes into pi's `providers.<id>` (S3 of
 * `providers-pane.md`). An empty `api` keeps the one the file already has (and
 * defaults to `openai-completions` when it has none); an empty `name` falls back
 * to the id, both on the Rust side. Mirrors `ProviderDraft` there.
 */
export interface ProviderDraft {
  id: string;
  name: string;
  baseUrl: string;
  api: string;
  apiKey: string;
  models: ModelOption[];
}

// ── models of one provider (S2, S3 of `odd/tasks/models-by-provider.md`) ─────

/**
 * `ProviderModel.source`: which of pi's two model files the entry came from.
 * `configured` is `models.json` — the file the human edits, so the settings editor
 * may offer to change it; `catalog` is pi's own cached catalogue
 * (`~/.pi/agent/models-store.json`), which pi rewrites on its own schedule and
 * Nabla never writes.
 */
export type ProviderModelSource = "configured" | "catalog";

/**
 * One model of one provider, as `list_provider_models` reports it (S2/S3). Pi's
 * own field names (`contextWindow`, `maxTokens`, `cost.input`, `cost.output`,
 * `input`) are already flattened by Rust, so this is the shape the grouped
 * selector and the per-model editor read.
 *
 * `enabled` is Nabla's mark, not pi's (L3): a disabled model stays in
 * `models.json` with `"enabled": false` instead of being deleted, and the
 * selector hides it while the editor keeps showing it. Rust defaults a missing
 * mark to `true`.
 *
 * `source` says which of pi's two files the entry came from: `configured` is
 * `models.json`, `catalog` is pi's own cached catalogue
 * (`~/.pi/agent/models-store.json`), which pi refreshes on sign-in and owns
 * outright. A catalog entry is therefore READ-ONLY for Nabla: the editor shows
 * it and never writes it.
 *
 * Mirrors `ModelInfo` in `src-tauri/src/providers.rs`. The TS name is
 * `ProviderModel` because the flat `list_models` DTO above already owns
 * `ModelInfo`; every field matches the Rust struct field by field.
 */
export interface ProviderModel {
  id: string;
  name: string;
  contextWindow: number | null;
  maxTokens: number | null;
  inputCost: number | null;
  outputCost: number | null;
  /** Input modalities, pi's `input` array: `"text"` and `"image"`. */
  modalities: string[];
  /** A missing Pi declaration is not an explicit opt-out. */
  reasoning: boolean | null;
  /** L3: the model is offered by the selector and usable by a session. */
  enabled: boolean;
  /**
   * Nabla's own "do not offer it" mark: stored on the Nabla side, never in pi's
   * files. It is a display preference, so it is independent of `enabled` (pi's
   * usability mark) and it applies to a `catalog` row too, because hiding one
   * writes nothing pi owns. A hidden model is still usable — the session that
   * already chose it keeps it, and the editor keeps listing it — but the
   * composer's picker does not offer it. Rust defaults a missing mark to
   * `false`, so a payload from a build that predates it reads as visible.
   */
  hidden: boolean;
  /** Which of pi's files the entry came from; `catalog` is read-only. */
  source: ProviderModelSource;
}

/**
 * One provider with the models pi would use, in the order Rust lists them: the
 * `models.json` entries first, then the catalogue entries whose id the file does
 * not already carry (S2 of `models-by-provider.md`). A provider only pi's
 * catalogue knows — a freshly signed-in `openai` — is included too, so the
 * selector and the editor can show it. A provider with no models comes back with
 * an empty list, never filtered out; the api key has no field here (S4).
 * Mirrors `ProviderModels` in `src-tauri/src/providers.rs`.
 */
export interface ProviderModels {
  provider: string;
  name: string;
  models: ProviderModel[];
}

/**
 * What `update_provider_model` writes for one model inside its provider (S3).
 *
 * A `null` number, an empty `name` and an empty `modalities` list mean "the form
 * does not cover this field": Rust merges the draft into the entry the file
 * already has and keeps what is there, so an edit of the cost never wipes a
 * context window. `enabled` is always written. Mirrors `ProviderModelDraft` in
 * `src-tauri/src/providers.rs`.
 */
export interface ProviderModelDraft {
  provider: string;
  id: string;
  name: string;
  contextWindow: number | null;
  maxTokens: number | null;
  inputCost: number | null;
  outputCost: number | null;
  /** `"text"` and/or `"image"`; the two the editor offers. */
  modalities: string[];
  reasoning: boolean | null;
  /** Advertised efforts only; Rust preserves any existing Pi map. */
  reasoningEffortLevels?: string[];
  enabled: boolean;
}

/** Index entry for a pi-owned session file. Content is never copied here. */
export interface SessionSummary {
  id: number;
  workspaceId: number;
  piSessionPath: string;
  title: string | null;
  model: string | null;
  startedAt: string;
  updatedAt: string;
  /**
   * v5 of `odd/tasks/subagent-helpers.md`: the chat that delegated to this
   * session, or `null` for a session the human started. It is what nests a child
   * under its parent in the sidebar instead of listing it as another chat.
   */
  parentSessionId: number | null;
}

/** A local projection of a single, revision-checked Pi/ACP transcript. */
export interface ForkMessage {
  role: 'user' | 'assistant' | 'checkpoint';
  text: string;
}
export interface ForkPreview {
  revision: string;
  snapshot: { messages: ForkMessage[]; sourceChars: number; truncated: boolean };
  model: { provider: string; model: string } | null;
}
export interface ForkDraft {
  workspaceId: number;
  sourceId: number;
  revision: string;
  provider: string;
  modelId: string;
  title: string;
  summary: string;
}
export interface ForkSummaryRequest extends Omit<ForkDraft, 'title' | 'summary'> {
  text: string;
  language: 'es' | 'en';
}
export interface ForkOrigin {
  source: SessionSummary | null;
  summary: string;
}

/** Task schedules use local calendar anchors; all run instants are UTC epoch seconds. */
export interface TaskSchedule {
  kind: "once" | "interval" | "daily" | "weekdays" | "weekly" | "monthly";
  zone: string;
  start: string;
  every: number;
  missed: "skip" | "latest" | "onStartup";
}

export interface TaskAutomation {
  previous: boolean;
  memory: string | null;
  watchFile: string | null;
  afterTaskId: string | null;
  inputFile: string | null;
}

export interface TaskAccess {
  mode: PermissionMode;
  approval: "block" | "ask" | "always";
  mcpTools: string[];
}

export interface TaskDraft {
  name: string;
  instructions: string;
  provider: string;
  model: string;
  effort: string | null;
  mode: "interactive" | "assisted" | "autonomous";
  access: TaskAccess | null;
  schedule: TaskSchedule | null;
  automatic: boolean;
  timeoutMinutes: number;
  waitTimeoutMinutes: number;
  requiredFile: string | null;
  automation: TaskAutomation | null;
}

export interface TaskDefinition {
  id: string;
  workspaceId: number;
  workspacePath: string;
  revision: number;
  draft: TaskDraft;
  paused: boolean;
}

export interface TaskRun {
  id: string;
  requestId: string;
  task: TaskDefinition;
  sessionId: number | null;
  status: "queued" | "running" | "waitingForUser" | "completed" | "blocked" | "failed" | "cancelled" | "interrupted";
  reason: string | null;
  startedAt: number;
  endedAt: number | null;
  dueAt: number | null;
}

export interface TaskSnapshot {
  definitions: TaskDefinition[];
  runs: TaskRun[];
  due: Record<string, number>;
  next: Record<string, number>;
  suspended: boolean;
}

export interface PendingRequest {
  ticket: string;
  workspaceName: string;
  sessionTitle: string | null;
  sessionId: string;
  isTask: boolean;
  permission: boolean;
  title: string;
  expiresAt: number | null;
}

export interface ReviewSession {
  session: SessionSummary;
  workspace: WorkspaceInfo;
  question: Extract<import('./agent-events').AgentEvent, { type: 'extension_ui_request' }>;
}

export interface TaskDesktop {
  resident: boolean;
  login: boolean;
  loginSupported: boolean;
}

/** User-editable preferences persisted in settings.json. */
export interface NotificationPreferences {
  enabled: boolean;
  onTurnFinish: boolean;
  onQuestion: boolean;
  onSubagentFinish: boolean;
}

export interface AppSettings {
  theme: string;
  piBinary: string;
  /** S7: pi provider id the spawn passes as `--provider`. */
  provider: string;
  /**
   * S7: model id the spawn passes as `--model`. S2 of
   * `models-by-provider.md`: it belongs to `provider` above, because both halves
   * are chosen together in the grouped selector.
   */
  model: string;
  /**
   * S2 of `odd/tasks/i18n-and-settings-polish.md`: interface language, mirrored
   * from Rust (`Settings.language`). The value the UI writes is always one of
   * `SUPPORTED_LOCALES` in `src/lib/i18n.ts`; Rust defaults a missing field to
   * `"en"`, and the UI normalizes anything else to English as well.
   */
  language: string;
  /**
   * S2 of `odd/tasks/chat-preferences-and-queue.md`: the "Show reasoning"
   * toggle. Off, the chat renders no reasoning block at all — neither the turn
   * being streamed nor a message read back from pi's file. Rust defaults the
   * field to `true` (`serde(default = ...)`), so a settings file written before
   * this preference existed keeps showing the reasoning.
   */
  showReasoning: boolean;
  /**
   * S3 of the same task: the "Queue messages" toggle. On, a prompt sent while
   * the agent is working is queued for that session instead of being blocked,
   * and the queue hands one prompt to the session each time a turn ends. Rust
   * defaults the field to `true`, so a settings file written before this
   * preference existed behaves like a fresh install.
   */
  queueMessages: boolean;
  preventiveCompaction?: boolean;
  /**
   * Mirrors `Settings.compaction_model`: optional `provider/model` used only for
   * Pi compaction summaries. `null` or absent inherits the session's model.
   * Rust writes it to `<data_dir>/compaction.json` for the loaded extension.
   */
  compactionModel?: string | null;
  compactSummaries?: boolean;
  deduplicateReads?: boolean;
  recallWorkspaceMemory?: boolean;
  /**
   * S5 of `odd/tasks/tool-drawer-and-mcp.md`: which drawer tools are offered,
   * by id (`files`, `changes`, `terminal`, `browser`). Rust defaults the field to
   * `["files", "changes"]`, so the two read-only tools are on and the two that
   * run code are opt-in. An id this build does not know is simply never matched
   * by the registry, so enabling a future tool early changes nothing.
   */
  enabledTools: string[];
  /**
   * S1/S6 of `odd/tasks/permission-modes.md`: the mode the agent obeys, mirrored
   * from `Settings.permission_mode`. Rust defaults it to `"write"` and reads an
   * unknown value as `"write"` too, so nothing here may assume `"yolo"`.
   */
  permissionMode: PermissionMode;
  /**
   * S2 of `odd/tasks/composer-inputs.md`: the thinking level (effort) a NEW
   * session starts with, mirrored from `Settings.thinking_level`. Rust defaults
   * it to `"medium"` — pi's own documented `defaultThinkingLevel` — and keeps an
   * unknown word verbatim while reading it as "no level", so a value here is not
   * guaranteed to be one of the levels this build knows.
   */
  thinkingLevel: ThinkingLevel;
  /**
   * S1 of `odd/tasks/web-search.md`: the agent's `web_search` tool. Rust defaults
   * the field to `false`, so a settings file written before this preference
   * existed — and a fresh install — searches nothing until the human turns it on.
   */
  webSearchEnabled: boolean;
  /**
   * S1: the SearXNG instance that answers `web_search`, as typed. Empty means
   * "try any public instance", which is best effort: public instances rate-limit
   * or refuse the JSON API.
   */
  webSearchInstance: string;
  /**
   * `web-search.md`: the optional credential of that instance, mirrored from
   * `Settings.web_search_credentials`. `user:password` becomes
   * `Authorization: Basic`, any other value `Authorization: Bearer`, and an empty
   * value sends no header at all. Rust stores it in the same plain `settings.json`
   * as every other preference — unencrypted, no extra trust assumption.
   */
  webSearchCredentials: string;
  /** Configurable OS notifications (opt-in, per-event triggers). */
  notifications?: NotificationPreferences;
  /** Local embedded CPU voice preferences (STT/TTS model & voice selection). */
  voice?: VoicePreferences;
  /** Default search engine for the embedded browser's address bar. */
  browserSearchEngine?: string;
  /** Opt-in live bash/tool command & streaming output view in chat turns. */
  showToolDetails?: boolean;
  /** Opt-in per-response telemetry strip (duration, tokens, tok/s, cost). */
  showResponseMetrics?: boolean;
  /**
   * S2 of `odd/tasks/chat-artifact-previews.md`: the "Show chat previews"
   * toggle. On, an assistant answer that mentions a local image, PDF or Mermaid
   * diagram renders the preview inline. Rust defaults the field to `true`, so a
   * settings file written before this preference existed keeps showing them.
   */
  showChatPreviews?: boolean;
  /**
   * Mirrors `Settings.suggest_next_prompt`: opt-in AI next-prompt suggestions.
   * Rust defaults it to `false` and enforces the opt-in server-side, so an
   * absent or false value must never trigger a model call.
   */
  suggestNextPrompt: boolean;
  /**
   * Mirrors `Settings.suggest_next_prompt_model`: optional `provider/model`
   * used for AI follow-up suggestions across both Pi and ACP sessions.
   * Absent or `null` inherits the Pi session's model (or native ACP
   * `prompt_suggestions_update` where supported).
   */
  suggestNextPromptModel?: string | null;
  /**
   * Mirrors `Settings.predictiveText`: local inline composer completions while
   * typing. Rust defaults it to `true`, so an absent field keeps the feature on.
   */
  predictiveText?: boolean;
  /** Model ids hidden from the composer picker (`Settings.hidden_models`). */
  hiddenModels?: string[];
  /** Behavior controls for external ACP CLI sessions. */
  acp?: AcpPreferences;
}

/** Mirrors `AcpPreferences` in `src-tauri/src/settings.rs`. */
export interface AcpPreferences {
  orchestrateViaNabla: boolean;
  injectMcpTools: boolean;
}

/** Device only; never transmitted to a linked workstation. */
export interface MobilePosition { peerId: string; workspaceId: number }
export interface MobileSettings {
  language: "system" | "es" | "en";
  theme: "system" | "light" | "dark";
  textSize: "small" | "normal" | "large";
  notifications: boolean;
  appLock: boolean;
  voice: VoicePreferences;
}

/** Mirrors `VoicePreferences` in `src-tauri/src/settings.rs`. */
export interface VoicePreferences {
  sttModel: string;
  ttsModel: string;
  ttsVoice: string;
  ttsSpeed: number;
  autoRead: boolean;
}

/**
 * S1 of `odd/tasks/permission-modes.md`: the three modes, exactly as the file
 * and the pi extension spell them.
 *
 *   `read`  only inspects: `bash`, `powershell`, `edit` and `write` are blocked
 *   `write` edits files, and ASKS before running a command
 *   `yolo`  asks nothing at all
 *
 * Mirrors `PermissionMode` in `src-tauri/src/settings.rs`.
 */
export type PermissionMode = "read" | "write" | "yolo";

/**
 * S2 of `odd/tasks/composer-inputs.md`: pi's thinking levels (effort). Mirrors
 * `THINKING_LEVELS` in `src-tauri/src/settings.rs`, which is also pi's own list
 * for `--thinking` (pi docs/cli.md:71).
 *
 * The union is widened instead of closed: pi clamps the level to what the model
 * accepts and reports the result through `thinking_level_changed`, so a word a
 * newer pi introduces must still cross this seam.
 */
export type ThinkingLevel =
  | "off"
  | "minimal"
  | "low"
  | "medium"
  | "high"
  | "xhigh"
  | "max"
  | (string & {});

/**
 * S3 of `composer-inputs.md`: one command the session offers, as pi reports it in
 * its `get_commands` answer. Mirrors `SessionCommand` in
 * `src-tauri/src/commands.rs`, which keeps only what the list renders.
 *
 * `name` never carries the leading slash: the composer adds it back when it
 * completes the text, and sending `/name` is what invokes the command (pi expands
 * it, Nabla never interprets one). `description` is absent when pi sent none, and
 * `source` is pi's own word — `extension`, `prompt` or `skill` — kept verbatim so
 * the badge cannot lie about where a command comes from.
 */
export interface SessionCommand {
  name: string;
  description?: string;
  source: string;
}

/**
 * What `start_session` returns: the registered session, the pi session file it
 * owns, and the live process. Mirrors `SessionDto` in
 * `src-tauri/src/commands.rs`; `sessionId` is the index row id in decimal form,
 * the key every later session command takes.
 */
export interface SessionDto {
  sessionId: string;
  workspaceId: number;
  piSessionPath: string;
  pid: number;
  status: RuntimeStatus;
}

/**
 * One turn of a pi-owned transcript, as `session_transcript` reads it back from
 * the JSONL file (S3 of `odd/tasks/session-lifecycle.md`). Mirrors
 * `TranscriptMessage` in `src-tauri/src/commands.rs`.
 *
 * `at` is pi's own timestamp string, `null` when the line carries none: the
 * store passes it through untouched and the view formats it for display.
 */
/** Token and cost usage parsed from an assistant message in pi's JSONL file. */
export interface TranscriptUsage {
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  reasoningTokens: number;
  totalTokens: number;
  costUsd: number;
}

export interface TranscriptMessage {
  role: TranscriptRole;
  text: string;
  at: string | null;
  /**
   * User attachments exactly as pi stored them (`ImageContent`). Absent for a
   * text-only message and for non-user roles; the Rust parser bounds each list to
   * what this app can render, so the view never has to guess.
   */
  images?: PromptImage[];
  usage?: TranscriptUsage;
}

/** Position returned by Rust for one open child. Pass it back unchanged. */
export interface TranscriptCursor {
  identity: string;
  revision: string | null;
  offset: number;
  observedLen: number;
  anchor: string;
}

/** A bounded JSONL append, or a new snapshot when the cursor no longer matches. */
export interface HistoryCursor {
  identity: string;
  offset: number;
  anchor: string;
}

export interface HistoryPage {
  messages: TranscriptMessage[];
  before: HistoryCursor | null;
}

export interface TranscriptDelta {
  reset: boolean;
  cursor: TranscriptCursor | null;
  messages: TranscriptMessage[];
  limit: number;
}

/** The roles a pi transcript line can have; anything else is ignored by Rust. */
export type TranscriptRole = "user" | "assistant" | "tool";

/**
 * One child a chat delegated to, as `subagent_sessions` answers it (H3 of
 * `odd/tasks/subagent-helpers.md`). Mirrors `SubagentSession` in
 * `src-tauri/src/commands.rs`.
 *
 * `status` is read from the extension's manifest on every call, never from the
 * database, so it cannot go stale: `queued`, `running`, `done`, `failed`, or
 * `unknown` when the manifest no longer names a child the index still has. The
 * child's transcript is a normal pi session file. The live view follows it with
 * `subagentTranscriptDelta` rather than repeatedly requesting a full snapshot.
 */
export interface SubagentSession {
  sessionId: number;
  /** The name of this run, what the parent's `agent_*` tools address. */
  name: string;
  /** The agent definition it runs. */
  agent: string;
  /** Absolute path of the child's own pi JSONL file. */
  sessionPath: string;
  status: SubagentStatus;
  startedAt: string | null;
  endedAt: string | null;
}

/**
 * One chat's children in a workspace batch, as `subagent_sessions_batch` answers
 * it (H4 of `odd/tasks/subagent-helpers.md`). Mirrors `SubagentParentGroup` in
 * `src-tauri/src/commands.rs`.
 *
 * The batch is one IPC and one manifest scan for a whole sidebar, so `error`
 * belongs to the parent it names: a deleted chat or a store failure on one row
 * must not blank every other chat's children.
 */
export interface SubagentParentGroup {
  parentSessionId: number;
  children: SubagentSession[];
  /** Why this parent could not be answered, or `null`. */
  error: string | null;
}

/** The states the manifest can report, plus the honest "we cannot tell". */
export type SubagentStatus = "queued" | "running" | "done" | "failed" | "unknown";

/**
 * One subagent profile, as the human configures it in Settings → Subagents (S1,
 * S2 of `odd/tasks/agent-profiles.md`). Mirrors `AgentProfile` in
 * `src-tauri/src/agents.rs` field by field.
 *
 * The store is Nabla's own `<data dir>/agents.json`, never a file inside the
 * project. `tools` is the child's allowlist as configured — an empty list is a
 * real answer ("no tools"), not "the defaults". `model` is `provider/model` or a
 * bare model id, resolved against the session's authenticated registry at run
 * time; `effort` is one of pi's thinking levels; `instructions` is the child's
 * whole system prompt.
 */
export interface AgentProfile {
  name: string;
  description: string;
  tools: string[];
  model: string | null;
  effort: string | null;
  instructions: string;
  /** S3: a profile ships off, and only enabled profiles are offered. */
  enabled: boolean;
}

/**
 * The whole profile store (S1, S3, S6 of `agent-profiles.md`). Mirrors
 * `AgentsConfig` in `src-tauri/src/agents.rs`.
 *
 * `enabled` is the master switch: off, the subagent extension is never loaded,
 * so `run_agent` does not exist for the model. `modelDefault` is the second level
 * of the model resolution order, between a profile's own model and the parent
 * session's. A missing file is this shape with everything off — which is what a
 * fresh install reads as.
 */
export interface AgentsConfig {
  enabled: boolean;
  modelDefault: string | null;
  profiles: AgentProfile[];
}

/** Sparse per-chat restrictions. Only the global file can grant tools or roles. */
export interface SessionProfileOverride {
  name: string;
  disabled: boolean;
  model: string | null;
  effort: ThinkingLevel | null;
}
export interface SessionAgentOverrides {
  disabled: boolean;
  profiles: SessionProfileOverride[];
}
export interface SessionAgents {
  global: AgentsConfig;
  overrides: SessionAgentOverrides;
  invalid: boolean;
}

/**
 * One message of the preview the app keeps for a session: the newest turns as it
 * last streamed them, so opening a session paints before pi boots. Mirrors
 * `PreviewMessage` in `src-tauri/src/commands.rs`.
 *
 * `reasoning` is the part that makes this preview worth keeping: pi's own JSONL
 * file never stored it, so the file read alone cannot reproduce it. `reasoning`
 * and `at` are `null` when the turn carried none.
 */
export interface PreviewMessage {
  role: TranscriptRole;
  text: string;
  reasoning: string | null;
  at: string | null;
  /**
   * Marks a user turn that carried attachments. The base64 itself is never in
   * the snapshot: it stays in pi's JSONL file, and reopening such a preview
   * hydrates the images from there. Absent for text-only turns and old rows.
   */
  hasImages?: boolean;
}

/**
 * What `session_status` returns. A session that is not running reports
 * `stopped` with no pid. Mirrors `SessionStatusDto` in
 * `src-tauri/src/commands.rs`.
 */
export interface SessionStatusDto {
  sessionId: string;
  status: RuntimeStatus;
  pid: number | null;
  error: string | null;
}

/**
 * The model one live session is really running, as pi answered `set_model` (S2 of
 * `odd/tasks/models-by-provider.md`): its own provider, id and name, so the
 * composer can trust the engine instead of its own echo. Mirrors
 * `SessionModelInfo` in `src-tauri/src/commands.rs`.
 */
export interface SessionContext {
  tokens: number | null;
  contextWindow: number;
}

export interface SessionModelInfo {
  /** Provider the model belongs to: model ids are provider-scoped. */
  provider: string;
  id: string;
  /** Human label; pi always sends one and Rust falls back to the id. */
  name: string;
}

// ── composer image input (S1-S2 of `odd/tasks/composer-image-input.md`) ─────

/**
 * One image a prompt carries, exactly pi's `ImageContent`: the base64 payload and
 * its media type, so the wire line has nothing to translate. Mirrors
 * `PromptImage` in `src-tauri/src/image_input.rs`.
 */
export interface PromptImage {
  /** One of `image/png`, `image/jpeg`, `image/gif`, `image/webp`. */
  mimeType: string;
  /** Base64-encoded image data; never a data-url prefix. */
  data: string;
}

/**
 * One image file Rust read for the composer, after it sniffed the real format.
 * The mime type comes from the bytes, not from the file extension, so the
 * preview and the wire payload agree with what pi will receive. Mirrors
 * `ImageAttachment` in `src-tauri/src/image_input.rs`.
 */
export interface ImageAttachment {
  /** File name, shown as the preview's label. */
  name: string;
  mimeType: string;
  data: string;
  /** Decoded size in bytes, checked against the same ceiling as the payload. */
  byteLength: number;
}

// ── composer PDF input (S3 of `odd/tasks/composer-tools-pdf.md`) ────────────

/**
 * One PDF the composer extracted locally, page by page. Mirrors `PdfAttachment`
 * in `src-tauri/src/pdf_input.rs` field for field.
 *
 * `pages` is the selectable text of every page, in page order: index 0 is page 1,
 * and an empty page is an empty string — never a renumbered list. `pageCount` is
 * `pages.length` as Rust counted it, so a page that holds nothing still occupies
 * its number. `hasText` is `false` when no page carried selectable text at all
 * (a scan): the composer shows that instead of pretending the document was read.
 */
export interface PdfAttachment {
  /** File name, shown as the attachment's label. */
  name: string;
  /** Pages Rust really found; equals `pages.length`. */
  pageCount: number;
  /** Selectable text per page, oldest first; empty string for an empty page. */
  pages: string[];
  /** Total characters of selectable text across `pages`. */
  charCount: number;
  /** `false` when the document has no selectable text (a scan, no OCR). */
  hasText: boolean;
  /** Size of the file in bytes, bounded before extraction. */
  byteLength: number;
}

/** How Rust classified one universal composer file attachment. Mirrors `FileAttachmentKind` in `src-tauri/src/file_input.rs`. */
export type FileAttachmentKind = "image" | "pdf" | "text" | "binary";

/**
 * One file inspected by Rust for the composer (`read_file_attachment`).
 * Mirrors `FileAttachment` in `src-tauri/src/file_input.rs` field for field.
 */
export interface FileAttachment {
  kind: FileAttachmentKind;
  name: string;
  path: string;
  mimeType: string;
  byteLength: number;
  content: string | null;
  truncated: boolean;
  note: string | null;
  image: ImageAttachment | null;
  pdf: PdfAttachment | null;
}

// ── pi CLI bridge (S1-S4 of `odd/tasks/pi-cli-bridge.md`) ────────────────────

/**
 * Account state of one provider, exactly the words `pi auth check --json` can
 * report (S4). `unknown` is what Rust answers when the JSON cannot be
 * understood, so the UI never invents a login state it did not observe.
 * Mirrors `AuthState` in `src-tauri/src/cli.rs` (snake_case, as serde writes it).
 */
export type PiAuthState = "ready" | "not_ready" | "invalid" | "unknown";

/**
 * Typed account state of one provider (S4). `credential` says whether a
 * credential is present, never its value: pi keeps the secret in `auth.json`
 * and it never crosses this seam. Mirrors `PiAuthStatus` in
 * `src-tauri/src/cli.rs`.
 */
export interface PiAuthStatus {
  provider: string;
  state: PiAuthState;
  credential: boolean;
}

/**
 * One row of the persisted account cache (S5 of
 * `providers-pane-refinements.md`). It is the same observation as
 * `PiAuthStatus` plus the instant it was made, because a badge read from
 * `nabla.db` has to say how old it is. `checkedAt` is the ISO-8601 stamp Rust
 * keeps in `provider_status.checked_at`. Mirrors the Rust `ProviderStatusRow`
 * payload of the `provider_status` table.
 */
export interface ProviderStatusRow {
  provider: string;
  state: PiAuthState;
  credential: boolean;
  /** ISO-8601 instant of the last check that produced this row. */
  checkedAt: string;
}

/**
 * Answer of one non-interactive `pi` call (S1, S2). A non-zero `exitCode` is an
 * answer, not an error; `timedOut` says the deadline killed the child and
 * `truncated` says a stream hit Rust's 64 KiB cap. Mirrors `PiCliResult` in
 * `src-tauri/src/cli.rs`.
 */
export interface PiCliResult {
  stdout: string;
  stderr: string;
  /** `null` when the child was killed by a signal, so no code exists. */
  exitCode: number | null;
  timedOut: boolean;
  truncated: boolean;
}

/**
 * The three things one interactive session reports (S3): one line of stdout,
 * one line of stderr, or the exit of the child.
 */
export type PiCliStream = "stdout" | "stderr" | "exit";

/**
 * Payload of the Tauri event `pi-cli` (S3). `line` carries one complete line
 * without its newline and is absent on `exit`; `exitCode` is present only on
 * `exit`, and only when the child left on its own. Mirrors `CliEvent` in
 * `src-tauri/src/cli.rs`.
 */
export interface PiCliEvent {
  cliSessionId: string;
  stream: PiCliStream;
  line?: string;
  exitCode?: number;
}

// ── MCP servers (F0 of `odd/tasks/tool-drawer-and-mcp.md`) ───────────────────

/**
 * Which `mcp.json` file defines a server: `global` is
 * `~/.pi/agent/mcp.json` (shared by every workspace) and `project` is
 * `.pi/mcp.json` in the workspace (read only in a trusted project). Mirrors
 * `McpScope` in `src-tauri/src/mcp.rs`.
 */
export type McpScope = "global" | "project";

/**
 * How pi reaches a server. `stdio` spawns a process (`command` + `args`);
 * `http` connects to a streamable HTTP endpoint (`url`). The legacy SSE
 * transport pi rejects is deliberately not representable here.
 */
export type McpTransport = "stdio" | "http";

/**
 * The state of one server as `pi mcp list --json` reports it, reduced to the
 * five words the pane can paint (S1):
 *
 * - `ready` — connected, so its tools are usable;
 * - `needs_sign_in` — the server rejected the connection and wants OAuth;
 * - `error` — the connection failed, and `error` carries pi's reason;
 * - `disabled` — the entry is present with `enabled: false`, or Rust could not
 *   connect it because the human turned it off;
 * - `unknown` — pi said something this build does not model (a newer state
 *   word), so the badge never claims a state nobody observed.
 *
 * Mirrors `McpState` in `src-tauri/src/mcp.rs` (snake_case, as serde writes it).
 */
export type McpState =
  | "ready"
  | "needs_sign_in"
  | "error"
  | "disabled"
  | "unknown";

/**
 * One server of `mcp_list()` (S1). It is a read-only summary of what pi's
 * configuration plus one connection test answered: `target` is the command line
 * of a stdio server or the URL of an HTTP one, and `tools` are the tool names
 * the server published (`[]` when it never connected). No credential has a
 * field here: OAuth tokens stay in pi's `mcp-auth.json`, and `headers`/`env`
 * values are never read back. Mirrors `McpServerSummary` in
 * `src-tauri/src/mcp.rs`.
 */
export interface McpServerSummary {
  name: string;
  scope: McpScope;
  transport: McpTransport;
  /** `command args` for stdio, the URL for http; never a secret. */
  target: string;
  /** `false` when the entry exists with `enabled: false`. */
  enabled: boolean;
  state: McpState;
  /** Tool names the server published; empty when it never connected. */
  tools: string[];
  /** pi's own reason when the server did not connect, `null` otherwise. */
  error: string | null;
}

/**
 * One `key=value` pair of the add form: an environment variable of a stdio
 * server or an HTTP header. Both are written as pi's `env`/`headers` objects,
 * so a value may be `${NAME}` or `!command` exactly as `mcp.json` allows.
 */
export interface McpKeyValue {
  key: string;
  value: string;
}

/**
 * What `mcp_add` writes into one `mcp.json` (S1). The two halves are exclusive:
 * a stdio draft carries `command` + `args` + `env`, an http draft carries `url` +
 * `headers` + an optional `bearerTokenEnvVar` (pi sends
 * `Authorization: Bearer ${NAME}`). Rust validates the shape and writes the file;
 * the caller never builds the argv itself. Mirrors `McpAddDraft` in
 * `src-tauri/src/mcp.rs`.
 */
export interface McpAddDraft {
  name: string;
  scope: McpScope;
  transport: McpTransport;
  /** stdio only: one executable, never a shell string. */
  command?: string | null;
  /** stdio only: the arguments of `command`, in order. */
  args?: string[];
  /** stdio only: the process environment. */
  env?: McpKeyValue[];
  /** http only: the streamable HTTP endpoint. */
  url?: string | null;
  /** http only: headers sent with every request. */
  headers?: McpKeyValue[];
  /** http only: the variable pi reads for `Authorization: Bearer`. */
  bearerTokenEnvVar?: string | null;
  /**
   * How the model reaches the tools (`--exposure`): `direct` declares them as
   * `mcp__<server>__<tool>`; pi's default `codemode` declares nothing.
   */
  exposure?: string | null;
}

// ── shell sessions (F2 of `odd/tasks/tool-drawer-and-mcp.md`) ───────────────

/**
 * What `shell_open` returns: the id the other shell commands take, the pid of the
 * child the PTY owns, and the executable that was spawned (the human's login
 * shell, or `$SHELL`). Mirrors `ShellSession` in `src-tauri/src/shell.rs`.
 */
export interface ShellSession {
  sessionId: string;
  /**
   * Session leader of the PTY, when the platform reports one: `null` when it does
   * not. Informational only — the tab never needs it to drive the shell.
   */
  pid: number | null;
  /** Path or name of the shell the PTY runs; informational only. */
  shell: string;
}

/**
 * The two things a shell session reports: `data` is a chunk of the child's output
 * exactly as it came off the PTY (no line splitting — the emulator needs the raw
 * bytes to render carriage returns and colours), `exit` is the child leaving.
 */
export type ShellOutputStream = "data" | "exit";

/**
 * Payload of the Tauri event `shell-output` (F2). `data` is present only on
 * `data`, and `exitCode` only on `exit`, and only when the child left on its own
 * (a killed child has no code). Mirrors `ShellOutputEvent` in
 * `src-tauri/src/shell.rs`.
 */
export interface ShellOutputEvent {
  sessionId: string;
  awaitingAuth?: boolean;
  stream: ShellOutputStream;
  data?: string;
  exitCode?: number;
}

/** Mirrors shell/target.rs. Never carries terminal input or output. */
export interface TerminalTargetRequest {
  requestId: string;
  intent: "list" | "read" | "open" | "write";
  /** The terminal shell session id named by the tool call. */
  sessionId: string | null;
  /**
   * Nabla session whose drawer owns the terminal, when the caller was
   * attributed. `null` keeps the legacy active-drawer resolution.
   */
  drawerSessionId: string | null;
  /** That session's workspace snapshot, for resolving a background drawer. */
  workspace: WorkspaceInfo | null;
}

export interface TerminalTargetReply {
  sessionId: string | null;
  workspaceSessions: string[];
}

// ── workspace files (F1 of `odd/tasks/tool-drawer-and-mcp.md`) ───────────────

/**
 * What one entry of `fs_list_dir` is. A symlink is its own kind on purpose: Rust
 * confines every read to the workspace, so the UI shows the link as a link and
 * never pretends it is the target it may point outside.
 */
export type FsEntryKind = "dir" | "file" | "symlink";

/**
 * One row of a directory listing: the name shown, the path the next call takes
 * back (workspace-relative, `/`-separated) and the size of a file in bytes.
 * Directories carry `0`. Mirrors `FsEntry` in `src-tauri/src/fs.rs`.
 */
export interface FsEntry {
  name: string;
  /** Workspace-relative path; hand it back to `fsListDir`/`fsReadPreview`. */
  path: string;
  kind: FsEntryKind;
  sizeBytes: number;
}

/**
 * How Rust classifies a preview before any content is sent.
 *
 * - `text` — decoded UTF-8 in `content`;
 * - `image` — a supported image; the bytes come from `fsReadImageBytes`;
 * - `binary` — no textual rendering, and no preview is attempted;
 * - `too_large` — above Rust's preview cap, so `content` stays `null` and the
 *   size is still reported.
 *
 * Mirrors `FsPreview` in `src-tauri/src/fs.rs`.
 */
export type FsPreviewKind =
  | "text"
  | "image"
  | "pdf"
  | "audio"
  | "video"
  | "document"
  | "archive"
  | "database"
  | "binary"
  | "too_large";

/**
 * What `fs_read_preview` answers: the kind, size, optional mime, optional
 * content (decoded text, extracted document, archive/database JSON summary,
 * SVG source, PDF text, or binary hex header), and whether `content` was
 * truncated. Mirrors `FsPreview` in `src-tauri/src/workspace.rs`.
 */
export interface FsPreview {
  kind: FsPreviewKind;
  sizeBytes: number;
  mime: string | null;
  content: string | null;
  truncated: boolean;
}

/**
 * Answer of `fs_resolve_entry`: normalized workspace-relative path and kind.
 * Mirrors `FsResolvedEntry` in `src-tauri/src/workspace.rs`.
 */
export interface FsResolvedEntry {
  relPath: string;
  kind: FsEntryKind;
}

// ── workspace changes (F1 of `odd/tasks/tool-drawer-and-mcp.md`) ────────────

/**
 * The change one path carries, reduced to the words the Changes tab paints:
 * a file staged for commit and then edited again appears as two entries, one
 * `staged: true` and one `staged: false`, exactly as `git status` reports it.
 * Mirrors `GitEntryStatus` in `src-tauri/src/git.rs`.
 */
export type GitEntryStatus =
  | "modified"
  | "added"
  | "deleted"
  | "renamed"
  | "untracked"
  | "conflicted";

/**
 * One row of `git_status`: the workspace-relative path, its change and whether
 * the change lives in the index (`staged`) or in the working tree.
 * Mirrors `GitEntry` in `src-tauri/src/git.rs`.
 */
export interface GitEntry {
  path: string;
  status: GitEntryStatus;
  staged: boolean;
}

// ── the question bridge (B3 of `odd/tasks/agent-question-bridge.md`) ─────────

/**
 * The answer the human gave to one `extension_ui_request`, exactly as
 * `answer_ui_request` takes it. Mirrors `UiAnswer` in `src-tauri/src/rpc/mod.rs`:
 * an untagged union of the three shapes the protocol defines — a chosen or typed
 * value, a confirmation, or a cancellation.
 *
 * `cancelled` is the literal `true` on purpose: the protocol only defines a
 * cancellation, so there is no "uncancelled" answer to send.
 */
export type UiAnswer =
  | { value: string }
  | { confirmed: boolean }
  | { cancelled: true };

// ── embedded browser (child webview of the main window) ─────────────────────

/**
 * One `embed-nav` event: the view that navigated and the url it is now showing.
 * Mirrors `EmbedNavEvent` in `src-tauri/src/embed.rs` field for field; the url is
 * the page the human is looking at, not the one the app last requested, which is
 * why the address bar follows this event instead of its own draft.
 */
export interface EmbedNavEvent {
  viewId: string;
  url: string;
}

/**
 * One popup the pane can adopt as a tab: the popup's view and the view that opened
 * it (`odd/tasks/drawer-responsiveness-oauth.md`, S3/L3 — a new window is a tab
 * INSIDE the browser pane, not a drawer tab and not a window). Mirrors `PopupTab`
 * in `src-tauri/src/embed.rs` field for field.
 *
 * Ids only on purpose: a popup's url is a provider redirect, and a redirect can
 * carry an authorization code, so it is never part of this payload.
 */
export interface EmbedPopupTab {
  /** The popup's view: `embed-<n>`, a child webview of the main window. */
  viewId: string;
  /** The page tab that opened it. Closing the popup returns to it. */
  openerId: string;
}

/**
 * Payload of the drawer events an agent's MCP call emits. `sessionId` names the
 * Nabla session that owns the call, and `workspace` is its workspace snapshot:
 * `null` for an unattributed call (CLI/ACP/legacy), which keeps the previously
 * visible drawer behaviour. A known session's event is applied to its own
 * drawer and never to the one currently on screen.
 */
export interface AgentDrawerTarget {
  sessionId: string | null;
  workspace: WorkspaceInfo | null;
}

export interface AgentDocOpenEvent extends AgentDrawerTarget {
  path: string;
}

export interface AgentDrawerToolEvent extends AgentDrawerTarget {
  tool: string;
  path?: string | null;
}

// ── the app's own MCP endpoint (T3 of `odd/tasks/webview-control.md`) ───────

/**
 * The local MCP endpoint this run of the app offers so the agent can drive the
 * embedded views, and the token that opens it (S6). Nothing renders it yet: the
 * app writes the registration into pi's `mcp.json` itself, so this mirror exists
 * to keep the seam symmetric — the command, its DTO and this type move together.
 *
 * The token is a secret of this run, not of the human's account: it dies with the
 * process, and it never leaves the machine. Mirrors `Endpoint` in
 * `src-tauri/src/mcp_server.rs`.
 */
export interface McpEndpoint {
  /** `http://127.0.0.1:<port>/mcp` — an ephemeral port of this run. */
  url: string;
  /** The bearer token every request to that endpoint must carry. */
  token: string;
}

/** One FTS5 full-text hit across indexed session transcripts (`store.rs`). */
export interface SessionSearchHit {
  sessionId: number;
  workspaceId: number;
  workspaceName: string;
  sessionTitle: string | null;
  snippet: string;
}

/** One `.md` prompt skill discovered from built-in, global, or workspace `skills/`. */
export interface SkillEntry {
  id: string;
  name: string;
  description: string;
  prompt: string;
  source: "builtin" | "global" | "workspace";
}

/** One entry from `git worktree list --porcelain` (mirrors `worktrees::GitWorktreeInfo`). */
export interface GitWorktreeInfo {
  path: string;
  branch: string | null;
  head: string;
  isMain: boolean;
  isDetached: boolean;
  bare: boolean;
  composeProject: string | null;
  hasNablaDockerOverride: boolean;
}

/** Mirrors `worktrees::WorktreeListResult`. */
export interface WorktreeListResult {
  isGitRepo: boolean;
  repoName: string | null;
  mainPath: string | null;
  worktreesDir: string | null;
  hasDockerCompose: boolean;
  worktrees: GitWorktreeInfo[];
}

/** Mirrors `commands::WorktreeCreateResult`. */
export interface WorktreeCreateResult {
  worktree: GitWorktreeInfo;
  workspace: WorkspaceInfo;
}

/** Mirrors `commands::WorktreeRemoveResult`. */
export interface WorktreeRemoveResult {
  removedPath: string;
  dockerStopped: boolean;
  dockerNote: string | null;
  removedWorkspaceId: number | null;
}

/** One persistent agent memory record stored in `<data_dir>/memory.db`. */
export interface MemoryEntry {
  id: number;
  scope: string;
  kind: "preference" | "fact" | "decision" | "project" | "note" | string;
  title: string;
  content: string;
  tags: string;
  createdAt: number;
  updatedAt: number;
}

// ── local voice models (embedded CPU TTS & STT) ─────────────────────────────

export type VoiceModelKind = "tts" | "stt";

export interface VoicePackStatus {
  id: string;
  name: string;
  language: string;
  gender: string;
  approxBytes: number;
  installed: boolean;
  installedBytes: number;
}

export interface HostHardwareInfo {
  cpuCores: number;
  totalRamGb: number;
  arch: string;
  recommendedSttId: string;
  recommendedTtsId: string;
}

export interface VoiceModelEntry {
  id: string;
  kind: VoiceModelKind;
  engine: string;
  family: string;
  variantLabel: string;
  name: string;
  description: string;
  params: string;
  languages: string[];
  streaming: string;
  license: string;
  repoId: string;
  approxBytes: number;
  minRamGb: number;
  recommended: boolean;
  runtimeReady: boolean;
  status: "not_installed" | "downloading" | "installed";
  installedBytes: number;
  voices: VoicePackStatus[];
  custom: boolean;
}

export interface CustomVoiceModelDraft {
  kind: VoiceModelKind;
  engine: string;
  name: string;
  repoOrUrl: string;
  language?: string;
}

export interface VoiceDownloadProgress {
  modelId: string;
  voiceId: string | null;
  fileName: string;
  downloadedBytes: number;
  totalBytes: number;
  status: "downloading" | "completed" | "cancelled" | "error";
  error: string | null;
}

export interface VoiceTranscribeResult {
  text: string;
  durationMs: number;
}

export interface VoiceSynthesizeResult {
  wavBase64: string;
  sampleRate: number;
  durationMs: number;
}

export interface AcpAgentStatus {
  id: string;
  runtime: string;
  name: string;
  description: string;
  command: string;
  args: string[];
  extraArgs: string[];
  installed: boolean;
  authenticated: boolean;
  loginCommand: string;
  loginArgs: string[];
  hint: string;
  custom: boolean;
  enabled: boolean;
}

export interface CustomAcpAgentDraft {
  name: string;
  command: string;
  args?: string[];
  loginCommand?: string | null;
  loginArgs?: string[];
}

export interface QuotaWindow {
  label: string;
  usedPercent: number;
  resetAt: string | null;
  resetInSecs: number | null;
  detail?: string | null;
}

export interface ProviderQuotaSnapshot {
  providerId: string;
  name: string;
  plan: string | null;
  windows: QuotaWindow[];
  status: string;
  error: string | null;
}

export interface ProviderUsageConfigSummary {
  providerId: string;
  name: string;
  enabled: boolean;
  preset: string;
  url: string;
  method: string;
  authMode: string;
  hasSecret: boolean;
  origin: string | null;
  referer: string | null;
  windowLabel: string | null;
  usedPath: string | null;
  remainingPath: string | null;
  limitPath: string | null;
  resetAtPath: string | null;
  planPath: string | null;
  unit: string;
}

export interface ProviderUsageConfigDraft {
  providerId: string;
  name: string;
  enabled: boolean;
  preset: string;
  url: string;
  method: string;
  authMode: string;
  secret?: string | null;
  clearSecret?: boolean;
  origin?: string | null;
  referer?: string | null;
  windowLabel?: string | null;
  usedPath?: string | null;
  remainingPath?: string | null;
  limitPath?: string | null;
  resetAtPath?: string | null;
  planPath?: string | null;
  unit: string;
}

export interface LocalUsageRow {
  provider: string;
  model: string;
  todayTokens: number;
  weekTokens: number;
  monthTokens: number;
  todayCost: number;
  weekCost: number;
  monthCost: number;
  turns: number;
}

export type UsageProgress =
  | { kind: "local"; data: UsageSnapshot }
  | { kind: "quota"; data: ProviderQuotaSnapshot };

export interface UsageSnapshot {
  quotas: ProviderQuotaSnapshot[];
  local: LocalUsageRow[];
  totalTodayTokens: number;
  totalWeekTokens: number;
  totalTodayCost: number;
  totalWeekCost: number;
  fetchedAt: number;
}

export interface UpdateInfo {
  currentVersion: string;
  latestVersion: string;
  available: boolean;
  releaseUrl: string;
  notes: string;
  assetName: string | null;
  assetUrl: string | null;
  assetSize: number | null;
  assetSha256: string | null;
}

export interface UpdateProgressEvent {
  stage: "downloading" | "verifying" | "installing" | "relaunching" | "error";
  downloaded: number;
  total: number | null;
  message: string | null;
}

export interface UpdateInstallResult {
  manualCommand: string | null;
  packagePath: string | null;
}
