import type { Ref } from "vue";
import { computed } from "vue";
import { t } from "@/lib/i18n";
import { sessionModelStore, type SessionModelTarget } from "@/lib/session-model";
import { type SessionBuffer } from "@/lib/session-store";

export function useChatStatus(
  buffer: Readonly<Ref<SessionBuffer | null>>,
  panelError: Ref<string | null>,
  currentModelTarget: Readonly<Ref<SessionModelTarget | null>>,
  currentModelEntry: Readonly<Ref<{ error: string | null } | null>>,
) {
  interface StatusAlert {
    type: "info" | "success" | "warning" | "error";
    text: string;
  }

  /**
   * The dismissible failure card. Command failures come from this panel; a
   * session-level error comes from its buffer, except while the process crashed —
   * the status alert below already names the stderr tail there.
   */
  const errorText = computed<string | null>(() => {
    if (panelError.value !== null) return panelError.value;
    // A session's model failure belongs to that id and is read only while it is
    // the session on screen, so A's error can never appear over B.
    const modelError = currentModelEntry.value?.error ?? null;
    if (modelError !== null) return modelError;
    const current = buffer.value;
    if (current === null || current.status === "crashed") return null;
    return current.error;
  });

  /** Dismisses whichever failure is on screen, panel-owned or session-owned. */
  function dismissError() {
    if (panelError.value !== null) {
      panelError.value = null;
      return;
    }
    const target = currentModelTarget.value;
    if (target !== null && sessionModelStore.entry(target)?.error != null) {
      sessionModelStore.clearError(target);
      return;
    }
    if (buffer.value !== null) buffer.value.error = null;
  }

  /** Human-readable lifecycle state, the same five states the runtime models. */
  const statusAlert = computed<StatusAlert | null>(() => {
    const current = buffer.value?.status ?? null;
    if (current === null) return null;
    const exit = buffer.value?.exitCode ?? null;
    const runtimeError = buffer.value?.error ?? null;
    switch (current) {
      case "spawning":
        return { type: "info", text: t("chat.status.spawning") };
      case "ready":
        return { type: "success", text: t("chat.status.ready") };
      case "running":
        return { type: "info", text: t("chat.status.working") };
      case "stopped":
        return {
          type: "info",
          text:
            exit === null
              ? t("chat.status.stopped")
              : t("chat.status.stoppedExit", { code: exit }),
        };
      case "crashed":
        return {
          type: "error",
          text:
            runtimeError === null || runtimeError === ""
              ? t("chat.status.crashed")
              : t("chat.status.crashedError", { error: runtimeError }),
        };
    }
  });

  /** Semantic tone for the status alert; success/warning are the new tokens (S4). */
  function statusAlertClass(type: StatusAlert["type"]): string {
    switch (type) {
      case "success":
        return "text-success";
      case "warning":
        return "text-warning";
      default:
        return "";
    }
  }

  /**
   * Local clock as `HH:MM`. Buffer timestamps are pi's own string (or the ISO
   * stamp the store writes for a local turn); an unparseable one renders nothing
   * rather than "Invalid Date".
   */
  function timeLabel(at: string | null): string {
    if (at === null || at === "") return "";
    const then = new Date(at);
    if (Number.isNaN(then.getTime())) return "";
    const hours = String(then.getHours()).padStart(2, "0");
    const minutes = String(then.getMinutes()).padStart(2, "0");
    return `${hours}:${minutes}`;
  }

  return {
    errorText,
    dismissError,
    statusAlert,
    statusAlertClass,
    timeLabel,
  };
}
