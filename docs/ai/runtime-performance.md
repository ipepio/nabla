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
