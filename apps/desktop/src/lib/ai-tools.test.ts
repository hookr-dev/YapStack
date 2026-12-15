import { describe, it, expect, vi, beforeEach } from "vitest";

// Mock db.ts to prevent Tauri import chain
vi.mock("@/lib/db", () => ({
  updateSessionTitle: vi.fn(),
  getNote: vi.fn(),
  saveNote: vi.fn(),
  createNoteVersion: vi.fn(),
  togglePin: vi.fn(),
  getSession: vi.fn(),
  getTagByName: vi.fn(),
  createTag: vi.fn(),
  addSessionTag: vi.fn(),
  removeSessionTag: vi.fn(),
  addSessionToFolder: vi.fn(),
  removeSessionFromFolder: vi.fn(),
  listFolders: vi.fn().mockResolvedValue([]),
  listAllSessionFolders: vi.fn().mockResolvedValue([]),
  getSessionsByIds: vi.fn().mockResolvedValue([]),
  searchLibrary: vi.fn(),
}));

vi.mock("@/lib/folder-tree", () => ({
  findBranchConflicts: vi.fn().mockReturnValue([]),
  getFolderPath: vi.fn().mockReturnValue([]),
  buildFolderTree: vi.fn().mockReturnValue([]),
}));

vi.mock("@/lib/ai", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./ai")>();
  return {
    ...actual,
    markdownToBasicHtml: vi.fn((s: string) => `<p>${s}</p>`),
    assembleFolderTreeContext: vi.fn().mockReturnValue(""),
  };
});

import {
  convertCitationsToSegmentRefs,
  getRegisteredTools,
  executeTool,
} from "./ai-tools";
import { searchLibrary, type DbSegment } from "./db";
import type { LibraryHit } from "./types";
import { useAppStore } from "@/stores/appStore";

function makeSegment(overrides: Partial<DbSegment> & { id: string }): DbSegment {
  return {
    session_id: "s1",
    source: "Mic",
    text: "test",
    audio_offset_seconds: 0,
    chunk_duration_seconds: 5,
    confidence: 0.9,
    created_at: "",
    chunk_index: 0,
    original_text: null,
    edited_at: null,
    deleted_at: null,
    hidden: 0,
    ...overrides,
  };
}

describe("convertCitationsToSegmentRefs", () => {
  it("passes through text without citations", () => {
    expect(convertCitationsToSegmentRefs("Hello world", [])).toBe(
      "Hello world",
    );
  });

  it("replaces a single citation with matched segment", () => {
    const segments = [makeSegment({ id: "abc123", audio_offset_seconds: 65 })];
    const result = convertCitationsToSegmentRefs(
      "See [[seg:abc123]]",
      segments,
    );
    expect(result).toContain('data-segment-id="abc123"');
    expect(result).toContain('data-timestamp="1:05"');
    expect(result).toContain('data-offset="65"');
  });

  it("keeps an unmatched citation as an unlabelled pending pill, never a hex label", () => {
    const result = convertCitationsToSegmentRefs(
      "See [[seg:ffff0000aaaa]] here",
      [makeSegment({ id: "abc123", audio_offset_seconds: 5 })],
    );
    expect(result).toBe(
      'See <span data-segment-ref="" data-segment-id="ffff0000aaaa" data-timestamp="" data-offset="0"></span> here',
    );
  });

  it("resolves a pending pill once its segment exists", () => {
    const pending = convertCitationsToSegmentRefs("See [[seg:late-seg]]", [
      makeSegment({ id: "other", audio_offset_seconds: 5 }),
    ]);
    const healed = convertCitationsToSegmentRefs(pending, [
      makeSegment({ id: "late-seg", audio_offset_seconds: 65 }),
    ]);
    expect(healed).toContain('data-segment-id="late-seg" data-timestamp="1:05"');
  });

  it("replaces multiple citations", () => {
    const segments = [
      makeSegment({ id: "a1", audio_offset_seconds: 0 }),
      makeSegment({ id: "b2", audio_offset_seconds: 30 }),
    ];
    const result = convertCitationsToSegmentRefs(
      "First [[seg:a1]] and second [[seg:b2]]",
      segments,
    );
    expect(result).toContain('data-segment-id="a1"');
    expect(result).toContain('data-segment-id="b2"');
  });

  it("handles citation at start and end", () => {
    const segments = [makeSegment({ id: "x1", audio_offset_seconds: 0 })];
    const result = convertCitationsToSegmentRefs("[[seg:x1]]", segments);
    expect(result).toContain("data-segment-ref");
    expect(result).not.toContain("[[seg:");
  });
});

describe("getRegisteredTools", () => {
  it("returns the registered tools", () => {
    const tools = getRegisteredTools();
    const names = tools.map((t) =>
      t.type === "function" ? t.function.name : "",
    );
    expect(names).toContain("update_title");
    expect(names).toContain("save_to_notes");
    expect(names).toContain("pin_session");
    expect(names).toContain("tag_session");
    expect(names).toContain("search_folders");
    expect(names).toContain("add_session_to_folder");
    expect(names).not.toContain("add_to_folder");
    expect(names).not.toContain("get_folder_context");
  });
});


describe("local-write refresh signals are emitted by the tool itself (atomic with the write)", () => {
  const sctx = {
    scope: "session",
    sessionId: "s1",
    currentTitle: "Old",
    currentNote: null,
    isPinned: false,
  } as const;

  beforeEach(() => {
    useAppStore.setState({
      noteRefreshCounter: 0,
      noteRefreshSessionId: null,
      sessionMetaRefreshCounter: 0,
      sessionMetaRefreshSessionId: null,
    });
  });

  // Fix for the atomic-bump residual: the signal must originate AT the write
  // (in the tool, no await between) — not post-hoc in handleToolsExecuted — so an
  // open editor's in-flight save yields instead of clobbering the AI write.
  it("update_title bumps the session-meta signal for its session", async () => {
    const before = useAppStore.getState().sessionMetaRefreshCounter;
    await executeTool("update_title", { title: "New Title" }, sctx);
    expect(useAppStore.getState().sessionMetaRefreshCounter).toBeGreaterThan(before);
    expect(useAppStore.getState().sessionMetaRefreshSessionId).toBe("s1");
  });

  it("save_to_notes bumps the note-refresh signal for its session", async () => {
    const before = useAppStore.getState().noteRefreshCounter;
    await executeTool("save_to_notes", { content: "summary", mode: "replace" }, sctx);
    expect(useAppStore.getState().noteRefreshCounter).toBeGreaterThan(before);
    expect(useAppStore.getState().noteRefreshSessionId).toBe("s1");
  });
});

describe("search_sessions", () => {
  const hit = (h: Partial<LibraryHit> & Pick<LibraryHit, "kind">): LibraryHit => ({
    sessionId: "s1",
    title: "Weekly",
    dictationId: null,
    slotName: null,
    source: null,
    speakerId: null,
    snippet: [
      { text: "the ", matched: false },
      { text: "budget", matched: true },
    ],
    allWords: true,
    ...h,
  });
  const search = async (allowedSessionIds: string[]) => {
    const done = await executeTool(
      "search_sessions",
      {
        query: "budget launch",
        filters: { folder_id: "f1", pinned: null },
        limit: null,
      },
      { scope: "retrieval", allowedSessionIds },
    );
    if (!done) throw new Error("search_sessions is not registered");
    return done;
  };

  it("keeps the ranked order and one result per session, naming the speaker", async () => {
    useAppStore.setState((s) => ({
      settings: { ...s.settings, speakerNames: { s1: { 2: "Ana" } } },
    }));
    vi.mocked(searchLibrary).mockResolvedValue({
      allWordsFirst: true,
      hits: [
        hit({ kind: "transcript", source: "System", speakerId: 2 }),
        hit({ kind: "title" }),
        hit({ kind: "note", sessionId: "s2", title: "", allWords: false }),
      ],
    });
    const { result, observation } = await search(["s1", "s2"]);
    expect(observation?.affectedIds).toEqual(["s1", "s2"]);
    expect(result).toContain("source=segment matched=all words\n  snippet: (Ana) the budget");
    expect(result).toContain('title="Untitled"');
    expect(result).toContain("source=note matched=some words");
  });

  it("searches only the chat's sessions", async () => {
    vi.mocked(searchLibrary).mockResolvedValue({ hits: [], allWordsFirst: true });
    await search(["s1"]);
    expect(searchLibrary).toHaveBeenLastCalledWith(
      "budget launch",
      expect.objectContaining({
        kinds: ["title", "note", "transcript"],
        sessionIds: ["s1"],
        folderId: "f1",
        pinned: null,
      }),
    );
  });
});
