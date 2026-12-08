# Product

<!-- impeccable:product-schema 1 -->

## Platform

ios

## Users

Existing YapStack desktop users who want to capture meetings and thoughts wherever they are, privately, and find them later in their desktop library. Desktop users already know sessions, notes, dictation slots and AI cleanup.

## Product Purpose

The phone captures; the desktop works. v1 is a capture device:

- a meeting recorder for in-person meetings (mic only), transcribed on the phone after Stop;
- voice notes for quick thoughts;
- both land in the desktop library once the phone is paired (M2).

A dictation keyboard comes later, and only if spike G0.6 proves recording inside a keyboard.

Success: no recording is ever lost, and every recording either has a transcript or shows its saved audio with a way to retry.

## Positioning

Speech-to-text runs on the iPhone's Neural Engine (Parakeet TDT v3 via FluidAudio). It works offline with no word or minute caps, collects no tracking data, and lets users bring their own AI or use none. Recordings reach the desktop through the same end-to-end encrypted sync relay (M2).

## Operating Context

- A meeting recording may sit on a table for hours, often with the screen locked.
- A voice note starts one-handed, in motion, and lasts seconds.
- Entry points beyond Home (M1): the Action button, Control Center, the Lock Screen and Shortcuts, with a Live Activity whenever the mic is held.
- Meetings on iPhone record the mic only (mostly in-person meetings); iOS can't capture other apps' audio.

## Capabilities and Constraints

- **Audio first.** Every recording streams to disk before any transcription. A "recording interrupted" notification stays scheduled ahead while recording, so a killed app still tells the user.
- **No silent fallback.** A missing or failing speech engine keeps the audio and says so. The app never switches to Apple's recognizer or another provider on its own.
- **Recording log without words.** Diagnostics come from a per-recording timeline of plain phrases, never transcript text. Zero analytics.
- **Keyboard extension (later):** about 50–60 MB of memory, so no model loads inside it.
- **Undecided:** the AGPL-3.0 App Store question; a hosted sync relay.

## Brand Commitments

- Name: YapStack.
- Native iOS controls, SF Symbols and San Francisco, on the desktop's warm neutrals (generated from the desktop tokens).
- Amber (desktop `--primary` in dark mode, `oklch(0.78 0.14 65)`) marks capture in progress. The one exception, by owner ruling of 2026-12-08: it fills the keyboard's action return key (go, search, send, done, join, route and emergency call) where Apple's keyboard uses its blue, so the key is styled as YapStack's instead of grey. Red marks errors only. Primary actions are ink.
- Voice: plain, honest about limits, never cute.

## Evidence on Hand

- Desktop screenshots: `docs/screenshots/`.
- App icon: `apps/desktop/src-tauri/icons/icon.png`.
- No iOS testimonials, benchmarks or user research exist; don't invent them.

## Product Principles

1. Private by construction: audio stays on the device, and every network use is visible and chosen by the user.
2. Never lose words: every recording keeps its audio until it has a transcript, and offers a retry.
3. Honest about the platform: say what the phone can't do yet; don't hide or fake it.
4. Quiet by default: the recorder is calm because it may run for hours.
5. Same mental model as the desktop: meetings, notes and the library mean the same thing on both.

## Accessibility & Inclusion

Dynamic Type, VoiceOver labels on every control, Reduce Motion respected (the level meter changes brightness only), and 44 pt touch targets.

## Later

Android is an explicitly undecided later program. The shared Rust core (crypto, sync, schema) stays platform-neutral so a Kotlin app can use it.
