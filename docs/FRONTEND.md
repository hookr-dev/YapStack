# Frontend Guide

Tailwind tokens, component inventory, framework stack, and the UX interaction language used in YapStack's desktop app.

Scope: `apps/desktop/src/**`. For backend/transcription, see [`ARCHITECTURE.md`](./ARCHITECTURE.md); for how the AI chat reads from this UI, see [`AI_CONTEXT.md`](./AI_CONTEXT.md).

---

## Tailwind v4 + Design Tokens

Styling is [Tailwind v4](https://tailwindcss.com) with **config-in-CSS**. There is no `tailwind.config.*` file — everything lives in [`apps/desktop/src/index.css`](../apps/desktop/src/index.css).

- `@import "tailwindcss"` loads the engine.
- `@theme inline { ... }` declares `--color-*` and `--radius-*` variables bound to the runtime CSS custom properties. Tailwind utility classes (`bg-background`, `text-foreground`, `rounded-lg`, …) resolve to these variables.
- `@custom-variant dark (&:is(.dark *))` is the dark-mode selector. Toggle by adding/removing `.dark` on a root ancestor.

### Color palette

All colors use [OKLch](https://oklch.com). Runtime values are defined twice: once on `:root` (light), once on `.dark`. Do not inline hex values in components — always consume the tokens.

The design system is locked: [`DESIGN.md`](./DESIGN.md) gives every token's light and dark value, role, allowed and banned uses, and the steps to change one. Any token add, change or remove needs an entry in `apps/desktop/design-tokens.manifest.json` with a `why` and the owner's review; `src/design-tokens.test.ts` fails `pnpm check` otherwise.

| Group | Tokens |
| --- | --- |
| Surface | `--background`, `--foreground`, `--card`, `--card-foreground`, `--popover`, `--popover-foreground` |
| Primary | `--primary`, `--primary-foreground` |
| Secondary / muted / accent | `--secondary`, `--secondary-foreground`, `--muted`, `--muted-foreground`, `--accent`, `--accent-foreground` |
| Destructive | `--destructive` |
| Status | `--ready`, `--capture`, `--listening` |
| Record | `--record` |
| Chat and transcript bubbles | `--chat-bubble`, `--chat-bubble-foreground` |
| Note editor accent | `--note-accent`, `--note-accent-foreground` |
| Categories (speakers, result kinds) | `--category-1` … `--category-4` |
| Scrim | `--overlay` |
| Form | `--border`, `--input`, `--ring` |
| Charts | `--chart-1` … `--chart-5` |
| Sidebar | `--sidebar`, `--sidebar-foreground`, `--sidebar-primary`, `--sidebar-primary-foreground`, `--sidebar-accent`, `--sidebar-accent-foreground`, `--sidebar-border`, `--sidebar-ring` |

### Color rules

- **Primary is ink.** `--primary` is near-black in light and near-white in dark. Primary buttons, the switch, slider, progress and tooltip look the same in both themes and carry no hue (owner ruling 1, 2026-12-04: dark-theme controls stay near-white).
- **Amber means capture in progress.** `capture` is for a recording session or an active dictation: dots, rings and tints on presence surfaces. Never use amber for warnings, badges, categories, focus or emphasis. The other ambers are the dark-mode chat bubble and note editor accent below.
- **Red means error, or Record.** `destructive` is for failures and destructive actions. `record` is the red of the Record action: the session header's recording timer and stop pill, the menu-bar panel's Record dot and Stop button, and Resume recording in the audio player (owner ruling 5). The session list's live dot stays `capture`. It is its own token so the Record control can be tuned without touching errors. No other live-recording surface uses red.
- **Chat and transcript bubbles keep their own colour.** `chat-bubble` and `chat-bubble-foreground` fill the user's messages in the AI chat and the mic ("you") bubbles in the transcript, with their highlight rings: ink in light, amber in dark. The transcript's "Processing prior audio" dot, the "Jump to current" button and the chat context pills use it too (owner ruling 1). They don't follow `primary`.
- **The note editor keeps its own accent.** `note-accent` and `note-accent-foreground` colour links and checked task-list checkboxes in the note editor (and the checkbox hover border): ink in light, amber in dark. They don't follow `primary`.
- **Ready is green.** When Rewind is on and nothing is wrong, the status dot is `ready`, a calm green, beside the word Ready; the tooltip or status card says what Rewind is keeping (owner ruling 2026-12-04: green Ready dot restored). `ready` is for that dot and its matching glyph only: never warnings, buttons, text or fills. Live traces and Rewind's fill stay `listening`, a neutral ink with no pulse. Working states (loading, transcribing, saving) use `muted-foreground`, optionally with `animate-pulse` or a spinner.
- **No success hue.** Brief outcomes such as Pasted or Copied are ink (`foreground`). The `success` token was deleted (owner ruling 6); `ready` is the one green and means only on-and-healthy.
- **Warnings are ink with an icon.** A warning is `foreground` text with an `AlertTriangle` or `ShieldAlert` on a neutral surface (the default `Alert`, or `bg-muted/40`). A failure is `destructive`. There is no warning hue (owner ruling 7).
- **Categories use the category set.** Speakers and search-result kinds use `category-1` … `category-4` (blue, green, rose, teal) as text or a `/10`–`/15` tint with a `/30` border. None is amber (owner ruling 7).
- **Focus is neutral.** `--ring` is neutral ink in both themes and no surface overrides it (owner ruling 2).
- **Scrims use `overlay`.** Dialog, sheet and palette scrims are `bg-overlay/<alpha>`, warm charcoal in both themes. This is the recommended option; the owner has not ruled on it yet.
- Color is never the only signal. Status text sits next to the dot or ring, and amber or green text on a light surface fails contrast, so labels stay `text-foreground` or `text-muted-foreground` beside an amber or green dot. `record` is dark enough in light (about 4.5:1 on its own 15% tint) to be used as text.
- No inline `rgba()` glows or `border-white/[…]` on overlays. Use `border-border` and the shadow scale.

### Type floor

The menu-bar panel uses the app's scale, not a menu-specific one, so it reads as the same app on both platforms. `cn()` knows `2xs` as a font size.

Nothing renders below **11px**. `text-2xs` (11px, in `@theme`) is the smallest size, for badges, kbd hints and tabular meta. `text-xs` (12px) is secondary text, `text-sm` (14px) is body. Don't add `text-[9px]` or `text-[10px]`; carry hierarchy with color and weight instead.

### Motion

`--duration-state` (200ms) and `--ease-state` live on `:root`. State changes such as a label or ring swap use `transition-colors duration-(--duration-state) ease-(--ease-state)`; CSS animations use `var(--duration-state) var(--ease-state)`. Under `prefers-reduced-motion: reduce` the duration is 0ms, so anything on the token stops animating with no extra code.

### Design lint

A local ESLint plugin in [`apps/desktop/eslint-rules/`](../apps/desktop/eslint-rules) enforces these decisions. Its rules run at `warn` for now. Each rule has a `RuleTester` case in `rules.test.js`.

| Rule | Decision |
| --- | --- |
| `yapstack/no-raw-color` | No hex, `rgb()` or `hsl()` in `className`, `style`, `cn()`/`clsx()`/`cva()` strings, or in any Tailwind arbitrary value. Use a token. |
| `yapstack/no-tiny-text` | No arbitrary font size below 11px (`text-[10px]`). 11px is the type floor. |
| `yapstack/no-raw-error-toast` | A `toast.error()` title never reads an error's `.message`. Write a plain sentence and keep the raw detail out of the title. |
| `yapstack/require-disable-reason` | Every `eslint-disable` comment says why, as `-- reason`. |

### Radius scale

One base, everything else calc'd off it:

```css
--radius: 0.625rem;     /* base */
--radius-sm:  calc(var(--radius) - 4px);
--radius-md:  calc(var(--radius) - 2px);
--radius-lg:  var(--radius);
--radius-xl:  calc(var(--radius) + 4px);
--radius-2xl: calc(var(--radius) + 8px);
--radius-3xl: calc(var(--radius) + 12px);
--radius-4xl: calc(var(--radius) + 16px);
```

Change `--radius` in `:root` to retheme corner rounding globally.

### Dark mode

Class-based. The toggle lives on the Zustand settings store (`stores/appStore.ts::settings.theme`) and is applied by adding `.dark` to `<html>`. Per-token overrides for dark mode are the only things that matter — consuming components don't branch on theme.

---

## Component Inventory

All 25 shadcn-style primitives live under [`apps/desktop/src/components/ui/`](../apps/desktop/src/components/ui). Each wraps a Radix primitive (or thin utility) and consumes design tokens:

| File | Purpose |
| --- | --- |
| `alert-dialog.tsx` | Destructive confirmation (delete, etc.) |
| `alert.tsx` | Inline banners (info / warn / error) |
| `badge.tsx` | Compact status chip |
| `button.tsx` | Primary button variants (CVA-driven) |
| `card.tsx` | Surface container (`bg-card`) |
| `collapsible.tsx` | Used by `FloatingChatBar` expand/collapse |
| `command.tsx` | `cmdk` wrapper for the search palette |
| `context-menu.tsx` | Right-click menus (session rows, folders) |
| `dialog.tsx` | Modal surface (folder CRUD, settings sub-flows) |
| `dropdown-menu.tsx` | Button-triggered menus |
| `input.tsx` | Single-line text field |
| `label.tsx` | Form label primitive |
| `popover.tsx` | Non-modal floating content |
| `progress.tsx` | Download / backfill progress bars |
| `resizable.tsx` | `react-resizable-panels` wrapper (transcript ↔ editor split) |
| `scroll-area.tsx` | Custom-scrollbar container |
| `select.tsx` | Dropdown select (model / language / device pickers) |
| `separator.tsx` | Horizontal / vertical rule |
| `sheet.tsx` | Side drawers |
| `slider.tsx` | Volume, VAD threshold, playback speed |
| `sonner.tsx` | Toast provider |
| `switch.tsx` | Boolean settings (diarization, theme, etc.) |
| `tabs.tsx` | Settings panel tabs |
| `textarea.tsx` | Multi-line text field |
| `tooltip.tsx` | Hover / focus tips |

**Adding a new primitive:** prefer `npx shadcn add <name>` so the wrapper inherits the project's token conventions. Hand-rolling is fine for app-specific composites (e.g. `ContextPill` and `ChatModelPill` under `components/chat/`, `ModelPicker` under `components/ai/`) — those don't belong in `ui/`.

### Settings item lists

A settings page that holds a list of configurable things (dictation slots, live insights) shows them as a compact list inside one `SettingsSection` card. The parts live in [`ItemList.tsx`](../apps/desktop/src/components/settings/ItemList.tsx); `SlotItem` in `DictationTab.tsx` and `InsightItem` in `InsightCard.tsx` use them. Build any new list from the same parts so the pages read as one family.

- **Row** (`ItemRow`). The whole row is one button (`aria-expanded`, `aria-controls`) that opens the item. It shows the name (14px medium), a muted 12px summary of the item's choices in the order they apply, a trailing hint (a shortcut as `KbdKeys`, "No shortcut", or "Default"), and a chevron. Items are separated by the section's hairline.
- **Editor.** Opening a row shows its fields in place, in a `bg-muted/50` well (`px-4 py-1.5`) under the row. The item bleeds across the card's padding (`-mx-4`), so its hairline, the row's hover fill and the well all run edge to edge and the card clips them to its corners. The open item's body is set apart by tone rather than by another border or card. Controls in the well are 12px (see the amendment under Settings rows); the well sets that, not the primitives. Settings that only apply to one choice sit in the well under it (an insight's custom cadence knobs under How often). One item is open at a time (`useItemList` in `useItemList.ts`). Fields are `ItemField`s: settings rows at a tighter `py-2`, labels still 14px. Fields follow the order the user decides them in. The name comes first (`ItemNameField`: selected once on add, an emptied name goes back to the old one).
- **Long text** (`ItemPromptField`). A captioned prompt spans the well at 12px on `bg-card`, starts at three lines, grows with its text and scrolls past `max-h-32`.
- **Delete** (`ItemDeleteButton`). The last line of the editor is a labelled `inline-destructive` "Delete <noun>" button, always confirmed in the in-app `AlertDialog` (never `window.confirm`, which the dialog plugin makes async). Pass `disabledReason` to block a delete and say why.
- **Add.** The section footer's button (`data-item-add`) adds an item, opens it and focuses its name. After a delete, focus moves to the next item's row, or to the add button; a cancelled delete returns focus to the Delete button. An empty list says what an item is for.
- **Search.** Give each field `field="…"` (`data-item-field`) and an index entry with `item: { list, field }`. Picking it opens the list's default or first item (`useItemList(listId, revealId)`) and lands on that field.

### Settings rows

Every settings page is built from `SettingsSection` and `SettingRow` in [`SettingRow.tsx`](../apps/desktop/src/components/settings/SettingRow.tsx). Page content is `text-sm` (14px), like the main window: row labels are 14px, the description under a label is one muted `text-xs` (12px) line, and section headings are 14px semibold in `foreground`. A page has two to five groups, most-used first, with rare or technical rows in its one `AdvancedFold`. Labels and buttons use sentence case.

**Amendment (owner, 2026-12-05):** row labels and controls are 14px; dense item editors (slots, insights) use 12px controls and prompts. The shared primitives (`SelectTrigger size="xs"`, `Input density="compact"`, `Button size="compact"`, `ModelPicker variant="field"`) stay at `text-sm`, and `SegmentedControl` inherits the row's size; `ui/control-text-size.test.tsx` fails if one of the four changes.

**Layout.** A page sits in one centred column (`max-w-170`, 680px, with `px-6` gutters) that keeps its place at any window width; it never stretches or hugs the left edge. The page column owns the 32px gap between its groups (`flex flex-col gap-8`), so sections, folds and footnotes carry no outer margin and a wrapper around a section can't change the gap. Each `SettingsSection` is a titled group: its heading and description sit above a `card` surface (`rounded-lg border bg-card px-4`), and its rows are separated by hairlines. Every row on a page belongs to a section, including a page's master switch and the rows in an `AdvancedFold` (put them in an untitled section). An `inset` row is a dependent of the row above it and joins it with no hairline between; it keeps the same left edge as every other row. A section nested in another section draws no card of its own: it is a titled run inside the outer card. Labels and descriptions sit left, controls right-aligned in the row.

**Nav.** The settings nav is built from the main sidebar's parts, so the two read as one family: `SidebarHeader` (the YapStack mark, which goes home to All Sessions) and `SidebarSectionLabel` from [`SidebarParts.tsx`](../apps/desktop/src/components/SidebarParts.tsx), and `sidebarRowClass` from [`sidebar-row.ts`](../apps/desktop/src/components/sidebar-row.ts) for every row. The search field sits under the header; the pages sit under a "Settings" label where the main sidebar lists folders; Advanced and About sit in the footer where the main sidebar keeps its Settings row. Nav rows are 12px like the main sidebar's; the 14px rule is for the settings rows themselves.

### Settings search

The search field at the top of the settings nav (⌘F inside Settings) reads a hand-written index, [`settings-index.ts`](../apps/desktop/src/components/settings/settings-index.ts). Each entry names a page, a title, synonyms (including the technical words the pages no longer show) and whether the row sits behind the page's Advanced fold. The row renders `data-setting-id` with the entry's id.

Picking a result opens the page, forces that page's `AdvancedFold` open through the `OpenAdvancedFolds` context (`open-advanced-folds.ts`) when the row is inside one, scrolls the row into view, focuses its first control and tints it for a moment (`[data-setting-revealed]` in `index.css`). Nothing about the fold is persisted.

**Adding a control:** put it inside a row that has a `data-setting-id`, or give it a new row and add an entry to the index. `SettingsPanel.test.tsx` renders every page with its folds open and fails on any control outside an indexed row, and on any index entry with nothing mounted.

### Tiptap + chat markdown

Rich-text styling lives in `@layer components` of `index.css`:

- `.tiptap-editor` — headings, lists, blockquotes, code, task lists, segment-ref pills (`span[data-segment-ref]`), link hover, highlight `<mark>`. Themed checklist checkboxes (`note-accent` fill, contrast checkmark, focus-visible ring, first-line alignment) and a 5-color highlight palette (yellow/green/blue/purple/red) stored as CSS variable references so highlights re-theme automatically across light/dark. Used by `NoteEditor`.
- `.ai-chat-markdown` — smaller type scale, compact margins. Used by the chat response bubble. Headings are intentionally demoted in size (`h1` → `0.875rem`) and the system prompts tell the model to prefer `**bold**` over `#` headings.

**Toolbar / bubble-menu split** mirrors Notion / Linear / Novel:

- **Static toolbar** holds block-level formatting — heading dropdown (shows the active level: H1 / H2 / Normal), lists, blockquote, code block, link.
- **Selection bubble menu** is scoped to inline marks — bold, italic, underline, strike, code, highlight, link. Floating UI's `flip` / `shift` use the editor's contenteditable as the boundary so the bubble can't land on the toolbar above or the floating chat bar below; renders at `z-50` so it sits above other floating UI.
- Both surfaces re-render on selection changes via `useEditorState` and gain an accent underline when their mark/block is active, so cases like "bold persists on a new line" are visible.

**In-editor shortcuts.** Command palette (⌘K), sidebar (⌘\\), settings (⌘,), filter switches (⌘1/⌘2), new note (⌘N), stop recording (⌘.), toggle chat (⌘J), and pin (⌘D) fire while the editor has focus. Escape and ⌘⌫ still defer to the editor. The default sidebar binding is **⌘\\** (not ⌘B) so it doesn't fight Tiptap's bold binding inside notes.

---

## Framework & FE Preferences

React 19.0 + TypeScript 5.7 on Vite 6. Single Zustand store for UI state; SQLite for everything persisted.

### Libraries (from [`apps/desktop/package.json`](../apps/desktop/package.json))

| Concern | Library | Notes |
| --- | --- | --- |
| UI framework | `react@19` / `react-dom@19` | Strict mode + React Compiler compatible. |
| Language | `typescript@5.7` | `tsc --noEmit` in `pnpm check`. |
| Build | `vite@6` + `@tailwindcss/vite@4` | No Webpack, no Next. |
| State | `zustand@5` with `persist` | Single global store at `stores/appStore.ts`. **No React Query / SWR.** |
| DB | `@tauri-apps/plugin-sql@2` | Authoritative for session / segment / note / folder / chat / dictation writes. |
| Routing | — | Client-side view state on the Zustand store. `appStore.navigateTo()` switches between `"note-list" \| "note-detail" \| "settings"`. |
| Rich text | `@tiptap/*@3.19` | starter-kit + bubble-menu, highlight, link, placeholder, task-item, task-list, typography, underline, markdown. |
| Markdown display | `marked@17`, `react-markdown@10` | `marked` in `markdownToBasicHtml` for AI → Tiptap conversion; `react-markdown` for chat bubbles. |
| Drag-drop | `@dnd-kit/core`, `@dnd-kit/sortable`, `@dnd-kit/utilities` | Folder reorder + session-to-folder drop. |
| Command palette | `cmdk@1.1` | `components/SearchCommand.tsx`. |
| Split panes | `react-resizable-panels@4.6` | `NoteDetailView`, `AppLayout`. |
| Toasts | `sonner@2` | Used for undo toasts on AI tool calls. |
| Drawers | `vaul@1.1` | Used by dictation history. |
| Icons | `lucide-react@0.563` | Every icon across the app — do not mix icon sets. |
| Class utils | `class-variance-authority`, `clsx`, `tailwind-merge` | CVA for button/badge variants, `cn()` utility for merging. |
| HTML safety | `dompurify@3` | Sanitizes AI-authored HTML before it hits Tiptap. |
| OpenAI client | `openai@6` | Used against OpenAI, Anthropic and Gemini (their OpenAI-compatible endpoints), OpenRouter, and any compatible endpoint (see `LOCAL_LLM.md`). |
| Audio visualizer | `react-audio-visualize` | Waveform on the audio player. |

### Tauri plugins

`@tauri-apps/plugin-{sql, dialog, fs, global-shortcut, http, opener, process, updater}@2` plus `@tauri-apps/api@2.10`. All backend IO flows through these — the frontend does not do raw network calls for app data.

### Testing

`vitest@4` + `@testing-library/react@16`, `jsdom@27`. Tauri commands are stubbed via [`apps/desktop/src/test/tauri-mocks.ts`](../apps/desktop/src/test/tauri-mocks.ts). See [`PRINCIPLES.md`](./PRINCIPLES.md) for testing posture.

---

## UX / Interaction Language

### Keyboard shortcuts

Registry: [`apps/desktop/src/lib/shortcuts.ts`](../apps/desktop/src/lib/shortcuts.ts) — `SHORTCUTS` array. Customization via `getBinding(id, overrides)`. Event normalization via `eventToBinding()` (in-app) and `eventToGlobalBinding()` (Tauri plugin-global-shortcut format).

Two-tier dispatch:

1. **Global** (`isGlobal: true`) — handled by `tauri-plugin-global-shortcut`; fire even when the app is unfocused. Registered in `useGlobalShortcuts` in `App.tsx`.
2. **In-app** — DOM keydown listener on the window, routed through `useKeyboardShortcuts` in `AppLayout`. Suppressed while `shortcutCaptureActive.current === true` (rebinding mode).

Defaults (Mac bindings shown; `mod` = ⌘ on Mac, Ctrl elsewhere):

| ID | Default | Category | Scope |
| --- | --- | --- | --- |
| `global.new-session` | ⌘⌥N | Recording | Global |
| `global.new-session-backfill` | ⌘⌥R | Recording | Global |
| `global.stop-recording` | ⌘⌥S | Recording | Global |
| `global.new-note` | ⌘⌥. | Recording | Global |
| `command-palette` | ⌘K | Navigation | In-app |
| `toggle-sidebar` | ⌘\ | Navigation | In-app |
| `open-settings` | ⌘, | Navigation | In-app |
| `go-back` | Esc | Navigation | In-app |
| `filter-all` | ⌘1 | Navigation | In-app |
| `filter-pinned` | ⌘2 | Navigation | In-app |
| `new-note` | ⌘N | Editor | In-app |
| `stop-recording` | ⌘. | Recording | In-app |
| `toggle-chat` | ⌘J | Editor | In-app |
| `pin-session` | ⌘D | Editor | In-app |
| `delete-session` | ⌘Backspace | Editor | In-app |

Dictation shortcuts (hold-to-talk) live per-slot on the settings store, not in `SHORTCUTS` — each slot carries its own `keybind` string and the dispatcher treats them as `isDictation: true`.

### Interaction patterns

- **Command palette** — ⌘K opens `SearchCommand` (`cmdk`). Searches session titles, notes, transcripts, dictations and folder names. Results come best first whatever their type (the badge says which). For up to three significant words, those with only some of them follow under "Some words match"; a longer query gets one list. Typing "stats" puts the Stats page first. No tags today; see [`AI_CONTEXT.md`](./AI_CONTEXT.md) § Tags (pending).
- **Stats page** — `components/stats/StatsPage.tsx`, from the sidebar, the palette or Dictation History. Its marks are neutral (`--chart-5`), because amber means recording or dictating. A shade is never the only carrier: each day's count is in its name, its tooltip and, for one week, under the mark. Over four weeks, each row ends with that week's words.
- **Session stats** — `components/stats/SessionStatsButton.tsx`, a popover from the length and segment count in the header of a finished recording. The ··· menu and the palette open it with the event `yapstack:open-session-stats`. Esc closes it before going back. Without a share it says why in one sentence, so the button opens for every finished recording. "Your usual" leads to its row on the Stats page, which then has a Back to the session (`ListFilter.backToSession`).
- **Floating chat bar** — ⌘J toggles, also triggered by the custom event `yapstack:toggle-chat`. Collapse animation is CSS-driven (see `[data-slot="collapsible-content"]` in `index.css`).
- **Split pane (`NoteDetailView`)** — transcript left, editor right for completed sessions; full-width editor for manual notes. Resize state is **not persisted** across sessions — intentional (see `PRINCIPLES.md` on avoiding speculative persistence).
- **Transcript list (`ChatView`)** — virtualized with `@tanstack/react-virtual`: only rows near the viewport are mounted, built from the flat row model in `components/transcript/rows.ts` (segment, speaker-header and backfill-divider rows, each with a stable key). The segment being edited (`editingSegmentId`) and the row holding focus stay mounted wherever the viewport is, because the contentEditable and the D4 edit guard live in the row. Scroll anchoring is key-based (the virtualizer's `anchorTo: "end"`): an insert keeps the row being read in place, and a viewport at the bottom stays at the bottom. Anything that needs every row (drag-select, playback follow) reads the virtualizer's measurements, not the DOM. Tests that render the transcript need the opt-in jsdom layout in `src/test/virtual-layout.ts`.
- **Drag-drop** — `@dnd-kit` with mouse + keyboard sensors. Sessions → folders, folders reorder within the sidebar. Branch conflicts (dropping a session into both an ancestor and a descendant folder) are detected by `findBranchConflicts()` in `folder-tree.ts`.
- **Citations** — AI output containing `[[seg:ID]]` is converted to `<span data-segment-ref …>` via `convertCitationsToSegmentRefs()` in `ai-tools.ts`. The pill shows `MM:SS`; clicking seeks the audio player.
- **Tool feedback** — AI tool calls surface as `sonner` toasts with a 10 s undo window. `executeTool` + `undoToolCalls` in `ai-tools.ts` handle both sides.
- **Dictation bubble** — separate Tauri window (NSPanel on macOS). Floats above all spaces while dictation is active; shows listening → transcribing → processing → done states. On a built-in notched display it isn't used: the notch's wings show the dictation, with the slot's name in a bottom hat below the notch.
- **Ambient surface** — the notch, menu-bar pill or taskbar pill is the one recording indicator outside the app. While live insights are docked it hangs them in a drawer under the wings; the drawer folds, peeks on hover, and breaks away into the **Insight card**, a separate window dragged by its header and docked back from its button or by dropping it near the notch or taskbar. Only the drawn shape takes the pointer.

### Overlay windows

The dictation pill and the Insight card are real Tauri WebviewWindows. On macOS they are converted to NSPanels (`tauri-nspanel`) so they float non-activating at the `MainMenu` panel level. On other platforms, `visibleOnAllWorkspaces: true` in `tauri.conf.json` gives the equivalent behavior. Frontend always calls `commands.showOverlayPanel(label)` / `commands.hideOverlayPanel(label)` — don't branch on platform in component code.

---

## Conventions

- **Token discipline.** No inline hex. If you need a new color, propose a token in `index.css` with a manifest entry and a why — see [`DESIGN.md`](./DESIGN.md) § Changing the system.
- **One icon set.** `lucide-react` throughout. Don't import emoji, heroicons, or inline SVGs for iconography.
- **State locality.** Component-local state first; reach for the Zustand store only for cross-component or persisted state. Derived state belongs in selectors, not effects.
- **DB reads are async.** There is no query cache. If you're reading the same data in two components, lift it into the store or into a single parent — don't double-fetch.
- **Serialize segment writes.** Live and backfill both write segments; race protection lives in the `segmentQueueTail` promise queue in `stores/appStore.ts`. Don't bypass it.
- **DTOs for types.** Types sent across the Tauri boundary are generated into `src/lib/types.ts` by Specta. Do not hand-edit that file — change the backend DTO in `apps/desktop/src-tauri/src/commands/` and regenerate.

See [`PRINCIPLES.md`](./PRINCIPLES.md) for deeper design, testing, and coding rationale.
