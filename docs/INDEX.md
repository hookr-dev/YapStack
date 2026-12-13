# Documentation index

Fast router for humans and AI agents. One line per doc — load this file first when orienting.

## Top-level

- [`README.md`](../README.md) — project overview, install, platform support, license.
- [`AGENTS.md`](../AGENTS.md) — canonical AI agent instructions (build/test commands, permission boundaries, conventions).
- [`CONTRIBUTING.md`](../CONTRIBUTING.md) — contributor workflow for humans and agents.
- [`CODE_OF_CONDUCT.md`](../CODE_OF_CONDUCT.md) — Contributor Covenant 2.1.
- [`SECURITY.md`](../SECURITY.md) — vulnerability disclosure policy.
- [`CHANGELOG.md`](../CHANGELOG.md) — release notes (Keep a Changelog format).
- [`LICENSING.md`](../LICENSING.md) — the licensing covenant: AGPL-3.0-only, no CLA, limits-not-features, self-host is the max tier, zero phone-home.
- [`TRADEMARK.md`](../TRADEMARK.md) — name/marks policy (code freedom absolute; brand confusion restricted).
- [`DCO`](../DCO) — Developer Certificate of Origin 1.1 (contribution terms; no CLA).

## Architecture & API

- [`ARCHITECTURE.md`](ARCHITECTURE.md) — data flow between crates, ring buffer, sidecar IPC, live transcription pipeline, AI chat tool calling, frontend component tree, analytics.
- [`API_REFERENCE.md`](API_REFERENCE.md) — exact function signatures, struct fields, error variants, Tauri command shapes. Read before adding or modifying public APIs.
- [`GLOSSARY.md`](GLOSSARY.md) — domain terms (session, segment, part, dictation, diarization, etc.).
- [`SYNC_SPEC.md`](SYNC_SPEC.md) — the sync system as built: user contract, device lifecycle, drain, audio lane, relay endpoints, invariants→tests, the divergence register (docs vs code), and the open owner decisions. Start here for any sync work.
- [`STATE_MACHINES.md`](STATE_MACHINES.md) — who owns each async lifecycle (session, Rewind, dictation, engine setup, sync lanes, update install), the events that cross Rust ↔ renderer, the tests that pin each, and the writer/reader of every shared key and file.
- [`CRYPTO_SPEC.md`](CRYPTO_SPEC.md) — normative cryptographic design for E2E sync: envelopes, AAD discipline, key hierarchy, device roster, KAT vectors. Read before any sync/crypto work.
- [`self-hosting.md`](self-hosting.md) — run the sync relay yourself: install, hardening, TLS, backups.
- [`../deploy/README.md`](../deploy/README.md) — relay day-two operations quick reference (start/stop, env knobs, keep-host-awake, backup).

## Development

- [`DEVELOPMENT.md`](DEVELOPMENT.md) — build issues, feature flags, sidecar compilation, test infra, model paths.
- [`FRONTEND.md`](FRONTEND.md) — Tailwind tokens, shadcn inventory, framework stack, shortcuts, UX patterns.
- [`DESIGN.md`](DESIGN.md) — the locked desktop design system: tokens, roles, scales, and how to change a token.
- [`PRINCIPLES.md`](PRINCIPLES.md) — design, testing, and coding posture. Read before refactoring.
- [`AGENT_GUIDE.md`](AGENT_GUIDE.md) — navigation tips and common task recipes for AI agents.
- [`WORKFLOW.md`](WORKFLOW.md) — plan to merged PR: stacked PRs, integration fold, review, owner rulings, shared-machine hygiene.
- [`LINEAR_TICKETS.md`](LINEAR_TICKETS.md) — ticket structure for agent pickup.
- [`RELEASE.md`](RELEASE.md) — release runbook: version bump locations, CHANGELOG roll, tag/push, signing, draft publish, hotfix path.

## Subsystems & integrations

- [`AI_CONTEXT.md`](AI_CONTEXT.md) — AI chat context flow, tool registry + how to add a tool.
- [`LOCAL_LLM.md`](LOCAL_LLM.md) — llama.cpp, LM Studio, Ollama integration.

## History & decisions

- [`IMPLEMENTATION_LOG.md`](IMPLEMENTATION_LOG.md) — phase-by-phase build history. Use to understand *why* something was built a certain way.
- [`adr/`](adr/) — architecture decision records (append-only).
- [`adr/0005-parakeet-only.md`](adr/0005-parakeet-only.md) — decision: Parakeet TDT v3 is the only transcription engine; Whisper removed from the sidecar, host, CI and settings UI.

## Cross-platform

- [`plans/windows-support.md`](plans/windows-support.md) — **active** Windows rollout plan (pipeline → audio-device correctness gate → Parakeet WebGPU accel + polish).
- [`plans/asr-engine-overhaul.md`](plans/asr-engine-overhaul.md) — **active** ASR plan: bench gates G1–G4, Whisper removal (done), AE energy results, FluidAudio as the planned Mac default.
- [`plans/linux-support.md`](plans/linux-support.md) — Linux state + gap list, **deferred** (documented, not scheduled).
- [`adr/0004-cross-platform-rollout-windows-first.md`](adr/0004-cross-platform-rollout-windows-first.md) — decision: Windows first, Linux deferred; Parakeet WebGPU/Dawn GPU (its Whisper-on-Windows clause is superseded by ADR 0005); Linux mic-only + X11/Wayland-best-effort.

## Plans (transient)

- [`plans/`](plans/) — historical implementation plans, mostly archived. Browse only when researching prior approaches.
- [`plans/product-direction-2026-12.md`](plans/product-direction-2026-12.md) — **proposal** (2026-12-03): the December 2026 product direction umbrella (waves, decisions taken, owner decisions, velocity workstream), with six plans:
  [`ai-providers-and-models.md`](plans/ai-providers-and-models.md) (Providers and portable model references, ADR 0012),
  [`desktop-ux-simplification.md`](plans/desktop-ux-simplification.md) (settings, onboarding, permissions, copy),
  [`desktop-shell-and-menubar.md`](plans/desktop-shell-and-menubar.md) (Rust presence, menu-bar panel, status tokens),
  [`dictation-polish.md`](plans/dictation-polish.md) (rule-based on-device polish, ADR 0013),
  [`ios-direction.md`](plans/ios-direction.md) (iPhone v1 as a capture device),
  [`local-agent-access.md`](plans/local-agent-access.md) (read-only MCP server, ADR 0009). Schema ownership is ADR 0014.
- [`plans/RELAY_COMPACTION.md`](plans/RELAY_COMPACTION.md) — **proposal** (2026-09-16): relay history compaction and snapshot bootstrap, awaiting owner ratification.
- Sync plans — all executed and folded into [`SYNC_SPEC.md`](SYNC_SPEC.md) §13: [`plans/SYNC_REMEDIATION.md`](plans/SYNC_REMEDIATION.md), [`plans/SYNC_PAGE_REDESIGN.md`](plans/SYNC_PAGE_REDESIGN.md) (superseded by the setup wizard), [`plans/AUDIO_ROUND_TRIP.md`](plans/AUDIO_ROUND_TRIP.md), [`plans/LIVE_SESSION_STATE.md`](plans/LIVE_SESSION_STATE.md).
