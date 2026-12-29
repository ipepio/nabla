import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { Type } from "typebox";
import { type Child } from "./types.ts";
import { loadProfiles, describeProfiles, noProfilesText } from "./profiles.ts";
import { parentRefOf, nowIso } from "./manifest.ts";
import { type Registry } from "./registry.ts";

/** One child as a payload: what the tools' `details` carry. */
function summary(child: Child) {
  return {
    name: child.name,
    agent: child.agent,
    sessionPath: child.sessionPath,
    status: child.status,
    startedAt: child.startedAt,
    endedAt: child.endedAt,
  };
}

export function registerControls(pi: ExtensionAPI, registry: Registry) {
  const { rememberParent, children, describe, named, manifestNote, publish } = registry;
  pi.registerTool({
    name: "agent_status",
    label: "Agent Status",
    description:
      "List the children this session started: their name, the agent definition " +
      "they run, their state (queued, running, done, failed) and the pi session " +
      "file each one writes. The human can open that file in Nabla's sidebar; " +
      "this tool is how you know what is still running before starting or " +
      "cancelling anything.",
    promptSnippet: "List this session's subagents and their state",
    parameters: Type.Object({
      name: Type.Optional(
        Type.String({
          description: "One child by its name. Omit it to list them all.",
        }),
      ),
    }),
    async execute(_toolCallId, params, _signal, _onUpdate, ctx) {
      const parent = parentRefOf(ctx);
      rememberParent(parent);
      // S3: with nothing enabled there is no profile to list and no run to
      // describe, so the honest answer is the one that points at Settings.
      const store = loadProfiles(ctx);
      if (children.length === 0) {
        return {
          content: [
            {
              type: "text" as const,
              text:
                store.profiles.length === 0
                  ? noProfilesText()
                  : "This session has not started any subagent yet. Use run_agent " +
                    `with one of: ${describeProfiles(store.profiles)}.`,
            },
          ],
          details: { children: [] },
        };
      }
      const asked = params.name ? named(String(params.name)) : undefined;
      if (params.name && !asked) {
        return {
          content: [
            {
              type: "text" as const,
              text:
                `No child named \`${params.name}\` in this session. Current ` +
                `children: ${children.map((child) => child.name).join(", ")}.`,
            },
          ],
          details: { children: children.map(summary) },
        };
      }
      const shown = asked ? [asked] : children;
      return {
        content: [
          {
            type: "text" as const,
            text: shown.map(describe).join("\n") + manifestNote(),
          },
        ],
        details: { children: shown.map(summary) },
      };
    },
  });

  pi.registerTool({
    name: "agent_cancel",
    label: "Agent Cancel",
    description:
      "Stop a running subagent of this session. The child's run is aborted, it " +
      "counts as failed (it did not finish), and the tools it was using stop. Use " +
      "it when a child is going the wrong way; it cannot be resumed afterwards, so " +
      "start a new run_agent with a sharper task instead.",
    promptSnippet: "Stop a running subagent of this session",
    parameters: Type.Object({
      name: Type.String({
        description: "The child to stop, as agent_status reports it.",
      }),
    }),
    async execute(_toolCallId, params, _signal, _onUpdate, ctx) {
      const parent = parentRefOf(ctx);
      rememberParent(parent);
      const child = named(String(params.name ?? ""));
      if (!child) {
        return {
          content: [
            {
              type: "text" as const,
              text:
                `No child named \`${params.name}\` in this session. Current ` +
                `children: ${children.length === 0 ? "none" : children.map((entry) => entry.name).join(", ")}.`,
            },
          ],
          details: { name: params.name, status: "unknown" },
        };
      }
      if (child.status !== "running" && child.status !== "queued") {
        return {
          content: [
            {
              type: "text" as const,
              text:
                `${child.name} already finished with status \`${child.status}\`, so ` +
                `there was nothing to cancel. Its session file is ${child.sessionPath}.`,
            },
          ],
          details: {
            agent: child.agent,
            sessionPath: child.sessionPath,
            status: child.status,
          },
        };
      }
      // The status is stamped before the abort settles: a cancel is the human's
      // decision, and the host must not wait on a promise it cannot observe.
      child.status = "failed";
      child.endedAt = nowIso();
      publish(parent);
      try {
        await child.session?.abort();
      } catch {
        // An abort that throws means the run was already over; the status above
        // is still the honest answer.
      }
      return {
        content: [
          {
            type: "text" as const,
            text:
              `${child.name} was cancelled. Its partial session file is ` +
              `${child.sessionPath}.${manifestNote()}`,
          },
        ],
        details: {
          agent: child.agent,
          sessionPath: child.sessionPath,
          status: child.status,
        },
      };
    },
  });

  pi.registerTool({
    name: "agent_send_message",
    label: "Agent Send Message",
    description:
      "Send one more instruction to a child that is still running, without " +
      "restarting it. The message is delivered as steering after the child's " +
      "current tool calls finish, so the child keeps everything it has already " +
      "done. Use it to correct course or to add a detail you forgot; a child that " +
      "already finished cannot be steered — start a new run_agent instead.",
    promptSnippet: "Send one more instruction to a running subagent",
    parameters: Type.Object({
      name: Type.String({
        description: "The child to steer, as agent_status reports it.",
      }),
      message: Type.String({
        description:
          "The instruction to add. It reaches the child mid-run, after its current tool calls.",
      }),
    }),
    async execute(_toolCallId, params, _signal, _onUpdate, ctx) {
      const parent = parentRefOf(ctx);
      rememberParent(parent);
      const child = named(String(params.name ?? ""));
      if (!child) {
        return {
          content: [
            {
              type: "text" as const,
              text:
                `No child named \`${params.name}\` in this session. Current ` +
                `children: ${children.length === 0 ? "none" : children.map((entry) => entry.name).join(", ")}.`,
            },
          ],
          details: { name: params.name, status: "unknown" },
        };
      }
      if (child.status !== "running" || !child.session) {
        // Inventing a re-run here would silently start work the human never
        // approved, and the child's context is gone: say so and stop.
        return {
          content: [
            {
              type: "text" as const,
              text:
                `${child.name} is not running (status \`${child.status}\`), so it ` +
                `cannot be steered. Its session file is ${child.sessionPath}. Start ` +
                `a new run_agent if the work must continue.`,
            },
          ],
          details: {
            agent: child.agent,
            sessionPath: child.sessionPath,
            status: child.status,
          },
        };
      }
      try {
        await child.session.prompt(String(params.message ?? ""), {
          expandPromptTemplates: false,
          streamingBehavior: "steer",
        });
      } catch (err) {
        const detail = err instanceof Error ? err.message : String(err);
        return {
          content: [
            {
              type: "text" as const,
              text:
                `The message did not reach ${child.name} (${detail}). It may have ` +
                `finished between the status read and the delivery; check ` +
                `agent_status before sending it again.`,
            },
          ],
          details: {
            agent: child.agent,
            sessionPath: child.sessionPath,
            status: child.status,
            error: detail,
          },
        };
      }
      return {
        content: [
          {
            type: "text" as const,
            text:
              `The message was queued for ${child.name} and is delivered after its ` +
              `current tool calls finish. Its state is unchanged until then; ` +
              `agent_status still reports \`${child.status}\`.`,
          },
        ],
        details: {
          agent: child.agent,
          sessionPath: child.sessionPath,
          status: child.status,
        },
      };
    },
  });
}
