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
import type { DbSession } from "@/lib/db";
import { EVENTS, type AmbientSnapshot } from "@/lib/events";
import { buildInsight } from "@/lib/insights";
import { useAppStore } from "@/stores/appStore";
import { useAmbientFeed } from "./useAmbientFeed";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

const NOW = Date.parse("2026-12-04T10:00:00Z");
const standup = { id: "s1", title: "Standup" } as DbSession;

let handlers: Record<string, (payload: unknown) => void> = {};
const sent = (event: string) =>
  vi
    .mocked(emitTo)
    .mock.calls.filter(([target, name]) => target === "ambient" && name === event)
    .map(([, , payload]) => payload);

beforeEach(() => {
  vi.clearAllMocks();
  handlers = {};
  vi.mocked(listen).mockImplementation(async (event, handler) => {
    handlers[event as string] = (payload) => handler({ payload } as Parameters<typeof handler>[0]);
    return () => {};
  });
  useAppStore.setState({
    sessions: [standup],
    activeSessionId: null,
    activeSessionStartTime: null,
    sessionStopping: false,
    updateAvailable: null,
    updateReady: false,
    updateDismissedVersion: null,
  });
});

describe("useAmbientFeed", () => {
  it("pushes the recording in progress, and again when the window asks", async () => {
    renderHook(() => useAmbientFeed());
    await act(async () => {});
    expect(sent(EVENTS.AMBIENT_SNAPSHOT)).toEqual([{ session: null, insight: null }]);

    act(() => useAppStore.setState({ activeSessionId: "s1", activeSessionStartTime: NOW }));
    expect(sent(EVENTS.AMBIENT_SNAPSHOT).slice(-1)[0]).toEqual({
      session: { title: "Standup", startedAt: NOW },
      insight: null,
    });
    // A change the snapshot doesn't read sends nothing.
    act(() => useAppStore.setState({ isPlaying: true }));
    expect(sent(EVENTS.AMBIENT_SNAPSHOT)).toHaveLength(2);

    act(() => handlers[EVENTS.AMBIENT_REQUEST_SNAPSHOT](undefined));
    expect(sent(EVENTS.AMBIENT_SNAPSHOT)).toHaveLength(3);

    // Stopping ends the live wings before the save finishes.
    act(() => useAppStore.setState({ sessionStopping: true }));
    expect(sent(EVENTS.AMBIENT_SNAPSHOT).slice(-1)[0]).toEqual({ session: null, insight: null });
  });

  it("carries live insights while docked, and drops them once torn off", async () => {
    const insights = {
      enabled: true,
      defaultInsightId: null,
      slots: [{ ...buildInsight("Action items"), id: "i1" }],
    };
    useAppStore.setState((s) => ({
      settings: { ...s.settings, insights, hideText: false },
      liveTranscriptionActive: true,
      currentInsightId: "i1",
      insightPlacement: "docked",
      liveInsightStatus: "idle",
      liveInsightError: null,
      liveInsightResult: {
        insightId: "i1",
        content: "- Ship it",
        generatedAt: "2026-12-04T09:59:40Z",
        segmentCountAtRun: 3,
      },
    }));
    renderHook(() => useAmbientFeed());
    await act(async () => {});
    const last = () => sent(EVENTS.AMBIENT_SNAPSHOT).slice(-1)[0] as AmbientSnapshot;
    expect(last().insight).toMatchObject({
      insightName: "Action items",
      content: "- Ship it",
      currentInsightId: "i1",
      slots: [{ id: "i1", name: "Action items" }],
    });
    expect(last().insight?.html).toContain("<li>");

    act(() => useAppStore.setState({ insightPlacement: "torn" }));
    expect(last().insight).toBeNull();
    act(() => useAppStore.setState({ insightPlacement: "docked", liveTranscriptionActive: false }));
    expect(last().insight).toBeNull();
  });

  it("flashes Saved when a stop finishes, with the recording's length", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(NOW);
    renderHook(() => useAmbientFeed());
    act(() =>
      useAppStore.setState({
        activeSessionId: "s1",
        activeSessionStartTime: NOW - 754_000,
        sessionStopping: true,
      }),
    );
    act(() => useAppStore.setState({ activeSessionId: null, sessionStopping: false }));
    expect(sent(EVENTS.AMBIENT_FLASH)).toEqual([{ kind: "saved", title: "Standup", seconds: 754 }]);
    vi.useRealTimers();
  });

  it("doesn't flash Saved when a stop fails and the recording goes on", async () => {
    renderHook(() => useAmbientFeed());
    act(() => useAppStore.setState({ activeSessionId: "s1", sessionStopping: true }));
    act(() => useAppStore.setState({ sessionStopping: false }));
    expect(sent(EVENTS.AMBIENT_FLASH)).toEqual([]);
  });

  it("flashes once when an update is ready to install", async () => {
    renderHook(() => useAmbientFeed());
    act(() => useAppStore.setState({ updateAvailable: { version: "2.0.0", body: undefined } }));
    act(() => useAppStore.setState({ updateReady: true }));
    act(() => useAppStore.setState({ isPlaying: false }));
    expect(sent(EVENTS.AMBIENT_FLASH)).toEqual([{ kind: "update" }]);
  });
});
