import type { ChildResult } from "./types.ts";
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { Type } from "typebox";
import { MAX_CHILDREN, loadProfiles, describeProfiles, noProfilesText, prepareDelegation } from "./profiles.ts";
import { parentRefOf } from "./manifest.ts";
import { type Registry } from "./registry.ts";

export function registerSingle(pi: ExtensionAPI, registry: Registry) {
  const { rememberParent, running, describe, uniqueName, manifestNote, launch } = registry;
  pi.registerTool({
    name: "run_agent",
    label: "Run Agent",
    description:
      "Delegate one task to a specialized agent profile and wait for its answer. " +
      "Profiles are configured by the person in Nabla's Settings → Subagents " +
      "(name, description, tools, optional model and effort, instructions); only " +
      "the enabled ones exist, and when the person configured none, five built-in " +
      "ones do (explorer, researcher, worker, judge, judge-2). The child runs as a " +
      "separate pi session in this " +
      "same process, with only the tools its profile lists and the human's " +
      "permission mode allows, and writes its own session file, so the human can " +
      "watch it in Nabla's sidebar. This tool BLOCKS until the child finishes, " +
      "then returns the child's final message. The child cannot delegate further " +
      "and cannot ask the human anything: what it needs must be in `task`. At " +
      "most 4 children may run at once. For several independent tasks at the " +
      "same time, prefer run_agents: it launches up to 4 children in parallel " +
      "and waits for all of them in one call.",
    promptSnippet: "Delegate one task to a configured agent profile and wait for it",
    promptGuidelines: [
      "run_agent blocks until the child answers: give it one self-contained task, not a conversation.",
      "run_agent children cannot ask the human anything — put every decision they need in the task.",
    ],
    parameters: Type.Object({
      agent: Type.String({
        description:
          "The agent profile to run, by its name as configured in Settings → Subagents (e.g. `explorer`).",
      }),
      task: Type.String({
        description:
          "The whole task for the child: what to do, where, and what to answer with. It cannot ask follow-up questions.",
      }),
      name: Type.Optional(
        Type.String({
          description:
            "A name for this run, used by agent_status, agent_cancel and agent_send_message. Defaults to the profile name, suffixed when taken.",
        }),
      ),
    }),
    async execute(_toolCallId, params, signal, onUpdate, ctx) {
      const parent = parentRefOf(ctx);
      rememberParent(parent);
      // S1/S3: the profile store is Nabla's file, read fresh, and only its
      // enabled profiles count.
      const store = loadProfiles(ctx);
      if (store.profiles.length === 0) {
        return {
          content: [{ type: "text" as const, text: noProfilesText() }],
          details: { agent: params.agent, sessionPath: null, status: "failed" },
        };
      }
      const wanted = String(params.agent ?? "").trim().toLowerCase();
      const definition = store.profiles.find(
        (entry) => entry.name.toLowerCase() === wanted,
      );
      if (!definition) {
        return {
          content: [
            {
              type: "text" as const,
              text:
                `No agent profile named \`${params.agent}\`. Enabled profiles: ` +
                `${describeProfiles(store.profiles)}.`,
            },
          ],
          details: { agent: params.agent, sessionPath: null, status: "failed" },
        };
      }

      // S5: the cap is checked before anything is created, and synchronously, so
      // four parallel calls in one assistant message cannot overshoot it.
      if (running().length >= MAX_CHILDREN) {
        return {
          content: [
            {
              type: "text" as const,
              text:
                `This session already has ${MAX_CHILDREN} children running ` +
                `(${running().map(describe).join("; ")}). Wait for one to finish, ` +
                `or cancel one with agent_cancel before starting another.`,
            },
          ],
          details: { agent: definition.name, sessionPath: null, status: "failed" },
        };
      }

      const ready = prepareDelegation(ctx, store, definition);
      if ("refusal" in ready) {
        return {
          content: [{ type: "text" as const, text: ready.refusal }],
          details: { agent: definition.name, sessionPath: null, status: "failed" },
        };
      }

      const name = params.name ? uniqueName(params.name) : uniqueName(definition.name);
      // One child, awaited: the shared spawn path is the same one a batch uses,
      // so this tool's answer is unchanged while the path is not duplicated.
      const result = await launch({
        ctx,
        parent,
        definition,
        model: ready.model,
        allowlist: ready.allowlist,
        name,
        task: String(params.task ?? ""),
        signal,
        onTool: (child, lastTool) => {
          onUpdate?.({
            content: [
              { type: "text" as const, text: `${name} is running (last tool: ${lastTool})` },
            ],
            details: {
              agent: definition.name,
              name,
              sessionPath: child.sessionPath,
              status: "running",
              lastTool,
            },
          });
        },
      });
      return reportSingle(result, manifestNote);
    },
  });
}

function reportSingle(result: ChildResult, manifestNote: () => string) {
  const { name, agent } = result.child;
  const { child } = result;

  if (result.failure === "run") {
    return {
      content: [
        {
          type: "text" as const,
          text:
            `${name} (${agent}) failed: ${result.reason}. Its ` +
            `session file is ${child.sessionPath}${result.text ? `, and its last ` +
              `words were:\n\n${result.text}` : ""}.${manifestNote()}`,
        },
      ],
      details: {
        agent: agent,
        name,
        sessionPath: child.sessionPath,
        status: child.status,
        error: result.reason,
      },
    };
  }
  if (result.failure === "spawn") {
    return {
      content: [
        {
          type: "text" as const,
          text:
            `${name} (${agent}) could not run: ${result.reason}. Its ` +
            `session file is ${child.sessionPath}.${manifestNote()}`,
        },
      ],
      details: {
        agent: agent,
        name,
        sessionPath: child.sessionPath,
        status: child.status,
        error: result.reason,
      },
    };
  }
  if (result.failure === "empty") {
    return {
      content: [
        {
          type: "text" as const,
          text:
            `${name} (${agent}) finished without a final message, ` +
            `so there is nothing to report. Its session file is ` +
            `${child.sessionPath}; read it to see what it did.${manifestNote()}`,
        },
      ],
      details: {
        agent: agent,
        name,
        sessionPath: child.sessionPath,
        status: child.status,
      },
    };
  }
  return {
    content: [
      {
        type: "text" as const,
        text: `${result.text}${manifestNote()}`,
      },
    ],
    details: {
      agent: agent,
      name,
      sessionPath: child.sessionPath,
      status: child.status,
    },
  };
}
