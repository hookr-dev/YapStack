import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useState, type ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { tauriCommandsMock, tauriCoreMock, tauriEventMock, tauriSqlMock } from "@/test/tauri-mocks";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("@aptabase/tauri", () => ({ trackEvent: vi.fn().mockResolvedValue(undefined) }));

import { CommandDialog, CommandInput } from "@/components/ui/command";
import { ContextMenu, ContextMenuContent, ContextMenuItem, ContextMenuTrigger } from "@/components/ui/context-menu";
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { Select, SelectContent, SelectItem, SelectTrigger } from "@/components/ui/select";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "@/components/ui/tooltip";
import { useAppStore } from "@/stores/appStore";
import { useKeyboardShortcuts } from "./useKeyboardShortcuts";

type Layer = (props: { open: boolean; onOpenChange: (open: boolean) => void }) => ReactNode;

const LAYERS: Record<string, Layer> = {
  menu: (p) => (
    <DropdownMenu {...p}>
      <DropdownMenuTrigger>more</DropdownMenuTrigger>
      <DropdownMenuContent>
        <DropdownMenuItem>layer</DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  ),
  popover: (p) => (
    <Popover {...p}>
      <PopoverTrigger>more</PopoverTrigger>
      <PopoverContent>layer</PopoverContent>
    </Popover>
  ),
  dialog: (p) => (
    <Dialog {...p}>
      <DialogContent aria-describedby={undefined}>
        <DialogTitle>layer</DialogTitle>
      </DialogContent>
    </Dialog>
  ),
  select: (p) => (
    <Select {...p}>
      <SelectTrigger>more</SelectTrigger>
      <SelectContent>
        <SelectItem value="a">layer</SelectItem>
      </SelectContent>
    </Select>
  ),
  "command palette": (p) => (
    <CommandDialog {...p}>
      <CommandInput placeholder="search" />
      <span>layer</span>
    </CommandDialog>
  ),
};

function App({ layer: Layer }: { layer?: Layer }) {
  useKeyboardShortcuts();
  const [open, setOpen] = useState(true);
  return Layer ? <Layer open={open} onOpenChange={setOpen} /> : null;
}

const view = () => useAppStore.getState().currentView;
/** Presses Esc with focus where the open layer put it. */
const escape = () => fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape", code: "Escape" });

beforeEach(() => {
  useAppStore.setState({ currentView: "note-detail" });
});

describe("Esc", () => {
  it("goes back when nothing is open", () => {
    render(<App />);
    escape();
    expect(view()).toBe("note-list");
  });

  it.each(Object.keys(LAYERS))("closes an open %s first, then goes back", async (name) => {
    render(<App layer={LAYERS[name]} />);
    await screen.findAllByText("layer");
    // Even when focus isn't in the layer's own text field.
    (document.activeElement as HTMLElement | null)?.blur();

    escape();
    await waitFor(() => expect(screen.queryByText("layer")).toBeNull());
    expect(view()).toBe("note-detail");

    escape();
    expect(view()).toBe("note-list");
  });

  it("closes a right-click menu first", async () => {
    render(
      <ContextMenu>
        <ContextMenuTrigger>row</ContextMenuTrigger>
        <ContextMenuContent>
          <ContextMenuItem>layer</ContextMenuItem>
        </ContextMenuContent>
      </ContextMenu>,
    );
    render(<App />);
    fireEvent.contextMenu(screen.getByText("row"));
    await screen.findByText("layer");
    escape();
    await waitFor(() => expect(screen.queryByText("layer")).toBeNull());
    expect(view()).toBe("note-detail");
  });

  it("closes only the topmost of two", async () => {
    const Menu = LAYERS.menu;
    render(
      <App
        layer={(p) => (
          <Dialog {...p}>
            <DialogContent aria-describedby={undefined}>
              <DialogTitle>below</DialogTitle>
              <Inner />
            </DialogContent>
          </Dialog>
        )}
      />,
    );
    function Inner() {
      const [open, setOpen] = useState(true);
      return <Menu open={open} onOpenChange={setOpen} />;
    }
    await screen.findByText("layer");
    escape();
    await waitFor(() => expect(screen.queryByText("layer")).toBeNull());
    expect(screen.getByText("below")).toBeTruthy();
    escape();
    await waitFor(() => expect(screen.queryByText("below")).toBeNull());
    expect(view()).toBe("note-detail");
    escape();
    expect(view()).toBe("note-list");
  });

  it("goes back past a tooltip, which isn't something the user opened", async () => {
    render(
      <TooltipProvider>
        <Tooltip open>
          <TooltipTrigger>more</TooltipTrigger>
          <TooltipContent>hint</TooltipContent>
        </Tooltip>
        <App />
      </TooltipProvider>,
    );
    await screen.findAllByText("hint");
    escape();
    expect(view()).toBe("note-list");
  });
});
