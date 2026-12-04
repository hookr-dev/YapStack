import { render, screen, act, waitFor } from "@testing-library/react";
import { describe, it, expect, vi } from "vitest";
import { tauriEventMock } from "@/test/tauri-mocks";

vi.mock("@tauri-apps/api/event", () => tauriEventMock());

import { listen } from "@tauri-apps/api/event";
import { EVENTS, type BubbleState } from "@/lib/events";
import { DictationBubble } from "./DictationBubble";

async function showState(state: BubbleState) {
  await waitFor(() => expect(listen).toHaveBeenCalledWith(EVENTS.DICTATION_STATE, expect.any(Function)));
  const calls = vi.mocked(listen).mock.calls;
  const handler = calls[calls.length - 1][1] as (e: { payload: unknown }) => void;
  act(() => handler({ payload: { state } }));
}

describe("DictationBubble", () => {
  it.each([
    ["pasted-raw", "AI failed · pasted as spoken"],
    ["copied-raw", "AI failed · copied as spoken"],
    ["note-created-raw", "AI failed · saved as spoken"],
  ] as const)("tells the user when %s text went out without its AI rewrite", async (state, label) => {
    render(<DictationBubble />);
    await showState(state);
    expect(screen.getByText(label)).toHaveClass("text-destructive");
  });
});
