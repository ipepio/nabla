// The model one session uses, kept apart from the global default.
//
// `settings.json` still answers for a NEW session and for the window before any
// session exists. Once a session is on screen, its own pair is the truth: two
// sessions can run two different models while the file says a third. Rust owns
// that answer (`get_session_model`) and the switch (`set_session_model`); this
// module only keeps the per-id state and the async bookkeeping the panel needs.
//
// The bookkeeping is the hard part, so it is deliberately explicit:
//
// - Every entry belongs to one session id AND one workspace. Reading an answer
//   for another target can never paint over this one.
// - A load carries the revision it started at. A newer load supersedes it, and
//   a successful explicit switch invalidates it: an older `get` may never
//   overwrite the pair the human just confirmed.
// - Selections are serialized per session, so A → B → A reaches Rust in that
//   order and the last choice is the one left stored. Only the newest selection
//   may write the session's visible state or its error; a response or failure of
//   A is never applied to B.
// - The global default is written only after a switch confirms, with the
//   provider/model Rust answered (an alias becomes the model it named). Writes
//   are serialized too, and an older confirmed switch never replaces a newer
//   one's default.
import { reactive } from "vue";
import {
  commandErrorMessage,
  getSessionModel,
  getSettings,
  saveSettings,
  setSessionModel,
  setSessionThinkingLevel,
} from "@/contracts/commands";
import type {
  AppSettings,
  SessionModelInfo,
  ThinkingLevel,
} from "@/contracts/types";

/** One session, exactly: an id alone is not enough to address its model. */
export interface SessionModelTarget {
  workspaceId: number;
  sessionId: string;
}

/** One explicit pick. Both halves travel together because ids are scoped. */
export interface SessionModelChoice {
  provider: string;
  model: string;
}

export type SessionModelLoadStatus = "idle" | "loading" | "ready" | "error";

/**
 * Everything the panel may render for one session. `info === null` is the honest
 * "no pair known yet" — never a fallback to settings, a previous session or the
 * first catalogue row.
 */
export interface SessionModelEntry {
  workspaceId: number;
  sessionId: string;
  status: SessionModelLoadStatus;
  info: SessionModelInfo | null;
  error: string | null;
  /** A switch for this id is in flight; the picker is inert while it is. */
  saving: boolean;
}

export interface SessionModelEvent {
  target: SessionModelTarget;
  info: SessionModelInfo | null;
  error: string | null;
  /** This operation is the newest selection for the id. */
  latest: boolean;
  /** Rust confirmed a switch and the answer is now this session's pair. */
  confirmed: boolean;
  /** The default written for future sessions, or `null` when none was written. */
  defaultSettings: AppSettings | null;
}

export interface SessionModelSelectionOptions {
  /**
   * The session had a live engine when the pick was made. Only then may effort
   * be re-applied; a stopped session stores the pair for its next open.
   */
  wasLive: boolean;
  /** Effort to re-apply after a live switch, captured with the target. */
  effort?: ThinkingLevel | null;
}

export interface SessionModelRefreshOptions {
  /**
   * Keep the already-confirmed pair on screen while the read is in flight. Only
   * a reload after a successful switch uses this: it is the same session's own
   * confirmation, not a fallback from anywhere.
   */
  keepInfo?: boolean;
}

/**
 * The seam this module needs, in the shape of the command wrappers. Tests supply
 * their own deterministic implementation; the app binds the real commands below.
 */
export interface SessionModelBridge {
  getModel(workspaceId: number, sessionId: number): Promise<SessionModelInfo>;
  setModel(
    workspaceId: number,
    sessionId: number,
    provider: string,
    model: string,
  ): Promise<SessionModelInfo>;
  getSettings(): Promise<AppSettings>;
  saveSettings(settings: AppSettings): Promise<AppSettings>;
  setThinkingLevel(
    workspaceId: number,
    sessionId: number,
    level: ThinkingLevel,
  ): Promise<ThinkingLevel>;
}

export interface SessionModelController {
  readonly entries: Map<string, SessionModelEntry>;
  entry(target: SessionModelTarget | null): SessionModelEntry | null;
  refresh(
    target: SessionModelTarget,
    options?: SessionModelRefreshOptions,
  ): Promise<SessionModelInfo | null>;
  select(
    target: SessionModelTarget,
    choice: SessionModelChoice,
    options: SessionModelSelectionOptions,
  ): Promise<SessionModelEvent>;
  clearError(target: SessionModelTarget): void;
  forget(sessionId: string): void;
}

/**
 * Builds one controller. The app keeps a single instance; tests build one per
 * scenario so no revision from a previous case can leak into the next.
 */
export function createSessionModelController(
  bridge: SessionModelBridge,
): SessionModelController {
  const entries = reactive(new Map<string, SessionModelEntry>());
  const loadVersions = new Map<string, number>();
  const mutations = new Map<string, number>();
  const selectionVersions = new Map<string, number>();
  const selectionQueues = new Map<string, Promise<void>>();
  let selectionSerial = 0;
  let latestDefaultSerial = 0;
  let settingsWrites: Promise<unknown> = Promise.resolve();

  function sameTarget(
    entry: SessionModelEntry,
    target: SessionModelTarget,
  ): boolean {
    return (
      entry.sessionId === target.sessionId &&
      entry.workspaceId === target.workspaceId
    );
  }

  function entry(target: SessionModelTarget | null): SessionModelEntry | null {
    if (target === null) return null;
    const found = entries.get(target.sessionId);
    return found !== undefined && sameTarget(found, target) ? found : null;
  }

  function ensureEntry(target: SessionModelTarget): SessionModelEntry {
    const found = entry(target);
    if (found !== null) return found;
    const previous = entries.get(target.sessionId);
    if (previous !== undefined) {
      // A reused id belongs to the target just seen; stale revisions of the
      // other workspace can no longer apply to it.
      loadVersions.delete(target.sessionId);
      mutations.delete(target.sessionId);
      selectionVersions.delete(target.sessionId);
      selectionQueues.delete(target.sessionId);
    }
    const created: SessionModelEntry = {
      workspaceId: target.workspaceId,
      sessionId: target.sessionId,
      status: "idle",
      info: null,
      error: null,
      saving: false,
    };
    entries.set(target.sessionId, created);
    return created;
  }

  function clearError(target: SessionModelTarget): void {
    const found = entry(target);
    if (found === null) return;
    found.error = null;
    if (found.status === "error") {
      found.status = found.info === null ? "idle" : "ready";
    }
  }

  function forget(sessionId: string): void {
    entries.delete(sessionId);
    loadVersions.delete(sessionId);
    mutations.delete(sessionId);
    selectionVersions.delete(sessionId);
    selectionQueues.delete(sessionId);
  }

  function refresh(
    target: SessionModelTarget,
    options: SessionModelRefreshOptions = {},
  ): Promise<SessionModelInfo | null> {
    const found = ensureEntry(target);
    const key = target.sessionId;
    const load = (loadVersions.get(key) ?? 0) + 1;
    loadVersions.set(key, load);
    const mutation = mutations.get(key) ?? 0;

    found.status = "loading";
    found.error = null;
    if (options.keepInfo !== true) found.info = null;

    const applies = (): boolean =>
      loadVersions.get(key) === load &&
      (mutations.get(key) ?? 0) === mutation;

    return bridge
      .getModel(target.workspaceId, Number(target.sessionId))
      .then((info) => {
        if (!applies()) return null;
        found.info = info;
        found.status = "ready";
        found.error = null;
        return info;
      })
      .catch((cause: unknown) => {
        if (!applies()) return null;
        found.error = commandErrorMessage(cause);
        // A failed reload keeps the pair Rust already confirmed; a failed first
        // read has nothing to keep and stays an error, never a settings guess.
        found.status = found.info === null ? "error" : "ready";
        return null;
      });
  }

  function persistDefault(
    info: SessionModelInfo,
    serial: number,
  ): Promise<AppSettings | null> {
    if (serial < latestDefaultSerial) return Promise.resolve(null);
    latestDefaultSerial = serial;

    const write = async (): Promise<AppSettings | null> => {
      // A newer confirmed switch may have arrived while this one waited.
      if (serial < latestDefaultSerial) return null;
      const current = await bridge.getSettings();
      if (serial < latestDefaultSerial) return null;
      return bridge.saveSettings({
        ...current,
        // The effective pair, not the words sent: an alias is stored resolved.
        provider: info.provider,
        model: info.id,
      });
    };

    const queued = settingsWrites.then(write, write);
    settingsWrites = queued.then(
      () => undefined,
      () => undefined,
    );
    return queued;
  }

  function select(
    target: SessionModelTarget,
    choice: SessionModelChoice,
    options: SessionModelSelectionOptions,
  ): Promise<SessionModelEvent> {
    const key = target.sessionId;
    const found = ensureEntry(target);

    // The composer already refuses this, but the rule belongs with the state:
    // choosing the pair the session really has writes nothing — unless another
    // pick is in flight, which this choice must supersede instead of ignoring.
    if (
      !found.saving &&
      found.info !== null &&
      found.info.provider === choice.provider &&
      found.info.id === choice.model
    ) {
      return Promise.resolve({
        target,
        info: found.info,
        error: null,
        latest: true,
        confirmed: false,
        defaultSettings: null,
      });
    }

    const version = (selectionVersions.get(key) ?? 0) + 1;
    selectionVersions.set(key, version);
    const serial = ++selectionSerial;
    found.saving = true;
    found.error = null;

    const run = async (): Promise<SessionModelEvent> => {
      try {
        const info = await bridge.setModel(
          target.workspaceId,
          Number(target.sessionId),
          choice.provider,
          choice.model,
        );
        // A newer pick for this id is waiting: its response will be the one the
        // human sees, and this success must not write the global default.
        if (selectionVersions.get(key) !== version) {
          return {
            target,
            info: null,
            error: null,
            latest: false,
            confirmed: false,
            defaultSettings: null,
          };
        }

        mutations.set(key, (mutations.get(key) ?? 0) + 1);
        found.info = info;
        found.status = "ready";
        found.error = null;
        found.saving = false;

        let defaultSettings: AppSettings | null = null;
        let error: string | null = null;
        try {
          defaultSettings = await persistDefault(info, serial);
        } catch (cause) {
          error = commandErrorMessage(cause);
          if (selectionVersions.get(key) === version) found.error = error;
        }

        // Effort follows a LIVE model only. A stopped session has nothing to
        // switch and must not turn a stored pair into a live apply; pi re-clamps
        // the level on its own and reports it as `thinking_level_changed`.
        if (options.wasLive && options.effort !== null && options.effort !== undefined) {
          try {
            await bridge.setThinkingLevel(
              target.workspaceId,
              Number(target.sessionId),
              options.effort,
            );
          } catch (cause) {
            error = commandErrorMessage(cause);
            if (selectionVersions.get(key) === version) found.error = error;
          }
        }

        return {
          target,
          info,
          error,
          latest: true,
          confirmed: true,
          defaultSettings,
        };
      } catch (cause) {
        if (selectionVersions.get(key) !== version) {
          // A failure belongs to the pick that caused it. The newer target keeps
          // its own state and its own error slot untouched.
          return {
            target,
            info: null,
            error: null,
            latest: false,
            confirmed: false,
            defaultSettings: null,
          };
        }
        const message = commandErrorMessage(cause);
        found.saving = false;
        found.error = message;
        if (found.info === null) found.status = "error";
        return {
          target,
          info: null,
          error: message,
          latest: true,
          confirmed: false,
          defaultSettings: null,
        };
      }
    };

    const previous = selectionQueues.get(key) ?? Promise.resolve();
    const operation = previous.then(run, run);
    // Keep the queue settled even when this operation fails: the next pick for
    // the same id must still run.
    selectionQueues.set(
      key,
      operation.then(
        () => undefined,
        () => undefined,
      ),
    );
    return operation;
  }

  return {
    entries,
    entry,
    refresh,
    select,
    clearError,
    forget,
  };
}

/**
 * The one controller the chat panel uses. The bridge is the contracts seam, so
 * no view imports Tauri directly and the Node tests can replace it wholesale.
 */
export const sessionModelStore = createSessionModelController({
  getModel: getSessionModel,
  setModel: setSessionModel,
  getSettings,
  saveSettings,
  setThinkingLevel: setSessionThinkingLevel,
});
