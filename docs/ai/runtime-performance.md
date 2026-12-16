# Runtime performance contracts

## Context

`session_context` asks the existing Pi process for `get_session_stats.contextUsage` at idle
boundaries. It never starts a process. A null count after compaction is unknown, not zero.
Until Pi can report stats (including ACP), the header marks its visible-text estimate with `~`.
The header warns at 75%. The opt-in `preventiveCompaction` setting asks Pi for a summary at
85% of the current window before a core prompt, never a slash command. This can spend tokens.
Cancellation or refusal leaves the prompt unsent; without stats Pi retains its own policy.

## Event bridge

`event_bridge.rs` merges consecutive text or reasoning fragments within 20 ms (64 KiB cap),
keyed by session and content block. It flushes synchronously before every boundary. The Pi and
ACP supervisors still receive raw frames. Only IPC omits repeated terminal bodies: `turn_end`
keeps usage, stop/error and tool IDs; `agent_end` is a boundary with an empty messages array.

## Idle core sessions

The existing visible sidebar tick keeps three hot sessions and may retire one older Pi child
per tick after 15 minutes idle. Selection, work, compaction, questions, queued prompts and
known active children renew the lease. Rust also requires a positive idle `get_state`, no RPCs
in flight and the same process and activity revision. Missing information vetoes retirement.
The buffer and JSONL survive; selection and sending join a pending retirement before reopening.
ACP sessions stay alive because provider-side state may not be resumable.

## History pages

The main chat reads 96 normalized messages from the end of the indexed JSONL in reverse
64 KiB blocks. The cursor points before the oldest returned line and validates file identity
and an anchor; appending does not move earlier boundaries. Only preview matching uses the
larger 400-message tail. Full text-only previews defer even that read until the first request
for older history. Verified non-overlapping pages preserve repeated messages and live IDs.

## Usage

A process-local cache holds numeric samples by file identity, not transcript text. Validate the
old EOF anchor, reparse a partial last line after growth, and rebuild after replacement, shrink
or same-size edits. Recompute rolling totals even without appends. A request-scoped Tauri
channel streams the local snapshot and individual quotas; the final response determines tab
order and membership. Account changes invalidate partial and final results alike.
