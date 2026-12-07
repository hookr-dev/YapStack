---
name: YapStack desktop
description: Warm paper and ink with one amber accent; the locked design system of the desktop app as main ships it.
---

# Design System: YapStack desktop

This file describes the desktop app's design system **as `main` ships it** (baseline `80f6a6d`), not as any open PR intends it. It is the locked baseline: a token is added, changed or removed only through [Changing the system](#changing-the-system), with a written reason and the owner's review.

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

The app is a quiet, warm-neutral workspace for long sessions of reading transcripts and writing notes. Light mode is warm paper (hue 65, low chroma) with near-black warm ink; dark mode is a warm charcoal (hue 60, almost no chroma) with off-white ink. A single saturated hue, amber (`oklch(0.78 0.14 65)` in dark, `oklch(0.68 0.15 65)` in light), carries focus and, in dark mode, primary actions. Red is reserved for errors and destructive actions.

Density is high and calm: most UI text is 12px, controls are 24 to 36px tall, surfaces separate by tone and a hairline border rather than by shadow. Motion is short and functional (150 to 200ms fades and slides); live states pulse.

**Key Characteristics:**
- Warm neutrals only: every neutral token sits at hue 60 to 65 with chroma at or below 0.014.
- One accent hue (amber, hue 65). Red only for destructive and error.
- Tone and hairlines for structure; shadows only on floating layers.
- The system font stack at small sizes; weight, not size, carries most hierarchy.
- Every colour is a token with a light value and a dark value.

## Colors

Warm paper and charcoal neutrals, near-black/off-white ink, one amber accent, one red. All values are OKLCH. The light value lives on `:root`, the dark value on `.dark`; Tailwind exposes each as a `--color-*` binding in `@theme inline` (`bg-background`, `text-muted-foreground`, …). Components never branch on theme.

### Color token reference

The test checks every row's light and dark values against `index.css`. "No consumers" means no component uses the token on `main`.

| Token | Light | Dark | Role | Allowed uses | Banned uses |
| --- | --- | --- | --- | --- | --- |
| `--background` | `oklch(0.97 0.008 65)` | `oklch(0.16 0.003 60)` | Page and window base (warm paper / charcoal) | `body`, view backgrounds, dialog and sheet bodies, the dictation bubble, inset code on chat markdown | Raised or floating surfaces (use `card` / `popover`) |
| `--foreground` | `oklch(0.22 0.010 65)` | `oklch(0.96 0.003 60)` | Primary ink | Body text, headings, icons at full emphasis | Fills behind text; status meaning |
| `--card` | `oklch(0.985 0.006 65)` | `oklch(0.20 0.003 60)` | Raised content surface | `Card`, note cards, settings cards | The page base; floating menus (use `popover`) |
| `--card-foreground` | `oklch(0.22 0.010 65)` | `oklch(0.96 0.003 60)` | Ink on `card` | Text on cards | Text on other surfaces |
| `--popover` | `oklch(0.985 0.006 65)` | `oklch(0.20 0.003 60)` | Floating layer surface | Popovers, dropdown and context menus, select content, command palette | In-flow content |
| `--popover-foreground` | `oklch(0.22 0.010 65)` | `oklch(0.96 0.003 60)` | Ink on `popover` | Text in floating layers | Text on other surfaces |
| `--primary` | `oklch(0.22 0.010 65)` | `oklch(0.78 0.14 65)` | Primary action: ink in light, amber in dark | Default buttons, checked switch, slider range, progress, tooltip fill, links and checked task boxes in the editor, chat user bubble, selection and drop-target tints (`/5` to `/30`) | Recording or status meaning (it is ink in light mode); warnings; large decorative fills |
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
| `--ring` | `oklch(0.68 0.15 65)` | `oklch(0.78 0.14 65)` | Focus indicator (amber) | `focus-visible` rings and borders, default outline (`outline-ring/50`) | Selection, status, decoration |
| `--chart-1` | `oklch(0.68 0.15 65)` | `oklch(0.78 0.14 65)` | Chart series 1 (amber) | Charts only. No consumers on `main` | Anything that is not a data series |
| `--chart-2` | `oklch(0.62 0.10 200)` | `oklch(0.70 0.10 200)` | Chart series 2 (teal) | Charts only. No consumers | As above |
| `--chart-3` | `oklch(0.60 0.13 20)` | `oklch(0.68 0.13 20)` | Chart series 3 (brick) | Charts only. No consumers | As above |
| `--chart-4` | `oklch(0.62 0.08 150)` | `oklch(0.68 0.08 150)` | Chart series 4 (sage) | Charts only. No consumers | As above |
| `--chart-5` | `oklch(0.50 0.012 65)` | `oklch(0.68 0.004 60)` | Chart series 5 (neutral) | Charts only. No consumers | As above |
| `--sidebar` | `oklch(0.945 0.012 65)` | `oklch(0.18 0.003 60)` | Sidebar surface, one step off the page | The app sidebar | Other panels |
| `--sidebar-foreground` | `oklch(0.22 0.010 65)` | `oklch(0.96 0.003 60)` | Ink on `sidebar` | Sidebar text | Elsewhere |
| `--sidebar-primary` | `oklch(0.22 0.010 65)` | `oklch(0.78 0.14 65)` | shadcn sidebar primary. No consumers | Nothing yet (inert) | Adopting it without a manifest decision |
| `--sidebar-primary-foreground` | `oklch(0.98 0.006 65)` | `oklch(0.18 0.003 60)` | Ink on `sidebar-primary`. No consumers | Nothing yet (inert) | As above |
| `--sidebar-accent` | `oklch(0.91 0.014 65)` | `oklch(0.26 0.004 60)` | Selected and hovered sidebar row | Sidebar rows, folder items | Outside the sidebar |
| `--sidebar-accent-foreground` | `oklch(0.22 0.010 65)` | `oklch(0.96 0.003 60)` | Ink on `sidebar-accent` | Selected sidebar row text | Elsewhere |
| `--sidebar-border` | `oklch(0.87 0.012 65)` | `oklch(0.30 0.004 60 / 60%)` | Sidebar hairline | Sidebar edges and dividers | Elsewhere |
| `--sidebar-ring` | `oklch(0.68 0.15 65)` | `oklch(0.78 0.14 65)` | Sidebar focus ring. No consumers | Nothing yet (inert) | As above |
| `--tt-color-highlight-yellow` | `#fef3a3` | `#6b5a1c` | Editor highlight mark | Note editor `<mark>` (default highlight) | UI chrome, status |
| `--tt-color-highlight-green` | `#d4f5dd` | `#1f5536` | Editor highlight mark | Note editor highlight picker | UI chrome, success state |
| `--tt-color-highlight-blue` | `#d4ebff` | `#1f3f66` | Editor highlight mark | Note editor highlight picker | UI chrome, info state |
| `--tt-color-highlight-purple` | `#ecd9ff` | `#4a2a6e` | Editor highlight mark | Note editor highlight picker | UI chrome |
| `--tt-color-highlight-red` | `#ffd6d4` | `#6b2a26` | Editor highlight mark | Note editor highlight picker | UI chrome, error state |

The highlight palette is hex because TipTap stores the variable reference in the document; in light mode the tints are pastel, in dark mode saturated darks so inherited ink stays readable.

### Primary
- **Ink / Amber** (`--primary`): ink in light, amber in dark. On `main` the same token carries the primary button, the checked switch, the tooltip fill, editor links and the chat user bubble, so in dark mode all of them are amber.

### Neutral
- **Warm Paper** (`--background`, `--card`, `--popover`, `--muted`, `--secondary`, `--accent`, `--sidebar`): five light steps between L 0.91 and 0.985 at hue 65; in dark, charcoal steps between L 0.16 and 0.26 at hue 60.
- **Warm Ink** (`--foreground` and every `*-foreground`): L 0.22 in light, L 0.96 in dark. `--muted-foreground` (L 0.50 / 0.68) is the secondary ink.
- **Hairline** (`--border`, `--input`): L 0.87 to 0.88 in light; L 0.30 at 60 to 70% alpha in dark.

### Named Rules
**The One Lamp Rule.** Amber (hue 65, chroma 0.14 to 0.15) is the only saturated hue in the token set besides red. It reaches the UI through `--primary` (dark), `--ring`, and `--chart-1`. New code does not write an amber palette class; it uses one of those tokens, or proposes a new token.

**The Red Means Wrong Rule.** `--destructive` marks an error or an action that destroys data. It does not mark recording or liveness.

**The Token Or Nothing Rule.** No colour value outside a `:root`, `.dark` or `@theme` block of `index.css`, and no hex, `rgb()`, `oklch()` or Tailwind palette class (`amber-500`, `white/10`) in new component code. A missing colour is a missing token: propose it.

### Pre-existing exceptions on `main`
These are baseline debt, recorded so nobody copies them. They are not part of the system and new code must not extend them.

- **Palette classes in components** (about 100 uses): the recording beacon, session header pill and title-bar dot use `amber-500`; the recording indicator, session-list live dot and audio player "resume recording" use `red-500`; the status popover and dictation bubble use green/yellow/red/blue/zinc rings and glows (`shadow-[0_0_12px_rgba(…)]`); the update banner uses `emerald`; sync settings, the sync wizard and note warnings use `amber` for warnings; search result badges, transcript speaker chips and the logs panel use per-category palettes; the Windows close button hovers `bg-red-500 text-white`.
- **Overlays**: shadcn dialog, sheet and alert-dialog scrims are `bg-black/80` and `bg-black/50`; the command palette scrim is `bg-black/50` with a 6px blur.
- **Literals in `index.css`** (allow-listed in the manifest): the command palette's selected-row wash (`oklch(0.205 0.004 60 / 8%)` light, `oklch(0.96 0.003 60 / 10%)` dark) and its amber search highlight (`oklch(0.88 0.14 65 / 50%)` light, `oklch(0.72 0.15 65 / 35%)` dark).

## Typography

**Body Font:** the system UI stack (Tailwind's default `--font-sans`: `ui-sans-serif, system-ui, sans-serif`), so SF Pro on macOS and Segoe UI on Windows. No web fonts.
**Mono Font:** `ui-monospace, monospace` (editor and chat code, `font-mono` for timestamps and IDs).
**Keybinds:** `.keybind-display` uses `-apple-system, BlinkMacSystemFont, system-ui`, 0.05em tracking, tabular numerals.

**Character:** native and compact. Hierarchy comes from weight (`font-medium` is the workhorse, `font-semibold` for headings) and ink level (`foreground` vs `muted-foreground`), rarely from size.

### Hierarchy
On `main` there are no custom type tokens; components use Tailwind's default scale.
- **Title** (600, `text-lg` 18/28): dialog and view titles.
- **Body** (400 to 500, `text-sm` 14/20): buttons, inputs, select items, settings rows.
- **UI text** (400 to 500, `text-xs` 12/16): the dominant size, about 260 uses: lists, menus, metadata, badges.
- **Micro** (`text-[11px]`, `text-[10px]`, `text-[9px]`): about 190 arbitrary uses for compact labels, the inline button size and the editor's segment-ref pill (10px). These sit outside the scale; see Known gaps.
- **Editor** (`.tiptap-editor`): h1 1.5rem/700, h2 1.25rem/600, h3 1.1rem/500, h4 1rem/500, paragraphs at line-height 1.65.
- **Chat markdown** (`.ai-chat-markdown`): headings demoted to 0.875 / 0.8125 / 0.75rem at 600, paragraphs at 1.6.

## Layout

Tailwind's default 4px spacing scale, used densely: `gap-2`, `gap-1.5`, `gap-1`, `px-2`, `px-3`, `py-1` to `py-2` and `space-y-2` are the common steps. Controls are 24px (`xs`, `icon-xs`), 32px (`sm`), 36px (default) or 40px (`lg`) tall. The main window is a resizable sidebar plus content split (`react-resizable-panels`); settings cards follow the slot-card layout in [`FRONTEND.md`](./FRONTEND.md). Layering uses `z-10`, `z-20` and `z-50` (all floating layers).

## Elevation & Depth

Flat by default. Structure comes from tone steps (page, sidebar, card, popover) and the hairline border on every element. Shadows appear on controls only as a hint of depth and on floating layers to lift them off the page.

### Shadow Vocabulary
- **Hint** (`shadow-xs`): outline buttons and inputs.
- **Resting card** (`shadow-sm`): `Card`.
- **Floating** (`shadow-md`, `shadow-lg`): dropdown and context menus, popovers, dialogs, the dictation bubble.
- **Palette** (`shadow-2xl`): the command palette.

**The Lift Only When Floating Rule.** In-flow surfaces separate by tone and border; only layers that float over content get `shadow-md` or more.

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
- **Focus:** the same amber 3px ring as buttons.

### Cards / Containers
- **Card:** `bg-card`, `rounded-xl`, border, `shadow-sm`, 24px vertical padding.
- **Settings slot card:** `rounded-lg border p-3`; see [`FRONTEND.md`](./FRONTEND.md).

### Floating layers
- **Popover / dropdown / select / context menu:** `bg-popover`, `rounded-lg` (menus) or `rounded-md`, `border-border/50`, `shadow-lg`, items `rounded-sm` with `accent` focus. Enter and exit with `tw-animate-css` fade and zoom-95.
- **Tooltip:** `bg-primary text-primary-foreground`, `text-xs`, `rounded-md`.
- **Dialog:** `bg-background`, `shadow-lg`, `rounded-lg` from the `sm` breakpoint, over a `bg-black/80` scrim.

### Signature: live and recording indicators
The sidebar recording beacon (amber, pulsing with a ping dot), the session header pill (amber), the always-on-top recording indicator (red ring with glow) and the dictation bubble (`bg-background` capsule, per-state ring colour) are the app's signature status surfaces. On `main` all of them use palette classes, not tokens (see Pre-existing exceptions).

### Motion
No motion tokens exist on `main`. In use: Tailwind `transition-colors`/`transition-all` (150ms default), `tw-animate-css` `animate-in`/`animate-out` for Radix layers (200ms on dialogs), `.view-enter` (150ms ease-out fade and 4px rise), the chat collapsible (200ms open, 150ms close), onboarding slides (200ms ease-out, 24px), the editor checkbox (120ms), and `animate-pulse`, `animate-ping` and `animate-spin` for live and loading states. Nothing honours `prefers-reduced-motion` on `main`.

## Surfaces

Which token family each surface uses on `main`:

| Surface | Tokens |
| --- | --- |
| Main window shell, title bar | `background`, `foreground`, `muted-foreground`, `border`; status dot is palette (amber/red/green) |
| Sidebar, folders, session list | `sidebar`, `sidebar-foreground`, `sidebar-accent(-foreground)`, `sidebar-border`; recording beacon and live dot are palette |
| Session view, transcript | `background`, `foreground`, `muted-foreground`, `accent`; speaker chips are palette |
| Note editor | `.tiptap-editor` on `primary` (links, checked boxes), `muted` (code), `border`, `ring`, `--tt-color-highlight-*` |
| AI chat | `primary` (user bubble, context pill tints), `muted`, `.ai-chat-markdown` on `background` and `border` |
| Command palette | `popover`, `border`, plus the allow-listed selected-row wash and amber highlight literals |
| Settings | `card`, `muted`, `input`, `ring`, shadcn primitives; sync warnings are palette amber |
| Dialogs, sheets | `background`, `border`, `black` scrims (palette) |
| Dictation bubble (overlay window) | `background` capsule, palette state rings and glows |
| Recording indicator (overlay window) | palette red |
| Insight overlay (overlay window) | `card` at 75% (translucent), `muted`, `.ai-chat-markdown.markdown-overlay` |
| Status popover | `popover`, palette green/yellow/red status |

## Do's and Don'ts

### Do:
- **Do** use the token whose role matches: ink on its own surface, `muted-foreground` for secondary text, `accent` for hover and selection, `destructive` for errors.
- **Do** keep neutrals warm: hue 60 to 65, chroma at or below 0.014.
- **Do** use the radius scale (`rounded-sm` / `md` / `lg` / `xl`) and Tailwind's type and spacing scales.
- **Do** propose a token (with a manifest entry and a why) when no existing one fits.

### Don't:
- **Don't** write a colour literal or Tailwind palette class in a component; the existing ones are debt, not precedent.
- **Don't** use `--destructive` or red for recording; don't use `--primary` to mean "live" (it is ink in light mode).
- **Don't** add arbitrary values (`rounded-[7px]`, `text-[13px]`, `duration-[120ms]`, `shadow-[…]`) where a scale step exists.
- **Don't** add a parallel palette (a second neutral hue, a white-alpha ramp) for one surface.
- **Don't** change a token value without a manifest entry, a why and the owner's review.

## Known gaps on `main`

Recorded, not fixed by the lock. Each fix is a token or component change and goes through Changing the system.

- **Light focus ring contrast:** `--ring` light (`oklch(0.68 0.15 65)`) is 2.74:1 on `--background`, below the 3:1 non-text minimum; the default outline at 50% alpha is lower still. Dark is 9.4:1.
- **Light destructive text:** `--destructive` on `--background` is 4.36:1 in light, below 4.5:1 for small error text (6.7:1 in dark). The manifest floors it at 3:1 (non-text) until this is decided.
- **Contrast for translucent tokens** (`--border`, `--input` in dark) is not checked: the test only measures opaque `oklch()` pairs. TODO: composite alpha over the surface before measuring if those pairs need a floor.
- **Type below the scale:** about 190 arbitrary `text-[9px]`/`[10px]`/`[11px]` uses.
- **No reduced-motion handling.**
- **Inert tokens:** `--chart-1` to `--chart-5`, `--sidebar-primary(-foreground)` and `--sidebar-ring` have no consumers.

## Changing the system

The system on `main` is locked. Any token add, change or remove follows these steps, in the same PR:

1. **Edit `index.css`.** Colour values go only in `:root` (light) and `.dark` (dark) blocks; Tailwind names go in `@theme inline` as `--color-<name>: var(--<name>)`.
2. **Update the manifest.** In `apps/desktop/design-tokens.manifest.json`, add or edit the token's entry: its value in every block it appears in, a `why` (the problem it solves and why an existing token would not do) and a `decision` (the PR number or owner decision it came from). Removing a token removes its entry. A colour that is deliberately the same in both themes goes under `singleTheme` with the reason. A colour literal that cannot be a token goes in `literalAllowList` with a why.
3. **Update this file.** Add or edit the token's row in the colour table (light, dark, role, allowed and banned uses) and any rule or surface it affects. The test checks the table's values.
4. **Run `pnpm check`.** `design-tokens.test.ts` names every mismatch and how to fix it.
5. **Ask for the owner's review.** CODEOWNERS routes `index.css`, this file and the manifest to the owner; link the justification in the PR template's design-token line.

A token change without a `why` is not reviewed. A manifest entry with no `why` and `decision` must match `apps/desktop/design-tokens.baseline.json`, the frozen list of tokens and values at the lock; the test fails a token that is new or changed without both.
