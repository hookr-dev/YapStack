# Content guide — yapstack.app

How to write pages for the site. The schema in `src/content.config.ts` enforces the frontmatter below; `pnpm web:check` and `pnpm web:build` fail on a violation and name the file and field.

## Facts and voice

- Describe the code on `main` as current: it is the release the site goes live with. No "next release" variants or badges.
- Never claim: speaker diarization or speaker names, mobile apps, Linux, calendar/Obsidian/MCP integrations, meeting auto-detection, or anything still on the roadmap.
- Exact facts copy gets wrong: dictation inserts text by pasting through the clipboard (it replaces what you had copied); closing the window hides it to the tray; "You"/"Other" come from mic vs system audio, not speaker identification; Rewind's buffer is in memory, discarded unless used, 1/2/5 (default)/10 minutes, shortcut ⌘⌥R / Ctrl+Alt+R.
- No testimonials, user or star counts, ratings, or benchmarks other than those in CHANGELOG/ADRs, attributed precisely ("on an M5 Pro").
- Free, AGPL-3.0-only, alpha: say so near any download.
- Plain, specific, short paragraphs. No hype words.

## Files

`src/content/<collection>/<slug>.mdx`, collections: `features`, `platforms`, `alternatives`, `useCases`, `guides`, `pages`.

The URL comes from frontmatter `path` (e.g. `/features/rewind/`), not the file name. Two entries with the same `path` fail the build. Hub pages (`/features/`, `/use-cases/`, `/alternatives/`, `/guides/`) are entries in `pages` with `listing: features | useCases | alternatives | guides`: the hub renders its intro body, then that collection's entries ordered by `order`.

Special paths in `pages`: `/404/` (copy for the not-found page) and `/changelog/` (title, description and intro above the release list). `/` is the homepage and is not a content entry.

The site changelog is curated in `src/data/changelog.ts`, not read from `CHANGELOG.md`, and must be updated with every release: per release, 1–5 plain-language highlights, a note for anything users must act on, and one "Bug fixes and improvements" list; leave out CI, build, dependency, developer-only and internal items (the header comment in that file has the rules).

Every `.md`/`.mdx` file in a collection folder is loaded and validated, including files whose name starts with `_`. Keep drafts out of `src/content/`.

## Frontmatter (all collections)

| Field | Type | Rule |
| --- | --- | --- |
| `title` | string | ≤ 60 chars. The `<title>` and OG title. |
| `description` | string | ≤ 155 chars. Meta description. |
| `h1` | string | The page heading (also the OG image heading). |
| `lede` | string | 1–2 sentences under the H1. |
| `primaryKeyword` | string | |
| `keywords` | string[] | 5–10. Meta keywords. |
| `path` | string | Leading and trailing slash, lowercase, `a-z0-9-` segments. |
| `order` | number | Sort order in menus, hubs, footer. |
| `navLabel` | string | ≤ 28 chars. Menus, cards, breadcrumbs. |
| `summary` | string | ≤ 90 chars. Cards, mega menu, OG image sub-line, `llms.txt`. |
| `icon` | string | A [lucide](https://lucide.dev/icons) name in kebab-case (`history`, `mic`, `shield-check`). Unknown names fail the build. |
| `group` | `capture` \| `dictation` \| `ai` \| `notes` \| `desktop` | Features only: mega-menu column and hub band. Missing = `desktop`. |
| `screenshot` | `session` \| `ai-chat` \| `dictation` \| `rewind` \| `search` | Hero image, light/dark automatic. |
| `demo` | see demo names below | Animated recreation shown beside the hero copy. |
| `badge` | string | ≤ 24 chars, e.g. "Optional", "Self-hosted", "Apple Silicon". |
| `faq` | `{q, a}[]` | 3–6. Rendered as an accordion + FAQPage JSON-LD. `a` may contain inline markdown links. |
| `related` | string[] | 3–6 internal paths. "Related" cards at the end of the page. |
| `cta` | `{heading, body}` | Copy for the download block at the end (and for `<Download />` in the body). |
| `updated` | `YYYY-MM-DD` | Use `2026-11-06`. |
| `ogType` | `website` \| `article` | Optional. Guides default to `article`. |
| `listing` | collection name | `pages` hubs only. |
| `noindex` | boolean | 404 only. |

### `alternatives` only

| Field | Type | Rule |
| --- | --- | --- |
| `competitor` | string | Display name, e.g. "Otter.ai". |
| `comparison` | `{row, yapstack, competitor}[]` | 6–12 rows, factual, neutral. Rendered by `<CompareTable />`. |
| `competitorCheckedOn` | `YYYY-MM-DD` | `2026-11-06`. Shown in the hero note, the table note and the sources section. |
| `sources` | `{label, url}[]` | Public sources for every competitor fact. Rendered as a numbered list with a fair-comparison note after the body. |

## How the templates use the frontmatter

- **Hero:** breadcrumbs (Home › hub › page), H1, lede, a meta row (default shortcut chips for feature pages, from `FEATURE_SHORTCUTS` in `src/config/site.ts`, plus `badge`), and actions (Download + a link back to the hub). `screenshot` shows wide below the hero copy; `demo` sits beside it.
- **No duplicate visuals:** if the body also embeds `<Screenshot name="X">` or `<Demo name="X">` for the same name as the frontmatter, the hero shows it (using the body's `caption`) and the body copy is skipped. So it is fine to keep a contextual `<Demo>` in the body; its caption moves to the hero.
- **Body:** reading measure ~68ch, sticky "On this page" TOC on wide screens built from `##` headings (guides also list `###`). Headings that start with a number ("## 1. Install") get a step marker.
- **After the body:** FAQ, then "Related" cards from `related` (paths already shown by a `<FeatureLinks>` in the body are left out), then the download block — unless the body already contains `<Download />`.
- **Alternatives** additionally render a CompareTable before the body if the body doesn't place `<CompareTable />` itself, and the sources section after it.
- **Platforms** (`/mac/`, `/windows/`) get a platform-specific download button and the system requirements note.
- **JSON-LD:** Organization everywhere; BreadcrumbList on every non-home page; FAQPage when `faq` exists; TechArticle on guides; ItemList on hubs; SoftwareApplication on `/download/`, `/mac/`, `/windows/` (and the homepage).
- **OG image:** generated per page from `h1` + `summary` at `/og/<path>.png`.

## MDX body

Plain markdown with `##` and `###` (no `#`: the template renders the H1). Short paragraphs, lists, tables and fenced code blocks are styled. Internal links are root-relative with a trailing slash (`/features/rewind/`). **Do not import anything**; these components are available everywhere:

```mdx
<Screenshot name="rewind" caption="..." />
```
Real app screenshot, framed, light/dark automatic, lazy-loaded. `name`: `session | ai-chat | dictation | rewind | search`. If the caption doesn't mention it, "Fictional demo workspace." is appended. Optional `alt` overrides the built-in description.

```mdx
<Demo name="rewind" caption="..." />
```
Animated HTML recreation of a real app surface. Names: `transcript`, `rewind`, `dictation`, `citations`, `palette`, `privacy`, `tray`, `insights`, `sync`, `waveform`, `providers`, `shortcuts`. Each has a default caption; demos that show made-up content append "Fictional demo." Without JS or with reduced motion, the demo shows its final frame.

```mdx
<Callout kind="note|privacy|alpha|tip" title="...">markdown</Callout>
```

```mdx
<Kbd mac="⌘⌥R" win="Ctrl+Alt+R" />
```
Shows the visitor's OS (macOS when unknown). Mac strings are split per glyph (`⌘⌥R` → three keys) unless they contain `+`; Windows strings split on `+`. Either prop may be omitted.

```mdx
<FeatureLinks paths={["/features/rewind/", "/features/voice-dictation/"]} />
```
A row of link cards (icon, `navLabel`, `summary`, `badge`). Unknown paths are skipped with a build warning. Optional `heading`.

```mdx
<Download />
```
macOS + Windows buttons to GitHub Releases latest, "Alpha · free · open source · AGPL-3.0", link to `/download/`. Uses the entry's `cta` for heading/body; optional `heading`/`body` props override.

```mdx
<CompareTable />
```
Alternatives only: renders `comparison` with the checked-on date.

## Checklist before you hand off

- `pnpm web:check` and `pnpm web:build` pass.
- Every internal link and `related`/`FeatureLinks` path exists (the build warns `[content] … links to …` otherwise).
- Captions on anything showing data say "Fictional demo workspace." (screenshots) or "Fictional demo." (demos); the components add it when missing.
