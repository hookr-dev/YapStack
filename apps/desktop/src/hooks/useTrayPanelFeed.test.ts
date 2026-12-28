import { act, renderHook } from "@testing-library/react";
import { describe, it, expect, vi, beforeEach } from "vitest";
import {
  tauriCoreMock,
  tauriEventMock,
  tauriWindowMock,
  tauriDpiMock,
  tauriWebviewWindowMock,
  tauriSqlMock,
  tauriCommandsMock,
} from "@/test/tauri-mocks";
import { emitTo, listen } from "@tauri-apps/api/event";
import { commands } from "@/lib/tauri";
import type { DbDictationHistory, DbSession } from "@/lib/db";
import { EVENTS, type TrayPanelSnapshot } from "@/lib/events";
import { useAppStore } from "@/stores/appStore";
import { projectTrayPanel, useTrayPanelFeed } from "./useTrayPanelFeed";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

const NOW = Date.parse("2026-12-03T15:00:00Z");
const db = (msAgo: number) =>
  new Date(NOW - msAgo).toISOString().slice(0, 19).replace("T", " ");

const dictation = (id: string, minutesAgo: number): DbDictationHistory => ({
  id,
  slot_id: "slot",
  slot_name: "Clean",
  input_text: `raw ${id}`,
  output_text: `text ${id}`,
  ai_enabled: 0,
  ai_prompt: null,
  output_action: "paste",
  wav_file_path: null,
  wav_duration_seconds: null,
  session_id: null,
  created_at: db(minutesAgo * 60_000),
});

const session = (
  id: string,
  minutesAgo: number,
  over: Partial<DbSession> = {},
): DbSession => ({
  id,
  title: `Session ${id}`,
  created_at: db(minutesAgo * 60_000),
  updated_at: db(minutesAgo * 60_000),
  source: "MicOnly",
  status: "completed",
  duration_seconds: 1920,
  total_segments: 1,
  shown_segments: 1,
  folder_id: null,
  is_pinned: 0,
  pinned_at: null,
  session_type: "transcription",
  sort_order: 0,
  recording_device_id: null,
  ...over,
});

const project = () => projectTrayPanel(useAppStore.getState(), NOW);

let handlers: Record<string, (payload: unknown) => void> = {};

beforeEach(() => {
  vi.clearAllMocks();
  handlers = {};
  vi.mocked(listen).mockImplementation(async (event, handler) => {
    handlers[event as string] = (payload) =>
      handler({ payload } as Parameters<typeof handler>[0]);
    return () => {};
  });
  useAppStore.setState({
    dictationHistory: [],
    sessions: [],
    activeSessionId: null,
    activeSessionStartTime: null,
    sessionStopping: false,
    creatingSession: false,
    enginePhase: "ready",
    captureStatus: {
      state: "Capturing",
      mic_active: true,
      system_audio_active: false,
      error_message: null,
      mic_device_name: null,
    },
    updateAvailable: null,
    updateDismissedVersion: null,
    updateReady: false,
    updateAfterRecording: false,
  });
});

describe("projectTrayPanel", () => {
  it("cards a dictation from the last 15 minutes and lists the rest newest first", () => {
    useAppStore.setState({
      dictationHistory: [dictation("old", 40), dictation("new", 2)],
      sessions: [session("s1", 10), session("note", 5, { session_type: "manual" })],
    });
    const snap = project();
    expect(snap.latest).toMatchObject({ id: "new", text: "text new", meta: "Clean" });
    expect(snap.recent.map((i) => i.id)).toEqual(["s1", "old"]);
    expect(snap.recent[0].meta).toBe("32 min");
  });

  it("has no card when the newest dictation is older than 15 minutes", () => {
    useAppStore.setState({ dictationHistory: [dictation("d", 16)] });
    const snap = project();
    expect(snap.latest).toBeNull();
    expect(snap.recent.map((i) => i.id)).toEqual(["d"]);
  });

  it("caps the recent list at eight rows", () => {
    useAppStore.setState({
      dictationHistory: Array.from({ length: 12 }, (_, i) => dictation(`d${i}`, 30 + i)),
    });
    expect(project().recent).toHaveLength(8);
  });

  it("shows the active session in the controls, not the list, and blocks Record", () => {
    useAppStore.setState({
      sessions: [session("live", 1, { title: "Standup", status: "recording" })],
      activeSessionId: "live",
      activeSessionStartTime: NOW - 5000,
    });
    const snap = project();
    expect(snap.session).toEqual({
      id: "live",
      title: "Standup",
      startedAt: NOW - 5000,
      saving: false,
    });
    expect(snap.recent).toEqual([]);
    expect(snap.canRecord).toBe(false);
  });

  it("can't record before speech recognition is ready or while Rewind is off", () => {
    useAppStore.setState({ enginePhase: "initializing" });
    expect(project().canRecord).toBe(false);
    useAppStore.setState({ enginePhase: "ready", captureStatus: null });
    expect(project().canRecord).toBe(false);
  });

  it("offers a downloaded update until the user dismisses that version", () => {
    useAppStore.setState({ updateAvailable: { version: "2.0.0", body: undefined } });
    expect(project().update).toBeNull();
    useAppStore.setState({ updateReady: true });
    expect(project().update).toEqual({ label: "Update ready · Restart", queued: false });
    useAppStore.setState({ activeSessionId: "s1" });
    expect(project().update?.label).toBe("Restart after this recording");
    useAppStore.setState({ updateAfterRecording: true });
    expect(project().update).toEqual({
      label: "Restarts after this recording · Cancel",
      queued: true,
    });
    useAppStore.setState({ updateDismissedVersion: "2.0.0" });
    expect(project().update).toBeNull();
  });
});

describe("useTrayPanelFeed", () => {
  const snapshots = () =>
    vi
      .mocked(emitTo)
      .mock.calls.filter(([, event]) => event === EVENTS.TRAY_PANEL_SNAPSHOT)
      .map(([, , payload]) => payload as TrayPanelSnapshot);

  it("answers an open with a snapshot and pushes history edges until closed", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(NOW);
    renderHook(() => useTrayPanelFeed());
    await act(async () => {});
    expect(snapshots()).toHaveLength(0);

    act(() => handlers[EVENTS.TRAY_PANEL_OPENED](undefined));
    expect(snapshots()).toHaveLength(1);
    expect(vi.mocked(emitTo).mock.calls[0][0]).toBe("tray-panel");

    act(() => useAppStore.setState({ dictationHistory: [dictation("d", 1)] }));
    expect(snapshots()).toHaveLength(2);
    expect(snapshots()[1].latest?.id).toBe("d");

    // A store change the snapshot doesn't read sends nothing.
    act(() => useAppStore.setState({ isPlaying: true }));
    expect(snapshots()).toHaveLength(2);

    act(() => handlers[EVENTS.TRAY_PANEL_CLOSED](undefined));
    act(() => useAppStore.setState({ dictationHistory: [] }));
    expect(snapshots()).toHaveLength(2);
    vi.useRealTimers();
  });

  it("persists Hide text and restarts Rewind with the user's capture settings", async () => {
    renderHook(() => useTrayPanelFeed());
    await act(async () => {});

    act(() => handlers[EVENTS.TRAY_PANEL_SET_HIDE_TEXT](true));
    expect(useAppStore.getState().settings.hideText).toBe(true);

    const { selectedMicDeviceId, captureSource, bufferMaxSeconds } =
      useAppStore.getState().settings;
    act(() => handlers[EVENTS.SHELL_RUN]("start_rewind"));
    expect(commands.startCapture).toHaveBeenCalledWith(
      selectedMicDeviceId,
      captureSource,
      bufferMaxSeconds,
    );
  });

  it("tells the panel when Rewind fails to start, and clears it on the next try", async () => {
    renderHook(() => useTrayPanelFeed());
    await act(async () => {});
    vi.mocked(commands.startCapture).mockResolvedValueOnce({
      status: "error",
      error: { kind: "Audio", message: "no microphone" },
    });
    await act(async () => handlers[EVENTS.SHELL_RUN]("start_rewind"));
    expect(projectTrayPanel(useAppStore.getState(), NOW).rewindError).toBe(
      "Couldn't start Rewind: no microphone",
    );
    await act(async () => handlers[EVENTS.SHELL_RUN]("start_rewind"));
    expect(projectTrayPanel(useAppStore.getState(), NOW).rewindError).toBeNull();
  });

  it("opens a session in the main window", async () => {
    renderHook(() => useTrayPanelFeed());
    await act(async () => {});
    const navigateTo = vi.fn();
    useAppStore.setState({ navigateTo });
    act(() => handlers[EVENTS.SHELL_OPEN_MAIN]({ session: "s1" }));
    expect(navigateTo).toHaveBeenCalledWith("note-detail", "s1");
  });
});
