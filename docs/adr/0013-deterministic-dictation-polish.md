# 0013. Deterministic dictation polish in a shared Rust crate

- **Status**: Proposed
- **Date**: 2026-12-03
- **Plan**: [`docs/plans/dictation-polish.md`](../plans/dictation-polish.md) (PL0–PL7)
- **Builds on**: ADR 0005 (Parakeet only). Relates to ADR 0012 (the slot's AI
  choice) and ADR 0006 (how slots may later sync).

## Context

Dictation output today is the recognizer's text joined with spaces. There is
no post-processing: hesitations, stutters, spoken punctuation and numbers come
through as said, and names are spelled however the recognizer heard them.
The only way to get cleaner text is an AI rewrite, which needs a provider,
and the shipped "Clean & Focus" and "Engineer" slots have no model, so they
behave exactly like Raw.

A whole-text check in the renderer (`NON_ACTIONABLE_PATTERNS` in
`useDictation.ts`) drops some dictations entirely. It is not a copy of the
Rust hallucination rules in `yapstack-common`: it also drops legitimate
one-word dictations such as "yes" and "okay", so the user gets nothing
pasted and no message. The Rust confidence tier never fires, because
Parakeet reports confidence 1.0.

Clean dictation does not need a language model. Deterministic rules,
tuned against real dictations and guarded against changing anything else,
remove most of the mess in a few milliseconds and with no network.

Polish has to produce the same bytes on every platform. `dictation_history`
is a synced table, and the iPhone app will polish dictations too. Two
implementations would drift, and a dictation would read differently
depending on which device recorded it.

## Decision

1. **Polish is a pure Rust crate, `crates/yapstack-polish`.** No I/O, no
   `tauri` or `specta`, no regex engine if a tokenizer suffices. Data tables
   are embedded and parsed lazily. The name describes the mechanism
   (deterministic text rules), not its first caller, so meeting transcripts
   can use it later.
2. **Typed token stream.** Text is tokenized into words, numbers,
   punctuation, space, protected spans and commands. Protected spans
   (URLs, emails, code-like tokens, versions, handles) and spoken commands
   are opaque by type, so no later rule can rewrite them. No string
   placeholders embedded in text.
3. **Input is the recognizer's segments**, not a joined string, so rules
   that care about boundaries know where they are. Output is either
   "non-actionable" or the polished text with the detected language and an
   edit log (kind, range, original text) that the evaluation scorer and
   later UI both read.
4. **Pipeline order is fixed:** whole-text drop → (language gate) → protect
   literals → spoken commands → hesitations and stutters → personal words →
   numbers → style finish → restore → tidy. Commands before style; personal
   words before numbers; style decides casing and punctuation density,
   never content.
5. **v1 scope:** protected spans, spoken commands, numbers, stutters and
   hesitations, personal words (exact phrases and user-given "sounds like"
   hints), and four styles: Verbatim, Standard, Formal, Casual. "Like"
   removal stays off. Fuzzy sound-alike matching waits for a word-frequency
   source; spoken self-correction and non-English packs are later. English
   rules run only once a language gate exists (PL2).
6. **Desktop calls it through one Tauri command,** `polish_text`, with the
   personal-word lexicon held in managed state (`set_polish_lexicon`, PL5).
   The renderer's `NON_ACTIONABLE_PATTERNS` is deleted.
7. **iOS calls it through UniFFI, later,** from one FFI crate
   (`yapstack-mobile-ffi`) built twice with Cargo features: `polish` for the
   keyboard extension and `full` for the app. Each binary links exactly one
   static library, so the keyboard never links sync, crypto or cr-sqlite.
   CI checks the `polish` artifact against the keyboard size budget.
8. **Independent implementation.** Rules, tests and word tables are written
   by us from the behaviour in the plan. Nothing is copied from another
   product, so no third-party notice is needed.
9. **Rules before AI.** Polish always runs. The optional AI rewrite receives
   polished text; personal words are not sent to the provider, and their
   spellings are restored after it. If the AI rewrite fails, the polished
   text is delivered and the failure is surfaced (bubble + toast). It never
   retries on, or routes to, another provider.
10. **The whole-text drop keeps one-word dictations (PL1, a behaviour
    change).** It drops only the existing hallucination rules and
    dictations made only of hesitations. "Yes" and "okay" are pasted.
11. **Existing output is preserved; new installs get polish.** The slot
    gains a `style` field in persist v35 (PL6). Every existing slot migrates
    to Verbatim, which reproduces today's output, and nothing is renamed.
    New installs ship slots on Standard with AI Off until a provider exists;
    the raw default slot is named "Dictate".
12. **Raw is never lost.** `input_text` stays the raw ASR text, so restyle
    and evaluation always start from raw.

## Consequences

- One golden test suite pins behaviour on every platform. Determinism and
  idempotence are tests; fuzzing runs nightly rather than gating merges.
- Quality gates come from the owner's own dictations, labelled locally and
  split dev/test; nothing from the corpus is committed. Thresholds are
  ratified before tuning and never relaxed to pass.
- The dictation stop path gains one IPC hop (well under a frame). PL1
  rewrites the same `useDictation.ts` block as AIP0 and AIP2, so it lands
  after them.
- Short dictations that were silently discarded now paste. The PL1
  changelog fragment says so.
- Existing users see no change until they pick a style; new users get clean
  dictation without setting up AI.
- New ask-first surfaces: the `polish_text` and `set_polish_lexicon`
  commands, persist v35, and later the UniFFI toolchain.

## Alternatives rejected

- **Swift rules on iOS with a separate desktop implementation.** Two
  implementations drift, and synced dictations would polish differently by
  device.
- **TypeScript in the renderer, JavaScriptCore on iOS.** Keeps logic in the
  renderer, which PRINCIPLES pushes toward the backend, and costs memory in
  a keyboard extension.
- **Swift everywhere.** Windows is a supported platform.
- **Copying an existing open-source rule set.** It would bring someone
  else's word lists, licence notices and tuning assumptions into the tree.
  Writing the rules ourselves keeps the scope to what v1 needs and keeps the
  licensing simple.
