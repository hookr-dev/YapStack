# Changelog fragments

A user-visible PR adds a file here instead of editing `CHANGELOG.md`, so parallel PRs don't conflict.

- Name it after your branch, with slashes as dashes: `feat/foo-bar` becomes `changelog.d/feat-foo-bar.md`.
- Write one or more Keep a Changelog headings (`### Added`, `### Changed`, `### Deprecated`, `### Removed`, `### Fixed`, `### Security`), each followed by bullets in the voice of `CHANGELOG.md`. Nothing goes before the first heading.
- `node scripts/assemble-changelog.mjs --check` validates every fragment. CI runs it.
- At release, `pnpm changelog:assemble` merges the fragments into `## [Unreleased]` (see `docs/RELEASE.md`).
