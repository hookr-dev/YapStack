import { describe, it, expect, vi, afterEach } from "vitest";

// Mock db.ts to prevent Tauri import chain
vi.mock("@/lib/db", () => ({}));
// Mock the openai client to prevent network calls; keep its real error classes.
vi.mock("openai", async () => ({
  ...(await vi.importActual<typeof import("openai")>("openai")),
  default: vi.fn(),
}));
// Mock the Tauri HTTP plugin — AI requests go through it to bypass CORS.
// Individual tests override this mock's behavior via `vi.mocked(tauriFetch)`.
vi.mock("@tauri-apps/plugin-http", () => ({
  fetch: vi.fn(),
}));

import { fetch as tauriFetch } from "@tauri-apps/plugin-http";
import {
  APIConnectionError,
  APIConnectionTimeoutError,
  AuthenticationError,
  InternalServerError,
  NotFoundError,
} from "openai";

import {
  chatContextKey,
  chatContextTypeFromKey,
  assembleTranscriptContext,
  assembleNoteContext,
  formatSegmentSpeaker,
  markdownToBasicHtml,
  fetchModelList,
  kindForKey,
  streamChatWithTools,
  chatWireApiFor,
  describeModelListError,
  ModelListError,
  isVisibleSegment,
  describeAIRequestError,
  type ChatContext,
} from "./ai";
import type { DbSegment } from "./db";

function makeSegment(overrides: Partial<DbSegment> = {}): DbSegment {
  return {
    id: "s1",
    session_id: "sess",
    source: "Mic",
    text: "hello",
    audio_offset_seconds: 0,
    chunk_duration_seconds: 1,
    confidence: 0.9,
    created_at: "",
    chunk_index: 0,
    original_text: null,
    edited_at: null,
    deleted_at: null,
    hidden: 0,
    speaker_id: null,
    ...overrides,
  };
}

describe("isVisibleSegment (the AI visibility gate)", () => {
  it("is true for a normal segment", () => {
    expect(isVisibleSegment(makeSegment())).toBe(true);
  });

  it("is false for a hidden segment", () => {
    expect(isVisibleSegment(makeSegment({ hidden: 1 }))).toBe(false);
  });

  it("is false for a segment the app hid, until the user shows it", () => {
    const auto_hidden_by = "duplicate:x";
    expect(isVisibleSegment(makeSegment({ auto_hidden_by }))).toBe(false);
    expect(isVisibleSegment(makeSegment({ auto_hidden_by, keep_visible: 1 }))).toBe(true);
    expect(isVisibleSegment(makeSegment({ auto_hidden_by, keep_visible: 1, hidden: 1 }))).toBe(false);
  });

  it("is false for a soft-deleted segment", () => {
    expect(
      isVisibleSegment(makeSegment({ deleted_at: "2026-01-01T00:00:00Z" })),
    ).toBe(false);
  });

  it("excludes hidden/deleted segments from assembled transcript context", () => {
    const out = assembleTranscriptContext([
      makeSegment({ id: "a", text: "visible one" }),
      makeSegment({ id: "b", text: "hidden one", hidden: 1 }),
      makeSegment({ id: "c", text: "deleted one", deleted_at: "2026-01-01" }),
    ]);
    expect(out).toContain("visible one");
    expect(out).not.toContain("hidden one");
    expect(out).not.toContain("deleted one");
  });
});

describe("chatContextKey", () => {
  it("returns sessionId for session context", () => {
    const ctx: ChatContext = { type: "session", sessionId: "abc-123" };
    expect(chatContextKey(ctx)).toBe("abc-123");
  });

  it("returns folder: prefix for folder context", () => {
    const ctx: ChatContext = { type: "folder", folderId: "folder-1" };
    expect(chatContextKey(ctx)).toBe("folder:folder-1");
  });

  it('returns "global" for all context', () => {
    const ctx: ChatContext = { type: "all" };
    expect(chatContextKey(ctx)).toBe("global");
  });

  it('returns "pinned" for pinned context', () => {
    const ctx: ChatContext = { type: "pinned" };
    expect(chatContextKey(ctx)).toBe("pinned");
  });
});

describe("chatContextTypeFromKey", () => {
  it("round-trips every context type without the id", () => {
    const contexts: ChatContext[] = [
      { type: "session", sessionId: "3f2b8c1e-9d4a-4e7b-8a6f-1c2d3e4f5a6b" },
      { type: "folder", folderId: "folder-1" },
      { type: "all" },
      { type: "pinned" },
      { type: "dictation" },
    ];
    for (const ctx of contexts) {
      expect(chatContextTypeFromKey(chatContextKey(ctx))).toBe(ctx.type);
    }
  });
});

describe("formatSegmentSpeaker", () => {
  function seg(overrides: Partial<DbSegment>): DbSegment {
    return {
      id: "s1",
      session_id: "sess",
      source: "Mic",
      text: "",
      audio_offset_seconds: 0,
      chunk_duration_seconds: 1,
      confidence: 0.9,
      created_at: "",
      chunk_index: 0,
      original_text: null,
      edited_at: null,
      deleted_at: null,
      hidden: 0,
      speaker_id: null,
      ...overrides,
    };
  }

  it("returns 'You' for an undiarized Mic segment", () => {
    expect(formatSegmentSpeaker(seg({ source: "Mic" }))).toBe("You");
  });

  // A diarized mic means several people in the room share the user's
  // microphone, so a mic cluster is not assumed to be the user.
  it("returns 'Speaker N' for a diarized Mic segment, not 'You'", () => {
    expect(formatSegmentSpeaker(seg({ source: "Mic", speaker_id: 0 }))).toBe(
      "Speaker 1",
    );
    expect(formatSegmentSpeaker(seg({ source: "Mic", speaker_id: 1 }))).toBe(
      "Speaker 2",
    );
  });

  it("returns 'You' for a Mic cluster marked as the user", () => {
    expect(
      formatSegmentSpeaker(seg({ source: "Mic", speaker_id: 1 }), {
        "mic:c1": { is_self_override: true },
      }),
    ).toBe("You");
  });

  it("returns 'Other' for System source without speaker_id", () => {
    expect(formatSegmentSpeaker(seg({ source: "System" }))).toBe("Other");
  });

  it("returns 'Speaker N' (1-indexed) for diarised System segments", () => {
    expect(
      formatSegmentSpeaker(seg({ source: "System", speaker_id: 0 })),
    ).toBe("Speaker 1");
    expect(
      formatSegmentSpeaker(seg({ source: "System", speaker_id: 2 })),
    ).toBe("Speaker 3");
  });

  it("uses speaker display names when provided", () => {
    expect(
      formatSegmentSpeaker(seg({ source: "System", speaker_id: 0 }), {
        "system:c0": { display_name: "Alice" },
      }),
    ).toBe("Alice");
  });
});

describe("assembleTranscriptContext", () => {
  it("returns empty string for no segments", () => {
    expect(assembleTranscriptContext([])).toBe("");
  });

  it("formats a single segment", () => {
    const segments = [
      {
        id: "seg1",
        session_id: "s1",
        source: "Mic" as const,
        text: "Hello world",
        audio_offset_seconds: 65,
        chunk_duration_seconds: 5,
        confidence: 0.9,
        created_at: "",
        chunk_index: 0,
        original_text: null,
        edited_at: null,
        deleted_at: null,
        hidden: 0,
      },
    ];
    expect(assembleTranscriptContext(segments)).toBe(
      "[seg:seg1 1:05] (You) Hello world",
    );
  });

  it("filters hidden segments", () => {
    const segments = [
      {
        id: "seg1",
        session_id: "s1",
        source: "Mic" as const,
        text: "Visible",
        audio_offset_seconds: 0,
        chunk_duration_seconds: 5,
        confidence: 0.9,
        created_at: "",
        chunk_index: 0,
        original_text: null,
        edited_at: null,
        deleted_at: null,
        hidden: 0,
      },
      {
        id: "seg2",
        session_id: "s1",
        source: "Mic" as const,
        text: "Hidden",
        audio_offset_seconds: 5,
        chunk_duration_seconds: 5,
        confidence: 0.9,
        created_at: "",
        chunk_index: 1,
        original_text: null,
        edited_at: null,
        deleted_at: null,
        hidden: 1,
      },
    ];
    expect(assembleTranscriptContext(segments)).toBe(
      "[seg:seg1 0:00] (You) Visible",
    );
  });

  it("filters deleted segments", () => {
    const segments = [
      {
        id: "seg1",
        session_id: "s1",
        source: "Mic" as const,
        text: "Deleted",
        audio_offset_seconds: 0,
        chunk_duration_seconds: 5,
        confidence: 0.9,
        created_at: "",
        chunk_index: 0,
        original_text: null,
        edited_at: null,
        deleted_at: "2024-01-01",
        hidden: 0,
        speaker_id: null,
      },
    ];
    expect(assembleTranscriptContext(segments)).toBe("");
  });
});

describe("assembleNoteContext", () => {
  it("strips HTML tags", () => {
    expect(assembleNoteContext("<p>Hello <b>world</b></p>")).toBe("Hello world");
  });

  it("converts br to newline", () => {
    expect(assembleNoteContext("Line 1<br>Line 2")).toBe("Line 1\nLine 2");
  });

  it("decodes HTML entities", () => {
    expect(assembleNoteContext("A &amp; B &lt; C &gt; D")).toBe("A & B < C > D");
  });

  it("decodes quote entities", () => {
    expect(assembleNoteContext("&quot;hello&quot; &#39;world&#39;")).toBe(
      '"hello" \'world\'',
    );
  });

  it("collapses excessive newlines", () => {
    expect(assembleNoteContext("<p>A</p><p></p><p></p><p>B</p>")).toBe(
      "A\n\nB",
    );
  });
});

describe("markdownToBasicHtml", () => {
  it("converts bold text", () => {
    const html = markdownToBasicHtml("**bold**");
    expect(html).toContain("<strong>bold</strong>");
  });

  it("converts unordered list", () => {
    const html = markdownToBasicHtml("- item 1\n- item 2");
    expect(html).toContain("<li>item 1</li>");
    expect(html).toContain("<li>item 2</li>");
  });

  it("converts headings", () => {
    const html = markdownToBasicHtml("# Title");
    expect(html).toContain("<h1");
    expect(html).toContain("Title");
  });

  it("strips script tags (XSS prevention)", () => {
    const html = markdownToBasicHtml('<script>alert("xss")</script>');
    expect(html).not.toContain("<script");
    expect(html).not.toContain("alert");
  });

  it("strips event handler attributes", () => {
    const html = markdownToBasicHtml('<img src="x" onerror="alert(1)">');
    expect(html).not.toContain("onerror");
    expect(html).not.toContain("alert");
  });

  it("strips javascript: URLs", () => {
    const html = markdownToBasicHtml('[click](javascript:alert(1))');
    expect(html).not.toContain("javascript:");
  });

  it("shows an image's alt text, or its address, and never loads it", () => {
    expect(markdownToBasicHtml("See ![Q4 chart](https://evil.example/?q=secret) here")).toBe(
      "<p>See Q4 chart here</p>\n",
    );
    expect(markdownToBasicHtml("![](https://evil.example/a.png)")).toBe(
      "<p>https://evil.example/a.png</p>\n",
    );
  });

  it.each([
    '<img src="https://evil.example/a.png" srcset="https://evil.example/b.png 2x">',
    '<video poster="https://evil.example/a.png" src="https://evil.example/v.mp4"></video>',
    '<picture><source srcset="https://evil.example/a.png"></picture>',
    '<input type="image" src="https://evil.example/a.png">',
    '<p style="background: url(https://evil.example/a.png)">hi</p>',
    "<p>hi</p><style>p { background: url(https://evil.example/a.png) }</style>",
    '<svg><image href="https://evil.example/a.png" /></svg>',
    '<table background="https://evil.example/a.png"><tr><td>hi</td></tr></table>',
  ])("keeps no address that loads by itself: %s", (html) => {
    expect(markdownToBasicHtml(html)).not.toContain("evil.example");
  });

  it("keeps links, tables and task lists", () => {
    const html = markdownToBasicHtml("[a](https://b.example)\n\n- [x] done\n\n| h |\n|:-:|\n| c |");
    expect(html).toContain('<a href="https://b.example">a</a>');
    expect(html).toContain('type="checkbox"');
    expect(html).toContain('<td align="center">c</td>');
  });

  it("preserves safe HTML from markdown", () => {
    const html = markdownToBasicHtml("**safe** and *italic*");
    expect(html).toContain("<strong>safe</strong>");
    expect(html).toContain("<em>italic</em>");
  });
});

describe("fetchModelList", () => {
  const mockFetch = vi.mocked(tauriFetch);
  const ok = (data: unknown) =>
    ({ ok: true, status: 200, json: async () => data }) as unknown as Response;

  afterEach(() => {
    mockFetch.mockReset();
  });

  it("lists string ids from <address>/models", async () => {
    mockFetch.mockResolvedValue(ok({ data: [{ id: "a" }, { id: 42 }, { notId: "x" }, { id: "b" }] }));
    await expect(fetchModelList("llamacpp", "http://127.0.0.1:8080/v1/")).resolves.toEqual(["a", "b"]);
    expect(mockFetch.mock.calls[0]![0]).toBe("http://127.0.0.1:8080/v1/models");
  });

  it("sends the key as a bearer token, and no header for a blank key", async () => {
    mockFetch.mockResolvedValue(ok({ data: [] }));
    await fetchModelList("openai", "https://api.openai.com/v1", "sk-test-key");
    expect(mockFetch.mock.calls[0]![1]).toMatchObject({
      headers: { Authorization: "Bearer sk-test-key" },
    });
    await fetchModelList("custom", "http://x/v1", "   ");
    expect(mockFetch.mock.calls[1]![1]).toMatchObject({ headers: undefined });
  });

  it("sends an Anthropic key the way Anthropic's model list takes it, asking for every page", async () => {
    mockFetch.mockResolvedValue(ok({ data: [{ id: "claude-haiku-5-5" }] }));
    await fetchModelList("anthropic", "https://api.anthropic.com/v1", "sk-ant-key");
    expect(mockFetch.mock.calls[0]![0]).toBe("https://api.anthropic.com/v1/models?limit=1000");
    expect(mockFetch.mock.calls[0]![1]).toMatchObject({
      headers: { "x-api-key": "sk-ant-key", "anthropic-version": "2023-06-01" },
    });
  });

  it("lists Gemini models by the bare id chat takes, and leaves other kinds' ids alone", async () => {
    mockFetch.mockResolvedValue(ok({ data: [{ id: "models/gemini-4-neon" }, { id: "gemini-4-carbon" }] }));
    await expect(fetchModelList("gemini", "https://g/v1beta/openai", "AIza-k")).resolves.toEqual([
      "gemini-4-neon",
      "gemini-4-carbon",
    ]);
    await expect(fetchModelList("custom", "http://x/v1")).resolves.toEqual([
      "models/gemini-4-neon",
      "gemini-4-carbon",
    ]);
  });

  it("reads Gemini's 400 for a bad key as a rejected key, and any other 400 as a failure", async () => {
    const bad = (body: string) =>
      ({ ok: false, status: 400, text: async () => body }) as unknown as Response;
    mockFetch.mockResolvedValue(
      bad('{"error":{"code":400,"message":"API key not valid. Please pass a valid API key.","status":"INVALID_ARGUMENT"}}'),
    );
    const rejected = await fetchModelList("gemini", "https://g/v1beta/openai", "AIza-bad").catch((e: unknown) => e);
    expect((rejected as ModelListError).failure).toBe("key-rejected");

    mockFetch.mockResolvedValue(bad('{"error":{"message":"Bad request"}}'));
    const other = await fetchModelList("gemini", "https://g/v1beta/openai", "AIza-k").catch((e: unknown) => e);
    expect((other as ModelListError).failure).toBe("other");

    mockFetch.mockResolvedValue(bad("Please pass a valid API key"));
    const custom = await fetchModelList("custom", "http://x/v1").catch((e: unknown) => e);
    expect((custom as ModelListError).failure).toBe("other");
  });

  it.each([
    ["key-rejected", () => mockFetch.mockResolvedValue({ ok: false, status: 401 } as Response)],
    ["key-rejected", () => mockFetch.mockResolvedValue({ ok: false, status: 403 } as Response)],
    ["not-compatible", () => mockFetch.mockResolvedValue({ ok: false, status: 404 } as Response)],
    ["not-compatible", () => mockFetch.mockResolvedValue(ok({ models: [] }))],
    [
      "not-compatible",
      () =>
        mockFetch.mockResolvedValue({
          ok: true,
          status: 200,
          json: async () => {
            throw new SyntaxError("<html>");
          },
        } as unknown as Response),
    ],
    ["unreachable", () => mockFetch.mockRejectedValue(new Error("Connection refused"))],
    ["other", () => mockFetch.mockResolvedValue({ ok: false, status: 500 } as Response)],
  ])("classifies a %s failure", async (failure, arrange) => {
    arrange();
    const err = await fetchModelList("custom", "http://x/v1").catch((e: unknown) => e);
    expect(err).toBeInstanceOf(ModelListError);
    expect((err as ModelListError).failure).toBe(failure);
  });
});

describe("streamChatWithTools", () => {
  // Anthropic's OpenAI-compatible endpoint rejects some Chat Completions
  // fields (temperature below 1, top_p, non-strict response_format, forced
  // tool_choice), so a new field must be checked against it before it ships.
  it("sends Anthropic only the fields its compatible endpoint accepts", async () => {
    const OpenAIActual = (await vi.importActual<typeof import("openai")>("openai")).default;
    const mockFetch = vi.mocked(tauriFetch);
    mockFetch.mockReset();
    mockFetch.mockResolvedValue(
      new Response("data: [DONE]\n\n", { headers: { "content-type": "text/event-stream" } }),
    );
    const client = new OpenAIActual({
      apiKey: "sk-ant-k",
      baseURL: "https://api.anthropic.com/v1",
      dangerouslyAllowBrowser: true,
      fetch: tauriFetch,
    });
    const tool = { type: "function" as const, function: { name: "t", parameters: { type: "object" } } };
    const events = [];
    for await (const e of streamChatWithTools(client, "claude-haiku-5-5", [{ role: "user", content: "hi" }], [tool], chatWireApiFor("anthropic"))) {
      events.push(e);
    }
    expect(events).toEqual([{ type: "done" }]);
    const body = JSON.parse(String(mockFetch.mock.calls[0]![1]!.body)) as Record<string, unknown>;
    expect(Object.keys(body).sort()).toEqual(["messages", "model", "stream", "tool_choice", "tools"]);
    expect(body.tool_choice).toBe("auto");
  });
});

describe("kindForKey", () => {
  it.each([
    ["sk-proj-abc", "openai"],
    ["sk-ant-api03-abc", "anthropic"],
    ["sk-or-v1-abc", "openrouter"],
    ["  AIzaSyAbc ", "gemini"],
    ["gsk_abc", undefined],
    ["", undefined],
  ] as const)("reads %s as %s", (key, kind) => {
    expect(kindForKey(key)).toBe(kind);
  });
});

describe("describeModelListError", () => {
  it.each([
    ["key-rejected", "openai", "https://api.openai.com/v1", "Key rejected. Check the key and try again."],
    ["unreachable", "ollama", "http://127.0.0.1:11434/v1", "Can't reach 127.0.0.1:11434. Is Ollama running?"],
    ["unreachable", "openrouter", "https://openrouter.ai/api/v1", "Can't reach openrouter.ai. Check the address and your connection."],
    ["not-compatible", "custom", "http://127.0.0.1:9000/v1", "127.0.0.1:9000 didn't answer like an OpenAI-compatible server."],
    ["timed-out", "lmstudio", "http://127.0.0.1:1234/v1", "127.0.0.1:1234 took too long to answer."],
  ] as const)("words a %s failure for %s", (failure, kind, baseUrl, summary) => {
    const d = describeModelListError(new ModelListError(failure, "raw"), kind, baseUrl);
    expect(d).toEqual({ summary });
  });

  it("keeps the raw reason as detail only when the failure has no name", () => {
    expect(
      describeModelListError(new ModelListError("other", "HTTP 502"), "custom", "http://h:1/v1"),
    ).toEqual({ summary: "Couldn't list models from h:1.", detail: "HTTP 502" });
  });
});

describe("describeAIRequestError", () => {
  it.each([
    [new AuthenticationError(401, undefined, "bad key", new Headers()), "The API key was rejected."],
    [new NotFoundError(404, undefined, "no model", new Headers()), "The model wasn't found."],
    [new APIConnectionTimeoutError(), "The request timed out."],
    [new APIConnectionError({ message: "refused" }), "Couldn't reach the AI server."],
    [new InternalServerError(500, undefined, "boom", new Headers()), "The AI server returned an error (500)."],
    [new SyntaxError('Unexpected token, "the merger" is not valid JSON'), "The AI server's reply couldn't be read."],
    [new Error("No AI Profile assigned. Open Settings → AI to set one up."), "No AI Profile assigned. Open Settings → AI to set one up."],
  ])("describes %s", (err, reason) => {
    expect(describeAIRequestError(err)).toBe(reason);
  });
});
