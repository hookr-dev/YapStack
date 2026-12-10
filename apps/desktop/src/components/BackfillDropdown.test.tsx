import { render, screen, cleanup, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, it, expect, vi, afterEach } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import {
  START_FROM_EARLIER,
  formatClock,
  startFromEarlierTooltip,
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

  it("shows short choices under a Start from group, shortest first", async () => {
    const onBackfill = renderDropdown(272);
    await userEvent.click(screen.getByRole("button", { name: START_FROM_EARLIER }));

    const group = screen.getByRole("group", { name: "Start from" });
    const items = within(group).getAllByRole("menuitem");
    expect(items.map((el) => el.textContent)).toEqual([
      "30 sec ago",
      "1 min ago",
      "2 min ago",
      "Earliest4:32",
    ]);

    await userEvent.click(screen.getByRole("menuitem", { name: /^Earliest/ }));
    expect(onBackfill).toHaveBeenCalledWith(272);
  });

  it("shows the tooltip with the time available", async () => {
    renderDropdown(272);
    await userEvent.hover(screen.getByRole("button", { name: START_FROM_EARLIER }));
    expect((await screen.findAllByText(startFromEarlierTooltip(272))).length).toBeGreaterThan(0);
  });
});
