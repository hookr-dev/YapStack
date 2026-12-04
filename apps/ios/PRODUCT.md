# Product

<!-- impeccable:product-schema 1 -->

## Platform

ios

## Users

Existing YapStack desktop users who want the same private dictation and meeting capture on their iPhone. On the phone they dictate messages, email and notes, and prompt AI apps. Desktop users already know dictation slots, AI cleanup and dictation history.

## Product Purpose

The YapStack iOS app brings on-device transcription to the iPhone through two surfaces:

- a dictation keyboard that inserts transcribed, optionally AI-cleaned text into any app;
- a Granola-style meeting recorder with a live transcript, notes and summaries.

Success: dictating from the keyboard feels as quick and trustworthy as on the desktop, and audio never leaves the phone.

## Positioning

Speech-to-text runs on the iPhone's Neural Engine (Parakeet TDT v3 via FluidAudio). It works offline with no word or minute caps, collects no tracking data, and lets users bring their own AI or use none. Sync with the desktop is end-to-end encrypted (planned for v1.1). Cloud dictation keyboards can't truthfully claim this.

## Operating Context

- The keyboard sits inside other apps, mid-conversation, often one-handed and in motion.
- iOS keyboard extensions can't use the microphone. Dictation opens the YapStack app to record, and the user swipes back to their app. A warm session (the mic stays open for a short, visible time) lets later dictations skip the bounce.
- Bounce-free entry points: the Action button, Control Center, the Lock Screen and Shortcuts.
- Meetings on iPhone record the mic only (mostly in-person meetings); iOS can't capture other apps' audio.

## Capabilities and Constraints

- **Keyboard extension:** about 50–60 MB of memory, so no model loads inside it. It needs Allow Full Access to read results from the App Group, and must still work as a plain keyboard without it. It must show the system globe key when iOS asks for one.
- **Dictation slots:** each slot is a prompt plus an optional AI Profile; there is no separate tone setting. Planned mobile defaults: Raw, Clean, Casual, Email, Engineer.
- **AI failures are always surfaced.** If cleanup fails, show the reason and offer to insert the raw transcript; never silently fall back to raw text or another provider.
- **Undo and Raw:** after inserting, the user can undo, or swap the cleaned text for the raw transcript.
- **History:** dictation history keeps both the raw and the cleaned text.
- **Undecided:**
  - the warm-session default length;
  - the iOS minimum version (26 proposed);
  - the AGPL-3.0 App Store question;
  - a hosted sync relay.

## Brand Commitments

- Name: YapStack.
- The keyboard feels native: system keyboard materials, SF Symbols and San Francisco. YapStack's warm amber accent (desktop `--primary` in dark mode, `oklch(0.78 0.14 65)`) marks only the dictation affordances.
- Voice: plain, honest about limits (e.g. the swipe back), never cute.

## Evidence on Hand

- Desktop screenshots: `docs/screenshots/`.
- App icon: `apps/desktop/src-tauri/icons/icon.png`.
- No iOS testimonials, benchmarks or user research exist; don't invent them.

## Product Principles

1. Private by construction: audio stays on the device, and every network use is visible and chosen by the user.
2. Never lose words: failed dictations keep their audio and offer a retry.
3. Honest about the platform: explain the swipe back once and plainly; don't hide or fake it.
4. Quiet by default: the keyboard shows only what this moment needs.
5. Same mental model as the desktop: slots, history and AI profiles mean the same thing on both.

## Accessibility & Inclusion

Dynamic Type where the keyboard height allows, VoiceOver labels on every control, Reduce Motion respected (the waveform has a static fallback), and 44 pt touch targets.

## Later

Android is an explicitly undecided later program. The shared Rust core (crypto, sync, schema) stays platform-neutral so a Kotlin app can use it.
