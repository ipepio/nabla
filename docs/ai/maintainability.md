# Maintainability rules

Read [the contract](../../AGENTS.md) first. These are review triggers, not quotas. Apply them to
new work and the code you touch. Do not start an unrelated rewrite to make a number green.

## Before editing

1. Run `git status -sb`. Identify pre-existing edits, the requirement, caller, state owner, public
   contract, teardown and regression test. Read the applicable feature specs in `odd/tasks/`.
2. Use the [ownership map](module-ownership.md). Assign one writer to each surface, including
   callers, tests, registration and docs. Agree on interfaces before delegating. Do not overwrite
   another writer, stage their changes or treat an untracked file as disposable.
3. Capture a baseline. For refactors characterize the observable behavior **before** moving it.
   For changed behavior observe the intended failure first. Keep unrelated fixes separate.

## When to extract

| Signal | Required action |
| --- | --- |
| Function over 100 lines | Look for distinct decisions, effects or lifecycle phases. Extract those, not arbitrary line ranges. |
| File at 500 lines | Name its single responsibility and inspect coupling before adding another one. |
| File at 800 lines | Explain in the handoff why it remains cohesive, or identify the next safe extraction. |
| File at 1,000 lines | Review the architecture before expanding it. Separate independent concerns now or record the constraint, owner and follow-up. |

Use `wc -l` for triage. Count authored production sources including templates and comments; exclude
tests, generated/vendor code and declarations-only files. Check embedded Rust tests separately.
Do not shorten comments, compress formatting, move tests alone or add forwarding wrappers just to
hit a target. A small file with a second owner of mutable state is already too big.

## How to extract

- Keep the established entry point and contract. Move a whole decision with its data and tests;
  have the caller compose it. Pass typed inputs or narrow capabilities, not the entire application.
- Direct dependencies inward: views → controllers → pure rules; IPC → domain → adapters. Leaves
  must not import their facade at runtime. Avoid generic `utils`, global registries and new layers
  with no policy. Expand visibility only as far as the nearest shared owner.
- Keep state per instance or session. For every async operation identify its key, stale response
  guard, rollback, cancellation and cleanup. No shared flag for independent sessions.
- Preserve public types, event order, stored formats, error and cancellation semantics. No new
  dependencies, service access, install, migration or public API change without approval.
- Verify one slice at a time using [the review playbook](refactor-review.md). Update the ownership
  map when a boundary changes. Never split the work only into “all tests” and “all code”.
