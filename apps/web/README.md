# @yapstack/web — yapstack.app

The marketing site for YapStack: Astro 7 (static output) + Tailwind v4, MDX content collections, vanilla TypeScript islands. Hosted on Cloudflare Workers (static assets). Licensed AGPL-3.0-only like the rest of the repo.

- Content (pages, features, comparisons, guides) lives in `src/content/` and follows **[CONTENT_GUIDE.md](CONTENT_GUIDE.md)**. Product facts describe the code on `main` (the release the site ships with).
- Design direction: `PRODUCT.md` and `DESIGN.md`. The site is a separate brand surface with its own palette and type; the app's locked system is `docs/DESIGN.md`.

## Commands

From the repo root (or `pnpm <script>` inside `apps/web`):

| Command | What it does |
| --- | --- |
| `pnpm web:dev` | Dev server (`astro dev`). Astro 7 runs it as a background process: `pnpm --filter @yapstack/web exec astro dev stop` stops it. |
| `pnpm web:build` | Static build to `apps/web/dist/` (pages, OG images, sitemap, `llms.txt`, CSP hashes in `_headers`). |
| `pnpm web:check` | `astro check` (types for `.astro`/`.ts`, content schema). |
| `pnpm web:deploy:staging` | Build with `noindex` and deploy to **staging** (worker `yapstack-web-staging`, `staging.yapstack.app`). |
| `pnpm web:deploy:prod` | Build and deploy to **production** (worker `yapstack-web`, `yapstack.app`). Both need `wrangler login` or `CLOUDFLARE_API_TOKEN` + `CLOUDFLARE_ACCOUNT_ID`. |

The changelog page reads `../../CHANGELOG.md` at build time, so run builds with `apps/web` as the working directory (all the scripts above do).

## Layout

```
src/
  content.config.ts      content contract (zod): six MDX collections
  content/<collection>/  MDX entries, URL = frontmatter.path
  pages/[...path].astro  renders every entry with its collection's template
  pages/index.astro      homepage
  pages/404.astro        uses the pages entry with path "/404/"
  pages/changelog/       CHANGELOG.md rendered ("[Unreleased]" -> "Next release")
  pages/og/[...slug].png.ts  per-page 1200x630 OG images (satori + sharp)
  pages/{robots.txt,llms.txt,llms-full.txt,manifest.webmanifest}.ts
  templates/             EntryShell + Feature/Alternative/UseCase/Guide/Platform/Page
  components/mdx/        components available in MDX without imports
  components/demos/      animated HTML/SVG recreations of the app
  components/page/       hero, TOC, FAQ, breadcrumbs, hub listing
  scripts/               grid background, parallax, theme, header, demo runtime
  styles/global.css      Tailwind v4 @theme + tokens + prose
public/_headers          security headers (CSP hashes filled in at build)
public/_redirects        short links (/github, /releases, /latest)
```

`@emnapi/core` and `@emnapi/runtime` are pinned as devDependencies on purpose: without them pnpm resolves `@astrojs/check`'s wasm peer to the `2.0.0-beta` runtime pulled in by rolldown's wasm binding, and `astro check` crashes on load.

## Deploying

The site is served by Cloudflare Workers Static Assets (no Worker script), the same setup as hookr-landing. `wrangler.jsonc` defines two workers from one build output; `dist/_headers` and `dist/_redirects` apply to both.

| Environment | Worker | URL | Indexing |
| --- | --- | --- | --- |
| Production | `yapstack-web` | `yapstack.app` (custom domain) | indexed |
| Staging | `yapstack-web-staging` | `staging.yapstack.app` (custom domain), `yapstack-web-staging.<account>.workers.dev` | `noindex, nofollow` on every page |

CI (`.github/workflows/web.yml`): pushes to `main` deploy production, pushes to the `staging` branch deploy staging, pull requests are built and type-checked only.

### One-time Cloudflare setup

1. **API token** (for CI). My Profile → API Tokens → Create Token → template *Edit Cloudflare Workers*, scoped to the YapStack account and the `yapstack.app` zone.
2. **GitHub secrets** (repo → Settings → Secrets and variables → Actions): `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID`.
3. **Custom domains.** Domains are attached in the dashboard, never in `wrangler.jsonc`, so a deploy can't take over a hostname by itself. Workers & Pages → `yapstack-web` → Settings → Domains & Routes → *Add custom domain*: `yapstack.app` and `www.yapstack.app`. Same for `yapstack-web-staging` with `staging.yapstack.app`. A hostname already used by another worker or DNS record has to be freed first.
4. **www → apex redirect.** Zone `yapstack.app` → Rules → Redirect Rules: hostname equals `www.yapstack.app` → `concat("https://yapstack.app", http.request.uri.path)`, query string preserved, **301**.
5. **Keep staging private (optional).** Zero Trust → Access → add an application for `staging.yapstack.app`. Staging builds are noindex either way, and every page's canonical points at `https://yapstack.app/`.
6. **workers.dev.** Once the custom domain works, you can turn off the `workers.dev` route for `yapstack-web` (Settings → Domains & Routes) so production has a single hostname.
7. **HSTS.** `_headers` sends `Strict-Transport-Security: max-age=31536000` without `includeSubDomains`/`preload`. Add those only after confirming every subdomain serves HTTPS.

### Local deploy

```sh
pnpm dlx wrangler@4.152.0 login   # or export CLOUDFLARE_API_TOKEN / CLOUDFLARE_ACCOUNT_ID
pnpm web:deploy:staging           # noindex build -> worker yapstack-web-staging
pnpm web:deploy:prod              # build -> worker yapstack-web (yapstack.app)
```

## Notes

- **CSP.** Astro inlines small scripts. The `yapstack:csp-hashes` integration in `astro.config.mjs` hashes every inline `<script>` in `dist/` after the build and writes the hashes into `dist/_headers`, so `script-src` has no `'unsafe-inline'`. Styles keep `'unsafe-inline'` (components set CSS variables through `style=""`).
- **No JavaScript needed to read anything.** Demos ship their final frame as HTML; motion starts only when JS runs and `prefers-reduced-motion` allows it.
- **OG images** are generated per entry from its `h1` and `summary` (`src/lib/og.ts`). They use the static Geist and Bricolage `.woff` files from `@fontsource/*` because satori cannot read woff2.
- **Screenshots** are copies of `docs/screenshots/*.webp` in `src/assets/screenshots/`. After recapturing them in `docs/screenshots`, copy them over again and run `node scripts/make-mobile-crops.mjs` to regenerate the phone crops (`*-mobile.webp`); check its crop boxes still frame the readable region.
