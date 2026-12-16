// The host owns compaction.json in NABLA_DATA_DIR. Keep Pi's native cut,
// summary format, history, file tracking and cancellation even on the opt-in path.
import { compact, estimateTokens, type ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { policy, registerContext } from "./nabla-context.ts";

export interface CompactionModelRef { provider: string; id: string }

export function parseCompactionModel(raw: unknown): CompactionModelRef | undefined {
  if (typeof raw !== "string") return;
  const slash = raw.indexOf("/");
  if (slash <= 0) return;
  const provider = raw.slice(0, slash).trim();
  const id = raw.slice(slash + 1).trim();
  if (provider && id && !provider.startsWith("acp:")) return { provider, id };
}

export function readCompactionModel(dir?: string) {
  return parseCompactionModel(policy(dir).model);
}

// Soft target: truncating either the previous checkpoint or an output mid-fact
// is not a valid way to meet a budget. Keep custom focus and Pi's file appendix.
const checkpoint = `Consolidate the checkpoint instead of appending a running diary. Aim for at most 12,000 characters, or about 4,000 for a split-turn prefix. Merge duplicate facts and superseded logs, not unique information. Preserve exact user constraints, decisions and reasons, pending work, failed approaches, unresolved errors, verification results and exact paths/symbols needed to resume. Distinguish current state from old attempts. Exceed the target if necessary for faithful continuation; never cut a fact to fit.`;

type Phase = "running" | "complete" | "failed" | "aborted";
interface Attempt {
  started: number;
  reason: string;
  model: string | null;
  fallback: boolean;
}

export default function nablaCompaction(pi: ExtensionAPI): void {
  registerContext(pi);
  let attempt: Attempt | undefined;
  function report(ui: { setStatus(key: string, value: string): void }, phase: Phase, chars?: number) {
    if (!attempt) return;
    const { reason, model, fallback, started } = attempt;
    try {
      ui.setStatus?.("nabla.compaction", JSON.stringify({
        phase, reason, model, fallback, chars, durationMs: Math.round(performance.now() - started),
      }));
    } catch { /* Telemetry must not decide whether a turn runs. */ }
  }
  pi.on("session_compact", (event, ctx) => {
    report(ctx.ui, "complete", Array.from(event.compactionEntry.summary).length);
    attempt = undefined;
  });
  pi.on("session_compact_failed", (event, ctx) => {
    report(ctx.ui, event.aborted ? "aborted" : "failed");
    attempt = undefined;
  });
  pi.on("session_before_compact", async (event, ctx) => {
    const options = policy();
    const wanted = parseCompactionModel(options.model);
    const current = ctx.model;
    const sessionName = current && current.api !== "pi-virtual" ? `${current.provider}/${current.id}` : null;
    const active: Attempt = {
      started: performance.now(), reason: event.reason, fallback: false,
      model: wanted ? `${wanted.provider}/${wanted.id}` : sessionName,
    };
    attempt = active;
    report(ctx.ui, "running");
    if (!wanted && !options.compactSummaries) return;

    function fallback(reason: string): undefined {
      event.signal.throwIfAborted();
      active.model = sessionName;
      active.fallback = true;
      report(ctx.ui, "running");
      // Do not echo provider errors: they can contain credentials or prompts.
      ctx.ui.notify(`Compaction model or instructions could not be used (${reason}); using Pi defaults.`, "warning");
      return undefined;
    }
    try {
      event.signal.throwIfAborted();
      const model = wanted ? ctx.modelRegistry.find(wanted.provider, wanted.id) : current;
      if (!model || model.api === "pi-virtual") return fallback("model unavailable");
      const p = event.preparation;
      if (wanted && model.contextWindow) {
        const history = p.messagesToSummarize.reduce((n, m) => n + estimateTokens(m), 0);
        const prefix = (p.turnPrefixMessages ?? []).reduce((n, m) => n + estimateTokens(m), 0);
        const previous = Math.ceil((p.previousSummary?.length ?? 0) / 4);
        if (Math.max(history + previous, prefix) + 8192 > model.contextWindow) {
          return fallback("insufficient context");
        }
      }
      const auth = await ctx.modelRegistry.getApiKeyAndHeaders(model);
      if (!auth.ok) return fallback("credentials unavailable");
      // Pi uses null to delete inherited headers, never as a header value.
      const headers = auth.headers && Object.fromEntries(
        Object.entries(auth.headers).filter((entry): entry is [string, string] => entry[1] !== null),
      );
      const instructions = options.compactSummaries
        ? [event.customInstructions, checkpoint].filter(Boolean).join("\n\n")
        : event.customInstructions;
      const result = await compact(
        p, auth.baseUrl ? { ...model, baseUrl: auth.baseUrl } : model,
        auth.apiKey, headers, instructions, event.signal,
        wanted ? "off" : pi.getThinkingLevel(), ctx.modelRegistry.streamSimple.bind(ctx.modelRegistry),
        auth.env, undefined, undefined, ctx.sessionManager.getSessionId(),
      );
      event.signal.throwIfAborted();
      if (!result.summary.trim()) return fallback("empty summary");
      return { compaction: result };
    } catch (error) {
      if (event.signal.aborted) throw error;
      return fallback("summary request failed");
    }
  });
}
