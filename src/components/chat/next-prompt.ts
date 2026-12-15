import { ref, watch } from "vue";

// Only finished turns enter this cache. No draft text is accepted.
export function createNextPromptCache(request: (workspace: number, session: number, user: string, answer: string) => Promise<string | null>) {
  const pending = new Map<string, Promise<string | null>>();
  return {
    clear: () => pending.clear(),
    forget: (key: string) => pending.delete(key),
    get(key: string, workspace: number, session: number, user: string, answer: string) {
      const existing = pending.get(key);
      if (existing) return existing;
      const result = request(workspace, session, user.slice(0, 4000).replace(/[\uD800-\uDBFF]$/, ""),
        answer.slice(-6000).replace(/^[\uDC00-\uDFFF]/, ""))
        .then(value => value?.trim() || null).catch(() => null);
      pending.set(key, result);
      if (pending.size > 64) pending.delete(pending.keys().next().value!);
      return result;
    },
  };
}

interface Exchange {
  key: string;
  workspace: number;
  session: number;
  user: string;
  answer: string;
}

/** A draft only gates display and scheduling. Typing cannot start a request.
 * Returning to an empty field reuses the result, or schedules a skipped turn. */
export function useNextPrompt(
  request: Parameters<typeof createNextPromptCache>[0],
  enabled: () => boolean,
  exchange: () => Exchange | null,
  empty: () => boolean,
  delay = 500,
) {
  const cache = createNextPromptCache(request);
  const text = ref("");
  const state = ref<"idle" | "pending" | "failed">("idle");
  const attempt = ref(0);
  watch([enabled, () => enabled() ? exchange()?.key : undefined, empty, attempt] as const,
    ([on, key, blank], _, cleanup) => {
      text.value = "";
      state.value = "idle";
      if (!on) return cache.clear();
      if (!key || !blank) return;
      const turn = exchange();
      if (!turn) return;
      let stale = false;
      const timer = setTimeout(async () => {
        state.value = "pending";
        const result = await cache.get(key, turn.workspace, turn.session, turn.user, turn.answer);
        if (stale) return;
        text.value = result ?? "";
        state.value = result ? "idle" : "failed";
      }, delay);
      cleanup(() => { stale = true; clearTimeout(timer); });
    }, { immediate: true });
  function retry() {
    if (!enabled() || !empty() || state.value !== "failed") return;
    const turn = exchange();
    if (!turn) return;
    cache.forget(turn.key);
    attempt.value++;
  }
  return { text, state, retry };
}
