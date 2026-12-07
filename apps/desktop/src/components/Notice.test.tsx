import { act, render, screen, cleanup } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { toast } from "sonner";
import { DETAILS_COPIED, Notice } from "./Notice";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("Notice", () => {
  it("announces an error and keeps a neutral notice quiet", () => {
    render(<Notice tone="error" title="Broke" />);
    render(<Notice tone="neutral" title="Heads up" />);
    expect(screen.getByRole("alert")).toHaveTextContent("Broke");
    expect(screen.getByRole("status")).toHaveTextContent("Heads up");
  });

  it("copies the details for support", async () => {
    const user = userEvent.setup();
    const writeText = vi
      .spyOn(navigator.clipboard, "writeText")
      .mockResolvedValue(undefined);
    const success = vi.spyOn(toast, "success");
    render(<Notice tone="error" title="Broke" details="raw failure" />);

    await user.click(screen.getByRole("button", { name: /Details/ }));
    await user.click(screen.getByRole("button", { name: /Copy details/ }));
    expect(writeText).toHaveBeenCalledWith("raw failure");
    expect(success).toHaveBeenCalledWith(DETAILS_COPIED);
  });

  it("runs a double-clicked action once and re-enables it when it settles", async () => {
    let finish: () => void = () => {};
    const run = vi.fn(() => new Promise<void>((resolve) => (finish = resolve)));
    render(<Notice tone="error" title="Broke" action={{ label: "Retry", run }} />);

    const retry = screen.getByRole("button", { name: "Retry" });
    await userEvent.dblClick(retry);
    expect(run).toHaveBeenCalledTimes(1);
    expect(retry).toBeDisabled();
    await act(async () => finish());
    expect(retry).toBeEnabled();
  });
});
