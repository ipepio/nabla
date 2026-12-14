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

export async function liveSessionIds(): Promise<string[]> {
  return [...nextLiveIds];
}

export async function loadSessionPreview(): Promise<unknown[] | null> {
  return nextPreview;
}

export async function saveSessionPreview(): Promise<boolean> {
  return false;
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

export async function sendPrompt(): Promise<void> {
  if (nextSendError !== null) throw new Error(nextSendError);
}

export async function openSession(): Promise<never> {
  throw new Error("the queue test never opens a session");
}

export async function startSession(): Promise<never> {
  throw new Error("the queue test never starts a session");
}

export async function subscribeAgentEvents(): Promise<() => void> {
  return () => {};
}

export async function getSettings(): Promise<never> {
  throw new Error("the queue test never reads settings");
}

export async function saveSettings(): Promise<never> {
  throw new Error("the queue test never writes settings");
}
