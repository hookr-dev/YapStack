import { render, screen, act, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, it, expect, vi } from "vitest";
import { tauriEventMock } from "@/test/tauri-mocks";

vi.mock("@tauri-apps/api/event", () => tauriEventMock());

import { emit, listen } from "@tauri-apps/api/event";
import { EVENTS } from "@/lib/events";
import { DictationBubble } from "./DictationBubble";

describe("DictationBubble", () => {
  it("shows why the AI rewrite failed and asks main to open the provider", async () => {
    render(<DictationBubble />);
    await waitFor(() => expect(listen).toHaveBeenCalledWith(EVENTS.DICTATION_STATE, expect.any(Function)));
    const calls = vi.mocked(listen).mock.calls;
    const handler = calls[calls.length - 1][1] as (e: { payload: unknown }) => void;
    act(() => handler({ payload: { state: "pasted-raw", reason: "The API key was rejected." } }));

    expect(screen.getByText("The API key was rejected.")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Open provider" }));
    expect(emit).toHaveBeenCalledWith(EVENTS.DICTATION_OPEN_AI_SETTINGS, undefined);
  });
});
