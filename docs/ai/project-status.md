# Project status and evidence

This is a handoff, not a release manifest. Check `git status -sb` and the working tree before
continuing. The product definition stays local in `.docs/`. For work placement use the
[ownership map](module-ownership.md); for checks use [verification](verification.md).

## Observed baseline — module split and desktop relaunch, 0.4.15 working tree

| Area | Evidence |
| --- | --- |
| Foundation | `src/App.vue`, `src-tauri/src/lib.rs`, `store.rs` and `settings.rs`. See `odd/tasks/nabla-foundation.md`. |
| Theming | `src/lib/appearance.ts` uses `theme.ts`; brand paths come from `brand.ts`. The UI uses shadcn-vue and Tailwind v4. See [ADR 0009](../adr/0009-configurable-theme-tokens.md). |
| Runtime | `src-tauri/src/process/` supervises live Pi children, `rpc/` owns framing, `acp/` handles external agents. `pi_runtime.rs` resolves the embedded runtime; do not infer its identity from a terminal Pi. |
| Rust tests | `cargo test` inside `src-tauri/`: 681 passed, 0 failed, 3 ignored. |
| Desktop relaunch | `single_instance.rs`: concurrent claim, second-process activation, stale metadata, invalid datagrams and independent profiles. A Linux GTK Broadway smoke run with a temporary profile and stub Pi restored the original hidden window and recovered after abrupt exit. |
| Rust lint | `cargo clippy` exited successfully with three warnings. `cargo clippy --all-targets` reported four additional test warnings. |
| Frontend | `node --test tests/`: 421 passed. `npm run build`: type check and bundle succeeded; Vite reported large chunks. |
| CI | `.github/workflows/ci.yml` runs the frontend build, Rust tests and all-target Clippy. Run the Node suite separately. `.github/workflows/release.yml` is not a local verification step. |
| Desktop acceptance | Not automated. The module split has not been exercised in a native window. |

## Findings

- **F1 — Command errors are still strings.** `commands.rs` and the domain adapters return
  `Result<T, String>`. A typed error contract would require coordinated Rust and TypeScript changes.
- **F2 — Partial UI coverage.** Node runs pure rules, stores and selected Vue setup functions. Its
  DOM-free renderer does not verify the rendered layout, focus, scroll or native child windows.
- **F3 — Lint debt.** The normal gate reports argument count in `commands/model_switch.rs` and
  collapsible conditionals in `store.rs` and `workspace.rs`. All targets also reports test code in
  `file_input.rs`, `mcp_server/tests/catalog.rs`, `settings.rs` and `usage/tests.rs`.
- **F4 — Session index writes are live.** The old unused-path finding is resolved. See
  `commands/lifecycle.rs` and `odd/tasks/pi-runtime.md`.
- **F5 — Scaffold metadata.** `README.md` and `src-tauri/Cargo.toml` now describe Nabla.
  The presence of `src/assets/vue.svg` is not a reason to use it in a component.

An open finding is not permission to change scope.

## Continuation

- Review the working-tree changes by owner, including untracked modules. Do not mix in earlier
  session isolation and provider authentication changes by staging whole directories indiscriminately.
- Exercise the [regression matrix](refactor-review.md#regression-matrix) in an isolated desktop
  profile. In particular check navigation during a send, settings drafts across sections, delayed
  history pages, native browser overlays and reopening a cold session.
- `ChatPanel.vue` still crosses the 800-line review trigger: approximately half is the chat template.
  It coordinates the empty and conversation states with one set of composable instances. If those
  layouts evolve separately, review the shared composer slot before adding more panel-level logic.

## Maintenance

Refresh this snapshot when a row stops being true. Keep evidence paths and observed results short;
never treat a recorded run as proof that the current checkout passed.
