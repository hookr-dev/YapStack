# Product direction, December 2026: calmer, more honest, phone-ready

Status: **revised draft for owner review** (2026-12-03). This is the umbrella for six plans plus a velocity workstream. It states the direction, the principles, the sequencing, the decisions already taken (each one overturnable in PR review) and the few decisions only the owner can make. The contracts live in the plans and the ADRs.

Inputs: an internal study of comparable dictation, meeting and developer tools (not committed), five independent reviews (product direction, architecture, development velocity, user journeys, feasibility), and the code at `main` 80f6a6d.

## 1. Direction

**The spine doesn't move.** The Q4 meeting-memory loop (the S, SP and M series: cited summaries, speakers, recaps, Today, Obsidian) stays the product headline. This direction is supporting work that makes the app around that loop calmer and more honest. It is interleaved with the Q4 series, not ahead of it.

After this work YapStack should feel like a quiet instrument, not a control panel. You open it and it says, in plain words, whether your mic is live and whether anything is being kept. Setting up AI means connecting a provider and picking one model, and every feature follows that default until you say otherwise. Every model choice says whether text stays on this computer or is sent to a provider. Dictation comes out clean with no AI at all, because on-device rules handle hesitations, stutters, spoken punctuation, numbers and your own words. AI is an optional rewrite on top, and when it fails you get your cleaned text and an honest message, never a silent switch to another provider. The menu bar becomes a place to work from, and the speech model, accelerators and buffers move behind Advanced, where support can still reach them.

The iPhone app's first job is capture: meetings and voice notes, transcribed on the phone, that land in the desktop library. A dictation keyboard comes later, and only if a spike proves a keyboard can record.

## 2. Product principles

1. **Say what the person gets.** No model pickers or spec sheets for speech. The speech model is named only in its (i) sheet, Advanced and About. One sentence per setting, and an (i) sheet for depth.
2. **Providers and models, not profiles.** One default model, per-feature "Use default", one picker everywhere. A stored choice is never rewritten behind the user's back.
3. **Never silently fall back or re-route.** A failed provider, route or engine is surfaced with one action. No retry on another provider, recognizer or engine, on any platform.
4. **Rules before AI.** Deterministic, on-device polish runs first. The AI rewrite is optional, sees polished text, and on failure the polished text is delivered and the failure shown.
5. **Honest presence.** The mic state is derived once, in Rust, and every surface renders that one value. Mic truth beats everything. "Listening" is retired as a user word.
6. **One accent, one meaning.** Amber means capture is in progress: recording or dictating. Rewind on is a quiet neutral state. [`DESIGN.md`](../DESIGN.md) holds the full colour and type rules; the capture, record and ready tokens and the 11px floor land with #186, so #240 merges first, then #186, then this plan set.
7. **Say what leaves this computer.** Every AI choice is labelled "On this computer" or "Sent to <provider>", and one sheet explains every flow: speech, AI, sync, the model download and analytics.
8. **Calm by default, Advanced on fold.** Folds open closed, settings search knows the old technical words, and nothing support needs is deleted.
9. **Setup is derived from state.** Checklists are computed, resumable and never nag. Permissions are requested when the feature needs them, not at every launch.
10. **Audio first, words-free diagnostics.** Never lose audio. Logs, journals and activity records never contain what was said.
11. **Anything that exposes the library is local, off by default and fails closed.** Sync keeps one transport: our blind relay.
12. **Logic that more than one process needs lives in Rust.** Shared test vectors are the cross-language contract.

## 3. Approaches we rejected and why

| Approach | Why we rejected it |
|---|---|
| Around 25 settings pages and per-model option panels (reasoning effort, temperature) | We target about 10 pages with per-page Advanced folds. Per-model options are deferred (AI §11) |
| Multi-model fan-out, picker chords, background provider health timers | Not needed for v1. Fewer background network calls fits the privacy posture |
| A floating panel docked beside the System Settings window as the first permission helper | Deep links plus instructions first. Build the panel only if UAT shows people getting lost |
| A second, direct phone-to-computer transport with no server | We already run a blind end-to-end relay. A second transport doubles the trust surface and forks the data model (iOS §8) |
| A keyboard that quietly falls through to the OS recognizer when ours can't run | It breaks principle 3 and makes provenance unknowable. OS speech only as an explicit, labelled choice (iOS §4) |
| A speech worker process beside the keyboard extension | Extension memory limits are reported to kill such workers at the first prediction. Not worth rediscovering (iOS §4) |
| Separate rule implementations per platform (Swift on the phone, another port on the desktop) | One Rust crate, because `dictation_history` syncs and the same raw text must polish the same everywhere (ADR 0013) |
| "Like" removal and spoken self-correction on by default | Highest false-positive risk. Later, behind an owner-corpus gate (polish §3) |
| An agent switch that defaults to on, stored in the app database | We fail closed (a missing file means off) and keep the external reader strictly read-only (ADR 0009) |
| Editing third-party AI apps' config files to register the agent server | v1 gives a copy-paste snippet and a Test button. Config editing is deferred (agents §7) |
| A tray panel as the only UI, with search, kind chips and notes inside it | Ours sits beside a full main window with ⌘K (shell §5.2) |
| Asking before the speech model download on desktop | Desktops are rarely metered, so we download automatically and disclose size and host (UX D-UX11) |
| Selectable accents, decorative shadows, a serif display face, keys drawn as buttons, swipe typing, pets | Brand and keyboard-engine work beyond our differentiator |

## 4. Workstreams

| Plan | Headline | Size | Depends on | Risk |
|---|---|---|---|---|
| [AI providers and models](./ai-providers-and-models.md) | Connections, Profiles and Assignments become Providers + one Default model; portable model references; one `ModelPicker` with locality badges; about 17 clicks → 6 or fewer | 5 PRs (AIP0, AIP2–AIP4, AIP6; AIP1 is this docs PR; AIP5 deferred) | AIP3 needs ADR 0012 and SCHEMA1 | **High** at AIP3 (persist v35 + one Rust migration); gated by G-MIG and G-ROUTE |
| [Desktop UX simplification](./desktop-ux-simplification.md) | Plain Transcription page, Advanced/Diagnostics, settings nav + search, welcome checklist, permission helper, voice guide | 10 PRs (UX1, UX2, UX4–UX10, UX8a) + copy pass UX0 | SH1 for UX1; SH2 for UX2; AIP6 for UX7 | Low technical; copy rulings per wave |
| [Desktop shell and menu bar](./desktop-shell-and-menubar.md) | One Rust presence state with leased claims, 4-state menu-bar icon, tray panel, status tokens, amber = capture in progress | 7 PRs (SH1–SH7) + spikes SH-S1, SH-S2 (anchoring only) | SH-S1 + SH2 before SH3 | Medium: native panel behaviour, the claim model |
| [Dictation polish](./dictation-polish.md) | Rust `yapstack-polish` crate written by us; styles on slots; AI rewrite on top | 7 PRs (PL1–PL7; PL0 is this docs PR) | ADR 0013; PL1 after AIP2; PL6 after AIP3 | Medium: false positives, gated per capability |
| [iOS direction](./ios-direction.md) | v1 = a capture device (meetings and voice notes) that feeds the desktop library; keyboard only after G0.6 | Milestones M0–M4 | PL1 + PL7, AGPL counsel, snapshot bootstrap for pairing | **High**: platform limits, background inference, App Store licensing |
| [Local agent access](./local-agent-access.md) | Read-only stdio MCP server `yapstack-mcp`, per-client views, Settings → Agents, snippet + Test hook-up | 7 PRs (LA1–LA7; LA0 is this docs PR; LA5 is now snippets + Test, no config editing) | ADR 0009; SCHEMA2 before LA1; LA7 after summaries | Medium: WAL and CRR-cutover concurrency |
| **Schema ownership** (ADR 0014) | TS runtime schema patches move to Rust migrations; `crates/yapstack-schema` | 2 PRs (SCHEMA1, SCHEMA2) | none | Medium: FTS triggers on CRR tables |
| **Velocity** (§5.2) | Faster checks and CI, changelog fragments, a ledger check, a deterministic dev rig and state gallery | 4 PRs (VEL1–VEL4) | none | Low |

**ID prefixes** (so nothing collides with Q4's AI1–AI6, S1–S9, SP*, M*): `AIP`, `UX`, `SH` (spikes `SH-S`), `PL` and `PD` (polish PRs and decisions), `LA`/`OD`, `IO` (iOS decisions), `SCHEMA`, `VEL`. iOS screen ids S1–S14 are screens, not PRs. UX3 is retired: it merged into UX2.

**Where the meeting-experience gaps go** (O-1). Degraded capture during a meeting (a silent mic, a dropped device) belongs to SH presence and the status card. The post-meeting surface belongs to the Q4 S series. Library search belongs to UX6 (settings) and LA (agents), with in-app library search staying with its Q4 owner.

**Shared vocabulary.** Provider · Model · Default model · Use default · Unavailable · On this computer / Sent to <provider> · Polish · Style · Personal words · AI rewrite (never "cleanup") · Rewind on / Rewind paused · Start from earlier · Recording / Dictating · Agents. New installs name the default slot "Dictate"; existing slots keep their names.

## 5. Sequencing

### 5.1 Waves

Waves are lettered so they don't collide with the Q4 plan's numbered waves. Shared foundations land first. Bug fixes never wait for a wave. PRs that edit the same files are stacked: the child's base is the parent's branch (O-15).

| Wave | Runs in parallel | Why here |
|---|---|---|
| **A: quick wins + paper** | **AIP0** (surface dictation AI failure) · **UX8a** (request Screen Recording only when needed) · this **DOCS** PR (ADRs 0009, 0012, 0013, 0014) · **VEL1** · **VEL2** · **SH1** tokens · spike **SH-S1** | Two real bugs ship now. The ADRs, tokens and tooling unblock everything else |
| **B: shared foundations** | **SCHEMA1** → **SCHEMA2** · **AIP2** (stacked on AIP0) → **PL1** (stacked on AIP2) · **UX1** (after SH1) · **SH2** presence · **VEL4** dev rig · **LA1** (after SCHEMA2) | Each is a foundation others consume: one schema owner, the resolver, the crate, the presence value, the gallery |
| **C: headline changes** | **AIP3** (persist v35; after AIP2 and SCHEMA1) · **UX2** status card + Diagnostics (after SH2 and UX1) · **UX4** settings regroup · **SH3** tray panel · **PL2–PL4** · **LA2–LA3** · **iOS M0** spikes | One headline per plan, little file overlap |
| **D: surfaces** | **AIP4** Providers list · **UX5** Rewind, **UX9** error copy, **UX10** journal · **SH4**, **SH5**, **SH6** · **PL5** personal words, **PL6** styles + slot (persist v36) · **LA4**, **LA5**, **LA6** · **iOS M1** | Builds on the C headlines |
| **E: setup + finish** | **AIP6** Connect/Use-it → **UX7** checklist → **UX8** permission helper · **UX6** settings search (after the settings pages settle) · **SH7** type-floor sweep · **PL7** when an iOS target exists · **LA7** after summaries · **iOS M2+** | Onboarding needs the final AI and settings surfaces |

```
AIP0, UX8a ─────────────────────────────── (ship now, independent)
AIP0 ─▶ AIP2 ─▶ PL1 ;  AIP2 + SCHEMA1 ─▶ AIP3 ─▶ AIP4 ─▶ AIP6 ─▶ UX7 ─▶ UX8
                          AIP3 ─▶ PL6 (slot style after the tri-state AI choice)
SCHEMA1 ─▶ SCHEMA2 ─▶ LA1 ─▶ LA2 ─▶ LA3 ; LA2 ─▶ LA4, LA5 ─▶ LA6 (after UX4) ; Q4 S6 + M5 ─▶ LA7
SH1 ─▶ UX1 ;  SH1 ─▶ SH2 ─▶ UX2 ─▶ UX4 ─▶ UX5 ;  SH-S1 + SH2 ─▶ SH3 ─▶ SH4 ;  SH1 + SH2 ─▶ SH5 ;  SH1 ─▶ SH7
UX1 ─▶ UX9 ;  UX2 ─▶ UX10 ;  AIP4 + PL5 + LA6 ─▶ UX6
PL1 ─▶ PL2 ─▶ PL3 ─▶ PL4 ─▶ PL5 ─▶ PL6 ;  PL1 ─▶ iOS M0 ─▶ M1 (needs PL7)
VEL1, VEL2 (wave A) ;  VEL3 folds into VEL1 ;  VEL4 (wave B)
```

**Hot files, serialized on purpose:**
- `useDictation.ts` stop path: AIP0 → AIP2 → PL1, then AIP3 and PL6 stack on them.
- `TitleBar.tsx`: SH2 (presence chip) before UX2 (status card and words). UX3 merged into UX2 so the file is reworded once.
- Settings chrome: UX6 search lands after AIP4, PL5 and LA6, so its row-integrity gate doesn't tax every settings PR.
- Tray strings in `lib.rs`: SH2 only.

**In-flight work that collides:**
- Land or close dependabot **#125** (openai 7) before AIP2 and AIP3; it changes the client the resolver builds.
- Rebase anything that adds `windows` crate features after **#179** (windows 0.62).
- **#182** (website), SH3 and LA4 all edit `tauri.conf.json`; changelog fragments (VEL2) remove the CHANGELOG collision.
- `perf/virtualize-transcript` touches `NoteDetailView.tsx` and `docs/FRONTEND.md`, which UX9 and SH1 also edit.

### 5.2 Velocity workstream

The owner's review time is the bottleneck, then the agents' loop time. These four PRs cut both and touch no product code.

| PR | What | Why |
|---|---|---|
| **VEL1** | `pnpm check:changed` for the inner loop, plus CI path filters behind one aggregate required check. `main` pushes stay unfiltered so the release green-commit check holds | CI takes 21–23 minutes per PR, mostly the macOS Rust job, even for docs and website PRs |
| **VEL2** | Changelog fragments in `changelog.d/`, a release assembly script, and the steps in `docs/RELEASE.md`. A tagged alpha every two weeks while the waves run | CHANGELOG.md is the most-edited file and the main source of merge churn. Each wave's UAT then targets a known build |
| **VEL3** | A CI check that ADR numbers, migration versions and persist versions are unique and monotonic. Folds into VEL1 if small | This study collided on ADR and persist numbers twice |
| **VEL4** | A deterministic dev rig: a replay speech engine in the sidecar behind a cargo feature that release builds don't enable, a fake OpenAI-compatible server, a seeded library, and a DEV-only state gallery (`?window=gallery`) with Playwright screenshots | Copy rulings and UAT happen on one page instead of by hand in a running app. Presence edges and the dictation pipeline get end-to-end tests without a 600 MB model |

**Process changes that go with it:** plan rows of about 300 characters, at most two review rounds per plan, silence counts as acceptance for decisions that aren't ask-first, copy is ruled once per wave on the gallery, and each wave gets one batched UAT session.

**Reconciled with the Q4 plan:**
- **AI series:** AI1 is merged. AI2 → AIP2, AI3 → AIP0, AI4 absorbed into AIP4, AI6 superseded by AIP3's Models section, AI5 follows AIP4. Q4 S7 and M6 depend on AIP2 instead of AI2.
- **Still in flight elsewhere:** FP2b-2, the SP series, A1b, and transcript virtualization (B1/B2). They touch none of this study's files except as follows:
  - Q4 FP4's "Background tasks" row goes to Diagnostics (UX2).
  - SP5 re-adds "Label speakers" with the UX `Notice` and row pattern.
  - If A1b still lands, it must not resurrect `ParakeetModelSection`, which UX1 deletes; variant facts go to Speech details.
- **Agents (roadmap M-5):** Q4 marked it "not in this delivery". This direction pulls v1 forward in parallel (O-13), because it touches no shared files until LA4.

## 6. Ledgers this study adds

**ADRs.** This docs PR adds four, all **Proposed**:
- **0009**: local agent access.
- **0012**: providers and portable model references.
- **0013**: deterministic dictation polish in a shared Rust crate.
- **0014**: Rust migrations own all local schema.

**0010 and 0011 stay reserved** for Spaces and voiceprints. **The next free number is 0015.** Candidates: the keychain move (AI §8), QR-bound approval with a CRYPTO_SPEC amendment (iOS IO4), and the Obsidian/`yapstack://` ADR (Q4 M0). The Q4 ledger (q4 §4.5, untracked) needs its numbers updated to match: 0009 MCP, 0010 Spaces, 0011 voiceprints, 0012–0014 from this study, next free 0015.

**SQLite migrations.** Desktop migrations end at v18, and the Q4 ledger reserves v19–v30.
- **v31: SCHEMA1** (FTS5 tables, triggers and backfill, `chat_context_settings`, the runtime column additions, moved from TypeScript).
- **v32: AIP3** (`chat_context_settings.model_ref` and its backfill).
- Whichever merges first takes the lower free number, and the other renumbers at rebase (q4 §4.4 rule).

**Settings persist** (Zustand, currently **v33**, shipped in #141):
- **v34**: UX8a (#187: the Screen Recording asked-once flag).
- **v35**: AIP3 (Profiles → portable model references, the tri-state slot AI choice, the keyless migration map).
- **v36**: PL6 (slot `style`; existing slots get Verbatim, which reproduces today's output).
- Whichever merges second renumbers at rebase.
- **No bump**, because each is a new top-level key that `merge` backfills (q4 C18): "Start Rewind when YapStack opens" (D-UX2), Hide text (shell O6), personal words (PL5), AIP4's kind widening, the checklist dismissal (an existing `completedFlows` map), and the first-close notice flag (SH5).
- Q4 SP5's planned "v33" is stale and takes the next free number when it merges.

## 7. Decisions

### 7.1 Taken by the orchestrator (overturnable in PR review)

The owner asked for the plans to be built without stopping for directional calls. These are the calls made. Each PR that relies on one says so, and rejecting the PR overturns it.

| ID | Decision |
|---|---|
| O-1 | The Q4 meeting-memory loop stays the headline. Meeting-experience gaps go to their natural owners (§4) |
| O-2 | iOS v1 is a capture device that feeds the desktop library. The keyboard comes only if G0.6 proves in-keyboard recording |
| O-3 | All six plans run in wave order. The overbuild cuts (§8) are deferred, not built |
| O-4 | Colour and type follow [`DESIGN.md`](../DESIGN.md): amber means capture in progress, Rewind on is a quiet neutral state |
| O-5 | "Listening" is retired: "Rewind on", "Rewind paused", "Start from earlier". Dictation flips the menu-bar icon to recording |
| O-6 | The Transcription page says "Speech recognition on this computer". The model is named in its (i) sheet, Advanced › Speech details and About. The jargon gate bans engine and brand names in default views, not the word "model" |
| O-7 | ADR 0012 uses portable model references (provider kind plus account identity, resolved on each device), settled before persist v35 |
| O-8 | Polish v1 covers protected spans, spoken commands, numbers, stutters and hesitations, personal words and four styles. "Like" removal stays off. PL1 stops dropping legitimate one-word dictations and flags the change |
| O-9 | Rust migrations own all schema (ADR 0014). SCHEMA1 lands before LA1 and AIP3 |
| O-10 | Presence uses leased claims with heartbeats, mic truth wins, and events carry sequence numbers |
| O-11 | Logic more than one process needs lives in Rust; shared test vectors are the contract |
| O-12 | New installs: dictation slots get a rules-only style with AI Off until a provider exists. Existing slots are unchanged |
| O-13 | Agent access v1 is a read-only stdio binary, off by default, hooked up with a copy-paste snippet and a Test button |
| O-14 | API keys stay under ADR 0003 for the AIP series. A Rust-routed fetch scoped to each provider's own address is a follow-on |
| O-15 | PRs on overlapping files are stacked on the parent PR's branch |
| O-16 | No mention of the products this direction was researched from, in code, docs, commits or PRs. Nothing is copied; polish rules are written independently, so there is no third-party notice |

The plans' own decision tables mark which of their items these settle. Everything else in those tables is a recommendation the implementer acts on unless the owner overrules it in review.

### 7.2 Remaining for the owner

Only these need the owner. None of them blocks desktop work.

1. **AGPL on the App Store** (iOS decision 1). Counsel before any external TestFlight or App Store build. Internal iOS development can start now. Dual-licensing the iOS target is the cleanest option if every contributor agrees.
2. **Hosted relay (B1).** A business decision. Phone pairing uses whatever relay the desktop already uses, so it isn't blocked, but without B1 sync stays limited to self-hosters on every platform.
3. **Background Inference entitlement request** (iOS IO5). Whether to apply now. It may not cover warm-session decode at all (iOS §12, G0.5).
4. **Copy rulings, once per wave** on the state gallery (VEL4): the UX `[copy]` lines, AI public copy, shell strings, polish copy, agents copy, iOS copy, and the Windows SmartScreen download-page wording. Implementers ship ruled text verbatim.
5. **Owner UAT gates.** G-UAT (AI), G-P (permissions on a fresh macOS account), AG-1/AG-5 (panel and platforms), G-P7 (polish), G8 (agents usefulness), and the iOS M-gates. They are the owner's call and are never relaxed to pass.
6. **Polish corpus, thresholds and word-frequency source** (PD5, PD6, PD12). Who labels the private dictation corpus, ratifying the gates before any tuning, and which English frequency list (and its licence) fuzzy sound-alike matching uses once it is scheduled.

## 8. Deferred (the overbuild cuts, O-3)

These were in the first drafts and are not built in this series. Each plan's own Deferred list says why.

- **Model favorites and recents** (AIP5), including seeding favorites from Profiles in the v35 migration. That is speculative persisted state.
- **Config editing for seven AI clients** (LA5). v1 ships a copy-paste snippet and a Test button.
- **PL1's fuzz, language and Swift-parity gates.** Fuzzing becomes a nightly job. The language gate arrives with the first English-only rule (PL2). Swift parity arrives with PL7.
- **The tray panel's snapshot revision counter.** It guards a race on a local event bus that no one has observed.
- **Paste into the previous app on Windows.** Windows v1 ships Copy only in the panel.
- **Turning the token lint rule into an error** before the token migration finishes. It stays at warn; the flip is a follow-up once the allow-list is empty.
- **Fuzzy sound-alike matching for personal words** until an English word-frequency source is chosen. v1 uses exact phrases and the user's own "sounds like" hints.

## 9. Ask-first roll-up (AGENTS.md)

| Category | Items |
|---|---|
| ADRs | 0009, 0012, 0013, 0014 (this docs PR, Proposed); later 0015+ (keychain, QR-bound approval + CRYPTO_SPEC, Obsidian/`yapstack://`) |
| Persisted settings | v34 (UX8a), v35 (AIP3), v36 (PL6); release notes say downgrade isn't supported |
| SQLite schema | SCHEMA1 (v31, moves existing objects), AIP3 `model_ref` (v32). iOS pairing: slots and personal words as CRR rows (ADR 0006) |
| New crates | `yapstack-schema` (SCHEMA2), `yapstack-polish` (PL1), `yapstack-library` (LA1), `yapstack-mcp` (LA2), the mobile FFI crate (PL7) |
| Tauri commands | SH2: `get_shell_presence`, `claim_shell_presence` · SH3: `show_tray_panel` / `hide_tray_panel` · SH4: `paste_from_panel` · UX8: `check_microphone_permission`, `check_accessibility_permission`, `open_privacy_settings` · PL1: `polish_text` · PL5: `set_polish_lexicon` · LA6: the Agents command set. AI: none |
| Bundle / config | SH3: the `tray-panel` window + capability entry · LA4: `externalBin` `yapstack-mcp`, signing, installer |
| New dependencies | `rmcp` (LA2), possibly an HTML→text crate (LA1, a small hand-written walker preferred), UniFFI toolchain (PL7), `unicode-normalization` if not already present (PL1) |
| Public / in-app copy | Everything in §7.2 item 4 |

There is no third-party notices file. Nothing in this series copies code, tests or data from another product.

## 10. Follow-ups (not done in this pass)

- **Q4 ledger (untracked) needs its numbers updated:** q4 §4.5 to the ADR numbers in §6 (0010/0011 reserved, next free 0015), q4 §4.3 to reserve v31 (SCHEMA1) and v32 (AIP3), q4 §4.4 to v34/v35/v36 and SP5's stale v33. Mark AI2/AI4/AI6 as absorbed or superseded and AI3 = AIP0.
- **Roadmap §10 ledger** lists MCP as 0008 and Spaces as 0009. Correct it to the numbers above. The roadmap principle "every AI feature uses an assigned Profile" becomes "a chosen or default model".
- **Worktree `ios-mobile.md`.** When that branch resumes, fold in `ios-direction.md`: v1 is capture-first, AI failure follows PD2, "settings sync" as a prerequisite becomes IO3, "Clean" becomes polish-only, and keyboard recording through WebKit is unverified.
- **GLOSSARY / UBIQUITOUS_LANGUAGE:** add the §4 vocabulary with the PRs that introduce each term.
- **`docs/STATE_MACHINES.md`:** who owns each lifecycle, and who writes and reads each shared key (presence claims first).
- **Typed events and a feature-flag registry** (tauri-specta event support, then a real flag list), and `yapstack-mcp` doubling as a terminal CLI.
- **A local ESLint plugin** that encodes design decisions: tokens only, banned terms, no raw error toasts. Plus Clippy bans in Rust.
- **Not yet planned anywhere:** a desktop "How your words get here" Polish step for dictation, and sharing ANE cache-pruning policy between desktop and iOS (iOS §5).

## 11. Seams resolved

- **ADR numbers.** AI takes 0012, polish 0013, agents keeps 0009, schema ownership takes 0014.
- **Model references** are portable (kind + account identity + model id), so synced slots resolve on each device instead of arriving Unavailable.
- **Schema.** One owner (Rust). AIP3's column is one migration; LA1's fixture comes from the schema crate and includes FTS5.
- **Presence.**
  - Rust presence (SH2) is the only state source, with leased claims for renderer-owned lifecycles and a `seq` on every event.
  - The status words table lives in Rust beside it and travels in the payload, so the tray and every window say the same thing.
  - The popover-to-card change has a single owner, UX2.
- **Rewind vocabulary and colour.** "Rewind on / Rewind paused / Start from earlier", in a quiet neutral state. Amber only while recording or dictating.
- **Dictation slots.**
  - One slot shape {style, AI: Off | Follow | model, prompt}, described in the AI and polish plans.
  - New installs: Standard style, AI Off until a provider exists, with an explicit checkbox in the Connect flow.
  - Existing slots: Verbatim, unchanged output, no rename.
  - The failure path is identical everywhere: polished text delivered, failure in the destructive token, never another provider.
- **iOS AI failure** follows PD2 (insert polished text, Retry AI / Undo).
- **Jargon gate.** Engine and brand names are banned from default views; "model" is allowed, so the AI picker and "AI rewrite: needs a model" pass.
- **Duplicated work.**
  - The onboarding AI step is owned by AIP6 and hosted by UX7.
  - The Accessibility/permission helper is owned by UX8; SH4 links to it.
  - The Screen Recording bug is UX8a, corrected to gate on the capture source and the permission status.
- **Windows first run.** SmartScreen wording (UX7's docs task), a microphone-privacy checklist row (UX8), and a first-close notice (SH5).
