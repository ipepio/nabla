# Context performance — implementation handoff for Flux

**Historical handoff.** M1–M3 and the subsequent authorized context safeguards are implemented. See [the analyzer guide](context-baseline.md) and [runtime policy](runtime-performance.md#context-safeguards). The instructions below document the original measurement brief, not a new task or ODD spec.

## Start here, not with another investigation

The previous attempt spent ~35 minutes on 86 exploratory tool calls and stopped before the first file. Reuse its findings below. Do not load that transcript, scan the whole repository, investigate providers/ACP, or delegate. If resuming the same session, do not reread material already reviewed. After required project checks, run `git status -sb` and check for existing analyzer work in `scripts/` and `tests/`. Preserve other writers' changes, including untracked files. Continue existing work rather than creating a competing implementation.

**First deliverable: write a tiny synthetic test now**, then the minimum parser to pass it. Save each working increment to disk; do not generate the whole project in one response. If a field is missing, mark it unavailable and keep going. Only inspect a specific source location if a failing test or an ambiguous field actually blocks the next increment. Never print raw sessions, configs or tool payloads to the agent.

## What already exists (leave untouched)

- **Slice C — configurable compaction model:** implemented in the working tree, pending independent review. Settings → Chat → `compactionModel` → Rust projection `compaction.json` → `resources/nabla-compaction.ts` → Pi `session_before_compact` + native `compact()`. Default: session model. Alternate model only for summaries; can fall back. The preference, `fromHook` and last chat model are **not proof** of the actual summarizer or fallback.
- Pi owns JSONL. Nabla's preventive compaction was off when investigated; Pi can still compact automatically. ACP manages its own context. Persistent memory and the local composer predictor are unrelated to this measurement task.
- Earlier **estimates**, not fixtures or acceptance thresholds: one provider task ~817 s including ~206 s in the gap before compaction, ~205,600 starting tokens, 62 reads over 16 files, 28 bash calls, one delegation, >300k tool-result characters. One summary sequence grew 12,030 → 21,916 → 40,202 → 61,839 characters. Reported `tokensBefore` included 257,011, 681,891 and 259,365. The corpus is live; values can change. Explain discrepancies, never tune to them.

## Slice M — offline, read-only, no dependencies

Suggested layout: `scripts/context-baseline.ts` (Node CLI), `scripts/context-baseline/` (pure analysis and reporting as needed), `tests/context-baseline.test.ts`, and a short usage/methodology document. Node here runs native TypeScript; use erasable syntax, `.ts` imports and `node:test`. No package script required. One writer, small cohesive files. No edits to runtime, UI, settings, prompts, models, memory, databases, session files or ODD. No network, LLM calls, installs or commits.

### M1 — first passing test and input

Start with a user, an assistant tool call, its result and a compaction. Assert one read, one compaction, recorded duration, summary length, and no secret fixture text in serialized output. Example **synthetic** input (intentionally incomplete):

```jsonl
{"type":"session","id":"fixture","version":3,"timestamp":"2026-01-01T00:00:00Z"}
{"type":"message","id":"u","parentId":null,"timestamp":"2026-01-01T00:00:01Z","message":{"role":"user","content":[{"type":"text","text":"PRIVATE"}]}}
{"type":"message","id":"a","parentId":"u","timestamp":"2026-01-01T00:00:03Z","message":{"role":"assistant","provider":"demo","model":"m","stopReason":"toolUse","content":[{"type":"toolCall","id":"c","name":"read","arguments":{"path":"PRIVATE"}}]}}
{"type":"message","id":"r","parentId":"a","timestamp":"2026-01-01T00:00:04Z","message":{"role":"toolResult","toolCallId":"c","toolName":"read","durationMs":300,"isError":false,"content":[{"type":"text","text":"PRIVATE"}]}}
{"type":"compaction","id":"s","parentId":"r","timestamp":"2026-01-01T00:00:09Z","tokensBefore":1000,"firstKeptEntryId":"a","summary":"abc"}
```

Support one explicit file or a directory of top-level `.jsonl` files. Sort inputs, process line by line, count malformed/truncated records, tolerate partial sessions. Do not recursively mix `subagents/` into parent totals. Exclude identifiable ACP records; disclose unclassified coverage. Track entry IDs/parents: do not infer continuity across branches, missing records or restarts. Count historical work once, not once per descendant. Do not deduplicate on timestamps alone.

### M2 — compute metrics from the known schema

Verified on local Nabla JSONL and embedded Pi 1.10.0. Fields vary; all optional. Use **measured / estimated / unavailable** per metric, with units, provenance and coverage. Unknown is not zero. Keep individual observations and aggregates separate.

- Outer `timestamp` is ISO entry persistence time; inner `message.timestamp` is generally epoch ms, **not automatically a verified start time**. Use explicit durations where present. Define a user-delimited work segment, not a proven task. Separate idle/user waits; flag interrupted or open segments. Do not count the gap up to the next user as work. Report active/elapsed, generation, tools, delegation, compaction, unattributed time and compaction share only where defensible. Use interval unions for overlapping wall time; do not add nested work twice. Document any interval assumptions.
- `message.role === 'assistant'`: `provider`, `model`, `stopReason`, `usage.{input,output,cacheRead,cacheWrite,totalTokens,reasoning,cost}`. Group per actual model/provider. Avoid adding components to totals again. `cost.totalFromProvider === false` is not a provider-confirmed price. Separate reported cost from derived/unknown. Cumulative usage is **not** active context. Report start/end/peak and evolution from valid samples or labeled estimates only. Never infer historical context limits from today's settings. Flag implausible values rather than clamping them.
- `type === 'compaction'` is a top-level entry, not a message. Read `tokensBefore`, `summary` length and delta vs previous comparable summary, `usage` separately from assistant usage, `firstKeptEntryId`, `fromHook`. Track time, reason, outcome, model, fallback, post-context and summary token estimate only with evidence. A gap to the previous entry is at best a **gap proxy**, not measured latency. Do not infer failed attempts from missing entries or assume native vs preventive from a threshold. Check for overlap with generation; avoid counting the same gap twice.
- Pair `message.content[]` blocks of type `toolCall` by `id` with `message.role === 'toolResult'` via `toolCallId`. Use `toolName`, `durationMs`, `isError`; count calls separately from results. Measure stored text bytes or characters consistently, not actual prompt tokens. Rank by tool and largest individual results. `read` uses `path`, `offset`, `limit`. Distinguish repeated paths, identical calls, changed ranges and intervening edits. `run_agent` and `run_agents` are delegation tools; parent waiting time is a subset of tool time, not child compute. Batch calls are not child counts.
- Quality proxies: identical calls, rereads, retries after errors, repeated failures, aborted/error turns, identifiable interventions. No automatic quality score, no guessing user corrections or file redundancy. For manual comparisons use equivalent tasks and check functional correctness, instruction compliance, retained decisions, rework and human corrections.
- Output only allowlisted metrics and opaque IDs. Never include chat, summaries, paths, command arguments, code, credentials or raw parser errors in reports, stderr or tests against real data. Compare sensitive data in memory only. Do not read credentials or provider settings.

### M3 — reports, tests, real baseline, then STOP

Provide human and versioned JSON output, plus comparison of two saved reports with absolute/relative differences and sample coverage. Use comparable cohorts and denominators; no percentages on missing/zero baselines. Include session/segment counts, median and p95 where meaningful, compaction frequency/time/share and summary growth, tool volume, repeats, delegation and usage/cost. Document formulas and limitations. Suggested interface (adapt if already implemented):

```sh
node --test tests/context-baseline.test.ts
sessions="$HOME/.local/share/com.ipepio.nabla/sessions"
node scripts/context-baseline.ts "$sessions"
node scripts/context-baseline.ts "$sessions" --json > /tmp/nabla-baseline-A.json
# After a second independent capture, compare A and B. Use synthetic data to test this now.
node scripts/context-baseline.ts compare /tmp/nabla-baseline-A.json /tmp/nabla-baseline-B.json
```

The path is a **local example**, not a hardcoded default. Keep real reports outside git. Also test normal/no compaction, successive summaries, overlapping tools, repeated reads, missing usage, failures/cancellation, model switch, branch/partial/invalid input, aggregation, comparison and redaction. Run `node --test tests/` and `npm run build`. Rust is not needed. Report actual checks, files, usage, real baseline table, evidence gaps and one data-backed recommendation in Spanish. Leave changes for independent review. Do not start another slice.

## Future slices — roadmap only, each requires separate approval

Order is provisional until M is reviewed. Preserve raw JSONL and recoverability. Compare against M with matched workloads and manual quality checks; roll back if correctness, recall or instruction following deteriorates.

1. **Old tool output:** consider opt-in reduction of only old, large results before requests. Preserve recent turns, user instructions, conclusions, error evidence and exact recovery references. Test recovery before pruning anything. Never rewrite history or source files.
2. **Summary growth:** test generous bounded summaries that retain decisions, constraints, failures, open work and file references across multiple compactions. Compare real continuations, not just character count.
3. **Selective delegation:** reserve delegation for independent parallel work or broad investigation; preserve review/judge capabilities. Compare equivalent tasks including rework and child costs.
4. **Persistent memory:** first verify actual usage and scope. Evaluate small, relevant, workspace-scoped retrieval and explicit save rules; reject stale, unrelated or sensitive memories. Not a substitute for context.
5. **Optional live observability:** only for important gaps proven by M, e.g. actual compaction model, fallback warning, reason and duration. Propose minimal passive instrumentation separately; no dashboard by default.
