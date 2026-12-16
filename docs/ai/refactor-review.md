# Refactor and handoff playbook

Use with [maintainability](maintainability.md) and [verification](verification.md). A structural
change has a concrete acceptance criterion: the same inputs produce the same public outputs and
side effects, including failures, with fewer independent reasons to edit the same module.

## Work unit

1. Name the entry point, feature spec, owned files, protected edits and behavior that must not change.
2. Run the existing focused tests on the original code. Add a characterization test when coverage
   is missing. Inventory IPC names, tool schemas, exports or resource paths if moving them.
3. Move one responsibility. Keep callers working through the existing API. Check imports, visibility,
   resource paths, subscriptions and cleanup. Review the diff against the working-tree baseline,
   not only HEAD. Include new untracked modules in review.
4. Rerun focused tests, then the gates below. Check the [size triggers](maintainability.md#when-to-extract).
   Compare failures with baseline. A flaky test is not a pass; record the failure and rerun result.
5. Request an independent review for cross-cutting changes. Report outstanding manual steps and
   risks. Do not commit unless explicitly authorized; target ~400 authored lines per review unit.

## Regression matrix

| Area | Compare before and after |
| --- | --- |
| Tauri | Command names, arguments, DTO casing, registration, workspace confinement, errors. |
| Settings | Load, edit, cancel, discard, save failure, retry, reopen, account refresh. |
| Usage | Exact provider IDs, fresh/partial/stale results, old snapshots after sign-out, no credentials crossing IPC. |
| Chat | Switch during attachment read/send, restore draft, scroll and page, context refresh after model switch. |
| Session | Queue during spawn/compaction, duplicate end frames, failed send and retry, stop/reopen, delete and cleanup. |
| MCP | Auth, omitted/explicit target, unavailable feature, tool catalog vs dispatcher, timeout. |
| Children | Parallel ceiling, permission allowlist, isolation, parent shutdown, resource loading from a fresh directory. |
| Process | Fake Pi startup failure, RPC timeout, concurrent stop, idle retirement, child tree cleanup. |

From root: `node --test tests/`, `npm run build`, `git diff --check`; inside `src-tauri/`:
`cargo test`, `cargo clippy`. A Vue build cannot verify focus or native windows. State whether
`npm run tauri dev` was actually exercised; never run destructive tests against the live profile.

## Handoff format

- **Scope:** requirement and owner, files changed, intentionally untouched changes.
- **Evidence:** baseline → result per command, warnings, skips and untested states.
- **Boundaries:** public contract comparison, size exceptions and reason, outstanding risk.
- **Next:** manual scenario or smallest independent follow-up. Keep `odd/` updates with its owner.
