# Plan: Desktop UX simplification (settings, onboarding, permissions, copy)

Status: **revised draft for owner review** (2026-12-03). Revised after five independent reviews; orchestrator decisions O-1 to O-16 are applied and marked overturnable in [the umbrella](./product-direction-2026-12.md) §7.

All copy in this document is a **proposal for owner approval** (AGENTS.md: in-app and onboarding copy is ask-first). Lines marked **[copy]** are the strings that need a ruling. Section 13 lists the decisions.

**Owner brief:** "Our app is a little too technical... The transcription shows you the Parakeet model, etc. Those are things that should be hidden from the user."

**Scope:** Settings information architecture, the Transcription page, onboarding and permissions, the Rewind explanation, error and notice copy, where diagnostics live, and settings search.

**Out of scope (other workstreams):**
- **AI tab internals.** [`ai-providers-and-models.md`](./ai-providers-and-models.md) owns them. This plan assumes the tab becomes **Providers + Models** and applies only the shared voice and row patterns to it.
- **App shell, menu bar / status item placement, design tokens, presence and the status words.** [`desktop-shell-and-menubar.md`](./desktop-shell-and-menubar.md) owns these. This plan defines *where* diagnostics go and which words the status table should hold (as copy proposals). The shell decides *where* the status surface sits, owns the Rust words table and supplies the status color tokens this plan's notices use.
- **The sync setup wizard.** Its surface is specified in `docs/SYNC_SPEC.md` §10. Only folding and copy rules apply to it here.

**Inputs:** an internal study of comparable dictation, meeting and developer tools (not committed), five reviews, and the code at `main` 80f6a6d. Also `docs/plans/asr-engine-overhaul.md`, ADR 0005 (Parakeet only) and ADR 0008 (FluidAudio on Apple silicon). Line references below were taken at `main` 40218b0 and may drift by a few lines.

---

## 1. What's wrong today (verified against code)

| # | Problem | Where |
|---|---|---|
| 1 | **The Transcription tab is a spec sheet.** It shows "Transcription engine: Parakeet TDT v3 / NVIDIA Parakeet", then model rows named "Parakeet TDT v3 · CPU/GPU" and "· Neural Engine" with MB badges, download/delete icons and an "Active" badge. It also has a permanently disabled "Speaker diarization" switch with "chunk-local speaker IDs" copy. The tab offers no real decision: autoSetup already picks the variant (ADR 0008), and the int8 bundle is deleted automatically after the first good CoreML load (ADR 0008 decision 6). | `settings/TranscriptionTab.tsx:113-266`, `settings/ParakeetModelSection.tsx`, display names at `crates/yapstack-transcription/src/model.rs:224-229` |
| 2 | **The only status affordance opens a developer console.** The title-bar dot reads "Engine ready", "Loading engine..." or "Listening". The popover header says "Engine loaded, not capturing". Its tabs are Metrics (Engine "TDT v3", Accelerator, model dir, Ring Buffers with kHz/ch/bytes, Chunks, Lag, Drain backlog) and Logs. | `TitleBar.tsx:72-105`, `StatusPopover.tsx:249-599`, `lib/accel.ts` |
| 3 | **"Listening" means two things.** In the title bar and the tray ("Status: Listening", "Start/Stop Listening") it means the mic is open for Rewind's in-memory buffer. Users read it as "recording". | `TitleBar.tsx:92-94`, `src-tauri/src/lib.rs:84-176` |
| 4 | **Rewind is never explained.** Audio → "Buffer Size: Maximum audio history kept in memory for rewind". There's an unlabeled Rewind icon whose tooltip says "Rewind (5m available)" and whose menu says "Full buffer". Capture starts at every launch with no disclosure. | `settings/AudioTab.tsx:117-135`, `BackfillDropdown.tsx:36-48`, `appStore.ts:2250-2260` |
| 5 | **Onboarding is a fixed five-step wizard** (welcome → audio → ai → sync → ready). It is not derived from real state. It opens with a theme picker. It never checks permissions. Its "ready" step is a shortcut table. | `onboarding-utils.ts:10-17`, `OnboardingModal.tsx` |
| 6 | **Permissions are requested blind.** `autoSetup` calls `request_screen_capture_permission` on **every** launch, before capture starts, whatever the capture source. The command preflights, so users who already granted access see nothing; the defects are that mic-only users are asked at all, and that users who denied or never granted it (and ad-hoc dev builds whose TCC identity changes) are re-requested every launch. Capture defaults to `Mixed`. Mic permission is triggered lazily by cpal. Dictation's auto-paste uses `osascript` "System Events keystroke", so the first dictation hits an Accessibility/Automation prompt mid-use. There is no preflight for those. | `appStore.ts:2246-2250`, `src-tauri/src/commands/permissions.rs`, `commands/dictation.rs:81-97` |
| 7 | **Settings are flat.** Eight top tabs mix basics with engineering knobs: MP3 kbps, gain, cadence Threshold/Settle/Min gap/Max wait, a raw-enum theme picker. The destructive "Clear All Sessions" sits two rows under Theme. The analytics disclosure is five lines of 10 px text. | `SettingsPanel.tsx:60-69`, `GeneralTab.tsx:129-345`, `AudioTab.tsx`, `insights/InsightCard.tsx:147-176` |
| 8 | **Errors show raw messages.** `toast.error(e instanceof Error ? e.message : String(e))` is the settings default (TranscriptionTab, ParakeetModelSection and others). Engine and capture errors go into the title bar verbatim (`statusText = engineError`). | many |
| 9 | **Settings can't be searched.** The ⌘K palette has one "Settings" navigation row. Deep links are a closed string union (`SettingsRequest = "ai-add-connection" \| "sync" \| "sync-setup"`). | `SearchCommand.tsx`, `appStore.ts:300` |
| 10 | **Nothing says what leaves the device.** The planned "Nothing is uploaded" line would be false for sync users, whose end-to-end-encrypted transcripts (and optional audio backup) go to their relay. Analytics defaults are described differently on different surfaces. | review finding; see §4.2 and the About page |

What is already good and should be kept:
- The PII contract: logs never contain transcript text (`lib/logger.ts:23-25`, and the same rule on the Rust subscriber).
- The friendly tone of onboarding.
- `describeTrigger(...)` turning cadence into a sentence.
- The sync setup wizard.
- The read-only language list (Q-A4).

---

## 2. How we talk (voice guide)

Every PR in this plan is reviewed against this guide. It is short on purpose.

1. **Say what the person gets, not what the machine does.** "Ready to record", not "Engine loaded, not capturing". "Speech recognition", not "engine".
2. **One sentence, then stop.** A setting gets a label and a one-line summary. Anything longer goes behind an (i) sheet: a lead sentence, one example, at most three bullets.
3. **Name things the way the person would.** "Your mic", "this computer's sound", "Rewind", "saved audio". Keep engine, runtime and brand names and audio internals out of the default view (the banned list is gate G-J, §12): Parakeet, TDT, NVIDIA, FluidAudio, ONNX, engine, CPU, GPU, WebGPU, Neural Engine, Core ML, int8, buffer, backfill, chunk, diarization, kbps, cadence. The word **"model" is allowed** (AI pickers, "AI rewrite: needs a model"); the speech model's *name* is not shown outside Advanced, About and the Transcription (i) sheet (O-6).
4. **Errors are one actionable sentence.** Say what happened in the person's terms, what was kept, and the single thing to do next. Raw messages go behind "Details", never in a headline or a toast title (§7).
5. **Be honest about the mic and about what leaves the computer.** Always say whether audio is being kept and where. Never call the Rewind buffer "recording" and never call a recording "listening". Never say "nothing is uploaded" when sync or an AI provider is on. A state label must never contradict the one beside it. The labels come from one table (§6.2).
6. **No nagging, no guilt.** Defer means "not now", for this launch only. No streaks, no badges that grow, no prompts while someone is recording or dictating. Notices appear only at the start of a visit the person began.
7. **Sentence case and plain punctuation.** Use "Match system", not "system". Use "Turn on", not "Enable". No exclamation marks in errors. Use em dashes sparingly.
8. **Technical truth stays reachable.** Nothing is deleted for support. It moves to Settings → Advanced → Diagnostics, where engineering vocabulary is allowed.

---

## 3. New settings information architecture

### 3.1 Layout

Today's eight top tabs become **pages in a left settings nav**. The nav has two groups with hidden headings, separated by whitespace only:
- The everyday cluster has no label.
- The maintenance cluster sits at the bottom.

```
General
Recording            (was Audio; gains Rewind)
Transcription
AI                   (Providers + Models; owned by the AI workstream)
Dictation
Live insights        (was Insights)
Sync
Agents               (new; owned by local-agent-access.md)
Shortcuts

Advanced             (Diagnostics, Your data, speech details)
About                (version, updates, what leaves this computer, welcome)
[Labs]               (only once it has a first entry; decision D-UX4)
```

Nav layout versus keeping top tabs is decision **D-UX1**. The shell workstream owns the chrome. This plan only needs pages that can be addressed by id.

Each page ends with an **"Advanced ›" fold** that holds that page's power-user rows.
- The fold state is **not persisted**. It opens closed on each visit, as PRINCIPLES says: don't persist speculative state.
- Search opens it automatically when the target row is inside (§9).

### 3.2 Page by page

Disposition key:
- **Keep**: stays in the default view.
- **Auto**: the app decides; there is no control.
- **Fold**: moves under that page's Advanced fold.
- **Move**: goes to another page.
- **Labs**: moves to the Labs page.
- **Delete**: the UI is removed. The persisted value is untouched unless noted.

#### General

| Control | Disposition | Rationale and new form |
|---|---|---|
| Theme (light/dark/system) | **Keep** | Labels become "Light / Dark / Match system" **[copy]**. |
| Launch at login | **Keep** | |
| Recording indicator | **Fold** | It defaults to on, and almost nobody changes it. |
| Updates (version, Check, Install) | **Move → About** | Installing stays in the sidebar update banner. "Check for updates" moves to About. |
| Onboarding "Replay" | **Move → About** | Becomes "Show the welcome checklist" **[copy]** (§5). |
| Share anonymous usage analytics | **Keep**, in a "Privacy" group | One line: "Anonymous product events only. Never your words or audio." **[copy]** The current five-line disclosure moves into its (i) sheet unchanged. The same sentence and the same stated default appear in the welcome line and in About › What leaves this computer. |
| Clear All Sessions | **Move → Advanced › Your data** | A destructive action should not sit beside Theme. Keep the existing AlertDialog. |
| Version footer | **Move → About** | |

#### Recording (was Audio)

| Control | Disposition | Rationale and new form |
|---|---|---|
| Capture source (MicOnly / SystemOnly / Mixed) | **Keep** | Three cards: "Your mic", "This computer's sound", "Both" (recommended) **[copy]**. The one-line summary says what gets captured. Choosing an option that includes system audio requests the permission at that moment (UX8a), and when it isn't granted the card says "This computer's sound is off until you allow it" with the permission row (§5.3). |
| Input device | **Keep** | |
| Buffer size (60/120/300/600 s) | **Keep, reframed as the Rewind section** | "Rewind: keep the last [1 / 2 / 5 / 10 min] ready" **[copy]**, plus the explainer from §6. It's the same setting (`bufferMaxSeconds`) with a new label. |
| Export format (WAV/MP3) | **Fold** | Label: "Saved audio format". |
| MP3 quality (kbps) | **Fold** (D-UX5: delete after FP3b fixes the format) | Label: "Saved audio quality", with options "Smaller / Balanced / Best" mapped onto the existing values. Raw kbps appears only in the (i) sheet. |
| Save location | **Fold** | |
| Mic gain / System gain | **Fold** (already collapsed) | Labels: "Mic volume boost" and "Computer sound volume boost" **[copy]**. |

#### Transcription

Redesigned in §4.

| Control | Disposition |
|---|---|
| "Transcription engine: Parakeet TDT v3 / NVIDIA" | **Delete** from this page. The facts move to Advanced › Speech details and Diagnostics. |
| Languages (read-only list + unsupported notice) | **Keep**, as the page's first card. |
| Model rows (`ParakeetModelSection`) | **Delete** (component removed). The variant is **Auto** (ADR 0008). Download progress shows in the status surface and the setup checklist. Model facts are in Speech details. |
| "Optimizing for the Neural Engine…" | **Move** to the status surface as a transient state with plain copy (§7.3). |
| CoreML switch failed + Try again | **Keep as a Notice** on the card, with plain copy (§7.3). ADR 0008 decision 6 requires that the user sees why. |
| Engine error + Retry | **Keep as an error Notice** (§7). |
| Speaker diarization (disabled forever) | **Delete now.** It comes back as "Label speakers" when SP5 ships, with SP5's copy. |

#### AI (owned by the AI workstream)

This plan assumes the tab becomes **Providers + Models**. It imposes only three things:
- the voice guide;
- the row and notice patterns;
- search index entries (§9).

Base URL, model ids and context sizes are expected to sit in that tab's own Advanced fold. The locality badges ("On this computer" / "Sent to <provider>") are the AI plan's; this plan's About sheet links to them.

#### Dictation

| Control | Disposition |
|---|---|
| Voice dictation master switch | **Keep** |
| Activation mode (Hold / Toggle) | **Keep**. Labels: "Hold the shortcut" / "Press to start, press to stop" **[copy]**. |
| Lower volume while dictating | **Keep** (switch). The "Reduce volume by" slider is **Fold**. |
| Slot cards (name, shortcut, output, style, AI, prompt) | **Keep**. The slot shape is {style, AI: Off \| Follow dictation default \| a model, prompt}, shared by `ai-providers-and-models.md` §7 and `dictation-polish.md` §5.2; the style control belongs to the polish workstream. Output labels become "Paste where I'm typing / Copy only / Save as a note" **[copy]**. The AI picker belongs to the AI workstream. |
| Add slot | **Keep** |

#### Live insights (was Insights)

| Control | Disposition |
|---|---|
| Master switch, default insight, insight cards (type, cadence preset, AI, prompt) | **Keep**. The cadence label becomes "How often" **[copy]**. |
| Custom cadence knobs (Threshold, Settle, Min gap, Max wait) | **Fold** inside the card. They show only under Custom. `describeTrigger` stays visible as the summary line. |

#### Sync

| Control | Disposition |
|---|---|
| Hero, wizard, devices, "Sync on this device", account, unreadable-changes warning, relay notices | **Keep** (SYNC_SPEC §10 governs). |
| Server host + "Sign out & change" | **Fold** |
| Audio backup and downloaded-audio cache | **Fold** |

#### Shortcuts

**Keep.** Two changes:
- The "New Session (Rewind)" row gains the one-line Rewind definition **[copy]**.
- Every row joins the search index.

#### Advanced (new page)

It holds three things.
1. **Diagnostics** (§8): everything the status popover shows today (Metrics, Logs, Copy debug info), plus speech facts and, later, the recording log.
2. **Speech details**: read-only facts as the user would recognize them.
   - "Speech model: Parakeet TDT v3 by NVIDIA".
   - "Runs on: Neural Engine" (from `accelDisplayLabel`).
   - "Downloaded from: huggingface.co", with its size on disk.

   This is where attribution and honesty live without cluttering the Transcription page.
3. **Your data**: "Clear all sessions" (moved from General) and the downloaded-audio cache (if Sync folds it here, D-UX9).

#### About (new page)

It holds:
- version, "Check for updates" and release notes link;
- "Show the welcome checklist" (§5);
- **What leaves this computer**: one data-flow sheet, linked from the Transcription (i) sheet and the welcome page. One line each **[copy]**:
  - Speech recognition: on this computer.
  - AI: sent to the provider you chose, only for features you turned on (with each feature's "On this computer" / "Sent to <provider>" badge).
  - Sync: end-to-end encrypted to your relay, only if you set it up; the relay can't read it.
  - Speech model download: once, from huggingface.co, which sees an ordinary connection.
  - Analytics: anonymous product events, never your words or audio, with the current state and a link to the switch.
- acknowledgements and model licences (the NOTICE content).

#### Labs (conditional)

Labs is created only with its first entry (D-UX4). Likely first entries:
- the provisional live speaker labels from SP5, if the owner wants them opt-in;
- a quiet transcript view that hides timestamps and source chips (deferred, §14).

Moving a shipped feature into Labs is an owner call each time.

---

## 4. Transcription page redesign

### 4.1 Layout

```
┌ Languages ────────────────────────────────────────────┐
│ YapStack understands 25 European languages and picks  │
│ the one being spoken.                 [See the list ▾]│
│ (notice if the stored language isn't supported)       │
└───────────────────────────────────────────────────────┘
┌ How your words get here ──────────────────────── (i) ┐
│ ● You speak            Your mic and, if on, this      │
│ │                      computer's sound.              │
│ ● Speech recognition   Turns speech into text on this │
│ │   ◉ ready            computer.                      │
│ ● Your transcript      Saved in YapStack, with audio. │
│ │                      (if sync is on: "and synced,   │
│ │                      encrypted, to your devices")   │
│ ○ AI rewrite           Only if you turn it on for a   │
│   (optional)           dictation slot or insight.     │
│                        Sent to the provider you chose.│
└───────────────────────────────────────────────────────┘
  [Notice: setup still finishing / couldn't switch / error]
  [Later: "Label speakers" switch, from SP5]
```

**[copy]** All card text above needs owner approval.

### 4.2 Rules

- **The card describes; it promises nothing.** Its steps are derived from real state:
  - "You speak" names the sources from `captureSource` and what is actually granted.
  - The recognition dot reflects the presence payload's engine sub-detail: filled when ready, pulsing while downloading or preparing, and showing the error state on error.
  - The transcript step mentions sync only when sync is configured on this device.
  - The AI row says "Not set up" or names the provider with its locality badge, using the AI workstream's resolver.

  If a step isn't active, the card says so instead of hiding it.
- **No model picker, size badge, download or delete button.** On Apple silicon the variant choice is automatic (ADR 0008), and int8 cleanup is automatic after the first good CoreML load. On Windows there is one variant.
- **Where model facts live (O-6, taken).** The page says "Speech recognition on this computer". The model name appears only in this card's (i) sheet, in Advanced › Speech details and in About. The accelerator, quantization and size appear only in Speech details and Diagnostics.
- **The (i) sheet** explains privacy, and its wording depends on sync state:
  - Speech is turned into text on this computer.
  - Without sync: audio and transcripts stay on this computer. With sync: they are also sent, end-to-end encrypted, to your relay so your other devices can read them; the relay can't.
  - The speech model (named here) was downloaded once from huggingface.co, and that host saw an ordinary connection (IP address).
  - The AI rewrite sends text to the chosen provider only when it is turned on.
  - A link to About › What leaves this computer.

  **[copy]** "Nothing is uploaded" is never used.
- **Accuracy figures** measured on the user's own recordings are deferred (§14). Publisher benchmarks are never shown.
- **Code effect:**
  - `ParakeetModelSection.tsx` is deleted.
  - `downloadParakeetModel` / `deleteParakeetModel` keep their store actions while autoSetup and `retryCoreMlSwitch` use them, and lose their UI.
  - Any store action left without a caller is deleted in the same PR (PRINCIPLES: delete, don't deprecate).
  - **No Tauri command is removed.**

---

## 5. Onboarding redesign

### 5.1 Model: a resumable checklist derived from state

The welcome becomes **one page with a checklist**, not a wizard. Each row is computed every time it renders by a pure `deriveSetupChecklist(snapshot)` from real state. It is never stored, so it resumes after a quit, a crash or a trip to System Settings. A satisfied row turns into a checked line saying what happened ("Speech recognition ready · 640 MB on this computer").

| Row | Required? | Satisfied when (derived) | Action |
|---|---|---|---|
| Speech recognition | Required | the presence payload reports the engine ready | None while it downloads automatically: show progress, size and host. Error → Retry (same as today's `autoSetup({retry:true})`). |
| Microphone | Required | Mic permission is granted **and** the level meter has seen sound once this launch (in memory) | "Test your mic" (the existing Test Mic meter). Denied → permission helper (§5.3). |
| Windows microphone privacy | Required; Windows only; shown only when capture fails with the "access denied by Windows privacy settings" error class | Capture opens | "Open Windows settings" → `ms-settings:privacy-microphone`, with "Turn on 'Let desktop apps access your microphone', then come back." **[copy]** |
| This computer's sound | Only if `captureSource` includes system audio (macOS) | Screen & System Audio Recording permission is granted | "Allow" → OS prompt; denied → helper. Until granted, Rewind and recordings run mic-only and the row says so. |
| Paste into other apps | Optional; macOS; shown only if a dictation slot outputs Paste | Accessibility/Automation is trusted | "Allow" → helper. |
| Try it | Optional | At least one session or dictation exists in the DB | "Record a few words" starts a session. |
| AI rewrite | Optional | Defined by the AI workstream (a provider is connected and tested) | Hosts the AI plan's Connect → Use it component (AIP6, its single owner). This plan builds no AI step of its own. On new installs the dictation slots already polish with rules and have AI Off (O-12); the Use-it step's checkbox is what turns AI on for Clean & Focus and Engineer. |
| Use on more than one device | Optional | Sync is configured | Opens the sync setup wizard. |

The page also carries two things that are not checklist rows:
- **A Rewind disclosure, with a switch** (D-UX2). This is the one place first-run explains always-on capture.
- **A one-line analytics disclosure** that states the current default in the same words as General › Privacy and links straight to the switch (D-UX7), plus a "What leaves this computer" link.

**Footer:**
- Primary button labelled by its consequence: "Start using YapStack" when the required rows are done, otherwise "Finish later" **[copy]**.
- A ghost "Not now", which defers for this launch only.
- Neither persists anything new.

**Shown when:**
- **First launch:** `completedFlows.initial` is absent. The existing record is reused; no persist bump.
- **Later:** while required rows are open, or optional rows are open and not dismissed, the app shows a quiet "Finish setup · 2 left" entry. The shell workstream places it, probably in the sidebar footer. It never appears during a recording or dictation.
- **Dismissal:** "Dismiss checklist" writes `completedFlows["setup-checklist"]`. It's a new key in the existing map, so there's no shape change.
- **About → "Show the welcome checklist"** reopens it.

**Removed:**
- the theme picker (it defaults to Match system and stays in General);
- the standalone Audio Setup step (it becomes the Mic and computer-sound rows);
- the shortcut table step (it becomes one "You're set" line naming the two shortcuts that matter: new recording and dictation);
- the AI step's abstract Connections/Profiles intro (the AI workstream's row replaces it).

**Windows first run before the app opens (UX7 docs task).** The installer is unsigned (Authenticode stays descoped), so the first thing a Windows user sees is SmartScreen's "Windows protected your PC". UX7 adds one short step to the download page and the README's install section: "Windows may say it protected your PC. Choose More info, then Run anyway." **[copy]** (public copy, ask-first). No in-app change.

**First close (owned by the shell plan, SH5).** Closing the main window hides it to the tray while Rewind keeps the mic open, and on Windows the tray icon usually sits in overflow. SH5 shows a one-time "YapStack is still running · Rewind is on" notice with Pause Rewind and Quit on the first close-to-tray. This plan only supplies the words to the copy pass.

### 5.2 Existing users

Existing users have `completedFlows.initial` set, so they never see the welcome. If a *required* row becomes unsatisfied (a permission revoked, or the model missing), the "Finish setup" entry reappears. This replaces silent failure, not nagging: it only shows when something is actually broken. Existing dictation slots are untouched by onboarding (O-12).

### 5.3 Permission helper

**UX8a ships first, on its own (bug fix): request Screen Recording only when it's needed.**
- `autoSetup` no longer calls `request_screen_capture_permission` unconditionally.
- It is called only when the capture source includes system audio **and** the status is "not yet asked", once, at capture start or when the source changes to include system audio.
- It is never called for a mic-only source, and never re-requested when the status is denied. In that case the capture-source card and the status detail say how to allow it instead.
- **Rewind starts mic-only until system audio is granted.** Capture defaults to `Mixed` today, so a Mixed user without the permission records the mic, and the status reads that this computer's sound is off. Nothing is persisted: the stored source stays `Mixed`, and system audio joins on the next capture start after the permission is granted.
- No new command. The only new words are the status line, ruled with the copy pass.

**v1 helper (UX8):**
- A permission row shows its live state: Not asked, Allowed, or Turned off in System Settings (macOS) / Windows settings.
- **Not asked** → the button triggers the OS prompt.
  - Mic: open a mic stream, as today.
  - Screen recording: `request_screen_capture_permission`, called only from this row or under the UX8a rule.
  - Accessibility: the first paste is triggered by a test paste into a scratch field in the checklist, so the prompt arrives during setup and not mid-dictation.
- **Denied** → "Open System Settings" deep-links to the exact pane:
  - `x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone`
  - `…Privacy_ScreenCapture`
  - `…Privacy_Accessibility`
  - Windows: `ms-settings:privacy-microphone`.

  A two-line instruction accompanies it: "Turn on YapStack in the list, then come back." **[copy]** If macOS needs a relaunch to apply the change, the row says so and offers "Quit and reopen".
- Status is re-checked on window focus, which is deterministic. There is no timer polling.

**New backend surface** (**ask first: Tauri commands**):
- `check_microphone_permission`, via `AVCaptureDevice authorizationStatus` (Windows: reports from the last capture error class);
- `check_accessibility_permission`, via `AXIsProcessTrusted`;
- `open_privacy_settings(pane)`, covering the three macOS panes and the Windows microphone page.

All three are additive. Platforms without the check return `Unavailable`, as `ScreenCapturePermissionDto` does today. The existing `PermissionStatusDto` (`commands/audio.rs:57`) is reused where it fits. A new DTO is added only for what's missing. Until UX8 lands, the shell's presence infers "permission denied" only from capture errors.

**v2** (deferred, D-UX6): a floating helper panel docked beside the System Settings window, with a draggable app tile. It needs a new window, a window-list poller and real UAT evidence that people get lost in v1.

---

## 6. Rewind: explanation and status vocabulary

### 6.1 The concept, stated once and reused everywhere

**[copy]** "Rewind keeps the last 5 minutes of sound in memory, so a recording can start from before you pressed record. Nothing is saved or transcribed until you start a recording. Quit or pause Rewind and it's gone."

Verified against code, and re-verified in UX5's test:
- The ring buffer is in memory only.
- Live transcription starts only from session creation or resume (`appStore.ts:1726, 1873`).
- The buffer is not written to disk outside a session.

Surfaces:
1. **Recording › Rewind section**: the length choice, the sentence above, and an (i) sheet. The sheet covers why macOS shows the orange mic dot, how to pause, and that dictation uses the mic separately.
2. **Welcome**: the same sentence, with a "Keep Rewind on" switch (D-UX2).
3. **Rewind button and menu** (placement is the shell workstream's; the shell plan's sidebar split button and tray-panel control use these same words):
   - The tooltip becomes "Start from earlier · 4:32 available" **[copy]**.
   - Menu items become "Start from 30 seconds ago … Start from as far back as possible" **[copy]**, replacing "Full buffer".
4. **Shortcuts row**: the one-line definition.
5. **Tray**: "Start/Stop Listening" → "Turn Rewind on / Pause Rewind"; "Status: Listening" → "Rewind on"; "New Session with Rewind" → "Start from earlier". These Rust strings change **only in the shell plan's SH2**, from the Rust words table (§6.2). UX5 doesn't edit `lib.rs`.

"Listening" is retired as a user word (O-5, taken).

### 6.2 One status vocabulary

**State has one source, and so do its words (O-11).** The mic/app state is derived once, in Rust, by the shell plan's presence derivation ([`desktop-shell-and-menubar.md`](./desktop-shell-and-menubar.md) §3, SH2): `needs_you` > `recording` > `listening` > `idle`, plus sub-details such as download progress, the engine phase and the error class. The **words table** (title and detail per presence and sub-detail) lives in Rust beside that derivation, and the presence payload carries the words. The tray menu, the tooltip, the title-bar chip, the status card header, the dictation bubble's pre-states and the tray panel all render the payload's words. The renderer maps only the tone to status tokens; there is no TS copy of the table and no second derivation. A Rust table test covers every presence × sub-detail combination, and named constants keep the ruled copy verbatim.

This plan proposes the words; the table below is the copy for the owner's ruling, and SH2 encodes it.

| Presence / sub-detail (today's label) | Title | Detail |
|---|---|---|
| `idle`, downloading (`Downloading model (42%)`) | Getting speech recognition · 42% | One-time download from huggingface.co |
| initializing (`Loading engine...`) | Getting ready… | — |
| initializing past 3 s on CoreML (`Preparing model…`) | Getting ready… | The first time after an update can take a minute |
| `listening`: capture on, no session (`Listening` / `Engine ready`) | Rewind on | Keeping the last 5 min · nothing saved |
| `listening`, system audio not granted | Rewind on · your mic only | Allow this computer's sound in Settings |
| `idle`, ready, capture off (`Engine ready`) | Ready · Rewind paused | — |
| `recording` (shell's beacon owns the clock) | Recording / Dictating | — |
| `needs_you`, engine error (`engineError` verbatim) | Transcription isn't working | One plain sentence + Retry; raw text under Details |
| `needs_you`, capture error (`error_message` verbatim) | Can't hear your mic | "Check that it's plugged in and allowed" + Open settings; raw under Details |
| boot (`Setting up...`) | Starting… | — |

All titles and details are **[copy]**.

---

## 7. Error and notice copy pattern

### 7.1 Shape

Every error or warning is a `Notice` with four slots:
1. **Title**: what happened, in the person's terms.
2. **Body**: what still works or was kept, in at most one sentence.
3. **One action**: Retry, Open settings, or Try again.
4. **Details** (collapsed): the raw `e.message`, plus "Copy details" for support.

The tone maps to the shell workstream's status tokens (SH1, which lands before UX1): neutral (muted) or error (`--destructive`). The shell adds no warning or info token in v1, because amber means capture in progress. Red is used only for errors. Extracting one `Notice` composite is justified: `TranscriptionTab.tsx` alone has three hand-rolled copies of it.

### 7.2 Rules

- No raw exception text in a toast title or a status headline. Toasts used for errors carry the plain title and a "Details" action that opens the Notice or Diagnostics.
- Name what was kept. "Your recording up to 42:10 was saved." beats "Error".
- No silent fallback. AI and engine errors are surfaced, never auto-routed (ADR 0008 decision 4; the AI-errors rule). The pattern changes the *wording* of errors, never whether they show.
- Copy strings live as named constants beside their owner, as `COREML_SWITCH_FAILED` and `PREPARING_MODEL_*` already do. Tests assert on the constants, not on literals.

### 7.3 First rewrites (all **[copy]**)

| Today | Proposed |
|---|---|
| "Couldn't set up the Neural Engine model. Using the previous model." | "Couldn't switch to the faster, battery-saving speech setup. Transcription still works." [Try again] |
| "Optimizing for the Neural Engine. The first time can take a minute." | "Getting speech recognition ready for this Mac. The first time after an update can take a minute." |
| "The transcription engine failed to start." | "Transcription isn't working right now." [Retry] (Details: raw) |
| "Debug info copied" / "Failed to copy" | "Copied. Paste it into your support message." / "Couldn't copy. Select the text and copy it yourself." |
| Download/delete model toasts | Removed together with the controls |

### 7.4 Relaunch after an interrupted recording

This is a small piece of the reliability UX in scope here. If the app starts and finds its own session in the existing "Interrupted" state (`NoteDetailView.tsx:97-126`, own-crashed), it shows one Notice at the start of that visit:

**[copy]** "Your last recording stopped unexpectedly. Everything up to 42:10 was saved." [Open recording]

It's dismissible and shown once per session id. The "shown" state is held in memory for this launch only, so a second crash on the same session shows it again. That is acceptable.

---

## 8. Diagnostics relocation

### 8.1 The status popover becomes a plain status card

**Single owner: UX2.** UX2 is now one PR (the former UX2 and UX3 merged; the UX3 id is retired): it turns the popover into the plain card, moves Metrics/Logs to Diagnostics, and makes every renderer status surface render the presence payload's words. It lands after the shell plan's SH2 (presence, words table and the title-bar chip that opens the card) and after UX1, so `TitleBar.tsx` is changed once. The shell's SH6 doesn't redo the popover ([`desktop-shell-and-menubar.md`](./desktop-shell-and-menubar.md) §8.1).

**Keep:**
- the presence title and detail;
- the mic and computer-sound level meters (`LevelMeter`; this also serves roadmap C1, capture health);
- the input device name;
- "Rewind: 4:32 ready";
- during a recording, elapsed time and "Words are arriving" / "No speech for 2 min" once C1 lands. Degraded capture during a meeting is reported through presence (O-1).

**Footer:** a muted "Diagnostics…" link that opens Settings › Advanced › Diagnostics. **Support shortcut:** ⌥-click on the status item opens Diagnostics directly. The shell workstream places the status item; this plan owns its content.

### 8.2 Settings › Advanced › Diagnostics

It receives today's popover content **unchanged in substance**:
- **Speech**: engine, model, accelerator (`accelDisplayLabel`), model dir, fallback/partial flags;
- **Capture**;
- **Audio memory** (renamed from "Ring Buffers");
- **Live session**: phase, chunks, lag, drain backlog;
- **Logs** (`LogsPanel`, unchanged);
- **Copy debug info**.

The `copyDebug` output must stay a **superset** of today's lines, because support scripts and owner habits read it. The background-jobs row from FP4 (q4 plan) lands here, not in the plain card.

### 8.3 Words-free recording log

The recording log is a human-readable timeline per recording, built for support and safe to share:
- "Recording started (your mic + computer sound)"
- "Headphones disconnected — switched to MacBook Pro Microphone"
- "No audio from the mic for 30 s" / "Audio back"
- "Transcription restarted"
- "Stopped by you" / "App quit unexpectedly"

**Mechanism (D-UX10):** a dedicated `tracing` target, `recording_journal`. It emits **event codes plus the session id and timings, never words**. The UI maps the codes to phrases. It needs:
- no schema and no new storage, because the existing log rotation bounds retention;
- no IPC change.

It is shown per session in Diagnostics, with a "Copy" button (user-initiated sharing only). The emitting points already exist: capture status events, device failover (#165), engine phase, and session start/stop/resume.

### 8.4 Pre-scheduled interruption notification

A notification kept scheduled a short time ahead and pushed back on every save tick would fire if the app is killed mid-recording. That isn't cheap on desktop:
- There is no notification plugin today.
- `tauri-plugin-notification` can't schedule on desktop.
- It would need native `UNUserNotificationCenter` and Windows scheduled toasts.

It is **deferred on desktop** (§14). The relaunch Notice in §7.4 covers the same need for the person who comes back. **iOS adopts it** ([`ios-direction.md`](./ios-direction.md)): local notification scheduling is native there and the app can be killed in the background, so the trade-off goes the other way.

---

## 9. Settings search

- **The index is data, beside the pages.** Each entry is `{ id, page, title, summary, keywords[], inAdvanced }`.
  - Keywords are **hand-written synonyms**, including the technical words we removed from view, so power users still find things:
    - Transcription: "parakeet, nvidia, model, engine, whisper, neural engine, gpu, cpu, core ml, accuracy, language".
    - Rewind: "buffer, backfill, pre-roll, retroactive, history, minutes, memory".
    - Mic volume boost: "gain, loud, quiet".
    - Saved audio quality: "mp3, kbps, bitrate, file size".
  - Searching "parakeet" therefore lands on the Transcription card *and* Speech details.
- **Surfaces:**
  - a search field at the top of the settings nav, which filters pages and shows matching rows with their summaries;
  - the ⌘K palette, where settings rows join as a **secondary** group, so library content always outranks them.
- **Navigation is a generic deep link.** `SettingsRequest` widens from a closed string union to `{ page, rowId? }`, keeping today's three requests as values.
  - Landing on a row scrolls it into view, opens its page's Advanced fold if `inAdvanced`, and briefly highlights the row (one-shot, not persisted).
  - Rows render with `data-setting-id`.
- **Integrity test:** every index entry resolves to a mounted `data-setting-id` on its page (with folds open), and every setting row has an index entry. This keeps the index from rotting.
- **Timing:** UX6 lands after the settings pages settle (after AIP4, PL5 and LA6), so the integrity test doesn't make every in-flight settings PR update the index.
- Matching is a case- and diacritic-insensitive prefix/substring match over title + keywords. Fuzzy ASR-aware library search is a separate effort (library search belongs to UX6's follow-on and the agents plan, O-1).

---

## 10. PR sequence

Each PR:
- is one headline change, with `pnpm check` green and a changelog fragment (VEL2) where user-visible;
- invokes the `/frontend-design` workflow before UI code (owner workflow);
- is exercised in the running app before it's reported done (AGENTS.md);
- stacks on its parent branch when it touches the same files (O-15).

Copy PRs wait for the owner's copy ruling on their **[copy]** lines; the copy is ruled per wave on the dev state gallery (VEL4) when it exists.

| PR | Headline | Depends on | Ask-first | Key tests |
|---|---|---|---|---|
| **UX0** | This plan; owner rules the copy and D-UX decisions, including the G-J term list | — | Copy | — |
| **UX8a** | **Bug fix, ships first: request Screen Recording only when it's needed** (§5.3). No new command; Rewind starts mic-only until system audio is granted. | — | No (one status line rides the copy pass) | RED, spying the command: a mic-only launch calls it 0 times; a denied status calls it 0 times; Mixed + not asked calls it once at capture start; Mixed + not granted starts capture mic-only. |
| **UX1** | **Transcription page redesign.** Delete `ParakeetModelSection`, the engine label and the dead diarization switch. Add the Languages card, the "How your words get here" card (sync-aware wording) and `Notice` (§7.1). Rewrite the preparing / CoreML-failed / error copy. | SH1 (tokens), UX0 copy | **Copy** | Card steps derive from presence and `captureSource` fixtures. The CoreML-failed Notice shows only when `coreMlSwitchFailure && ready`, and Try again calls `retryCoreMlSwitch`. The (i) sheet never says "nothing is uploaded" with sync on. G-J passes for this page. The `TranscriptionTab.test.tsx` cases are rewritten. |
| **UX2** | **Plain status card, Diagnostics, one status vocabulary** (former UX2 + UX3). Advanced page with Diagnostics + Speech details. The popover becomes the plain status card plus the "Diagnostics…" link and ⌥-click. Title bar, card and bubble pre-states render the presence payload's words. | UX1, shell SH2 | **Copy** | `copyDebug` output is a line-superset of a pinned fixture. `LogsPanel` is reachable in ≤ 2 clicks from the status item. The card renders no G-J term. Every status surface shows the payload's words for each presence fixture (the words themselves are tested in Rust, SH2). |
| **UX4** | **Settings regroup.** Left nav (if D-UX1), per-page Advanced folds, About page with What leaves this computer, Clear All Sessions → Your data, theme labels, analytics one-liner + (i) sheet, Live insights rename, cadence knobs folded. **Moves only: no persisted field changes.** | UX2 | **Copy** (labels) | Every control from today's inventory is still reachable (a test enumerates them). Folds open closed on each visit. The analytics default is described with the same constant on every surface. |
| **UX5** | **Rewind explanation.** Recording › Rewind section + (i) sheet, button tooltip and menu copy, shortcut definition. Tray strings are SH2's. | UX2, UX4 | **Copy** | The capture-off state reads "Rewind paused". No transcription happens without a session (a test spies on `startLiveTranscription`). |
| **UX7** | **Welcome checklist.** `deriveSetupChecklist`, the one-page welcome (with the Windows mic-privacy row), the "Finish setup" entry, About → reopen. The existing `OnboardingModal` steps are replaced (AI and sync rows link out). Docs: the SmartScreen step on the download page and README. | UX4; the AI workstream's "provider connected" predicate and AIP6 component | **Copy** (onboarding, public download-page copy) | The pure derivation over state fixtures: each row satisfied/unsatisfied, and resume after a "quit" at every step. Existing users (`completedFlows.initial`) never see the welcome but see "Finish setup" when a required row breaks. "Not now" writes nothing. |
| **UX8** | **Permission helper v1.** Three additive Tauri commands, pane deep links (incl. Windows microphone), re-check on focus. Also serves the shell plan's Paste fallback (SH4), which links here rather than building its own helper. | UX7 | **Tauri commands**, **copy** | A mic-only user is never shown the Screen Recording prompt (spy). Denied → helper row. `tauri-mocks.ts` gains the commands. Owner UAT on a fresh macOS user account and the Windows canary. |
| **UX9** | **Error copy sweep.** Raw `toast.error(e.message)` in settings and status surfaces → Notice / plain toast + Details. Relaunch-after-interruption Notice (§7.4). | UX1 | **Copy** | A lint-style test: no `toast.error(` with a raw message in `components/settings/**` or the status components. The interrupted-session fixture shows one Notice per launch. |
| **UX6** | **Settings search.** Index, nav search field, ⌘K secondary group, `{page,rowId}` deep link with fold auto-open. | UX4, and after AIP4, PL5 and LA6 | No | The index/row integrity test. A search for "parakeet" lands on Transcription. A search for "kbps" opens the Recording Advanced fold and focuses the row. |
| **UX10** | **Words-free recording log.** `recording_journal` tracing target + Diagnostics per-session view + Copy. | UX2 | No (no IPC change, if D-UX10 holds) | A journal emitted during a fixture session contains no segment text (assert against the transcript fixture's words). The device-failover sequence from #165's test yields the expected phrases. |
| **UXL** | Labs page with its first entry | D-UX4 | Per entry | — |

**Order and parallelism:**
- UX8a depends on nothing and ships first, as a bug fix.
- SH1 → UX1 → (SH2) → UX2 → UX4 → UX5, UX7 → UX8.
- UX9 can start any time after UX1. UX10 is independent after UX2.
- UX6 waits until the settings pages settle (after AIP4, PL5 and LA6).
- The `useDictation.ts`, `TitleBar.tsx` and `SettingsPanel.tsx` hot spots are serialized and stacked (O-15).

---

## 11. Reconciliation with existing plans

- **q4-delivery-plan A2c** listed `ParakeetModelSection.tsx` and `StatusPopover.tsx` as touched by Whisper removal. That shipped. UX1 and UX2 are the next owners of those files. No conflict.
- **q4 SP2 / SP5** (Sortformer size copy, speaker-label unlock): UX1 deletes the dead diarization switch now. SP5 re-adds a real "Label speakers" control on the Transcription page using this plan's row/Notice pattern, with SP5's own owner-approved copy, including the model download prompt (Q-SP2: off until first use).
- **q4 FP4** "Background tasks" row in the status popover goes to Diagnostics (UX2). The plain card may show a one-line "Summarizing 1 recording…" if the owner wants it (folded into D-UX3).
- **Roadmap C1** (capture health): its level meters and silence alerts render in the plain status card and the recording view. They are status, not diagnostics. Degraded capture during a meeting reaches the user through presence (O-1).
- **ADR 0008:**
  - Variant selection and int8 deletion are automatic, so removing the model UI loses no capability.
  - The decision 6 warning ("the user sees why") is kept as the CoreML-failed Notice.
  - The decision 3 truthful label is kept, in Diagnostics.
- **Q-A4** (read-only language list + unsupported notice): kept as the Languages card.
- **AI workstream:** consumes the voice guide, Notice, row/(i) pattern, search index and the checklist's AI row. AIP0 (surface dictation AI failure) uses the §7 pattern for its bubble and toast copy. Its locality badges feed About › What leaves this computer.
- **Shell workstream:**
  - supplies the presence value and its words (SH2), and status tokens (Notice tones; no raw `amber-500` / `green-500` in new code);
  - changes the tray strings (SH2 only);
  - shows the first-close notice (SH5);
  - places the status item and the "Finish setup" entry;
  - owns the settings chrome if D-UX1 = left nav.

---

## 12. Acceptance gates

These are agreed before implementation and not relaxed afterwards. Owner UAT is the owner's call.

- **G-J (jargon gate, deterministic).** A vitest renders every settings page with Advanced folds **closed**, plus the status card, the welcome checklist, the Rewind menu and the dictation bubble states. It asserts that none of these case-insensitive whole-word terms appears in visible text: Parakeet, TDT, NVIDIA, FluidAudio, ONNX, engine, CPU, GPU, WebGPU, Neural Engine, Core ML, CoreML, int8, buffer, backfill, chunk(s), diarization, kbps, cadence.
  - **"model" is not banned** (O-6). AI pickers, "Default model" and "AI rewrite: needs a model" are fine everywhere.
  - Allowlist: Advanced pages, Diagnostics, About › Acknowledgements, the Transcription (i) sheet (which names the speech model), and the AI page's own Advanced fold.
  - Each UX PR extends the gate to the surfaces it touches; the term list is ruled in UX0 before UX1 lands the gate.
- **G-R (reachability).**
  - Every control in today's inventory (§3.2) is reachable: a test enumerates them.
  - Logs and Copy debug info are reachable in ≤ 2 clicks from the status item.
  - The `copyDebug` output is a line-superset of today's.
- **G-S (search integrity).** Every index entry maps to a mounted row and vice versa. Every `inAdvanced` hit opens its fold.
- **G-O (onboarding).**
  - The checklist is a pure function of state.
  - Each row has satisfied and unsatisfied fixtures.
  - A "quit" between any two steps resumes at the first unsatisfied row.
  - "Not now" persists nothing.
  - Existing users never see the welcome.
- **G-P (permissions).**
  - A mic-only user gets no Screen Recording request; a denied user is never re-requested at launch.
  - A denied permission shows the helper with a working pane link (macOS panes and the Windows microphone page).
  - Owner UAT on a fresh macOS user account: install → first recording → first dictation paste, with no unexplained OS prompt. On the Windows canary: SmartScreen step as documented, mic privacy row when the switch is off.
- **G-L (locality).** No default-view surface says "nothing is uploaded" while sync or an AI provider is on (fixture test over sync on/off). The analytics default is described from one constant.
- **G-C (copy).** Every **[copy]** string shipped matches the owner-approved text verbatim. Strings live in named constants, and tests reference the constants.
- **G-W (words-free).** The recording log and Copy debug info contain no transcript text (fixture assertion).
- **Platform.** Windows canary UAT for UX2–UX7 (status, settings, checklist without the macOS-only rows), batched into one UAT session per wave.

---

## 13. Owner decisions

Taken decisions are marked "Taken (overturnable)" and can be overturned in PR review. Recommendations are the defaults the implementer acts on unless overruled.

| # | Decision | Recommendation |
|---|---|---|
| **D-UX1** | Settings chrome: left nav with hidden-heading groups, or keep top tabs? | **Left nav.** About and Advanced bring it to 10 pages, which won't fit a tab row at 1100 px. Implemented by the shell workstream if it owns chrome. |
| **D-UX2** | Rewind at first run: capture starts silently at every launch today. Disclose it with a "Keep Rewind on" switch (default on)? This needs one new persisted boolean, "Start Rewind when YapStack opens" (no persist bump; `merge` backfills top-level keys, q4 §4 C18). | **Yes, default on, disclosed on the welcome page and in Recording › Rewind.** It is the product's differentiator. It must not read as covert. |
| **D-UX3** | Does the plain status card show background work ("Summarizing 1 recording…")? | **Yes, one line, no progress internals.** |
| **D-UX4** | Labs: create now or with its first entry? Which entries? | **With its first entry.** Candidate: SP5 provisional speaker labels, if you want them opt-in. Don't move shipped features into Labs. |
| **D-UX5** | MP3 quality and export format: fold or delete? | **Fold now.** Delete once FP3b fixes stereo MP3-96 as the format (a persisted-setting removal, so a v-bump then). |
| **D-UX6** | Permission helper: deep link + instructions (v1), or a helper panel docked to System Settings? | **v1 now.** Build the docked panel only if UAT shows people getting lost. |
| **D-UX7** | Analytics is **on by default** and not mentioned in onboarding today. Add a one-line disclosure to the welcome that links to the switch? | **Yes**, worded identically on every surface. Anti-dark-pattern: the default stays, but it is never hidden. (Changing the default itself is a separate call.) |
| **D-UX8** | Name the speech model anywhere outside Advanced? | **Taken (overturnable), O-6.** The page says "Speech recognition on this computer". The name appears only in the Transcription (i) sheet, Speech details and About. |
| **D-UX9** | The downloaded-audio cache: under Sync's fold or Advanced › Your data? | **Advanced › Your data**, linked from Sync's fold. |
| **D-UX10** | Recording log storage: a `tracing` target over the existing rotating log, or a local SQLite table? | **Tracing target.** No schema or ADR, bounded by rotation, words-free by the existing PII contract. Revisit if support needs history older than rotation keeps. |
| **D-UX11** | Model download consent: ask before downloading, or download automatically at first launch as today? | **Keep auto, disclose size and host** in the checklist row and status ("one-time download from huggingface.co"). Desktops are rarely metered, and a gate here would block every first run. |
| **D-UX12** | Rename "Listening" everywhere, the tray included. | **Taken (overturnable), O-5:** state "Rewind on" (detail "Keeping the last 5 min · nothing saved") / "Rewind paused"; actions "Turn Rewind on" / "Pause Rewind"; the Rewind action "Start from earlier". Shared with the shell plan. |
| **D-UX13** | Copy: approve or edit every **[copy]** line in §§3–7 (one pass per wave) | The owner rules them. The implementer ships verbatim. |

---

## 14. Deferred (each needs its own plan or evidence)

- **Pre-scheduled interruption notification** on desktop. It needs native notification scheduling on macOS and Windows plus a new dependency. §7.4's relaunch Notice covers the returning user. iOS adopts it.
- **Docked System Settings permission panel** (D-UX6 v2).
- **Accuracy from the user's own recordings** ("about 4 mistakes per 100 words on your recordings"). It needs a correction-tracking signal we don't collect, and a privacy review.
- **A quiet transcript view** (hide timestamps, source chips, segment ids). A Labs candidate. It belongs to the session-view owner.
- **Settings sync.** AI config and settings stay device-local (ADR 0003). The checklist repeats per device until that lands; that's acceptable.
- **ASR-aware fuzzy search** for library content (stems, number forms, sound-alikes). This is a library-search project, not settings search.
- **What's New gating** (shown only at the start of a visit the person began, never after a shortcut or recording). Adopt when release notes move in-app.
- **Delight layer** (word counts as book comparisons, milestones). Needs an owner taste call. Never streaks.

## 15. Risks

| Risk | Mitigation |
|---|---|
| Hiding the model removes a lever a power user relied on (deleting the CoreML model to force int8) | That isn't a supported path: ADR 0008 has no knob and `YAPSTACK_PARAKEET_ACCEL` remains for support. Diagnostics shows the truth. |
| After UX8a, an existing Mixed user whose permission was reset by the OS isn't asked at launch | Capture starts mic-only and the status says this computer's sound is off; the "Finish setup" entry reappears because a required permission for the chosen source isn't granted (§5.2), and the permission row asks on one click. |
| A denied user never re-requested may not find the switch | The capture-source card, the status detail and the helper row all point to the exact settings pane. |
| The jargon gate blocks legitimate words | "model" is allowed by rule (O-6); a per-surface allowlist is reviewed in PR. The gate is deliberately strict on the default view only. |
| The copy ruling becomes a bottleneck | Copy is ruled per wave on the state gallery (VEL4). UX6 and UX10 carry no new user copy and can proceed meanwhile. |
| Settings regroup churns muscle memory | ⌘K search (UX6) and the unchanged ⌘, shortcut. Pages keep their names except Audio → Recording and Insights → Live insights. |
