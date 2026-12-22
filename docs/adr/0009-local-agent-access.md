# 0009. Local agent access through a read-only stdio MCP binary

- **Status**: Proposed
- **Date**: 2026-12-03
- **Builds on**: ADR 0014 (Rust migrations own all local schema). The server's
  fixture, schema probe and read-only open policy come from
  `crates/yapstack-schema`.
- **Plan**: `docs/plans/local-agent-access.md` (in PR #185)

## Context

People who work with AI coding and chat apps want those apps to read their
YapStack library: "what did we decide on Tuesday, and draft the ticket". The
roadmap (item M-5, decision D5) promises a free, local agent interface, and
competing meeting tools put the equivalent behind a paywall.

The constraints that shape the design:

- **The local DB is plaintext at rest.** End-to-end encryption covers only
  the relay and sync transit, so anything that can open `yapstack.db` sees
  the whole library, including sessions synced from other devices.
- **Under `sync`, the DB is a cr-sqlite CRR database.** A plain connection
  can read base tables, but a write fires CRR triggers that need the
  extension. An external writer is technically wrong, not just risky.
- **The app is multi-connection WAL with a 10 s `busy_timeout`.** A long
  read transaction pins the WAL and can make the sync cutover's
  `close_for_swap` abort; on Windows, renaming a file another process holds
  open can fail.
- **People expect agent access to work with YapStack closed**, and they
  expect one switch that turns it all off.
- **Client configuration formats differ** (JSON, JSONC, TOML, a CLI
  command), and those files belong to other apps.

## Decision

1. **A separate, small, read-only stdio MCP server binary, `yapstack-mcp`,
   ships inside the app bundle** (Tauri `externalBin`, beside the
   transcription sidecar). Each AI client launches its own copy with
   `--client <id>`. It opens no port, makes no network request and works
   whether or not YapStack is running.
2. **Read-only by construction.** Every tool call opens its own connection
   with `SQLITE_OPEN_READ_ONLY` and `query_only`, never loads cr-sqlite,
   never runs DDL, `VACUUM`, `ANALYZE` or a checkpoint, and drops the
   connection before replying. A progress handler interrupts any statement
   past its time budget (about 3 s), and the tool says to narrow the query.
   The server checks the schema version and the columns it needs on each
   call and never migrates; if the sync cutover marker is present it says
   to try again shortly instead of opening the file.
3. **Off by default, and fail closed.** The switch and the per-client views
   live in an app-owned file, `agents.json`, written only by the app and read
   by the server on every request. A missing or unreadable file means off.
   When off, the server still answers `initialize` but lists only a status
   tool that says how to turn access back on.
4. **Views are enforced in the queries.** A view (kinds, whether pasted or
   copied dictations and raw dictation text are included, excluded folders
   and their descendants) decides what can be listed, searched, read,
   counted or linked. Nothing is filtered after the fact. The UI says
   plainly that a view limits this server, not other software running as
   the user, and not what the connected app does after it reads.
5. **Content-free audit.** Each server process appends one line per request
   to `agents-activity.jsonl`: time, client, tool, result count, returned
   ids. Never query text or content. The app shows it and trims it. Neither
   file syncs.

   *Amended 2026-12-21: the app shows live state too.* While its client is
   connected, each server process holds an OS file lock on its own file in
   `agents-connected/`, named with the client id (or `other`), its process id
   and the time. The app tries each lock about once a second: held means
   connected, free means the server ended, and the app deletes free files
   older than a minute. The OS drops the lock on a crash or a kill, so an app
   can't be shown as connected after its server is gone. A server that can't
   register says so on stderr and serves requests as usual. The Test button
   isn't counted. The title bar shows an icon while an app is connected and
   access is on, with a short label while requests arrive; those come from new
   lines in the activity log.
6. **Hook-up is a snippet plus a Test button.** Settings → Agents gives a
   copy-paste snippet per client (a JSON `mcpServers` entry, a
   `claude mcp add` line, a Codex TOML entry, a generic entry) with the
   absolute binary path inside the installed app and the client id filled
   in. YapStack never opens, edits or backs up another app's configuration
   file in v1. Test launches the command, performs `initialize` and
   `tools/list`, and reports a plain verdict without reading library data.
7. **v1 surface:** six read-only tools (status, list sessions, search,
   transcript, notes, dictations), a handful of prompts, Markdown resources
   under the `yapstack://` identity, and an MCP-served skill. Library text is
   framed as data, never as instructions. Summary and recap tools follow the
   tables the Q4 S and M series add.

## Alternatives rejected

- **In-app HTTP on localhost with a bearer token.** Works only while the app
  runs, opens a port (DNS rebinding, CSRF, other local users, firewall
  prompts) and puts a token in third-party files. Kept as the candidate
  transport if writes ever come, through the running app.
- **The main app binary with an `--mcp` flag.** Boots Tauri and a webview
  per agent session, collides with the single-instance plugin, and links
  audio frameworks into a text reader.
- **A stdio shim proxying to the running app.** Either requires the app to
  run, or needs two code paths.
- **A Node/TS server reusing the in-app AI tools.** Needs a Node runtime and
  is bound to the renderer's DB backend and UI state.
- **Storing the switch and views in a table inside `yapstack.db`.** Needs a
  writable handle in the external process, breaks the CRR constraint, needs
  a migration, and the switch is per-device and must never sync.
- **Editing client configuration files in v1.** Seven formats, comment
  preservation, backups, symlinks, concurrent writers and remembered
  removals, to save one paste. Deferred until UAT shows the snippet step
  losing people.

## Consequences

- One more process reads the DB. Per-call connections bound its effect on
  the WAL and on the sync cutover; a cutover-with-reader test under
  `--features sync`, also on the Windows leg, proves the cutover still
  completes.
- `crates/yapstack-library` (the read layer) and `yapstack-mcp` depend on
  `crates/yapstack-schema` (ADR 0014), so their fixtures include the FTS5
  tables users actually have. Speaker labels and FTS query escaping exist in
  both TS and Rust; shared JSON test vectors are the contract between them.
- New dependency `rmcp`, a `tauri.conf.json` bundle entry, signing and
  notarization for a second bundled binary, and a set of Tauri commands for
  Settings → Agents. Each is ask-first in its PR.
- CI asserts the binary's dependency tree contains no HTTP or TLS client.
- Moving or deleting the app breaks pasted snippets. The Test button shows
  "Binary missing", and the person copies a fresh snippet. That is the
  honest outcome for a moved or removed app.
- Writes, semantic search, audio over MCP and client config editing are out
  of scope and each needs its own decision.

## References

- `docs/plans/local-agent-access.md` (in PR #185): contracts, tools, views, gates and PR sequence (LA0–LA7).
- [ADR 0014](0014-rust-migrations-own-local-schema.md): schema ownership and the shared schema crate.
- `apps/desktop/src-tauri/src/db_service.rs`: WAL, writer classes, `close_for_swap`.
- `docs/CRYPTO_SPEC.md`: what end-to-end encryption covers.
