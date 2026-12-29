# Nabla

A desktop harness for coding agents built on [Pi](https://github.com/earendil-works/pi):
a Tauri v2 host in Rust, a Vue 3 + Tailwind webview, and one headless `pi` process per
session that the host owns, supervises and kills with the app.

Get the [latest release](https://github.com/ipepio/nabla/releases/latest) for Windows,
Linux or macOS Apple silicon. The optional [iPhone client](#linked-devices-experimental)
requires re-signing with your own provisioning profile. Desktop installers bundle Pi.

### Install and update with AltStore Classic

On your iPhone, [add the Nabla source](https://altstore.io/source/raw.githubusercontent.com/ipepio/nabla/main/altstore.json?app=com.ipepio.nabla.mobile) in **AltStore Classic** (not PAL). If the link doesn't open the app, go to **Sources → +** and paste this URL once:

```text
https://raw.githubusercontent.com/ipepio/nabla/main/altstore.json
```

Install **Nabla Mobile** from the source with AltServer reachable. New compatible releases appear in **My Apps**. Adding the source does not renew a provisioning profile: keep using **Refresh** for signing. If you previously imported the IPA manually, use the same Apple account and don't delete the app just to add the source.

## Requirements

| Tool | Version | Notes |
| --- | --- | --- |
| macOS | 13+ | Apple silicon for the packaged DMG; Xcode is required for iOS |
| [Node.js](https://nodejs.org) | 22+ | Vite and the Tauri CLI |
| [Rust](https://rustup.rs) | 1.85+ | the crate uses edition 2024 |
| [pnpm](https://pnpm.io) | 12+ | the only package manager this repo uses |
| Xcode Command Line Tools | — | `xcode-select --install` |
| [Pi](https://github.com/earendil-works/pi) | latest | `npm install -g @earendil-works/pi-coding-agent` |
| [Poppler](https://poppler.freedesktop.org) (`pdftotext`) | latest | optional: attaching a PDF reads its text locally. Without it the composer tells you what to install (`brew install poppler`) |

Verify the last one, because Nabla resolves it by name from `PATH`:

```bash
pi --version
```

## Run it

```bash
corepack enable        # ships with Node 22+
git clone https://github.com/ipepio/nabla.git
cd nabla
pnpm install
pnpm tauri dev
```

`pnpm dev` starts only the frontend and takes no arguments (any argument, like
`pnpm dev tauri`, exits with a hint); the desktop app is `pnpm tauri dev`.

The first build compiles the whole Rust dependency tree; expect several minutes.
Later runs are fast. If `cargo` is not found, load the toolchain in that shell:
`source "$HOME/.cargo/env"`.

## First run: two things to configure

Nabla is a host, not a model. Without these two it starts but cannot hold a
conversation.

1. **A provider and its key** — open Settings and add a provider with its API key.
   Nabla writes the key to Pi's own model registry; keys never enter this
   repository and are not committed anywhere.
2. **A model** — pick the model new sessions start with. The composer shows it, and
   the effort selector next to it controls how much the model thinks.

If sessions fail to start with `failed to spawn pi (pi)`, the app could not find the
binary. Launching from a terminal (`pnpm tauri dev`) inherits your shell `PATH` and
usually fixes it; a Finder-launched app does not. As a last resort set the absolute
path in `settings.json`:

```json
{ "piBinary": "/Users/you/.nvm/versions/node/v22/bin/pi" }
```

## Where your data lives

`~/Library/Application Support/com.ipepio.nabla/`

| Path | What |
| --- | --- |
| `settings.json` | your preferences, human-editable |
| `nabla.db` | SQLite index of workspaces and sessions (metadata only) |
| `sessions/*.jsonl` | the transcripts, written by Pi. These are the source of truth |
| `agents.json` | subagent profiles (written when you configure one; until then the built-in templates apply) |
| `session-agents/` | optional per-chat restrictions and model/effort choices, never transcripts |
| `permissions.json` | the current permission mode, as a projection |

Conversation content lives only in Pi's JSONL files; the database is a rebuildable
index, never a second copy. To start from zero: quit Nabla and remove that folder.

## Keyboard shortcuts

The modifier is the platform's own: `⌘` on macOS, `Ctrl` on Windows and Linux.

| Shortcut | macOS | Windows / Linux |
| --- | --- | --- |
| Search workspaces, sessions & actions (Command palette) | `⌘ K` | `Ctrl K` |
| New session (active workspace) | `⌘ N` | `Ctrl N` |
| Toggle right tools / inspector drawer | `⌘ .` | `Ctrl .` |
| Open Settings | `⌘ ,` | `Ctrl ,` |
| Zoom in | `⌘ +` | `Ctrl +` |
| Zoom out | `⌘ −` | `Ctrl −` |
| Zoom back to 100% | `⌘ 0` | `Ctrl 0` |

The zoom walks a fixed list of levels (50% → 200%) one step per press and clamps at
both ends; it is not persisted, so a fresh launch starts at 100%. What scales is the
app's own interface — the main webview. The embedded browser's panes are separate
webviews and keep the page at its own size, so an agent-driven page never jumps
because you zoomed the shell around it.

## Theming & `.env` configuration

Colors are semantic tokens defined in `src/assets/index.css` and overridable at build
time via `.env` (see [ADR 0009](docs/adr/0009-configurable-theme-tokens.md)):

- **Dark palette** (default): `VITE_COLOR_BACKGROUND`, `VITE_COLOR_FOREGROUND`,
  `VITE_COLOR_CARD`, `VITE_COLOR_PRIMARY`, `VITE_COLOR_SECONDARY`, `VITE_COLOR_TERTIARY`,
  `VITE_COLOR_ACCENT`, `VITE_COLOR_MUTED`, `VITE_COLOR_DESTRUCTIVE`, `VITE_COLOR_SUCCESS`,
  `VITE_COLOR_WARNING`, `VITE_COLOR_BORDER`, `VITE_COLOR_RING`, `VITE_COLOR_SIDEBAR`,
  `VITE_COLOR_SIDEBAR_ACCENT`, `VITE_COLOR_SIDEBAR_BORDER` (and their `*_FOREGROUND`
  counterparts).
- **Light palette**: repeat the same keys with the `VITE_COLOR_LIGHT_` prefix.
- **Radius**: `VITE_RADIUS` (shared across both modes).
- **Runtime mode switching**: Dark / Light / System can be switched at runtime in the
  topbar or Settings (System follows live OS `prefers-color-scheme` changes). Editing hex
  values in `.env` requires restarting `pnpm tauri dev` or re-running `pnpm tauri build`.
- **Brand assets**: replace images in `public/brand/` (resolved through `src/lib/brand.ts`).

## Turning capabilities on

A fresh install starts with everything optional **off**. That is the intended
baseline, not a missing feature:

| Capability | Default | Where |
| --- | --- | --- |
| Web search | off | Settings → Web search |
| Subagents | off until you turn the master switch on; with no profile saved, the five built-in templates run | Settings → Subagents |
| Permission mode | `write` — edits allowed, commands ask | the chip in the composer |

The two features ship off because both leave your machine:

- **Web search** — Settings → Web search. A SearXNG instance you name, or any public
  one if you leave the field empty. The agent gets titles, urls and snippets; the page
  itself is never opened by the search. A configured instance is used and nothing else:
  if it fails, the answer says so instead of quietly searching somewhere you did not
  name. See [your own instance](#your-own-instance) for the credentials field and the
  loopback pattern. The composer's per-turn *web search* request stays disabled until the
  SearXNG round trip is verified end to end (see below).

- **Subagents** — Settings → Subagents. One master switch, then one switch per
  profile. With it off the agent has no delegation tools at all. Turn it on and
  leave the list empty and the five built-in templates — explorer, researcher,
  worker, judge, judge-2 — are what it delegates with, already written and already
  enabled (`agents.json` stays empty; nothing is created on your behalf). The
  moment you save a profile of your own the list becomes authoritative, so a
  profile you turn off stays off and the templates never reappear beside it. The
  same templates are offered as disabled starting points for editing. Reopen
  sessions started without delegation after first enabling the global switch.
  In a desktop chat, choose **Subagents for this session** in its header or
  sidebar menu. Choose **Disabled**, or **Customize** to exclude profiles and
  change individual Pi models and reasoning levels. Saving **Use global settings**
  removes the overrides. Changes affect future delegations, not running children;
  the global master switch, role permissions and tool allowlists still apply.
  Autonomous children cannot answer approval prompts, so a shell is available
  only to profiles that explicitly list it and only in `yolo` mode.

The permission chip in the composer is the other switch worth knowing: `read` blocks
shell and file edits, `write` allows edits and asks before commands, and `yolo`
skips ordinary confirmations. Administrative actions still require explicit local
approval, even in YOLO. Review the exact command in its originating desktop chat.
**Allow once** grants only that operation; cancellation, stopping the turn or a
60-second timeout denies it. Only the operating system may ask for a password in
a separate secure window. Linked devices cannot approve these requests.

For an agent's multiple-choice question, choose **Other answer…** to type an
alternative without cancelling the turn. Enter sends it, Shift+Enter adds a line,
and Escape returns to the choices with the draft intact. Confirmations and ACP
permission lists never accept a write-in.

**The composer's `+` menu** attaches an image or a PDF, or marks a per-turn tool
request. A PDF is extracted locally by `pdftotext`, page by page, and travels with
your question; page numbers survive pages that hold nothing, and a scan (no
selectable text) is reported instead of being sent, because no OCR runs here. A tool
request — web search, the embedded browser — is one line added to that turn's prompt:
it changes no setting, runs nothing by itself, and is only offered when the
capability is really on. Both requests need the run's own tool endpoint, which
publishes the browser tools and `web_search`; the browser request additionally needs
the Browser switch in Settings → Tools, because it drives a real Chromium instance.
Web search is **not** offered yet: a switch and a bound endpoint do not prove that a
SearXNG instance answers a query, so the row stays visible and disabled with
"End-to-end search verification pending" until that round trip has been verified.
Otherwise the row stays visible, disabled, with the reason.

### Your own instance

A public SearXNG instance owes you no JSON API: most rate-limit it, some disable it.
Pointing Settings → Web search at your own instance is the reliable path, and the two
fields are deliberately independent: the switch turns the capability on, the instance
says where the query goes.

| Field | What |
| --- | --- |
| SearXNG instance | `https://searx.example`, or a bare `searx.example` (the scheme is added) |
| Access key / user:password | Optional. `user:password` → HTTP Basic auth; any other value → `Authorization: Bearer <value>`; empty → no header at all |

**The credential travels to that instance and to nothing else.** When no instance is
set, the search walks the public list — servers you never named — and those requests
carry no credentials, so a secret can never leak to a third party through the
fallback. Both text fields are written when you leave the field or press Enter, not on
every keystroke.

It is stored **unencrypted** in `settings.json`, beside the rest of your preferences:
the same file, the same trust level (anything running as your user can read it), no
keychain and no new crypto machinery. If that is not acceptable for a given token,
keep the instance unauthenticated on your machine and reach it over loopback instead.

**The loopback-only pattern** (what a self-hosted setup should look like):

1. Run SearXNG on `127.0.0.1:8888` and do not publish the port beyond the machine —
   no public reverse proxy, no `0.0.0.0`.
2. Enable its JSON API (`search: formats: [html, json]` in `settings.yml`).
3. In Settings → Web search, set the instance to `http://127.0.0.1:8888` and leave the
   credentials field empty: nothing leaves the machine, so nothing needs a secret.
4. If you do put an authenticating proxy in front of it, the 401 the instance answers
   now names the credentials in the error the agent reads, instead of blaming the JSON
   API.


## Linked devices (experimental)

Nabla stays local unless you opt in. In **Settings → Linked devices**, enable the host, give it a recognizable name and choose **Pair a device**. On a second Nabla open **Remote workstations → Devices**, enter a device name, then paste the private pairing code or scan the QR on mobile. Compare the full device ID before approving on the host. The five-minute invitation can be used once; generate a new one if it fails. Linking grants access in one direction only.

- **Read only** (default) includes the workstation's conversations across **all** workspaces, including any sensitive text in those conversations. **Control** additionally runs agents, changes session models and answers eligible questions. An agent runs with the host's local permissions; do not grant control to an untrusted device, especially in YOLO mode. Remote calls cannot directly invoke OS elevation, edit provider keys, open PTYs or write settings. This is not a sandbox for the agent.
- **On desktop**, choose a computer and workspace in **Remote workstations**, then **Show in sidebar**. Repeat for other workspaces. Collapse **Local workspaces** or individual computers independently. Open a remote session in the main chat; the header identifies its computer and access level. **Hide from sidebar** removes only the shortcut. Sessions keep running on the host. The layout remembers workspace IDs and labels, not conversations, drafts or grants.
- **Workspace → Tasks** on the host owns definitions, schedules, tool permissions and the run journal. In **Remote workstations**, select a linked workstation and workspace, then **Tasks**. Read-only devices see status and assistant results, not the expanded task prompt or pending approval text. Results can still contain sensitive information. Controllers may confirm a manual run, pause a definition, cancel a run or answer an eligible question. Pausing does not cancel live work. Creating, editing, reactivating and deleting automation stay local. Both apps must support Tasks; older hosts show only Sessions. See [Tasks](docs/plans/tasks.md).
- To revoke an incoming device, use **Revoke** on the workstation. **Unlink** on a client forgets an outgoing connection. Neither action rolls back actions already accepted on the workstation. Keep the workstation awake and Nabla open. Closing a client does not stop the workstation agent.
- Iroh handles encrypted QUIC connections, discovery and fallback relays. Public discovery/relay services can observe connection metadata. An optional HTTPS relay replaces the default relay map, not the discovery service. A network that blocks both routes can prevent access. The identity key and paired device grants live in `remote-identity.key` and `paired-devices.json` under app data. Keep both private; never share them between machines.

**Development:** run `cargo test --workspace --locked`, `cargo clippy --workspace --all-targets --locked`, `node --test tests/`, `npm run build` and `npm run build:mobile`. The workspace lockfile is `Cargo.lock`; desktop artifacts still land in `src-tauri/target`. The iOS workflow (`.github/workflows/ios.yml`) generates the Xcode project on macOS, builds without Apple credentials and packages an **ad-hoc IPA for re-signing**. A stock iPhone requires signing before installation. Use a personal provisioning profile with a compatible signing tool and renew it before expiry. No push or continuous background execution is promised.

**Maintaining the AltStore source:** `.github/workflows/altstore.yml` follows successful Release runs and manually published stable releases. It reads GitHub's latest release, verifies the public IPA's size, digest and signature, and extracts version, build, minimum OS, entitlements and privacy descriptions. It updates only `altstore.json` on `main`, newest first. The workflow can also be run manually after a retry. A changed binary needs a new build or version. Do not remove old IPA assets while the feed references them. To reproduce on a Mac from `main` without writing the live feed:

```sh
python3 -B -m unittest discover -s tests -p test_altstore.py
scratch=$(mktemp -d)
gh api repos/ipepio/nabla/releases/latest > "$scratch/release.json"
python3 -B scripts/altstore.py "$scratch/release.json" > "$scratch/next.json"
diff -u altstore.json "$scratch/next.json"
```

**Manual acceptance:** use disposable profiles on two machines, pair with read access, verify a control call is denied, upgrade on the host, then start a test chat. Compare the stream, approve one ordinary question, disconnect during a turn, reconnect and check history and queue without repeating the send. Revoke during streaming and verify reconnection fails. Repeat on a physical iPhone, including camera permission denial, switching Wi-Fi to cellular, locking/unlocking and a workstation restart. Check multicast discovery separately from relay reachability: Apple may restrict raw multicast on a free profile.

**Desktop smoke (Linux, opt-in):** with Node 24+, `broadwayd` and `dbus-run-session`, run the following from the repository root with port 1420 free:

```sh
CARGO_BUILD_JOBS=3 cargo build --locked -p nabla --no-default-features --bin nabla
dbus-run-session -- node scripts/remote-smoke/run.mjs
```

This opens two real Tauri processes on virtual GTK displays with private temporary profiles. The Pi fixture only speaks NDJSON and writes synthetic conversations and Task results. Unlike the offline unit tests, the smoke can use public Iroh discovery and relays. It also mounts the phone UI on the isolated client to test workspace admission and model selection over real remote RPCs. The smoke supplies a temporary root instead of invoking a native system picker. It checks read denial, folder grant and removal, duplicate registration, model readback after stop, Task question privacy, manual runs, cancellation, pause, closed-run isolation, explicit control, streaming, a queued item, approval, client process restart during the turn, history recovery and revocation. It does not test a second physical network.

**On iPhone:** the home screen shows up to three recent conversations from the last connected workspace. `last-workspace.json` on the phone stores only the peer and workspace IDs, never titles or messages. Open **…** on a computer to inspect its ID or confirm unlinking. Swipe from the left edge to go back and pull down at the top to refresh. Refresh never resends a command. The model and reasoning picker is beside Send. Tap the queue count to expand it, or long-press a reply for its actions. Pending confirmations have separate accept and reject buttons with no default. The Tasks badge counts runs awaiting input on the displayed page; `+` indicates additional pages, not an exact total. Cancelling a run is separate from dismissing a question.

**Changing a model (#13):** in a linked conversation with Control, tap the model beside Send. The phone loads enabled, visible models from the workstation before opening the native selector. It only confirms a switch when the session reports the selected provider and model ID. The workstation's default for other conversations stays unchanged. If no alternatives appear, enable a model in the computer's provider settings, then reload the catalogue on the phone. A running process is not necessarily a busy turn.

**Opening a workspace (#14):** update both ends. On the computer, go to **Settings → Linked devices → Devices with access**, grant **Control**, then **Choose a folder to allow** and confirm it for that device. Control by itself does not grant folder access. On the phone, tap the folder button next to Workspace, browse an allowed root or its visible subfolders, and choose **Open this folder in Nabla**. This registers an existing directory, never creates files or starts an agent. The workspace is immediately selected on the phone and appears in the computer's sidebar. Opening it again preserves its alias and ID.

- A computer can allow up to eight folders per device. Remove an individual grant there; downgrading to Read, revoking or re-pairing clears that device's grants. Grants are local inbound policy in `paired-devices.json`. A moved or replaced root must be selected again. Remove grants before downgrading to a desktop build that predates the new policy format.
- The picker returns names, not absolute paths or files. It excludes dot-prefixed subfolders and symbolic links, limits traversal to 16 levels and scans at most 4,096 entries per directory, returning 64 names per page. This permission limits the **picker**, not the OS rights of an agent. Added workspaces remain visible to all linked devices under the workstation-wide trust policy, even if folder access is later revoked.

**iPhone settings:** the gear opens phone-only language, theme, text size, device authentication and optional generic local notices. Device authentication uses Face ID, Touch ID or the iPhone passcode. Notifications are best effort while the process can receive events, not remote push. Linking grants no access to phone audio or the other machine's settings file.

**On-device voice:** open **Settings → Voice** before pairing or while connected. Download a Moonshine Tiny model for dictation (Spanish or English) and either Kokoro 82M or Phonon 40M Multilingual (Q8) for reading, then select an installed model and voice. Phonon uses the desktop's 31 curated Spanish and English voices. Its model (~75 MB, CC BY-NC 4.0) and one matching voice download on request; additional packs download individually. The first download uses Hugging Face; speech then runs locally. The phone cache is independent of the desktop and iOS can reclaim it. Open a model to search its voices, filter by language or installed status, and preview or remove packs. The storage view counts installed files including packs. Dictation captures at most 30 seconds in memory; review the transcript before sending. The level indicator receives only a peak value. Opening Settings cancels chat dictation and playback without discarding typed text. Playback and dictation are interrupted when leaving the app. No audio is sent to the workstation. Try the voice previews in airplane mode after installation. Custom imports and the larger desktop models are not in the iPhone catalog.

**Unsigned iPhone build on a Mac:** use Xcode with the iOS SDK and an installed simulator runtime, XcodeGen, CocoaPods, stable Rust, Node 24 and the project's pinned pnpm. Run from the repository root. Generate icons and initialize the native project on first checkout. Run `prepare-ios.mjs` after each initialization and after icon or native framework changes: it replaces the template icon in the actual Apple catalog and regenerates the linker inputs.

```sh
pnpm install --frozen-lockfile
rustup target add aarch64-apple-ios
cd mobile
npm run tauri -- icon ../src-tauri/icons/icon.png --output src-tauri/icons
npm run tauri -- ios init --ci
node ../scripts/prepare-ios.mjs
npm run tauri -- ios build --ci --no-sign
find src-tauri/gen/apple -name '*.ipa'
```

## Checks

```bash
pnpm run build                        # frontend gate: vue-tsc --noEmit + vite build
node --test tests/                    # Node tests for the pure modules and composables

cd src-tauri && cargo test            # Rust tests
cd src-tauri && cargo clippy          # Rust lint
```

The `tests/` files are the frontend's unit tests, run by Node's own runner; a screen still has to be
looked at by hand in `pnpm run tauri dev`.

### Frontend performance & optimization

The webview is structured to keep cold startup and long transcripts responsive:

- **Code-splitting (`defineAsyncComponent`)**: non-startup surfaces — `SettingsDialog`
  and its heavy sub-sections (`McpSection`, `SubagentsSection`, `ProviderModelsEditor`,
  `AccountsSection`, `ProviderForm`), `CommandPalette` (`⌘K`), `SubagentView`, and
  `TerminalTool` (xterm.js) — are split into lazy chunks loaded only on first open.
  Keep new heavy dialogs or tools behind `defineAsyncComponent` so `dist/assets/index-*.js`
  stays well under Vite's 500 kB threshold (~298 kB / ~81 kB gzip).
- **CSS containment & off-screen skipping**: settled turns in `TurnGroup.vue` use
  `content-visibility: auto` with `contain-intrinsic-block-size: auto 12rem`, and the
  right tools drawer (`ResizableAside.vue`) uses `contain: layout style` so pane reflows
  do not force full-document layout passes.
- **Compositor-friendly, reduced-motion-safe animations**: entry and disclosure
  transitions animate only `opacity` and `translate` via `@starting-style` and
  `transition-behavior: allow-discrete`, respecting `prefers-reduced-motion`.
- **Lean dependencies**: stick to `@lucide/vue` (single icon package) and avoid adding
  redundant UI libraries. Verify bundle impact with `pnpm run build`.

### Rust build cache and dev diagnostics

`src-tauri/target/` is a rebuildable Cargo cache, not the installed app or your
sessions. Check it with `du -sh src-tauri/target`. Desktop builds only produce the
Rust library the executable links, not mobile FFI libraries. Dev builds keep
file/line backtraces and incremental compilation, but omit full variable debug
information. For a debugger session that needs locals, use
`CARGO_PROFILE_DEV_DEBUG=2 pnpm tauri dev` (expect larger artifacts).

On one macOS checkout, a fresh `cargo build` used 1.4 GiB, or 2.2 GiB after tests
and Clippy. These are observations, not limits. Changing profiles does not remove
old artifacts. To reclaim the old cache, stop `pnpm tauri dev` and other Cargo
jobs, then run `(cd src-tauri && cargo clean)`; the next build will be cold.

For first-click queue problems or an embedded browser that opens blank, watch
the terminal running `pnpm tauri dev`. Debug traces report queue decisions and
native view creation/cleanup. A visible Browser tab alone does not mean its
native view is ready. These diagnostics are not a release logging feature.

## Build a desktop app

```bash
pnpm run tauri:build:standalone
# On Apple silicon, build and verify the ad-hoc signed disk image instead:
pnpm run tauri:build:macos-dmg
```

Bundles land in `src-tauri/target/release/bundle/`. The macOS application has an
ad-hoc signature, not Apple notarization. Verify your download against the release's
`SHA256SUMS` before opening it.

## What to try, and what will bite you

Worth exercising: paste a screenshot into the composer (or drop one on it) and ask a
question about it; attach a PDF from the `+` menu and ask which page each conclusion
appears on; queue a second question while a turn runs and watch it keep its own
attachments; delegate to a subagent and watch its session appear nested under the
chat that started it; open that child and watch it work, read-only; stop the parent and
see the children die with it; ask the agent to drive the embedded browser pane.

Changes to the subagent master switch need a fresh session. Desktop updates use
GitHub Releases; the sideloaded iPhone client must be re-signed separately.

### Built-in capabilities

- **Word export (`export_docx`)**: pure-Rust Markdown → `.docx` MCP tool (native headings,
  lists, links, tables; offline, never overwrites an existing file).
- **Browser viewport snapshot (`screenshot`)**: MCP tool returning a structured visual map
  of the embedded browser's visible viewport (geometry, headings, interactive controls).
- **Workspace & session management**: rename workspaces and sessions inline, and copy any
  conversation as clean Markdown from the chat header.
- **Live session metrics**: estimated context window usage (`~tokens / limit`) and live
  turn elapsed timer in the header.
- **Native OS notifications**: desktop alerts when Nabla is in the background and a turn
  finishes or the agent asks a question.
- **Full-text search (`⌘K` / `Ctrl+K`)**: rebuildable SQLite FTS5 index over Pi's JSONL
  transcripts alongside workspace, session and action search.
- **Local prompt skills (`/`)**: drop `.md` templates (with optional `name:`/`description:`
  YAML frontmatter) into `<config_dir>/skills/` or `<workspace>/.nabla/skills/` to invoke
  them from `/` in the composer.

## Documentation

- [AGENTS.md](AGENTS.md) — the working contract: architecture map, non-negotiable rules
- [CONTENTS.md](CONTENTS.md) — the index of deep-dives under `docs/`
- [docs/adr/](docs/adr/) — architecture decisions, including the security baseline
- `odd/tasks/` — feature specifications and their logs

## License

Apache License 2.0 — see [LICENSE](LICENSE).
