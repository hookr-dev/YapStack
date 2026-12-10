import { act, render, screen, cleanup } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import {
  tauriCoreMock,
  tauriEventMock,
  tauriWindowMock,
  tauriDpiMock,
  tauriWebviewWindowMock,
  tauriSqlMock,
  tauriCommandsMock,
} from "@/test/tauri-mocks";
import { PRESENCE_FIXTURES } from "@/test/presence-fixtures";
import { emit, listen } from "@tauri-apps/api/event";
import { commands } from "@/lib/tauri";
import { EVENTS, type DictationStateEvent } from "@/lib/events";
import { DictationBubble } from "./DictationBubble";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/plugin-sql", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

let emitDictation: (payload: DictationStateEvent) => void;

beforeEach(() => {
  vi.clearAllMocks();
  vi.mocked(listen).mockImplementation(async (event, handler) => {
    if (event === EVENTS.DICTATION_STATE) {
      emitDictation = (payload) =>
        handler({ payload } as Parameters<typeof handler>[0]);
    }
    return () => {};
  });
});

afterEach(() => {
  cleanup();
});

describe("DictationBubble", () => {
  it.each(Object.entries(PRESENCE_FIXTURES))(
    "labels capture with the payload's words when the slot has no name: %s",
    async (_name, presence) => {
      vi.mocked(commands.getShellPresence).mockResolvedValue(presence);
      render(<DictationBubble />);
      expect(await screen.findByText(presence.title)).toBeInTheDocument();
    },
  );

  it("prefers the slot's own name while capturing", async () => {
    vi.mocked(commands.getShellPresence).mockResolvedValue(
      PRESENCE_FIXTURES.Dictating,
    );
    render(<DictationBubble />);
    await screen.findByText("Dictating");
    act(() => emitDictation({ state: "recording", slotName: "Raw Dictation" }));
    expect(screen.getByText("Raw Dictation")).toBeInTheDocument();
  });

  it("shows why the AI rewrite failed and asks main to open the provider", async () => {
    vi.mocked(commands.getShellPresence).mockResolvedValue(
      PRESENCE_FIXTURES.Dictating,
    );
    render(<DictationBubble />);
    await screen.findByText("Dictating");
    act(() => emitDictation({ state: "pasted-raw", reason: "The API key was rejected." }));

    expect(screen.getByText("The API key was rejected.")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Open provider" }));
    expect(emit).toHaveBeenCalledWith(EVENTS.DICTATION_OPEN_AI_SETTINGS, undefined);
  });
});
