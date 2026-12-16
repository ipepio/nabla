// The panel survives navigation. A keystroke belongs to the key on screen at
// that instant, never to the session visible when a watcher or timer runs.
import { computed, onScopeDispose, ref, watch, type Ref } from "vue";

const DRAFT_SAVE_MS = 300;

/** Before the first send creates a session, the workspace owns the draft. */
export function draftKeyFor(sessionId: string, workspaceId: number): string;
export function draftKeyFor(sessionId: string | null, workspaceId: number | null): string | null;
export function draftKeyFor(sessionId: string | null, workspaceId: number | null): string | null {
  if (sessionId !== null) return `nabla.draft.${sessionId}`;
  return workspaceId === null ? null : `nabla.draft.new.${workspaceId}`;
}

export interface PromptDraft {
  text: Ref<string>;
  /** Read the current value, including any edits since submission. */
  textFor: (target: string) => string;
  /** Move a workspace draft to the session just created by its first send. */
  move: (from: string, to: string) => void;
  /** Restore a failed send without overwriting a newer draft. */
  restore: (target: string | null, value: string) => void;
  clear: (...alsoForget: Array<string | null>) => void;
  /** Remove stored keys without clearing another chat's editor. */
  forget: (...keys: Array<string | null>) => void;
}

export function usePromptDraft(
  key: () => string | null,
  saveMs: number = DRAFT_SAVE_MS,
): PromptDraft {
  // Retain only writes that storage refused (private window, full quota, etc.).
  const unsaved = new Map<string, string>();
  const visible = ref("");
  let timer: number | null = null;
  let pending: { key: string; value: string } | null = null;

  function read(target: string | null): string {
    if (target === null) return "";
    try {
      return unsaved.get(target) ?? window.localStorage.getItem(target) ?? "";
    } catch {
      return "";
    }
  }

  function persist(target: string, value: string): void {
    try {
      if (value === "") window.localStorage.removeItem(target);
      else window.localStorage.setItem(target, value);
      unsaved.delete(target);
    } catch {
      unsaved.set(target, value);
    }
  }

  function cancel(): void {
    if (timer !== null) window.clearTimeout(timer);
    timer = null;
    pending = null;
  }

  function flush(): void {
    if (pending !== null) persist(pending.key, pending.value);
    cancel();
  }

  const text = computed({
    get: () => visible.value,
    set(value: string) {
      visible.value = value;
      cancel();
      const target = key();
      if (target === null) return;
      if (value.trim() === "") {
        persist(target, "");
        return;
      }
      pending = { key: target, value };
      timer = window.setTimeout(flush, saveMs);
    },
  });

  // Restore even an empty draft. Assigning the inner ref bypasses the setter:
  // navigation is not an edit and must never schedule a write for the new key.
  watch(key, (target) => {
    flush();
    visible.value = read(target);
  }, { immediate: true, flush: "sync" });
  onScopeDispose(flush);

  function textFor(target: string): string {
    return target === key() ? visible.value : read(target);
  }

  function forget(...keys: Array<string | null>): void {
    for (const target of keys) {
      if (target === null) continue;
      if (pending?.key === target) cancel();
      persist(target, "");
    }
  }

  function restore(target: string | null, value: string): void {
    if (target === null || value === "") return;
    if (target === key()) {
      if (visible.value !== "") return;
      cancel();
      visible.value = value;
      persist(target, value);
      return;
    }
    if (read(target) !== "") return;
    persist(target, value);
  }

  function clear(...alsoForget: Array<string | null>): void {
    visible.value = "";
    forget(key(), ...alsoForget);
  }

  function move(from: string, to: string): void {
    if (from === to) return;
    const value = textFor(from);
    if (key() === from) clear();
    else forget(from);
    if (!value || textFor(to)) return;
    if (key() === to) text.value = value;
    else persist(to, value);
  }

  return { text, textFor, clear, forget, move, restore };
}
