# AGENTS.md

Canonical instruction file for AI coding agents working on YapStack. Read by **all major agents** (Codex, Claude Code, Copilot, Cursor, Aider, Windsurf, Zed, Junie) per the [agents.md spec](https://agents.md/).

`CLAUDE.md`, `.github/copilot-instructions.md`, and `.cursor/rules/main.mdc` are stubs that point here. Update **this file**; the stubs follow.

## Quick orientation

If you have one question, the answer is probably here. If not, follow the doc router below.

- **Goal**: real-time on-device audio capture + transcription on macOS and Windows.
- **Engine**: Parakeet TDT v3 (NVIDIA, 25 European languages, WebGPU on macOS and Windows with CPU fallback). Whisper was removed per ADR 0005.
- **Stack**: Tauri v2 (Rust backend) + React 19/TypeScript frontend, SQLite via a repo-owned rusqlite command backend, sidecar binary for inference IPC over JSON-line stdin/stdout.
- **Verification**: `pnpm check:changed` is the inner loop: it runs only the checks your diff can affect. `pnpm check` is the full local gate; run it before declaring work done when Rust or IPC changed. CI also runs Rust checks on Windows, which a Mac can't reproduce; see [Keeping CI green](#keeping-ci-green).
- **License**: AGPL-3.0. New code stays open under the same license.

## Doc router (read these on demand)

- [`docs/INDEX.md`](docs/INDEX.md) — fastest router; one-line description per doc.
- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) — data flow, crates, IPC, state, analytics. Cross-cutting concerns.
- [`docs/STATE_MACHINES.md`](docs/STATE_MACHINES.md) — lifecycle owners, boundary events, pinning tests, shared keys and files. Read before changing a lifecycle or adding a writer.
- [`docs/API_REFERENCE.md`](docs/API_REFERENCE.md) — exact signatures, struct fields, error variants, Tauri command shapes.
- [`docs/DEVELOPMENT.md`](docs/DEVELOPMENT.md) — build issues, feature flags, sidecar compilation, test infrastructure, model paths.
- [`docs/FRONTEND.md`](docs/FRONTEND.md) — Tailwind tokens, shadcn inventory, framework stack, shortcuts, UX patterns.
- [`docs/DESIGN.md`](docs/DESIGN.md) — the locked desktop design system: every token's light/dark value, role and allowed uses, and how to change one (manifest entry with a why, owner review).
- [`docs/AI_CONTEXT.md`](docs/AI_CONTEXT.md) — AI chat context flow, tool registry + how to add a tool.
- [`docs/PRINCIPLES.md`](docs/PRINCIPLES.md) — design, testing, and coding posture. Read before refactoring.
- [`docs/LOCAL_LLM.md`](docs/LOCAL_LLM.md) — llama.cpp, LM Studio, Ollama integration.
- [`docs/IMPLEMENTATION_LOG.md`](docs/IMPLEMENTATION_LOG.md) — phase-by-phase build history. Use to understand *why*.
- [`docs/GLOSSARY.md`](docs/GLOSSARY.md) — domain terms (session, segment, part, dictation, diarization).
- [`docs/AGENT_GUIDE.md`](docs/AGENT_GUIDE.md) — navigation and common task recipes for agents.
- [`docs/WORKFLOW.md`](docs/WORKFLOW.md) — how work moves from plan to merged PR: stacked PRs, integration fold, review, owner rulings.
- [`docs/LINEAR_TICKETS.md`](docs/LINEAR_TICKETS.md) — ticket structure for agent pickup.
- [`docs/RELEASE.md`](docs/RELEASE.md) — release runbook (version-bump locations, CHANGELOG roll, tag/push, signing, hotfix path).
- [`docs/adr/`](docs/adr/) — architecture decision records (append-only).
- [`tools/asr-bench/README.md`](tools/asr-bench/README.md) — engine benchmarks and the app-style replay gate. Re-run the replay gate before changing VAD chunking, backfill, or the default engine.
- [`apps/web/README.md`](apps/web/README.md) — marketing site (`@yapstack/web`, Astro static on Cloudflare Workers); content contract in [`apps/web/CONTENT_GUIDE.md`](apps/web/CONTENT_GUIDE.md).

## Build & test commands

```bash
# Full verification — gates merge
pnpm check                                 # Rust build + test + fmt + clippy + TS typecheck + ESLint + vitest
pnpm check:changed                         # only what the diff vs origin/main can affect; --dry-run prints the plan

# Test
pnpm test                                  # Rust + frontend
pnpm test:frontend                         # vitest
pnpm test:rust                             # cargo test --all
pnpm test:watch                            # vitest watch

# Targeted Rust tests
cargo test -p yapstack-audio                       # single crate
cargo test -p yapstack-audio -- ring_buffer        # specific module
cargo test -p yapstack-audio -- --ignored          # hardware-dependent

# Lint
pnpm lint                                  # cargo fmt + clippy + ESLint
pnpm typecheck                             # tsc

# Feature-flag transcription sidecar builds
cargo build -p yapstack-transcription-sidecar --features parakeet                               # parakeet-rs + ort + Sortformer
cargo build -p yapstack-transcription-sidecar --features parakeet,webgpu                        # + ORT-WebGPU EP (what ships on Windows)
cargo build -p yapstack-transcription-sidecar --features parakeet,webgpu,fluidaudio             # + CoreML/ANE via FluidAudio (what ships on Apple silicon; Xcode 26, ADR 0008)

# Sidecar + yapstack-mcp release/dev build (copies into apps/desktop/src-tauri/binaries/ + mirrors
# target/debug/, then smoke-launches the staged copies). Desktop builds need both staged.
./scripts/build-sidecars.sh
./scripts/build-sidecars.sh --dev

# Force a Parakeet ORT EP at runtime (overrides Auto)
YAPSTACK_PARAKEET_ACCEL=cpu|webgpu pnpm tauri dev

# Frontend only
pnpm --filter @yapstack/desktop dev

# Full app. Every `tauri dev` rebuilds the dev sidecar first (beforeDevCommand), then starts vite.
pnpm dev                                   # = pnpm tauri dev
pnpm tauri dev -f sync                     # with the desktop sync feature
pnpm tauri build

# DMG packaging
./scripts/build-dmg.sh
```

### iOS app (`apps/ios`)

A native SwiftUI capture app for meetings and voice notes (plan: `docs/plans/ios-mobile.md`). It sits outside the pnpm and Cargo workspaces, so `pnpm check` doesn't build it. Requires Xcode 26+ and `brew install xcodegen`.

```bash
cd apps/ios
xcodegen generate                          # project.yml -> YapStack.xcodeproj, Info.plists, entitlements (all gitignored)
xcodebuild -project YapStack.xcodeproj -scheme YapStack \
  -destination 'platform=iOS Simulator,name=iPhone 17 Pro' build
(cd Packages/YapCore && swift test)        # shared logic, runs on the Mac host
```

- `YapStack/`: the app. `Capture/` owns recording (audio-first, the words-free journal, the "recording interrupted" notice); `Screens/` holds the SwiftUI views; colours come only from the tokens in `Theme.swift` (system monochrome plus capture amber).
- `YapKeyboard/`: the keyboard extension. A tap goes to the app's warm session when one is ready; otherwise the keyboard records through an offscreen web view and transcribes with Apple's on-device `DictationTranscriber` itself (never `SFSpeechRecognizer`, which crashes an extension), sealing the audio to the App Group first; otherwise it opens the app.
- `Packages/YapCore/`: Swift shared by every target and unit-tested with `swift test` (recording model, store, journal, dictation handoff).

## Permission boundaries

Agent should respect these without being asked.

### Always OK (no confirmation needed)
- Reading any file in the repo.
- Running tests, lints, typechecks, formatters.
- Editing source files inside a single logical task scope.
- Adding tests.
- Adding a `changelog.d/` fragment.
- Creating new branches off `main`.
- Committing locally on a non-`main` branch.

### Ask first
- **Database schema migrations** (`crates/yapstack-schema` versioned migrations, frontend `getDb()` runtime patches). Schema bumps require an [ADR](docs/adr/) and a migration plan.
- **Sidecar IPC protocol changes** (`crates/yapstack-common/src/types.rs` `SidecarRequest`/`SidecarResponse`). Forward/backward compatibility matters across mismatched sidecar/host versions.
- **Tauri command surface changes** (add/remove/rename in `apps/desktop/src-tauri/src/commands/`). These regenerate TS bindings via specta.
- **Dependency upgrades** beyond patch level. Especially `tauri`, `parakeet-rs`, `ort`, `react`.
- **Branch-protection or repo-settings changes** via `gh api`.
- **Force-push** or any operation that rewrites published history.
- **Public-facing copy** in README, CHANGELOG release entries, in-app onboarding.

### Never (refuse and surface)
- Committing secrets, API keys, `.env`, `.p12`, or any credential blob.
- `git push --force` to `main` or any tag without explicit user confirmation **for that specific operation**.
- Skipping hooks (`--no-verify`) or signature checks (`--no-gpg-sign`).
- Modifying `LICENSE`.
- Touching the Tauri minisign **public key** in `tauri.conf.json` — breaks the auto-updater for existing installs.
- Deleting `v0.1.0` or any historical release tag.
- Posting content to external services (Slack, Linear, GitHub Discussions) without explicit per-action user direction.
- Generating or auto-filling commit messages without user input on substantive changes.

## Coding posture (short version)

Full version in [`docs/PRINCIPLES.md`](docs/PRINCIPLES.md).

- **No speculative abstractions.** Three similar lines beats a premature helper. Don't design for hypothetical future requirements.
- **Default to no comments.** Add one only when the *why* is non-obvious (hidden constraint, subtle invariant, workaround for a specific bug).
- **Trust internal code.** Validate at system boundaries (user input, external APIs) only.
- **One logical change per PR.** Tighten the diff before submitting.
- **For UI changes**, exercise the feature in a browser before reporting done. Type-checks and tests verify code correctness, not feature correctness.
- **Tests are not optional** for behaviour changes. Add a test that fails before your fix and passes after.

## Changelog discipline

`CHANGELOG.md` is a first-class artifact. A user-visible change **must add a changelog fragment in the same PR/commit**: a `changelog.d/<branch-name-with-slashes-as-dashes>.md` file (`changelog.d/ios/…` for an iPhone-only change, which keeps it out of the desktop release notes), never a direct edit to `CHANGELOG.md`, so parallel PRs don't conflict. The release cut assembles fragments into `## [Unreleased]` (see [`changelog.d/README.md`](changelog.d/README.md) and [`docs/RELEASE.md`](docs/RELEASE.md)). "User-visible" means anything a downstream consumer notices: new features, API renames, schema migrations, behaviour changes, perf wins they can feel, bug fixes worth calling out, dependency upgrades that affect compatibility.

A fragment holds one or more [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) headings, each followed by bullets:

- **Added** — new features.
- **Changed** — behaviour changes to existing features.
- **Deprecated** — soon-to-be-removed features.
- **Removed** — deletions.
- **Fixed** — bug fixes worth surfacing.
- **Security** — vulnerability fixes.

When cutting a release, run `pnpm changelog:assemble`, edit the release summary, remove the fragments, then rename `[Unreleased]` to the new version with the date (`## [1.0.0-alpha.6] - YYYY-MM-DD`) and start a fresh empty `[Unreleased]` block above it. `pnpm check` and CI both run `changelog:check`, which fails on a fragment with an unknown heading.

**Skip the changelog** for: pure refactors, internal test changes, formatting, doc-only edits that don't affect APIs, dependency bumps that don't change behaviour. When in doubt, add an entry — it's cheap.

A missing changelog fragment on a user-visible PR is a review-blocking gap, like a missing test.

## Commit and PR conventions

- **Commit subject**: lowercase, imperative (`fix: ...`, `feat: ...`, `chore: ...`, `refactor: ...`, `docs: ...`, `test: ...`).
- **Body**: optional, but use it for non-obvious *why*.
- **Co-author trailer for AI-assisted commits** (required when applicable):
  ```
  Co-Authored-By: Claude Opus 4.7 (1M context) <noreply@anthropic.com>
  ```
  Adjust the model line for the actual agent. **Never use `Signed-off-by:` for an AI** — that is a DCO legal certification a model cannot give. The contributor remains the author of record.
- **PR description**: a human writes the *why*. Bullet diffs from a tool are fine; narrative must come from the contributor.
- **Verification**: every PR description must state which command was run and that it passed (`pnpm check`).

## Pre-commit / pre-push checklist

Run through this before declaring a task done.

- [ ] `pnpm check` is green.
- [ ] `changelog.d/` fragment added, or change is genuinely not user-visible.
- [ ] No new files in `.gitignore`-blocked categories accidentally tracked (`.env`, `*.db`, `*.p12`, etc.).
- [ ] No personal paths, hostnames, or API tokens in diffs.
- [ ] No names of reference products in code, docs, commits or PR text.
- [ ] Tests added for behaviour changes.
- [ ] Public API changes have matching `docs/` updates.
- [ ] If touched a schema migration: ADR added.
- [ ] If touched sidecar IPC: forward/backward compatibility considered.

## Shared environment notes

- **macOS Apple Silicon** is the primary target. Code must work there.
- **Intel Mac** is best-effort: don't break it, don't optimize for it.
- **Windows (x64)** is supported: CI runs clippy and tests on Windows, and releases ship a Windows installer. Parakeet GPU is WebGPU/Dawn, shipping on both macOS and Windows — non-macOS `Auto` attempts WebGPU since Gate C passed (2026-07-05, ADR 0004), with an explicit logged CPU fallback on EP-init failure and `YAPSTACK_PARAKEET_ACCEL=cpu` as the escape hatch. Don't delete platform-specific branches without an ADR.
- **Linux** is not a target yet (the relay server is the exception: it is deployed on Linux).
- **Worktrees**: a fresh worktree needs `pnpm install` and the sidecar staged in `apps/desktop/src-tauri/binaries/` (`./scripts/build-sidecars.sh --dev`) before `pnpm check`. Each worktree's `target/` grows to 10–20 GB, so delete it after merge. A worktree nested inside the main checkout (e.g. `.claude/worktrees/`) can't build `yapstack-sync` (so `pnpm check` and `--features sync` both fail): cargo walks up from `vendor/cr-sqlite/core/rs/bundle_static` to the outer checkout's workspace. Append a temporary empty `[workspace]` to `vendor/cr-sqlite/core/rs/bundle_static/Cargo.toml` and revert it before committing.
- **Tauri secret signing**: the `tauri.conf.json` `pubkey` is the **public** half of an Ed25519 minisign keypair. The private key lives in GitHub Actions Secrets. Do not regenerate without user direction — rotation invalidates auto-update for every existing install.

## Keeping CI green

CI (`.github/workflows/ci-checks.yml`) runs more than `pnpm check` does on one machine:

| Job | Runner | What it runs |
|---|---|---|
| Changed scopes | Ubuntu | classifies the PR's paths into Rust and frontend scopes |
| Rust Format | Ubuntu | `cargo fmt --all -- --check`, the repo-hygiene checks (`check-changed.mjs --mechanical`) |
| Frontend | Ubuntu, Node 24 | ESLint, typecheck, vitest (pnpm 10.28.2) |
| Rust (macos-latest) | macOS | `cargo clippy --all -- -D warnings`, `cargo test --all`, `cargo test -p yapstack-mobile-ffi --features full` |
| Rust sync feature (macos-latest) | macOS, plus `nightly-2023-10-05` | `cargo clippy -p yapstack-desktop -p yapstack-schema -p yapstack-sync-client --features yapstack-desktop/sync --all-targets -- -D warnings`, `cargo test -p yapstack-desktop -p yapstack-schema -p yapstack-sync-client --features yapstack-desktop/sync`, clippy and tests on `yapstack-mobile-ffi --features sync` |
| Rust fluidaudio feature (macos-26) | macOS, Xcode 26.6 pinned | `cargo clippy -p yapstack-transcription-sidecar --features webgpu,fluidaudio --all-targets -- -D warnings`, `cargo test` with the same features, a `minos 14.0` check on the sidecar |
| Rust (windows-latest) | Windows | `cargo clippy --all -- -D warnings`, clippy on the sidecar with `--features webgpu`, `cargo test --all` |
| Rust sync setup (windows-latest) | Windows, plus `nightly-2023-10-05` | `cargo test -p yapstack-desktop --features sync --lib`, only the tests for the library swap when sync is turned on, its rollback and its recovery; a `cargo check` of the desktop crate without debug assertions, because only such builds have the Windows credential store code; then all of `yapstack-sync-client` |
| ci-ok | Ubuntu | passes when every job above succeeded or was skipped by the path filter |

- **Windows-only code compiles only in CI.** Anything behind `#[cfg(windows)]` / `cfg(target_os = "windows")` is never built on a Mac. Review those paths by reading them, keep them small, and expect the Windows leg to be the first to catch mistakes.
- **The Rust toolchain is pinned** in `rust-toolchain.toml`. Bump it in its own PR; new releases routinely add clippy lints, and CI runs clippy with `-D warnings`.
- **The desktop `sync` feature has its own CI job** ("Rust sync feature (macos-latest)"); `pnpm check` doesn't build it. If you touch sync integration in the desktop crate, the sync client or the migration runner, run `cargo test -p yapstack-desktop -p yapstack-schema -p yapstack-sync-client --features yapstack-desktop/sync` locally first (it needs `rustup toolchain install nightly-2023-10-05` for the vendored cr-sqlite bundle).
- **Tauri npm/Rust versions must align.** `scripts/check-tauri-versions.mjs` (run in the Rust Format job) fails when an `@tauri-apps/*` npm package and its Rust crate resolve to different major.minor versions in the lockfiles, which `tauri build` rejects. Run `node scripts/check-tauri-versions.mjs` locally after bumping a Tauri plugin on either side.
- **Some npm packages must resolve to one version.** `scripts/check-lockfile-singletons.mjs` (run in the Rust Format job) fails when ProseMirror (`prosemirror-model`/`-state`/`-transform`/`-view`), `react` or `react-dom` has more than one version in `pnpm-lock.yaml`; duplicate copies break the notes editor and React at runtime. The fix is `pnpm dedupe`; run it when reviewing grouped dependabot npm PRs too.
- **PR runs skip jobs the diff can't affect.** The `Changed scopes` job classifies the PR's paths with `scripts/check-changed.mjs --print-scopes`, the same table `pnpm check:changed` uses. The four Rust jobs run only when `crates/`, `apps/desktop/src-tauri/`, `Cargo.*`, `rust-toolchain.toml`, `.cargo/`, `vendor/`, a workflow or that script changed; Frontend runs only when `apps/desktop/` outside `src-tauri/`, the root `package.json`, the pnpm lockfile or workspace file, a workflow or that script changed. Rust Format always runs. Pushes to `main` run every job, and a new PR push cancels that PR's in-flight run. A path that can break a job must be in that job's list in the script.
- **`ci-ok` is the required check.** It needs every job and passes when each one succeeded or was skipped by the filter. Add any new job to its `needs`.
- **Repo-hygiene checks live in one list.** The `MECHANICAL` list in `scripts/check-changed.mjs` holds the node checks below and the path-scope test (`scripts/check-changed.test.mjs`). `pnpm check` runs it through `pnpm check:repo`, `pnpm check:changed` runs it first, and CI's Rust Format job runs it with `--mechanical`. Add a new repo check there, not as its own CI step.
- **Numbered ledgers must stay unique.** `scripts/check-ledgers.mjs` (run in the Rust Format job) fails when two `docs/adr/` files share a number, two desktop migrations in `crates/yapstack-schema` or two server migrations share a version, or the persisted-settings `migrate()` repeats a `version < N` step or has one above the persist `version`. Parallel branches that claim the same number merge without a git conflict; renumber the later one.
- **Server Integration has its own path filter.** `server-integration.yml` runs only when `crates/yapstack-server/`, `crates/yapstack-sync/`, `crates/yapstack-crypto/`, `Cargo.lock`, `Cargo.toml`, `rust-toolchain.toml`, `deploy/` or the workflow itself change.
- **iOS has its own path-filtered, advisory workflow.** `ios.yml` runs on pull requests (any base branch) and pushes to `main` that touch `apps/ios/`, the crates the iOS FFI builds from (`yapstack-mobile-ffi`, `-polish`, `-schema`, `-library`, `-duplicates`, `-sync`, `-crypto`, `-common`, plus `vendor/cr-sqlite/`), `scripts/build-ios-ffi.sh`, `Cargo.*`, `rust-toolchain.toml`, `.cargo/`, or a file outside `apps/ios` that the iOS tests read (`docs/DICTATION_STYLES.md`, `apps/desktop/src/lib/model-catalogue*.json`, `crates/yapstack-transcription/src/model.rs`), plus the workflow itself. One job runs `swift test` for each package that supports macOS. Another builds the FFI, generates the project with XcodeGen and builds the YapStack scheme for an iPhone simulator with ad hoc signing. Both use the `xcode-27` runner with Xcode 27.2 pinned. A third runs the scheme's unit tests from that build on the `macos-26` runner, on the pinned iOS 26.5 runtime, because a booted simulator overloads the `xcode-27` image. CI therefore doesn't run code that needs iOS 27 on a simulator: run the scheme's tests locally on iOS 27 when you change it. It isn't part of `ci-ok`. When an iOS test starts reading a new file outside `apps/ios`, add that file to its path list.
- **The sync engine is linked for iOS in its own advisory workflow.** `ios-sync-engine.yml` runs when `crates/yapstack-sync`, `-sync-client`, `-schema`, `-crypto`, `-common`, `vendor/cr-sqlite/`, `Cargo.*` or `rust-toolchain.toml` change. It links the engine's round-trip test (`crates/yapstack-sync/tests/runtime.rs`) for the iPhone and the Simulator and runs it on the Simulator, then does the same with the tests of `crates/yapstack-sync-client`.
- **The model catalogue check is not a PR check.** `model-catalogue.yml` compares `apps/desktop/src/lib/model-catalogue.json` with models.dev weekly and on demand, and fails with a summary when a family has a newer version or a current id is gone. Confirm each finding in the provider's own docs before editing the file. Run it locally with `node scripts/check-model-catalogue.mjs`.
- **Tests must be deterministic.** Don't assert on thread timing or lock races; SQLite's busy handler isn't fair, so a race that passes locally can starve on a slower runner. Use hooks, channels, or explicit ordering instead.
- **Never make CI green by retrying, sleeping, or `#[ignore]`-ing a failing test.** Find the cause. If a test is genuinely flaky and blocking, say so and ask before quarantining it.
- **Dependabot PRs fail for real reasons too.** Check whether the failure reproduces on `main` before blaming the bump, and vice versa.
