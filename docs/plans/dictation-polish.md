# Dictation polish: on-device, rule-based, shared by desktop and iOS

Status: **revised draft for owner review** (2026-12-03). Revised after five independent reviews; orchestrator decisions O-1 to O-16 are applied and marked overturnable in [the umbrella](./product-direction-2026-12.md) §7.
Inputs: an internal study of comparable dictation, meeting and developer tools (not committed), five reviews, and the code at `main` 80f6a6d.
Decision record: [ADR 0013](../adr/0013-deterministic-dictation-polish.md) (Proposed).

## TL;DR

- **Rules always on, AI optional on top.** Every dictation goes through a deterministic, on-device **polish** pass: hesitation removal, stutter collapse, spoken formatting commands, numbers, and your own words. It runs in a few milliseconds and needs no provider. An AI rewrite is an optional layer that receives the *polished* text. If the AI fails, the polished text is delivered and the failure is shown. It never silently falls back.
- **Rule-based polish is enough for clean dictation.** Good dictation tools get most of their quality from deterministic rules tuned against real dictations, not from a language model.
- **One implementation: a pure Rust crate `yapstack-polish`.** Desktop calls it through one Tauri command. iOS calls it later through UniFFI, from one FFI crate built with Cargo features. There is no Swift copy and no TypeScript copy. Rules, tests and word tables are written independently from the behaviour this plan describes.
- **Styles become a field on the dictation slot.** A slot is keybind + output + style + AI (Off | Follow dictation default | a specific model) + prompt, the same slot [`ai-providers-and-models.md`](./ai-providers-and-models.md) §7 describes.
- **New installs get polish; existing users keep today's output.** New installs ship slots on Standard with AI Off until a provider exists. Existing slots migrate to Verbatim, which reproduces today's output, and are not renamed (O-12).
- **English first.** Parakeet transcribes 25 European languages and reports no language ID. A language gate arrives with the first English-only rule (PL2). Until then nothing English-specific runs.

## 1. Where we are today

| Fact | Where |
|---|---|
| Dictation text is assembled in the renderer by joining live segments with a space | `apps/desktop/src/hooks/useDictation.ts:269` |
| A whole-text "non-actionable" check in TS drops some dictations entirely. It is **not** a copy of the Rust hallucination lists: it also drops legitimate one-word dictations such as "yes" and "okay" | `useDictation.ts:32-44` vs `crates/yapstack-common/src/hallucination.rs` |
| The Rust confidence-based tier never fires, because Parakeet reports confidence 1.0 | `engines/parakeet.rs:353-362` |
| Per-segment filtering (always-reject, repetition, marginal) happens in the sidecar | `crates/yapstack-transcription-sidecar/src/engines/mod.rs:293` (`should_include_segment`) |
| There is **no** text post-processing beyond that: no hesitations, numbers, commands or vocabulary | — |
| AI rewrite needs a slot Profile + prompt. Shipped slots have `profileId: null`, so "Clean & Focus" and "Engineer" behave exactly like Raw | `stores/appStore.ts:254-290`, `DictationTab.tsx:247` |
| AI failure delivers raw text and only `console.error`s it | `useDictation.ts:481-484` (fixed by AIP0) |
| Raw ASR text is already stored per dictation (`input_text`) next to `output_text`. `dictation_history` is a **synced** table | `useDictation.ts:438`, `crates/yapstack-sync/src/schema.rs:31` |
| Slots and all settings are localStorage-only and do not sync | `appStore.ts:3316` |

Two consequences shape the plan. Raw text is already kept, so restyle and evaluation can always start from the raw transcript. And "unsure word" underlines can't be built on desktop until the engine exposes token probabilities (Deferred).

## 2. Design lessons for rule-based polish

- **Explicit commands must survive later rules.** If "comma" or "new line" becomes a plain character too early, a later stutter or style rule can erase it. Commands become typed tokens that no later stage can touch. String placeholders embedded in text are a known bug class (a placeholder's own characters can match a later rule), so we don't use them.
- **Protect literals first.** URLs, emails, code-like tokens and versions are masked before any rewriting, so a number rule can never change "v2.10" or a URL.
- **Bind the style doc to tests.** The style table is a committed doc pinned by a golden test, so changing one forces changing the other.
- **Personal-word matching is where false positives live.** Fuzzy matching against a list of names replaces everyday words unless it is guarded by how common the heard word is. Recognizer confidence does not help, because misheard everyday words come back with high confidence. That is why fuzzy sound-alike matching waits for a frequency source (§3, Later).
- **Evaluate on the owner's own dictations, per occurrence.** Label each candidate change as change/keep, tune on one half, report on the other, and count any collateral word change as a failure.
- **Cost is negligible.** A rule pass over a short dictation takes milliseconds, far below the stop-to-paste budget.

## 3. Capabilities

Effort: S ≤ 1 day, M ≈ 2–4 days, L ≈ a week+ (rules + tests + eval).

### v1 (this plan's PRs, O-8)

| # | Capability | Why now | Risk | Effort |
|---|---|---|---|---|
| 1 | **Protected spans**: URLs, emails, paths, code-like and `camelCase` tokens, versions, already-written @handles and #tags pass through byte-identical | Foundation every other rule depends on | Low | S |
| 2 | **Whole-text drop in the crate**: the existing Rust hallucination rules plus pure hesitations ("um", "uh…" and nothing else). Legitimate one-word dictations ("yes", "okay", "thanks") are **kept**. The TS list is deleted | Removes a duplicated list and fixes dropped one-word dictations. A flagged behaviour change (§4.3) | Low | S |
| 3 | **Hesitation removal** (um, uh, er, erm, hmm as a standalone filler) | The most visible "messy transcript" signal | Very low | S |
| 4 | **Stutter collapse** ("I I think", "the the", "in the in the box", "f- fidgeting"), with a keep-list ("had had", "that that", "very very", "no no no" kept as said) | Cheap and high-value | Low with keep-list | S |
| 5 | **Spoken formatting commands**: new line, new paragraph, period / full stop, comma, question mark, exclamation point, colon, open/close quote, open/close paren | Explicit user intent. Each cue is fenced so "the period of time" stays prose | Medium: needs the fencing guards | M |
| 6 | **Numbers (core)**: years, percentages, decimals, money, clock times after at/by/until, numbers ≥ 10 as digits. Small numbers 2–9 follow the style. Neighbour agreement ("8 or 9, maybe 7"). An idiom keep-list we write ourselves ("high five", "cloud nine", "no one") | Visible polish | Medium | L |
| 7 | **Personal words**: exact-phrase canonical spelling ("claude code" → "Claude Code") plus user-given *sounds like* hints ("cooper netties" → "Kubernetes") | Names are the top dictation complaint. Exact matching has no everyday-word risk | Low | M |
| 8 | **Styles**: Verbatim, Standard, Formal, Casual (§5) | Replaces the "AI or nothing" choice | Low | M |

"Like" removal stays off (O-8).

### Later (each a separate PR with its own eval gate)

| Capability | Why later |
|---|---|
| Chunk-seam repair (a period the recognizer put at a chunk boundary after "the/a/my/and…" is dropped) | Real but narrow; needs boundary-aware fixtures first |
| Fuzzy sound-alike matching for personal words | Needs an English word-frequency source to guard everyday words. Choosing one (generated by us, or a licensed list) is an open item |
| A built-in brand-spelling list ("chat GPT" → ChatGPT) | Curated data we'd own and maintain; ships after personal words prove out |
| Spoken @handles ("at sign kevin" → @kevin) | Mostly chat and dev use; the bare form needs heavy filtering |
| Spelled letters → word ("D-A-A-N" → "Daan") | Ships after personal words so there's a place to save the result |
| Restyle from history ("Copy as Formal") | Needs styles first. Desktop restyle is a copy action |
| Learned mishearings from fixes in history | Needs a fix UI first |
| Filler "like" removal | Highest false-positive risk. Only behind an owner-corpus gate |
| Spoken self-correction ("Tuesday, scratch that, Wednesday") | It removes words |
| Emoticons, Very Casual / Excited styles | Texting styles; fit iOS better |
| Unsure-word underlines | Blocked: no token probability from parakeet-rs |
| Non-English rule packs | Needs per-language corpora and labels |
| ASR vocabulary biasing fed by personal words | Roadmap item; this list is its input |

## 4. Pipeline order and invariants

### 4.1 Order

```
raw segments ──► 0 assemble ──► 1 normalize (NFC, whitespace)
  ──► 2 whole-text drop (hallucination rules, pure hesitation → NonActionable; stop here)
  ──► 3 language gate (from PL2) ── non-English ──► neutral path: 4, 7 (exact only), 10, 11
  ──► 4 protect literals                                     → protected spans
  ──► 5 spoken commands → command tokens                     → protected tokens
  ──► 6 disfluency: hesitations, stutters
  ──► 7 personal words: exact phrases and sounds-like hints  → protected spans
  ──► 8 numbers + ordinals (style-aware small numbers)
  ──► 9 style finish (casing, commas, final mark, formal expansions)
  ──► 10 restore tokens and protected spans
  ──► 11 tidy (spacing around punctuation, collapse repeated marks)
  ──► [optional AI rewrite] ──► 12 post-AI canonical spelling of personal words found in the output
```

Why this order:

- **Protect first (4).** A version string or a URL with a number in it can never be rewritten.
- **Commands before disfluency and style (5 before 6–9).** "new line new line" is two intentional newlines, and stutter collapse must never see it as a repeat. This is the **commands-before-style** invariant.
- **Personal words before numbers (7 before 8).** A saved "Area 51" is protected before number rules run.
- **Style last (9).** The style decides casing and punctuation density, never content.
- **The AI sees polished text.** Fewer tokens, commands applied, names spelled right. Stage 12 only restores the canonical spelling of personal words the AI changed in case.

### 4.2 Invariants (each one is a test)

| ID | Invariant | Test |
|---|---|---|
| I1 | Protected spans are byte-identical in the output | proptest with injected URLs, emails and code |
| I2 | Every explicit spoken command produces its mark in every style | table test across styles |
| I3 | **Determinism**: same raw + options + lexicon → same bytes on every platform | golden fixtures in Rust CI; through the Swift binding once PL7 lands |
| I4 | **Idempotence**: `polish(polish(x)) == polish(x)` | proptest over the fixtures |
| I5 | **No invention**: every output word is an input word or comes from a rule table | provenance check over the eval corpus |
| I6 | **Raw is never lost**: `input_text` stays the raw ASR | DB write test |
| I7 | **Language gate** (from PL2): no English-only stage fires on text classed non-English | non-English fixtures |
| I8 | **Never fails the dictation**: no panics; the boundary returns the raw text on an internal error and counts it | unit tests at the boundary; a nightly fuzz job (not a merge gate) |
| I9 | Latency: p95 ≤ 5 ms for 150 words on desktop CI hardware | criterion bench |
| I10 | **Edit log**: every change is reported as (kind, output range, original text) | the scorer and later UI both read it |

### 4.3 PL1's behaviour change: one-word dictations

Today the TS non-actionable check drops whole dictations that are a single common word, so a user who dictates "yes" or "okay" into a chat gets nothing pasted and no message. PL1 replaces that check with the crate's whole-text drop, which keeps those words and drops only:
- the existing Rust hallucination rules (`yapstack-common::hallucination`);
- a dictation made only of hesitations ("um", "uh, um").

The PR is labelled a behaviour change, its changelog fragment says "Short dictations such as 'yes' or 'okay' are no longer discarded", and a table test pins both sides (kept words and dropped hesitations).

## 5. Styles, and how they relate to dictation slots

### 5.1 Style presets (v1)

| | Verbatim | Standard | Formal | Casual |
|---|---|---|---|---|
| Whole-text drop, literal protection | yes | yes | yes | yes |
| Hesitations, stutters | — | removed | removed | removed |
| Spoken commands | — | applied | applied | applied |
| Personal words | exact casing only | all | all | all |
| Numbers 2–9 on their own | as said | digits | words | digits |
| Recognizer commas | as said | as said | kept | dropped, except in lists |
| Final period | as said | as said | added | dropped |
| gonna / wanna / cuz | as said | as said | going to / want to / because | as said |

Standard means "clean, don't restyle": it trusts Parakeet's punctuation and casing and removes only clear noise. Verbatim reproduces today's output. The table is mirrored as `docs/DICTATION_STYLES.md`, added in PL6 and pinned by a golden test table.

### 5.2 Slots

A slot is the one [`ai-providers-and-models.md`](./ai-providers-and-models.md) §7 describes. Beside its name, binding and output action it holds:

- a **style** (new; the polish rules, always applied);
- an **AI** choice: **Off | Follow dictation default | a specific model** (AIP3's tri-state model reference). "Off" means no text leaves the device; the style still applies;
- the **prompt**, unchanged and kept on the slot.

Field layout belongs in the TS type.

- **Style is a field, not a slot type.** Rules are the base layer; the AI rewrite is an optional second layer.
- **Existing users (O-12).** The v36 persist migration (PL6, after AIP3's v35) gives every existing slot `style: verbatim`, which reproduces today's output exactly. No slot is renamed. Standard is one click away on each card; nothing nags.
- **New installs (O-12).** Default slots ship on Standard with AI Off. The raw default slot is named "Dictate". When the user connects a provider, the Connect "Use it" step (AIP6) offers the checkbox that sets Clean & Focus and Engineer to Follow.
- The Dictation tab shows the style as a segmented control on each SlotCard. The AI row is **always visible**: "AI rewrite: off", "AI rewrite: GPT-5.4 Mini", or "AI rewrite: needs a model". Run the frontend design workflow first (docs/FRONTEND.md, SlotCard family).
- GLOSSARY gains **Polish**, **Style**, **Personal words** and **AI rewrite**. The **Dictation** entry becomes "polished by the slot's style, optionally rewritten by AI".

### 5.3 AI layering and failure

```
raw ──► polish(style) ──► AI rewrite? ──ok──► post-AI spelling ──► deliver
                              └─fail──► deliver polished text + surface failure
```

- Failure shows on one surface, the red pill/bubble end state with the short reason and **Open provider** (the full reason on the history row is a scoped follow-up; the rule and copy live in [`ai-providers-and-models.md`](./ai-providers-and-models.md) §6). No toast. It never routes to another provider and never retries silently.
- AIP0 ships first and delivers raw text with the failure surfaced. When PL6 lands, the delivered fallback becomes the polished text.
- iOS follows the same rule (PD2, taken; [`ios-direction.md`](./ios-direction.md) §6).
- Personal words are **not** sent to the provider. Stage 12 restores their spellings in the AI output.

## 6. Shared-crate architecture

### 6.1 Approaches we rejected and why

| Option | Verdict |
|---|---|
| Swift rules on iOS with a separate desktop implementation | **Rejected.** `dictation_history` syncs, so the same raw text must polish the same everywhere. Two implementations drift |
| TypeScript in the renderer, JavaScriptCore on iOS | Rejected. Keeps logic in the renderer, and JSC in a keyboard extension costs memory |
| Swift everywhere | Rejected. Windows is supported |
| Adopting an existing open-source rule set | Rejected. Rules, tests and word tables are written independently; nothing is copied, so no third-party notice is needed |
| **Rust crate + Tauri command + UniFFI** | **Chosen.** One implementation, one golden suite |

### 6.2 Crate design

- **`crates/yapstack-polish`** is a pure library: no I/O, no `tauri` or `specta` (PRINCIPLES DTO boundary). Dependencies are `serde` and `unicode-normalization`, ideally no regex engine; a tokenizer is smaller and faster. Data tables (idioms, number words, hesitations) are embedded and parsed lazily once.
- **Token stream, not string placeholders.** Text is tokenized into words, numbers, punctuation, space, protected spans and commands. Protected and command tokens are opaque by type.
- **Interface, in prose.** One entry point takes the recognizer's **segments** (not a joined string, so boundary-aware rules know the real boundaries), the slot's options (style, language hint, enabled capabilities) and a compiled **lexicon** of personal words. It returns either "non-actionable" or the polished text with the detected language and the edit log. The lexicon is built once and carries a version. Signatures live in rustdoc.
- **Desktop.** One Tauri command, `polish_text` (ask-first). The lexicon is held in managed state and replaced by `set_polish_lexicon` (PL5) when personal words change. `useDictation.ts` keeps the segment list, calls the command after the stop wait, and deletes `NON_ACTIONABLE_PATTERNS`. One IPC hop, well under a frame.
- **iOS (C11).** One FFI crate, `crates/yapstack-mobile-ffi` (UniFFI, `staticlib`), built twice with Cargo features: `polish` for the keyboard extension and `full` (polish, later schema and sync) for the app. Each binary links exactly one static library, so the keyboard never links sync, crypto or cr-sqlite. The XCFramework is built for `aarch64-apple-ios` and `aarch64-apple-ios-sim` in macOS CI.
- **Keyboard budget.** The `polish` artifact must stay ≤ 3 MB on disk and ≤ 8 MB resident; CI checks the size. In the iOS plan the app runs transcription and polish; the keyboard would link the library only for restyle.

Rules, tests and word tables are written independently from the behaviour described here; nothing is copied, so no third-party notice is needed.

## 7. Personal words UX

- **Settings → Dictation → Your words.** A list of entries. Each entry has a spelling ("Kubernetes", "Daan", "YapStack") and optional *sounds like* hints ("cooper netties"). Plain-text import/export, one per line. Limit 500 entries.
- **Add from history.** In a dictation history item, select a word and choose "Always write as…". This adds the heard text as a *sounds like* hint on that entry.
- **Storage.** Personal words live in settings (localStorage; a new top-level key, no persist bump). They are pushed to Rust with `set_polish_lexicon`. Cross-device sync follows whatever route slots take (iOS IO3, CRR rows recommended).
- **Feeds ASR later** as input to decoder vocabulary biasing.

## 8. Language scope

Every v1 rule is English. Parakeet gives no language ID.

- **Language gate (PL2, with the first English-only rule).** It scores the text against a small English function-word set we write. Dictations under 4 words count as English only if every word is in that set or the lexicon. The result is part of the output and shown in debug info. The threshold is tuned on the owner's corpus; no fixed recall target is set before a multilingual corpus exists.
- **Per-slot override:** `Auto` (default), `English`, or `Other (rules off)`.
- **Neutral path** for non-English text: literal protection, exact personal words, whitespace tidy, and the whole-text drop. Stutter collapse is **not** neutral (French "nous nous" is grammatical).
- **Language packs later**, each with its own labelled corpus. The rule interface is keyed by language so English isn't hard-wired.

## 9. Evaluation

1. **Corpus.** The owner's dictations: `input_text` from `dictation_history`. A local-only exporter (`polish-eval` binary) writes JSONL **outside the repo** (`~/.yapstack-eval/`). Nothing from it is committed; only aggregate numbers go into PR descriptions.
2. **Split.** A stable hash of the dictation id assigns dev (50%) or test (50%). Rules are tuned only on dev mistakes; test is reported separately.
3. **Labels, per occurrence and per capability:** `change` / `keep` / `unclear`. Unclear items aren't scored.
4. **Metrics.** Recall, false positives, and **collateral** (any word changed that wasn't a candidate of that capability), all read from the edit log.
5. **Hard-negative fixtures** we author and commit: "the period of time", "had had", "high five". Corpora with non-commercial or unclear licences are never committed.
6. **Thresholds are fixed before tuning** and ratified by the owner (PD6). A failing gate is reported as failing, not relaxed.

Proposed gates, on the test half:

| Capability | Recall | False positives | Collateral |
|---|---|---|---|
| Hesitations | ≥ 95% | ≤ 0.5% | 0 |
| Stutter collapse | ≥ 80% | ≤ 1% | 0 |
| Spoken commands | ≥ 95% of intended | 0 on hard negatives | 0 |
| Numbers | ≥ 90% style-table compliance | 0 idiom or name breakage on hard negatives | 0 |
| Personal words | every exact phrase and hint applied | 0 changes outside saved entries | 0 |

Minimum corpus: about 300 dictations with at least 50 occurrences per capability. If the library is smaller, gate on the authored fixtures and re-measure as it grows (PD5).

## 10. PR sequence

Each PR passes `pnpm check`, ships independently, and adds a changelog fragment (VEL2). UI PRs start with the frontend design workflow. PRs on the same files are stacked (O-15).

| PR | Scope | Depends on | Owner gate |
|---|---|---|---|
| PL0 | ADR 0013 (in the DOCS PR, Proposed) and GLOSSARY terms | — | Ratify the ADR |
| PL1 | Crate skeleton: tokenizer, protected spans, command tokens, edit log, Verbatim, whole-text drop unified with `yapstack-common` (one-word fix, §4.3). `polish_text` command. `useDictation` keeps segments and calls it; TS list deleted. **Behaviour change, flagged** | AIP2 (same `useDictation.ts` block, C9) | I1, I3, I4, I9 green; the one-word change ruled in review |
| PL2 | Standard style: hesitations, stutters, the language gate. `polish-eval` exporter + scorer; first owner-corpus run. Nightly fuzz job | PL1 | Recall/FP gates for these |
| PL3 | Spoken formatting commands | PL2 | Command gates |
| PL4 | Numbers + ordinals | PL3 | Number gates |
| PL5 | Personal words: exact phrases + sounds-like hints. "Your words" UI + "Always write as…". `set_polish_lexicon` | PL4 | 0 changes outside saved entries |
| PL6 | Formal and Casual. Slot `style` + v36 migration (existing slots → Verbatim; new-install defaults Standard + AI Off, "Dictate"). Always-visible AI row. Polished fallback on AI failure. `docs/DICTATION_STYLES.md` bound to tests | AIP3 (v35, tri-state AI) | Owner UAT: a week of daily dictation on Standard |
| PL7 | `yapstack-mobile-ffi` with `polish`/`full` features, XCFramework CI, Swift parity test, keyboard size check | an iOS target in the repo | I3 parity on the Swift side |
| Later | §3 "Later" items | — | Per-capability gate each |

## 11. Acceptance gates

- **G-P1 Invariants:** I1–I6, I9, I10 green in CI (I7 from PL2, I3 Swift side from PL7). Fuzzing runs nightly; a crash it finds is a bug to fix, not a merge gate.
- **G-P2 Quality:** every shipped capability meets its §9 gate on the owner's test half, with 0 collateral.
- **G-P3 Language safety (PL2+):** on committed non-English fixtures (de, fr, es, it, nl), output equals the neutral-path output.
- **G-P4 Latency:** p95 ≤ 5 ms per 150 words on Mac and Windows CI; stop-to-paste regresses by ≤ 10 ms.
- **G-P5 AI failure surfaced:** with a forced bad key, the bubble shows the failure, polished text is delivered, and no other provider is contacted.
- **G-P6 Parity:** Swift and Rust outputs are byte-identical on the golden suite (PL7).
- **G-P7 Owner UAT:** the owner's call, not self-certified.

## 12. Decisions

### Taken (overturnable)

| # | Decision | Taken as |
|---|---|---|
| PD1 | Polish for existing users | **New installs only** (O-12). Existing slots → Verbatim, no rename. New installs: Standard, AI Off, default slot "Dictate" |
| PD2 | On AI failure, deliver polished text and surface the failure on desktop and iOS | **Yes, unified** |
| PD3 | Shared implementation | Rust crate + UniFFI through one FFI crate built with features (ADR 0013) |
| PD4 | Personal-word storage | Settings now; cross-device route is iOS IO3 |
| PD7 | Language | Gate with PL2 + per-slot override; English-only rules in v1 |
| PD8 | v1 styles | Verbatim, Standard, Formal, Casual |
| PD10 | Send personal words to the AI rewrite? | No; restore spellings after (stage 12) |
| PD11 | Crate name | `yapstack-polish`: names the mechanism, not the caller |
| — | v1 scope and "like" removal | O-8: commands, numbers, stutters and hesitations, personal words, four styles; "like" removal off |
| — | PL1 one-word dictations | Keep them; drop only pure hesitations and hallucination rules (O-8) |

### Remaining for the owner

| # | Decision | Recommendation |
|---|---|---|
| PD5 | Who labels the private corpus? Agent-assisted labelling sends dictation text to a provider | **Owner-labelled with local tooling.** Agent pre-labelling only with explicit per-batch consent |
| PD6 | Ratify the §9 thresholds before any tuning | Ratify as proposed |
| PD12 | Word-frequency source for fuzzy sound-alike matching (Later) | Decide when that capability is scheduled: a list we generate ourselves, or a licensed list accepted with its notice |

## 13. Deferred (explicitly out of v1)

- Fuzzy sound-alike matching, the built-in brand-spelling list, and chunk-seam repair (§3 Later).
- A fuzz merge gate (nightly job instead), the language gate before PL2, and Swift parity before PL7 (O-3).
- Unsure-word underlines; blocked on token probabilities.
- Filler "like" removal and spoken self-correction.
- Restyle-in-place in other apps on desktop.
- Polishing meeting transcripts. The crate allows it; it needs its own UX and eval.
- Non-English language packs.
- Learning from edits made in other apps.
- Decoder-level vocabulary biasing.
- Storing a per-dictation style or AI-failure flag in synced `dictation_history` (an ADR 0006 change). v1 recomputes from raw.
