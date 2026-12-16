import { render, cleanup, waitFor } from "@testing-library/react";
import { describe, it, expect, vi, beforeAll, beforeEach, afterEach } from "vitest";
import {
  tauriCoreMock,
  tauriEventMock,
  tauriWindowMock,
  tauriDpiMock,
  tauriWebviewWindowMock,
  tauriSqlMock,
  tauriCommandsMock,
} from "@/test/tauri-mocks";

const { getNoteMock, saveNoteMock, getSessionSegmentsMock } = vi.hoisted(
  () => ({
    getNoteMock: vi.fn(),
    saveNoteMock: vi.fn(),
    getSessionSegmentsMock: vi.fn(),
  }),
);

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("sonner", () => ({
  toast: { info: vi.fn(), error: vi.fn(), warning: vi.fn(), success: vi.fn() },
}));
vi.mock("@/lib/logger", () => ({
  log: { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() },
}));
vi.mock("@/lib/db", async () => {
  const actual = await vi.importActual<typeof import("@/lib/db")>("@/lib/db");
  return {
    ...actual,
    getNote: getNoteMock,
    saveNote: saveNoteMock,
    getSessionSegments: getSessionSegmentsMock,
  };
});

import { NoteEditor } from "./NoteEditor";
import { TooltipProvider } from "@/components/ui/tooltip";
import type { Editor } from "@tiptap/core";

// Notes saved from Markdown on iPhone (crates/yapstack-library `markdown_to_note_html`)
// must be exactly what this editor writes, so opening one here never rewrites it.
const files = import.meta.glob<{ name: string; html: string }[]>(
  "../../../../crates/yapstack-library/vectors/note_markdown.json",
  { eager: true, import: "default" },
);
const vectors = Object.values(files)[0] ?? [];

beforeAll(() => {
  const empty = Object.assign([], { item: () => null }) as unknown as DOMRectList;
  Range.prototype.getClientRects = () => empty;
  Range.prototype.getBoundingClientRect = () => new DOMRect();
});

beforeEach(() => {
  vi.clearAllMocks();
  saveNoteMock.mockResolvedValue(undefined);
  getSessionSegmentsMock.mockResolvedValue([]);
});

afterEach(() => cleanup());

describe("NoteEditor — notes converted from Markdown", () => {
  it("loads the shared vectors", () => {
    expect(vectors.length).toBeGreaterThanOrEqual(20);
  });

  it.each(vectors)("keeps $name as written", async ({ html }) => {
    getNoteMock.mockResolvedValue({ content: html });
    render(
      <TooltipProvider>
        <NoteEditor sessionId="s1" />
      </TooltipProvider>,
    );
    await waitFor(() => expect(getNoteMock).toHaveBeenCalled());
    const dom = document.querySelector(".tiptap-editor") as HTMLElement & { editor: Editor };
    await waitFor(() => expect(dom.editor.getHTML()).toBe(html));
  });
});
