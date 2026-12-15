import { renderHook, waitFor } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import {
  tauriCommandsMock,
  tauriCoreMock,
  tauriDpiMock,
  tauriEventMock,
  tauriSqlMock,
  tauriWebviewWindowMock,
  tauriWindowMock,
} from "@/test/tauri-mocks";

const { fetchMock } = vi.hoisted(() => ({ fetchMock: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/plugin-http", () => ({ fetch: fetchMock }));
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

import type { ModelRef } from "@/lib/ai";
import type { DbSegment } from "@/lib/db";
import { buildInsight } from "@/lib/insights";
import { commands } from "@/lib/tauri";
import { useAppStore } from "@/stores/appStore";
import { useInsightEngine } from "./useInsightEngine";

const SPOKEN = "We let Morgan go on Monday and nobody else knows about it yet.";
const MODEL: ModelRef = { kind: "custom", label: "Server", model: "m" };

beforeEach(() => {
  const insight = { ...buildInsight("Recap"), model: MODEL, prompt: "Summarize." };
  const { settings } = useAppStore.getState();
  useAppStore.setState({
    settings: {
      ...settings,
      aiConfig: {
        ...settings.aiConfig,
        providers: [
          { id: "p", kind: "custom", label: "Server", baseUrl: "https://ai.example.com/v1", apiKey: "", enabled: true },
        ],
      },
      insights: { ...settings.insights, enabled: true, slots: [insight] },
    },
    currentInsightId: insight.id,
    liveTranscriptionActive: true,
    activeSessionSegments: [
      { id: "s1", session_id: "s", source: "Mic", text: SPOKEN, audio_offset_seconds: 0, chunk_duration_seconds: 5, hidden: 0, deleted_at: null, speaker_id: null } as DbSegment,
    ],
  });
});

it("logs why an insight failed without the server's text, which can repeat the transcript", async () => {
  fetchMock.mockImplementation(
    async () =>
      new Response(JSON.stringify({ error: { message: `Bad request: ${SPOKEN}` } }), {
        status: 400,
        headers: { "content-type": "application/json" },
      }),
  );
  const { unmount } = renderHook(() => useInsightEngine());
  await waitFor(() => expect(useAppStore.getState().liveInsightStatus).toBe("error"), { timeout: 5000 });
  unmount();

  const lines = vi.mocked(commands.logFrontend).mock.calls.map(([, , message]) => message);
  expect(lines).toContain("fire: LLM call failed — The AI server returned an error (400).");
  expect(lines.join("\n")).not.toContain("Morgan");
});
