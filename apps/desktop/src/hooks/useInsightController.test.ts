import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  tauriCommandsMock,
  tauriCoreMock,
  tauriDpiMock,
  tauriEventMock,
  tauriSqlMock,
  tauriWebviewWindowMock,
  tauriWindowMock,
} from "@/test/tauri-mocks";
import { emitTo, listen } from "@tauri-apps/api/event";
import { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { commands } from "@/lib/tauri";
import { EVENTS } from "@/lib/events";
import { buildInsight } from "@/lib/insights";
import { useAppStore } from "@/stores/appStore";
import { useInsightController } from "./useInsightController";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

let handlers: Record<string, (payload: unknown) => void> = {};
const flush = async () => {
  for (let i = 0; i < 4; i++) await act(async () => {});
};
const toCard = () =>
  vi
    .mocked(emitTo)
    .mock.calls.filter(([target, name]) => target === "insight" && name === EVENTS.INSIGHT_STATE)
    .map(([, , payload]) => payload);

beforeEach(() => {
  vi.clearAllMocks();
  handlers = {};
  vi.mocked(listen).mockImplementation(async (event, handler) => {
    handlers[event as string] = (payload) => handler({ payload } as Parameters<typeof handler>[0]);
    return () => {};
  });
  vi.mocked(WebviewWindow.getByLabel).mockResolvedValue({
    setPosition: vi.fn().mockResolvedValue(undefined),
  } as unknown as WebviewWindow);
  useAppStore.setState((s) => ({
    settings: {
      ...s.settings,
      insights: {
        enabled: true,
        defaultInsightId: "i1",
        slots: [
          { ...buildInsight("Action items"), id: "i1" },
          { ...buildInsight("Summary"), id: "i2" },
        ],
      },
    },
    liveTranscriptionActive: true,
    currentInsightId: "i1",
    insightPlacement: "docked",
    liveInsightResult: null,
    liveInsightStatus: "idle",
    liveInsightError: null,
  }));
});

describe("useInsightController", () => {
  it("shows the torn-off card only while insights are live and torn off", async () => {
    renderHook(() => useInsightController());
    await flush();
    expect(commands.showOverlayPanel).not.toHaveBeenCalled();
    expect(toCard()).toHaveLength(0);

    act(() => handlers[EVENTS.INSIGHT_PLACE]("torn"));
    await flush();
    expect(useAppStore.getState().insightPlacement).toBe("torn");
    expect(commands.showOverlayPanel).toHaveBeenCalledWith("insight");
    expect(toCard()).toEqual([expect.objectContaining({ insightName: "Action items" })]);

    // A new result reaches the card; a change it doesn't draw sends nothing.
    act(() =>
      useAppStore.setState({
        liveInsightResult: {
          insightId: "i1",
          content: "- Ship it",
          generatedAt: "2026-12-04T10:00:00Z",
          segmentCountAtRun: 2,
        },
      }),
    );
    act(() => useAppStore.setState({ isPlaying: true }));
    expect(toCard()).toHaveLength(2);
    expect(toCard()[1]).toMatchObject({ content: "- Ship it", html: expect.stringContaining("<li>") });

    // The card asks after a reload.
    act(() => handlers[EVENTS.INSIGHT_REQUEST_STATE](undefined));
    expect(toCard()).toHaveLength(3);

    // The recording ends: the card hides, and stays torn off for next time.
    act(() => useAppStore.setState({ liveTranscriptionActive: false }));
    await flush();
    expect(commands.hideOverlayPanel).toHaveBeenCalledWith("insight");
    expect(useAppStore.getState().insightPlacement).toBe("torn");
  });

  it("hides the card when it is docked again", async () => {
    useAppStore.setState({ insightPlacement: "torn" });
    renderHook(() => useInsightController());
    await flush();
    expect(commands.showOverlayPanel).toHaveBeenCalledTimes(1);
    act(() => handlers[EVENTS.INSIGHT_PLACE]("docked"));
    await flush();
    expect(commands.hideOverlayPanel).toHaveBeenCalledWith("insight");
  });

  it("writes the surfaces' picks to the runtime Current Insight only", async () => {
    renderHook(() => useInsightController());
    await flush();
    act(() => handlers[EVENTS.INSIGHT_CHANGE_ACTIVE]({ insightId: "i2" }));
    expect(useAppStore.getState().currentInsightId).toBe("i2");
    act(() => handlers[EVENTS.INSIGHT_HIDE_REQUEST](undefined));
    expect(useAppStore.getState().currentInsightId).toBeNull();
    expect(useAppStore.getState().settings.insights.defaultInsightId).toBe("i1");
  });
});
