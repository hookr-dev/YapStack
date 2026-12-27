import type {
  DbDictationHistory,
  DbNote,
  DbSegment,
  DbSession,
} from "@/lib/db";

/** A seeded library: the rows a populated install would hold, so dev surfaces
 *  render real content without a database. Timestamps are relative to `now`
 *  so day groupings ("Today", "Yesterday") stay stable on every run. */
export interface Library {
  sessions: DbSession[];
  segments: DbSegment[];
  notes: DbNote[];
  dictation_history: DbDictationHistory[];
}

export const EMPTY_LIBRARY: Library = {
  sessions: [],
  segments: [],
  notes: [],
  dictation_history: [],
};

export const MINUTE = 60_000;
export const HOUR = 60 * MINUTE;
export const DAY = 24 * HOUR;

/** SQLite `datetime('now')` shape: UTC, space separator, no zone suffix. */
export function dbTime(ms: number): string {
  return new Date(ms).toISOString().slice(0, 19).replace("T", " ");
}

export function session(
  id: string,
  title: string,
  agoMs: number,
  now: number,
  overrides: Partial<DbSession> = {},
): DbSession {
  const created = dbTime(now - agoMs);
  return {
    id,
    title,
    created_at: created,
    updated_at: created,
    source: "Mixed",
    status: "completed",
    duration_seconds: 1_820,
    total_segments: 0,
    shown_segments: 0,
    folder_id: null,
    is_pinned: 0,
    pinned_at: null,
    session_type: "transcription",
    sort_order: 0,
    recording_device_id: null,
    ...overrides,
  };
}

function segment(
  sessionId: string,
  index: number,
  source: DbSegment["source"],
  text: string,
  createdAt: string,
): DbSegment {
  return {
    id: `${sessionId}-seg-${index}`,
    session_id: sessionId,
    source,
    text,
    audio_offset_seconds: index * 6,
    chunk_duration_seconds: 6,
    confidence: 0.94,
    created_at: createdAt,
    chunk_index: index,
    original_text: null,
    edited_at: null,
    deleted_at: null,
    hidden: 0,
    speaker_id: null,
  };
}

export function dictation(
  id: string,
  slotName: string,
  agoMs: number,
  now: number,
  input: string,
  output: string,
  overrides: Partial<DbDictationHistory> = {},
): DbDictationHistory {
  return {
    id,
    slot_id: "slot-dictate",
    slot_name: slotName,
    input_text: input,
    output_text: output,
    ai_enabled: 0,
    ai_prompt: null,
    output_action: "paste",
    wav_file_path: null,
    wav_duration_seconds: 7.4,
    session_id: null,
    created_at: dbTime(now - agoMs),
    ...overrides,
  };
}

export function seededLibrary(now: number): Library {
  const standup = session("ses-standup", "Weekly product standup", 2 * HOUR, now, {
    is_pinned: 1,
    pinned_at: dbTime(now - HOUR),
    total_segments: 4,
    shown_segments: 4,
  });
  const interview = session("ses-interview", "Customer interview: onboarding", 26 * HOUR, now, {
    duration_seconds: 2_640,
    total_segments: 2,
    shown_segments: 2,
  });
  const ideas = session("ses-ideas", "Launch checklist ideas", 3 * DAY, now, {
    session_type: "manual",
    source: "MicOnly",
    duration_seconds: null,
  });

  return {
    sessions: [standup, interview, ideas],
    segments: [
      segment(standup.id, 0, "System", "Let's start with the release blockers from last week.", standup.created_at),
      segment(standup.id, 1, "Mic", "The settings search is merged, the sync fix is still in review.", standup.created_at),
      segment(standup.id, 2, "System", "Can we ship the alpha on Thursday?", standup.created_at),
      segment(standup.id, 3, "Mic", "Yes, if the canary build passes tonight.", standup.created_at),
      segment(interview.id, 0, "System", "The first thing I did was look for the record button.", interview.created_at),
      segment(interview.id, 1, "Mic", "What did you expect to happen after you clicked it?", interview.created_at),
    ],
    notes: [
      {
        id: "note-standup",
        session_id: standup.id,
        content: "<p>Alpha ships Thursday if the canary passes.</p>",
        updated_at: standup.updated_at,
      },
      {
        id: "note-ideas",
        session_id: ideas.id,
        content: "<ul><li>Record a short demo</li><li>Update the download page</li></ul>",
        updated_at: ideas.updated_at,
      },
    ],
    dictation_history: [
      dictation(
        "dic-reply",
        "Dictate",
        5 * MINUTE,
        now,
        "thanks for the update I'll review the pull request this afternoon",
        "Thanks for the update. I'll review the pull request this afternoon.",
      ),
      dictation(
        "dic-email",
        "Email",
        40 * MINUTE,
        now,
        "hey sam can we move our call to thursday at three",
        "Hi Sam,\n\nCould we move our call to Thursday at 3pm?\n\nThanks",
        { slot_id: "slot-email", ai_enabled: 1, ai_prompt: "Rewrite as a short, friendly email." },
      ),
      dictation(
        "dic-note",
        "Dictate",
        25 * HOUR,
        now,
        "remember to export the interview transcript before friday",
        "Remember to export the interview transcript before Friday.",
        { output_action: "new-note" },
      ),
    ],
  };
}
