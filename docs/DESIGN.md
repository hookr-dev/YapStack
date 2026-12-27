---
name: YapStack desktop
description: Warm paper and ink, amber only for capture; the locked design system of the desktop app.
---

# Design System: YapStack desktop

This file describes the desktop app's design system as this branch ships it: the baseline locked from `main` at `80f6a6d`, plus every change recorded in the token manifest with its reason (each entry's `decision` names the PR or owner ruling). A token is added, changed or removed only through [Changing the system](#changing-the-system), with a written reason and the owner's review. The owner's rulings of 2026-12-04 are summarised in [Owner rulings](#owner-rulings-2026-12-04).

Four files hold the system, and a test keeps them in step:

| File | Role |
| --- | --- |
| [`apps/desktop/src/index.css`](../apps/desktop/src/index.css) | The tokens themselves (Tailwind v4 config-in-CSS). The only place a colour value may be written. |
| [`apps/desktop/design-tokens.manifest.json`](../apps/desktop/design-tokens.manifest.json) | Every custom property in `index.css`, its value in each block, **why** it exists and the **decision** it came from. Also the colour-literal allow-list and the contrast floors. |
| [`apps/desktop/design-tokens.baseline.json`](../apps/desktop/design-tokens.baseline.json) | Frozen. Every token and its values at the lock. A manifest entry without a why and a decision must match it. |
| [`apps/desktop/src/design-tokens.test.ts`](../apps/desktop/src/design-tokens.test.ts) | Fails `pnpm check` when `index.css`, the manifest and the colour table below disagree, when a colour token lacks a theme, when a colour literal appears outside a token block, or when a listed pair drops below its contrast floor. |

**Scope.** This system covers the desktop app and its overlay windows. The marketing site in `apps/web` is a separate brand surface by owner ruling, with its own palette and Bricolage display type in `apps/web/src/styles/global.css` and `apps/web/DESIGN.md`. Its tokens do not apply to the app, and the app stays locked to this file.

For the Tailwind mechanics (`@theme inline`, the `dark` variant, the shadcn inventory) see [`FRONTEND.md`](./FRONTEND.md).

## Overview

**Creative North Star: "Paper and ink, one amber lamp"**

The app is a quiet, warm-neutral workspace for long sessions of reading transcripts and writing notes. Light mode is warm paper (hue 65, low chroma) with near-black warm ink; dark mode is a warm charcoal (hue 60, almost no chroma) with off-white ink. Controls are ink in both themes: near-black in light, near-white in dark. Amber (`oklch(0.64 0.15 65)` light, `oklch(0.78 0.14 65)` dark) means one thing, capture in progress, plus the two surfaces that kept their old amber in dark (the user's chat bubble and the note editor accent). Red means an error, a destructive action, or the Record control.

Density is high and calm: most UI text is 12px, controls are 24 to 36px tall, surfaces separate by tone and a hairline border rather than by shadow. Motion is short and functional (150 to 200ms fades and slides); live states pulse.

**Key Characteristics:**
- Warm neutrals only: every neutral token sits at hue 60 to 65 with chroma at or below 0.014.
- Ink controls. Amber only for capture; red only for error, destructive and Record.
- Neutral focus rings everywhere.
- Tone and hairlines for structure; shadows only on floating layers.
- The system font stack at small sizes; weight, not size, carries most hierarchy.
- Every colour is a token with a light value and a dark value.

## Colors

Warm paper and charcoal neutrals, near-black/off-white ink, one amber accent, one red. All values are OKLCH. The light value lives on `:root`, the dark value on `.dark`; Tailwind exposes each as a `--color-*` binding in `@theme inline` (`bg-background`, `text-muted-foreground`, …). Components never branch on theme.

### Color token reference

The test checks every row's light and dark values against `index.css`. "No consumers" means no component uses the token on `main`.

| Token | Light | Dark | Role | Allowed uses | Banned uses |
| --- | --- | --- | --- | --- | --- |
| `--background` | `oklch(0.97 0.008 65)` | `oklch(0.16 0.003 60)` | Page and window base (warm paper / charcoal) | `body`, view backgrounds, dialog and sheet bodies, inset code on chat markdown | Raised or floating surfaces (use `card` / `popover`) |
| `--foreground` | `oklch(0.22 0.010 65)` | `oklch(0.96 0.003 60)` | Primary ink | Body text, headings, icons at full emphasis | Fills behind text; status meaning |
| `--card` | `oklch(0.985 0.006 65)` | `oklch(0.20 0.003 60)` | Raised content surface | `Card`, note cards, settings cards | The page base; floating menus (use `popover`) |
| `--card-foreground` | `oklch(0.22 0.010 65)` | `oklch(0.96 0.003 60)` | Ink on `card` | Text on cards | Text on other surfaces |
| `--popover` | `oklch(0.985 0.006 65)` | `oklch(0.20 0.003 60)` | Floating layer surface | Popovers, dropdown and context menus, select content, command palette | In-flow content |
| `--popover-foreground` | `oklch(0.22 0.010 65)` | `oklch(0.96 0.003 60)` | Ink on `popover` | Text in floating layers | Text on other surfaces |
| `--primary` | `oklch(0.22 0.010 65)` | `oklch(0.93 0.004 60)` | Primary action: ink in both themes (near-black / near-white) | Default buttons, checked switch, slider range, progress, tooltip fill, selection and drop-target tints (`/5` to `/30`) | Capture, recording or status meaning; warnings; the user's chat bubble or note accent (they have their own tokens) |
| `--primary-foreground` | `oklch(0.98 0.006 65)` | `oklch(0.18 0.003 60)` | Ink on `primary` | Labels and icons on primary fills | Text on any other fill |
| `--secondary` | `oklch(0.93 0.012 65)` | `oklch(0.24 0.003 60)` | Low-emphasis filled control | Secondary buttons and badges | Page or card backgrounds |
| `--secondary-foreground` | `oklch(0.22 0.010 65)` | `oklch(0.96 0.003 60)` | Ink on `secondary` | Labels on secondary fills | Text on other surfaces |
| `--muted` | `oklch(0.94 0.010 65)` | `oklch(0.24 0.003 60)` | Quiet fill | Tab lists, inline code and code blocks, skeletons, textarea wells (`bg-muted/50`) | Interactive hover (use `accent`) |
| `--muted-foreground` | `oklch(0.50 0.012 65)` | `oklch(0.68 0.004 60)` | Secondary ink, the most-used text token | Metadata, labels, placeholders, inactive icons, blockquotes | Disabled state by itself (pair with opacity); body copy that must be read first |
| `--accent` | `oklch(0.91 0.014 65)` | `oklch(0.26 0.004 60)` | Hover and selected-row fill | Menu item focus, ghost/outline button hover, selected list rows, editor segment-ref pill | Brand emphasis (despite the name, it is a neutral) |
| `--accent-foreground` | `oklch(0.22 0.010 65)` | `oklch(0.96 0.003 60)` | Ink on `accent` | Text on hovered or selected rows | Text on other fills |
| `--destructive` | `oklch(0.577 0.245 27.325)` | `oklch(0.704 0.191 22.216)` | Error and destructive action | Destructive buttons, delete hover (`inline-destructive`), invalid-field rings, error text and notices | Recording, live or "on air" states; decoration; warnings |
| `--border` | `oklch(0.87 0.012 65)` | `oklch(0.30 0.004 60 / 60%)` | Hairline | Default border on every element (`* { border-border }`), separators, blockquote rules, scrollbar thumb | Text |
| `--input` | `oklch(0.88 0.010 65)` | `oklch(0.30 0.004 60 / 70%)` | Form control stroke and dark fill | Input, select and textarea borders; unchecked switch track; dark outline-button fill (`bg-input/30`) | Non-form borders |
| `--ring` | `oklch(0.50 0.012 65)` | `oklch(0.70 0.004 60)` | Focus indicator, neutral ink (owner ruling 2) | `focus-visible` rings and borders, default outline (`outline-ring/50`) | Selection, status, decoration; an amber or per-surface ring |
| `--capture` | `oklch(0.64 0.15 65)` | `oklch(0.78 0.14 65)` | Capture in progress (amber) | Recording and dictation dots, rings and tints: the sidebar beacon, the floating recording indicator, the note and session-list live dots | Warnings, badges, categories, emphasis, focus; text on a light surface (it fails contrast, so labels stay `foreground` beside an amber dot) |
| `--listening` | `oklch(0.30 0.010 65)` | `oklch(0.88 0.004 60)` | Passive listening drawn as a signal | Live level traces, Rewind's fill bar, the Diagnostics level meter | The status dot (use `ready`); pulsing; anything that means "recording" |
| `--ready` | `oklch(0.52 0.11 150)` | `oklch(0.74 0.12 150)` | On and healthy: Ready (owner ruling 2026-12-04) | The Ready status dot and its matching glyph on every surface that shows Rewind's status | Warnings, buttons, text, fills, outcomes (Pasted, Copied); any other state |
| `--record` | `oklch(0.51 0.20 27)` | `oklch(0.704 0.191 22.216)` | The Record control (red) | The session header's recording timer and stop pill, Resume recording in the audio player (owner ruling 5) | Errors (use `destructive`); other live-recording surfaces (they use `capture`) |
| `--chat-bubble` | `oklch(0.22 0.010 65)` | `oklch(0.78 0.14 65)` | The user's voice in chat and transcript: ink in light, amber in dark | The user's AI chat bubbles, the transcript's mic ("you") bubbles and their highlight rings, the chat context pills (owner ruling 1), the "processing prior audio" dot | Anything that is not the user's own message or the chat context |
| `--chat-bubble-foreground` | `oklch(0.98 0.006 65)` | `oklch(0.18 0.003 60)` | Ink on `chat-bubble` | Text in the user's bubbles | Elsewhere |
| `--note-accent` | `oklch(0.22 0.010 65)` | `oklch(0.78 0.14 65)` | Note editor accent: ink in light, amber in dark | Editor links, checked task boxes and their hover border | Outside the note editor |
| `--note-accent-foreground` | `oklch(0.98 0.006 65)` | `oklch(0.18 0.003 60)` | Ink on `note-accent` | The task-box checkmark | Elsewhere |
| `--category-1` | `oklch(0.47 0.11 255)` | `oklch(0.78 0.09 255)` | Category hue 1, blue (owner ruling 7) | Search "Session" badge, speaker 3, the dictation feed's note link; as text, or as a `/10` to `/15` tint with `/30` border | Status or warning meaning; anything that is not a category |
| `--category-2` | `oklch(0.47 0.10 150)` | `oklch(0.78 0.09 150)` | Category hue 2, green | Search "Note" badge, speaker 4 | Success or status meaning |
| `--category-3` | `oklch(0.47 0.12 10)` | `oklch(0.78 0.09 10)` | Category hue 3, rose | Search "Transcript" badge, speaker 2 | Error meaning (use `destructive`) |
| `--category-4` | `oklch(0.47 0.08 200)` | `oklch(0.78 0.07 200)` | Category hue 4, teal | Search "Dictation" badge, speaker 1 | Status meaning |
| `--overlay` | `oklch(0.16 0.003 60)` | — | Scrim behind dialogs, sheets and the command palette, the same in both themes. **Unruled:** the recommended option, pending the owner's ruling | `bg-overlay/50` to `/80` on dialog, sheet, alert-dialog and command-palette scrims | Surfaces, fills, text |
| `--hud` | `oklch(0.235 0.004 60 / 90%)` | — | Floating heads-up surface, dark in both themes on warm hue 60 (owner ruling 3); 90% since 2026-12-07, because the overlay windows have no native blur and `hud-muted` over a white window needs the contrast (3.93:1 at 80%, about 4.95:1 at 90%) | The dictation pill and other surfaces that float over other apps | Surfaces inside the main window |
| `--hud-foreground` | `oklch(1 0 0 / 92%)` | — | Ink on `hud` | Text and icons on hud surfaces | Elsewhere |
| `--hud-muted` | `oklch(1 0 0 / 55%)` | — | Secondary ink on `hud` | Secondary text, idle icons on hud surfaces | Elsewhere |
| `--hud-edge` | `oklch(1 0 0 / 8%)` | — | Hairline on `hud` | The edge of a hud surface | Elsewhere |
| `--hud-capture` | `oklch(0.78 0.14 65)` | — | Capture amber on `hud` | The capture dot and ring on hud surfaces | Anything but capture |
| `--hud-destructive` | `oklch(0.704 0.191 22.216)` | — | Error red on `hud` | Failed state and cancel on hud surfaces | Anything but errors |
| `--hud-ready` | `oklch(0.74 0.12 150)` | — | Ready green on `hud` (owner ruling 2026-12-04) | The Rewind glyph on the notch and pill while Rewind is on and healthy | Text, buttons, warnings, any other state |
| `--notch` | `oklch(0 0 0)` | — | The ambient notch: opaque true black so it fuses with the camera housing | The notch shape only | The torn-off insight card, pills or any other floating surface (they use `hud`, owner ruling 4) |
| `--chart-1` | `oklch(0.68 0.15 65)` | `oklch(0.78 0.14 65)` | Chart series 1 (amber) | Charts only. No consumers on `main` | Anything that is not a data series |
| `--chart-2` | `oklch(0.62 0.10 200)` | `oklch(0.70 0.10 200)` | Chart series 2 (teal) | Charts only. No consumers | As above |
| `--chart-3` | `oklch(0.60 0.13 20)` | `oklch(0.68 0.13 20)` | Chart series 3 (brick) | Charts only. No consumers | As above |
| `--chart-4` | `oklch(0.62 0.08 150)` | `oklch(0.68 0.08 150)` | Chart series 4 (sage) | Charts only. No consumers | As above |
| `--chart-5` | `oklch(0.50 0.012 65)` | `oklch(0.68 0.004 60)` | Chart series 5 (neutral) | Charts only: the Stats page's day marks, and the marks and share bar in a session's stats | As above |
| `--sidebar` | `oklch(0.945 0.012 65)` | `oklch(0.18 0.003 60)` | Sidebar surface, one step off the page | The app sidebar | Other panels |
| `--sidebar-foreground` | `oklch(0.22 0.010 65)` | `oklch(0.96 0.003 60)` | Ink on `sidebar` | Sidebar text | Elsewhere |
| `--sidebar-primary` | `oklch(0.22 0.010 65)` | `oklch(0.93 0.004 60)` | shadcn sidebar primary, follows `--primary`. No consumers | Nothing yet (inert) | Adopting it without a manifest decision |
| `--sidebar-primary-foreground` | `oklch(0.98 0.006 65)` | `oklch(0.18 0.003 60)` | Ink on `sidebar-primary`. No consumers | Nothing yet (inert) | As above |
| `--sidebar-accent` | `oklch(0.91 0.014 65)` | `oklch(0.26 0.004 60)` | Selected and hovered sidebar row | Sidebar rows, folder items | Outside the sidebar |
| `--sidebar-accent-foreground` | `oklch(0.22 0.010 65)` | `oklch(0.96 0.003 60)` | Ink on `sidebar-accent` | Selected sidebar row text | Elsewhere |
| `--sidebar-border` | `oklch(0.87 0.012 65)` | `oklch(0.30 0.004 60 / 60%)` | Sidebar hairline | Sidebar edges and dividers | Elsewhere |
| `--sidebar-ring` | `oklch(0.50 0.012 65)` | `oklch(0.70 0.004 60)` | Sidebar focus ring, same neutral as `--ring`. No consumers | Nothing yet (inert) | As above |
| `--tt-color-highlight-yellow` | `#fef3a3` | `#6b5a1c` | Editor highlight mark | Note editor `<mark>` (default highlight) | UI chrome, status |
| `--tt-color-highlight-green` | `#d4f5dd` | `#1f5536` | Editor highlight mark | Note editor highlight picker | UI chrome, success state |
| `--tt-color-highlight-blue` | `#d4ebff` | `#1f3f66` | Editor highlight mark | Note editor highlight picker | UI chrome, info state |
| `--tt-color-highlight-purple` | `#ecd9ff` | `#4a2a6e` | Editor highlight mark | Note editor highlight picker | UI chrome |
| `--tt-color-highlight-red` | `#ffd6d4` | `#6b2a26` | Editor highlight mark | Note editor highlight picker | UI chrome, error state |

The highlight palette is hex because TipTap stores the variable reference in the document; in light mode the tints are pastel, in dark mode saturated darks so inherited ink stays readable.

### Primary
- **Ink** (`--primary`): near-black in light, near-white in dark (owner ruling 1). Primary buttons, the checked switch, slider, progress and tooltip carry no hue and look the same in both themes.

### Status
- **Capture Amber** (`--capture`): capture in progress, nothing else.
- **Record Red** (`--record`): the Record control. **Error Red** (`--destructive`): failures and destructive actions.
- **Ready Green** (`--ready`): on and healthy. The Ready status dot and its matching glyph, nothing else (owner ruling 2026-12-04).
- **Listening Ink** (`--listening`): the passive always-on buffer drawn as a signal (live traces, Rewind's fill).

### Categories
- **Category set** (`--category-1` to `--category-4`: blue, green, rose, teal): speakers and search-result kinds. None is amber, so a category never reads as capture (owner ruling 7).

### Neutral
- **Warm Paper** (`--background`, `--card`, `--popover`, `--muted`, `--secondary`, `--accent`, `--sidebar`): five light steps between L 0.91 and 0.985 at hue 65; in dark, charcoal steps between L 0.16 and 0.26 at hue 60.
- **Warm Ink** (`--foreground` and every `*-foreground`): L 0.22 in light, L 0.96 in dark. `--muted-foreground` (L 0.50 / 0.68) is the secondary ink.
- **Hairline** (`--border`, `--input`): L 0.87 to 0.88 in light; L 0.30 at 60 to 70% alpha in dark.

### Named Rules
**The Amber Means Capture Rule.** Amber marks capture in progress (`--capture`) and nothing else, apart from the two surfaces that kept their dark-mode amber (`--chat-bubble`, `--note-accent`). Not warnings, not badges, not focus, not emphasis.

**The Warnings Are Ink Rule.** A warning is neutral ink with an icon (`AlertTriangle`, `ShieldAlert`) on a neutral surface (`muted`, the default `Alert`). If it is a failure, it is `destructive`. There is no warning hue (owner ruling 7).

**The Green Means Ready Rule.** `--ready` marks one state: on and healthy, shown as the status dot (and its matching glyph) next to the word Ready. Never a warning, a button, text, a fill or an outcome such as Pasted (owner ruling 2026-12-04).

**The One Focus Ring Rule.** Every focus ring is `--ring`, a neutral ink. No surface overrides it (owner ruling 2).

**The Red Means Wrong, Or Record Rule.** `--destructive` marks an error or an action that destroys data. `--record` is the Record control (the session header's timer and stop pill, Resume recording). No other recording or live surface is red.

**The Token Or Nothing Rule.** No colour value outside a `:root`, `.dark` or `@theme` block of `index.css`, and no hex, `rgb()`, `oklch()` or Tailwind palette class (`amber-500`, `white/10`) in new component code. A missing colour is a missing token: propose it.

### Pre-existing exceptions
These are debt, recorded so nobody copies them. They are not part of the system and new code must not extend them.

- **Palette classes left in components:** the update banner (`emerald`), the sync wizard's "Connected" check (`emerald`), the logs panel's INFO level (`sky`), the Parakeet model section and the status popover each have one, the insight overlay header tint (`bg-black/15`), and the Windows close button's `bg-red-500 text-white` hover (the platform convention).
- **Literals in `index.css`** (allow-listed in the manifest): the command palette's selected-row wash (`oklch(0.205 0.004 60 / 8%)` light, `oklch(0.96 0.003 60 / 10%)` dark) and its amber search highlight (`oklch(0.88 0.14 65 / 50%)` light, `oklch(0.72 0.15 65 / 35%)` dark).

## Typography

**Body Font:** the system UI stack (Tailwind's default `--font-sans`: `ui-sans-serif, system-ui, sans-serif`), so SF Pro on macOS and Segoe UI on Windows. No web fonts.
**Mono Font:** `ui-monospace, monospace` (editor and chat code, `font-mono` for timestamps and IDs).
**Keybinds:** `.keybind-display` uses `-apple-system, BlinkMacSystemFont, system-ui`, 0.05em tracking, tabular numerals.

**Character:** native and compact. Hierarchy comes from weight (`font-medium` is the workhorse, `font-semibold` for headings) and ink level (`foreground` vs `muted-foreground`), rarely from size.

### Hierarchy
Tailwind's default scale plus one token: `--text-2xs` (11px), the floor. Settings rows use `text-sm` (14px / 20px) (owner ruling 8: settings rows are readable at 14px).
- **Title** (600, `text-lg` 18/28): dialog and view titles.
- **Body** (400 to 500, `text-sm` 14/20): buttons, inputs, select items, settings rows.
- **UI text** (400 to 500, `text-xs` 12/16): the dominant size, about 260 uses: lists, menus, metadata, badges.
- **Floor** (`text-2xs`, 11px): the smallest size, for badges, kbd hints, tabular meta and the editor's segment-ref pill. Nothing renders below 11px; carry hierarchy with ink and weight instead.
- **Editor** (`.tiptap-editor`): h1 1.5rem/700, h2 1.25rem/600, h3 1.1rem/500, h4 1rem/500, paragraphs at line-height 1.65.
- **Chat markdown** (`.ai-chat-markdown`): headings demoted to 0.875 / 0.8125 / 0.75rem at 600, paragraphs at 1.6.

## Layout

Tailwind's default 4px spacing scale, used densely: `gap-2`, `gap-1.5`, `gap-1`, `px-2`, `px-3`, `py-1` to `py-2` and `space-y-2` are the common steps. Controls are 24px (`xs`, `icon-xs`), 32px (`sm`), 36px (default) or 40px (`lg`) tall. The main window is a resizable sidebar plus content split (`react-resizable-panels`); settings pages follow the section, row and item-list layout in [`FRONTEND.md`](./FRONTEND.md). Layering uses `z-10`, `z-20` and `z-50` (all floating layers).

## Elevation & Depth

Flat by default. Structure comes from tone steps (page, sidebar, card, popover) and the hairline border on every element. Shadows appear on controls only as a hint of depth and on floating layers to lift them off the page.

### Shadow Vocabulary
- **Hint** (`shadow-xs`): outline buttons and inputs.
- **Resting card** (`shadow-sm`): `Card`.
- **Floating** (`shadow-md`, `shadow-lg`): dropdown and context menus, popovers, dialogs.
- **Hud** (`0 6px 18px oklch(0 0 0 / 28%)`): the floating hud pills over other apps. The dictation pill draws it as `drop-shadow(0 6px 9px …)` on its outline (a drop-shadow's blur is a standard deviation, half a box-shadow's blur radius), with a black hairline at 45% just outside the edge.
- **Palette** (`shadow-2xl`): the command palette.

**The Lift Only When Floating Rule.** In-flow surfaces separate by tone and border; only layers that float over content get `shadow-md` or more, or the hud shadow.

## Shapes

One base radius, `--radius: 0.625rem` (10px, on `:root`, the same in both themes), with the scale derived from it in `@theme inline`:

| Token | Value | Typical use |
| --- | --- | --- |
| `--radius-sm` | `calc(var(--radius) - 4px)` = 6px | Menu items, small chips, close buttons |
| `--radius-md` | `calc(var(--radius) - 2px)` = 8px | Buttons, inputs, tooltips (the most common control radius) |
| `--radius-lg` | `var(--radius)` = 10px | Menus, settings cards, tab lists |
| `--radius-xl` | `calc(var(--radius) + 4px)` = 14px | `Card`, the command palette |
| `--radius-2xl` | `calc(var(--radius) + 8px)` = 18px | Large panels |
| `--radius-3xl` | `calc(var(--radius) + 12px)` = 22px | Reserved |
| `--radius-4xl` | `calc(var(--radius) + 16px)` = 26px | Reserved |

`rounded-full` is for pills, badges, dots and switches. Plain `rounded` (4px) appears in the editor (`0.25rem` code, segment refs, checkboxes) and small icon buttons. Arbitrary radii (`rounded-[…]`) do not appear on `main` except `rounded-[inherit]`.

## Components

### Buttons
- **Shape:** gently rounded (`rounded-md`, 8px), 36px tall by default, `text-sm` medium.
- **Default:** `bg-primary text-primary-foreground`, hover `primary/90`. Ink in light, amber in dark.
- **Outline / Ghost / Secondary:** outline is `bg-background` with a border and `shadow-xs`, hovering to `accent`; ghost is transparent hovering to `accent`; secondary is `bg-secondary`.
- **Destructive:** `bg-destructive text-white` (dark: `destructive/60`).
- **Inline / inline-destructive:** text-only, `muted-foreground` hovering to `foreground` or `destructive`.
- **Focus:** `ring-ring/50` at 3px plus `border-ring`. Invalid: `ring-destructive/20` (dark `/40`).

### Inputs / Fields
- **Style:** `border-input`, transparent fill, `rounded-md`, 36px, `shadow-xs`; placeholders in `muted-foreground`.
- **Compact (settings):** 24 to 26px, `rounded-sm`, `bg-card`, 14px text, no shadow; 12px inside the dense item editors (slots, insights); see [`FRONTEND.md`](./FRONTEND.md).
- **Focus:** the same amber 3px ring as buttons.

### Cards / Containers
- **Card:** `bg-card`, `rounded-xl`, border, `shadow-sm`, 24px vertical padding.
- **Settings section:** `rounded-lg border bg-card px-4` with hairlines between rows; see [`FRONTEND.md`](./FRONTEND.md).
- **Settings item list:** rows in the section card; an open item's fields sit in a `bg-muted/50` well; see [`FRONTEND.md`](./FRONTEND.md).

### Floating layers
- **Popover / dropdown / select / context menu:** `bg-popover`, `rounded-lg` (menus) or `rounded-md`, `border-border/50`, `shadow-lg`, items `rounded-sm` with `accent` focus. Enter and exit with `tw-animate-css` fade and zoom-95.
- **Tooltip:** `bg-primary text-primary-foreground`, `text-xs`, `rounded-md`.
- **Dialog:** `bg-background`, `shadow-lg`, `rounded-lg` from the `sm` breakpoint, over a `bg-overlay/80` scrim (sheets `/80`, alert dialogs and the command palette `/50`, the setup and sync wizards `/60`).

### Signature: live and recording indicators
The sidebar recording beacon (`capture`, pulsing with a ping dot), the floating recording indicator (`capture` ring), the session header's timer and stop pill (`record`), and the dictation pill are the app's signature status surfaces. The dictation pill is a `hud` capsule with the slot's name in a tab on top, drawn as one outlined shape (`hud-edge` inside, a dark hairline outside, the hud shadow); a `hud-capture` dot and level bars while recording, the spinner and its copy in `hud-foreground` while working, and a `hud-destructive` X for Failed, led by the failure's reason in `hud-foreground` when there is one, then the retry shortcut in `hud-muted`. A delivered dictation closes the pill; the ambient surface says where the words went. Labels beside an amber dot stay `foreground` or `muted-foreground`.

### Motion
`--duration-state` (200ms) and `--ease-state` (`cubic-bezier(0.32, 0.72, 0, 1)`) drive state changes and `.view-enter`; under `prefers-reduced-motion: reduce` the duration is 0ms. Also in use: Tailwind `transition-colors`/`transition-all` (150ms default), `tw-animate-css` `animate-in`/`animate-out` for Radix layers (200ms on dialogs) the chat collapsible (200ms open, 150ms close), onboarding slides (200ms ease-out, 24px), the editor checkbox (120ms), and `animate-pulse`, `animate-ping` and `animate-spin` for live and loading states.

## Surfaces

Which token family each surface uses:

| Surface | Tokens |
| --- | --- |
| Main window shell, title bar | `background`, `foreground`, `muted-foreground`, `border`; status dot `ready` / `capture` / `destructive` |
| Sidebar, folders, session list | `sidebar`, `sidebar-foreground`, `sidebar-accent(-foreground)`, `sidebar-border`; recording beacon and live dot `capture` |
| Session view, transcript | `background`, `foreground`, `muted-foreground`, `accent`; mic bubbles `chat-bubble`; speaker chips `category-*`; header timer `record`; Resume recording `record` |
| Note editor | `.tiptap-editor` on `note-accent` (links, checked boxes), `muted` (code), `border`, `ring`, `--tt-color-highlight-*`; warnings `foreground` + icon, failures `destructive` |
| AI chat | `chat-bubble` (user bubble, context pills), `muted`, `.ai-chat-markdown` on `background` and `border` |
| Command palette | `popover`, `border`, `bg-overlay/50` scrim, `category-*` result badges, plus the allow-listed selected-row wash and amber highlight literals |
| Settings | `card`, `muted`, `input`, `ring`, shadcn primitives; sync warnings neutral `Alert` + icon, failures `destructive` |
| Dialogs, sheets | `background`, `border`, `overlay` scrims |
| Dictation pill (overlay window) | `hud` capsule with `hud-edge`, `hud-foreground`, `hud-muted`; `hud-capture` while recording, `hud-destructive` for Failed |
| Ambient notch and pill (overlay window) | `notch` (the notch shape), `hud` family (the pill and wings), Rewind glyph `hud-ready` while Ready, hover fills `hud-foreground/10` to `/16` |
| Live insights (notch drawer and torn-off card) | drawer: `notch` (it is part of the notch); torn-off card: `hud` (owner ruling 4); both `hud-foreground`, `hud-muted`, `hud-edge`, hovers `hud-foreground/10`; `.markdown-hud` mixes `hud-foreground` |
| Recording indicator (overlay window) | `capture` ring and icon |
| Insight overlay (overlay window) | `card` at 75% (translucent), `muted`, `.ai-chat-markdown.markdown-overlay` |
| Status popover | `popover`, status dot `ready`, level meter `listening`, `destructive` for lag; warnings `foreground` |

## Do's and Don'ts

### Do:
- **Do** use the token whose role matches: ink on its own surface, `muted-foreground` for secondary text, `accent` for hover and selection, `destructive` for errors.
- **Do** keep neutrals warm: hue 60 to 65, chroma at or below 0.014.
- **Do** use the radius scale (`rounded-sm` / `md` / `lg` / `xl`) and Tailwind's type and spacing scales.
- **Do** propose a token (with a manifest entry and a why) when no existing one fits.

### Don't:
- **Don't** write a colour literal or Tailwind palette class in a component; the existing ones are debt, not precedent.
- **Don't** use amber for anything but capture: not warnings, badges, categories or focus.
- **Don't** use `--destructive` for recording (Record is `--record`); don't use `--primary` to mean "live" (it is ink).
- **Don't** add arbitrary values (`rounded-[7px]`, `text-[13px]`, `duration-[120ms]`, `shadow-[…]`) where a scale step exists.
- **Don't** add a parallel palette (a second neutral hue, a white-alpha ramp) for one surface.
- **Don't** change a token value without a manifest entry, a why and the owner's review.

## Known gaps

Recorded, not yet fixed. Each fix is a token or component change and goes through Changing the system.

- **Light destructive text:** `--destructive` on `--background` is 4.36:1 in light, below 4.5:1 for small error text (6.7:1 in dark). The manifest floors it at 3:1 (non-text) until this is decided.
- **Contrast for translucent tokens** (`--border`, `--input` in dark) is not checked: the test only measures opaque `oklch()` pairs. TODO: composite alpha over the surface before measuring if those pairs need a floor.
- **Type below the scale:** `text-2xs` (11px) is the floor, but `text-[11px]` arbitrary uses remain.
- **Command palette highlight** is still amber (an allow-listed literal); it is emphasis, not capture, and is the next candidate for a neutral token.
- **Inert tokens:** `--chart-1` to `--chart-4`, `--sidebar-primary(-foreground)` and `--sidebar-ring` have no consumers.

## Owner rulings (2026-12-04)

The owner ruled on the design-audit questions. Each ruling is recorded in the `decision` field of the tokens it touched.

1. **Dark-theme controls stay near-white.** `--primary` is ink in both themes. Chat context pills use `--chat-bubble`.
2. **Focus rings are neutral across the whole app.** `--ring` and `--sidebar-ring` are neutral ink; no surface overrides them.
3. **Floating surfaces (pills, insights) stay dark in both themes, on warm hue 60, not cool 286.** They use the `--hud` tokens (added with the dictation pill).
4. **The torn-off insight card uses `--hud`,** not the notch black.
5. **Resume recording uses `--record`.** The session list's live dot stays `--capture`.
6. **`--success` is deleted.** It had no lasting consumer; brief outcomes (Pasted, Copied) are ink.
7. **No amber for warnings.** Warnings are neutral ink with an icon, or `destructive` for failures. Speakers and badges use the `--category-*` set.
8. **Settings rows are readable at 14px** (`text-sm`). *Amended 2026-12-05:* row labels and controls 14px; dense item editors (slots, insights) use 12px controls and prompts.

9. **Green Ready dot restored (2026-12-04, later the same day).** The on-and-healthy status dot is green again, on every surface that shows Rewind's status, and its label is "Ready"; hovering it or opening the status card says what Rewind is keeping. This narrows ruling 6: there is still no general success hue, but `--ready` exists for this one state only, never for warnings, buttons or text.

**Not ruled:** the dialog scrim. `--overlay` (warm charcoal at each scrim's alpha) is the recommended option, applied pending a ruling.

## Changing the system

The system on `main` is locked. Any token add, change or remove follows these steps, in the same PR:

1. **Edit `index.css`.** Colour values go only in `:root` (light) and `.dark` (dark) blocks; Tailwind names go in `@theme inline` as `--color-<name>: var(--<name>)`.
2. **Update the manifest.** In `apps/desktop/design-tokens.manifest.json`, add or edit the token's entry: its value in every block it appears in, a `why` (the problem it solves and why an existing token would not do) and a `decision` (the PR number or owner decision it came from). Removing a token removes its entry. A colour that is deliberately the same in both themes goes under `singleTheme` with the reason. A colour literal that cannot be a token goes in `literalAllowList` with a why.
3. **Update this file.** Add or edit the token's row in the colour table (light, dark, role, allowed and banned uses) and any rule or surface it affects. The test checks the table's values.
4. **Run `pnpm check`.** `design-tokens.test.ts` names every mismatch and how to fix it.
5. **Ask for the owner's review.** CODEOWNERS routes `index.css`, this file and the manifest to the owner; link the justification in the PR template's design-token line.

A token change without a `why` is not reviewed. A manifest entry with no `why` and `decision` must match `apps/desktop/design-tokens.baseline.json`, the frozen list of tokens and values at the lock; the test fails a token that is new or changed without both.
