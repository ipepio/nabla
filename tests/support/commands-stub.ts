// Test double for the contracts seam (`src/contracts/commands.ts`).
//
// `src/lib/session-store.ts` is a pure store that happens to call Rust for the
// process it supervises. A Node test that pins the queue needs the store's own
// behavior — the queue entry, its label, its removal — and not a Tauri bridge, so
// `tests/composer-queue.test.ts` resolves the seam to this module instead. Every
// call here is a no-op or an explicit "the queue path does not do this", never a
// silent success, so a test cannot pass on behavior the store does not have.
//
// The shape mirrors the exports the store and `src/lib/preferences.ts` import;
// the real seam is the authority on their types, and `npm run build` checks it.

export function commandErrorMessage(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  return "Unexpected bridge error.";
}

/** The real one is dev-only and goes through Rust; a test prints nothing. */
export function debugLog(_message: string): void {}

// Configurable answers for the transcript/image tests. Defaults preserve the
// queue tests' "this path does not open or send" behavior.
let nextLiveIds: string[] = [];
let nextPreview: unknown[] | null = null;
let nextTranscript: unknown[] = [];
let nextSendError: string | null = "the queue test never sends a prompt";
let transcriptReads = 0;
let sendHandler:
  | ((workspaceId: number, sessionId: number, text: string, images: unknown[]) => Promise<void>)
  | null = null;
const sendCalls: Array<{
  workspaceId: number;
  sessionId: number;
  text: string;
  images: unknown[];
}> = [];
let openHandler: (() => Promise<unknown>) | null = null;
let startHandler: (() => Promise<unknown>) | null = null;
let agentEventHandler: ((envelope: { sessionId: string; event: unknown }) => void) | null = null;
let nextSubagentGroups: unknown[] = [];
let nextSubagentChildren: unknown[] = [];
let nextSubagentBatchError: string | null = null;
let subagentBatchCalls = 0;
let subagentSingleCalls = 0;
let batchHandler: (() => Promise<unknown[]>) | null = null;

export function setLiveSessionIds(ids: string[]): void {
  nextLiveIds = [...ids];
}

export function setSessionPreview(messages: unknown[] | null): void {
  nextPreview = messages;
}

export function setSessionTranscript(messages: unknown[]): void {
  nextTranscript = messages;
}

export function setSendPromptError(message: string | null): void {
  nextSendError = message;
}

/** Takes over `sendPrompt`, for a test whose prompt settles later. */
export function setSendPromptHandler(
  handler:
    | ((workspaceId: number, sessionId: number, text: string, images: unknown[]) => Promise<void>)
    | null,
): void {
  sendHandler = handler;
}

/** Prompts the store really handed to the bridge, oldest first. */
export function sentPrompts(): Array<{
  workspaceId: number;
  sessionId: number;
  text: string;
  images: unknown[];
}> {
  return sendCalls.map((call) => ({ ...call, images: [...call.images] }));
}

export function resetSentPrompts(): void {
  sendCalls.length = 0;
  sendHandler = null;
  nextSendError = "the queue test never sends a prompt";
}

export function setOpenSessionHandler(handler: (() => Promise<unknown>) | null): void {
  openHandler = handler;
}

export function setStartSessionHandler(handler: (() => Promise<unknown>) | null): void {
  startHandler = handler;
}

/** Delivers one runtime frame to the store's single subscription. */
export function emitAgentEvent(sessionId: string, event: unknown): void {
  agentEventHandler?.({ sessionId, event });
}

/** How many times the store asked for pi's file: the preview fast path must not. */
export function transcriptReadCount(): number {
  return transcriptReads;
}

export function resetTranscriptReads(): void {
  transcriptReads = 0;
}

/** The answer `syncWorkspaceSubagents` gets: one group per requested parent. */
export function setSubagentGroups(groups: unknown[]): void {
  nextSubagentGroups = [...groups];
}

/** The answer an individual `loadSubagentChildren` gets. */
export function setSubagentChildren(children: unknown[]): void {
  nextSubagentChildren = [...children];
}

/** The whole batch rejects, as an unreadable bridge would. */
export function setSubagentBatchError(message: string | null): void {
  nextSubagentBatchError = message;
}

/**
 * Takes over the batch answer, for the stale-request test: each call gets its own
 * promise, so the test decides which one lands first.
 */
export function setSubagentBatchHandler(handler: (() => Promise<unknown[]>) | null): void {
  batchHandler = handler;
}

export function subagentBatchCallCount(): number {
  return subagentBatchCalls;
}

export function subagentSingleCallCount(): number {
  return subagentSingleCalls;
}

/** Clears every counter and answer so one test cannot lean on another's state. */
export function resetSubagentCalls(): void {
  nextSubagentGroups = [];
  nextSubagentChildren = [];
  nextSubagentBatchError = null;
  batchHandler = null;
  subagentBatchCalls = 0;
  subagentSingleCalls = 0;
}

export async function answerUiRequest() {}
export async function onRemoteJob() { return () => {}; }
export async function remoteReply() {}
export async function remoteResume() {}
export async function remoteTake() { return null; }
export async function hibernateSession() { return false; }

export async function liveSessionIds(): Promise<string[]> {
  return [...nextLiveIds];
}

export async function loadSessionPreview(): Promise<unknown[] | null> {
  return nextPreview;
}

export async function saveSessionPreview(): Promise<boolean> {
  return false;
}

export async function sessionContext() { return null; }

export async function sessionHistoryPage() {
  return { messages: await sessionTranscript(), before: null };
}

export async function sessionTranscript(): Promise<unknown[]> {
  transcriptReads += 1;
  return [...nextTranscript];
}

export async function subagentTranscriptDelta() {
  transcriptReads += 1;
  return { cursor: null, reset: true, messages: [...nextTranscript], limit: 400 };
}

export async function subagentSessions(): Promise<unknown[]> {
  subagentSingleCalls += 1;
  return [...nextSubagentChildren];
}

export async function subagentSessionsBatch(): Promise<unknown[]> {
  subagentBatchCalls += 1;
  if (batchHandler !== null) return batchHandler();
  if (nextSubagentBatchError !== null) throw new Error(nextSubagentBatchError);
  return [...nextSubagentGroups];
}

export async function sendPrompt(
  workspaceId?: number,
  sessionId?: number,
  text?: string,
  images: unknown[] = [],
): Promise<void> {
  sendCalls.push({
    workspaceId: Number(workspaceId),
    sessionId: Number(sessionId),
    text: text ?? "",
    images: [...images],
  });
  if (sendHandler !== null) {
    await sendHandler(
      Number(workspaceId),
      Number(sessionId),
      text ?? "",
      images,
    );
    return;
  }
  if (nextSendError !== null) throw new Error(nextSendError);
}

export async function openSession(): Promise<unknown> {
  if (openHandler !== null) return openHandler();
  throw new Error("the queue test never opens a session");
}

export async function startSession(): Promise<unknown> {
  if (startHandler !== null) return startHandler();
  throw new Error("the queue test never starts a session");
}

export async function subscribeAgentEvents(
  handler: (envelope: { sessionId: string; event: unknown }) => void,
): Promise<() => void> {
  agentEventHandler = handler;
  return () => {
    if (agentEventHandler === handler) agentEventHandler = null;
  };
}

export async function getSettings(): Promise<never> {
  throw new Error("the queue test never reads settings");
}

export async function saveSettings(): Promise<never> {
  throw new Error("the queue test never writes settings");
}

// ── usage snapshot (src/lib/usage-store.ts) ──────────────────────────────────

let nextUsageSnapshot: unknown = null;
let usageSnapshotError: string | null = null;
let usageSnapshotHandler: (() => Promise<unknown>) | null = null;
let usageSnapshotCalls = 0;

export function setUsageSnapshot(snapshot: unknown): void {
  nextUsageSnapshot = snapshot;
  usageSnapshotError = null;
}

export function setUsageSnapshotError(message: string | null): void {
  usageSnapshotError = message;
}

/** Takes over `getUsageSnapshot`, for tests that resolve calls out of order. */
export function setUsageSnapshotHandler(
  handler: (() => Promise<unknown>) | null,
): void {
  usageSnapshotHandler = handler;
}

export function usageSnapshotCallCount(): number {
  return usageSnapshotCalls;
}

export function resetUsageSnapshotCalls(): void {
  nextUsageSnapshot = null;
  usageSnapshotError = null;
  usageSnapshotHandler = null;
  usageSnapshotCalls = 0;
}

export let usageProgress: ((update: unknown) => void) | undefined;
export async function getUsageSnapshot(onProgress?: (update: unknown) => void): Promise<unknown> {
  usageProgress = onProgress;
  usageSnapshotCalls += 1;
  if (usageSnapshotHandler !== null) return usageSnapshotHandler();
  if (usageSnapshotError !== null) throw new Error(usageSnapshotError);
  return nextUsageSnapshot;
}

export async function subscribeAcpCatalogUpdated(_handler: () => void): Promise<() => void> {
  return () => {};
}
