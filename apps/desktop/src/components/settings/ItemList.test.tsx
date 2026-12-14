import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ItemRow } from "./ItemList";

const classes = (el: Element | null) => el?.className.split(/\s+/) ?? [];

describe("ItemRow", () => {
  it("runs its row and open editor edge to edge across the card's padding", () => {
    render(
      <ItemRow id="a" name="Clean" summary="Standard · Paste" open onToggle={() => {}}>
        <span>fields</span>
      </ItemRow>,
    );
    const header = screen.getByRole("button", { name: "Edit Clean" });
    const well = screen.getByRole("group", { name: "Clean settings" });

    expect(classes(header.closest("[data-item-id]"))).toContain("-mx-4");
    for (const el of [header, well]) {
      expect(classes(el)).toContain("px-4");
      expect(classes(el).filter((c) => c.startsWith("rounded") || c.startsWith("-mx-"))).toEqual([]);
    }
  });
});
