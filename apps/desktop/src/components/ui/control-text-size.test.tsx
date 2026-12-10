import { render, screen } from "@testing-library/react";
import { describe, it, expect } from "vitest";
import { ModelPicker } from "@/components/ai/ModelPicker";
import { Button } from "./button";
import { Input } from "./input";
import { Select, SelectTrigger, SelectValue } from "./select";

// Owner ruling 8, amended 2026-12-05: settings rows and their controls are
// 14px (`text-sm`) everywhere; only the dense item editors shrink their
// controls to 12px, at their call sites, not in these primitives.
const TEXT_SM = /(^|\s)text-sm(\s|$)/;

describe("compact controls keep the 14px settings text", () => {
  it("SelectTrigger xs", () => {
    render(
      <Select value="a">
        <SelectTrigger size="xs" aria-label="pick">
          <SelectValue />
        </SelectTrigger>
      </Select>,
    );
    expect(screen.getByRole("combobox", { name: "pick" }).className).toMatch(TEXT_SM);
  });

  it("Button compact", () => {
    render(<Button size="compact">Go</Button>);
    expect(screen.getByRole("button", { name: "Go" }).className).toMatch(TEXT_SM);
  });

  it("Input compact", () => {
    render(<Input density="compact" aria-label="name" />);
    expect(screen.getByRole("textbox", { name: "name" }).className).toMatch(TEXT_SM);
  });

  it("ModelPicker field", () => {
    render(<ModelPicker ariaLabel="Insight model" variant="field" modes="none" value={null} onChange={() => {}} />);
    expect(screen.getByRole("button", { name: /^Insight model:/ }).className).toMatch(TEXT_SM);
  });
});
