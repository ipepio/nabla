import type { Ref } from "vue";
import { computed, onUnmounted, ref, watch } from "vue";
import { formatElapsed } from "@/components/chat/session-metrics";
import type { SessionDto } from "@/contracts/types";
import { sendAppNotification } from "@/lib/notifications";
import { t } from "@/lib/i18n";
import { type SessionBuffer, type ToolEntry } from "@/lib/session-store";
import { setShowToolDetails, showToolDetails } from "@/lib/preferences";
import { isSubagentActive, subagentChildrenOf } from "@/lib/subagent-store";

export function useTurnActivity(
  currentSession: Readonly<Ref<SessionDto | null>>,
  buffer: Readonly<Ref<SessionBuffer | null>>,
  tools: Readonly<Ref<ToolEntry[]>>,
  liveText: Readonly<Ref<string>>,
  liveReasoning: Readonly<Ref<string>>,
  agentWorking: Readonly<Ref<boolean>>,
  workspaceName: Readonly<Ref<string>>,
) {
  const turnStartedAt = ref<number | null>(null);
  const turnElapsedSecs = ref(0);
  let elapsedTimer: number | null = null;
  const turnElapsedLabel = computed<string | null>(() =>
    turnStartedAt.value !== null ? formatElapsed(turnElapsedSecs.value) : null,
  );

  const currentTurnTools = computed<ToolEntry[]>(() => {
    const turnId = buffer.value?.turnId ?? null;
    if (turnId === null) return tools.value;
    return tools.value.filter((entry) => entry.turnId === turnId);
  });

  const runningTurnTools = computed<ToolEntry[]>(() =>
    currentTurnTools.value.filter((entry) => entry.state === "running"),
  );

  const lastCompletedTurnTool = computed<ToolEntry | null>(() => {
    for (let i = currentTurnTools.value.length - 1; i >= 0; i -= 1) {
      const entry = currentTurnTools.value[i];
      if (entry && entry.state !== "running") return entry;
    }
    return null;
  });

  const activeSubagentList = computed(() =>
    subagentChildrenOf(currentSession.value?.sessionId ?? null)
      .filter((c) => isSubagentActive(c.status))
      .map((c) => ({
        name: c.name,
        agent: c.agent,
        status: c.status,
      })),
  );

  function handleToggleLiveDetails(): void {
    void setShowToolDetails(!showToolDetails.value);
  }

  /**
   * Human-readable description of what the agent is doing right now, rendered
   * directly at the bottom of the transcript so the user never stares at static
   * text wondering whether the session is alive.
   */
  const liveActivityLabel = computed<string>(() => {
    if (buffer.value?.compacting) return t("chat.activity.compacting");
    if (activeSubagentList.value.length > 0) {
      const names = activeSubagentList.value
        .map((c) => c.agent.trim() || c.name)
        .join(", ");
      return t("chat.activity.subagent", { names });
    }
    const activeTool = runningTurnTools.value[runningTurnTools.value.length - 1];
    if (activeTool !== undefined) {
      const cleanName = activeTool.toolName.replace(/^mcp__[^_]+__/, "");
      return t("chat.activity.tool", { tool: cleanName });
    }
    if (liveReasoning.value !== "" && liveText.value === "") {
      return t("chat.activity.thinking");
    }
    if (liveText.value !== "") {
      return t("chat.activity.writing");
    }
    return t("chat.activity.waitingModel");
  });

  let lastWorkingSessionId: string | null = null;
  watch(
    [agentWorking, () => currentSession.value?.sessionId ?? null] as const,
    ([working, sid], [wasWorking, prevSid]) => {
      const sameSession = sid !== null && sid === prevSid && sid === lastWorkingSessionId;
      if (working) {
        if (!sameSession || turnStartedAt.value === null) {
          turnStartedAt.value = Date.now();
          turnElapsedSecs.value = 0;
        }
        lastWorkingSessionId = sid;
        if (elapsedTimer === null) {
          elapsedTimer = window.setInterval(() => {
            if (turnStartedAt.value !== null) {
              turnElapsedSecs.value = Math.floor(
                (Date.now() - turnStartedAt.value) / 1000,
              );
            }
          }, 1000);
        }
      } else {
        turnStartedAt.value = null;
        if (elapsedTimer !== null) {
          window.clearInterval(elapsedTimer);
          elapsedTimer = null;
        }
        // Only fire the completion notification when the SAME session transitions
        // working -> idle (never when switching from a busy session to an idle one).
        if (wasWorking && sameSession) {
          void sendAppNotification(
            "turnFinish",
            t("notify.turnFinished.title"),
            t("notify.turnFinished.body", { workspace: workspaceName.value }),
          );
        }
        lastWorkingSessionId = null;
      }
    },
  );

  onUnmounted(() => {
    if (elapsedTimer !== null) window.clearInterval(elapsedTimer);
  });

  return {
    turnElapsedLabel,
    runningTurnTools,
    lastCompletedTurnTool,
    activeSubagentList,
    handleToggleLiveDetails,
    liveActivityLabel,
  };
}
