import { act, render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { tauriEventMock } from "@/test/tauri-mocks";
import { listen } from "@tauri-apps/api/event";
import { EVENTS, type AudioLevelEvent } from "@/lib/events";
import { LevelBars } from "./LevelBars";

vi.mock("@tauri-apps/api/event", () => tauriEventMock());

it("draws the newest level in the middle bars of an even count", async () => {
  let emitLevel: (payload: AudioLevelEvent) => void = () => {};
  vi.mocked(listen).mockImplementation(async (event, handler) => {
    if (event === EVENTS.AUDIO_LEVEL)
      emitLevel = (payload) => handler({ payload } as Parameters<typeof handler>[0]);
    return () => {};
  });
  render(<LevelBars count={4} />);
  await act(async () => {});

  act(() => emitLevel({ source: "mic", level: 0.5, seq: 1 }));
  const heights = screen.getAllByTestId("level-bar").map((bar) => parseFloat(bar.style.height));
  expect(heights[1]).toBeCloseTo(0.5 * 18);
  expect(heights[2]).toBeCloseTo(0.5 * 18);
});
