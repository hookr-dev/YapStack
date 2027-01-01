# Development Guide

## Prerequisites

- Rust, pinned in `rust-toolchain.toml` (rustup installs the pinned version automatically). The `sync` feature also needs `nightly-2023-10-05` for the vendored cr-sqlite bundle: `rustup toolchain install nightly-2023-10-05`. To build `crates/yapstack-sync` for iOS, add the iOS targets to both toolchains: `rustup target add aarch64-apple-ios aarch64-apple-ios-sim`, and again with `--toolchain nightly-2023-10-05`.
- Node.js 24 (CI uses 24; the frontend tests need `node:sqlite`)
- pnpm

### macOS-specific
- Xcode Command Line Tools (provides clang/clang++)
- On Apple silicon, Swift 6.2+ (Xcode 26 or its Command Line Tools): the sidecar build script turns on the `fluidaudio` feature there, and its `build.rs` runs `swift build`. CI and release builds pin Xcode 26.6.

## Setup

```bash
pnpm install
```

## Common Commands

### Development
```bash
pnpm dev                          # Run the full app (= pnpm tauri dev)
pnpm tauri dev -f sync            # Full app with the desktop sync feature
pnpm dev:frontend                 # Vite dev server only (no Tauri)
```

Every `tauri dev` runs `beforeDevCommand`, which rebuilds the dev sidecar (`./scripts/build-sidecars.sh --dev`, a no-op cargo build when nothing changed) and then starts vite. `tauri dev` gives the dev server 180 s to come up, so on a cold `target/` run `./scripts/build-sidecars.sh --dev` once first. On macOS this means `tauri dev` needs a working sidecar toolchain (on Apple silicon, Swift 6.2+ / Xcode 26 for `fluidaudio`); there is no env var to skip the rebuild. On Windows, `tauri.windows.conf.json` keeps `beforeDevCommand` at plain `pnpm dev` (the script is bash), so build the sidecar yourself there.

### Build
```bash
cargo build --all                 # Build all Rust crates
cargo build -p yapstack-audio        # Build a specific crate
cargo build --release --all       # Release build
```

### Test
```bash
pnpm test                         # Run all tests (Rust + frontend)
pnpm test:frontend                # Frontend only (vitest)
pnpm test:rust                    # Rust only (cargo test --all)
pnpm test:watch                   # Frontend watch mode

# Targeted Rust tests
cargo test -p yapstack-audio                 # Single crate
cargo test -p yapstack-audio -- ring_buffer  # Specific module
cargo test -p yapstack-audio -- --ignored    # Hardware-dependent tests
```

On Windows, set the test runner described at the top of `scripts/windows-test-runner.ps1` first. Without it, the desktop tests fail to start with `STATUS_ENTRYPOINT_NOT_FOUND`.

### Lint & Format
```bash
pnpm lint                         # Rust fmt + clippy + ESLint (all at once)
pnpm typecheck                    # TypeScript type checking

# Granular
cargo fmt --all -- --check        # Check Rust formatting
cargo fmt --all                   # Fix Rust formatting
cargo clippy --all -- -D warnings # Rust lints
pnpm --filter @yapstack/desktop lint         # Frontend linting only
```

### Scoped verification (inner loop)
```bash
pnpm check:changed            # checks for the diff vs the merge-base with origin/main, plus local changes
pnpm check:changed --dry-run  # print what it would run and why
```
Frontend changes run the desktop package's typecheck, ESLint and vitest. Rust changes run `cargo build`, `test` and `clippy` for the touched crates and the workspace crates that depend on them, plus `cargo fmt --all -- --check`; a Rust path outside any crate (`Cargo.lock`, `rust-toolchain.toml`, `vendor/`, a workflow) runs the whole workspace. Every run starts with the mechanical checks (`pnpm check:repo`: the path-scope test, `check-tauri-versions`, `check-lockfile-singletons`, `check-ledgers`), which `pnpm check` also runs. CI's path filter uses the same table.

### Full Verification (run before committing)
```bash
pnpm check
# Expands to: cargo build --all && cargo test --all && cargo fmt --all -- --check
#   && cargo clippy --all -- -D warnings && pnpm --filter @yapstack/desktop check
#   (which runs tsc --noEmit && eslint . && vitest run)
```

## Dev Rig (no mic, model or AI key)

### State gallery

`pnpm dev:frontend`, then open `http://localhost:5173/?window=gallery`. The page renders the real components in each named state, in light and dark: the dictation bubble, the recording indicator and beacon, title bar status, connected AI apps, live insights, session list empty states, the seeded session and dictation lists, the Stats page, and toasts. It runs in a plain browser with no Tauri.

- Each state is a row in `apps/desktop/src/dev/gallery/states.tsx`, and its anchor id (`#bubble-error`) is stable. A state renders alone at `?window=gallery&state=<id>&theme=<light|dark>`, so its store and events can't leak into another state's.
- `dev/gallery/ipc.ts` stands in for the Tauri runtime with `@tauri-apps/api/mocks`. Events round-trip in-page, `db_select` list queries read from the fixture library, a state's `commands` answer other commands by name, and every other command resolves to null.
- A state only reached by clicking has a `drive` that clicks its way there after mounting. The frame counts as ready once it's done.
- `dev/gallery/library.ts` is the seeded library: sessions, segments, notes and dictations, timestamped relative to now.
- The gallery is DEV-only. `main.tsx` imports it behind `import.meta.env.DEV`, so `vite build` drops it.
- When you add a component state, add a row. `dev/gallery/gallery.test.tsx` mounts every row, so a state that stops rendering fails `pnpm check`.

### Gallery screenshots

```bash
pnpm gallery:screenshots                    # every state, light and dark
pnpm gallery:screenshots --only bubble-     # ids containing "bubble-"
pnpm gallery:screenshots --url http://localhost:5173   # reuse a running dev server
```

`scripts/gallery-screenshots.mjs` starts its own Vite server on a free port, then writes `<id>.<theme>.png` to the gitignored `gallery-screenshots/`. Playwright isn't a dependency: the script runs through `npx -p playwright`, with the installed Google Chrome. Set `GALLERY_BROWSER_CHANNEL=` (empty) to use Playwright's own Chromium (`npx playwright install chromium`). Attach the PNGs to UI PRs as evidence and for copy review. They are not pixel-diff assertions.

### Fake AI server

```bash
pnpm fake-ai                                # http://127.0.0.1:8787/v1, mode ok
pnpm fake-ai --mode 401 --port 8788
pnpm fake-ai --text "Scripted reply" --delay 2000
curl 'http://127.0.0.1:8787/__fake/mode?set=timeout'   # switch modes while it runs
```

`scripts/fake-ai-server.mjs` is an OpenAI-compatible server with `/v1/models` and `/v1/chat/completions` (streaming too). Add it as a connection with base URL `http://127.0.0.1:8787/v1` and any key. Modes: `ok`, `empty` (an empty reply), `401` (bad key), `404` (wrong base URL), `model-missing` (models list, but chat says the model doesn't exist) and `timeout` (never answers).

## Feature Flags

### yapstack-transcription-sidecar
```bash
# Engine
cargo build -p yapstack-transcription-sidecar --features parakeet               # Parakeet (pulls ort + parakeet-rs)

# Add accelerators
cargo build -p yapstack-transcription-sidecar --features parakeet,webgpu        # Parakeet + ORT-WebGPU EP (what the script builds on Intel macOS and Windows)
cargo build -p yapstack-transcription-sidecar --features parakeet,webgpu,fluidaudio # + the CoreML runtime (what the script builds on Apple silicon; Swift 6.2+ / Xcode 26)

# Default features
cargo build -p yapstack-transcription-sidecar                                   # = parakeet
```

| Feature | Purpose |
|---------|---------|
| `parakeet` | Parakeet TDT v3 via parakeet-rs + ONNX Runtime. Also enables Sortformer speaker diarization (parakeet-rs ships it under the `sortformer` sub-feature, which `parakeet` enables). |
| `webgpu` | Adds the ORT-WebGPU execution provider for Parakeet (Metal under the hood on macOS, Dawn → D3D12 on Windows). Compiled into both the macOS and Windows sidecars, and selected by `Auto` on both since Gate C passed (ADR 0004); EP-init failure falls back to CPU with an honest `accel` label. Set `YAPSTACK_PARAKEET_ACCEL=cpu` to force CPU. |
| `fluidaudio` | Parakeet on CoreML / the Neural Engine through FluidAudio (ADR 0008). On Apple silicon `build.rs` builds `swift/YapFluidAudio` at the versions in its `Package.resolved` (`--force-resolved-versions`), links it statically for macOS 14.0 and sets `cfg(fluidaudio_linked)`; on any other target it does nothing. The runtime is picked from the model folder: `*.mlmodelc` bundles load on CoreML (always `Encoder_v2`), ONNX files on ORT. A CoreML folder on a build without it is a load error. The label is `ane` only when the encoder's `MLComputePlan` puts its conv/matmul/linear ops on the Neural Engine (`accel_partial` if some aren't), `cpu` when none are, `coreml` when there's no plan (macOS before 14.4). Shipped in the Apple-silicon sidecar; the int8 ONNX bundle keeps loading on ORT, so nothing changes until a CoreML model folder is installed. A CoreML model's first load compiles it for the Neural Engine and can take a minute or more, so the host gives a model load 180 s, and the first engine query after spawn that load budget on top of its own. The compiled copy is cached per OS build under `~/Library/Caches/<bundle id or, unbundled, sidecar name>/com.apple.e5rt.e5bundlecache/`, and the host prunes other OS builds' copies at startup (ADR 0008 amendment). Real-model tests: `YAPSTACK_TEST_FLUIDAUDIO_DIR=<dir> cargo test -p yapstack-transcription-sidecar --features fluidaudio -- --ignored a_coreml`. |

Parakeet is the only engine (ADR 0005). A `--no-default-features` build has no engine compiled in, and every IPC request returns `no transcription engine compiled in`. The sidecar defaults to `--engine parakeet`; an unknown `--engine` value is a startup error (exit code 2). The dispatcher in `main.rs` is engine-agnostic.

### Runtime env vars (sidecar)

- **`YAPSTACK_PARAKEET_ACCEL=auto|cpu|webgpu`** — selects the Parakeet ORT execution provider. Default `auto` resolves per model graph and platform: graphs whose heavy ops all run on WebGPU (the fp32 export) use WebGPU everywhere; the default int8 bundle (dynamic quantization, ~20% of heavy ops on WebGPU) runs on CPU on macOS, where WebGPU measured half CPU speed, and on WebGPU on Windows, where Gate C measured it faster than CPU. The placement table and policy live in `gpu_placement` / `resolve_auto` in `engines/parakeet.rs`. On an M5 Pro, int8 ran at 32.9× realtime on CPU vs 16.9× on WebGPU (2026-10-31). An explicit value is honored regardless of the model, so `webgpu` still attempts WebGPU on int8 for comparison. For a CoreML model folder (`fluidaudio` builds), `auto` runs on the CPU and Neural Engine, `cpu` on the CPU alone, and `webgpu` is a load error.
- **`YAPSTACK_PARAKEET_THREADS=N`** — overrides the Parakeet ORT intra-op thread count (for benching). Default: physical cores capped at 8 (`hw.physicalcpu` on macOS, `GetLogicalProcessorInformationEx` on Windows), 4 when unknown; 8 measured fastest on an 18-core M5 Pro. Intra- and inter-op spinning are off; inter-op threads are 1.
- **`RUST_LOG`** — standard tracing override. Default sidecar filter is `info,yapstack_transcription_sidecar=debug`; default desktop filter is `info` with `yapstack_desktop`, `yapstack_sync_client`, `yapstack_transcription`, the frontend bridge and the sidecar at `debug` (so every sync trace line lands in the log file), `yapstack_audio` at `info`, and `warn` for noisy upstream deps (`tao`, `wry`, `hyper`, `reqwest`). Example: `RUST_LOG=debug,ort=warn npm run dev`.

System audio capture is always compiled in via cpal loopback — no feature flag needed. Available on macOS (CoreAudio) and Windows (WASAPI). On Linux, `SystemAudioCapture::is_available()` returns false at runtime. On Windows, WASAPI loopback delivers zero packets during system silence (no audio playing) — this is normal, and the ring buffer counts that time as silence.

## Building the Sidecar

The sidecar is a standalone binary that must be built separately and placed in `apps/desktop/src-tauri/binaries/` for Tauri to bundle it.

```bash
# Build every sidecar worker for the current platform
./scripts/build-sidecars.sh

# Build only the transcription sidecar for specific targets
./scripts/build-transcription-sidecar.sh aarch64-apple-darwin x86_64-apple-darwin
```

This builds with `--release` and the per-target features (`parakeet,webgpu,fluidaudio` on Apple silicon, `parakeet,webgpu` on Intel macOS and Windows, `parakeet` otherwise) and copies the binary to the binaries directory with the Tauri naming convention: `yapstack-transcription-sidecar-{target-triple}`. `--dev` builds debug and also mirrors the binary and Dawn dylib to `target/debug/`, where `tauri dev` looks for them.

Every copy goes to a temp name and is renamed into place. A plain `cp` over an existing Mach-O keeps its inode, and macOS keeps the old code signature cached for it (always while the old binary is running), so the new one is SIGKILLed at exec (exit 137, no output). On macOS the script then smoke-launches each staged binary with `--model /nonexistent` and fails if it died from a signal.

The CoreML compile cache (ADR [0008](adr/0008-fluidaudio-coreml-mac-default.md)) is `~/Library/Caches/dev.yapstack.app/com.apple.e5rt.e5bundlecache/` for the installed app but `~/Library/Caches/yapstack-transcription-sidecar-<triple>/com.apple.e5rt.e5bundlecache/` (keyed by process name) for an unbundled dev sidecar, so dev and installed builds each compile a model once. Delete that `com.apple.e5rt.e5bundlecache/` directory (or its parent) to force a cold first load.

### yapstack-mcp

`./scripts/build-sidecars.sh` also runs `./scripts/build-mcp-server.sh`, which builds the agent server (ADR 0009) and stages it as `binaries/yapstack-mcp-{target-triple}`. It takes the same `--dev` flag and target arguments. On the host's own target it smoke-launches the staged copy: it sends MCP `initialize` with an app dir that can't exist and fails unless the server answers as `yapstack`.

Every Rust build of the desktop crate needs both files staged, because tauri-build checks each `externalBin` path. In a fresh worktree, run `./scripts/build-mcp-server.sh --dev` once. tauri-build also copies each staged binary to `target/<profile>/<name>`, the path where cargo writes the `yapstack-mcp` binary that its stdio tests spawn, so stage a real build there, never an empty placeholder.

The `tauri.conf.json` has `externalBin` configured to bundle `binaries/yapstack-transcription-sidecar` and `binaries/yapstack-mcp`. On macOS the bundler signs both with the app's identity and the hardened runtime, and notarization covers the whole `.app`. On Windows the NSIS installer puts both next to `YapStack.exe`.

## Building the iOS Rust library

`crates/yapstack-mobile-ffi` exports Rust crates to the iOS app through UniFFI. Cargo features choose what a build carries: `polish` (only `yapstack-polish`, for the keyboard extension) and `full` (for the app: polish plus `yapstack-schema`, `yapstack-library` and the library writes, so the phone keeps its library in the desktop's `yapstack.db` schema). A third, `sync`, is `full` plus cr-sqlite, so the app can also write a library turned into a synced database. The script's `full` build uses it. The keyboard's build never links sync, crypto or cr-sqlite; check with `cargo tree -e normal -p yapstack-mobile-ffi --features polish`.

```bash
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
rustup toolchain install nightly-2023-10-05 --profile minimal \
  --target aarch64-apple-ios,aarch64-apple-ios-sim   # cr-sqlite, for full
./scripts/build-ios-ffi.sh          # polish: apps/ios/Packages/YapPolish
./scripts/build-ios-ffi.sh full     # full: apps/ios/Packages/YapLibrary
./scripts/check-ios-ffi-size.sh     # linked size of each; fails if polish passes 3 MB
```

The script builds release static libraries for both targets (at the app's iOS 26.0 deployment target), generates the Swift bindings with the crate's `uniffi-bindgen` binary (feature `bindgen`), and writes the XCFramework plus the generated Swift into the build's package: `YapPolish/YapStackMobileFFI.xcframework` and `Sources/YapPolish/yapstack_mobile_ffi.swift`, or `YapLibrary/YapStackMobileFFIFull.xcframework` and `Sources/YapMobileFFI/yapstack_mobile_ffi.swift`. All are gitignored. The full build's C module, header folder and archive have their own names, so Xcode can process both XCFrameworks in one build. It honours `CARGO_TARGET_DIR`.

`check-ios-ffi-size.sh` links each archive into a minimal arm64 program that keeps every exported function, with `-dead_strip`, then `strip -x`, and reports the bytes over an empty program built the same way. The archive's own size counts all of Rust's standard library and says little.

## Building the DMG

```bash
# Standard DMG build (builds sidecar + Tauri app + packages DMG)
./scripts/build-dmg.sh
```

### Environment Variables for Builds

| Variable | Required | Set by | Purpose |
|----------|----------|--------|---------|
| `APTABASE_KEY` | Yes (prod builds) | `.env` (local) or GitHub Secrets (CI) | Analytics API key, read at compile time via `option_env!()` |
| `APPLE_SIGNING_IDENTITY` | Yes (macOS DMG) | `.env` (local) or GitHub Secrets (CI) | Code signing identity for macOS |

Copy `.env.example` to `.env` and fill in your values for local builds.

## Workspace Dependencies

All shared dependencies are defined in the root `Cargo.toml` under `[workspace.dependencies]`. Crates reference them with `{ workspace = true }` and can add extra features:

```toml
# In a crate's Cargo.toml:
tokio = { workspace = true, features = ["process"] }  # adds features on top of workspace definition
```

Current workspace deps: `cpal`, `serde`, `serde_json`, `thiserror`, `tokio`, `tracing`, `hound`, `tempfile`, `reqwest`, `sha2`, `futures-util`, `tracing-subscriber`.

## TypeScript Type Generation

Rust types tagged with `#[specta::specta]` on Tauri commands are automatically exported to `apps/desktop/src/lib/types.ts` via `tauri-specta` during debug builds. This file is auto-generated and excluded from `tsconfig.json` type checking.

The DTO pattern keeps `specta::Type` out of library crates:
- Domain types in `yapstack-common`, `yapstack-audio`, etc. use only `serde`
- DTOs in `commands/*.rs` derive `specta::Type` and implement `From<DomainType>`

## Frontend Dependencies

Key frontend dependencies beyond React 19 + Vite:
- **Zustand** — State management with `persist` middleware for settings (version 23, with migrations — see `docs/API_REFERENCE.md` for the full v0→v23 history)
- **rusqlite** (repo-owned command backend, `db_service.rs` + `lib/db-backend.ts`) — SQLite persistence for sessions, segments, notes, folders in `src/lib/db.ts`; cr-sqlite is loaded per connection only when the `sync` feature is on
- **sonner** — Toast notifications for user feedback
- **shadcn/ui** — Component library (button, card, tabs, select, popover, alert-dialog, dialog, dropdown-menu, context-menu, tooltip, slider, input, textarea, command, sheet, etc.)
- **Tauri API** — `@tauri-apps/api` for IPC, events, and path resolution
- **Tiptap** — Rich text editor (`@tiptap/react`, `@tiptap/starter-kit`, `@tiptap/extension-placeholder`, `@tiptap/pm`) for notes
- **react-resizable-panels** — Split pane layout for transcript + notes side-by-side
- **@dnd-kit** — Drag-and-drop (`@dnd-kit/core`, `@dnd-kit/sortable`, `@dnd-kit/utilities`) for session → folder organization
- **cmdk** — Command palette (Cmd+K search)
- **vaul** — Drawer component
- **Radix UI** — context-menu, dialog, tooltip, dropdown-menu, slider, collapsible (via shadcn wrappers)
- **openai** — OpenAI SDK (v6) for AI chat completions and tool calling. Used with `dangerouslyAllowBrowser: true`.
- **marked** — Markdown to HTML conversion for AI-generated notes content
- **react-markdown** — Renders AI chat message content as markdown in `AIChatMessage`
- **@tauri-apps/plugin-global-shortcut** — Global keyboard shortcuts (work when app is unfocused)
- **@tauri-apps/plugin-dialog** — Native file/folder picker dialogs
- **@tauri-apps/plugin-fs** — File system access from frontend
- **@tauri-apps/plugin-opener** — Open files/URLs with system default handlers
- **@aptabase/tauri** — Privacy-first analytics (no user IDs, no fingerprinting). Typed wrapper in `src/lib/analytics.ts`.
- **lucide-react** — Icon library used throughout the UI

## Frontend Architecture

### Component Tree
```
App (routes by ?window= param: main → MainApp, dictation → DictationPill, insight → InsightCard; ambient.html and tray-panel.html are their own entries)
├── MainApp (close-to-minimize: hides on X, Cmd+Q still exits)
│   └── TooltipProvider
│       └── DndContext
│           └── AppLayout
│               ├── AppSidebar (navigation, folders, create session/note)
│               │   ├── FolderItem (draggable folder with context menu)
│               │   └── RecordingBeacon (pulsing indicator during capture)
│               ├── Main content
│               │   ├── StatusBar + Search/AI buttons
│               │   ├── SetupBanner (engine status)
│               │   ├── NoteCardList (grid of session/note cards)
│               │   │   ├── NoteCard (draggable, with pin/folder badges)
│               │   │   └── DictationHistoryList (when filter = dictation)
│               │   │       └── DictationFeedEntry (per-row, uses useDictationEntry hook)
│               │   ├── DictationTrayItem (sidebar tray; also uses useDictationEntry)
│               │   ├── NoteDetailView (session detail)
│               │   │   ├── SessionHeader (title, badges, actions dropdown)
│               │   │   ├── AudioPlayer (play/pause, seek, speed control — parts-aware seeking)
│               │   │   ├── AutoTagSuggestions (folder suggestion chips during recording)
│               │   │   ├── ResizablePanelGroup (split pane)
│               │   │   │   ├── ChatView (transcript bubbles, supports diarized speaker grouping)
│               │   │   │   │   └── EditableSegment (context menu: edit, copy, hide, delete; also used as read-only bubble)
│               │   │   │   └── NoteEditor (Tiptap rich text with toolbar)
│               │   │   │       └── NoteHistoryPanel (version snapshots)
│               │   │   └── AIContextProvider (context-dependent AI setup)
│               │   │       └── FloatingChatBar (AI chat overlay in notes pane)
│               │   │           └── AIChatMessage (tool badges, citations, markdown)
│               │   └── SettingsPanel (tabbed settings)
│               │       ├── AudioTab
│               │       ├── GeneralTab (theme, audio save location, clear sessions)
│               │       ├── ShortcutsTab (keybind viewer/editor with capture mode)
│               │       └── DictationTab (enable/disable, dynamic slot config)
│               ├── ListContextBar (AI chat for non-session views)
│               └── SearchCommand (Cmd+K palette via cmdk)
├── DictationPill (separate transparent window, always-on-top)
│   └── YapStackIcon (SVG mask-based icon component)
└── InsightCard (torn-off live insights card, separate transparent window, drag by its header, dock back)
```

### Hooks
| Hook | Purpose |
|------|---------|
| `useAutoSetup` | One-time engine initialization on mount |
| `useCaptureEvents` | Listens to backend `capture-status` and `buffer-info` events |
| `useLiveTranscriptionEvents` | Handles `live-transcription-segment`, `live-transcription-status`, `backfill-complete`, `session-part-ready`, `session-wav-error`, `live-transcription-warning`, `stream-health` events |
| `useCreateSession` | Derives `canCreate` from engine + capture state, provides `handleNew(useBackfill)` |
| `useDownloadProgress` | Listens to `model-download-progress` events |
| `useKeyboardShortcuts` | In-app keyboard shortcuts via capture-phase keydown (mounted in AppLayout). 11 actions. |
| `useGlobalShortcuts` | Global shortcuts via `@tauri-apps/plugin-global-shortcut` (mounted in App.tsx). Handles both static global shortcuts and dynamic dictation slot bindings. Re-registers when bindings or slots change. |
| `useDictation` | Voice dictation lifecycle with hold-to-talk and toggle modes (mounted in App.tsx, main window only). State machine: idle → recording → transcribing → processing → done. Controls dictation bubble window. Includes no-input detection and history persistence. |
| `useInsightController` | Live insights for the surfaces that show them: writes their picks (switch, off for this recording, dock or tear off) to the store, and shows the torn-off Insight card while insights are live and torn off, pushing it the state. Mounted in App.tsx (MainApp). |
| `useTrayEvents` | Listens for tray menu Tauri events (`tray:new-session`, `tray:new-session-all`, `tray:stop-session`). Guards on engine/capture state. Mounted in AppLayout. |
| `useClickOutside` | Detects clicks outside a ref element. Used by FloatingChatBar for collapse-on-click-outside. |

### Settings Persistence
Settings are stored via Zustand's `persist` middleware with `localStorage`. Schema versioned (currently **v23**). See `docs/API_REFERENCE.md` § "Settings Persistence (Zustand)" for the full migration history (v0→v23).

## Project Structure Conventions

### Error Handling
- Library crates use `thiserror` enums
- Tauri commands return `Result<_, CommandError>` — a unified tagged union (`commands/error.rs`) with kinds: `Audio`, `Transcription`, `NotInitialized`, `InvalidInput`, `NotFound`, `Internal`
- `From` impls on `CommandError` for `AudioError`, `TranscriptionError`, `std::io::Error`

### Testing

**Rust tests**: Unit tests in `#[cfg(test)] mod tests` within each source file. Hardware-dependent tests (device enumeration, mic capture) are `#[ignore]`d. Tests use `tempfile` for temporary directories/files.

**Frontend tests** (338 tests across 23 files): vitest + `@testing-library/react` + `@testing-library/user-event` + jsdom.

Test infrastructure files:
- `src/test/setup.ts` — Global setup: `@testing-library/jest-dom` matchers + `ResizeObserver` polyfill (needed by `react-resizable-panels` in jsdom)
- `src/test/tauri-mocks.ts` — Factory functions for Tauri API mocks. The full set: `tauriCoreMock`, `tauriEventMock`, `tauriWindowMock`, `tauriDpiMock`, `tauriWebviewWindowMock`, `tauriSqlMock`, `tauriDialogMock`, `tauriFsMock`, `tauriOpenerMock`, `tauriGlobalShortcutMock`, `tauriPathMock`, `tauriCommandsMock`. Factories return fresh mock objects — `vi.mock()` calls must be in the test file itself (vitest hoisting requirement).
- `src/test/match-media.ts` — `setupMatchMedia()` polyfill for `window.matchMedia` (jsdom doesn't implement it)
- `vitest.config.ts` — jsdom environment, `@/` path alias, setup file

Testing patterns:
- **Store injection**: Component tests use `useAppStore.setState()` to set store state before rendering
- **Module-level mocks**: AI library tests (`ai.test.ts`, `ai-tools.test.ts`) use `vi.mock()` at module level for OpenAI SDK and store imports
- **Factory mocks**: Tauri mocks use factory functions (not side-effect imports) because `vi.mock()` is hoisted above imports — factories ensure each test file gets fresh mocks

### File Organization
- One module per file (no nested modules except `system/`)
- `lib.rs` declares modules and re-exports key types
- `error.rs` in each crate defines the crate's error enum

## Ignored Tests

Some tests require hardware and are ignored in CI:
- `device::tests::test_default_input_device` — needs an audio input device
- `device::tests::test_list_input_devices` — needs an audio input device
- `mic::tests::test_start_stop_capture` — needs microphone access

Run them locally with:
```bash
cargo test -p yapstack-audio -- --ignored
```

### Running the server integration tests locally

The relay's integration suites in `crates/yapstack-server/tests/` are `#[ignore]`d because they need a live Postgres and S3-compatible object store. CI runs them in `.github/workflows/server-integration.yml`; to run them locally:

```bash
# Postgres 16 (same major as deploy/docker-compose.yml), connected to as the superuser
docker run -d --name yap-pg -p 5432:5432 -e POSTGRES_PASSWORD=postgres \
  -e POSTGRES_DB=yapstack_test postgres:16

# Same first-boot setup the compose stack runs (pgcrypto + the yapstack_app role)
PGHOST=127.0.0.1 PGPASSWORD=postgres POSTGRES_USER=postgres POSTGRES_DB=yapstack_test \
  YAPSTACK_APP_PASSWORD=dev sh deploy/postgres-init/00-yapstack-roles.sh

# MinIO (or any S3-compatible store) on :9000 with a `yapstack` bucket, then:
DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/yapstack_test \
S3_ENDPOINT=http://127.0.0.1:9000 S3_BUCKET=yapstack \
S3_ACCESS_KEY=minioadmin S3_SECRET_KEY=minioadmin \
  cargo test -p yapstack-server -- --include-ignored
```

Without `S3_ENDPOINT`, the two object-store tests (`gc_deletes_object_and_row_live`, `audio_presign_reports_already_exists_only_when_object_present`) print `SKIP:` and pass without running; CI treats that as a failure. CI runs them against the storage image `deploy/docker-compose.yml` pins.

### Running the end-to-end sync test

`apps/desktop/src-tauri/tests/sync_e2e` runs headless copies of the desktop app's sync code against a real relay: HTTP, Postgres and object storage. It calls the app's own command functions (`src/sync/e2e.rs`) and compares whole libraries afterwards. Nothing runs it automatically. It needs macOS, Docker, the pinned nightly for cr-sqlite, and a relay started from `deploy/docker-compose.yml` on this machine:

```bash
YAPSTACK_E2E_RELAY=http://localhost:8080 cargo test -p yapstack-desktop --features sync-e2e --test sync_e2e
```

Add `-- recording` to run only the scenarios with that word in their name; they are listed at the top of `scenarios.rs`. Without the variable the test does nothing. `first-writes` sets up eight new libraries; set `YAPSTACK_E2E_LIBRARIES` for more, since a problem that hits one library in three needs about 40 to show reliably.

- **Your relay** gets a few throwaway `@example.com` accounts, and is never stopped or changed. Scenarios that stop, wipe, restore or change the clock of a relay start their own from the same images, on free ports of this machine, and remove it with its volumes. If the test itself is killed, remove what is left with `docker compose -p <project> down -v`; its projects are named `yapstack-e2e-*`.
- **Your library is out of reach.** Each device is a process in its own temporary folder, with a file instead of the keychain. macOS kills it if it reads the real home folder or another device's folder, or writes anywhere but its own. The run starts by proving that, and stops if a forbidden path can be opened.
- **After a failure** the devices' folders and logs are kept; the test prints where. A pairing's code and number are in neither, nor in the output, which shows `<hidden 0>` for them. If the test is killed (Ctrl-C too), the numbers of its pairings stay in its folder until the next run starts and deletes them.
- **The pairing scenarios** (`pairing.rs`) wait when the relay's limits for one address are used up. Only with `sync-e2e` does the app make a pairing code for a relay on this computer.
- **A wait that runs out on a busy machine proves nothing.** Run that scenario again by itself.

**Changing the account's key.** The `key-change-*` scenarios (`key_change.rs`) run with the others, except `key-change-recording`. It waits for the recording lane to follow a key change (CRYPTO_SPEC §16.12, step 6), so it runs only when a word that starts with `key-change` is given. What the shared client and the sync engine do is also tested without the app.

These tests sign in and change keys more often than a relay allows by default, and the compose relay can't raise its limits. Start one from source, with the Postgres of [the server integration tests](#running-the-server-integration-tests-locally):

```bash
cat > /tmp/yapstack-test-relay.toml <<'TOML'
bind_addr = "127.0.0.1:8090"
database_url = "postgres://yapstack_app:dev@127.0.0.1:5432/yapstack_test"
jwt_secret = "only-for-tests-jwt-secret-0123456789abcdef"
server_pepper = "only-for-tests-pepper-0123456789abcdef"
[ratelimit]
login_per_minute = 1000
signup_per_minute = 1000
push_per_minute = 1000
TOML
cargo build -p yapstack-server
# Once, as the database's owner
sed 's/yapstack_app:dev/postgres:postgres/' /tmp/yapstack-test-relay.toml > /tmp/yapstack-test-migrate.toml
YAPSTACK_RELAY_CONFIG=/tmp/yapstack-test-migrate.toml YAPSTACK_MIGRATE_ONLY=true target/debug/yapstack-server
YAPSTACK_RELAY_CONFIG=/tmp/yapstack-test-relay.toml target/debug/yapstack-server
```

Then, in another terminal:

```bash
YAPSTACK_E2E_RELAY=http://127.0.0.1:8090 cargo test -p yapstack-sync-client --features test-support --test key_change_relay -- --ignored
```

To add a scenario, write a function in `scenarios.rs` and list it in `ALL`. To use another command, add it to `call` in `src/sync/e2e.rs`.

## Models Directory

Models are stored in the app's data directory under `models/`:
- macOS: `~/Library/Application Support/dev.yapstack.app/models/`
- Parakeet: `parakeet-tdt-v3-int8/` holding the int8 ONNX bundle.
- Sortformer: a single ONNX file, downloaded on first diarization use.
- Unused files: earlier releases left Whisper GGML weights (`ggml-tiny.bin`, `ggml-base.bin`, `ggml-small.bin`, `ggml-medium.bin`), the GGML Silero VAD file (`ggml-silero-v6.2.0.bin`), the fp32 `parakeet-tdt-v3/` bundle and `parakeet-tdt-v3-int8/nemo128.onnx` here. `ModelManager::remove_unused_model_files` deletes them at startup.

## Temp File Cleanup

`export::write_wav_to_temp()` creates temp files with prefix `yapstack_capture_` that persist after creation. The caller (transcription pipeline) is responsible for cleanup. These files accumulate in the system temp directory if not cleaned up.

## Session Audio Storage

Session audio is persisted as one file per part in each session's tracked audio directory: `{session_id}.{part_index}.{wav|mp3}`. The default directory is `$APP_DATA_DIR/audio/`; users can override it per-session via the `audioSaveLocation` setting. `session_audio_parts` (migration v15) is the durable source of truth for which files belong to a session — its rows are inserted from Rust at finalize time *before* the `session-part-ready` event fires.

For live transcription sessions, the file is streamed incrementally during recording via `SessionWavWriter` (every 300 ms the loop extracts new audio from the ring buffer and appends to the file). This ensures no audio is lost for sessions longer than the ring buffer capacity (180s). The writer updates the WAV header's length every 2 s of audio, so the file still opens after a crash. When the session stops:

1. The streamed WAV is finalized in the user's `audioExportFormat` — kept as WAV, or re-encoded at `mp3Bitrate` and the source WAV is deleted (MP3 path).
2. The `session_audio_parts` row is inserted from Rust.
3. The parent dir is registered with `TrustedAudioDirs` so playback can serve from it.
4. `session-part-ready` is emitted with `{ session_id, part_index, file_path, format, duration_seconds, sample_rate }`. Empty recordings emit `session-wav-error` instead and the empty file is deleted.

Resuming a session opens a new `SessionWavWriter` at `part_index = N` (cumulative duration of prior parts becomes the segment offset base), so timestamps stay continuous across resumes. Files are not concatenated on disk; the FE concatenates parts at playback time via a parts-aware `seekTo`.

`delete_session_wav` is the legacy session-glob cleanup path used by `clearAllSessions` and for sessions that pre-date `session_audio_parts`; per-part cleanup is `delete_audio_files(files)`, which deletes only recordings in a `TrustedAudioDirs` folder that are named after their owner, and surfaces failures (the FE can warn or queue retries).

The `audio-stream://` custom URI scheme protocol (registered in `lib.rs`) serves these files to the frontend `<audio>` element with range request support for seeking. Allow-list is seeded at startup from the app's audio folder and `audio_save_locations`, then extended at finalize time.
