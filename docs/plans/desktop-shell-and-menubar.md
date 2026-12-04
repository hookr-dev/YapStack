# Desktop shell, menu bar panel and recording presence

Status: **revised draft for owner review** (2026-12-03). Revised after five independent reviews; orchestrator decisions O-1 to O-16 are applied and marked overturnable in [the umbrella](./product-direction-2026-12.md) §7.

**Inputs:** an internal study of comparable dictation, meeting and developer tools (not committed), five reviews, and the code at `main` 80f6a6d. Line references were taken at `main` 40218b0 and may drift by a few lines.

**Scope:** the menu bar / tray panel, the menu bar icon state model, recording presence across every surface, the status words table, the design-token refresh, window chrome (title bar, sidebar, update UX) and Windows parity for all of it.

**Not in scope (other workstreams):** AI providers and models, settings and onboarding de-technicalization (including the Settings layout and the Mac permission helper), dictation text polish, iOS, MCP/agent access. Where this plan touches them it says so and stops.

**UI work goes through `/frontend-design`.** Every PR below that changes a component loads the `/frontend-design` skill first and follows `docs/FRONTEND.md` and `docs/PRINCIPLES.md` (owner workflow; same rule as `q4-delivery-plan.md:52`). The mockups here fix contents, states and behaviour. They don't fix pixels.

---

## 1. Why this, and the one idea behind it

Today YapStack's ambient presence is a native context menu with a disabled "Status: Listening" line (`src-tauri/src/lib.rs:84-168`), a static template glyph that never changes, and three floating windows that each pick their own colours (`DictationBubble.tsx`, `RecordingIndicator.tsx`, `InsightOverlay.tsx`). In the app, the only status affordance is a title-bar dot that opens a developer console (`TitleBar.tsx:69-105`, `StatusPopover.tsx`). Red means "recording" in the beacon and the indicator, and also "failed" in the bubble. Amber means "engine ready", "processing", "finalizing" and, in dark mode, "primary button".

The fix is one rule set instead of per-component taste:

- **One accent with one meaning.** The accent colour marks capture in progress and nothing that competes with it. Red is kept for errors, because red reads as alarm during a long recording.
- **Semantic status tokens**, plus a lint rule against restyling primitives with raw palette classes.
- **One motion duration** for state changes, and presence indicators that animate at a few frames per second, not at full frame rate.
- **A menu-bar icon with a few honest states**, drawn by shape so a monochrome template can carry them.
- **A menu-bar panel that is a place to work from and says each thing once**, opens instantly, and never steals focus from the app you're typing in.
- **A recording pill shown only when the recording's own surface is off-screen**, and an update pill that never reads as an alarm.

The headline for YapStack: **one presence model, derived once, rendered everywhere.** One function in Rust decides "what is the microphone doing and does the user need to act", and one Rust table says it in words. The menu bar icon, the tray panel header, the title-bar chip, the sidebar beacon and the floating indicator all render that one value. Then one colour rule: **amber means capture is in progress (recording or dictating). Red means something failed. Rewind on is a quiet neutral state** (O-4, taken).

---

## 2. What we have to build on (verified in code)

| Capability | Where | Notes |
|---|---|---|
| Tray icon + native menu | `tauri` with `tray-icon` feature (`src-tauri/Cargo.toml:30`); `TrayIconBuilder` (`lib.rs:844-923`) | macOS: template PNG (`icons/tray-icon.png`, `@2x`). Windows: falls back to the colour window icon because a black template glyph vanishes on a dark taskbar (`lib.rs:837-857`). The menu is rebuilt on `(is_capturing, is_recording)` edges from a 500 ms poll (`lib.rs:951-1013`). Left click shows the menu (Tauri default). |
| Non-activating panels on macOS | `tauri-nspanel` v2.1 (`Cargo.toml:149`); `OverlayPanel` with `can_become_key_window: false` (`lib.rs:49-56`) | Dictation, recording indicator and insight windows are converted to NSPanels at `PanelLevel::MainMenu`, `nonactivating_panel` style, `can_join_all_spaces + full_screen_auxiliary` (`lib.rs:1022-1045`). Show/hide goes through `show_overlay_panel` / `hide_overlay_panel` with a label allow-list (`commands/mod.rs:117-240`). |
| Overlays on Windows | Same windows: `alwaysOnTop`, `skipTaskbar`, `focus: false`, `visibleOnAllWorkspaces` (`tauri.conf.json:34-90`) | Windows has no non-activating webview. `focus: false` only stops focus on show. A click still activates. |
| Paste | `clipboard_paste(text, auto_paste)` (`commands/dictation.rs:22-118`) | macOS: `pbcopy` then `osascript` System Events ⌘V (needs Accessibility/Automation). Windows: `clip` then PowerShell `SendKeys('^v')`. |
| Close-to-tray | `App.tsx:133-145` | The main window hides on close. The tray is the only way back (comment at `lib.rs:839-842`). |
| Updater | `tauri-plugin-updater` 2.10, `UpdateBanner.tsx`, `lib/updater.ts` | Install-now only. A recording triggers an "Install Anyway" warning. Styled with raw `emerald-*`. |
| Window chrome | `titleBarStyle: "Overlay"`, `trafficLightPosition {12,20}` (`tauri.conf.json:24-31`); Windows `set_decorations(false)` + custom caption buttons (`lib.rs:1015-1020`, `TitleBar.tsx:200-228`) | |
| Capabilities | `capabilities/default.json` lists `main, dictation, recording-indicator, insight` | A new window label must be added here. |

**Native gaps to flag up front:**

1. **No key-capable panel class yet.** `OverlayPanel` can't become key, so it can't take arrow keys or Escape. The tray panel needs a second `tauri_panel!` class with `can_become_key_window: true` (a borderless, non-activating `NSPanel` that can become key). tauri-nspanel supports this; it's the pattern in its menubar example. Its panel delegate events (resign-key) give us outside-click dismissal without global mouse monitors. There is a known issue where `panel.show()` breaks UI inside menubar panels (workaround: `window.show()`), which SH-S1 checks.
2. **No tray positioner.** `tauri-plugin-positioner` is not a dependency. The tray click event carries the icon's `rect`, and `current_monitor`/work-area math is about a dozen lines. Do it in-house rather than adding a plugin (PRINCIPLES "three lines over a dependency").
3. **Windows "previous app" is lost by the time the tray click lands.** Clicking a notification-area icon makes the taskbar the foreground window, and restoring the user's window before a paste is known to be fragile. **Windows v1 ships Copy only from the panel** (O-3); paste-to-previous-app on Windows is deferred (§13).
4. **Windows taskbar theme is not the app theme.** Tauri's window theme follows `AppsUseLightTheme`. The taskbar follows `SystemUsesLightTheme`. Reading the latter needs a registry read. v1 avoids it with icons that carry their own contrast edge (§4.3).
5. **No Snap Layouts flyout on Windows 11.** Custom caption buttons lose the maximize-hover flyout. Tauri v2 has no `titleBarOverlay` equivalent. Owner decision O11.
6. **Screen-capture exclusion is untested.** Tauri v2 exposes `set_content_protected` (macOS `sharingType = none`, Windows `WDA_EXCLUDEFROMCAPTURE`). Recent macOS capture paths may not honour `sharingType`, so we don't rely on it. Spike SH-S3, optional and unscheduled.

---

## 3. The presence model (one projection)

### 3.1 States

| Presence | Meaning (truth) | User words (from the Rust table, §3.3) |
|---|---|---|
| `idle` | Mic closed. Speech recognition may or may not be loaded. | "Ready" (or "Setting up…" plus progress while the model downloads or loads, which is not an error) |
| `listening` | Rewind capture is on. Audio is held in memory and nothing is saved. | "Rewind on", detail "Keeping the last 5 min · nothing saved" |
| `recording` | A session or a dictation is capturing and saving. | "Recording 12:04" / "Dictating" |
| `needs_you` | Something blocks capture and only the user can fix it: capture error, mic permission denied, speech recognition failed to load, model missing after a failed download. | "Microphone blocked", "Speech recognition didn't load", each with one action |

`saving` (session finalizing) is a **sub-state of whichever mic state is true after stop**. The mic is closed, so the icon is never `recording`. The panel and beacon say "Saving…" in neutral. It never borrows the warning look the old amber "Finalizing…" used.

### 3.2 Rules

1. **Mic honesty beats everything else.** If audio is being captured, the icon shows `recording` or `listening`. It never shows `idle`. If it isn't being captured, the icon never shows `recording`. Never claim to be recording when the mic is closed, and the reverse.
2. **Precedence:** `needs_you` > `recording` > `listening` > `idle`. That ordering is safe because `needs_you` is defined only for conditions that block capture. When it holds, the mic isn't working, so it never masks live audio. Problems that don't block capture (AI rewrite failed, sync error, update available) **never** change the icon. They appear in the panel only.
3. **Dictation counts as recording** for the icon, though not for the panel's session controls (O-5, taken). Today's tray deliberately ignores dictation (`lib.rs:978-981`). This plan reverses that for the icon, because the icon's job is to say what the mic is doing.
4. **Edges, not samples.** A dictation shorter than the 500 ms poll must still flip the icon. Recompute presence on the state-transition edges (capture start/stop, session runtime start/stop, dictation runtime start/stop, engine phase change, capture error, claim change or expiry). Keep the existing poll as a backstop only. This is the PRINCIPLES "track event ranges, not flags" rule applied to presence.
5. **One owner, in Rust.** Presence is derived in Rust, next to the truths it reads (`AudioManagerState` status, `LiveTranscriptionState` session and dictation slots, the engine/model state). The derivation is a **pure function** `(inputs) -> Presence` with table tests. There is never a second derivation in TS.
6. **Renderer-owned inputs are leased claims (O-10, taken).** Some truths live in the renderer today: the dictation lifecycle (`useDictation.ts`), `enginePhase` (`appStore.ts`) and the session-stop flow behind "Saving…". The renderer reports each as a **claim** with a kind, a generation and a time-to-live, renewed by a heartbeat while it holds. Rust drops an expired claim and recomputes, so a reloaded or crashed renderer (dev HMR, an update restart) can't pin a stuck state. A claim with an older generation than the one Rust holds is ignored, so a late push can't roll presence backwards.
7. **Mic truth is Rust-only and always outranks claims.** Whether capture is open comes from the audio manager, never from a claim. That makes rule 1 hold by construction.
8. **Sequenced events.** Every emitted presence value carries a monotonic `seq`. It is emitted as one `shell-presence` event with edge de-duplication, plus a getter for windows that boot late. A window **listens first, then gets**, and discards any value with a lower `seq` than the one it holds, which closes the listen/get race (Tauri drops events sent before a listener attaches; the `backend_ready` comment at `lib.rs:1048-1053` describes the same race).
9. **Permission inference until UX8.** The permission-check commands arrive with the UX plan's UX8. Until then, "mic permission denied" is inferred only from the capture error class.

The tray menu model becomes a pure function of `Presence`, testable without Win32 or AppKit.

### 3.3 Words live in Rust (O-11, taken)

Logic that more than one process needs lives in Rust. The tray (Rust) and every window (renderer) need the same status words, so the **words table** (title and detail per presence and sub-detail, plus the attention sentence and its action) lives in Rust beside the derivation, and the presence payload carries the words. The renderer maps only the tone (neutral, capture, error) to tokens. The UX plan ([`desktop-ux-simplification.md`](./desktop-ux-simplification.md) §6.2) proposes the copy; SH2 encodes the ruled copy as named constants, and a Rust table test covers every presence × sub-detail combination. There is no TS copy of the table to keep in parity.

The tray strings ("Turn Rewind on", "Pause Rewind", "Start from earlier", "Rewind on") change **only in SH2**. No other PR edits the strings in `lib.rs`.

---

## 4. Menu bar icon

### 4.1 Glyphs (shape carries the meaning)

macOS template images are monochrome, so state **must be encoded by shape, not colour**. The same shapes ship on Windows (with colour only where it means capture or failure; see 4.3).

```
idle         listening     recording     needs_you
 ┌─┐          ┌─┐           ┌─┐           ┌─┐
 │Y│          │Y│◦          │Y│●          │Y│!
 └─┘          └─┘           └─┘           └─┘
 mark only    hollow dot    solid dot     exclamation badge
```

- One mark (the existing YapStack glyph from `YapStackIcon`) plus one badge position.
- `listening` vs `recording` must be distinguishable at a glance at 16 pt. A hollow vs solid dot is the minimum. Validate at 100% and 200% scale in the gate. The hollow dot is deliberately quiet: Rewind on is not capture in progress.
- **No animation in v1.** A static solid dot plus macOS's own orange mic dot is enough. A two-frame, 1 Hz variant is deferred (§13).
- Tooltip (`set_tooltip`) carries the words from the Rust table, e.g. "YapStack · Recording" or "YapStack · Rewind on, nothing saved". Tooltips are static strings, so no ticking timer.

### 4.2 Assets and mechanics

- Four static PNGs at @1x/@2x, `include_bytes!` like today's `tray-icon.png`. Static assets rather than code-drawn images, because we have no AppKit drawing layer and don't need one.
- Swap with `tray.set_icon(...)` on presence edges and re-assert `set_icon_as_template(true)` after each swap on macOS. Verify in SH-S1 whether the template flag survives `set_icon`, and keep the call either way.
- The macOS menu-bar **title text** (an elapsed timer next to the icon via `set_title`) is off in v1 (O7).

### 4.3 Windows

- Coloured `.ico` per state: the mark in foreground ink with a 1 px contrasting edge so it reads on both light and dark taskbars (gap 4). The `listening` hollow dot is in ink (neutral). The `recording` dot is in the capture token's amber and the `needs_you` badge in the destructive red. Those are the only two chromatic pixels.
- The Windows notification area **hides icons in overflow by default**, so the tray icon is not a reliable presence surface there. The floating recording indicator stays on by default on Windows (§6, O8), and the first close-to-tray shows a one-time notice (§6, SH5).
- Tooltip text matches macOS.

---

## 5. The menu bar / tray panel

### 5.1 Interaction model

| | macOS | Windows |
|---|---|---|
| Left click on icon | Toggle the panel | Toggle the panel |
| Right click on icon | Native context menu (today's menu, cleaned up: Open YapStack, Start/Stop recording, Start from earlier ▸, Turn Rewind on / Pause Rewind, Quit) | Same native menu (the Windows convention) |
| Window | Pre-created hidden webview (label `tray-panel`), converted to a **key-capable, non-activating NSPanel**: level `PopUpMenu`, `can_join_all_spaces + full_screen_auxiliary + transient`, positioned 6 pt under the icon `rect`, clamped to the visible frame | Pre-created hidden webview, `decorations: false`, `alwaysOnTop`, `skipTaskbar`, anchored to the icon `rect` on whichever taskbar edge it sits, clamped to the monitor work area. Activates on click (no non-activating equivalent). |
| Opens | Instantly, with no open animation (a menu, not a sheet) | Same |
| Dismiss | Escape, click outside (panel resigns key), icon click, or any action that leaves the panel | Escape, blur, icon click, or any action that leaves the panel |
| Focus effect | YapStack never becomes the active app. The user's app stays frontmost. | YapStack becomes foreground while the panel is open. |

**Deterministic toggle.** The classic bug: clicking the icon while the panel is open first dismisses it (resign-key or blur), then the click handler sees "hidden" and reopens it. Guard at the source. Snapshot `panel_was_open` at the **start of the pointer gesture** (tray `Enter`, or the button-down `Click`) and decide on button-up from that snapshot, never from live visibility. That is a one-shot ref consumed by the same gesture. Don't use a timestamp window and don't rely on event ordering. This follows the repo's deterministic event suppression rule.

**Keyboard (when the panel is open):** ↑/↓ move the row cursor; Return = Copy; ⌘Return = Paste into previous app (macOS only); R = Record/Stop; Escape = close. Shortcut to open the panel from anywhere: a new registry entry in `lib/shortcuts.ts`, **unbound by default** (O12).

**Warm webview.** Like the overlays, the panel window is declared in `tauri.conf.json` and stays hidden, so opening it is a show, not a boot. Record the memory cost of one more webview in the gate. The owner decides if it's too much.

### 5.2 Contents (top to bottom; says each thing once)

1. **Header:** wordmark at left. Right: **Hide text** (eye) and **Open YapStack** (window icon).
2. **Status line**, from the presence payload only: a dot plus words (§3.1). Under `listening`, the second line is "Keeping the last 5 min · nothing saved", with a neutral dot. When speech recognition is setting up, a thin determinate progress bar replaces the second line.
3. **Attention line**, only for `needs_you`: one sentence plus one button ("Microphone blocked · Open Settings", "Speech recognition didn't load · Try again"). The words come from the Rust table; the panel doesn't invent its own.
4. **Primary controls** (one row):
   - Idle or listening: **Record** (primary). **Start from earlier ▾** (the Rewind split control: 30 s ago / 1 min / 2 min / 5 min / as far back as possible; it shows the available length, e.g. "Start from earlier · 4:12"). It starts a recording that keeps going, so the verb is "start", not "save". Disabled with the explanation "Turn on Rewind to keep recent audio" when the buffer is empty or off, plus a **Turn on Rewind** link.
   - Recording a session: **Stop** (primary), elapsed time in tabular figures, session title (truncated), and an "Open" link.
   - Dictating: no session controls. The line reads "Dictating · Esc to cancel", which mirrors the existing Escape-to-cancel contract (`docs/plans/dictation-escape-cancel.md`).
   - Saving: "Saving 'Standup'…" with no buttons.
5. **Latest dictation card**, shown when the newest dictation finished within the last 15 minutes. Contents: first two lines of the text, relative time, slot name. Actions **Copy** and, on macOS, **Paste** (Paste shows only when paste is available, §5.4). After an action, the time flips to "Copied" / "Pasted" for one state duration. Nothing else changes.
6. **Recent list**: up to 8 rows mixing recent dictations and sessions, newest first, de-duplicated against the card. Each row has a kind icon (lucide `Mic` / `AudioLines`), one line of text and the time. Click on a dictation row = Copy. Click on a session row = open it in the main window. Context: Copy, Paste (macOS), Open.
7. **Footer:** **Update ready · Restart** pill when an update has downloaded (§8). **Settings** opens main window → Settings. **Quit**, which confirms while recording or saving (O9).

Not in v1 (deferred, §13): search field, kind filter chips with counts, open notes, last-meeting card. A menu-bar-only app needs those; ours sits beside a full main window that already has ⌘K search.

### 5.3 Data flow (no second cache, no second schema patcher)

- The panel webview **does not import `lib/db.ts`**. The main window is the single source for panel content. (After SCHEMA1, `lib/db.ts` holds no DDL, but one DB context in the renderer is still the rule.)
- The **main window is the single source** for panel content, the same way overlays already get data from main via events (`useRecordingIndicator.ts`, `EVENTS.DICTATION_STATE`). On open, the panel emits `tray-panel:opened`. Main replies with a small, display-ready snapshot (latest card plus recent rows, text trimmed to two lines), projected from the store's already-loaded `dictationHistory` and session list. Main pushes a new snapshot on history edges while the panel is open. Snapshots carry no revision counter: a local event bus doesn't reorder, and a counter is added only if SH-S1 shows reordering (O-3).
- Presence comes straight from the Rust `shell-presence` event and getter (§3.2), not through main, with the `seq` rule.
- **Actions route to main over the existing tray event contract** (`tray:new-session`, `tray:new-session-all`, `tray:stop-session`) so there is one code path for starting and stopping sessions. Record from the panel **does not show the main window** (today's tray items call `show_main_window`). The recording runs in the background with the presence surfaces on (O5).
- If main hasn't finished booting, the panel shows "Starting…" and still renders presence.

### 5.4 Paste into the previous app

- **macOS:** the panel is non-activating, so the user's app stays the active app throughout. It loses *key* status to the panel, though, and a synthesized ⌘V goes to the key window. Order of operations in one Rust command: hide the panel on the main thread (key returns to the user's window), then reuse `clipboard_paste(text, auto_paste: true)`. Without Accessibility/Automation permission, the panel copies instead and shows one sentence: "Copied. To paste straight into apps, allow YapStack in Accessibility." The sentence links to the permission helper that [`desktop-ux-simplification.md`](./desktop-ux-simplification.md) §5.3 (UX8) builds; this plan adds no permission UI of its own. The button never fails silently.
- **Windows v1: Copy only (O-3, taken).** Restoring the previous foreground window after a tray click is known to be fragile, so the Paste control is **absent** on Windows, not disabled. That avoids a button that fails silently. Paste-to-previous-app on Windows is deferred (§13).
- When YapStack's own main window was frontmost, Paste targets it. That's acceptable, with no special case.
- Naming the target app in the button ("Paste into Slack") needs `NSWorkspace.frontmostApplication` / process-name lookups. Deferred.

### 5.5 Hide text

- One eye toggle in the panel header. On: every transcript or dictation string in the panel renders as neutral bars of the same length. Controls and status stay readable. The **insight overlay** respects the same flag, since it sits on screen during meetings that may be screen-shared.
- **Persisted** as one boolean in the settings store (a new top-level key, so no persist bump; q4 C18). A user who turns this on for screen sharing would be hurt by it silently resetting on restart, so it passes the PRINCIPLES "would the user miss it" test (O6).
- This is visual redaction, so it works on every OS deterministically. OS-level capture exclusion (`set_content_protected`) is a possible later layer, gated on spike SH-S3. It never replaces the redaction.

### 5.6 Mockups

macOS, idle with Rewind on (≈340 pt wide; hangs under the icon):

```
                                              ┌Y◦┐  ← menu bar
┌─────────────────────────────────────────────────┐
│ yapstack                              (◉)  [▢]  │  hide text · open app
│ ◦ Rewind on                                      │  neutral dot
│   Keeping the last 5 min · nothing saved yet     │
│                                                  │
│ [ ● Record ]   [ Start from earlier · 4:12 ▾ ]   │
│ ─────────────────────────────────────────────────│
│ LATEST DICTATION · Clean · 2 min ago             │
│ "Can you move the design review to Thursday      │
│  and loop in Priya on the token changes…"        │
│                              [ Copy ] [ Paste ⌘↩ ]│
│ ─────────────────────────────────────────────────│
│ 🎙 Sounds good, send it over                11:42 │
│ ≋  Weekly sync                    32 min · 10:00 │
│ 🎙 Remind me to file the expense report      9:15 │
│ 🎙 Draft: thanks for the intro, happy to…    9:02 │
│ ─────────────────────────────────────────────────│
│ [ Update ready · Restart ]     Settings    Quit  │
└─────────────────────────────────────────────────┘
```

Recording a session:

```
┌─────────────────────────────────────────────────┐
│ yapstack                              (◉)  [▢]  │
│ ● Recording  12:04          "Design review"  Open│  ← dot + time in the capture token (amber)
│                                                  │
│ [ ■ Stop ]                                       │
│ ─────────────────────────────────────────────────│
│ 🎙 Sounds good, send it over                11:42 │
│ …                                                │
└─────────────────────────────────────────────────┘
```

Needs you, with text hidden:

```
┌─────────────────────────────────────────────────┐
│ yapstack                              (⊘)  [▢]  │  eye struck through = text hidden
│ ! Microphone blocked                             │  destructive token
│   YapStack can't hear your microphone.           │
│   [ Open Microphone Settings ]                   │
│                                                  │
│ [ ● Record ] (disabled)                          │
│ ─────────────────────────────────────────────────│
│ LATEST DICTATION · 2 min ago                     │
│ ▇▇▇▇▇ ▇▇▇ ▇▇▇▇ ▇▇▇ ▇▇▇▇▇▇ ▇▇ ▇▇▇▇▇▇▇            │
│                              [ Copy ] [ Paste ⌘↩ ]│
│ 🎙 ▇▇▇▇▇ ▇▇▇▇ ▇▇▇▇ ▇▇▇▇                    11:42 │
└─────────────────────────────────────────────────┘
```

Windows, taskbar at the bottom (the panel rises from the icon and is clamped to the work area; the same contents, Copy only):

```
                         ┌──────────────────────────────────┐
                         │ yapstack                (◉) [▢]  │
                         │ ◦ Rewind on · last 5 min         │
                         │ [ ● Record ] [ Earlier · 4:12 ▾ ]│
                         │ …                                │
                         │ [ Copy ]                         │
                         └──────────────────────────────────┘
 ▭ ▭ ▭  taskbar ─────────────────────────────── ^ [Y◦] 🔊 11:58
```

(The glyphs in these sketches stand in for lucide icons. Implementation uses lucide only.)

---

## 6. Recording presence across surfaces

| Surface | Shows when | Rule |
|---|---|---|
| Menu bar / tray icon | Always | §4. The only surface that is always present. |
| Tray panel status line | Panel open | Words from the presence payload; the only place with full detail. |
| Dictation bubble | Dictation non-idle | Unchanged lifecycle and Escape contract. Restyled to tokens (§7). The capturing state uses the capture token. Working states (transcribing, processing) become neutral with a spinner, not blue and amber. Outcome states: success token for Pasted/Copied/Note created, neutral for No speech, destructive for Failed. The AI-failure state is the AI workstream's (AIP0). The bubble just renders it. |
| Floating recording indicator | Session recording **and** the main window is unfocused or hidden (today's rule, `useRecordingIndicator.ts`) | Keep it, rule unchanged. It is the reliable presence surface on Windows, where the tray icon is often in overflow. Recolour to the capture token. Pulse becomes the duty-cycled presence animation. Default on for both platforms in v1 (O8). |
| Sidebar beacon | Session recording or saving | **Hidden while the active session is the open view.** The transcript view already shows recording there. "Finalizing…" becomes "Saving…" in neutral. |
| Title-bar chip | Always (main window) | Replaces the raw dot. Payload words: "Ready", "Rewind on", "Recording 12:04", "Saving…", "Needs you". Rewind on is neutral; only Recording uses amber. Opens the plain status card (§8.1). |
| Insight overlay | Unchanged | Respects Hide text. |
| First-close notice | First time the main window is closed to the tray (both OSes) | One-time "YapStack is still running · Rewind is on" with **Pause Rewind** and **Quit** (when Rewind is off: "YapStack is still running in the menu bar / notification area"). Shown once; one no-bump boolean records it. Owned by SH5. Covers the Windows case where the tray icon hides in overflow while the mic stays open. **[copy]** |

**Global rules:**

- **Amber means capture is in progress** (O-4, taken). Recording and dictation dots, rings and the elapsed time use `--recording`. Rewind on is a quiet neutral state (muted ink), not amber. Red (`--destructive`) is for failures and destructive actions only. macOS draws its own orange mic dot while the mic is open (including Rewind); our own UI reserves amber for capture.
- **One pulse, duty-cycled.** One `presence-pulse` keyframe using `steps()` (a handful of frames per cycle), used by the bubble ring, the indicator and the beacon. It replaces `animate-ping` and `animate-pulse` on presence surfaces. `prefers-reduced-motion: reduce` makes it static.
- **Quit is guarded only while it can lose work.** ⌘Q, tray Quit and panel Quit go through `RunEvent::ExitRequested` → `prevent_exit` when a session is recording or saving, then show "Stop recording and quit?" (main window if visible, else a panel-hosted confirm). Otherwise quit is immediate (O9). Before SH5, verify what quitting mid-session does today. If it already finalizes safely, the confirm is a courtesy. If it doesn't, the confirm is a guard and the fix belongs to the session owner.
- **Degraded capture during a meeting** (silence, device loss) is reported through presence sub-details and the status card (O-1); the shell owns surfacing it, the capture-health work (roadmap C1) owns detecting it.

---

## 7. Design-token refresh

### 7.1 Status tokens (new, in `index.css`, light + dark, OKLch)

| Token (+ `-foreground`) | Use | Value direction |
|---|---|---|
| `--recording` | Capture in progress (recording or dictating): dots, rings, elapsed time, the recording icon on Windows. Never Rewind on. | The brand amber already in `--ring` / `--chart-1` (`oklch(0.68 0.15 65)` light, `0.78 0.14 65` dark), checked for 3:1 against the surface as a non-text indicator |
| `--success` | Brief outcomes only: Pasted, Copied, Saved | A quiet green, used sparingly |
| `--destructive` (exists) | Errors, failed states, needs-you badge, destructive hover | Unchanged |
| `--update` → alias of `--primary` | Update pill | An update never reads as an alarm |

Rewind on and Saving use the existing neutral muted tokens; they need no token of their own.

**No `--warning` and no `--info` in v1.** Every current amber/yellow/blue status in the shell maps to recording, success, destructive or neutral muted (e.g. "No speech" is a fact, not a warning). Adding a warning token that sits next to capture-amber would bring back the ambiguity this plan removes. If another workstream needs one later, it adds it with a hue clearly away from 65.

Each token also gets a `-surface` tint via `color-mix` in the `@theme` binding, so `bg-recording/10`-style tints stay token-driven.

### 7.2 Accent rule

- **One chromatic accent: amber.** It is used for capture in progress, the focus ring, the brand mark and search-match highlight, and for nothing else. Rewind on is not capture and never uses it.
- **`--primary` becomes monochrome ink in both themes** (O-4, taken): near-black in light (as today), near-white warm ink in dark, replacing the dark-mode amber (`index.css:97`). Primary buttons then have one personality across themes, and amber keeps its single meaning. Sidebar primary follows.
- Inline `rgba()` glows (`DictationBubble.tsx:12-68`, `RecordingIndicator.tsx:39`) go. A glow is `shadow-[0_0_12px_var(--recording)]`-style via a utility in `index.css`, or dropped.
- `border-white/[0.08]` on overlays becomes `border-border`.

### 7.3 Type scale floor

- **Floor: 11 px** (O-4, taken). Add `--text-2xs: 11px` (with line height) to `@theme`. Ban `text-[9px]` and `text-[10px]`. Today `components/` has about 190 uses of sub-12 px arbitrary sizes, 88 of them at 9–10 px.
- Ladder: 11 px = badges, kbd and tabular meta only. 12 px (`text-xs`) = secondary text and meta. 14 px (`text-sm`) = row text and body, including the tray panel rows. Headings are unchanged.
- Settings typography inside tabs belongs to the settings workstream. This plan sets the floor and the lint rule, and sweeps only shell surfaces.

### 7.4 Motion tokens

- `--duration-state: 200ms` and `--ease-state: cubic-bezier(0.32, 0.72, 0, 1)`. One duration for every state change on shell surfaces (bubble label/ring swaps, the card's "Copied" flip, chip text), replacing the bubble's `duration-300`.
- Panels and popovers **open instantly**. Existing view fades (`viewFadeIn` 150 ms) move to the token.
- `presence-pulse`: duty-cycled with `steps()`. It is the only looping animation on presence surfaces.
- `@media (prefers-reduced-motion: reduce)` disables `presence-pulse` and state transitions.

### 7.5 Enforcement

An ESLint rule (`no-restricted-syntax` over JSX `className` string and template literals) that flags:
- raw palette status classes: `(red|amber|emerald|green|blue|yellow|zinc)-\d{2,3}`
- `rgba(` / `#hex` in class strings
- `text-[9px]` / `text-[10px]`

It lands as **warn** in SH1 with an allow-list of the files not yet migrated, and **stays at warn** in this plan. About 95 raw-palette uses exist across `components/` and `hooks/` today. This plan migrates the shell ones. The rest move as their owners touch them. Flipping the rule to error is a deferred follow-up once the allow-list is empty (O-3, §13); a warning-to-error flip before the migration finishes would block unrelated PRs.

---

## 8. Window chrome

### 8.1 Title bar (`TitleBar.tsx`)

- Status dot + text → the **presence chip** (§6), in SH2. The chip opens the plain status card, which [`desktop-ux-simplification.md`](./desktop-ux-simplification.md) §8.1 owns (**UX2 is the single owner** of the popover-to-card change, the move of Metrics/Logs to Settings → Advanced → Diagnostics, and rendering the payload's words; it lands after SH2 so `TitleBar.tsx` changes once per PR, stacked). The card header shows the same status line and attention line as the tray panel, from the same presence value.
- Windows caption buttons: `hover:bg-red-500 hover:text-white` → `hover:bg-destructive hover:text-destructive-foreground`. Keep the 46×38 hit targets.
- Collapsed-sidebar creation icons follow the sidebar change below.
- Height stays 38 px. Traffic lights stay at `{12, 20}`.

### 8.2 Sidebar (`AppSidebar.tsx`)

- The three unlabeled 14 px icons (New session / Rewind / New note) become one **labeled split button**: `[● Record] [▾]`, where the menu holds "Start from 30 seconds ago … Start from as far back as possible" (with the available length) and "New note". When the Rewind buffer has audio, a quiet second line under the button reads "Rewind · 4:12 kept". The product's most distinctive capability gets words instead of a tooltip.
- The beacon follows §6.
- The Dictation tray section is unchanged, apart from tokens and the 11 px floor.

### 8.3 Update UX

- Sidebar pill (`UpdateBanner.tsx`) restyled to the `--update` (= primary) token, with an outline-quiet look, not emerald.
- Split **download** from **install**. The updater plugin's `Update` exposes `download()` and `install()` separately. Download in the background after the check. The pill then reads "Update ready · Restart".
- **While recording**, the action reads "Update after this recording". It queues an in-memory intent that runs `install()` when the session finishes saving. That replaces today's "Install Anyway" dialog. The intent is not persisted: if the app quits first, the next launch's check finds the update again.
- The same pill appears in the tray panel footer. That makes the panel the update surface for users who live in the menu bar.
- The "dismiss this version" behaviour stays as it is.

### 8.4 Window

- Set the main window `backgroundColor` to the theme background, so the first paint and the hide/show path don't flash white. Light/dark switching at runtime calls `set_background_color`.
- Dock icon / Accessory activation policy: unchanged in v1 (O14).

---

## 9. Windows parity summary

| Surface | macOS | Windows v1 | Gap / spike |
|---|---|---|---|
| Presence icon | 4 template glyphs | 4 coloured `.ico` with contrast edge (listening in ink, recording amber, needs-you red) | Taskbar theme detection deferred (gap 4) |
| Panel open/close | Non-activating key panel | Activating borderless always-on-top window | SH-S2 (anchoring and blur only) |
| Paste to previous app | Hide panel → existing ⌘V path | **Copy only**; Paste control absent | Deferred (§13) |
| Over full-screen apps | `full_screen_auxiliary` | Always-on-top over borderless full-screen. True exclusive full-screen is out of scope. | |
| Hide text | Redaction | Redaction | SH-S3 for capture exclusion (both) |
| Floating indicator | Default on | Default on (tray often in overflow) | |
| First close to tray | One-time notice | One-time notice | |
| Quit guard | `ExitRequested` | `ExitRequested` | |
| Caption buttons | Traffic lights | Custom buttons, no Snap Layouts flyout | O11 |

Windows code compiles only in CI (AGENTS "Keeping CI green"). Keep the `#[cfg(windows)]` paths small and the logic in shared pure functions (position math, toggle snapshot, menu model, presence derivation, words table), so the Mac test run covers them.

---

## 10. PR sequence

Each PR: one logical change, `pnpm check` green, Windows CI leg green, a changelog fragment (VEL2) for user-visible changes, `/frontend-design` loaded first for any UI. PRs on overlapping files stack on their parent branch (O-15). Tauri command additions are **ask-first** (AGENTS permission boundaries) and are listed per PR so the owner can approve them in one pass. IDs carry the `SH` prefix (spikes `SH-S1`–`SH-S3`) so they don't collide with Q4 IDs such as S1–S9 or the iOS screen ids.

| PR | Content | Ask-first items | Depends on |
|---|---|---|---|
| **SH-S1** (spike branch, not merged) | macOS key-capable non-activating panel from the tray `rect`: open, resign-key dismissal, gesture-snapshot toggle, hide-then-paste into TextEdit/Notes/Slack/VS Code/Chrome, behaviour over full-screen apps and Spaces, template flag after `set_icon`, memory cost of the extra webview, whether panel snapshots ever reorder | none | — |
| **SH-S2** (spike, CI-built canary) | Windows panel anchoring on bottom/top/left taskbars at 100/150% DPI, blur-dismiss with toggle snapshot. No paste work. Run in SH3's canary rather than as a separate gate. | none | — |
| **SH-S3** (optional, unscheduled) | `set_content_protected` against macOS 14/15/26 screen share (Zoom, Meet in Chrome, QuickTime) and Windows 11 Teams/Zoom | none | — |
| **SH1 Tokens** | Status tokens, monochrome primary, `--text-2xs`, motion tokens, `presence-pulse`, reduced-motion block, lint rule at warn + allow-list; migrate the bubble, indicator, beacon, update pill and title-bar dot to tokens | none | — |
| **SH2 Presence** | Rust `Presence` pure derivation + table tests; leased claims for renderer-owned inputs (dictation lifecycle, engine phase, session stop) with heartbeat renewal and generation checks; mic truth Rust-only; edge-driven recompute; `shell-presence` event with `seq` + getter (listen-then-get); the Rust words table carried in the payload; 4-state tray icons (mac template, Windows `.ico`) + tooltips; tray menu and tray strings as a pure model of presence (the only PR that edits those strings); left-click no longer opens the menu (`show_menu_on_left_click(false)`, inert until SH3); title-bar chip consumes presence | `get_shell_presence` and `claim_shell_presence` commands | SH1 |
| **SH3 Panel** | `tray-panel` window + capability entry; the macOS panel class; Windows window (anchoring per the SH-S2 canary); positioning; toggle snapshot; keyboard; contents §5.2 minus Paste and Hide text; main→panel snapshot; actions over the `tray:*` events; Record doesn't open main | `show_tray_panel` / `hide_tray_panel` (or extend the overlay allow-list); `tray-panel` window + capability entry | SH-S1, SH2 |
| **SH4 Paste + Hide text** | `paste_from_panel` (macOS: hide then paste; Windows: control absent, Copy only); Accessibility fallback sentence; Hide text toggle (one persisted boolean) applied to the panel and insight overlay | `paste_from_panel` | SH3 |
| **SH5 Presence polish** | Bubble state colour mapping; beacon hidden on the active session view; "Saving…"; `presence-pulse` everywhere; one-time first-close notice; quit guard via `ExitRequested` (after the mid-session quit audit) | none (copy rides the copy pass) | SH1, SH2 |
| **SH6 Chrome** | Sidebar Record split button + Rewind line; download/install split + "Update after this recording" + panel footer pill; window background colour | none | SH1–SH3 |
| **SH7 Floor sweep** | Remove 9/10 px across shell components (coordinate with the settings workstream for the tab files). The lint rule stays at warn. | none | SH1 |

SH5 and SH7 can run in parallel with SH3/SH4. Bug fixes keep moving alongside.

**Collisions with in-flight work.** Anything that adds `windows` crate features rebases after dependabot #179 (windows 0.62). SH3 and the website PR #182 both edit `tauri.conf.json`; changelog fragments (VEL2) remove the CHANGELOG collision. SH2 and UX2 both touch `TitleBar.tsx`: SH2 lands first and UX2 stacks on it.

---

## 11. Acceptance gates

Gates are owner-ratified once and then not relaxed. If one fails, report the honest state and yield.

**AG-1 Panel behaviour (macOS, SH-S1 → SH3):**
- Opening the panel never changes the frontmost app: `lsappinfo front` before and after, 20/20 trials across TextEdit, Slack, VS Code, Chrome and a full-screen Keynote.
- It shows over full-screen apps and on every Space.
- Icon click while open closes it and never reopens it: 20/20 (both OSes).
- Escape and outside click close it: 20/20.
- Open-to-painted time is measured and reported, with a target of one frame for a warm webview. Report the RSS delta of the extra webview.

**AG-2 Paste (macOS):**
- ⌘Return pastes the selected text into the previous app in TextEdit, Notes, Slack, VS Code and a Chrome textarea: 5/5 apps, 3 trials each.
- With Accessibility denied, it copies and shows the sentence: no error toast, no crash.
- Windows: the Paste control is absent; Copy works from the card and every row.

**AG-3 Presence truth:**
- A scripted matrix drives idle → Rewind on → dictation → session → stop → saving → idle, plus an unplugged mic (capture error), a denied permission (inferred from the capture error until UX8) and a speech recognition load failure.
- The icon, tooltip, panel line, title chip and beacon all agree at every step, because they render the same payload words.
- A dictation under 300 ms still produces a `recording` edge, asserted on emitted events in a test, not by eye.
- A claim that stops renewing expires and presence recomputes; a claim with a stale generation is ignored; a window that gets before an event discards the lower `seq`. All asserted in Rust tests.
- Presence derivation and words-table tests cover every precedence pair and every presence × sub-detail.

**AG-4 Tokens and type:**
- At the end of SH7, no 9/10 px remains in shell components, and the lint rule (at warn) reports nothing in the files this plan migrated.
- Status text tokens meet 4.5:1 on their surfaces in light and dark. `--recording` meets 3:1 as a non-text indicator. Ratios are computed and listed in the PR.
- Rewind on renders no amber on any surface (fixture test).
- Reduced Motion produces no looping animation on any presence surface.

**AG-5 Platform:** `pnpm check` green, all CI legs including `windows-latest` green, and owner UAT on a Mac build and the Windows canary installer (CI-built; the established Windows workflow), batched into one UAT session per wave.

---

## 12. Owner decisions

Taken decisions are marked "Taken (overturnable)" and can be overturned in PR review.

| # | Decision | Recommendation |
|---|---|---|
| O1 | Capture colour: amber (accent) or red | **Taken (overturnable), O-4.** Amber for capture in progress (recording or dictating). Rewind on is neutral. Red stays errors-only, because red reads as alarm in long recordings. |
| O2 | `--primary` in dark mode: keep amber, or monochrome ink in both themes | **Taken (overturnable), O-4.** Monochrome ink in both. Amber gets one meaning. |
| O3 | Does dictation flip the menu bar icon to recording? | **Taken (overturnable), O-5.** Yes. The icon reports the mic. |
| O4 | Left click = panel, right click = native menu, on both platforms | **Yes.** It's the Windows convention, and on macOS it keeps a fast native menu for power users. |
| O5 | Record from the panel or tray: open the main window, or record in the background | **Background.** Presence surfaces show it, and an "Open" link is one click away. |
| O6 | Hide text: persisted? scope? | **Persist one boolean.** It applies to the tray panel and the insight overlay. OS capture exclusion only after SH-S3. |
| O7 | Elapsed time as menu bar title text while recording (macOS) | **Off in v1.** It costs menu bar width and a per-second update. The time is in the panel and indicator. Revisit after UAT. |
| O8 | Floating recording indicator default | **On for both platforms in v1.** It is essential on Windows (tray overflow). Revisit a macOS default-off after UAT with the new icon. |
| O9 | Quit while recording: confirm dialog or hold-⌘Q | **Confirm only while recording or saving.** No friction otherwise, and it covers tray and panel Quit too, which hold-⌘Q wouldn't. |
| O10 | Type floor | **Taken (overturnable), O-4.** 11 px floor, 12 px meta, 14 px body/rows. |
| O11 | Windows caption: keep custom buttons (no Snap Layouts flyout), or adopt a third-party caption plugin or native decorations | **Keep custom in v1.** A new third-party dep is ask-first. Evaluate after the panel ships. |
| O12 | Global shortcut to open the panel | **Ship it unbound.** Users bind it in Shortcuts. |
| O13 | Shell copy: "Listening" → "Rewind on" / "Rewind paused", Rewind action "Start from earlier" | **Taken (overturnable), O-5.** Same decision as D-UX12 in `desktop-ux-simplification.md`. The words live in the Rust table (§3.3). |
| O14 | Accessory mode (no Dock icon when the main window is closed) | **Defer.** Keep the Dock icon in v1. Revisit once the panel proves itself as the primary surface. |

---

## 13. Deferred

- **Windows paste-to-previous-app** (remember the foreground window on tray hover, restore it, then Ctrl+V). Known to be fragile; Windows v1 is Copy only (O-3).
- **Panel snapshot revision counter.** Added only if SH-S1 shows snapshots reordering (O-3).
- **Lint rule at error.** Flip once the allow-list is empty, as its own small PR after the token migration finishes (O-3).
- **Floating transcript ticker** (a non-activating floating window listing recent items). Revisit as "pin the panel" once the panel ships.
- **Panel search, kind chips with counts, open notes, last-meeting card.** ⌘K covers search today.
- **Target app name on the Paste button** (needs `NSWorkspace` / process-name lookups).
- **Animated icon frames** (a two-frame 1 Hz `recording` variant, behind Reduce Motion).
- **OS-level capture exclusion**, pending SH-S3.
- **Windows taskbar-theme-aware icon sets** (registry read).
- **User-selectable accent**, a minimal theme format, decorative shadows, a serif display face. All are brand work beyond the token refresh.
- **Dock-less Accessory mode** (O14), a third-party caption plugin (O11).
- **Notifications** for presence. None in v1.
- **Owned by other workstreams, referenced only:** the Settings layout and Diagnostics' final home, the status copy proposals, the Mac permission helper, AI failure states in the bubble (AIP0), MCP, iOS.
