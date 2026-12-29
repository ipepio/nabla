import type { ExtensionAPI, ExtensionContext } from "@earendil-works/pi-coding-agent";
import { Type } from "typebox";
import { type SessionModel, type AgentProfile, type ChildResult, type BatchEntry } from "./types.ts";
import { MAX_CHILDREN, loadProfiles, pickName, describeProfiles, noProfilesText, prepareDelegation } from "./profiles.ts";
import { parentRefOf } from "./manifest.ts";
import { type Registry } from "./registry.ts";

/**
 * S5 of `agent-profiles.md`: how many profiles ONE `run_agents` call launches.
 * Kept apart from `MAX_CHILDREN` on purpose — the session cap is what the human's
 * chat can sustain, this one is what a single call is allowed to ask for — even
 * though both are four today.
 */
const MAX_BATCH = 4;

/**
 * How much of a child's final answer a batch summary quotes. Enough for the
 * parent (and the human's card) to recognise what the child found, never the
 * whole file: the session path is always there for the rest.
 */
const EXCERPT_CHARS = 400;

/**
 * S5: the `agents` array as the model sent it, or the sentence that says what is
 * wrong with it. The boundaries live here and not in the schema on purpose: a
 * schema `maxItems` rejection carries pi's own wording, while a refusal can name
 * the entry the model has to fix.
 */
function readBatch(raw: unknown): { refusal: string } | { entries: BatchEntry[] } {
  if (!Array.isArray(raw)) {
    return {
      refusal:
        "`agents` must be an array of `{ agent, task }` entries, so nothing was " +
        `started. Pass between 1 and ${MAX_BATCH} of them.`,
    };
  }
  const entries: unknown[] = raw;
  if (entries.length === 0) {
    return {
      refusal:
        "`agents` was empty, so nothing was started. Pass between 1 and " +
        `${MAX_BATCH} \`{ agent, task }\` entries; for a single task, run_agent ` +
        "is enough.",
    };
  }
  if (entries.length > MAX_BATCH) {
    return {
      refusal:
        `\`agents\` has ${entries.length} entries, and at most ${MAX_BATCH} agents ` +
        `run at once, so nothing was started. Split them into two calls of at ` +
        `most ${MAX_BATCH}.`,
    };
  }
  const seen = new Map<string, number>();
  const batch: BatchEntry[] = [];
  for (let index = 0; index < entries.length; index += 1) {
    const position = index + 1;
    const entry = entries[index] as { agent?: unknown; task?: unknown } | null;
    if (typeof entry !== "object" || entry === null) {
      return {
        refusal:
          `Entry ${position} of \`agents\` is not a \`{ agent, task }\` object, so ` +
          `nothing was started.`,
      };
    }
    const agent = typeof entry.agent === "string" ? entry.agent.trim() : "";
    const task = typeof entry.task === "string" ? entry.task.trim() : "";
    if (agent === "") {
      return {
        refusal:
          `Entry ${position} of \`agents\` names no agent profile, so nothing was ` +
          `started. Every entry needs the profile to run and the task to give it.`,
      };
    }
    if (task === "") {
      return {
        refusal:
          `Entry ${position} of \`agents\` (\`${agent}\`) has an empty \`task\`, so ` +
          `nothing was started. A child cannot be asked what to do later: put the ` +
          `whole task in it.`,
      };
    }
    const previous = seen.get(agent.toLowerCase());
    if (previous !== undefined) {
      return {
        refusal:
          `Entries ${previous} and ${position} of \`agents\` both run \`${agent}\`, ` +
          `so nothing was started. Each entry of one batch must name a different ` +
          `profile: every child needs its own name for agent_status and ` +
          `agent_cancel. Run the same profile in a second call, where its name ` +
          `gets a suffix automatically.`,
      };
    }
    seen.set(agent.toLowerCase(), position);
    batch.push({ agent, task });
  }
  return { entries: batch };
}

/**
 * The first lines of a child's answer, ending in an ellipsis when there is more:
 * a batch summary recognises the work without copying three transcripts into the
 * parent's context.
 */
function excerpt(text: string): string {
  const clean = text.trim();
  if (clean.length <= EXCERPT_CHARS) return clean;
  return `${clean.slice(0, EXCERPT_CHARS).trimEnd()}…`;
}

export function registerBatch(pi: ExtensionAPI, registry: Registry) {
  const { rememberParent, manifestNote, launch } = registry;
  pi.registerTool({
    name: "run_agents",
    label: "Run Agents",
    description:
      "Delegate several tasks AT THE SAME TIME: up to 4 agent profiles, all " +
      "launched concurrently and awaited together, so two judges cost one wait " +
      "instead of two. Each entry names a profile the person enabled in Settings " +
      "→ Subagents, or one of the five built-ins that apply when they configured " +
      "none (explorer, researcher, worker, judge, judge-2). Each child is a " +
      "separate pi session in this same process " +
      "with its own profile, its own session file and its own name, using only the " +
      "tools its profile lists and the human's permission mode allows; the human " +
      "can watch each one in Nabla's sidebar. This tool returns ONE result once " +
      "every child has settled: each child's name, its state (done or failed), a " +
      "short excerpt of its answer, and the reason when it failed — a batch where " +
      "one child failed still carries the other children's work. Children cannot " +
      "delegate further and cannot ask the human anything: every decision they " +
      "need must be in their own `task`.",
    promptSnippet: "Run up to 4 agent profiles concurrently and wait for all of them",
    promptGuidelines: [
      "run_agents runs its children concurrently: use it instead of calling run_agent several times when the tasks are independent.",
      "Every entry of one batch must name a different profile, and every task must be self-contained: a child cannot ask the human anything.",
      "The answer summarises every child, including the failed ones: read the failure reasons before retrying anything.",
    ],
    parameters: Type.Object({
      agents: Type.Array(
        Type.Object({
          agent: Type.String({
            description:
              "The agent profile to run, by its name as configured in Settings → Subagents (e.g. `judge`). Different in every entry of one batch.",
          }),
          task: Type.String({
            description:
              "The whole task for that child: what to do, where, and what to answer with. It cannot ask follow-up questions.",
          }),
        }),
        {
          description:
            "1 to 4 agents to run at the same time. Each entry needs its own profile and its own self-contained task.",
        },
      ),
    }),
    async execute(_toolCallId, params, signal, onUpdate, ctx) {
      const parent = parentRefOf(ctx);
      rememberParent(parent);

      const planned = planBatch(ctx, params.agents, registry);
      if (!planned.launched) return planned;
      const { launched } = planned;
      const total = launched.length;
      const settledLabels: string[] = [];
      const announce = (text: string) => {
        onUpdate?.({
          content: [{ type: "text" as const, text }],
          details: {
            agents: launched.map((item) => ({ name: item.name, agent: item.definition.name })),
            total,
            settled: settledLabels.length,
          },
        });
      };
      // Honest movement only: how many were started and how many have settled.
      // The children's internals are not streamed here — that is what the
      // session files and agent_status are for.
      announce(
        `Launching ${total} ${total === 1 ? "agent" : "agents"} at the same time: ` +
          `${launched.map((item) => `${item.name} (${item.definition.name})`).join(", ")}.`,
      );

      // S5: concurrent, not sequential. All of them are launched first, then
      // awaited together, and a rejection is turned into that child's failure so
      // it can never discard the others' work.
      const outcomes = await Promise.allSettled(
        launched.map(async (item) => {
          const result = await launch({
            ctx,
            parent,
            definition: item.definition,
            model: item.model,
            allowlist: item.allowlist,
            name: item.name,
            task: item.entry.task,
            signal,
            onTool: undefined,
          });
          settledLabels.push(`${result.child.name} ${result.status}`);
          announce(
            `${settledLabels.length} of ${total} agents settled — ` +
              `${settledLabels.join(", ")}.`,
          );
          return result;
        }),
      );

      const results: ChildResult[] = outcomes.map((outcome, index) => {
        if (outcome.status === "fulfilled") return outcome.value;
        // `spawnChild` reports every ending as a result; this branch exists so a
        // defect there could not swallow the rest of the batch.
        const item = launched[index];
        const detail =
          outcome.reason instanceof Error
            ? outcome.reason.message
            : String(outcome.reason);
        return {
          child: {
            name: item.name,
            agent: item.definition.name,
            sessionPath: "",
            status: "failed",
            startedAt: null,
            endedAt: null,
          },
          status: "failed",
          failure: "spawn",
          text: "",
          reason: detail,
        };
      });

      return reportBatch(results, manifestNote);
    },
  });
}

function planBatch(ctx: ExtensionContext, raw: unknown, registry: Registry) {
  const { running, named, describe } = registry;
  // S5: the batch itself, before anything is created. A refusal names the
  // entry to fix instead of failing the whole call on pi's schema wording.
  const batch = readBatch(raw);
  if ("refusal" in batch) {
    return {
      content: [{ type: "text" as const, text: batch.refusal }],
      details: { agents: [], status: "failed" },
    };
  }

  const store = loadProfiles(ctx);
  if (store.profiles.length === 0) {
    return {
      content: [{ type: "text" as const, text: noProfilesText() }],
      details: { agents: [], status: "failed" },
    };
  }

  // Every entry is resolved before a single child is created, so a batch is
  // never half-launched: one unusable entry refuses the batch and names it.
  const prepared: {
    entry: BatchEntry;
    definition: AgentProfile;
    allowlist: string[];
    model: SessionModel | undefined;
  }[] = [];
  for (let index = 0; index < batch.entries.length; index += 1) {
    const position = index + 1;
    const entry = batch.entries[index];
    const definition = store.profiles.find(
      (candidate) => candidate.name.toLowerCase() === entry.agent.toLowerCase(),
    );
    if (!definition) {
      return {
        content: [
          {
            type: "text" as const,
            text:
              `Entry ${position} of \`agents\` names \`${entry.agent}\`, which ` +
              `is not an enabled profile, so the batch was not started. ` +
              `Enabled profiles: ${describeProfiles(store.profiles)}.`,
          },
        ],
        details: { agents: [], status: "failed" },
      };
    }
    const ready = prepareDelegation(ctx, store, definition);
    if ("refusal" in ready) {
      return {
        content: [
          {
            type: "text" as const,
            text: `Entry ${position} of \`agents\`: ${ready.refusal}`,
          },
        ],
        details: { agents: [], status: "failed" },
      };
    }
    prepared.push({ entry, definition, allowlist: ready.allowlist, model: ready.model });
  }

  // The same session cap run_agent honours, checked synchronously before any
  // child exists, so two batches in one assistant message cannot overshoot it.
  const busy = running();
  if (busy.length + prepared.length > MAX_CHILDREN) {
    return {
      content: [
        {
          type: "text" as const,
          text:
            `This session already has ${busy.length} ` +
            `${busy.length === 1 ? "child" : "children"} running ` +
            `(${busy.map(describe).join("; ")}), so a batch of ` +
            `${prepared.length} would exceed the cap of ${MAX_CHILDREN} ` +
            `children at once, and nothing was started. Wait for one to ` +
            `finish, or cancel one with agent_cancel, then try again.`,
        },
      ],
      details: { agents: [], status: "failed" },
    };
  }

  // Names are allocated before the first spawn so none of the batch's
  // children can collide, and each one is addressable by agent_status.
  const planned: string[] = [];
  const launched = prepared.map((item) => {
    const name = pickName(
      item.definition.name,
      (candidate) => Boolean(named(candidate)) || planned.includes(candidate),
    );
    planned.push(name);
    return { ...item, name };
  });

  return { launched };
}

function reportBatch(results: ChildResult[], manifestNote: () => string) {
  const total = results.length;
  const done = results.filter((result) => result.status === "done").length;
  const failed = results.length - done;
  const lines: string[] = [
    `${total === 1 ? "1 agent" : `${total} agents`} ran concurrently: ` +
      `${done} finished` +
      (failed > 0 ? `, ${failed} failed` : "") +
      ".",
  ];
  for (const result of results) {
    const child = result.child;
    lines.push("");
    lines.push(`**${child.name}** (${child.agent}) — ${result.status}`);
    if (result.failure === "spawn") {
      lines.push(`Could not run: ${result.reason}.`);
    } else if (result.failure === "run") {
      lines.push(`Failed: ${result.reason}.`);
    } else if (result.failure === "empty") {
      lines.push(
        "Finished without a final message, so there is nothing to report from it.",
      );
    } else {
      lines.push(excerpt(result.text));
    }
    if ((result.failure === "run" || result.failure === "spawn") && result.text !== "") {
      lines.push("", `Its last words were: ${excerpt(result.text)}`);
    }
    lines.push(
      child.sessionPath === ""
        ? "No session file was published for it."
        : `Session file: ${child.sessionPath}`,
    );
  }

  return {
    content: [{ type: "text" as const, text: lines.join("\n") + manifestNote() }],
    details: {
      agents: results.map((result) => ({
        name: result.child.name,
        agent: result.child.agent,
        sessionPath: result.child.sessionPath === "" ? null : result.child.sessionPath,
        status: result.status,
        failure: result.failure ?? null,
        error: result.reason ?? null,
        excerpt: excerpt(result.text),
      })),
    },
  };
}
