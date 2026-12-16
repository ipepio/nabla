import type { Ref } from "vue";
import { computed, ref, watch } from "vue";
import { sessionContext } from "@/contracts/commands";
import type { SessionContext } from "@/contracts/types";
import { contextUsageRatio, estimateContextTokens, formatCompactTokens } from "@/components/chat/session-metrics";
import type { SessionDto } from "@/contracts/types";
import { providerModels } from "@/lib/provider-models";
import { type SessionBuffer } from "@/lib/session-store";

export function useChatContext(
  currentSession: Readonly<Ref<SessionDto | null>>,
  buffer: Readonly<Ref<SessionBuffer | null>>,
  transcript: Readonly<Ref<SessionBuffer["transcript"]>>,
  liveText: Readonly<Ref<string>>,
  activeModelPair: Readonly<Ref<string>>,
  modelId: Readonly<Ref<string>>,
  providerId: Readonly<Ref<string>>,
  modelSaving: Readonly<Ref<boolean>>,
) {
  /** The effective pair's window; a pair no catalogue row carries has none. */
  const selectedModelContextWindow = computed<number | null>(() => {
    const provider = providerModels.value.find(
      (entry) => entry.provider === providerId.value,
    );
    const model = provider?.models.find((entry) => entry.id === modelId.value);
    return model?.contextWindow ?? null;
  });

  // Sample only at idle boundaries, including a confirmed model switch. Invalidate
  // old reads before a session change or new turn can paint a stale projection.
  const projection = ref<SessionContext | null>(null);
  let projectionKey = "";
  watch(
    [() => currentSession.value?.sessionId, activeModelPair, () => buffer.value?.status,
      () => buffer.value?.busy,
      () => buffer.value && "compacting" in buffer.value && buffer.value.compacting, modelSaving],
    ([id, pair, status, busy, compacting, saving], _, cleanup) => {
      const key = `${id}:${pair}`;
      if (projectionKey !== key || status === "stopped" || status === "crashed") {
        projection.value = null;
        projectionKey = key;
      }
      const session = currentSession.value;
      if (!session || !id || busy || compacting || saving || pair.startsWith("acp:") ||
          (status !== "ready" && status !== "running")) return;
      let current = true;
      cleanup(() => { current = false; });
      void sessionContext(session.workspaceId, Number(id)).then((stats) => {
        if (current) projection.value = stats;
      }).catch(() => { if (current) projection.value = null; });
    },
    { immediate: true },
  );

  const committedChars = computed(() =>
    transcript.value.reduce((sum, message) => sum + message.text.length, 0),
  );
  const estimatedContextTokens = computed(() =>
    projection.value ? projection.value.tokens : estimateContextTokens(committedChars.value, liveText.value),
  );

  const contextRatio = computed(() =>
    contextUsageRatio(
      estimatedContextTokens.value ?? 0,
      projection.value?.contextWindow ?? selectedModelContextWindow.value,
    ),
  );

  const contextLabel = computed<string | null>(() => {
    if (transcript.value.length === 0 && liveText.value === "") return null;
    const tokens = estimatedContextTokens.value;
    const used = tokens === null ? "—" : `${projection.value ? "" : "~"}${formatCompactTokens(tokens)}`;
    const limit = projection.value?.contextWindow ?? selectedModelContextWindow.value;
    return limit ? `${used} / ${formatCompactTokens(limit)}` : `${used} tok`;
  });

  const contextHigh = computed(
    () => contextRatio.value !== null && contextRatio.value >= 0.75,
  );

  return {
    contextLabel,
    contextHigh,
  };
}
