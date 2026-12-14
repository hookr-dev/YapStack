import Database, { type DbConnection } from "./db-backend";
import { log } from "./logger";
import { commands } from "./tauri";
import type { RecordingFile } from "./types";
import { stripHtml } from "./utils";
import { enqueueAudioForDictation } from "./sync";
import type { ModelRef } from "./ai";

// --- Types ---

export type SessionStatus = "recording" | "completed";
export type SessionType = "manual" | "transcription";

export interface DbSession {
  id: string;
  title: string;
  created_at: string;
  updated_at: string;
  source: string;
  status: SessionStatus;
  duration_seconds: number | null;
  total_segments: number;
  folder_id: string | null;
  is_pinned: number;
  pinned_at: string | null;
  session_type: SessionType;
  sort_order: number;
  /**
   * The `device_fingerprint` of the device recording this session (synced column,
   * LIVE_SESSION_STATE.md D2). NULL = legacy/pre-attribution OR sync-not-configured.
   * Written at record-start and resume; a completed session keeps its last recorder.
   */
  recording_device_id: string | null;
}

/**
 * Flat liveness threshold in minutes (LIVE_SESSION_STATE.md D5 / resolved Q2).
 * Mirrors the Rust `RECORDING_STALE_THRESHOLD_MINUTES` boot-sweep constant. A
 * `status='recording'` row whose heartbeat is older than this is treated as a
 * crashed/interrupted session rather than a live one.
 */
export const RECORDING_STALE_THRESHOLD_MINUTES = 3;

/**
 * Parse a SQLite `datetime('now')`-shaped timestamp (`YYYY-MM-DD HH:MM:SS`, UTC,
 * no zone suffix) into epoch millis. Returns `NaN` for an unparseable value.
 */
export function parseDbTimestampMs(ts: string): number {
  // SQLite emits space-separated UTC with no zone; normalize to ISO-8601 Z.
  return Date.parse(ts.replace(" ", "T") + "Z");
}

/**
 * Heartbeat of a `recording` session (LIVE_SESSION_STATE.md D5): the max
 * `segments.created_at`, falling back to `session.created_at` at zero segments.
 * The segment stream IS the heartbeat — `insertSegment` touches only `segments`,
 * so no extra sync write is needed (D8). Returns epoch millis.
 */
export function sessionHeartbeatMs(
  session: Pick<DbSession, "created_at">,
  segments: Pick<DbSegment, "created_at">[],
): number {
  let max = parseDbTimestampMs(session.created_at);
  for (const seg of segments) {
    const t = parseDbTimestampMs(seg.created_at);
    if (!Number.isNaN(t) && (Number.isNaN(max) || t > max)) max = t;
  }
  return max;
}

/**
 * Whether a `recording` session's heartbeat is older than the D5 threshold
 * (stale ⇒ interrupted/crashed rather than live). `nowMs` is injectable for
 * tests and clock-skew reasoning. Structured so slice 4 (staleness rendering +
 * the "mark completed" escape hatch) can consume it directly.
 */
export function isRecordingStale(
  session: Pick<DbSession, "created_at">,
  segments: Pick<DbSegment, "created_at">[],
  nowMs: number = Date.now(),
): boolean {
  const heartbeat = sessionHeartbeatMs(session, segments);
  if (Number.isNaN(heartbeat)) return false;
  return nowMs - heartbeat >= RECORDING_STALE_THRESHOLD_MINUTES * 60_000;
}

export type AudioPartFormat = "wav" | "mp3";

/**
 * One finalized recording run for a session. A session's audio is the
 * ordered concatenation of its parts (`part_index` 0..N). Parts are immutable
 * once written; resume appends a new part rather than mutating any prior one.
 */
export interface DbAudioPart {
  id: string;
  session_id: string;
  part_index: number;
  file_path: string;
  format: AudioPartFormat;
  duration_seconds: number;
  sample_rate: number;
  created_at: string;
}

/**
 * Whether a Session is in a state where the Resume Recording action should
 * be offered. Pure predicate so the same rule can drive multiple UI surfaces.
 */
export function canResumeSession(
  session: DbSession,
  parts: DbAudioPart[],
  liveTranscriptionActive: boolean,
  sessionStopping: boolean,
): boolean {
  // A part with duration_seconds <= 0 means we can't compute a continuous
  // offset for the next run. The migration backfill writes 0 for legacy rows
  // that never had wav_duration_seconds populated; offering Resume on those
  // would overlap existing transcript timestamps.
  return (
    session.session_type !== "manual" &&
    session.status === "completed" &&
    parts.length > 0 &&
    parts.every((p) => p.duration_seconds > 0) &&
    !liveTranscriptionActive &&
    !sessionStopping
  );
}

export interface DbNote {
  id: string;
  session_id: string;
  content: string;
  updated_at: string;
}

export interface DbNoteVersion {
  id: string;
  note_id: string;
  content: string;
  created_at: string;
}

export interface DbSegment {
  id: string;
  session_id: string;
  source: "Mic" | "System";
  text: string;
  audio_offset_seconds: number;
  chunk_duration_seconds: number;
  confidence: number;
  created_at: string;
  chunk_index: number;
  original_text: string | null;
  edited_at: string | null;
  deleted_at: string | null;
  hidden: number;
  // Populated when Parakeet + Sortformer diarization tagged this segment.
  // NULL/undefined for Whisper-transcribed segments and for any row written
  // before migration v11.
  speaker_id?: number | null;
}

export interface DbFolder {
  id: string;
  name: string;
  parent_id: string | null;
  sort_order: number;
  icon: string | null;
  color: string | null;
  description: string | null;
  created_at: string;
  updated_at: string;
}

export interface DbSessionFolder {
  session_id: string;
  folder_id: string;
  created_at: string;
}

export interface DbTag {
  id: string;
  name: string;
  color: string | null;
  created_at: string;
}

export interface DbSessionTag {
  session_id: string;
  tag_id: string;
  source: "manual" | "auto" | "ai";
  confidence: number | null;
  created_at: string;
}

export interface DbChatMessage {
  id: string;
  context_key: string;
  session_id: string | null;
  role: "user" | "assistant" | "tool";
  /**
   * Empty string for assistant rows that emit only `tool_calls` (the
   * underlying SQLite column is NOT NULL). The TS layer treats `""` as
   * "no prose" — see `chat-history.ts`.
   */
  content: string;
  action: string | null;
  created_at: string;
  /**
   * Legacy column (v13). For the per-LLM-response shape (v14+), assistant
   * rows carry their OpenAI tool_calls list as JSON here:
   *   `[{ id, name, arguments, label, status, detail, observation }]`
   * `id` matches the `tool_call_id` of the corresponding tool row.
   * Pre-v14 rows may carry the older flat shape (no `id`); the assembler
   * treats those as legacy and skips tool replay.
   */
  tool_calls: string | null;
  /** Groups all rows derived from one user send. NULL on pre-v14 rows. */
  send_id: string | null;
  /** Order within `send_id`. NULL on pre-v14 rows. */
  sequence: number | null;
  /** Set on `role='tool'`; references the parent assistant's tool_calls[].id. */
  tool_call_id: string | null;
  /** Structured ToolObservation JSON. Set on `role='tool'`. */
  observation: string | null;
  /** `'done' | 'error'`. Set on `role='tool'`. */
  status: string | null;
}

// --- Singleton ---

let connectionPromise: Promise<DbConnection> | null = null;
let backendReadyPromise: Promise<void> | null = null;

/**
 * Read handle. Doesn't wait for `backend_ready`, so the library renders as soon
 * as the DB command backend answers. The schema comes from the Rust migration
 * list (ADR 0014); the renderer runs no DDL.
 */
async function getDb(): Promise<DbConnection> {
  connectionPromise ??= Database.load("sqlite:yapstack.db");
  return await connectionPromise;
}

/** Connection once the Rust setup hook has reported `backend_ready`. */
async function getReadyDb(): Promise<DbConnection> {
  const db = await getDb();
  backendReadyPromise ??= waitForBackendReady();
  await backendReadyPromise;
  return db;
}

/**
 * Poll the builder-managed `backend_ready` flag. Tauri builds config-declared
 * webview windows BEFORE running the setup hook, so a fast frontend boot can
 * invoke `db_execute`/`db_select` while `db_service` is still unmanaged —
 * surfacing as "state not managed for field 'service'".
 *
 * `backend_ready` is managed on the BUILDER chain, so it answers from the very
 * first invoke; a THROW therefore means there is no Tauri invoke layer at all
 * (vitest, plain-browser dev) rather than "not ready yet" — we stop polling in
 * that case instead of burning the whole timeout.
 */
const BACKEND_READY_TIMEOUT_MS = 15_000;
const BACKEND_READY_POLL_MS = 50;
const BACKEND_READY_MAX_THROWS = 3;

async function waitForBackendReady(): Promise<void> {
  const start = Date.now();
  let consecutiveThrows = 0;
  for (;;) {
    try {
      if (await commands.backendReady()) return;
      consecutiveThrows = 0;
    } catch {
      if (++consecutiveThrows >= BACKEND_READY_MAX_THROWS) return;
    }
    if (Date.now() - start > BACKEND_READY_TIMEOUT_MS) {
      log.warn("backend_ready timed out before the first write; writing anyway", "db");
      return;
    }
    await new Promise((resolve) => setTimeout(resolve, BACKEND_READY_POLL_MS));
  }
}

// --- Session CRUD ---

export async function createSession(
  id: string,
  source: string,
  recordingDeviceId: string | null = null,
): Promise<void> {
  const db = await getReadyDb();
  // `recording_device_id` stamps the recorder's fingerprint (LIVE_SESSION_STATE D2);
  // NULL when sync is not configured, degrading to today's single-device semantics.
  await db.execute(
    "INSERT INTO sessions (id, source, recording_device_id) VALUES ($1, $2, $3)",
    [id, source, recordingDeviceId],
  );
}

export async function updateSessionTitle(
  id: string,
  title: string,
): Promise<void> {
  const db = await getReadyDb();
  await db.execute(
    "UPDATE sessions SET title = $1, updated_at = datetime('now') WHERE id = $2",
    [title, id],
  );
}

/**
 * Marks a session as completed. `duration_seconds` is derived from the SUM
 * of `session_audio_parts.duration_seconds` — so resumed sessions correctly
 * carry the full stitched duration. `fallbackDurationSeconds` is used only
 * when no parts exist (e.g. WAV finalization failed before a part landed),
 * so we still record *something* useful instead of zero.
 */
export async function completeSession(
  id: string,
  fallbackDurationSeconds: number = 0,
): Promise<void> {
  const db = await getReadyDb();
  await db.execute(
    `UPDATE sessions
     SET status = 'completed',
         duration_seconds = COALESCE(
           NULLIF(
             (SELECT SUM(duration_seconds) FROM session_audio_parts WHERE session_id = $1),
             0
           ),
           $2
         ),
         total_segments = (SELECT COUNT(*) FROM segments WHERE session_id = $1),
         updated_at = datetime('now')
     WHERE id = $1`,
    [id, fallbackDurationSeconds],
  );
}

/**
 * Flips a completed session back to `recording` status — called after the
 * backend accepts a resume so the sidebar/UI sees the live state. The
 * reverse transition runs through `completeSession` at the next stop.
 */
export async function markSessionRecording(
  id: string,
  recordingDeviceId: string | null = null,
): Promise<void> {
  const db = await getReadyDb();
  // Re-attribute the session to whoever resumed it (LIVE_SESSION_STATE D2): the
  // resuming device stamps its own fingerprint. NULL when sync is not configured.
  await db.execute(
    `UPDATE sessions
     SET status = 'recording',
         recording_device_id = $2,
         updated_at = datetime('now')
     WHERE id = $1`,
    [id, recordingDeviceId],
  );
}

/**
 * Escape-hatch finalize (LIVE_SESSION_STATE.md resolved Q1): flip a foreign-and-
 * stale `recording` session to `completed`. Deliberately a **plain LWW write** —
 * `status='completed'` + `updated_at` only, with **no** `duration_seconds` /
 * `total_segments` recompute (unlike {@link completeSession}). This device is not
 * the recorder, so it must not derive totals from partial synced data; the write
 * is the minimal ownership-neutral status flip. If the real recorder ever returns,
 * its `completeSession` rewrite-at-stop wins by LWW (the mis-click is self-
 * correcting — see Q1 rationale), and `insertSegment` never checks status so no
 * arriving segment is dropped in the interim.
 */
export async function markSessionCompleted(id: string): Promise<void> {
  const db = await getReadyDb();
  await db.execute(
    "UPDATE sessions SET status = 'completed', updated_at = datetime('now') WHERE id = $1",
    [id],
  );
}

export async function deleteSession(id: string): Promise<void> {
  const db = await getReadyDb();
  await db.execute("DELETE FROM sessions WHERE id = $1", [id]);
}

export async function listSessions(): Promise<DbSession[]> {
  const db = await getDb();
  return await db.select<DbSession[]>(
    "SELECT * FROM sessions ORDER BY created_at DESC",
  );
}

export async function getSession(id: string): Promise<DbSession | null> {
  const db = await getDb();
  const rows = await db.select<DbSession[]>(
    "SELECT * FROM sessions WHERE id = $1",
    [id],
  );
  return rows[0] ?? null;
}

export async function getSessionsByIds(ids: string[]): Promise<DbSession[]> {
  if (ids.length === 0) return [];
  const db = await getDb();
  const placeholders = ids.map((_, i) => `$${i + 1}`).join(",");
  return await db.select<DbSession[]>(
    `SELECT * FROM sessions WHERE id IN (${placeholders})`,
    ids,
  );
}

export async function deleteAllSessions(): Promise<void> {
  const db = await getReadyDb();
  // CASCADE handles child tables: segments, notes (→ note_versions),
  // chat_messages, session_folders
  await db.execute("DELETE FROM sessions");
}

// --- Pin operations ---

export async function togglePin(id: string): Promise<void> {
  const db = await getReadyDb();
  const rows = await db.select<{ is_pinned: number }[]>(
    "SELECT is_pinned FROM sessions WHERE id = $1",
    [id],
  );
  if (rows.length === 0) return;

  const isPinned = rows[0].is_pinned;
  if (isPinned) {
    await db.execute(
      "UPDATE sessions SET is_pinned = 0, pinned_at = NULL, updated_at = datetime('now') WHERE id = $1",
      [id],
    );
  } else {
    await db.execute(
      "UPDATE sessions SET is_pinned = 1, pinned_at = datetime('now'), updated_at = datetime('now') WHERE id = $1",
      [id],
    );
  }
}

// --- Folder CRUD ---

export async function createFolder(
  id: string,
  name: string,
  parentId: string | null = null,
  icon: string | null = null,
  color: string | null = null,
  description: string | null = null,
): Promise<void> {
  const db = await getReadyDb();
  await db.execute(
    "INSERT INTO folders (id, name, parent_id, icon, color, description) VALUES ($1, $2, $3, $4, $5, $6)",
    [id, name, parentId, icon, color, description],
  );
}

export async function updateFolder(
  id: string,
  updates: { name?: string; icon?: string | null; color?: string | null; description?: string | null },
): Promise<void> {
  const db = await getReadyDb();
  const setClauses: string[] = [];
  const params: unknown[] = [];
  let paramIdx = 1;

  if (updates.name !== undefined) {
    setClauses.push(`name = $${paramIdx++}`);
    params.push(updates.name);
  }
  if (updates.icon !== undefined) {
    setClauses.push(`icon = $${paramIdx++}`);
    params.push(updates.icon);
  }
  if (updates.color !== undefined) {
    setClauses.push(`color = $${paramIdx++}`);
    params.push(updates.color);
  }
  if (updates.description !== undefined) {
    setClauses.push(`description = $${paramIdx++}`);
    params.push(updates.description);
  }

  if (setClauses.length === 0) return;

  setClauses.push(`updated_at = datetime('now')`);
  params.push(id);

  await db.execute(
    `UPDATE folders SET ${setClauses.join(", ")} WHERE id = $${paramIdx}`,
    params,
  );
}

export async function deleteFolder(id: string): Promise<void> {
  const db = await getReadyDb();
  // Clean up chat messages for this folder context
  await db.execute(
    "DELETE FROM chat_messages WHERE context_key = $1",
    [`folder:${id}`],
  );
  // Junction rows cascade, sessions.folder_id set NULL via ON DELETE SET NULL
  await db.execute("DELETE FROM folders WHERE id = $1", [id]);
}

export async function updateFolderParent(
  folderId: string,
  newParentId: string | null,
): Promise<void> {
  const db = await getReadyDb();
  await db.execute(
    "UPDATE folders SET parent_id = $1, updated_at = datetime('now') WHERE id = $2",
    [newParentId, folderId],
  );
}

export async function listFolders(): Promise<DbFolder[]> {
  const db = await getDb();
  return await db.select<DbFolder[]>(
    "SELECT * FROM folders ORDER BY sort_order ASC, name ASC",
  );
}

// --- Session-Folder junction ---

export async function addSessionToFolder(
  sessionId: string,
  folderId: string,
): Promise<void> {
  const db = await getReadyDb();
  await db.execute(
    // OR IGNORE is load-bearing on the composite PRIMARY KEY, which the CRR
    // migration preserves (unlike non-PK UNIQUEs — see the audio-parts backfill).
    "INSERT OR IGNORE INTO session_folders (session_id, folder_id) VALUES ($1, $2)",
    [sessionId, folderId],
  );
}

export async function removeSessionFromFolder(
  sessionId: string,
  folderId: string,
): Promise<void> {
  const db = await getReadyDb();
  await db.execute(
    "DELETE FROM session_folders WHERE session_id = $1 AND folder_id = $2",
    [sessionId, folderId],
  );
}

export async function removeSessionFromAllFolders(
  sessionId: string,
): Promise<void> {
  const db = await getReadyDb();
  await db.execute(
    "DELETE FROM session_folders WHERE session_id = $1",
    [sessionId],
  );
}

export async function listAllSessionFolders(): Promise<DbSessionFolder[]> {
  const db = await getDb();
  return await db.select<DbSessionFolder[]>(
    "SELECT * FROM session_folders",
  );
}

// --- Tag CRUD ---

export async function createTag(
  id: string,
  name: string,
  color: string | null = null,
): Promise<void> {
  const db = await getReadyDb();
  await db.execute(
    "INSERT INTO tags (id, name, color) VALUES ($1, $2, $3)",
    [id, name, color],
  );
}

export async function listTags(): Promise<DbTag[]> {
  const db = await getDb();
  return await db.select<DbTag[]>("SELECT * FROM tags ORDER BY name");
}

export async function getTagByName(name: string): Promise<DbTag | null> {
  const db = await getDb();
  const rows = await db.select<DbTag[]>(
    "SELECT * FROM tags WHERE name = $1 COLLATE NOCASE LIMIT 1",
    [name],
  );
  return rows[0] ?? null;
}

export async function deleteTag(id: string): Promise<void> {
  const db = await getReadyDb();
  await db.execute("DELETE FROM tags WHERE id = $1", [id]);
}

export async function addSessionTag(
  sessionId: string,
  tagId: string,
  source: "manual" | "auto" | "ai" = "manual",
  confidence: number | null = null,
): Promise<void> {
  const db = await getReadyDb();
  await db.execute(
    // Same as session_folders: the (session_id, tag_id) PRIMARY KEY survives the
    // CRR migration, so OR IGNORE really does short-circuit the duplicate here.
    "INSERT OR IGNORE INTO session_tags (session_id, tag_id, source, confidence) VALUES ($1, $2, $3, $4)",
    [sessionId, tagId, source, confidence],
  );
}

export async function removeSessionTag(
  sessionId: string,
  tagId: string,
): Promise<void> {
  const db = await getReadyDb();
  await db.execute(
    "DELETE FROM session_tags WHERE session_id = $1 AND tag_id = $2",
    [sessionId, tagId],
  );
}

export async function listAllSessionTags(): Promise<DbSessionTag[]> {
  const db = await getDb();
  return await db.select<DbSessionTag[]>("SELECT * FROM session_tags");
}

export async function getSessionTagIds(sessionId: string): Promise<string[]> {
  const db = await getDb();
  const rows = await db.select<{ tag_id: string }[]>(
    "SELECT tag_id FROM session_tags WHERE session_id = $1",
    [sessionId],
  );
  return rows.map((r) => r.tag_id);
}

export async function getSessionTagRows(
  sessionId: string,
): Promise<DbSessionTag[]> {
  const db = await getDb();
  return await db.select<DbSessionTag[]>(
    "SELECT * FROM session_tags WHERE session_id = $1",
    [sessionId],
  );
}

// --- Segment CRUD ---

export async function insertSegment(segment: DbSegment): Promise<void> {
  const db = await getReadyDb();
  await db.execute(
    `INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, chunk_duration_seconds, confidence, chunk_index, speaker_id)
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)`,
    [
      segment.id,
      segment.session_id,
      segment.source,
      segment.text,
      segment.audio_offset_seconds,
      segment.chunk_duration_seconds,
      segment.confidence,
      segment.chunk_index,
      segment.speaker_id ?? null,
    ],
  );
}

export async function getSessionSegments(
  sessionId: string,
): Promise<DbSegment[]> {
  const db = await getDb();
  return await db.select<DbSegment[]>(
    "SELECT * FROM segments WHERE session_id = $1 AND deleted_at IS NULL ORDER BY audio_offset_seconds ASC",
    [sessionId],
  );
}

// --- Segment editing ---

export async function updateSegmentText(
  id: string,
  newText: string,
): Promise<void> {
  const db = await getReadyDb();
  // Preserve original text on first edit
  await db.execute(
    `UPDATE segments
     SET original_text = CASE WHEN original_text IS NULL THEN text ELSE original_text END,
         text = $1,
         edited_at = datetime('now')
     WHERE id = $2`,
    [newText, id],
  );
}

export async function softDeleteSegment(id: string): Promise<void> {
  const db = await getReadyDb();
  await db.execute(
    "UPDATE segments SET deleted_at = datetime('now') WHERE id = $1",
    [id],
  );
}

export async function toggleSegmentHidden(id: string): Promise<void> {
  const db = await getReadyDb();
  await db.execute(
    "UPDATE segments SET hidden = CASE WHEN hidden = 0 THEN 1 ELSE 0 END WHERE id = $1",
    [id],
  );
}

export async function softDeleteSegments(ids: string[]): Promise<void> {
  if (ids.length === 0) return;
  const db = await getReadyDb();
  const placeholders = ids.map((_, i) => `$${i + 1}`).join(",");
  await db.execute(
    `UPDATE segments SET deleted_at = datetime('now') WHERE id IN (${placeholders})`,
    ids,
  );
}

export async function setSegmentsHidden(
  ids: string[],
  hidden: boolean,
): Promise<void> {
  if (ids.length === 0) return;
  const db = await getReadyDb();
  const placeholders = ids.map((_, i) => `$${i + 2}`).join(",");
  await db.execute(
    `UPDATE segments SET hidden = $1 WHERE id IN (${placeholders})`,
    [hidden ? 1 : 0, ...ids],
  );
}

// --- Notes CRUD ---

export async function getNote(sessionId: string): Promise<DbNote | null> {
  const db = await getDb();
  const rows = await db.select<DbNote[]>(
    "SELECT * FROM notes WHERE session_id = $1",
    [sessionId],
  );
  return rows[0] ?? null;
}

export async function saveNote(
  sessionId: string,
  content: string,
): Promise<void> {
  const db = await getReadyDb();
  const existing = await getNote(sessionId);
  if (existing) {
    await db.execute(
      "UPDATE notes SET content = $1, updated_at = datetime('now') WHERE id = $2",
      [content, existing.id],
    );
  } else {
    const id = crypto.randomUUID();
    await db.execute(
      "INSERT INTO notes (id, session_id, content) VALUES ($1, $2, $3)",
      [id, sessionId, content],
    );
  }
}

export async function createNoteVersion(
  noteId: string,
  content: string,
): Promise<void> {
  const db = await getReadyDb();
  const id = crypto.randomUUID();
  await db.execute(
    "INSERT INTO note_versions (id, note_id, content) VALUES ($1, $2, $3)",
    [id, noteId, content],
  );
}

export async function getNoteVersions(
  noteId: string,
): Promise<DbNoteVersion[]> {
  const db = await getDb();
  return await db.select<DbNoteVersion[]>(
    "SELECT * FROM note_versions WHERE note_id = $1 ORDER BY created_at DESC",
    [noteId],
  );
}

// --- Search ---

export interface SearchResult {
  type: "segment" | "note" | "session";
  sessionId: string;
  sessionTitle: string;
  snippet: string;
  /**
   * Audio source for `type === "segment"` hits. `Mic` = the user, anything
   * else came from system audio. Lets the caller render speaker
   * attribution in the snippet so the model doesn't have to assume.
   */
  source?: "Mic" | "System";
  /** Diarised speaker id for `type === "segment"` hits when present. */
  speakerId?: number | null;
}

export interface DictationSearchResult {
  dictationId: string;
  slotName: string;
  snippet: string;
  sessionId: string | null;
}

/**
 * Build a safe FTS5 MATCH expression from a free-form user query.
 * Tokenises on whitespace, drops FTS5 special characters from each token,
 * appends `*` for prefix matching, and joins tokens with implicit AND.
 * Returns null if no usable token survives — callers should short-circuit.
 * `crates/yapstack-library` applies the same rule; its
 * `vectors/fts_match.json` is the contract both test against.
 */
export function toFts5Match(query: string): string | null {
  const tokens = query
    .trim()
    .split(/\s+/)
    .map((t) => t.replace(/["()*^+\-:,]/g, "").trim())
    .filter((t) => t.length > 0)
    .map((t) => `"${t}"*`);
  return tokens.length > 0 ? tokens.join(" ") : null;
}

export async function searchSegments(
  query: string,
): Promise<SearchResult[]> {
  const match = toFts5Match(query);
  if (!match) return [];
  const db = await getReadyDb();
  const rows = await db.select<
    {
      session_id: string;
      text: string;
      title: string;
      source: "Mic" | "System";
      speaker_id: number | null;
    }[]
  >(
    // `hidden = 0` matches the visibility filter used by
    // assembleTranscriptContext and get_session_context, so the AI
    // retrieval loop never surfaces a segment the user has explicitly
    // hidden from their own transcript view. `IS 0 OR IS NULL` covers
    // legacy rows where `hidden` may have been NULL before the column
    // got a default.
    `SELECT seg.session_id AS session_id, seg.text AS text, s.title AS title,
            seg.source AS source, seg.speaker_id AS speaker_id
     FROM segments_fts
     JOIN segments seg ON seg.id = segments_fts.segment_id
     JOIN sessions s ON seg.session_id = s.id
     WHERE segments_fts MATCH $1
       AND seg.deleted_at IS NULL
       AND (seg.hidden = 0 OR seg.hidden IS NULL)
     ORDER BY bm25(segments_fts)
     LIMIT 50`,
    [match],
  );
  return rows.map((r) => ({
    type: "segment",
    sessionId: r.session_id,
    sessionTitle: r.title || "Untitled",
    snippet: r.text,
    source: r.source,
    speakerId: r.speaker_id,
  }));
}

export async function searchNotes(
  query: string,
): Promise<SearchResult[]> {
  const match = toFts5Match(query);
  if (!match) return [];
  const db = await getReadyDb();
  const rows = await db.select<
    { session_id: string; content: string; title: string }[]
  >(
    `SELECT n.session_id AS session_id, n.content AS content, s.title AS title
     FROM notes_fts
     JOIN notes n ON n.id = notes_fts.note_id
     JOIN sessions s ON n.session_id = s.id
     WHERE notes_fts MATCH $1
     ORDER BY bm25(notes_fts)
     LIMIT 50`,
    [match],
  );
  return rows.map((r) => ({
    type: "note",
    sessionId: r.session_id,
    sessionTitle: r.title || "Untitled",
    snippet: stripHtml(r.content),
  }));
}

export async function searchSessionsByTitle(
  query: string,
): Promise<SearchResult[]> {
  const match = toFts5Match(query);
  if (!match) return [];
  const db = await getReadyDb();
  const rows = await db.select<{ id: string; title: string }[]>(
    `SELECT s.id AS id, s.title AS title
     FROM sessions_fts
     JOIN sessions s ON s.id = sessions_fts.session_id
     WHERE sessions_fts MATCH $1
     ORDER BY bm25(sessions_fts)
     LIMIT 20`,
    [match],
  );
  return rows.map((r) => ({
    type: "session",
    sessionId: r.id,
    sessionTitle: r.title || "Untitled",
    snippet: "",
  }));
}

export async function searchFolders(
  query: string,
): Promise<{ id: string; name: string }[]> {
  // Folder count is small and folder names are short; a substring LIKE is
  // simpler and good enough. Not worth the FTS5 indexing cost.
  const db = await getDb();
  const pattern = `%${query}%`;
  return await db.select<{ id: string; name: string }[]>(
    `SELECT id, name FROM folders WHERE name LIKE $1 ORDER BY name ASC LIMIT 20`,
    [pattern],
  );
}

export async function searchDictations(
  query: string,
): Promise<DictationSearchResult[]> {
  const match = toFts5Match(query);
  if (!match) return [];
  const db = await getReadyDb();
  const rows = await db.select<
    {
      id: string;
      slot_name: string;
      input_text: string;
      output_text: string;
      session_id: string | null;
    }[]
  >(
    `SELECT d.id AS id, d.slot_name AS slot_name, d.input_text AS input_text,
            d.output_text AS output_text, d.session_id AS session_id
     FROM dictations_fts
     JOIN dictation_history d ON d.id = dictations_fts.dictation_id
     WHERE dictations_fts MATCH $1
     ORDER BY bm25(dictations_fts)
     LIMIT 50`,
    [match],
  );
  const q = query.toLowerCase();
  return rows.map((r) => {
    // Prefer the output_text snippet if the match lives there, else fall
    // back to input_text so the user sees which field actually hit.
    const source = r.output_text.toLowerCase().includes(q)
      ? r.output_text
      : r.input_text;
    return {
      dictationId: r.id,
      slotName: r.slot_name,
      snippet: source,
      sessionId: r.session_id,
    };
  });
}

// --- Sort order ---

export async function reorderFolders(
  updates: { id: string; sort_order: number }[],
): Promise<void> {
  const db = await getReadyDb();
  for (const { id, sort_order } of updates) {
    await db.execute(
      "UPDATE folders SET sort_order = $1, updated_at = datetime('now') WHERE id = $2",
      [sort_order, id],
    );
  }
}

// --- Audio parts ---

export async function listSessionAudioParts(
  sessionId: string,
): Promise<DbAudioPart[]> {
  const db = await getReadyDb();
  return await db.select<DbAudioPart[]>(
    "SELECT * FROM session_audio_parts WHERE session_id = $1 ORDER BY part_index ASC",
    [sessionId],
  );
}

/**
 * Returns every recording registered in `session_audio_parts`. Used by
 * bulk-delete flows to avoid an N+1 of `listSessionAudioParts` per session.
 */
export async function listAllAudioPartFiles(): Promise<RecordingFile[]> {
  const db = await getReadyDb();
  return await db.select<RecordingFile[]>(
    "SELECT session_id AS owner_id, file_path AS path FROM session_audio_parts",
  );
}

export async function insertAudioPart(part: DbAudioPart): Promise<void> {
  const db = await getReadyDb();
  await db.execute(
    `INSERT INTO session_audio_parts (
       id, session_id, part_index, file_path, format,
       duration_seconds, sample_rate, created_at
     ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)`,
    [
      part.id,
      part.session_id,
      part.part_index,
      part.file_path,
      part.format,
      part.duration_seconds,
      part.sample_rate,
      part.created_at,
    ],
  );
}

/**
 * Returns the next `part_index` for a session — i.e. how many parts already
 * exist. Used by the resume flow to compute the next part's filename and the
 * Segment offset base.
 */
export async function nextAudioPartIndex(sessionId: string): Promise<number> {
  const db = await getReadyDb();
  const rows = await db.select<{ count: number }[]>(
    "SELECT COUNT(*) AS count FROM session_audio_parts WHERE session_id = $1",
    [sessionId],
  );
  return rows[0]?.count ?? 0;
}

/**
 * Returns the cumulative duration of all parts for a session, used as the
 * `offset_base_seconds` for resumed Segments so their offsets stay continuous.
 */
export async function sumAudioPartsDuration(sessionId: string): Promise<number> {
  const db = await getReadyDb();
  const rows = await db.select<{ total: number | null }[]>(
    "SELECT SUM(duration_seconds) AS total FROM session_audio_parts WHERE session_id = $1",
    [sessionId],
  );
  return rows[0]?.total ?? 0;
}

// --- Manual session ---

export async function createManualSession(
  id: string,
  title: string,
): Promise<void> {
  const db = await getReadyDb();
  await db.execute(
    "INSERT INTO sessions (id, title, source, status, session_type) VALUES ($1, $2, 'MicOnly', 'completed', 'manual')",
    [id, title],
  );
}

// --- Chat messages ---

export async function insertChatMessage(msg: DbChatMessage): Promise<void> {
  const db = await getReadyDb();
  await db.execute(
    `INSERT INTO chat_messages
       (id, context_key, session_id, role, content, action, tool_calls,
        send_id, sequence, tool_call_id, observation, status)
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)`,
    [
      msg.id,
      msg.context_key,
      msg.session_id,
      msg.role,
      msg.content,
      msg.action,
      msg.tool_calls,
      msg.send_id,
      msg.sequence,
      msg.tool_call_id,
      msg.observation,
      msg.status,
    ],
  );
}

export async function getChatMessages(
  contextKey: string,
): Promise<DbChatMessage[]> {
  const db = await getReadyDb();
  // (send_id, sequence) is the load-bearing order. Fall back to created_at
  // for legacy pre-v14 rows where sequence is NULL — COALESCE so nulls sort
  // first within their send group, matching insertion order.
  return await db.select<DbChatMessage[]>(
    `SELECT * FROM chat_messages
     WHERE context_key = $1
     ORDER BY created_at ASC, COALESCE(sequence, 0) ASC`,
    [contextKey],
  );
}

export async function updateChatMessageContent(
  id: string,
  content: string,
  toolCalls: string | null = null,
): Promise<void> {
  const db = await getReadyDb();
  await db.execute(
    "UPDATE chat_messages SET content = $1, tool_calls = $2 WHERE id = $3",
    [content, toolCalls, id],
  );
}

export async function deleteChatMessages(
  contextKey: string,
): Promise<void> {
  const db = await getReadyDb();
  await db.execute(
    "DELETE FROM chat_messages WHERE context_key = $1",
    [contextKey],
  );
}

export async function getChatMessageById(
  id: string,
): Promise<DbChatMessage | null> {
  const db = await getDb();
  const rows = await db.select<DbChatMessage[]>(
    "SELECT * FROM chat_messages WHERE id = $1 LIMIT 1",
    [id],
  );
  return rows[0] ?? null;
}

/**
 * Mark a set of tool calls as undone in a persisted send group. Used by
 * the Undo flow.
 *
 * The records stay in place so the chat keeps a visible receipt — the
 * UI renders an "undone" chip with strike-through, and the model still
 * sees the assistant.tool_calls when replaying history. What changes:
 *  - Each matching `assistant.tool_calls[]` JSON entry gets `undone: true`
 *    so the renderer can style it grayed out.
 *  - Each paired `role='tool'` row's `content` is rewritten to
 *    "(undone by user)" and `status` flipped to `"undone"`. On replay,
 *    the model sees the result was reverted and won't claim the action
 *    is still in effect.
 *
 * This is a balance: the previous implementation deleted the records
 * outright, which left assistant prose ("I pinned it") in the chat with
 * no corresponding tool chip — incoherent both visually and to the
 * model.
 */
export async function markToolCallsAsUndone(
  contextKey: string,
  sendId: string,
  callIds: string[],
): Promise<void> {
  if (callIds.length === 0) return;
  const db = await getReadyDb();

  // 1. Rewrite tool result rows for the undone calls.
  const undoneContent = "(undone by user)";
  for (const cid of callIds) {
    await db.execute(
      `UPDATE chat_messages
       SET content = $1, status = 'undone'
       WHERE context_key = $2 AND send_id = $3
         AND role = 'tool' AND tool_call_id = $4`,
      [undoneContent, contextKey, sendId, cid],
    );
  }

  // 2. Stamp each assistant row's tool_calls JSON entry with undone=true.
  const rows = await db.select<DbChatMessage[]>(
    `SELECT * FROM chat_messages
     WHERE context_key = $1 AND send_id = $2
       AND role = 'assistant' AND tool_calls IS NOT NULL`,
    [contextKey, sendId],
  );
  const callIdSet = new Set(callIds);
  for (const row of rows) {
    if (!row.tool_calls) continue;
    let parsed: unknown;
    try {
      parsed = JSON.parse(row.tool_calls);
    } catch {
      continue;
    }
    if (!Array.isArray(parsed)) continue;
    let mutated = false;
    const next = parsed.map((p) => {
      if (
        typeof p === "object" &&
        p &&
        callIdSet.has((p as { id?: string }).id ?? "")
      ) {
        mutated = true;
        return { ...(p as object), undone: true };
      }
      return p;
    });
    if (!mutated) continue;
    await db.execute(
      "UPDATE chat_messages SET tool_calls = $1 WHERE id = $2",
      [JSON.stringify(next), row.id],
    );
  }
}

// --- Chat context settings (per-chat model override) ---

function parseModelRef(text: string | null): ModelRef | null {
  if (text === null) return null;
  const v = JSON.parse(text) as Partial<ModelRef>;
  return typeof v.kind === "string" && typeof v.label === "string" && typeof v.model === "string"
    ? { kind: v.kind, label: v.label, model: v.model }
    : null;
}

/**
 * The chat-bar override for a chat context, or null when the context follows
 * the defaults.
 */
export async function getChatContextModelRef(contextKey: string): Promise<ModelRef | null> {
  const db = await getReadyDb();
  const rows = await db.select<{ model_ref: string | null }[]>(
    "SELECT model_ref FROM chat_context_settings WHERE context_key = $1 LIMIT 1",
    [contextKey],
  );
  return parseModelRef(rows[0]?.model_ref ?? null);
}

export async function setChatContextModelRef(contextKey: string, ref: ModelRef): Promise<void> {
  const db = await getReadyDb();
  await db.execute(
    `INSERT INTO chat_context_settings (context_key, model_ref, updated_at)
     VALUES ($1, $2, $3)
     ON CONFLICT(context_key) DO UPDATE SET
       model_ref = excluded.model_ref,
       updated_at = excluded.updated_at`,
    [contextKey, JSON.stringify(ref), new Date().toISOString()],
  );
}

/** Every chat's override. */
export async function listChatContextModelRefs(): Promise<ModelRef[]> {
  const db = await getReadyDb();
  const rows = await db.select<{ model_ref: string }[]>(
    "SELECT model_ref FROM chat_context_settings WHERE model_ref IS NOT NULL",
  );
  return rows.map((r) => parseModelRef(r.model_ref)).filter((ref) => ref !== null);
}

/** Remove a chat's override, so it follows the defaults again. */
export async function clearChatContextModelRef(contextKey: string): Promise<void> {
  const db = await getReadyDb();
  await db.execute("DELETE FROM chat_context_settings WHERE context_key = $1", [contextKey]);
}

/**
 * One-time v35 backfill: translate each row's `profile_id` into `model_ref`
 * through the keyless Profile → reference map, then null `profile_id`. A row
 * whose Profile is unknown is deleted: it already followed the defaults,
 * because the send path skipped a dangling Profile override. Safe to re-run
 * after an interruption, because translated rows no longer carry a
 * `profile_id`.
 */
export async function backfillChatContextModelRefs(
  refsByProfileId: Record<string, ModelRef>,
): Promise<void> {
  const db = await getReadyDb();
  const rows = await db.select<{ context_key: string; profile_id: string }[]>(
    "SELECT context_key, profile_id FROM chat_context_settings WHERE profile_id IS NOT NULL",
  );
  for (const { context_key, profile_id } of rows) {
    const ref = refsByProfileId[profile_id];
    if (ref) {
      await db.execute(
        "UPDATE chat_context_settings SET model_ref = $1, profile_id = NULL WHERE context_key = $2",
        [JSON.stringify(ref), context_key],
      );
    } else {
      await db.execute("DELETE FROM chat_context_settings WHERE context_key = $1", [context_key]);
    }
  }
  await db.execute(
    "DELETE FROM chat_context_settings WHERE profile_id IS NULL AND model_ref IS NULL",
  );
}

/**
 * Move every chat override that names provider `from` to provider `to`. Runs
 * in the same user step as renaming a provider, the one action that rewrites
 * stored choices.
 */
export async function moveChatContextModelRefs(
  from: Pick<ModelRef, "kind" | "label">,
  to: Pick<ModelRef, "kind" | "label">,
): Promise<void> {
  const db = await getReadyDb();
  const rows = await db.select<{ context_key: string; model_ref: string }[]>(
    "SELECT context_key, model_ref FROM chat_context_settings WHERE model_ref IS NOT NULL",
  );
  for (const row of rows) {
    const ref = parseModelRef(row.model_ref);
    if (!ref || ref.kind !== from.kind || ref.label !== from.label) continue;
    await db.execute(
      "UPDATE chat_context_settings SET model_ref = $1 WHERE context_key = $2",
      [JSON.stringify({ ...ref, kind: to.kind, label: to.label }), row.context_key],
    );
  }
}

// --- Dictation history ---

export interface DbDictationHistory {
  id: string;
  slot_id: string;
  slot_name: string;
  input_text: string;
  output_text: string;
  ai_enabled: number;
  ai_prompt: string | null;
  output_action: string;
  wav_file_path: string | null;
  wav_duration_seconds: number | null;
  session_id: string | null;
  created_at: string;
}

export async function insertDictationHistory(
  entry: Omit<DbDictationHistory, "created_at">,
): Promise<void> {
  const db = await getReadyDb();
  await db.execute(
    `INSERT INTO dictation_history (id, slot_id, slot_name, input_text, output_text, ai_enabled, ai_prompt, output_action, wav_file_path, wav_duration_seconds, session_id)
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)`,
    [
      entry.id,
      entry.slot_id,
      entry.slot_name,
      entry.input_text,
      entry.output_text,
      entry.ai_enabled ? 1 : 0,
      entry.ai_prompt,
      entry.output_action,
      entry.wav_file_path,
      entry.wav_duration_seconds,
      entry.session_id,
    ],
  );
  // S3 dictation fold-in: back the dictation's WAV up to the sync relay so it can round-trip
  // to peers (fire-and-forget; durable + backfill-healed, no-op when sync is off).
  if (entry.wav_file_path) {
    enqueueAudioForDictation(entry.id);
  }
}

export async function listDictationHistory(
  limit = 200,
): Promise<DbDictationHistory[]> {
  const db = await getDb();
  return await db.select<DbDictationHistory[]>(
    "SELECT * FROM dictation_history ORDER BY created_at DESC LIMIT $1",
    [limit],
  );
}

export async function getDictationHistoryEntry(
  id: string,
): Promise<DbDictationHistory | null> {
  const db = await getDb();
  const rows = await db.select<DbDictationHistory[]>(
    "SELECT * FROM dictation_history WHERE id = $1",
    [id],
  );
  return rows[0] ?? null;
}

export async function deleteDictationHistoryEntry(
  id: string,
): Promise<void> {
  const db = await getReadyDb();
  await db.execute("DELETE FROM dictation_history WHERE id = $1", [id]);
}

export async function clearDictationHistory(): Promise<void> {
  const db = await getReadyDb();
  await db.execute("DELETE FROM dictation_history");
}

export async function updateDictationHistorySessionId(
  id: string,
  sessionId: string,
): Promise<void> {
  const db = await getReadyDb();
  await db.execute(
    "UPDATE dictation_history SET session_id = $1 WHERE id = $2",
    [sessionId, id],
  );
}

// --- Dictation session link cleanup ---

export async function clearDictationSessionLink(
  sessionId: string,
): Promise<void> {
  const db = await getReadyDb();
  await db.execute(
    "UPDATE dictation_history SET session_id = NULL WHERE session_id = $1",
    [sessionId],
  );
}

