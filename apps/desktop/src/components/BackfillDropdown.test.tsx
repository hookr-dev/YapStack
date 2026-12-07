import { render, screen, cleanup } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, it, expect, vi, afterEach } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import {
  START_FROM_EARLIER,
  START_FROM_FULL,
  formatClock,
  startFromEarlierTooltip,
  startFromStep,
} from "@/lib/backfill";
import { BackfillDropdown } from "./BackfillDropdown";

afterEach(() => cleanup());

function renderDropdown(availableSeconds: number) {
  const onBackfill = vi.fn();
  render(
    <TooltipProvider>
      <BackfillDropdown availableSeconds={availableSeconds} canCreate onBackfill={onBackfill} />
    </TooltipProvider>,
  );
  return onBackfill;
}

describe("BackfillDropdown", () => {
  it("formats what Rewind holds as minutes and seconds", () => {
    expect(formatClock(272)).toBe("4:32");
    expect(formatClock(9.6)).toBe("0:09");
    expect(startFromEarlierTooltip(272)).toBe("Start from earlier · 4:32 available");
  });

  it("shows short choices, shortest first, each named in full for screen readers", async () => {
    const onBackfill = renderDropdown(272);
    await userEvent.click(screen.getByRole("button", { name: START_FROM_EARLIER }));

    const items = screen.getAllByRole("menuitem");
    expect(items.map((el) => el.textContent)).toEqual([
      "30 sec ago",
      "1 min ago",
      "2 min ago",
      "Earliest4:32",
    ]);
    expect(items.map((el) => el.getAttribute("aria-label"))).toEqual([
      startFromStep(30),
      startFromStep(60),
      startFromStep(120),
      START_FROM_FULL,
    ]);

    await userEvent.click(screen.getByRole("menuitem", { name: START_FROM_FULL }));
    expect(onBackfill).toHaveBeenCalledWith(272);
  });

  it("shows the tooltip with the time available", async () => {
    renderDropdown(272);
    await userEvent.hover(screen.getByRole("button", { name: START_FROM_EARLIER }));
    expect((await screen.findAllByText(startFromEarlierTooltip(272))).length).toBeGreaterThan(0);
  });
});
