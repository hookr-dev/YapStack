---
name: YapStack
description: Meeting notes and dictation that run on your own machine; the site is the desktop app's own world, lit only where the product acts.
colors:
  charcoal-ground: "oklch(0.16 0.003 60)"
  charcoal-raised: "oklch(0.185 0.003 60)"
  charcoal-card: "oklch(0.2 0.003 60)"
  charcoal-sidebar: "oklch(0.18 0.003 60)"
  charcoal-muted: "oklch(0.24 0.003 60)"
  charcoal-accent: "oklch(0.26 0.004 60)"
  code-ground: "oklch(0.19 0.003 60)"
  bone-ink: "oklch(0.96 0.003 60)"
  ash-ink: "oklch(0.68 0.004 60)"
  faint-ink: "oklch(0.56 0.005 60)"
  hairline: "oklch(0.34 0.005 60 / 55%)"
  border: "oklch(0.3 0.004 60 / 60%)"
  grid-line: "oklch(0.96 0.003 60 / 5.5%)"
  live-amber: "oklch(0.78 0.14 65)"
  live-amber-ink: "oklch(0.82 0.13 70)"
  live-amber-soft: "oklch(0.78 0.14 65 / 13%)"
  on-amber: "oklch(0.18 0.003 60)"
  destructive: "oklch(0.704 0.191 22.216)"
  light-ground: "oklch(0.97 0.008 65)"
  light-card: "oklch(0.985 0.006 65)"
  light-ink: "oklch(0.22 0.01 65)"
  light-ash-ink: "oklch(0.47 0.012 65)"
  light-hairline: "oklch(0.85 0.012 65)"
  light-live-amber: "oklch(0.74 0.15 66)"
  light-live-amber-ink: "oklch(0.47 0.12 58)"
typography:
  display:
    fontFamily: "Bricolage Grotesque Variable, Geist Variable, ui-sans-serif, system-ui, sans-serif"
    fontSize: "clamp(2.6rem, 1.2rem + 3.7vw, 4.75rem)"
    fontWeight: 660
    lineHeight: 0.98
    letterSpacing: "-0.03em"
  headline:
    fontFamily: "Bricolage Grotesque Variable, Geist Variable, ui-sans-serif, system-ui, sans-serif"
    fontSize: "clamp(2.25rem, 1.5rem + 2.9vw, 4rem)"
    fontWeight: 620
    lineHeight: 1.02
    letterSpacing: "-0.034em"
  title:
    fontFamily: "Bricolage Grotesque Variable, Geist Variable, ui-sans-serif, system-ui, sans-serif"
    fontSize: "clamp(1.75rem, 1.3rem + 1.1vw, 2.4rem)"
    fontWeight: 630
    lineHeight: 1.06
    letterSpacing: "-0.03em"
  lede:
    fontFamily: "Geist Variable, ui-sans-serif, system-ui, sans-serif"
    fontSize: "clamp(1.08rem, 1rem + 0.35vw, 1.3rem)"
    fontWeight: 400
    lineHeight: 1.55
  body:
    fontFamily: "Geist Variable, ui-sans-serif, system-ui, sans-serif"
    fontSize: "1rem"
    fontWeight: 400
    lineHeight: 1.6
    fontFeature: "\"ss01\" on"
  prose:
    fontFamily: "Geist Variable, ui-sans-serif, system-ui, sans-serif"
    fontSize: "1.0625rem"
    fontWeight: 400
    lineHeight: 1.72
  label:
    fontFamily: "Geist Variable, ui-sans-serif, system-ui, sans-serif"
    fontSize: "0.86rem"
    fontWeight: 600
    lineHeight: 1.4
  mono:
    fontFamily: "Geist Mono Variable, ui-monospace, SF Mono, Menlo, monospace"
    fontSize: "0.86em"
    fontWeight: 500
    lineHeight: 1.65
    fontFeature: "\"tnum\" on"
rounded:
  sm: "6px"
  md: "8px"
  lg: "10px"
  window: "12px"
  control: "0.7rem"
  surface: "1rem"
  pill: "999px"
spacing:
  gutter-sm: "1rem"
  gutter-md: "1.5rem"
  gutter-lg: "2rem"
  container: "76rem"
  stage: "92rem"
  grid-cell: "48px"
  row-y: "1.25rem"
  section-y: "clamp(5.5rem, 3rem + 7vw, 9rem)"
components:
  button-primary:
    backgroundColor: "{colors.live-amber}"
    textColor: "{colors.on-amber}"
    rounded: "{rounded.control}"
    padding: "0 1.15rem"
    height: "2.75rem"
  button-primary-lg:
    backgroundColor: "{colors.live-amber}"
    textColor: "{colors.on-amber}"
    rounded: "{rounded.control}"
    padding: "0 1.5rem"
    height: "3.25rem"
  button-secondary:
    backgroundColor: "{colors.charcoal-card}"
    textColor: "{colors.bone-ink}"
    rounded: "{rounded.control}"
    padding: "0 1.15rem"
    height: "2.75rem"
  button-secondary-hover:
    backgroundColor: "{colors.charcoal-accent}"
  button-ghost:
    textColor: "{colors.ash-ink}"
    rounded: "{rounded.control}"
    padding: "0 1.15rem"
    height: "2.75rem"
  nav-trigger:
    textColor: "{colors.ash-ink}"
    rounded: "{rounded.md}"
    padding: "0 0.7rem"
    height: "2.25rem"
  badge:
    backgroundColor: "{colors.charcoal-card}"
    textColor: "{colors.ash-ink}"
    rounded: "{rounded.pill}"
    padding: "0 0.55rem"
    height: "1.5rem"
  kbd:
    backgroundColor: "{colors.charcoal-card}"
    textColor: "{colors.bone-ink}"
    typography: "{typography.mono}"
    rounded: "{rounded.sm}"
    height: "1.7em"
  citation-chip-active:
    backgroundColor: "{colors.live-amber-soft}"
    textColor: "{colors.live-amber-ink}"
    rounded: "4px"
    padding: "1px 4px"
  rec-pill:
    backgroundColor: "{colors.live-amber-soft}"
    textColor: "{colors.live-amber-ink}"
    typography: "{typography.mono}"
    rounded: "{rounded.pill}"
    padding: "0 9px"
  index-row:
    textColor: "{colors.bone-ink}"
    rounded: "0.8rem"
    padding: "1.15rem 0.75rem"
  app-window:
    backgroundColor: "{colors.charcoal-ground}"
    rounded: "{rounded.window}"
---

# Design System: YapStack

## Overview

**Creative North Star: "The Live Session"**

The site is not a brochure about the app; it is the app's own room. The ground, cards, hairlines and type tokens are copied from the desktop app's `index.css`, so a visitor who later opens YapStack recognizes the place. The page is dark-first: warm charcoal with near-white bone ink, a faint 48px technical grid behind everything, and app chrome redrawn faithfully (traffic lights, sidebar folders, mic bubbles on the right and system bubbles on the left, citation chips, the command palette). The light theme mirrors the app's warm-neutral light tokens rather than being a separate design.

Scroll is the playhead. On the homepage one fictional meeting records, rewinds, gets asked, searched and dictated into as the visitor reads, inside a pinned window that starts full width under the headline and docks into its column. Text arrives the way the product produces it: it develops out of noise, left to right, without reflow. Motion is a demonstration of the product, never decoration, and every animated surface has a meaningful static final frame for no-JS and reduced-motion readers.

Density is calm and editorial outside the window and app-dense inside it. Structure comes from hairline rules and row lists, not from boxes. One amber does all the signalling.

**Key Characteristics:**
- Dark warm charcoal (hue 60) ground with tonal, not chromatic, layering.
- One amber, lit only where the product acts.
- Bricolage Grotesque display over Geist body; Geist Mono for timestamps, keys and code.
- Hairline row lists and ledgers instead of card grids.
- App surfaces recreated in HTML/SVG with the app's own tokens; real captures only through `<Screenshot>`.
- Motion that is the product demonstrating itself, with a static final frame underneath.

## Colors

A warm-neutral charcoal world (chroma near zero at hue 60) with a single amber that means "the product is doing something."

### Primary
- **Live Amber** (`live-amber`): the fill of the primary action (Download for the visitor's OS), the REC dot, the live waveform, rail progress fill, the cursor glow of the grid, the caret and the selection tint. In dark it is also the app's `--primary`, so "You" (mic) transcript bubbles render amber exactly as in the app.
- **Amber Ink** (`live-amber-ink`): amber used as text on a surface: the current chapter in the rail, the Rewind divider label, the active citation, an index icon on hover. Light theme uses the deeper `light-live-amber-ink` so the text clears contrast.
- **Amber Wash** (`live-amber-soft`): the 13% tint behind an active citation chip, the REC pill, the current page in nav menus, and the halo around a cited transcript line.

### Neutral
- **Charcoal Ground** (`charcoal-ground`): the page and the app window background. Carried on `html` so the fixed grid canvas shows through `body`.
- **Raised / Card / Sidebar / Muted / Accent** (`charcoal-raised` to `charcoal-accent`): tonal steps for buttons, cards, the app sidebar, system bubbles and hover fills. Each step is roughly +0.02 to +0.04 lightness.
- **Bone Ink** (`bone-ink`): headlines and body text.
- **Ash Ink** (`ash-ink`): secondary copy, ledes, nav triggers, captions.
- **Faint Ink** (`faint-ink`): the noise glyphs of developing text and tertiary metadata.
- **Hairline** (`hairline`): every rule, row divider, control border and window border. Section heads use a heavier rule of foreground at 30%.
- **Grid Line** (`grid-line`): the 48px background grid; light theme uses ink at 6.5%.

### Named Rules
**The Amber Acts Rule.** Amber marks only where the product acts: the primary action, live audio, REC, citations, the active state (rail, current page). It never fills a decorative shape, a heading or a section background. Test: if removing the amber would hide what the product is doing or what to press, it belongs; otherwise it does not.

**The One World Rule.** Surface tokens come from the desktop app. A new surface token is added to the app's vocabulary first or not at all; the site does not invent a second palette.

## Typography

**Display Font:** Bricolage Grotesque Variable (opsz axis, optical sizing auto), falling back to Geist.
**Body Font:** Geist Variable with stylistic set `ss01` on.
**Label/Mono Font:** Geist Mono Variable for timestamps, kbd, code, step numbers.

**Character:** A slightly quirky, optically-sized grotesque for headlines against a neutral, engineered sans for reading. All fonts are self-hosted via `@fontsource-variable`, with the Latin Geist and Bricolage files preloaded.

### Hierarchy
- **Display** (660, clamp up to 4.75rem, 0.98): the homepage H1 only; phones cap it near 3rem. Sentence breaks become line breaks when there is room.
- **Headline** (620 to 650, up to about 4rem, 0.98 to 1.02, tracking -0.034em to -0.04em): section heads such as the privacy ledger and feature index, and page heroes.
- **Title** (630, up to 2.4rem, 1.06): chapter heads beside the live session; prose H2 runs 620 at up to 1.95rem.
- **Lede** (400, up to 1.3rem, 1.55, ash ink): the one supporting line under a headline.
- **Body** (400, 1rem, 1.6); **Prose** (1.0625rem, 1.72, 68ch measure, 64ch for intros).
- **Label** (520 to 600, 0.78 to 0.86rem, sentence case): rail links, group names, nav column labels, captions.

### Named Rules
**The Tracking Floor Rule.** Display tracking tightens with size but never below -0.04em, and display never exceeds 6rem.

**The Numbers Align Rule.** Times, timers, kbd, code and table cells use tabular numerals; timestamps are mono.

## Layout

The site container is 76rem max with 1rem, 1.5rem and 2rem gutters at the phone, 40rem and 64rem steps. The homepage live session uses a wider 92rem three-column grid: a slim chapter rail, the chapter copy, and the sticky window column. Each chapter is a full-reading-height block (92svh) centred on its copy; the active chapter is the one crossing the reading line (50% of the viewport, 72% below 64rem). Below 64rem the window becomes a compact sticky stage and the rail turns into a label strip above it.

Sections after the pinned sequence breathe with `clamp(5.5rem, 3rem + 7vw, 9rem)` top padding. Ledgers and indexes are two-column rows from 48rem or 56rem (a fixed label column of 11rem to 15rem, then the text), stacking on phones. Breakpoints in use: 40rem (phone), 48rem, 56rem, 64rem (desktop navigation and the docked live session), 80rem.

The background is a fixed 48px grid canvas (z-index -1) masked toward the top. Without JS the same grid renders as two CSS linear gradients; the canvas replaces it once ready.

### Named Rules
**The Hairline List Rule.** Collections are row lists divided by hairlines (feature index, privacy ledger, entry lists, related links), never grids of same-size cards. A row may carry a small bordered icon tile, a title, one line, and a hover-revealed arrow.

**The Nav Fits Rule.** The desktop navigation is a single non-wrapping line from 64rem up; triggers are `white-space: nowrap`.

## Elevation & Depth

Depth is tonal first: ground, raised, card and accent step up in lightness, and hairlines separate. Shadows are reserved for things that float above the page as objects: the app window, popovers and menus, and the amber primary button's glow. The header is a translucent blurred bar that gains a hairline once the page scrolls.

### Shadow Vocabulary
- **Window** (`--shadow-window`: inset 1px top highlight, a long 30px/80px drop, and a tight 12px/24px drop): the recreated app window and demo windows.
- **Pop** (`--shadow-pop`): mega menu, dropdowns, in-window menus.
- **Amber glow** (inset 1px white 28% highlight plus a soft amber drop): the primary button only, deepening on hover.
- **Citation halo** (2px amber outline plus a 6px amber-wash ring): the transcript line an answer cites.

### Named Rules
**The Objects Float Rule.** Only windows, menus and the primary action cast shadows. Sections, rows and text panels stay flat on the ground.

## Shapes

Gently rounded throughout, from one 0.625rem base radius: 6px small controls and kbd, 8px menus, 10px base, 12px app windows, about 0.7rem buttons and tabs, 0.8rem rows and code blocks, 1rem for the rare hairline surface. Badges, the REC pill and scrollbar thumbs are full pills. Transcript bubbles are 16px with one tucked 6px corner on the speaker's side (bottom-right for mic, bottom-left for system), as in the app. Borders are always 1px hairlines; kbd gets a 2px bottom edge.

## Components

### Buttons
- **Shape:** gently rounded (0.7rem; 0.6rem small, 0.8rem large), heights 2.25rem, 2.75rem, 3.25rem.
- **Primary:** amber fill, dark ink, weight 560, amber glow shadow. Exactly one per view: the download for the visitor's OS (Windows visitors get Windows first and amber, set before paint via `html[data-os]`).
- **Hover / Focus:** primary lightens toward white by 12%; all buttons press down 1px on `:active`; 160ms on the expo-out curve. Focus is a 2px ring outline at 3px offset.
- **Secondary:** card fill with a hairline border; hover moves to the accent step. **Ghost:** ash ink, a 6% foreground wash on hover.

### Chips
- **Badge:** pill, hairline border, translucent card fill, 0.75rem ash ink.
- **Citation chip:** a small timestamp chip in the accent step; the active citation turns amber wash with amber ink and an inset amber hairline.
- **REC pill:** amber-wash pill with a mono timer and a pulsing amber dot (pulse only under `[data-anim]`).

### Cards / Containers
- **App window:** 12px radius, hairline border, ground background, window shadow, a 36px title bar in the sidebar tone with traffic lights.
- **Surface:** a rare hairline container (1rem radius, card at 86%) for listings and related links, never repeated as an icon grid.

### Navigation
- **Header:** translucent ground (82%, 90% once scrolled) with 12px backdrop blur; hairline appears on scroll. Triggers are ash ink, 2.25rem tall, foreground plus a 6% wash on hover or open; the chevron rotates 180deg.
- **Menus:** mega and drop panels on the popover tone with the pop shadow, fading and rising 6px in (180ms opacity, 240ms transform). The current page is marked with amber wash and an amber-ink icon.
- **Chapter rail:** sticky at the left edge; each link has a 2px bar whose amber fill scales with chapter progress (`--p`); the current chapter's label turns amber ink.

### Live Session window (signature)
The homepage window is an HTML recreation of the app with labeled fictional content. `data-ch` selects the chapter; CSS renders that chapter's final frame. With motion allowed, a cancellable choreography plays into it: segments develop from noise while the REC timer counts, the Rewind menu opens and backfills dimmed lines above a divider, answers develop and their citations light the cited line, the palette query types itself, dictation pastes, the model pill switches to a local model, a packet crosses the sync relay. Leaving a chapter aborts the run and snaps to the final frame, so fast scrolling never leaves a half-built state. Fine pointers get a slight pointer parallax on the window.

**The dock.** The stage starts full width under the headline and docks into its column over the first 48svh of scroll through a CSS scroll-driven animation (`animation-timeline: scroll(root block)`). Where scroll timelines are unsupported, the controller sets `--dock-p` from 0 to 1 and the width and margin interpolate from it. Under reduced motion the window is docked from the start.

### Demos (feature pages)
Every demo follows one contract: the markup ships as its final, meaningful frame; the runtime sets `[data-anim]` only when motion is allowed, and toggles `[data-playing]` while the demo is in view and the tab visible. Every animating rule is scoped under `[data-anim]`, and anything without `[data-playing]` is paused. A scripted demo's clock only advances while playing, so a demo scrolled away freezes mid-step and resumes.

### Screenshots
Real captures render only through `<Screenshot>`: a `<picture>` per theme (the hidden theme's image is lazy), AVIF and WebP sources, a phone source at `(max-width: 40rem)` serving the readable-region crop from `scripts/make-mobile-crops.mjs`, and a caption that always says the workspace is fictional. Desktop captures bleed slightly into the gutter because they carry their own frame; phone crops get a 10px hairline frame instead.

## Do's and Don'ts

### Do:
- **Do** take every surface color from the app's tokens and pair each with its light-theme twin.
- **Do** keep amber to where the product acts: primary action, live audio, REC, citations, active state.
- **Do** ship every animated surface as its static final frame, enabling motion only under `[data-anim]` and running it only while `[data-playing]`.
- **Do** honor `prefers-reduced-motion`: the grid draws one static frame, parallax is off, the dock starts docked, demos stay on their final frame.
- **Do** build text arrivals with the develop-from-noise effect, which keeps the final width so nothing reflows.
- **Do** show real app UI through `<Screenshot>` with phone crops, and label demo content as fictional.
- **Do** list collections as hairline rows with a label column.
- **Do** use the expo-out curve (`cubic-bezier(0.16, 1, 0.3, 1)`) at 140 to 240ms for state changes.

### Don't:
- **Don't** put an eyebrow or kicker above a marketing headline. Small uppercase group headings appear only inside app recreations, where the app itself renders them (command palette groups, sidebar section labels).
- **Don't** lay out features as a grid of same-size cards with icons; use the hairline row list.
- **Don't** use amber for decoration, headings, backgrounds or illustration fills.
- **Don't** add shadows to sections, rows or text panels; only windows, menus and the primary action float.
- **Don't** ship a raster without its provenance, and don't upscale a capture beyond its pixels.
- **Don't** let the desktop nav wrap; it stays one line from 64rem up.
