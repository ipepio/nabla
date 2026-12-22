# remote-devices — zero-config P2P linking across Nabla workstations and mobile

Status: desktop and iOS-first client implemented for review in `feat/remote-devices` (isolated worktree from `f1d9188`, without unrelated local changes). R7 two-profile desktop smoke passed twice. Cross-network and R12 macOS / physical iPhone acceptance outstanding; not released.
Scope: end-to-end encrypted, zero-configuration peer-to-peer connectivity allowing authorized mobile devices and other Nabla desktop instances to connect to one or more Nabla workstations, supervise and run workspace agents remotely, and maintain session continuity across networks. Built in phases: **Phase 1** establishes the shared Rust P2P crate (`crates/nabla-remote`) and desktop ↔ desktop multi-Nabla linking; **Phase 2** adds the Tauri v2 Mobile client (`mobile/src-tauri/` + `MobileApp.vue`, **iOS-first**, Android-ready) reusing Nabla's Vue 3 frontend; **Phase 3** layers remote file/terminal inspection and cross-Nabla agent delegation.

## Specs

- **S1** Local-first workstation authority: «La conectividad debe ser preferentemente directa entre dispositivos (peer-to-peer), manteniendo la workstation como fuente de verdad y entorno principal de ejecución.» + «pero el móvil lo que haría sería ejecutar el agente o agentes de nabla que estén en el workspace eh» — The workstation remains the sole owner of Pi, ACP CLIs, SQLite (`nabla.db`), Pi JSONL transcripts, files, credentials, and tool execution. A remote device never runs local agents or models; it invokes and supervises agents executing inside the workstation's workspaces.
- **S2** Zero-config decentralized E2EE transport: «El usuario no debe necesitar conocimientos de redes ni infraestructura para utilizar esta funcionalidad.» + «Toda comunicación entre dispositivos debe estar cifrada de extremo a extremo. La identidad de un dispositivo no debe depender de su dirección IP, nombre de dominio o ubicación física.» — Connectivity requires no VPS, DNS, router port forwarding, static IP, or manual VPN. Direct LAN discovery and NAT/CGNAT hole-punching are preferred, with encrypted relay fallback that cannot inspect payload content. Network switches (Wi-Fi ↔ mobile data) reconnect automatically without re-pairing.
- **S3** Explicit QR/code pairing and device management: «El usuario debe poder vincular un nuevo dispositivo mediante un proceso sencillo, preferentemente utilizando un código QR.» + «Únicamente los dispositivos explícitamente autorizados por el usuario podrán acceder a una instancia de Nabla.» — Pairing uses a short-lived, single-use token (rendered as a QR code and copyable pairing code) plus explicit human confirmation on the host before persisting the peer's cryptographic identity. From Nabla's Linked Devices settings, the human can view linked devices, live connection state, last activity, permission scope, and immediately revoke any device (closing active streams and invalidating future connections).
- **S4** Multi-Nabla topology from day one: «y tenemos que desarrollar para poder vincular varios nablas también» — A desktop Nabla can act simultaneously as a **Host** (serving authorized peers) and as a **Client** (connecting to other linked Nabla workstations). A mobile Nabla acts as a **Client** capable of linking to one or many Nabla workstations. Each workstation keeps its own independent `nabla.db` and JSONL files; remote resources are addressed as `(peerId, workspaceId, sessionId)` without ever merging databases across machines.
- **S5** Per-device permission scopes and fail-closed security boundaries: Every linked device carries an explicit permission scope enforced server-side on the host on every RPC (`read`: observe workspaces, sessions, transcripts, live activity, and subagents; `control`: start/open/stop sessions, send/queue/cancel prompts, switch session model/effort, and answer pending questions/tool approvals). Privileged OS elevation (`admin_sudo`, `admin_action`), provider API keys/credentials, `settings.json` writes, and MCP server registration are **hard-denied** over remote in v1 (fail-closed, even when the workstation is in `yolo` mode).
- **S6** Scoped remote capabilities (v1 core loop): Over the encrypted transport, an authorized remote client can list workspaces and sessions, read paginated transcripts (`session_history_page`), stream live assistant/thinking/tool/subagent updates, start/open/stop sessions, send/queue/cancel prompts, answer pending agent questions and permission prompts, and inspect active model/effort state.
- **S7** Session continuity and non-blocking multi-client streaming: «Las sesiones pertenecen a la instancia de Nabla, no al dispositivo desde el que se han iniciado. ... La desconexión de un cliente no debe provocar la interrupción de los procesos que se están ejecutando en la workstation.» — Starting or continuing a turn from any linked device updates the workstation's authoritative session and streams simultaneously to the workstation UI and all subscribed peers. Disconnecting a remote client never stops a running agent. Remote event fan-out uses bounded backpressure so a slow or stalled mobile connection never blocks local workstation agents; on reconnect or lag overflow, the client resynchronizes from the workstation's authoritative transcript and live status.
- **S8** Monorepo architecture with Tauri v2 Mobile + Vue 3 reuse (iOS-first): «pues tiraría la opción 1, pero sería otra app que tendríamos que crear, no?» + «iOS antes que android please» — One repository organized as a Cargo workspace: `crates/nabla-remote` (pure Rust protocol + transport), `src-tauri/` (existing desktop host + remote server/client), and `mobile/src-tauri/` (thin Tauri v2 Mobile host prioritizing iOS first, Android-ready, wrapping only the `nabla-remote` client + QR scanner). The mobile UI reuses `src/contracts/`, `src/lib/session-store.ts`, `src/components/chat/*`, themes, and `i18n` behind a touch-first shell (`src/MobileApp.vue`), avoiding desktop-only native crates (`gtk`, `portable-pty`, `rusqlite`, `ort`, `ptts`, `pi-runtime`) in the mobile binary.
- **S9** Honest availability and failure states: When a workstation is unreachable, asleep, or closed, or while reconnecting across networks, clients display explicit connection status (`connected`, `reconnecting`, `offline`) and optional read-only cached metadata/transcripts without pretending commands can execute.
- **S10** Bounded transport and resource guardrails: Enforce explicit payload size limits per RPC frame, bounded per-peer event queues, single-use pairing token TTL (e.g. 5 minutes) with failed-attempt rate limiting, and clean teardown of stale peer connections.

## Non-goals

- **Central Nabla cloud server:** No hosted account system, session storage, or mandatory proprietary broker operated by Nabla.
- **Database or transcript replication:** `nabla.db` and Pi JSONL files are never synced or conflict-merged across machines (preserves `AGENTS.md` rules 2–4).
- **On-device mobile agent execution:** Mobile never bundles Node, Pi, ACP CLIs, or model credentials.
- **Remote OS privilege elevation or secret administration:** `admin_sudo`, `admin_action`, provider API key edits, and raw shell/PTY spawning stay local-only in v1.
- **Cloud push notification infrastructure (APNs/FCM) in v1:** iOS can suspend the app and its network activity without a guaranteed grace period. v1 targets active foreground supervision with fast reconnect + resync on app resume; an opaque wake-only APNs push relay (carrying zero conversation content) is deferred to v2 if locked-screen approval alerts are needed.
- **Remote embedded browser streaming and interactive PTY terminals in Phase 1:** Deferred to Phase 3 (starting with read-only artifact/file and terminal inspection).
- **Automatic cross-machine subagent delegation in Phase 1:** Architecturally enabled by `crates/nabla-remote`, implemented in Phase 3 (`R14`).

## Verified Architecture Facts

- **Existing IPC boundary (`AGENTS.md` #1, #5):** Every Vue read/write already crosses `src/contracts/commands.ts` → `src-tauri/src/commands/` with camelCase serde DTOs (`src/contracts/types.ts`). Reusing this exact typed vocabulary for remote RPC prevents contract drift.
- **Event fan-out point:** `src-tauri/src/event_bridge.rs` currently batches `AgentEvent` frames and forwards them to a single `EventSink` (`handle.emit("agent-event", ...)` in `src-tauri/src/lib.rs`). Adding a non-blocking `tokio::sync::broadcast` tap at this boundary exposes live events to remote peers without touching Pi or ACP supervisors.
- **Async runtime already present:** `src-tauri/Cargo.toml` already depends on `tokio` (`rt`, `net`).
- **Transport candidate — `iroh`:** Pure Rust QUIC (`quinn`) with Ed25519 `EndpointId` identity, TLS 1.3 E2EE, mDNS local discovery, NAT/CGNAT hole-punching, QUIC connection migration (Wi-Fi ↔ 5G), and encrypted relay fallback (public relays by default, configurable self-hosted relay URL optional). Compiles natively on Linux, macOS, Windows, Android, and iOS.
- **Why a thin `mobile/src-tauri/` target instead of `#[cfg(mobile)]` in `src-tauri/`:** Desktop `src-tauri/Cargo.toml` depends on `gtk`, `portable-pty`, `rusqlite` (bundled), `ort`, `ptts`, `cpal`, and `pi-runtime`. A dedicated thin Tauri v2 Mobile crate depending only on `tauri` + `crates/nabla-remote` + barcode scanner plugin keeps desktop untouched and mobile builds fast and small.
- **iOS platform constraints (Phase 2):**
  - Building the iOS target (`cargo tauri ios`) requires **macOS + Xcode**, run via **GitHub Actions (`macos-latest`)** producing an unsigned `.ipa` (no paid Apple Developer Program / no TestFlight required).
  - Personal installation requires re-signing with a free Apple ID, e.g. via SideStore or AltStore. Expect seven-day profiles; renewal and multicast availability on a physical phone are not guaranteed. Neither Apple credentials nor signing secrets belong in CI.
  - iOS 14+ blocks local-network mDNS discovery unless `Info.plist` explicitly declares `NSLocalNetworkUsageDescription` (and `NSBonjourServices` as needed) alongside `NSCameraUsageDescription` for QR scanning.
  - Assume connections can be lost at any time. Revalidate on foreground resume; verify direct LAN, mDNS (subject to Apple entitlement constraints) and encrypted relay separately on device.
- **Single-instance lock (`src-tauri/src/single_instance.rs`):** Desktop owns `<app_data_dir>/desktop.lock` per profile, meaning desktop ↔ desktop E2E tests can run two isolated profiles cleanly on the same machine.

## Technical Design Sketch

### 1. Identity, Pairing & Trust Store

- **Node identity:** `<data_dir>/remote-identity.key` (32-byte Ed25519 secret key, `0600` permissions on Unix, generated once on first enable). Derives the stable `EndpointId`.
- **Linked devices & remote peers:** `<data_dir>/paired-devices.json` (atomic `.tmp` + rename write, same pattern as `settings.json` / `acp-config.json`):
  - `inboundPeers`: devices authorized to connect **to** this Nabla (`peerId`, `name`, `platform`, `scope: "read" | "control"`, `pairedAt`, `lastSeenAt`, `revoked`).
  - `outboundPeers`: remote Nabla workstations this Nabla connects **to** (`peerId`, `name`, `endpointId`, `relayHint?`, `pairedAt`, `lastSeenAt`).
- **Pairing flow (QR / short code):**
  1. Host generates an in-memory ephemeral pairing offer (random 128-bit token, TTL 5 min, single-use, rate-limited) encoded as `nabla-pair://v1?node=<id>&token=<tok>&name=<label>[&relay=<url>]`.
  2. Client scans QR (mobile) or pastes code (desktop/mobile), opens an encrypted QUIC connection to `node`, and sends `PairRequest { token, deviceName, platform }` authenticated by the client's own TLS/Ed25519 identity.
  3. Host validates the token and surfaces an explicit approval prompt in Settings (*"Authorize Pixel 9 (`read` / `control`)?"*).
  4. On approval, both sides persist each other's `EndpointId`; the token is immediately invalidated. On denial or expiry, the connection closes cleanly.

### 2. Wire Protocol (`crates/nabla-remote`)

- **ALPN:** `/nabla/remote/1`
- **Framing:** Length-prefixed JSON (or CBOR) frames over QUIC streams with a hard per-frame cap (e.g. 4 MiB, aligned with image attachment bounds).
  - **RPC calls:** One bidirectional QUIC stream per request/response (`RpcRequest { id, method, params }` → `RpcResponse { id, ok | error }`).
  - **Event stream:** Dedicated server-to-client stream carrying `{ seq: u64, sessionId: String, event: AgentEvent }` plus `{ type: "resync_required", sessionId?: String }` if a slow client lags behind the bounded ring/broadcast channel.
- **Phase 1 RPC allowlist (host-enforced):**

| Method | Min scope | Maps to existing host owner |
| --- | --- | --- |
| `host.info` | `read` | Host name, version, capabilities, caller's granted scope |
| `workspaces.list` | `read` | `commands::list_workspaces` |
| `sessions.list` | `read` | `commands::list_sessions` + `live_session_ids` |
| `sessions.historyPage` | `read` | `commands::history::session_history_page` |
| `sessions.state` | `read` | Workstation session status + bounded in-memory live view, queue summaries and eligible questions |
| `sessions.cancelQueued` | `control` | Remove by workstation queue item ID, not array index |
| `sessions.model` | `read` | `commands::get_session_model` + `session_thinking_levels` |
| `sessions.subagents` | `read` | `commands::subagent_sessions_batch` |
| `models.list` | `read` | `commands::list_provider_models` |
| `sessions.start` | `control` | `commands::start_session` |
| `sessions.open` | `control` | `commands::open_session` |
| `sessions.stop` | `control` | `commands::stop_session` |
| `sessions.sendPrompt` | `control` | `commands::send_prompt` (text + bounded images) |
| `sessions.setModel` | `control` | `commands::set_session_model` |
| `sessions.setThinkingLevel` | `control` | `commands::set_session_thinking_level` |
| `sessions.answerUiRequest` | `control` | `commands::answer_ui_request` (questions & tool approvals) |
| `events.subscribe` | `read` | Non-blocking broadcast tap on `event_bridge` |
| `tasks.list` | `read` | Workspace-scoped definitions and paged run summaries without editable drafts |
| `tasks.historyPage` | `read` | Assistant results by verified run/session binding. Only `control` receives eligible pending questions and deadlines. |
| `tasks.run` | `control` | Explicit manual start of a saved revision, deduplicated by request ID |
| `tasks.pause` | `control` | Pause only, never reactivate a schedule |
| `tasks.cancel` | `control` | Stop a live run via the Task host, not the general chat channel |
| `tasks.answer` | `control` | Validate a live pending question and deliver through the existing one-shot workstation approval path |

- **Explicitly blocked over remote (always rejected server-side):** `admin_sudo`, `admin_action`, `save_settings`, `save_provider`, `set_provider_key`, `delete_provider`, `acp_save_custom_agent`, `acp_set_agent_extra_args`, `open_shell`, `write_shell`, `add_workspace`, `remove_workspace`.

## Tasks

### Phase 1 — Shared P2P Crate & Desktop ↔ Desktop Multi-Nabla

| ID | Task | Specs | Risk | State | Commit |
| --- | --- | --- | --- | --- | --- |
| R1 | Convert root Rust build to a Cargo workspace (`Cargo.toml`) and scaffold `crates/nabla-remote`: Ed25519 identity persistence (`0600`), atomic `paired-devices.json` store, single-use expiring pairing tokens with rate limiting, typed RPC envelope & allowlist permission policy (`read` vs `control`), and unit tests. | S2, S3, S5, S8, S10 | medium | implemented | `09f91cf`, `07dc087` |
| R2 | Implement `iroh` P2P transport in `crates/nabla-remote`: Host listener (mutual Ed25519 verification + pairing handshake + immediate peer revocation), multi-peer Client pool (LAN + hole-punching + relay fallback, automatic reconnect, connection status events), and loopback/P2P integration tests. | S2, S3, S4, S9, S10 | high | loopback and desktop smoke passed; WAN QA pending | `53ce3e0`, `89bbc42` |
| R3 | Add non-blocking event fan-out in `src-tauri/src/event_bridge.rs`: keep local WebView emission unchanged while tapping a bounded `tokio::sync::broadcast` channel with monotonic sequence numbers and `resync_required` handling for lagging remote subscribers; unit tests for slow/dropped consumers. | S7, S10 | medium | implemented | `09f91cf`, `156f3c6` |
| R4 | Implement Workstation Remote Host + Client adapter in `src-tauri/src/remote/` and Tauri commands in `src-tauri/src/commands/remote.rs`: dispatch allowlisted RPCs into existing `commands/` owners, enforce per-device `read`/`control` scopes, hard-deny privileged/secret routes, and expose device management commands to Settings; integration tests covering scope denial & revocation. | S1, S3, S4, S5, S6, S7 | high | Linux two-profile integration passed | `156f3c6`, `29d3312` |
| R5 | Desktop Settings → Linked Devices (`src/components/settings/RemoteSection.vue` + contracts + EN/ES i18n): host enable toggle, QR + pairing code generator, incoming pairing approval card with scope picker, linked devices table (status, last seen, scope toggle, revoke), and "Link another Nabla" client pairing dialog. | S3, S4, S5, S9 | low | desktop pairing and grant controls exercised | `20a3c93` |
| R6 | Desktop multi-Nabla sidebar & remote session routing (`src/lib/remote-peers.ts`, sidebar peer sections, `(peerId, workspaceId, sessionId)` command routing in `src/contracts/commands.ts` / chat composables): view linked Nabla workstations' workspaces & sessions, stream/chat/approve/stop seamlessly with honest offline/reconnecting indicators. | S1, S4, S6, S7, S9 | medium | separate sidebar panel; core smoke passed | `db9d1a0` |
| R7 | Phase 1 verification & desktop ↔ desktop QA: `cargo test --workspace`, `cargo clippy --workspace --all-targets`, `node --test tests/`, `npm run build`, plus live two-profile E2E check (pair, stream, approve, disconnect/reconnect, revoke). | S1–S10 | — | passed with isolated profiles and synthetic Pi; see L11 | `ee94af5` |

### Phase 2 — Tauri v2 Mobile App (iOS-first, Android-ready)

| ID | Task | Specs | Risk | State | Commit |
| --- | --- | --- | --- | --- | --- |
| R8 | Scaffold `mobile/src-tauri/` (thin Tauri v2 Mobile target initialized for iOS first via `tauri ios init` on macOS/Xcode, depending only on `tauri`, `crates/nabla-remote`, and barcode/QR scanner plugin): configure required iOS `Info.plist` permissions (`NSCameraUsageDescription`, `NSLocalNetworkUsageDescription` for mDNS LAN discovery) and expose the same Tauri command/event seam forwarded to the active linked peer, keeping desktop dependencies out of the mobile binary. | S1, S2, S4, S8 | medium | scaffolded; Xcode pending | `07dc087` |
| R9 | Add mobile Vue shell (`src/MobileApp.vue` + Vite mobile entry): touch-first drawer/navigation, iOS `WKWebView` safe areas (notch / Dynamic Island / home indicator) and virtual keyboard handling, reusing `src/contracts/`, `src/lib/session-store.ts`, `TurnGroup`, `ToolChips`, `QuestionPrompt`, `Composer`, theme tokens, and `i18n`. | S1, S6, S8 | medium | shared remote UI built; see L8 | `db9d1a0`, `1d93854` |
| R10 | Mobile QR pairing flow (AVFoundation camera scan + paste code), multi-Nabla peer switcher, honest `connected / reconnecting / offline` status bar, and lightweight read-only last-seen snapshot when workstation is offline. | S2, S3, S4, S9 | medium | implemented; iPhone QA pending | `20a3c93`, `1d93854` |
| R11 | iOS lifecycle & continuity hardening: handle frequent OS background socket suspension (~30s) with immediate QUIC reconnect + authoritative JSONL resync (`session_history_page` + live status) on app resume (`visibilitychange` / foreground), plus touch-friendly approval/question interaction polish. | S6, S7, S9 | medium | foreground hooks built; device QA pending | `53ce3e0`, `db9d1a0` |
| R12 | Phase 2 verification: GitHub Actions `macos-latest` workflow producing unsigned `.ipa` + real iPhone QA via SideStore/AltStore (free Apple ID) covering LAN mDNS direct connection, Wi-Fi → 5G cellular handoff, and lock/unlock resume without re-pairing or interrupting running workstation agents. | S1–S10 | — | CI defined; not run | `1d93854` |

### Linked workspace Tasks

| ID | Task | Specs | State | Commit |
| --- | --- | --- | --- | --- |
| RT1 | Import the isolated workstation Tasks implementation, scheduling, restricted Pi execution and pending request center. | S1, S5 | integrated, see [Tasks plan](../../docs/plans/tasks.md) for native acceptance gaps | `dc54ddf`–`4094f7b`, `ca33e31` |
| RT2 | Bind the scope supplied by the authenticated connection to the Task allowlist, response projection and run/session validation. | S4–S7, S10 | verified on Linux | `ca33e31`, `9026d4d` |
| RT3 | Expose local proposals, review, live attachments and history, plus scoped remote controls shared by desktop and mobile. | S1, S4–S9 | desktop smoke passed; physical iPhone pending | `60c68cf`–`bbf3ea9` |

### Phase 3 — Remote Tooling & Cross-Nabla Delegation (deferred)

| ID | Task | Specs | Risk | State | Commit |
| --- | --- | --- | --- | --- | --- |
| R13 | Read-only remote workspace file/artifact preview and terminal output inspection over `nabla-remote` (bounded sizes, no remote shell write without explicit future spec). | S1, S5, S6 | medium | pending | |
| R14 | Cross-Nabla agent delegation: allow an agent on Nabla A to delegate a bounded task to a linked Nabla B workspace (e.g. GPU workstation) behind explicit human permission policy. | S1, S4, S5 | high | pending | |

## Open Decisions

Record answers in `## Log` before starting the affected task:

1. **Decided (L6):** Normal desktop close; no tray.
2. **Decided (L6):** Preselect `read`; `control` only by explicit selection.
3. **Decided (L6):** Public encrypted relays by default once enabled, optional custom relay.
4. ~~**iOS build & background alerts (before R8/R11):**~~ **Decided (L5):** GitHub Actions `macos-latest` unsigned `.ipa` + SideStore/AltStore sideloading with a free Apple ID (no paid Apple Developer Program / no TestFlight / no APNs push in v1; foreground supervision + fast reconnect/resync on unlock).

## Log

- **L1** Maintainer (verbatim, 22 Dec): shared product vision for zero-config E2EE P2P remote Nabla («Permitir que cualquier dispositivo autorizado pueda conectarse de forma segura a una instancia de Nabla, desde cualquier lugar...», «La conectividad debe ser preferentemente directa entre dispositivos (peer-to-peer), manteniendo la workstation como fuente de verdad y entorno principal de ejecución», «El usuario debe poder vincular un nuevo dispositivo mediante un proceso sencillo, preferentemente utilizando un código QR», «La desconexión de un cliente no debe provocar la interrupción de los procesos que se están ejecutando en la workstation»).
- **L2** Maintainer (verbatim, 22 Dec): «pues tiraría la opción 1, pero sería otra app que tendríamos que crear, no?», «pero el móvil lo que haría sería ejecutar el agente o agentes de nabla que estén en el workspace eh», «y tenemos que desarrollar para poder vincular varios nablas también», «si, diseña el ODD please».
- **L3** Architecture decisions captured in this ODD: (1) Monorepo Cargo workspace with `crates/nabla-remote` shared across desktop `src-tauri/` and thin `mobile/src-tauri/` (avoids compiling desktop-only crates for Android/iOS while keeping 1 codebase and ~80% Vue 3 UI reuse); (2) `iroh` chosen as the candidate Rust P2P transport (QUIC + Ed25519 + mDNS + hole-punching + encrypted relay + Wi-Fi↔5G migration); (3) Multi-peer topology (`(peerId, workspaceId, sessionId)`) from Phase 1 so desktop ↔ desktop linking is verified before scaffolding mobile; (4) Privileged OS actions (`admin_sudo`, `admin_action`) and provider secret mutations are strictly blocked over remote in v1 (fail-closed).
- **L4** Maintainer (verbatim, 22 Dec): «iOS antes que android please, eso cambia el ODD?» — Reprioritized Phase 2 (`R8–R12`) to **iOS-first** (Android-ready). Phase 1 (`R1–R7`) is unchanged and remains 100% buildable/testable on Linux. Added iOS-specific requirements (`macOS + Xcode` build/signing, `Info.plist` `NSLocalNetworkUsageDescription` for LAN mDNS + `NSCameraUsageDescription`, `WKWebView` safe areas/keyboard, and mandatory fast reconnect+resync after iOS ~30s background socket suspension).
- **L5** Maintainer (verbatim, 22 Dec): «CI macos y la app, la podemos instalar sin firmar o firmada adhoc aunque sea con flightest? no planteo pagar los 100» → «si, dale!» — Closed Decision #4: Phase 2 iOS ships via a GitHub Actions `macos-latest` workflow generating an unsigned `.ipa` installed with a free Apple ID via SideStore/AltStore (no paid Apple Developer account, no TestFlight, no APNs push entitlement in v1; foreground supervision + fast reconnect/resync on app resume).
- **L6** Confirmed in Nabla: host disabled by default; no tray; default read-only pairing approval; Iroh public encrypted relays with optional custom relay (connection metadata visible to intermediaries); scoped dependencies and ODD tracking approved. No installation, publishing or app restart. Phase 3 remains deferred.
- **L7** Isolation request: «orquestas todo el desarrollo utilizando nabla el modelo de openai astra 6.3? hazlo todo en una rama nueva que no afecte main please». Worktree `feat/remote-devices` from committed `main`, copying only the untracked ODD. No merging of ongoing drawer/ACP changes. Cargo lock and profiles moved to the root, target directory preserved for desktop packaging.
- **L8** The client uses its own peer-scoped panel with shared Vue `AssistantText`, `QuestionPrompt`, translations and contracts, not the local desktop composer, file links, or process store. The workstation owns the FIFO, question stack and send admission through a one-shot local handoff. RPC only supports the closed method enum. Inbound and outbound peers use the same metadata shape; revocation removes the grant. No relay URLs from QR. History is text-only; an oversized response is refused. No offline transcript storage outside the current view. Scope applies to the whole workstation; control is as powerful as asking that workstation’s agents to act, not an OS sandbox.
- **L9** Linux: direct two-profile loopback with an inert handler, denial/replay, grant, event fanout, reconnect, downgrade/revocation, frame bounds and queue tests. Separate Vue queue test exercises send, cancellation and repeated answer against the stubbed command boundary. No live desktop-to-desktop GUI, WAN, QR camera, iOS archive, installation or handset test yet. Gate notes: `terminal-permissions.test.ts` fails with inherited graphical environment on the baseline too; clear `NABLA_SUDO_DISPLAY` only for the headless test process. Temporary CLI fixtures were flaky in parallel (including `ETXTBSY`); bounded test threads passed. See the README for acceptance steps.
- **L10** Local verification: `CARGO_BUILD_JOBS=3 RUST_TEST_THREADS=2 cargo test --workspace --locked` → 710 desktop + 8 remote passed, 3 ignored. `cargo clippy --workspace --all-targets --locked` → 7 warnings across untouched files. `env -u NABLA_SUDO_DISPLAY node --test tests/` → 477 passed (ordinary shell: 476 passed, 1 baseline failure). `npm run build`, `npm run build:mobile` and `git diff --check` passed; both Vite builds warn about chunk size. `cargo tree --locked -p nabla-mobile --target aarch64-apple-ios` verified the dependency split, not compilation with Xcode. No commit, push or external CI run at that point.
- **L11** Maintainer: «dale, prueba desktop ↔ desktop y si todo va bien haz commit y push solo de esa rama y así pulleo en un mac y saco el ipa». `CARGO_BUILD_JOBS=3 cargo build --locked -p nabla --no-default-features --bin nabla` and two `dbus-run-session -- node scripts/remote-smoke/run.mjs` runs passed. Real Tauri processes and Vue views, separate temporary XDG profiles, GTK Broadway on one Linux machine, inert NDJSON Pi. Checked QR generation and code entry, read-only default and denial, explicit upgrade, start, live text, queue cancellation, confirmation, client process shutdown during a turn, host completion without client, reconnect with the same identity and exactly one turn, and revocation. Desktop portal warnings in the headless display did not affect this flow. Repeated the L10 bounded checks with the same results. No paid inference, real profile, physical phone, WAN roaming, Xcode or external CI used. Publication authorized only for `feat/remote-devices`.
- **L12** Maintainer: «vale, mientras hacemos esto, mira en main, que a priori ahí he metido una feature nueva de tasks, la ves? la implementamos en esta rama de reomte-devices?» → «Integrar ahora una copia aislada + controles remotos (recomendado)» → «Sí, incluye también el código de Tasks en el push y sigue hasta el final.» Imported only Tasks and the request center; no unrelated uncommitted changes from `main`. `host.info.tasks` gates the new tab for compatibility. Remote devices never supply a draft, runtime, file path, permissions or automation flag. A Task's session row cannot be used with generic chat operations.
- **L13** An added two-profile test showed read-only history exposing a pending question. Fixed by passing the grant from the authenticated stream through the desktop handler; reads omit questions and Task deadlines. Two subsequent `dbus-run-session -- node scripts/remote-smoke/run.mjs` runs passed using separate Linux GTK displays and synthetic Pi: read denial and redaction, run, answer, inspect, cancel, pause, closed-run isolation, ordinary chat, client restart and revocation. `CARGO_BUILD_JOBS=3 RUST_TEST_THREADS=2 cargo test --workspace --locked`: 789 desktop + 9 transport passed, 3 ignored. `cargo clippy --workspace --all-targets --locked`: same seven existing warnings. `node --test tests/`: 509 passed without external environment overrides. Both `npm run build` and `npm run build:mobile` passed with chunk-size warnings. Mobile native build and physical-device validation remain separate.
