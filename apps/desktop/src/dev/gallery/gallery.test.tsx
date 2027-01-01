import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { setupMatchMedia } from "@/test/match-media";
import { forgetRemembered } from "@/components/sync/useRecoveryCode";
import { useAppStore } from "@/stores/appStore";
import { installTauriShim } from "./ipc";
import { EMPTY_LIBRARY } from "./library";
import { RECOVERY_CODE_STATES } from "./recovery-code-states";
import { KEY_STOP_STATES } from "./sync-states";
import { STATES_BY_ID } from "./states";
import { GalleryFrame } from "./Gallery";

function mountState(id: string) {
  const state = STATES_BY_ID.get(id)!;
  const library = state.library?.(Date.now()) ?? EMPTY_LIBRARY;
  installTauriShim(() => library, state.commands?.());
  useAppStore.setState({ ...useAppStore.getInitialState(), ...state.store?.() }, true);
  return render(<GalleryFrame state={state} />);
}

beforeEach(setupMatchMedia);
afterEach(cleanup);

describe("state gallery", () => {
  it("serves the seeded library to components that load from the database", async () => {
    mountState("dictations-seeded");
    expect(
      await screen.findByText("Thanks for the update. I'll review the pull request this afternoon."),
    ).toBeInTheDocument();
  });

  it.each([...RECOVERY_CODE_STATES, ...KEY_STOP_STATES.filter((s) => s.drive)].map((s) => s.id))("%s gets to its state", async (id) => {
    forgetRemembered();
    delete document.documentElement.dataset.galleryReady;
    mountState(id);
    await waitFor(() => expect(document.documentElement.dataset.galleryReady).toBe("true"), {
      timeout: 4000,
    });
    expect(await screen.findByText("Recovery code")).toBeInTheDocument();
  });
});
