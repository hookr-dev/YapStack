# AI setup: Providers and Models

Status: **revised draft for owner review** (2026-12-03). Revised after five independent reviews; orchestrator decisions O-1 to O-16 are applied and marked overturnable in [the umbrella](./product-direction-2026-12.md) §7.
Inputs: an internal study of comparable dictation, meeting and developer tools (not committed), five reviews, and the code at `main` 80f6a6d. Q4 items AI1 to AI6 are reconciled in §9.

Owner's brief: *"Connections should simply be providers... profiles are really just models. It almost feels like there's no reason to even have profiles."*

The decision record is [ADR 0012](../adr/0012-providers-and-portable-model-references.md) (Proposed). It ships with the DOCS PR, so AIP1 is done.

---

## 1. Problem

Using AI today means learning three nouns: a **Connection** (endpoint and key), a **Profile** (a named Connection plus a model id) and an **Assignment** (which Profile a feature uses). Assignments are spread across four places: Settings → AI (Chat, AI actions), each dictation slot card, each Insight card, and the per-chat pill.

A Profile carries nothing except `(connection, model)` (`lib/ai.ts:70-75`). It has no prompt, parameters or context size. The user has to name and manage an object that is just a model.

**Click count, today.** This is a new user with an OpenAI key who wants chat, AI actions and the shipped "Clean & Focus" dictation slot to use one model. It's counted from the Settings → AI tab, and typing is not counted.

| Step | Clicks |
|---|---|
| Add Connection, open the Provider select, pick OpenAI, paste the key, Fetch models, save | 4 |
| Add Profile, open the Connection select and pick, open the Model select and scroll to the id (raw ids, no search; OpenRouter lists hundreds), Save | 6 |
| Assignments: Chat pill and pick, AI actions pill and pick | 4 |
| Dictation tab, the slot's 9 px AI pill and pick | 3 |
| **Total** | **≈17 clicks, 2 dialogs, 2 tabs** |

There's no Test anywhere in Settings. A bad key shows up later as an in-chat error, or never: dictation cleanup failure pastes raw text and only logs it (`hooks/useDictation.ts:481-484`).

Onboarding is a second, divergent path that already looks like the target. It has a curated model list and a Test button, and it silently creates one Connection and one Profile (`OnboardingModal.tsx:412-455`). It still leaves dictation slots unassigned, so "Clean & Focus" behaves exactly like Raw after a "complete" setup.

**Target:** the same outcome in **≈5 clicks and 1 dialog**: Connect OpenAI, paste the key, Connect, pick the default model, tick "use it for dictation", Done. Every feature follows the default until the user says otherwise.

---

## 2. Target UX

### 2.1 Providers

Settings → AI opens on a **Providers** list. Every supported kind always appears as a row, whether configured or not, local servers included. The order is: configured and on first, then local (Ollama, LM Studio, llama.cpp), then cloud (OpenAI, OpenRouter), then "Custom server (OpenAI-compatible)". An unconfigured row shows only a **Connect** button.

- **Connect is the validation.** Cloud kinds ask only for a key, with a "Get a key" link. The base URL is hidden behind "Advanced" and prefilled. Local kinds ask for nothing and probe their default port; the address is editable under "Advanced". Custom asks for an address and an optional key. Pressing Connect lists the provider's models. On success the provider is saved and turned on, and the dialog moves to a **"Use it"** step (§2.4). On failure the classified error shows inline, nothing is saved, and the dialog stays open. The classes are: key rejected, can't reach the server, address isn't an OpenAI-compatible endpoint, timed out, and other with the raw message under Details.
- **A configured row** shows the icon, the account label, a locality badge (§2.2) and an on/off switch. Its status line reads "Connected · 42 models", "Off", "Can't reach localhost:11434 — is Ollama running?", "Key rejected" or "Checked 2 min ago". The row menu has Test, Refresh models, Rename, Add another account and Remove.
- **Off is not removal.** Turning a provider off keeps its key and catalogue and hides it from pickers. Any choice that points at it reads **Unavailable** (§2.5).
- **Account labels.** Each provider has an account label that is unique among providers of its kind on this device. The first account of a kind is labelled with the kind's name ("OpenAI"); "Add another account" asks for a distinct label ("OpenAI (work)"). The label is what model references carry across devices (§4), so **Rename** says, in the dialog, that choices on this computer that use the old label move with it. That is an explicit user action, not a silent rewrite.
- **Test** on a provider re-lists models. Test on a model (§2.3) sends a one-token completion and reports "gpt-5.4-mini answered."

### 2.2 One `ModelPicker`, everywhere

One component chooses a model in every place: the chat bar (which also covers AI actions), the default rows in Settings, each dictation slot, each Insight, and onboarding. This replaces `ProfilePicker` and `ChatProfilePickerPill`.

- **Trigger:** provider icon plus the model's display name, and a **locality badge**. When a choice inherits, the trigger reads "Default · gpt-5.4-mini" and shows the model it currently resolves to. When the stored choice can't be used, it reads "gpt-5.4-mini · Unavailable". The minimum size is the app's `text-xs` control, not the current 9 px pill.
- **Locality badge** (what leaves the device): "On this computer" when the provider's address is loopback, otherwise "Sent to <account label>". It is derived from the address, never stored. The same words appear on each usage row in §2.3 and in the data-flow sheet the UX plan adds to About ("What leaves this computer").
- **Popover:**
  - A search box over all enabled providers' models; search is focused when the popover opens.
  - One group per provider, with the group header carrying the account label and its locality badge. Rows show the model name and ✓ when selected.
  - A disabled or failing provider appears as a group header with its status and a **Set up** link that opens that provider in Settings. It never shows as an empty list.
  - When the search text matches no catalogue entry, a "Use `<text>` as the model id" row appears. This keeps today's custom-model-id escape hatch, which local servers and OpenRouter variants need.
- **Mode rows** depend on what the host allows. A nullable choice gets **"Use default (gpt-5.4-mini)"** at the top. A dictation slot also gets **"Off — no AI rewrite"** (the slot still applies its polish style). The picker never offers a mode its host can't store.
- **Footer:** "Manage providers…".

Favorites and recents are deferred (§11).

### 2.3 Defaults: one main default, nullable per-feature overrides

Settings → AI → **Models** has one required row and three optional ones:

| Row | Empty means | Used by |
|---|---|---|
| **Default model** | AI is not set up; features say so | Chat, and anything below that's left on "Use default" |
| AI actions & summaries | Use default | Chat-bar actions, and later summaries (S7) and recaps (M6), per the existing F6 ruling |
| Dictation AI rewrite | Use default | Every dictation slot whose AI choice is "Follow dictation default" |
| Live insights | Use default | Every Insight whose choice is "Use default" |

Each row has the picker, a **Test** button, a reset-to-default affordance and a one-line locality note ("Insights are sent to OpenAI while the overlay runs"). An inheriting row's subtitle reads "Follows Default model". This section supersedes AI6's "Defaults".

Per-item choices stay where the items live, on the slot card, the Insight card and the chat pill. They use the same picker, and their "use default" row names the feature default they follow.

### 2.4 Setup flows straight into use

After Connect succeeds, the dialog's second step, **"Use it"**, says *"OpenAI is connected and lists 42 models."* It shows the **Default model** picker, preselected to a curated recommendation for that kind; the current starter lists move here from onboarding. When the shipped Clean & Focus and Engineer slots are Off, it also offers one checkbox, **"Use this model for dictation AI rewrite (Clean & Focus, Engineer)"** [copy]. Ticking it sets those slots to *Follow dictation default*; this is the consent step for sending dictated text to a provider. Done saves. The user never visits a separate "assign it" screen.

Onboarding's AI step becomes this same component: Providers list → Connect → Use it, with "Skip — set up AI later". This deletes the second implementation. **One owner:** this plan (AIP6) builds the component. The welcome checklist in [`desktop-ux-simplification.md`](./desktop-ux-simplification.md) §5.1 (UX7) hosts the same component in its optional AI row; it doesn't build its own.

### 2.5 Unavailable, never swapped

A stored choice can stop working in five ways: no provider on this device has the reference's kind and account label, the provider is off, the provider's last check failed, the model is no longer in the provider's catalogue, or the reference came from another device that uses an account this one doesn't have. In every case the choice **stays stored**. The picker shows it as Unavailable with the reason ("needs a model on this device" for the last case, with a one-click **Pick a model**), and the feature that uses it fails visibly when run (§6). Nothing silently re-points it to another model or provider, and that includes the default.

The catalogue is **advisory**. A model missing from the last-known list is still attempted, because the provider's own response is authoritative and hand-typed ids must keep working. Only a missing or off provider fails before the request is sent.

---

## 3. Vocabulary

| User-facing | Meaning | Replaces |
|---|---|---|
| **Provider** | One configured backend you connect to: a cloud account or a local server. It has a kind, an account label, an address, an optional key, on/off, and a last-known model list with its check status | Connection |
| **Model** | A model id inside one provider's catalogue | — |
| **Default model** | The one model every AI feature uses unless told otherwise | Chat assignment |
| **Use default** | A choice that follows its parent default | "No Profile assigned" |
| **Unavailable** | A stored choice that can't run right now, shown with a reason | silent fallback, dangling-id errors |
| **On this computer / Sent to X** | Where a model runs, from the provider's address | nothing; locality was invisible |

For dictation, the AI layer is called **AI rewrite** in UI copy. It sits on top of the slot's rules-based **style** (Polish), which [`dictation-polish.md`](./dictation-polish.md) §5 owns. "Cleanup" is not used as a user-facing noun for either.

Never shown again: Profile, Connection, Assignment, Base URL (outside Advanced), "Cached N models", "OpenAI-compatible" (outside Custom).

**Code names follow mechanism, not caller.** The stored value is a **model reference**: a provider kind, an account label and a model id, stored inline wherever a choice lives, with no identity of its own. It is **portable**: each device resolves it against its own provider records. The defaults are keyed by **usage**, the term F6 already uses. The one precedence function is a **model resolver**. Nothing is named after dictation or chat.

---

## 4. Data model (contract level)

Field layouts belong in the TS types in `lib/ai.ts`. This section states what must stay true. ADR 0012 records the decision.

1. **Provider records are the only configured AI entities, and they are device-local.** A record has a device-local opaque id (the future keychain entry name, §8), a kind and an account label. The label is unique among records of the same kind on this device. Records are created only by a successful Connect or by migration. Unconfigured built-in kinds are rendered from a static kind table, not stored as placeholder records.
2. **A model reference is a portable value, not an entity.** It is (provider kind, account label, model id), stored inline in every place that holds a choice: the main default, each usage default, each dictation slot, each Insight and each chat-context override. Two references are equal when all three parts are equal. References never carry the device-local provider id, so a reference that crosses devices (a dictation slot synced under iOS decision IO3, or a settings export) means the same thing on both.
3. **Resolution is per device.** A reference resolves to the one provider record on this device with the same kind and label. No match is the typed *unavailable* error ("needs a model on this device"), never a match on kind alone. Uniqueness of labels per kind makes the match exact.
4. **Choice shapes are explicit per host:**
   - The main default is a reference or *unset*.
   - Usage defaults, Insights and chat-context overrides are a reference or *inherit*.
   - Dictation slots are **tri-state**: *off*, *inherit* (follow the dictation default) or a reference. This keeps "this slot never sends text to a model" distinct from "this slot follows whatever the default is". That distinction is a privacy property, and today it hides inside `profileId === null`.
5. **One model resolver owns precedence.** The inputs are a usage, an optional chat-context override and an optional item choice. The order is:
   1. a valid override;
   2. the item choice;
   3. the usage default;
   4. the main default;
   5. a typed "not set up" error.

   Each stage either yields a reference or passes to the next only because it is *inherit*. **It never passes because a reference failed to resolve or a request failed.** A reference that resolves to a missing or off provider is a typed "unavailable" error, not a fall-through. Background jobs never inherit a chat-bar override unless launched from the bar (F6, unchanged). The chat-bar override applies to actions sent from that bar (AI1 / #108, unchanged).
6. **Removing or disabling a provider never rewrites any stored choice.** The delete confirmation lists what will become Unavailable and offers one explicit "Switch these to `<model>`" action. Today's cascade nulls assignments, which under inheritance would silently re-route content to another provider, so the cascade is removed. **Renaming** a provider's label is the one action that updates references, and only on this device, in the same user step that renames.
7. **Catalogues are a cache.** They are refreshed on app launch for enabled providers, when a picker opens (debounced), and on Refresh/Test. The last-known list survives a failed check; the failure goes on the status line. There's no background timer in v1.
8. **Storage location is unchanged.** AI config stays in the persisted Zustand settings (not synced), and keys stay plaintext there under ADR 0003 (§8). The per-chat-context override stays in SQLite `chat_context_settings`, which is not a sync table (§5.3).
9. **The resolver lives in TS for now.** Only the renderer resolves models today. Its test matrix is written as JSON vectors from day one, so the Rust port that the job runner or iOS will need is checked against the same vectors (umbrella rule O-11).

---

## 5. Migration

Ask-first items: **a settings persist bump (v34 → v35) and a SQLite migration.** The ADR is already proposed (0012). There are **no Tauri command changes**; every LLM call and all AI config remain in the renderer.

### 5.1 Settings (persist v35, in `migrate`)

Persist v34 went to UX8a (the Screen Recording asked-once flag), so AIP3 takes v35 and the slot-style bump in dictation-polish PL6 follows as v36. Whichever merges second renumbers at rebase (q4 §4.4 rule). The sequence is in [`product-direction-2026-12.md`](./product-direction-2026-12.md) §6.

The migration is a pure function in `lib/ai-config.ts`, next to the v25 legacy migration, and is tested in isolation.

- **Connection → Provider.** The provider keeps the connection's id as its device-local id. Address and key carry over. Kind is copied (`openai`, `openrouter`, `custom`). Custom connections stay *custom*; they're never auto-reclassified as Ollama or LM Studio by port (Q-AI3). The cached catalogue and the fetch error carry over. Every migrated provider starts **on**.
- **Account labels.** The connection's name becomes the label. When two connections of the same kind share a name, the later one gets " (2)", " (3)" and so on, so labels are unique per kind before any reference is built.
- **Profile → model reference** (the connection's kind, the connection's label after de-duplication, the Profile's model). A Profile whose Connection is already gone becomes a reference whose kind and label match no provider on this device. It shows Unavailable and still fails loudly, as it does today. Profile *names* are dropped (§12, taken).
- **Assignments:** the main default comes from `chatProfileId`. The actions usage comes from `aiActionsProfileId` only when it maps to a different reference than chat's; otherwise it's *inherit*. With no chat assignment but an actions assignment, the main default stays unset and actions keeps its explicit reference, so chat errors exactly as it does today. The dictation and insights usages start as *inherit*.
- **Dictation slots:** `profileId = null` → **off**. This keeps today's behaviour for every existing user, including the shipped Clean & Focus, so no dictated text starts going to a provider without consent. `profileId = X` → the explicit reference. A slot that was explicit is never collapsed into *inherit*, even when it matches the default. Prompts are untouched.
- **Insights:** `profileId = X` → the explicit reference. `profileId = null` → *inherit*. **This is the one intentional behaviour change.** An unconfigured Insight used to error on fire and will now run on the default (§12, taken).
- **Chat-context overrides** need the Profile → reference map after `migrate` returns, because SQLite is async. The migration therefore stores a **keyless** map `{profileId → reference}` in settings. It holds no keys, so ADR 0003's no-duplicate-key-blob rule holds. The map is deleted once §5.3 completes.
- **Nothing speculative is persisted.** The migration seeds no favorites or recents (deferred, §11).

Downgrade is not supported, as with every earlier persist bump. An older build that opens v35 state is undefined. The release notes say so.

### 5.2 Equivalence invariant (the migration test)

For every fixture state, **each feature resolves before and after to the same (address, key, model), or to the same class of error**. The only exception is the Insights `null` case in §5.1, which is asserted explicitly.

The fixture matrix:
- no AI at all;
- one Connection with one Profile;
- two Connections of the same kind, with distinct names and with the same name;
- a Profile whose Connection is missing;
- chat and actions on the same Profile, on different Profiles, and actions only;
- slots that are null, explicit and dangling;
- Insights that are null and explicit;
- chat overrides that are valid and dangling;
- the v24 legacy state migrated through v25 and on to v35 in one load.

A second table covers portability: a reference built on one fixture device resolves on a second fixture device that has the same kind and label, and is Unavailable ("needs a model on this device") on one that doesn't.

### 5.3 `chat_context_settings`

Today the table stores `profile_id`, created both by Rust migration v17 and by the ADR 0002 runtime patch in `lib/db.ts`. Under [ADR 0014](../adr/0014-rust-migrations-own-local-schema.md), Rust migrations own all local schema, and SCHEMA1 removes the runtime patch. AIP3 therefore stacks on SCHEMA1 and adds a `model_ref` column as **one Rust migration, v32** (reserved; whichever of SCHEMA1's v31 and this merges first takes the lower number and the other renumbers at rebase). There is no `ensureRuntimeSchema` patch.

A one-shot backfill runs after hydration. It translates each `profile_id` through the keyless map, writes `model_ref`, and nulls `profile_id`. Rows whose Profile is unknown are deleted; they were already dangling, and today's send path self-heals them the same way (`useChatMessages.ts:408-420`). When the backfill finishes, the map is removed from settings. The backfill is idempotent and re-runs on the next launch if interrupted.

### 5.4 Docs and ADRs touched

- **ADR 0012** (Proposed, in the DOCS PR): providers, portable model references, the persist bump, the column, the resolver invariant, the never-rewrite-on-remove rule and the tri-state slot.
- **ADR 0007:** a one-line amendment before S6 ships. The derived-record envelope's `producer.profile_label` / `connection_kind` become a provider label and provider kind. Nothing has shipped with the old names (no `session_summaries` table exists yet), so this is free now and a schema change later.
- **ADR 0002:** superseded by ADR 0014 for the runtime-schema part once 0014 is accepted; its Profile wording is superseded by 0012.
- **Roadmap §principles:** "every AI feature uses an assigned Profile" becomes "a chosen or default model".
- `docs/LOCAL_LLM.md` is rewritten; it is stale already. `API_REFERENCE.md`, `AI_CONTEXT.md`, `GLOSSARY.md` and `FRONTEND.md` (SlotCard: the AI control is `ModelPicker`) are updated with the PRs that change them.

---

## 6. Error surfacing

The posture is unchanged and binding: **surface, never auto-route, never fall back to another provider.** The resolver returns typed errors: *not set up*, *unavailable* (with the reason: no such provider on this device, off, or last check failed) and *request failed* (classified: key rejected, unreachable, model not found, timeout, other). Each surface renders them in plain words with one action: **Set up AI**, **Open provider**, **Pick a model** or **Retry**.

| Surface | Behaviour |
|---|---|
| **Dictation AI rewrite** | Q-AI1 stands: **still deliver the text without the AI rewrite, and say so. Never try another provider.** Until dictation-polish PL6 lands that text is raw; after it, it is the slot's polished text (the same rule as [`dictation-polish.md`](./dictation-polish.md) §5.3). The failure has **one surface: the dictation pill or bubble.** It ends in a red state (`--destructive`, per [`DESIGN.md`](../DESIGN.md)), held longer than a normal outcome, that carries the short reason and the action: "Pasted raw — OpenAI rejected the key · **Open provider**" (or "Copied raw…"), and "Pasted cleaned text — …" after PL6 [copy]. There is no toast. The history row keeps `ai_processed = 0`; v1 keeps no persisted error column. Persisting the full reason on the history row is a scoped follow-up, because it needs a column. A slot set to *inherit* with no default reaches the same path, worded "Clean & Focus has no model · **Set up AI**"; after PL6 its card also reads "AI rewrite: needs a model". Cancellation stays silent. |
| **Chat & actions** | Unchanged in shape: an in-chat error row, now with the action button. The chat bar's empty state checks "the resolver can produce a model for chat", not `connections.length` (`FloatingChatBar.tsx:54`), which fixes the "connection but nothing assigned" send-time failure. |
| **Insights** | Unchanged: the overlay error line plus the scheduler back-off, with typed wording. |
| **Pickers / Settings** | Unavailable badges with reasons; provider status lines; Test results inline. |

A **test asserts the invariant directly**: with provider A failing, no request is ever issued to provider B by any feature.

---

## 7. Dictation slot prompts

Prompts are not Profiles and never were. The plan keeps them **on the slot**. A slot is a dictation recipe: a name, a binding, an output action, a **style** (the always-on polish rules, owned by [`dictation-polish.md`](./dictation-polish.md) §5.2), **instructions**, and a model choice. The AI part of a slot is the same in both plans: **AI: Off | Follow dictation default | a specific model**, with the prompt kept on the slot. Splitting "what to do" (the slot's instructions) from "which model does it" (the choice, usually *inherit*) is the point of removing Profiles. Bundling the two would recreate Profile under a new name.

Contract changes:
- **The AI rewrite runs if and only if the choice isn't *off* and the instructions are non-empty.** The card makes the other combination visible: a model is set but the instructions are empty shows "Add instructions or turn AI off". The instructions field is visible whenever the slot's AI is not off. This fixes today's hidden prompt (`DictationTab.tsx:247-256`).
- **New installs:** every shipped slot starts with a rules-only style and AI **Off** until a provider exists (umbrella O-12). A slot that followed a default nobody had set would fail red on every dictation. Connecting a provider shows the "Use it" checkbox (§2.4), which sets Clean & Focus and Engineer to *Follow dictation default*. The checkbox is the consent; without it nothing is sent. Raw ships *off* and is never offered in the checkbox.
- **Existing users** keep *off* on migration (§5.1); nothing changes until they choose.
- Insight prompts are the same pattern on the Insight card.
- A shared prompt library ("presets" reusable across slots, Insights and mobile slots) is **deferred** (§11).

---

## 8. API-key storage

Keys remain plaintext in the persisted settings blob under ADR 0003 for the whole AIP series (umbrella O-14). This plan does not make that worse: there are no new copies, the migration map is keyless, and Remove still strips a provider's key.

**Follow-on, before iOS or settings sync:** a Rust-routed fetch that adds the key only for requests to that provider's own address, so the renderer stops holding keys for the call path. It pairs naturally with the keychain move (the next AI ADR, numbered from 0015): keys go into the OS keychain behind a small Rust command surface (ask-first), settings keep only the device-local provider id as the key reference, and existing keys are migrated and scrubbed.

This plan makes that move easier. After it, keys sit on exactly one entity, the provider, keyed by a stable device-local id, so the keychain entry name is simply that id. Doing it inside this series would double the migration risk of the headline change; Q-AI4 already ruled "not this quarter".

---

## 9. PR sequence

Each PR is shippable on its own and passes `pnpm check`. User-visible changes carry a changelog fragment (VEL2). Docs move with the PR that changes the behaviour. PR IDs carry the `AIP` prefix so they don't collide with the Q4 plan's AI1–AI6 or the other study plans (see [`product-direction-2026-12.md`](./product-direction-2026-12.md)). PRs that edit the same files stack: each one's base is its parent's branch (O-15).

| PR | Scope | Ask-first | Notes |
|---|---|---|---|
| **AIP0** (= AI3) | Surface dictation AI-rewrite failure on the current model, on one surface: a red pill/bubble end state with the short reason and **Open provider**, raw text still delivered. No toast and no persisted error column; storing the full reason on the history row is a scoped follow-up. RED test: an AI error → raw delivered **and** the error observable on the pill | Copy (one string) | Ships first. Copy tightened in AIP3 once typed errors exist |
| **AIP1** | ADR 0012, the ADR 0007 envelope note, the ADR 0002 pointer | ADR | **Done by the DOCS PR** (Proposed) |
| **AIP2** (= AI2, reshaped) | The model resolver in `lib/ai-config.ts` with the §4.5 precedence over usages {chat, actions, dictation, insights}, still backed by Profiles. All four consumers call it; the duplicate `resolveProfile` goes. The test matrix (usage × override {valid, dangling, absent} × item × default) lives as JSON vectors | No | No behaviour change. Stacks on AIP0 (same `useDictation.ts` block). Land or close dependabot #125 (openai 7) first |
| **AIP3** (headline) | Portable model references replace Profiles: v35 migration + equivalence and portability matrices; `model_ref` column (v32) + backfill; tri-state slots; the shared `ModelPicker` (search, provider groups, mode rows, locality badges, Unavailable, custom id); the Models section (Default + three usages, Test); Profiles UI and dialog deleted; remove-provider stops cascading | **Persist bump, schema migration** | Stacks on AIP2; needs SCHEMA1 merged. The Connections section is only relabelled "Providers" here |
| **AIP4** (absorbs AI4) | The Providers list: all kinds as rows, local kinds `ollama` / `lmstudio` / `llamacpp` (a kind widening, no bump per C18), Connect-validates-by-listing, classified errors, status line, account labels with Rename and Add another account, on/off switch, Test, the "Use it" step | **Public copy** | `docs/LOCAL_LLM.md` rewrite lands here |
| **AIP6** | Onboarding's AI step reuses the Providers/Connect/Use-it component, with the dictation checkbox; new-install slot defaults (rules-only, AI Off); delete the onboarding-only connection code | **Onboarding copy** | Closes the two-UIs split. UX7 later mounts this same component |

**Order:** AIP0 → AIP2 → AIP3 → AIP4 → AIP6. AIP5 (favorites and recents) is deferred (§11); its ID is not reused.

**Q4 plan reconciliation:**
- AI1 (#108) is merged, and its semantics are preserved.
- **AI2 is absorbed** as AIP2, and F6 is renamed "model resolver". Its usage table and the "summaries/recaps use the actions default" ruling carry over.
- **AI3 is unchanged** as AIP0.
- **AI4 is absorbed** into AIP4.
- **AI6 is superseded** by the Models section in AIP3.
- **AI5 stays a follow-on** after AIP4. Model metadata and `getContextBudget` attach to catalogue entries, and a user context-window override is keyed by model reference, not by Profile, which updates C19.
- S7 and M6 depend on AIP2 instead of AI2.
- Q-AI1 to Q-AI4 stand.
- `useAutoSetup`'s `ai_connection_count` analytics field becomes a provider count; this is noted in AIP3's changelog fragment.

---

## 10. Acceptance gates

- **G-MIG (blocking AIP3):** the §5.2 equivalence and portability matrices are 100% green, with real SQLite for the `model_ref` backfill (no mocked plugin), plus an interrupted-backfill re-run test. The owner's own settings blob is loaded through the migration from a copy, and every feature resolves to the same model.
- **G-ROUTE (blocking AIP3):** there is no code path where a failed resolution or request leads to a call on a different reference. This is asserted by a multi-provider test across chat, actions, dictation and Insights. Removing or disabling a provider changes no stored choice. A reference whose label has no provider on this device never resolves to another provider of the same kind.
- **G-ERR (blocking AIP0 and AIP3):** each typed error renders on each surface in §6. Forced bad key, stopped Ollama and removed provider are each dictated, chatted and fired as an Insight.
- **G-CLICKS (AIP4 + AIP6):** from a fresh install, "Clean & Focus cleans with my OpenAI key" takes **≤ 6 clicks and 1 dialog**, and "…with my running Ollama" takes **≤ 4**. Measured in the browser, as in §1's table.
- **G-UAT (owner):** run against Ollama running and stopped, LM Studio, an OpenRouter key and a bad OpenAI key, in Settings, onboarding, chat, a dictation slot and an Insight. The owner signs off; agents don't relax this gate.

---

## 11. Deferred (explicitly out of v1)

- **Favorites and recents in the picker** (was AIP5). Seeding favorites from Profiles at migration would persist speculative state. Revisit if UAT shows long catalogues hurting.
- **Rust-routed provider fetch and the keychain move** (§8). The next AI ADR.
- **Model metadata** (friendly names, context size, price) and **context budget**: AI5.
- **Per-model options** (reasoning effort, temperature) rendered from capability descriptors.
- **Native Anthropic (non-OpenAI-compatible) provider kind**; OpenRouter covers Claude today.
- **Background detection** of running local servers. Connect probes when asked; Q-AI3's "suggestion, not auto" stands.
- **Periodic health-check timer.**
- **Hide/reorder models per provider; bundled model manifest refreshed remotely.**
- **Shared prompt library** across slots, Insights and mobile.
- **Settings sync of AI config.** It needs the keychain move first.
- **Keyboard chords** for the picker and **multi-model fan-out**.
- **Persisted dictation AI error** in history; it needs a schema column.
- **On-device LLM** (Apple Foundation Models, MLX). It's a separate roadmap item; it would arrive as one more provider kind with the "On this computer" badge, which this design already accommodates.

---

## 12. Owner decisions

### Taken (overturnable in PR review)

| # | Decision | Taken |
|---|---|---|
| 1 | Chat's own row, or chat is the Default model | **Chat is the Default model.** AI actions keep their own row because summaries and recaps (F6) hang off it |
| 2 | Migrated Insights with no model | **Follow the default.** The single intentional behaviour change; the changelog fragment states it |
| 3 | New-install Clean & Focus and Engineer | **Rules-only style, AI Off until a provider exists**; the "Use it" checkbox turns them to Follow (O-12). Existing users keep Off |
| 4 | Profile names on migration | **Dropped.** Labels come from connection names |
| 5 | `chat_context_settings` storage | **A new `model_ref` column** as one Rust migration (v32, ADR 0014) |
| 6 | Keys for the AIP series | **ADR 0003 stays** (O-14); Rust-routed fetch + keychain is the next AI ADR |
| 7 | Catalogue refresh | **Launch, picker open and manual only.** No timer |
| 8 | Multiple accounts of one kind | **Yes**, with unique account labels per kind |
| 9 | Dictation failure surfacing | **The red pill/bubble only**, with the short reason and **Open provider**. No toast and no OS notification. The full reason on the history row is a scoped follow-up (it needs a column) |
| 10 | Model missing from the catalogue | **Attempt the call**; the provider's response is authoritative |
| 11 | Model reference shape | **Portable** (kind + account label + model id), resolved per device (O-7) |
| 12 | Favorites and recents | **Deferred** (O-3) |

### Remaining for the owner

- **Copy** for the Providers list, Connect and Use-it dialogs, the locality badges and the dictation failure wording (AIP0, AIP4, AIP6), ruled per wave on the state gallery (VEL4).
- **G-UAT** sign-off (§10).
