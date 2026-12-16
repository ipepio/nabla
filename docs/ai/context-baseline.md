# Offline Pi context baseline

`scripts/context-baseline.ts` reads local session JSONL without starting Pi, changing prompts,
loading credentials, contacting a provider or writing the input. It uses Node's built-in TypeScript
support, like the test suite. Run it at the project root. Only stdout redirection saves a report.

```sh
sessions="$HOME/.local/share/com.ipepio.nabla/sessions"  # example Linux profile
node scripts/context-baseline.ts "$sessions"
node scripts/context-baseline.ts "$sessions/<one-session>.jsonl" --json
out=$(mktemp -d)
node scripts/context-baseline.ts "$sessions" --json > "$out/before.json"
# After running equivalent tasks in a separate cohort, not a growing superset of before:
node scripts/context-baseline.ts "$other_sessions" --json > "$out/after.json"
node scripts/context-baseline.ts compare "$out/before.json" "$out/after.json"  # optional --json
node --test tests/context-baseline*.test.ts
```

Keep snapshots private and outside git. The CLI accepts one regular `.jsonl` file or the sorted,
nonrecursive regular `.jsonl` files of a directory. Nested child logs are deliberately not scanned.
Do not supply duplicate copies or place child logs alongside their parents. One file is parsed at a
time, up to its initially observed length. A growing or rewritten file can still be incomplete. Use
an immutable cohort for a reproducible experiment. Missing input, unreadable files and incompatible
comparisons fail with a generic error. Malformed lines count as discontinuities, not empty messages.

## Reading `nabla-context/v1`

`metrics` holds aggregate values, units, status, provenance and, for samples, observed/total counts.
`measured` means recorded or deterministically counted, not independently verified. `estimated`
means a proxy, not a runtime observation. `unavailable` is null, never a zero substitution.
Partial sums include only known samples. Outside these wrappers the `evidence` legend applies:
raw counts and explicit fields are measured, time attribution and reconstructed context are
estimated, and null means unavailable. A measured zero count means zero **recorded** events.

- `coverage` counts input files, ACP-only exclusions, excluded groups, unclassified groups,
  parse failures, continuity breaks and usage checks. A file with retained groups counts as one
  session. The analyzer skips ACP-only files and groups explicitly marked by `api: acp` or an
  `acp:` provider. Groups without an identifiable assistant provider or summary are retained but
  counted as unclassified. Mixed sessions therefore need not be discarded wholesale.
- `sessions[].segments` follows append order. Count each historical entry once, including work on
  abandoned branches. A user message starts a segment. The first assistant stop, error, abort or
  length limit closes it. A new user, session header, invalid line or parent discontinuity interrupts
  unfinished work. EOF can leave it open. Assistant retries or other events outside a user segment
  are unscoped. These are **not** task labels; a task can span several segments. Missing parent links
  in older schemas and invisible restarts limit continuity detection.
- `elapsedMs` sums ordered closed user segments, including failures. Exclude open, interrupted,
  unscoped or invalid-clock spans from timing, not event counts. Never charge the idle gap between
  completion and another user message. This is observed envelope time, not CPU time: an in-segment
  pause, queued input or human interaction may still be included. `medianMs` uses the ordinary
  median; `p95Ms` uses nearest rank only for at least 20 eligible samples. No per-file averaging.
- Segment `timing` uses outer persistence times. For tools, place `durationMs` immediately before
  the result; use the inner assistant epoch timestamp to outer timestamp as the generation proxy
  only inside the segment. For compaction use an explicit duration, otherwise the gap since the
  previous in-segment entry. Gaps may include unrelated latency and are not measured compaction
  durations. Clip to the segment, union intervals, attribute overlaps to tools first, then compaction,
  then generation. The remainder is unattributed. Delegation is a subset of tool time, never added
  again. Shares are sums over matching timed segments divided by elapsed time, not averages of
  percentages. Missing intervals can understate individual categories. Inspect timed result,
  response and summary counts. `compactedSegmentsPct` counts user segments containing a summary,
  including unfinished ones, independent of timing coverage.
- `compactions.items` contains chronological stored summaries, not every attempt. `compactionIndices`
  links a segment to these items. Sizes are Unicode code points; growth is the difference from the
  previous known summary on the uninterrupted chain. The rough token heuristic is ceil(chars/4),
  not a tokenizer. `tokensBefore` is the recorded value even if implausible. Exact `tokensAfter`,
  reason, duration, fallback and summarizer identity require explicit fields. `nextPrompt` is only
  the next chat prompt estimate in that segment. Neither `fromHook` nor current settings prove
  model selection. No summary does not prove a failure or cancellation.
- `chat`, `compaction` and `byModel` count usage records separately. `metrics` pools both sources.
  Sum each recorded input/output/cache read/cache write/reasoning/total counter independently;
  never add reasoning or cache to an existing total. Confirmed USD requires
  `cost.totalFromProvider === true`. Costs without attribution are not treated as free.
  Unidentified providers/models group under null. No child token ledger is inferred.
- `segments[].usage` is the sample series. Prompt proxy = input + cache read + cache write when
  complete, nonzero, not failed and consistent with any recorded total including output. Context
  start is the first such request **at the first position**, end the last prompt plus output,
  peak the maximum eligible prompt. These are not live occupancy readings. Only explicit historical
  `contextWindow` permits a percentage. Values above 100% are flagged, not clamped. No current
  model catalog, model switching assumption or accumulated billing total substitutes for a window.
- `tools` pairs calls and results by ID within a group, preserving missing and duplicate IDs as
  separate observations. Per-tool duration sums are recorded work and can overlap. Volumes count
  only stored UTF-8 text bytes, not images, details, tokens or necessarily the actual prompt payload.
  `largest` indexes results in observation order. `run_agent`/`run_agents` count parent calls,
  including a batch as one, not the number of children or their execution cost.
- `quality` uses within-group comparisons. Repeated paths compare literal paths; `rereadFiles` uses
  the zero-based first read ordinal instead of a filename. Distinct counts summed across segments
  are not workspace-wide unique files. Exact repeats require the same tool and recursively keyed
  arguments, including read ranges. An observed edit/write on the path resets the unchanged-read
  candidate. External changes or shell writes remain possible. A retry follows an observed error
  for the same signature until success. A repeated failure is another failed result in that streak.
  None of these proves waste; user corrections cannot be inferred from roles.

Reports omit prompts, results, commands, summaries, paths, raw errors and arguments. File,
provider, model and nonstandard tool identifiers use truncated SHA-256 pseudonyms; these enable
local grouping, **not** strong anonymity. Timestamps, counts and guessed labels can be identifying.

## Comparison and quality check

`compare` accepts two v1 snapshots, reports B − A and 100 × (B − A) / A for the fixed aggregate
metrics, with sample coverage. Missing observations or a nonpositive reference suppress relative
change. Use comparable cohorts: same tasks, initial workspace/context, model, effort, tools and
success criteria. Repeat trials; do not compare a full live history against its own later superset.
Compare timings alongside completion counts, errors, retries and coverage; do not claim a speedup
from a run that did less work. Check outliers in individual segments before changing policy.

For each matched run, independently verify functional tests, adherence to the original instructions,
retention of a prior constraint after compaction, unnecessary rework and actual human corrections.
Record outcomes manually, not inferred scores. Reject an optimization that loses correctness or
continuity even if elapsed time improves. No behavior changes are enabled by this tool.
