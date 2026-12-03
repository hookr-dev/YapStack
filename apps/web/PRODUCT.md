# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Stack

Astro (static output) + Tailwind v4, small JS islands for motion. Deployed to Cloudflare Workers (static assets) with wrangler from a path-filtered GitHub Action. Lives at `apps/web` in the pnpm monorepo (`@yapstack/web`). Confirmed by the owner 2026-11-06.

## Users

Primary: privacy-first professionals who spend much of the day in calls (Zoom, Google Meet, Microsoft Teams, Slack huddles) and want searchable notes without a bot joining or audio going to a vendor cloud. Secondary audiences: people who want offline voice typing in any app, and developers and power users who care about open source, local LLMs, and self-hosted sync.

## Product Purpose

YapStack is a free, open-source (AGPL-3.0-only) desktop app for macOS and Windows. It records mic and system audio, transcribes on-device (NVIDIA Parakeet TDT v3, English plus 24 European languages), keeps audio, transcript, and rich-text notes together on the user's disk, and also works as system-wide voice dictation. The website exists to get the right visitor to download it from GitHub Releases, and to rank for each feature's search intent.

## Positioning

The private meeting memory you own: on-device capture with no meeting bot, Rewind to keep audio from before you pressed record, AI answers cited to the transcript moment, any AI provider or a fully local model (or none), and optional end-to-end-encrypted sync through a relay you host yourself. Free, with no feature paywall, and auditable source.

## Operating Context

Visitors arrive from search (competitor alternatives, offline transcription, voice dictation for Mac/Windows, local LLM meeting notes) or from GitHub. They evaluate on privacy facts, platform support, and whether it actually works. The call to action is a download (macOS `.dmg`, Windows `-setup.exe`) from GitHub Releases.

## Capabilities and Constraints

Product facts come from README.md, CHANGELOG.md, `docs/`, and the code on `main`. Release posture (owner decision 2026-11-06): the site describes `main` as the next release and goes live with that release (the latest public release is v1.0.0-alpha.13, macOS and Windows). Plumbed-but-disabled features (speaker diarization) and planned roadmap items are never presented as shipped. YapStack is in alpha, and the site says so honestly near download.

Known exact facts that copy tends to get wrong: dictation pastes through the clipboard (it replaces what you had copied); closing the window hides it to the tray; "You"/"Other" labels come from mic vs system audio, not speaker identification; analytics are anonymous and can be turned off in Settings → General.

## Brand Commitments

- Name: YapStack. Logo: `apps/desktop/src/assets/icon.svg` (stacked bars over a Y), app icon `apps/desktop/src-tauri/icons/icon.png`. Marks governed by TRADEMARK.md.
- The site matches the desktop app's look: its OKLch warm-neutral surfaces with an amber primary (`apps/desktop/src/index.css`), with a modern technical aesthetic. Dark-first with a light toggle (owner-confirmed).
- Owner-requested motion: a grid or mouse-reactive animated background, parallax, real animation, SVG recreations of app UI where screenshots fall short.
- Voice: plain, factual, specific (see README). No hype words, no invented claims.

## Evidence on Hand

- Real screenshots, light and dark: `docs/screenshots/{session,ai-chat,dictation,rewind,search}-{light,dark}.webp` (fictional demo workspace, Q3 roadmap scenario from `scripts/demo/seed_demo.py`).
- Privacy facts: README "What leaves your machine" and the sync relay table; CRYPTO_SPEC.md.
- Open-source promise: LICENSING.md.
- Absent, never fabricate: testimonials, customer logos, download counts, benchmarks beyond those documented in CHANGELOG/ADRs, pricing (there is none; it's free).

## Product Principles

1. Prove with the product: real UI and accurate facts beat adjectives.
2. Privacy claims are exact. Say what does leave the machine, too.
3. Optional means optional: AI, sync, and analytics are opt-in or off-able, and the copy says which.
4. Honest status: alpha, unreleased, and planned are labeled.

## Accessibility & Inclusion

WCAG 2.2 AA contrast in both themes; all motion respects `prefers-reduced-motion`; content stays visible and readable without JavaScript.
