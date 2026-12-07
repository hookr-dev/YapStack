import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { setupMatchMedia } from "@/test/match-media";
import { useAppStore } from "@/stores/appStore";
import { installTauriShim } from "./ipc";
import { EMPTY_LIBRARY } from "./library";
import { STATES_BY_ID } from "./states";
import { GalleryFrame } from "./Gallery";

function mountState(id: string) {
  const state = STATES_BY_ID.get(id)!;
  const library = state.library?.(Date.now()) ?? EMPTY_LIBRARY;
  installTauriShim(() => library);
  useAppStore.setState({ ...useAppStore.getInitialState(), ...state.store?.() }, true);
  return render(<GalleryFrame state={state} />);
}

beforeEach(setupMatchMedia);
afterEach(cleanup);

describe("state gallery", () => {
  it.each([...STATES_BY_ID.keys()])("%s renders without a Tauri runtime", async (id) => {
    const { container } = mountState(id);
    await waitFor(() => expect(container.innerHTML).not.toBe(""));
  });

  it("drives the bubble through its event", async () => {
    mountState("bubble-transcribing");
    expect(await screen.findByText("Transcribing")).toBeInTheDocument();
  });

  it("shows its toast", async () => {
    mountState("toast-error");
    expect(await screen.findByText("Transcription engine is not ready.")).toBeInTheDocument();
  });

  it("serves the seeded library to components that load from the database", async () => {
    mountState("dictations-seeded");
    expect(
      await screen.findByText("Thanks for the update. I'll review the pull request this afternoon."),
    ).toBeInTheDocument();
  });
});
