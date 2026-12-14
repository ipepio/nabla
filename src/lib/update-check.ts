// Retry state of the in-app update check (issue #6).
//
// The same action runs from a click and from the silent background poll, and a
// network failure must not strand it: the only state that closes the action is
// an attempt in flight, and every outcome leaves it. A failure is remembered
// just long enough to be shown as the retry invitation, and starting the next
// attempt clears it, so a retry after connectivity returns is a whole new check
// rather than a cached failed answer.
//
// Dependency-free (the outcome carries its own message) so Node tests drive the
// full sequence — failure, retry, success — without Vue or the Tauri bridge.
import type { UpdateInfo } from "@/contracts/types";

export interface UpdateCheckState {
  /** An attempt is in flight; the sidebar action is disabled only then. */
  checking: boolean;
  /** Message of the last interactive failure; `null` while clean. */
  error: string | null;
}

export type UpdateCheckOutcome =
  | { ok: true; info: UpdateInfo }
  | { ok: false; error: string };

export function idleUpdateCheck(): UpdateCheckState {
  return { checking: false, error: null };
}

/** Starts an attempt and forgets the previous failure. */
export function beginUpdateCheck(): UpdateCheckState {
  return { checking: true, error: null };
}

/**
 * Ends an attempt. `surfaceError` is `false` for the silent background poll:
 * its failures stay quiet, but the attempt still leaves the action usable.
 */
export function applyUpdateCheckOutcome(
  outcome: UpdateCheckOutcome,
  surfaceError: boolean,
): UpdateCheckState {
  if (outcome.ok) return idleUpdateCheck();
  return { checking: false, error: surfaceError ? outcome.error : null };
}

/** `true` for idle and failed states: a failed check is retryable. */
export function canCheckForUpdate(state: UpdateCheckState): boolean {
  return !state.checking;
}
