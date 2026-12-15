import { act, renderHook } from "@testing-library/react";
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
import { commands } from "@/lib/tauri";
import { useAppStore } from "@/stores/appStore";
import { CLAIM_HEARTBEAT_MS, usePresenceClaims } from "./usePresenceClaims";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

const claim = () => vi.mocked(commands.claimShellPresence);
const sentClaims = () => claim().mock.calls.map(([, claims]) => claims);

beforeEach(() => {
  vi.useFakeTimers();
  vi.clearAllMocks();
  useAppStore.setState({ enginePhase: "ready" });
});

afterEach(() => {
  vi.useRealTimers();
});

describe("usePresenceClaims", () => {
  it("sends no heartbeat while nothing is claimed", () => {
    renderHook(() => usePresenceClaims());
    vi.advanceTimersByTime(CLAIM_HEARTBEAT_MS * 4);
    expect(sentClaims()).toEqual([[]]);
  });

  it("renews a held claim until it is released, with rising generations", () => {
    renderHook(() => usePresenceClaims());
    act(() => useAppStore.setState({ enginePhase: "initializing" }));
    vi.advanceTimersByTime(CLAIM_HEARTBEAT_MS * 2);
    expect(sentClaims()).toEqual([
      [],
      ["speech_loading"],
      ["speech_loading"],
      ["speech_loading"],
    ]);

    act(() => useAppStore.setState({ enginePhase: "error" }));
    act(() => useAppStore.setState({ enginePhase: "ready" }));
    const sent = claim().mock.calls.length;
    vi.advanceTimersByTime(CLAIM_HEARTBEAT_MS * 4);
    expect(claim().mock.calls.length).toBe(sent);
    expect(sentClaims().slice(-2)).toEqual([["speech_failed"], []]);

    const generations = claim().mock.calls.map(([generation]) => generation);
    expect(generations).toEqual([...generations].sort((a, b) => a - b));
    expect(new Set(generations).size).toBe(generations.length);
  });

  it("stops the heartbeat on unmount", () => {
    useAppStore.setState({ enginePhase: "error" });
    const { unmount } = renderHook(() => usePresenceClaims());
    unmount();
    const sent = claim().mock.calls.length;
    vi.advanceTimersByTime(CLAIM_HEARTBEAT_MS * 4);
    expect(claim().mock.calls.length).toBe(sent);
  });
});
