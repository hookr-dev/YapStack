import { act, render, screen } from "@testing-library/react";
import { describe, it, expect, vi, beforeEach } from "vitest";
import {
  tauriCommandsMock,
  tauriDpiMock,
  tauriEventMock,
  tauriWindowMock,
} from "@/test/tauri-mocks";
import { listen } from "@tauri-apps/api/event";
import { EVENTS, type InsightStateEvent } from "@/lib/events";
import { InsightOverlay } from "./InsightOverlay";

vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

let handlers: Record<string, (payload: unknown) => void> = {};

const state = (s: Partial<InsightStateEvent>): InsightStateEvent => ({
  insightName: "Action items",
  status: "idle",
  content: "Ship the beta on Friday",
  generatedAt: null,
  error: null,
  currentInsightId: "i1",
  slots: [{ id: "i1", name: "Action items" }],
  hideText: false,
  ...s,
});

beforeEach(() => {
  handlers = {};
  vi.mocked(listen).mockImplementation(async (event, handler) => {
    handlers[event as string] = (payload) =>
      handler({ payload } as Parameters<typeof handler>[0]);
    return () => {};
  });
});

describe("InsightOverlay", () => {
  it("draws the result as bars while Hide text is on", async () => {
    render(<InsightOverlay />);
    await vi.waitFor(() => expect(handlers[EVENTS.INSIGHT_STATE]).toBeDefined());

    act(() => handlers[EVENTS.INSIGHT_STATE](state({})));
    expect(screen.getByText("Ship the beta on Friday")).toBeInTheDocument();

    act(() => handlers[EVENTS.INSIGHT_STATE](state({ hideText: true })));
    expect(screen.queryByText("Ship the beta on Friday")).not.toBeInTheDocument();
    expect(screen.getByLabelText("Text hidden")).toBeInTheDocument();
    expect(screen.getAllByText("Action items").length).toBeGreaterThan(0);
  });
});
