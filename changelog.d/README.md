# Changelog fragments

A user-visible PR adds a file here instead of editing `CHANGELOG.md`, so parallel PRs don't conflict.

- Name it after your branch, with slashes as dashes: `feat/foo-bar` becomes `changelog.d/feat-foo-bar.md`.
- An iPhone-only change goes in `changelog.d/ios/` instead (`feat/ios-foo` becomes `changelog.d/ios/feat-ios-foo.md`), so it stays out of the desktop release notes.
- Write one or more Keep a Changelog headings (`### Added`, `### Changed`, `### Deprecated`, `### Removed`, `### Fixed`, `### Security`), each followed by bullets in the voice of `CHANGELOG.md`. Nothing goes before the first heading.
- `pnpm changelog:check` validates every fragment, `ios/` included, and warns about a `*-ios-*` fragment left at the top level. `pnpm check` and CI both run it.
- At release, `pnpm changelog:assemble` merges the top-level fragments into `## [Unreleased]` (see `docs/RELEASE.md`). It skips `ios/` and refuses to run while a `*-ios-*` fragment sits at the top level.
