import { render, screen } from "@testing-library/react";
import { describe, it, expect } from "vitest";
import { Button } from "./button";
import { Input } from "./input";
import { SegmentedControl } from "./segmented-control";
import { Select, SelectTrigger, SelectValue } from "./select";

// Owner ruling 8, amended 2026-12-05: settings rows and their controls are
// 14px (`text-body`) everywhere; only the dense item editors shrink their
// controls to 12px, from the editor's well, not in these primitives.
describe("compact controls keep the 14px settings text", () => {
  it("SelectTrigger xs", () => {
    render(
      <Select value="a">
        <SelectTrigger size="xs" aria-label="pick">
          <SelectValue />
        </SelectTrigger>
      </Select>,
    );
    expect(screen.getByRole("combobox", { name: "pick" }).className).toMatch(/(^|\s)data-\[size=xs\]:text-body(\s|$)/);
  });

  it("Button compact", () => {
    render(<Button size="compact">Go</Button>);
    expect(screen.getByRole("button", { name: "Go" }).className).toMatch(/(^|\s)text-body(\s|$)/);
  });

  it("Input compact", () => {
    render(<Input density="compact" aria-label="name" />);
    expect(screen.getByRole("textbox", { name: "name" }).className).toMatch(
      /(^|\s)data-\[density=compact\]:text-body(\s|$)/,
    );
  });

  it("SegmentedControl sets no size of its own, so it inherits the row's 14px", () => {
    render(
      <SegmentedControl aria-label="mode" value="a" onValueChange={() => {}} options={[{ value: "a", label: "A" }]} />,
    );
    expect(screen.getByRole("group", { name: "mode" }).className).not.toMatch(/(^|\s)text-(xs|2xs|sm)(\s|$)/);
  });
});
