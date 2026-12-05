# YapStack on iPhone: product direction

Status: **revised draft for owner review** (2026-12-03; v1 scope widened 2026-12-04, see §11.1). Revised after five independent reviews; orchestrator decisions O-1 to O-16 are applied and marked overturnable in [the umbrella](./product-direction-2026-12.md) §7.
Inputs: an internal study of comparable dictation, meeting and developer tools (not committed), five reviews, and the code at `main` 80f6a6d.

This companion to `docs/plans/ios-mobile.md` (in the `ios-mobile` worktree) does not replace it. That plan covers the platform and the port: stack, crates, model delivery, G0 spikes and desktop prerequisites. This one covers what the iPhone app is for, how it behaves, and the build order. Where the two disagree, this document says so (§10).

---

## 1. What we learned from the study

1. **The phone's first job is capture, not the keyboard (O-2).** Meetings and voice notes recorded on the phone, transcribed on the phone, and landing in the desktop library are useful on day one and depend only on public, well-trodden APIs. The keyboard depends on platform behaviour we haven't verified.
2. **Recording inside a keyboard is unverified.** Some products are reported to record in a keyboard through `getUserMedia` in a hidden WKWebView, but Apple forum posts and public developer docs say keyboard extensions can't record, even with Full Access. We treat it as unproven until spike G0.6 shows it on our own build. The keyboard, the warm session and the keyboard route table all wait for G0.6.
3. **No speech model can run in or beside a keyboard.** Keyboard extensions have a small memory budget, and an extension-hosted speech worker is reported to be killed at its first prediction. We don't build one. We also never fall through silently to Apple's recognizer.
4. **Background Neural Engine work is restricted on iOS 27.** Apple's release notes name a Background Inference entitlement (`com.apple.developer.background-tasks.continued-processing.inference`), but it sits under *continued-processing background tasks* (user-initiated, with system progress UI). A meeting decoded while the app is backgrounded may not qualify. G0.5 tests that exact execution context, and the CPU path is measured alongside it. Whether the entitlement is request-gated is unverified.
5. **Reliability is the product.** The cheap, invisible ideas matter most:
   - every recording streams to a recovery file first;
   - a "recording interrupted" notification is kept scheduled ahead and pushed back on every save tick, so it fires if the app is killed;
   - a recording log in human phrases with no transcript words;
   - (for the keyboard, later) an insertion ledger so text never lands in the wrong field or twice.
6. **Rule-based polish makes the phone useful without AI.** The `yapstack-polish` crate ([`dictation-polish.md`](./dictation-polish.md)) runs on the phone, so voice notes come out clean with no provider. BYO AI is an upgrade, not a requirement.

## 2. Product shape for v1

**The phone captures; the desktop works.** The desktop is where meetings with system audio, Rewind, chat over transcripts, templates and AI live. The phone captures meetings and thoughts wherever you are, without losing any, and they appear in your desktop library.

| Job | iPhone v1 | Desktop |
|---|---|---|
| In-person meeting | **Headline.** Mic-only recorder; transcript written on the phone after you stop | Mic + system audio, live transcript |
| Quick thought / voice note | **Headline.** Action button, Control Center, Lock Screen | Hotkey to a new note |
| Into the desktop library | Pair with your computer through the relay you already use | Full library |
| Read, search, copy what you said | Library: notes and meetings | Full library |
| Dictate into any app | **Later, only if G0.6 passes** (keyboard) | Global hotkey, paste |
| Summaries, chat, templates | Not in v1 | Full |

**Not for v1:** the keyboard (until G0.6), chat over transcripts, Rewind, templates, AI tool actions, iPad layouts, Android.

**Scope change, 2026-12-04 (owner):** v1 now also includes dictation history, dictation slots with AI rewrites, AI chat over notes, notes editing, and, later in v1, sync with the desktop. Details and build order in §11.1.

**Promise on the first screen:** "Record anywhere. Transcribed on this iPhone, saved to your computer." [copy] Plain, outcome first.

**Pairing is part of the v1 story.** A capture device that can't reach the desktop library is half a product. Its prerequisites (§8, §13): snapshot bootstrap or relay compaction, the IO2 audio-format and IO3 config-sync rulings, and AGPL/App Store counsel before any external TestFlight.

## 3. Information architecture

**No tab bar.** The root is a `NavigationStack` with Home at the root:

- **Home** has two swipeable pages, **Meetings | Notes**, under a segmented switch. A page with a recording in progress is marked on its key.
- **Library** and **Settings** are glyph buttons in Home's header and are pushed.
- The **meeting recorder** is a full-screen cover.
- The **voice-note card** is an overlay in its own window, so it never blocks the recorder from presenting.
- While anything records, a **recording strip** sits above all content: `● Recording 0:42 · Open · Done`. "Listening" is not a user word on either platform (O-5).

### Screen list

| # | Screen | Presentation | Milestone |
|---|---|---|---|
| S1 | Home · Meetings | root page | M1 |
| S2 | Home · Notes | root page | M1 |
| S3 | Setup checklist | inline on Home until done; derived from real state | M1 |
| S4 | Voice-note card + "Saved" page | overlay window | M1 |
| S5 | Library (one search across notes and meetings) | push | M1 |
| S6 | Note detail (raw ↔ polished, copy, share, delete, retry) | push | M1 |
| S7 | Recovery card ("Audio saved, tap to transcribe") | inline card on Home | M1 |
| S8 | Meeting recorder | full-screen cover | M1 |
| S9 | Meeting detail (transcript, notes) | push | M1 |
| S10 | Settings (search at top, sections, one-line notes, an (i) sheet for depth) | push | M1 |
| S11 | Speech recognition ("How your words get here" card) | push from S10 | M1 |
| S12 | Recording log (no words) | push from S10 › Help | M1 |
| S13 | Your computer (pair, status, per-computer switches) | push from S10 | M2 |
| S14 | Keyboard (extension) | system | M3, only if G0.6 passes |

Screen ids S1–S14 name screens, not PRs.

### Sketches

S1 · Home, Meetings page (Start sits under the thumb):

```
┌─────────────────────────────────────┐
│ YapStack                   ⌕    ⚙   │
│ ┌──────────────┬──────────────┐     │
│ │  Meetings ●  │    Notes     │     │
│ └──────────────┴──────────────┘     │
│ Up to 6 hours per recording.        │  ← two honest lines; more behind (i)
│ Transcript written on this iPhone   │
│ after you stop.                (i)  │
│ ┌ Finish setup ───────────────────┐ │
│ │ ✓ Speech recognition ready       │ │
│ │ ○ Pair with your computer  Set up│ │
│ └──────────────────────────────────┘ │
│ ┌ Audio saved · 0:34 ─────────────┐ │  ← S7 recovery card, only when needed
│ │ Couldn't transcribe. Try again ›│ │
│ └──────────────────────────────────┘ │
│ Design review · Tue 14:00 · 48 min  │
│ 1:1 Sam · Mon · 31 min              │
│ [        ●  Start meeting         ] │
└─────────────────────────────────────┘
```

S8 · Meeting recorder (calm on purpose; it may sit on a table for hours):

```
┌░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░┐  ← screen edge is the level meter
░  Design review                      ░    (amber, Reduce Motion = brightness only)
░              48:12                  ░  ← the one big thing
░  Notes  ▾                           ░  ← optional typed notes (collapsed)
░   Cancel       ■ Stop       ❚❚ Pause░
└░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░┘
   Status line when relevant: "Interrupted by a call · Resume"
                              "Auto-saves in 9 min" (last 10 min of the 6 h cap)
```

S13 · Your computer (M2):

```
┌─────────────────────────────────────┐
│ ‹ Settings      Your computer       │
│ Synced with "Clayton's MacBook"     │
│ through sync.example.com            │
│ Up to date · 2 min ago              │
│ Send to my computers           [on] │
│ Download meeting audio     [Wi-Fi ▾]│
│ This iPhone's code   4F2A-91C0-…    │
│ Sign out of sync                    │
└─────────────────────────────────────┘
Not paired: "On your computer, open Settings › Sync › Add a phone,
             then scan the code."  [ Scan code ]
```

## 4. Keyboard (M3, only if G0.6 passes)

Nothing in this section is built until G0.6 shows in-keyboard recording working on our own build, within the keyboard's memory budget, through App Review.

### 4.1 Route table (decided per tap, first match wins, no cascade)

Each tap resolves to **one** route before recording starts. A failure on that route saves the audio and says what failed. It never retries on another recognizer (owner rule: surface errors, never auto-route).

| # | Condition | Route |
|---|---|---|
| 1 | No Full Access, or the App Group is unreachable | Plain keyboard; the mic shows "Allow Full Access to dictate" with Settings |
| 2 | The app is recording a meeting or note | Refuse: "Recording a meeting. Dictation is paused." One capture at a time |
| 3 | Warm session alive (heartbeat fresh) | Write the request to the App Group and post a Darwin hint; the app must acknowledge within a short probe, or the request is withdrawn |
| 4 | In-keyboard capture (proven by G0.6, opted in) | Capture in the keyboard; recognition in the app on its next run, or an explicit labelled choice (§4.3) |
| 5 | Otherwise | Open the app via `yapstack://dictate`; it arms a warm session; a one-time swipe-back coach |

### 4.2 Patterns to keep

- **App Group JSON is the state; Darwin notifications are only hints.** A ping carries no text; the receiver re-reads the request, its generation and its state. The key table (writer, reader, lifetime) lives in `apps/ios/STATE-MACHINES.md`.
- **Insertion decider and a persistent ledger.** Insert immediately only if this keyboard instance owns the request *and* the field is the same. Otherwise offer "Insert here". Stale results are never offered. A result is inserted at most once, across restarts.
- **Guarded undo.** Undo deletes only if the text before the caret still ends with what we inserted. Raw swaps polished text for raw under the same guard.
- **One insert path** for every route, pinned by a test.
- **Don't read the text proxy before the first host callback**, and batch trait reads; early reads can crash UIKit.
- **Recent dictations panel** (long-press the mark) for one-tap re-insert.
- **The start cue plays alongside opening the mic,** never before it.
- **No model or polish engine in the extension** beyond the `polish` feature build (C11).

### 4.3 Recognition for keyboard captures

Only as an **explicit, labelled user choice** in Settings › Keyboard:
- **(a)** Parakeet in a WebKit process (same model family; needs measurement);
- **(b)** "Use Apple's speech recognition in the keyboard", labelled on every result;
- **(c)** Record in the keyboard, transcribe next time YapStack opens.

Absent a choice, route 5 stands.

### 4.4 Avoid

- An XPC or ExtensionKit speech worker beside the keyboard.
- Any implicit recognizer cascade.
- Private APIs to return to the host app.
- Auto-inserting into a field that changed, or a stale result.
- Finish-when-quiet as a default (many dictations hold natural pauses).
- Swipe typing, autocorrect and tap-learning.

## 5. Recording engine, meetings and reliability

**One recording core for notes and meetings** (and later the warm session). It owns the audio session, the recovery file, the journal and the interruption policy.

- **Audio-first.** Every capture streams 16 kHz PCM to a recovery file; the first block is fsynced. Failed audio is kept 7 days with Retry. A take under 8 s with no speech is a mis-tap and is discarded; deliberate notes and meetings keep every sample. "No speech recognized. Audio was saved so you can retry." [copy]
- **Dead-man's-switch notification** (iOS only; the desktop defers it, `desktop-ux-simplification.md` §8.4). While recording, "Recording interrupted · Open YapStack to check for saved audio" stays scheduled ahead and is pushed back on each save tick. A clean stop withdraws it. Provisional authorization: no prompt, quiet delivery.
- **Live Activity whenever the mic is held.** Required by `AudioRecordingIntent`. States: "Recording 0:42", "Paused by a call · resumes by itself", "YapStack stopped" when stale. It never claims to record when it isn't. Times use self-updating `Text(date, style:)`. Recreate it before the 8 h limit.
- **Interruptions** (calls, Siri, alarms) pause and hold the recording; meetings show "Interrupted · Resume". A stall watchdog hands off to the interruption policy. When we stop a meeting ourselves, the saved meeting keeps the reason.
- **Recording journal without words.** A per-recording timeline in human phrases. JSONL in the App Group, capped, excluded from backup, shared only by the user from S12. This replaces analytics.
- **Meetings are capture-first.** Record continuously. In the foreground, decode rolling segments cut at quiet points, so the transcript is nearly done at stop. In the background, capture only, then catch up on stop or when foregrounded (G0.5 decides whether background decode is possible at all). Limits in user terms: a 6 h ceiling of captured audio, "Past 2 h, so speaker labels will be skipped" if diarization memory demands it, and "Free space fits ~2 h" when storage binds.
- **Warm-up.** Queue a warm-up decode when recording starts, read the compiled model ahead after idle, and prune stale CoreML compile caches. Share the pruning policy with desktop FluidAudio PR5.
- **One owner per async lifecycle,** each with a generation and a cancellation rule, written in `STATE-MACHINES.md` with the test that pins it.

## 6. Text pipeline and AI

- The **`yapstack-polish` crate** runs in the **app** through the UniFFI FFI crate's `full` build (C11). One deterministic pipeline on both platforms, shared golden vectors.
- **Voice notes** use a slot with the desktop's shape: style, AI (Off | Follow dictation default | a specific model), prompt. The default is Standard with AI Off, matching new desktop installs (O-12).
- **AI on the phone** (after M2). BYO keys in the Keychain (`ThisDeviceOnly`), plus Apple Foundation Models as an explicit provider. **If the AI rewrite fails** (PD2, taken): keep the *polished* text and show "AI rewrite failed · Retry AI". Never another provider's output.

## 7. System surfaces, in order

| Order | Surface | Why this position | Milestone |
|---|---|---|---|
| 1 | **Live Activity / Dynamic Island** (recording, Pause/Stop, honest states) | Required by `AudioRecordingIntent` | M1 |
| 2 | **App Intents**: Voice note, Start/Stop meeting | Everything below is built on them. One-sentence failures ("Unlock your iPhone, then press again") | M1 |
| 3 | **Controls**: Action button, Control Center, Lock Screen, with stateful idempotent On/Off | The bounce-free entry | M1 |
| 4 | **Home Screen / StandBy widget** (Voice note; last note) | Cheap once intents exist | M2 |
| 5 | **Focus filter** "Meeting controls" | One-tap Do Not Disturb meeting | M2 |
| 6 | **Apple Watch**: start/stop/mark the phone recorder; Watch-first saves with a versioned envelope and a phone receipt | Thin; needs the intents | M4 |
| — | Keyboard and warm-session intents (Dictate and copy, Get last dictation) | Only with the keyboard | M3 |
| — | iMessage extension, CarPlay | Delight, not need | Deferred |

## 8. Pairing and sync with the desktop

**Use our relay. Don't add a transport.** We already run a blind E2E relay that every desktop sync user is on. A direct phone↔computer transport would double the trust surface and fork the data model. A partial peer doesn't fit the wire format, so **the phone is a full sync peer**.

What the phone adds, in order:

1. **QR prefill (no crypto change).** Desktop Settings › Sync › **Add a phone** shows a QR code with the server URL, the email, the current roster security code and the `salt_enc` hash. The phone scans it (the scanner lives only inside S13), the user types the password (password-only auth is unchanged), and the phone verifies the served salt against the QR's hash, which **closes the first-device salt TOFU residual (SYNC_SPEC §5.3) for phones**. Approval is the existing ceremony.
2. **QR-bound approval (proposal; needs a CRYPTO_SPEC amendment and ADR 0015+).** The QR also carries a one-use secret the relay never sees; the phone sends an HMAC over its device key and roster counter, and the desktop that minted the secret can approve with one confirmation. The manual code compare stays as the fallback; it is a tested correctness ceremony and must not be removed.
3. **Phone-friendly audio lane.** The phone uploads its own audio and fetches library audio only on demand (SYNC_SPEC §7.4), with "Download meeting audio: Never / Wi-Fi / Always" and an evicting cache.
4. **Bootstrap without replaying history.** Snapshot bootstrap (SYNC_SPEC §15.F) or relay compaction is a **prerequisite of M2**.
5. **Config across devices.** Settings don't sync (SYNC_SPEC §15.H). Slots and personal words follow the user as **CRR-tracked rows** under ADR 0006 (IO3). Model references in those rows are portable (ADR 0012, O-7): each device resolves provider kind + account label to its own provider. AI keys never sync.
6. **Per-computer switches:** "Send to my computers", last synced, "Sync now"; "Forget this computer" maps to roster removal.

Phone meetings appear on the desktop as completed sessions when they sync. Following a phone meeting live from the desktop waits for live decode (after IO1).

## 9. Design language alignment

| Decision | iOS | Desktop |
|---|---|---|
| Palette | Desktop warm neutrals, translated to an asset catalog from **one token source** (generated, or hand-mirrored with a diff test). No hex in views | SH1 status tokens |
| Accent | Amber marks **capture in progress** only: the meter, ring, meeting edge and Live Activity. Red is for errors only (O-4) | Same rule (shell O1/O-4) |
| Light mode | Warm paper with near-black ink; amber stays the capture colour in both themes | Primary is ink in both themes |
| Type | SF Pro with Dynamic Type; nothing below 12 pt | 11 px floor, 12 px meta, 14 px body |
| Motion | One state-change duration, 0.2 s; springs only for the note card and page swipe; Reduce Motion gives static rings and brightness-only meters | Same constant |
| Shape | Native iOS 26 materials and controls; Apple-faithful keys if the keyboard ships | — |
| Copy | Plain verbs, outcome first; status copy from **one unit-tested table** so Home, the checklist and the island can't contradict each other | Same rule (presence words in Rust, O-11) |
| Settings | Search at the top with hand-written synonyms; one-line notes with an (i) sheet; an Advanced fold per section | `desktop-ux-simplification.md` §3, §9 |
| Speech UI | No picker. A "How your words get here" card from the real transform order (You speak → Speech recognition → Polish → AI rewrite, if on → Your library). The model name appears only in a details row (O-6). Download size and host shown before downloading | Same rule |
| Privacy | "On this iPhone" / "Sent to <provider>" badges and one "What leaves this iPhone" sheet (C7) | Same pattern |

## 10. The owner decisions in `ios-mobile.md`

| # | Decision | Status | Position |
|---|---|---|---|
| 1 | AGPL-3.0 on the App Store | **Remaining (owner, counsel)** | Counsel before any external TestFlight or App Store build. Internal development can start now. Dual-licensing the iOS target is the cleanest option if all contributors agree. Doesn't block desktop work |
| 2 | Re-rule "mobile keyboards out of scope" | **Taken (overturnable), O-2** | Out of v1. The keyboard comes back only if G0.6 proves in-keyboard recording |
| 3 | Hosted relay (B1) | **Remaining (owner, business)** | Pairing uses whatever relay the desktop already uses, so M2 isn't blocked on B1. B1 limits sync to self-hosters on every platform |
| 4 | Return-to-app | Taken (overturnable) | Public APIs only; no private APIs. Relevant only with the keyboard (M3) |
| 5 | Live Activity | Taken (overturnable) | **Mandatory** whenever the mic is held. Warm-session length (default 10 min) is decided with the keyboard |
| 6 | iOS minimum | Taken (overturnable) | **iOS 26.** Test on iOS 27 for background behaviour (G0.5) |
| 7 | Watch in v1 | Taken (overturnable) | **Later (M4)**, thin, with an idempotent envelope and a phone receipt |
| 8 | Analytics on iOS | Taken (overturnable) | **Zero analytics** in the app (and the keyboard, if it ships). Diagnostics come from the words-free journal |

## 11. Newer decisions

| # | Decision | Status | Position |
|---|---|---|---|
| IO1 | Meetings transcript timing | Taken (overturnable) | Capture-first: rolling decode in the foreground, catch-up after stop. Live transcript while locked waits for G0.2/G0.5 |
| IO2 | Phone audio format | **Remaining, before M2** | Recommend AAC (`.m4a`) parts on the phone; the desktop must then play and export AAC on macOS and Windows WebView2. Alternative: ship an MP3 encoder |
| IO3 | Dictation config sync | **Remaining, before M2** | Recommend slots and personal words as CRR rows with portable model references, not a revived settings sync |
| IO4 | QR-bound approval | **Remaining, before M2** | Recommend accepting the crypto amendment (§8.2), with the manual compare kept |
| IO5 | Background Inference entitlement | Taken (overturnable) | Request it now. If refused or it doesn't cover our context, background decode runs on CPU, labelled truthfully, or waits for foreground. G0.5 measures |
| IO6 | iPhone model artifact | Taken (overturnable) | Chosen only by G0.1 at the AE-G1 bar from licence-checked Parakeet-v3 candidates (desktop `Encoder_v2` int8, fp16, a smaller derivative). One model per platform, no picker |

### 11.1 Scope change, 2026-12-04 (owner)

The owner tested the M1 app and keyboard on a device and widened v1. Where this subsection disagrees with §1–§4 or §13, this subsection wins.

**Spike results that changed the plan:**

- **G0.6 passed.** `getUserMedia` in an offscreen WKWebView records the real microphone inside the keyboard extension with no prompt (first audio in 0.6–0.9 s, keyboard about 23 MB). Native `AVAudioEngine` in the extension still fails. §1.2 is superseded.
- **G0.7 passed.** Apple's `SpeechAnalyzer` with `DictationTranscriber` recognises inside the keyboard with no prompt. `SFSpeechRecognizer` crashes the extension with a privacy violation, so it is not used. §1.3 is superseded for the keyboard only.

**Engine choice (kept simple):**

- The keyboard records in the keyboard and recognises with Apple's on-device engine. This is an explicit, labelled choice, not a silent fallback.
- When the app's warm session is alive, the keyboard hands audio to it, and the app's Parakeet model (on the Neural Engine) does the work.
- The app keeps Parakeet for meetings and notes. A smaller iPhone model is measured on device before TestFlight (IO6).
- App Review and future-iOS risk of WebKit capture in a keyboard is called out, and a TestFlight probe runs before external testing.

**Added to v1 (parity with the desktop):**

| Area | v1 on iPhone |
|---|---|
| Dictation history | Every dictation is kept and searchable, with copy and re-run |
| Slots | The desktop's dictation slots and defaults, including AI rewrite slots (engineering, clean-in-focus and others). AI slots call the user's provider, including from the keyboard when the app isn't running |
| AI providers | Settings to connect the user's own provider; errors are shown, never routed around |
| Notes | Editable notes with export, not read-only |
| AI chat | Chat over notes and meetings |
| Sync | Settings for pairing and sync with the desktop (§8) |
| Design | Lists and settings follow the desktop's layout and tokens |

§2's "Not for v1" row is revised: the keyboard and chat over transcripts are now in v1. Rewind, templates, AI tool actions, iPad and Android stay out.

**Build order:** P1 library list, P2 settings shell, in-keyboard dictation, then P3 library on the shared database, P4 dictation history and slot styles, P5 AI providers and per-slot AI, P6 notes editor and export, P7 AI chat, P8 sync.

## 12. G0 spikes

| Spike | Gate for | What it proves |
|---|---|---|
| **G0.1** Encoder on iPhone (A15/A16/A17+) | M1 | Candidates incl. fp16, a smaller derivative and the CPU-only path; cold compile and readahead timings. Bar: AE-G1 (WER ≤ int8 + 1.0 pt, empty/truncated no worse, zero bad timestamps) |
| **G0.2** Endurance | M1 | 2 h of capture-only meeting audio on an A15, screen locked: no lost samples, the kill-test fires the dead-man notice, battery/hour recorded |
| **G0.4** Polish FFI build (C11) | M1 | Until an iOS target is committed: a standalone `cargo build --target aarch64-apple-ios` of the FFI crate's `polish` and `full` features plus a Swift test package running the golden vectors. cr-sqlite for iOS moves to the M2 gate |
| **G0.5** Background decode on iOS 27 | M1 (meetings) | Decode while the app is backgrounded in the exact context we use (audio session, not a continued-processing task): ANE with the entitlement versus CPU versus not allowed. Stop-to-text p50/p95 |
| **G0.3** Keyboard round trip | M3 | Warm session held by the Live Activity, Darwin hint + ack, bounce-and-return time, insertion-decider field-switch cases, App Review/TestFlight probe |
| **G0.6** In-keyboard capture | M3 (whether the keyboard exists at all) | WebKit `getUserMedia` capture inside the keyboard on our build: does it record at all, memory peak, jetsam rate on 4 GB and 6 GB iPhones, time to first audio, App Review outcome | **Status 2026-12-04: passed on our build** (owner's iPhone, iPhone19,2, iOS 27.2.1): `getUserMedia` in an offscreen 2×2 WKWebView (alpha 0.01, `https://localhost` base URL, WKUIDelegate grants capture) records the real microphone; first audio 0.5–0.9 s after the tap; keyboard footprint 20–24 MB. Native AVAudioEngine in the extension fails. Jetsam on 4 GB/6 GB phones and the App Review outcome are still open |
| **G0.7** Recognition inside the keyboard | M3 (in-keyboard route) | Whether an on-device recognizer runs in the keyboard, fed by the G0.6 capture. **Status 2026-12-04: passed** (same phone): SpeechAnalyzer + DictationTranscriber (`[.shortForm]`, `[.punctuation]`, `[.volatileResults, .frequentFinalization]`, en_US asset already installed) needs no speech authorization (status stays notDetermined); first words ~0.9 s after speech starts, final text ~1.1 s after speech ends, near-perfect transcript. SFSpeechRecognizer crashes the extension (TCC privacy violation) and is never used. Productized in `feat/ios-keyboard-own-speech` as route 2 of the owner's simplified table (warm session → in keyboard → open app) |

## 13. Milestones

**M0: Spikes.** G0.1, G0.2, G0.4 and G0.5 pass before M1. Request the Background Inference entitlement on day one.

**M1: Capture** (local only):
- shell: S1–S12;
- state-derived onboarding: speech download with real size and host, mic, "Record a few words";
- the recording core with the recovery store, journal and dead-man notices;
- voice notes and the capture-first meeting recorder;
- polish via the FFI crate's `full` build;
- the Live Activity, App Intents and Controls;
- Library search (one engine tuned for ASR text).

**M2: Pair with your computer.** Prerequisites: snapshot bootstrap or compaction, the IO2/IO3/IO4 rulings, and AGPL counsel before any external TestFlight. Then the UniFFI sync client, QR prefill pairing, the approval ceremony, the phone audio lane, S13, widgets and the Focus filter. Optional BYO AI with surfaced failures.

**M3: Keyboard, only if G0.6 passes.** G0.3; the route table, insertion decider and ledger, Undo/Raw, the recent panel, the warm session and its intents; the keyboard links the FFI crate's `polish` build only.

**M4: Reach.** Watch; summaries with BYO AI or Foundation Models (explicit choice); diarization behind a measured memory gate; Shortcuts depth.

## 14. Acceptance gates (ratified by the owner, never relaxed to pass)

**M1**
- **No lost audio:** in a 200-recording owner soak (notes and meetings), every non-cancelled recording is transcribed or shows up as recoverable audio. Zero silent losses.
- **Kill test:** force-quit during a recording delivers the interrupted notice within 60 s, and the audio is recoverable.
- **Model quality:** the iOS artifact passes AE-G1 on the desktop corpus.
- **Meeting completion:** the transcript of a 60 min meeting is complete within 2 min of Stop (foreground, A17).
- **Endurance:** a 2 h locked-screen meeting on A15 loses no audio and keeps a correct journal; a call interruption resumes.
- **Privacy:** an accurate "Data Not Collected" label; zero analytics calls (proxy capture).

**M2**
- The phone joins an existing account, is approved, and reaches "Up to date" on a library of the owner's size without replaying full history.
- The relay sees nothing new beyond SYNC_SPEC §1.3.
- No audio downloads without the user's switch.
- A phone meeting plays on the desktop (IO2).
- **No AI fallback:** an AI failure never contacts another provider. Automated test.

**M3** (if it exists)
- No wrong-field inserts and no double inserts after a keyboard restart (scripted suite).
- The extension peaks ≤ 30 MB through a dictation (iPhone 13).
- Warm session, 10 s clip: stop-to-text p50 ≤ 1.0 s, p95 ≤ 2.0 s on A17.
- Zero network calls from the keyboard.

## 15. Deferred (and why)

*2026-12-04: the keyboard, chat over transcripts (as AI chat over notes) and notes editing moved into v1 (§11.1). The items below that remain deferred are unchanged.*

- **The keyboard and warm session** until G0.6 passes (O-2).
- **Recognition inside the keyboard by default.** Never silent; only an explicit labelled choice.
- **Autocorrect, swipe typing, adaptive tap targets, the spacebar trackpad.** Large keyboard-engine work, not our differentiator.
- **Unsure-word underlines and restyle-in-place.** Need token confidence and polish in the keyboard.
- **Word-count delight, the iMessage extension, CarPlay.** After reliability.
- **A direct phone↔computer transport (LAN or peer-to-peer), clipboard clips.** Need a separate argument against the one-transport rule.
- **Chat over transcripts, AI tool actions, templates, Rewind on the phone.** Desktop jobs.
- **iPad layouts, Android.** The Rust core stays platform-neutral.
- **Live follow-along of phone meetings on the desktop.** Needs live decode during capture.
