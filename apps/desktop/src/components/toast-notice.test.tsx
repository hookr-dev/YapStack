import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Toaster } from "sonner";
import { toastNotice } from "./toast-notice";

// jsdom has no pointer capture; the toast calls it when pressed.
HTMLElement.prototype.setPointerCapture ??= () => {};

afterEach(cleanup);

describe("toastNotice", () => {
  it("shows the plain title, hides the raw message and closes on its action", async () => {
    const user = userEvent.setup();
    const run = vi.fn().mockResolvedValue(undefined);
    render(<Toaster />);

    act(() =>
      toastNotice(
        {
          tone: "error",
          title: "Couldn't check for updates.",
          body: "This version keeps working.",
          action: { label: "Try again", run },
          details: "error sending request: dns error",
        },
        { id: "update-check-failed" },
      ),
    );

    const notice = await screen.findByRole("alert");
    expect(notice).toHaveTextContent("Couldn't check for updates.");
    expect(notice).not.toHaveTextContent("dns error");
    await user.click(screen.getByRole("button", { name: /Details/ }));
    expect(notice).toHaveTextContent("dns error");

    await user.click(screen.getByRole("button", { name: "Try again" }));
    expect(run).toHaveBeenCalledOnce();
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
  });
});
