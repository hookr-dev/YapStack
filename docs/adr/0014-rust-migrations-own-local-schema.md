# 0014. Rust migrations own all local schema

- **Status**: Proposed
- **Date**: 2026-12-03
- **Supersedes (when accepted)**: the runtime-schema part of ADR 0002. ADR 0002's
  status changes to "Superseded by 0014" in the PR that accepts this ADR.
- **Relates to**: ADR 0006 (synced schema evolution), ADR 0009 (local agent
  access), ADR 0012 (providers and portable model references).

## Context

The local SQLite schema has two owners today.

1. **Numbered Rust migrations** in the desktop crate's migration list, tracked
   in `_sqlx_migrations`, plus a Rust boot step (`db::ensure_runtime_schema`)
   that sweeps crashed sessions and creates `audio_save_locations`. Under the
   `sync` feature, the sync engine's out-of-band ALTER list adds columns to
   CRR-tracked tables through the cr-sqlite alter dance.
2. **TypeScript runtime patches** in the renderer's `getDb()`
   (`ensureRuntimeSchema` in `lib/db.ts`). They re-create the four FTS5 tables
   and every trigger that keeps them in sync (all already numbered migrations), re-create
   `session_audio_parts` and `chat_context_settings` (both also numbered
   migrations), add `segments.speaker_id` and the `chat_messages` replay
   columns with guarded ALTERs, and run a few backfills.

The TS path exists for a dev-only reason. Some local databases picked up a
"ghost" v11 entry from another branch, after which sqlx silently refuses any
later numbered migration. ADR 0002 accepted the split as the lesser risk and
noted that the objects could be folded back into migrations later.

Three plans in the December 2026 direction now build on that split, and each
makes it worse:

- **Local agent access** (ADR 0009) adds an external read-only process that
  searches the FTS5 tables. A fixture built from the migration list has no
  FTS tables, and its schema probe reads `_sqlx_migrations`, which never
  records the TS patches.
- **Providers and model references** (ADR 0012) needs a `model_ref` column on
  `chat_context_settings`. The plan as first drafted added it twice: once as a
  migration and once as a TS patch.
- **iOS** needs the same schema without a webview, so it can't run
  TypeScript DDL at all.

A schema that only exists after a renderer boots is also a second writer with
no ordering: the main window and any other JS context that calls `getDb()`
race the same patch pass.

## Decision

1. **Rust owns every table, index, virtual table and trigger in the local
   database.** The renderer runs no DDL. `lib/db.ts` keeps queries only.
2. **Numbered migrations are the canonical definition.** Almost every
   object the TS path re-creates is already a numbered migration (FTS5 tables,
   triggers and backfill in v12, the `chat_messages` columns in v13–v14,
   `session_audio_parts` in v15, `chat_context_settings` in v17, indexes in
   v14 and v18). The TS pass only re-ran them on every launch. The one object
   that existed only in TypeScript, `segments.speaker_id`, becomes v31
   (SCHEMA1). On a synced database the runner applies it the sync-safe way,
   as it does v16, and a database that already has the column records v31 as
   applied.
3. **No extra boot-time repair pass.** The migration runner already applies
   each missing version on its own and records a failed one as applied when
   its objects already exist. A further pass that re-creates objects a skewed
   ledger left out would only cover objects deleted by hand, so it is not
   built.
4. **The schema moves into its own crate, `crates/yapstack-schema`**
   (SCHEMA2). It holds the migration list and the open policy: WAL,
   `busy_timeout`, and the read-only open used by external readers. The
   desktop app, the agent-access read layer (`yapstack-library`) and, later,
   the iOS build depend on it. This is a move with no behaviour change.
5. **New schema follows the same rule.** A plan that needs a column or a
   table adds a numbered migration in `yapstack-schema`, with the next number
   from the ledger, and nothing in TypeScript. AIP3's `model_ref` is one
   migration (reserved v32). Whichever of SCHEMA1 and AIP3 merges first takes
   the lower free number and the other renumbers at rebase.

## Consequences

- One source of truth. The migration list describes the whole schema again,
  and `API_REFERENCE.md`'s "frontend runtime schema" section shrinks to
  nothing in SCHEMA1.
- The agent-access fixture is built from `yapstack-schema`, so it has FTS5
  and matches what users have. Its schema probe can trust the migration
  ledger plus a column check.
- iOS inherits the schema through the crate instead of a renderer.
- The ghost-v11 dev case stays covered, now by Rust. Production users never
  had the skew.
- SCHEMA1 touches the FTS triggers on CRR base tables. Its tests run the
  sync feature's trigger-arity and remediation suites, and a fresh synced
  database plus an existing pre-SCHEMA1 synced database both open with
  identical FTS contents.
- SCHEMA1 is a schema change and SCHEMA2 a new crate: both are ask-first
  under AGENTS.md, and both land before LA1 and AIP3.
- Downgrading to a build from before SCHEMA1 still works, because the
  objects and their names don't change; the old renderer's patch pass
  becomes a no-op on them.

## Alternatives rejected

- **Keep ADR 0002's split and document it better.** Every new consumer (the
  agent reader, iOS, AIP3) would have to copy DDL or depend on a renderer.
  The split is the problem, not its documentation.
- **Fix the ghost-v11 ledger on dev machines and delete the fallback.** It
  needs every developer to repair their database by hand, and the cost of
  keeping an idempotent Rust pass is a few lines.
- **Move the FTS tables into the sync engine's schema.** FTS tables are
  local search indexes, not synced data. They belong with the local schema,
  next to the tables they index.

## References

- [ADR 0002](0002-chat-context-settings-frontend-schema.md), the decision
  this replaces.
- [ADR 0006](0006-synced-schema-evolution.md), synced schema evolution.
- `apps/desktop/src/lib/db.ts` (`ensureRuntimeSchema`), and the desktop
  crate's `db::migrations()` and `db::ensure_runtime_schema`.
- [`docs/plans/product-direction-2026-12.md`](../plans/product-direction-2026-12.md)
  §6, the ledgers.
