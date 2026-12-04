# 0012. Providers and portable model references replace Connections, Profiles and Assignments

- **Status**: Proposed
- **Date**: 2026-12-03
- **Relates to**: ADR 0002 (its Profile wording is superseded here; its runtime-schema part is superseded by ADR 0014), ADR 0003 (keys stay in renderer settings for now), ADR 0007 (derived-record envelope amendment), ADR 0014 (Rust migrations own the schema change below).
- **Plan**: [`docs/plans/ai-providers-and-models.md`](../plans/ai-providers-and-models.md)

## Context

Using AI today means three nouns. A **Connection** is an endpoint and a key. A **Profile** is a named Connection plus a model id, and carries nothing else. An **Assignment** says which Profile a feature uses, and assignments live in four places (Settings → AI, each dictation slot, each Insight, the per-chat pill). A new user needs about 17 clicks, two dialogs and two tabs to make chat, AI actions and one dictation slot use one model. The shipped "Clean & Focus" slot has no Profile, so it silently behaves like Raw. A failed dictation rewrite only logs.

Three properties matter beyond the click count:

- **Privacy.** "This slot never sends text to a model" hides inside `profileId === null`, the same value as "not assigned yet". Deleting a Connection cascades by nulling assignments, which under any inheritance scheme would silently re-route content to another provider.
- **No silent fallback.** The owner rule is to surface AI connection errors and never auto-route.
- **Devices.** Dictation slots are expected to cross devices as synced rows (iOS decision IO3). Provider records never sync, because keys never sync. A choice that names a device-local provider id would arrive on the phone pointing at nothing, and a phone that "fixed" it would rewrite the desktop's choice through the merge.

## Decision

1. **Providers are the only configured AI entities.** A provider is a cloud account or a local server, with a kind, an account label, an address, an optional key, an on/off switch and a cached catalogue. Records are device-local and are created only by a successful Connect or by migration. Each has a device-local opaque id, used for storage and later as the keychain entry name, never inside a choice.
2. **Account labels are unique per kind on a device.** The first account of a kind is labelled with the kind's name; another account of the same kind needs a distinct label. Renaming a label is an explicit user action that updates this device's references in the same step.
3. **A model reference is a portable value**: provider kind, account label and model id, stored inline wherever a choice lives. It has no identity of its own and nothing references it. Each device resolves it to the one local provider with the same kind and label. No match is the typed *unavailable* error, shown as "needs a model on this device" with a one-click fix. A reference never resolves on kind alone.
4. **Choice shapes are explicit.** The main default is a reference or unset. Usage defaults (actions and summaries, dictation rewrite, live insights), Insights and chat-context overrides are a reference or *inherit*. Dictation slots are tri-state: *off*, *inherit* or a reference, so "never send" is a stored fact, distinct from "follow the default".
5. **One model resolver owns precedence**: a valid chat-context override, then the item choice, then the usage default, then the main default, then a typed "not set up" error. A stage passes only because it is *inherit*, never because a reference failed to resolve or a request failed. The resolver is a pure TS function while only the renderer resolves; its test matrix is kept as JSON vectors so a later Rust port is held to the same contract.
6. **Stored choices are never rewritten behind the user's back.** Removing or disabling a provider leaves every choice stored and Unavailable; the confirmation lists what is affected and offers one explicit "switch these to…" action. The delete cascade is removed.
7. **Catalogues are advisory caches.** A model missing from the last-known list is still attempted; only a missing or off provider fails before the request.
8. **Locality is visible.** Every picker and usage row says "On this computer" (loopback address) or "Sent to <account label>", derived from the address, never stored.
9. **Storage.** AI config stays in the persisted settings store, persist v34, with a pure, isolated-tested migration: Connections become providers (labels de-duplicated per kind), Profiles become references, empty slots become *off*, empty Insights become *inherit* (the one intentional behaviour change), and no favorites or recents are seeded. The per-chat override gains a `chat_context_settings.model_ref` column as one Rust migration under ADR 0014, backfilled once through a keyless map that is deleted when the backfill completes. Downgrade is unsupported.
10. **Keys stay under ADR 0003** for this series. A Rust-routed fetch that adds the key only for the provider's own address, with the keychain move, is the next AI ADR.
11. **New installs** ship every dictation slot with a rules-only style and AI off until a provider exists. Connecting a provider offers one checkbox that sets the shipped rewrite slots to follow the dictation default; that is the consent step.

**ADR 0007 amendment.** The derived-record envelope's producer fields become a provider label and a provider kind instead of a Profile label and a connection kind. Nothing has shipped with the old names, so this is free before S6.

**ADR 0002 pointer.** Its Profile-based override is replaced by a model reference here, and its runtime-schema mechanism is superseded by ADR 0014 once that is accepted.

## Consequences

- One picker, one default and per-feature "use default" replace three nouns. The target is ≤ 6 clicks and one dialog from a fresh install to a working dictation rewrite.
- Slots and other choices can cross devices without arriving broken by construction: a device that has the same kind and label just works, and one that doesn't says so honestly.
- Renaming a provider becomes a reference-updating action and its dialog must say so.
- Two persisted changes (persist v34, one SQLite migration) carry migration risk. The migration test asserts that every feature resolves to the same address, key and model, or the same error class, before and after, plus a portability table across two fixture devices. A routing test asserts that a failing provider never causes a call to another.
- AI config still lives in renderer settings and keys stay plaintext there (ADR 0003) until the follow-on ADR.
- Favorites, recents, per-model options, background health timers and native Anthropic are deferred.

## Alternatives rejected

- **References carry the device-local provider id.** Simple, and exact on one device, but every synced slot with an explicit model arrives Unavailable on the other device, and a local fix rewrites the other device's choice through the merge. Changing the shape after persist v34 ships would cost another bump, another backfill and another equivalence matrix.
- **Only *Follow* syncs; explicit models stay device-local.** Avoids the identity question but makes the most deliberate choices the ones that don't travel, and needs a second storage location for the same field.
- **A local overlay binding synced intent to a local provider id.** Works, but adds a second table and a binding step on every device for the common case of one account per kind, which kind plus label already resolves.
- **Keep Profiles and simplify the UI.** A Profile with a prompt would recreate the same object under a new name; prompts belong on the slot.
- **Fall back to the default when a reference can't resolve.** Violates the no-silent-re-route rule and leaks text to a provider the user didn't pick for that feature.

## References

- [`docs/plans/ai-providers-and-models.md`](../plans/ai-providers-and-models.md) — UX, migration matrix, PR sequence (AIP0–AIP6).
- [`docs/plans/product-direction-2026-12.md`](../plans/product-direction-2026-12.md) — decisions O-7, O-12, O-14.
- ADR 0002, ADR 0003, ADR 0007, ADR 0014.
- `apps/desktop/src/lib/ai.ts`, `lib/ai-config.ts` — current Connection and Profile types and the v25 migration.
