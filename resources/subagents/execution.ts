import type { AgentSessionEvent } from "@earendil-works/pi-coding-agent";
import { DefaultResourceLoader, SessionManager, createAgentSession, getAgentDir } from "@earendil-works/pi-coding-agent";
import { randomUUID } from "node:crypto";
import { existsSync, unlinkSync } from "node:fs";
import { basename, join } from "node:path";
import { type Child, type ChildResult, type SpawnRequest, type ParentRef } from "./types.ts";
import { OWN_TOOLS } from "./profiles.ts";
import { dataDir, childSessionDir, nowIso } from "./manifest.ts";

/**
 * The last assistant text of a finished child: what `run_agent` answers with.
 * Empty when the child never produced one, which the caller says out loud instead
 * of returning an empty result the model would read as success.
 */
function finalText(session: {
  messages: readonly unknown[];
}): { text: string; failed: boolean; reason?: string } {
  for (let index = session.messages.length - 1; index >= 0; index -= 1) {
    const message = session.messages[index] as {
      role?: string;
      content?: unknown;
      stopReason?: string;
      errorMessage?: string;
    };
    if (message?.role !== "assistant") continue;
    const failed = message.stopReason === "error";
    const parts: string[] = [];
    if (typeof message.content === "string") parts.push(message.content);
    else if (Array.isArray(message.content)) {
      for (const part of message.content) {
        const piece = part as { type?: string; text?: unknown };
        if (piece?.type === "text" && typeof piece.text === "string") {
          parts.push(piece.text);
        }
      }
    }
    const text = parts.join("\n").trim();
    if (failed) {
      return {
        text,
        failed: true,
        reason:
          message.errorMessage ??
          "the child's last response ended with an error and no message",
      };
    }
    // A response with no text (only tool calls) is not the child's answer: keep
    // walking back until an assistant turn actually said something.
    if (text !== "") return { text, failed: false };
  }
  return { text: "", failed: false };
}

/**
 * The one spawn path (S5): an already-validated request becomes a child with its
 * own JSONL, its own name and its own tool list, and the promise settles when
 * that child settles.
 *
 * It never throws — every ending, including a session that cannot even be built,
 * comes back as a `ChildResult` — which is what lets a batch keep the other
 * children's work when one of them fails.
 */
export async function spawnChild(request: SpawnRequest, children: Child[], publish: (parent: ParentRef) => void): Promise<ChildResult> {
  const { ctx, parent, definition, name } = request;
  const sessionDir = childSessionDir(ctx.cwd);
  const sessionPath = join(sessionDir, `${randomUUID()}.jsonl`);
  const child: Child = {
    name,
    agent: definition.name,
    sessionPath,
    status: "queued",
    startedAt: null,
    endedAt: null,
  };
  // Registered and published before the first await, so `agent_status`, the cap
  // checks and every child of a batch see each other at once.
  children.push(child);
  publish(parent);

  let session: Child["session"];
  try {
    const created = await openChild(request, sessionPath, sessionDir);
    session = created.session;
    child.session = session;
    child.status = "running";
    child.startedAt = nowIso();
    publish(parent);

    const cancelledByHost = await promptChild(request, child, session);
    if (cancelledByHost) {
      child.status = "failed";
      child.endedAt = nowIso();
      publish(parent);
      return {
        child,
        status: "failed",
        failure: "run",
        text: "",
        reason: "Cancelled by user",
      };
    }

    const outcome = finalText(session);
    child.status = outcome.failed ? "failed" : "done";
    child.endedAt = nowIso();
    publish(parent);

    if (outcome.failed) {
      return {
        child,
        status: "failed",
        failure: "run",
        text: outcome.text,
        reason: outcome.reason,
      };
    }
    // A child that finished without saying anything has nothing to report, so
    // both callers word it as a failure instead of an empty success. The
    // manifest is deliberately not rewritten here: it recorded `done` when the
    // child settled, exactly as it did before the batch tool existed, and
    // changing that is not this task's decision to make.
    if (outcome.text === "") {
      child.status = "failed";
      return { child, status: "failed", failure: "empty", text: "" };
    }
    return { child, status: "done", text: outcome.text };
  } catch (err) {
    // A failure to even build the child is the child's failure, reported as
    // one: the model must not read a spawn error as "the task is done".
    child.status = "failed";
    child.endedAt = nowIso();
    publish(parent);
    const detail = err instanceof Error ? err.message : String(err);
    return { child, status: "failed", failure: "spawn", text: "", reason: detail };
  } finally {
    // Dispose only when the run is over: while it is captured by an awaited
    // `prompt`, `child.session` must stay addressable for agent_cancel.
    if (child.status !== "running" && child.status !== "queued") {
      try {
        child.session?.dispose();
      } catch {
        // Disposal is bookkeeping: a child that already settled stays settled.
      }
      child.session = undefined;
    }
  }
}

async function openChild(request: SpawnRequest, sessionPath: string, sessionDir: string) {
  const { ctx, definition, model, allowlist } = request;
  // H1.3: the child's JSONL is ours to place, so the host can index it
  // before the child has written a single line.
  const sessionManager = SessionManager.open(sessionPath, sessionDir, ctx.cwd);
  // H1.4 + S4: a clean child whose system prompt is exactly the profile's
  // `instructions`. No extension of the parent's is inherited (a gate that
  // runs in the parent cannot run here — H1.1), no skill or template
  // surprises the profile's author.
  const resourceLoader = new DefaultResourceLoader({
    cwd: ctx.cwd,
    agentDir: getAgentDir(),
    noExtensions: true,
    noSkills: true,
    noPromptTemplates: true,
    noThemes: true,
    noContextFiles: true,
    systemPrompt:
      definition.instructions === "" ? undefined : definition.instructions,
  });
  await resourceLoader.reload();
  return createAgentSession({
    cwd: ctx.cwd,
    model,
    thinkingLevel: definition.effort
      ? (definition.effort.toLowerCase() as
          | "off"
          | "minimal"
          | "low"
          | "medium"
          | "high"
          | "xhigh"
          | "max")
      : undefined,
    // H1.2: a tool that is not listed does not exist for the child. Our own
    // five are stripped from the list AND denied, so a profile that names
    // `run_agent` or `run_agents` cannot recurse (S5).
    // S6 of `agent-profiles.md`: `model` is the resolved profile/default one,
    // and `undefined` means "this session's model".
    tools: allowlist,
    excludeTools: ["mcp__*", ...OWN_TOOLS],
    resourceLoader,
    sessionManager,
  });
}

async function promptChild(request: SpawnRequest, child: Child, session: NonNullable<Child["session"]>) {
  const { task, signal, onTool } = request;
  const { sessionPath } = child;
  // Brief progress, the shape Nabla's tool card already renders: the last
  // tool the child used, without copying its conversation anywhere. The
  // caller decides the words; this path only throttles them.
  let lastUpdate = 0;
  const unsubscribe = session.subscribe((event: AgentSessionEvent) => {
    if (event.type !== "tool_execution_start") return;
    if (!onTool) return;
    const at = Date.now();
    if (at - lastUpdate < 250) return;
    lastUpdate = at;
    onTool(child, event.toolName);
  });

  // The parent's tool call being aborted (the human pressed stop) must stop
  // the child too: an orphan child in-process would keep burning tokens. A
  // batch passes the same signal to every child, so one abort ends them all.
  const onAbort = () => {
    void session?.abort().catch(() => undefined);
  };
  signal?.addEventListener("abort", onAbort, { once: true });

  // Individual host-initiated cancellation (`cancel_subagent` command):
  // Nabla writes `<data_dir>/subagents/cancel/<stem>.cancel` so the user
  // can stop one specific child without aborting the parent or siblings.
  const cancelStem = basename(sessionPath, ".jsonl").replace(/[^a-zA-Z0-9_-]/g, "");
  const cancelDir = dataDir();
  const cancelPath =
    cancelDir && cancelStem !== ""
      ? join(cancelDir, "subagents", "cancel", `${cancelStem}.cancel`)
      : null;
  let cancelledByHost = false;
  const checkHostCancel = (): boolean => {
    if (!cancelPath || cancelledByHost) return cancelledByHost;
    if (!existsSync(cancelPath)) return false;
    cancelledByHost = true;
    try {
      unlinkSync(cancelPath);
    } catch {
      // best-effort cleanup
    }
    void session?.abort().catch(() => undefined);
    return true;
  };
  const cancelPoll =
    cancelPath !== null ? setInterval(() => void checkHostCancel(), 400) : null;

  try {
    if (!checkHostCancel()) {
      // `expandPromptTemplates: false`: the task is data, never a command or
      // a template — a child must not be steerable by what the parent writes.
      await session.prompt(task, { expandPromptTemplates: false });
    }
  } finally {
    if (cancelPoll !== null) clearInterval(cancelPoll);
    signal?.removeEventListener("abort", onAbort);
    unsubscribe();
  }

  return cancelledByHost;
}
