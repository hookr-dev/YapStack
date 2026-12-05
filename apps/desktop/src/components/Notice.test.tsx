import { render, screen, cleanup } from "@testing-library/react";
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

  it("shows no action row without an action or details", () => {
    render(<Notice tone="neutral" title="Heads up" body="All good." />);
    expect(screen.queryByRole("button")).toBeNull();
  });
});
