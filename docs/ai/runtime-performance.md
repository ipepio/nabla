# Runtime performance contracts

## Context

`session_context` asks the existing Pi process for `get_session_stats.contextUsage` at idle
boundaries. It never starts a process. A null count after compaction is unknown, not zero.
Until Pi can report stats (including ACP), the header marks its visible-text estimate with `~`.
The header warns at 75%. The opt-in `preventiveCompaction` setting asks Pi for a summary at
85% of the current window before a core prompt, never a slash command. This can spend tokens.
Cancellation or refusal leaves the prompt unsent; without stats Pi retains its own policy.
