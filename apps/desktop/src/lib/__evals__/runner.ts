/**
 * Test-time DB stub backing the eval cases. Implements the subset of the
 * `@/lib/db` surface that Tools touch, against an in-memory state object.
 *
 * Why an in-memory stub instead of mocking each function per case: cases
 * declare the world (sessions, folders, notes, segments) and the runner
 * builds the closures once. Tools call the stub the same way they call
 * the real DB, including for mutations. This makes round-trip assertions
 * (mutation followed by another tool reading the new state) work
 * naturally.
 */
import type {
  DbSession,
  DbFolder,
  DbSessionFolder,
  DbSegment,
  DbTag,
  DbNote,
  DbSessionTag,
  DbDictationHistory,
} from "@/lib/db";
import type { LibraryHit, LibraryResults, LibrarySearch } from "@/lib/types";
import { isVisibleSegment } from "@/lib/ai";
import type { EvalFixture } from "./types";

export interface EvalDbStub {
  state: {
    sessions: DbSession[];
    folders: DbFolder[];
    sessionFolders: DbSessionFolder[];
    notes: Map<string, string>;
    segments: Map<string, DbSegment[]>;
    tags: DbTag[];
    sessionTags: DbSessionTag[];
    dictations: DbDictationHistory[];
  };
  module: Record<string, unknown>;
}

export function buildEvalDbStub(fixture: EvalFixture): EvalDbStub {
  const state: EvalDbStub["state"] = {
    sessions: fixture.sessions.map((s) => ({ ...s })),
    folders: fixture.folders.map((f) => ({ ...f })),
    sessionFolders: fixture.sessionFolders.map((sf) => ({ ...sf })),
    notes: new Map(Object.entries(fixture.notes)),
    segments: new Map(
      Object.entries(fixture.segments).map(([k, v]) => [k, v.map((s) => ({ ...s }))]),
    ),
    tags: fixture.tags.map((t) => ({ ...t })),
    sessionTags: fixture.sessionTags.map((st) => ({ ...st })),
    dictations: (fixture.dictations ?? []).map((d) => ({ ...d })),
  };

  // Lightweight LIKE substring match used for searches in the stub. The
  // production code uses FTS5; for the eval harness, substring is enough
  // and keeps fixtures readable.
  const matches = (haystack: string | null | undefined, needle: string) =>
    !!haystack && haystack.toLowerCase().includes(needle.toLowerCase().trim());

  const moduleStub: Record<string, unknown> = {
    listSessions: async () => state.sessions.map((s) => ({ ...s })),
    getSession: async (id: string) =>
      state.sessions.find((s) => s.id === id) ?? null,
    getSessionsByIds: async (ids: string[]) =>
      state.sessions.filter((s) => ids.includes(s.id)).map((s) => ({ ...s })),
    updateSessionTitle: async (id: string, title: string) => {
      const s = state.sessions.find((x) => x.id === id);
      if (s) s.title = title;
    },
    togglePin: async (id: string) => {
      const s = state.sessions.find((x) => x.id === id);
      if (s) s.is_pinned = s.is_pinned === 1 ? 0 : 1;
    },

    listFolders: async () => state.folders.map((f) => ({ ...f })),
    listAllSessionFolders: async () =>
      state.sessionFolders.map((sf) => ({ ...sf })),
    addSessionToFolder: async (sessionId: string, folderId: string) => {
      if (
        !state.sessionFolders.some(
          (sf) => sf.session_id === sessionId && sf.folder_id === folderId,
        )
      ) {
        state.sessionFolders.push({
          session_id: sessionId,
          folder_id: folderId,
          created_at: new Date().toISOString(),
        });
      }
    },
    removeSessionFromFolder: async (sessionId: string, folderId: string) => {
      state.sessionFolders = state.sessionFolders.filter(
        (sf) => !(sf.session_id === sessionId && sf.folder_id === folderId),
      );
    },

    getNote: async (sessionId: string): Promise<DbNote | null> => {
      const content = state.notes.get(sessionId);
      return content === undefined
        ? null
        : {
            id: `note-${sessionId}`,
            session_id: sessionId,
            content,
            updated_at: "",
          };
    },
    saveNote: async (sessionId: string, content: string) => {
      state.notes.set(sessionId, content);
    },
    // No-op in eval fixtures — version-history isn't asserted by any case.
    createNoteVersion: async () => {},

    getSessionSegments: async (sessionId: string) =>
      (state.segments.get(sessionId) ?? []).map((s) => ({ ...s })),

    listTags: async () => state.tags.map((t) => ({ ...t })),
    getTagByName: async (name: string) =>
      state.tags.find((t) => t.name.toLowerCase() === name.toLowerCase()) ??
      null,
    createTag: async (id: string, name: string) => {
      state.tags.push({
        id,
        name,
        color: null,
        created_at: new Date().toISOString(),
      });
    },
    addSessionTag: async (
      sessionId: string,
      tagId: string,
      source: "manual" | "auto" | "ai",
    ) => {
      if (
        !state.sessionTags.some(
          (st) => st.session_id === sessionId && st.tag_id === tagId,
        )
      ) {
        state.sessionTags.push({
          session_id: sessionId,
          tag_id: tagId,
          source,
          confidence: null,
          created_at: new Date().toISOString(),
        });
      }
    },
    removeSessionTag: async (sessionId: string, tagId: string) => {
      state.sessionTags = state.sessionTags.filter(
        (st) => !(st.session_id === sessionId && st.tag_id === tagId),
      );
    },
    getSessionTagIds: async (sessionId: string) =>
      state.sessionTags
        .filter((st) => st.session_id === sessionId)
        .map((st) => st.tag_id),
    getSessionTagRows: async (sessionId: string) =>
      state.sessionTags
        .filter((st) => st.session_id === sessionId)
        .map((st) => ({ ...st })),

    // One hit per kind and session, titles first. Substring match in lieu of
    // the real search in `yapstack-library`.
    searchLibrary: async (
      query: string,
      options: Partial<LibrarySearch> = {},
    ): Promise<LibraryResults> => {
      const hit = (h: Partial<LibraryHit> & Pick<LibraryHit, "kind">, text: string) => ({
        sessionId: null,
        title: null,
        dictationId: null,
        slotName: null,
        source: null,
        speakerId: null,
        allWords: true,
        snippet: [{ text, matched: true }],
        ...h,
      });
      const { folderId, pinned, sessionIds, kinds = [], limit = 50 } = options;
      const sessions = state.sessions.filter(
        (s) =>
          (!sessionIds || sessionIds.includes(s.id)) &&
          (pinned == null || (s.is_pinned === 1) === pinned) &&
          (!folderId ||
            state.sessionFolders.some(
              (sf) => sf.session_id === s.id && sf.folder_id === folderId,
            )),
      );
      const titles: LibraryHit[] = [];
      const notes: LibraryHit[] = [];
      const transcripts: LibraryHit[] = [];
      for (const s of sessions) {
        const of = { sessionId: s.id, title: s.title };
        if (matches(s.title, query)) titles.push(hit({ ...of, kind: "title" }, s.title));
        const note = state.notes.get(s.id);
        if (note && matches(note, query)) notes.push(hit({ ...of, kind: "note" }, note));
        const seg = (state.segments.get(s.id) ?? []).find(
          (g) => isVisibleSegment(g) && matches(g.text, query),
        );
        if (seg) {
          const speaker = { source: seg.source, speakerId: seg.speaker_id ?? null };
          transcripts.push(hit({ ...of, ...speaker, kind: "transcript" }, seg.text));
        }
      }
      const dictations = state.dictations.flatMap((d) => {
        const text = [d.output_text, d.input_text].find((t) => matches(t, query));
        if (!text) return [];
        const of = { dictationId: d.id, slotName: d.slot_name, sessionId: d.session_id };
        return [hit({ ...of, kind: "dictation" }, text)];
      });
      const hits = [...titles, ...notes, ...transcripts, ...dictations]
        .filter((h) => kinds.length === 0 || kinds.includes(h.kind))
        .slice(0, limit);
      return { hits, allWordsFirst: true };
    },
    searchFolders: async (query: string) =>
      state.folders
        .filter((f) => matches(f.name, query))
        .map((f) => ({ id: f.id, name: f.name })),
    listDictationHistory: async (): Promise<DbDictationHistory[]> =>
      state.dictations.map((d) => ({ ...d })),

    updateSegmentText: async (id: string, newText: string) => {
      for (const segs of state.segments.values()) {
        const seg = segs.find((s) => s.id === id);
        if (seg) {
          if (seg.original_text == null) seg.original_text = seg.text;
          seg.text = newText;
          seg.edited_at = new Date().toISOString();
          return;
        }
      }
    },
  };

  return { state, module: moduleStub };
}
