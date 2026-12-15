import { render, screen, fireEvent, cleanup, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import {
  tauriCoreMock,
  tauriEventMock,
  tauriWindowMock,
  tauriDpiMock,
  tauriWebviewWindowMock,
  tauriSqlMock,
  tauriCommandsMock,
} from "@/test/tauri-mocks";
import { DEFAULT_DICTATION_SLOTS, useAppStore } from "@/stores/appStore";
import type { DictationSlot } from "@/stores/appStore";
import { shortcutCaptureActive } from "@/lib/shortcuts";
import { DictationTab } from "./DictationTab";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

const TEST_SLOT = {
  id: "test-slot-1",
  name: "Test Dictation",
  enabled: true,
  style: "standard" as const,
  model: "off" as const,
  prompt: "",
  outputAction: "paste" as const,
};

function setupDictationEnabled() {
  useAppStore.setState({
    settings: {
      ...useAppStore.getState().settings,
      shortcutBindings: {},
      dictation: { enabled: true, activationMode: "hold", slots: [TEST_SLOT] },
    },
    updateSettings: vi.fn(),
  });
}

async function openShortcutRecorder(slotName = TEST_SLOT.name) {
  await userEvent.click(screen.getByRole("button", { name: `Edit ${slotName}` }));
  return screen.getByRole("button", { name: "Set shortcut" });
}

beforeEach(() => {
  vi.clearAllMocks();
  shortcutCaptureActive.current = false;
});

afterEach(() => {
  cleanup();
  shortcutCaptureActive.current = false;
});

describe("DictationTab", () => {
  it("lists the slot, collapsed, when dictation is enabled", () => {
    setupDictationEnabled();
    render(<DictationTab />);
    const header = screen.getByRole("button", { name: "Edit Test Dictation" });
    expect(header).toHaveAttribute("aria-expanded", "false");
    expect(header).toHaveTextContent("Standard · Paste");
    expect(header).toHaveTextContent("No shortcut");
    expect(screen.queryByDisplayValue("Test Dictation")).toBeNull();
  });

  it("enters recording mode when keybind button is clicked", async () => {
    setupDictationEnabled();
    render(<DictationTab />);

    const keybindBtn = await openShortcutRecorder();
    await userEvent.click(keybindBtn);

    expect(screen.getByText("Press keys...")).toBeInTheDocument();
    expect(shortcutCaptureActive.current).toBe(true);
  });

  it("captures a global key combo on key release", async () => {
    setupDictationEnabled();
    const updateSettings = vi.fn();
    useAppStore.setState({ updateSettings });

    render(<DictationTab />);

    const keybindBtn = await openShortcutRecorder();
    await userEvent.click(keybindBtn);

    // Fire a key combo
    fireEvent.keyDown(window, {
      key: "n",
      code: "KeyN",
      metaKey: true,
      bubbles: true,
    });

    // Should show preview but NOT save yet (keys still held)
    expect(updateSettings).not.toHaveBeenCalled();

    // Release all keys → auto-save
    fireEvent.keyUp(window, {
      key: "Meta",
      code: "MetaLeft",
      metaKey: false,
      bubbles: true,
    });

    // Should have saved the binding
    expect(updateSettings).toHaveBeenCalled();
    const call = updateSettings.mock.calls[0][0];
    expect(call.shortcutBindings[`global.dictation-${TEST_SLOT.id}`]).toBe(
      "CommandOrControl+N",
    );
    // Recording mode should end
    expect(screen.queryByText("Press keys...")).not.toBeInTheDocument();
  });

  it("cancels on Escape", async () => {
    setupDictationEnabled();
    render(<DictationTab />);

    const keybindBtn = await openShortcutRecorder();
    await userEvent.click(keybindBtn);
    expect(screen.getByText("Press keys...")).toBeInTheDocument();

    fireEvent.keyDown(window, { key: "Escape", code: "Escape", bubbles: true });

    expect(screen.queryByText("Press keys...")).not.toBeInTheDocument();
    expect(shortcutCaptureActive.current).toBe(false);
  });

  it("cancels on click outside", async () => {
    setupDictationEnabled();
    render(<DictationTab />);

    const keybindBtn = await openShortcutRecorder();
    await userEvent.click(keybindBtn);
    expect(screen.getByText("Press keys...")).toBeInTheDocument();

    fireEvent.mouseDown(document.body);

    expect(screen.queryByText("Press keys...")).not.toBeInTheDocument();
    expect(shortcutCaptureActive.current).toBe(false);
  });

  it("cancels on window blur when no combo pressed", async () => {
    setupDictationEnabled();
    render(<DictationTab />);

    const keybindBtn = await openShortcutRecorder();
    await userEvent.click(keybindBtn);
    expect(screen.getByText("Press keys...")).toBeInTheDocument();

    fireEvent.blur(window);

    expect(screen.queryByText("Press keys...")).not.toBeInTheDocument();
    expect(shortcutCaptureActive.current).toBe(false);
  });

  it("saves pending combo on window blur", async () => {
    setupDictationEnabled();
    const updateSettings = vi.fn();
    useAppStore.setState({ updateSettings });

    render(<DictationTab />);

    const keybindBtn = await openShortcutRecorder();
    await userEvent.click(keybindBtn);

    // Press a combo (but don't release)
    fireEvent.keyDown(window, {
      key: "n",
      code: "KeyN",
      metaKey: true,
      bubbles: true,
    });
    expect(updateSettings).not.toHaveBeenCalled();

    // Window blurs before keys are released
    fireEvent.blur(window);

    expect(updateSettings).toHaveBeenCalled();
    expect(screen.queryByText("Press keys...")).not.toBeInTheDocument();
  });

  it("cleans up listener on unmount (no leak)", async () => {
    setupDictationEnabled();
    const updateSettings = vi.fn();
    useAppStore.setState({ updateSettings });

    const { unmount } = render(<DictationTab />);

    const keybindBtn = await openShortcutRecorder();
    await userEvent.click(keybindBtn);
    expect(shortcutCaptureActive.current).toBe(true);

    // Unmount while recording
    unmount();

    expect(shortcutCaptureActive.current).toBe(false);

    // Fire a keydown — should not trigger any callback
    fireEvent.keyDown(window, {
      key: "n",
      code: "KeyN",
      metaKey: true,
      bubbles: true,
    });
    expect(updateSettings).not.toHaveBeenCalled();
  });

  it("ignores repeated keydown events", async () => {
    setupDictationEnabled();
    const updateSettings = vi.fn();
    useAppStore.setState({ updateSettings });

    render(<DictationTab />);

    const keybindBtn = await openShortcutRecorder();
    await userEvent.click(keybindBtn);

    fireEvent.keyDown(window, {
      key: "n",
      code: "KeyN",
      metaKey: true,
      repeat: true,
      bubbles: true,
    });

    // Should still be in recording mode
    expect(screen.getByText("Press keys...")).toBeInTheDocument();
    expect(updateSettings).not.toHaveBeenCalled();
  });

  it("shows the style and AI rewrite in the slot editor, and changes the style", async () => {
    setupDictationEnabled();
    const updateSettings = vi.fn();
    useAppStore.setState({ updateSettings });
    render(<DictationTab />);
    await userEvent.click(screen.getByRole("button", { name: "Edit Test Dictation" }));

    const group = screen.getByRole("radiogroup", { name: "Style for Test Dictation" });
    expect(screen.getByRole("radio", { name: "Standard" })).toHaveAttribute("aria-checked", "true");
    expect(screen.getByRole("button", { name: /AI rewrite model for Test Dictation: Off/ })).toBeInTheDocument();

    await userEvent.click(screen.getByRole("radio", { name: "Formal" }));
    expect(updateSettings.mock.calls[0][0].dictation.slots[0].style).toBe("formal");

    fireEvent.keyDown(group, { key: "ArrowLeft" });
    expect(updateSettings.mock.calls[1][0].dictation.slots[0].style).toBe("verbatim");
  });

  describe("slot builder", () => {
    const AI_SLOT: DictationSlot = {
      id: "ai-slot",
      name: "Reply",
      enabled: true,
      style: "formal",
      model: { kind: "openai", label: "OpenAI", model: "gpt-4.1-mini" },
      prompt: "Turn this into a short reply.",
      outputAction: "clipboard",
      defaultBinding: "Shift+Alt+R",
    };

    /** A store whose updateSettings really applies, so a flow can read back what it wrote. */
    function setupSlots(slots: DictationSlot[], shortcutBindings: Record<string, string> = {}) {
      const updateSettings = vi.fn((patch: Record<string, unknown>) =>
        useAppStore.setState((s) => ({ settings: { ...s.settings, ...patch } })),
      );
      useAppStore.setState({
        settings: {
          ...useAppStore.getState().settings,
          shortcutBindings,
          dictation: { enabled: true, activationMode: "hold", slots },
        },
        updateSettings: updateSettings as never,
      });
      return updateSettings;
    }
    const slots = () => useAppStore.getState().settings.dictation.slots;

    it("summarises each slot in pipeline order with its effective shortcut", () => {
      setupSlots([TEST_SLOT, AI_SLOT]);
      render(<DictationTab />);
      const header = screen.getByRole("button", { name: "Edit Reply" });
      expect(header).toHaveTextContent("Formal · AI rewrite with gpt-4.1-mini · Copy");
      // The default binding is live (useGlobalShortcuts falls back to it), so it shows.
      // jsdom's user agent is not a Mac's, so the keys read the Windows way.
      expect(within(header).getAllByText(/./, { selector: "kbd" }).map((k) => k.textContent)).toEqual([
        "Shift",
        "Alt",
        "R",
      ]);
    });

    it("shows the shipped default with Windows key names", () => {
      setupSlots([DEFAULT_DICTATION_SLOTS[0]!]);
      render(<DictationTab />);
      const header = screen.getByRole("button", { name: "Edit Dictate" });
      expect(within(header).getAllByText(/./, { selector: "kbd" }).map((k) => k.textContent)).toEqual([
        "Ctrl",
        "Shift",
        "D",
      ]);
    });

    it("opens one slot at a time and collapses it again", async () => {
      setupSlots([TEST_SLOT, AI_SLOT]);
      render(<DictationTab />);
      const first = screen.getByRole("button", { name: "Edit Test Dictation" });
      const second = screen.getByRole("button", { name: "Edit Reply" });

      await userEvent.click(first);
      expect(first).toHaveAttribute("aria-expanded", "true");
      expect(screen.getByRole("group", { name: "Test Dictation settings" })).toBeInTheDocument();

      await userEvent.click(second);
      expect(first).toHaveAttribute("aria-expanded", "false");
      expect(second).toHaveAttribute("aria-expanded", "true");
      expect(screen.queryByRole("group", { name: "Test Dictation settings" })).toBeNull();

      await userEvent.click(second);
      expect(second).toHaveAttribute("aria-expanded", "false");
      expect(screen.queryByRole("group", { name: "Reply settings" })).toBeNull();
    });

    it("opens a slot from the keyboard", async () => {
      setupSlots([TEST_SLOT]);
      render(<DictationTab />);
      screen.getByRole("button", { name: "Edit Test Dictation" }).focus();
      await userEvent.keyboard("{Enter}");
      expect(screen.getByRole("group", { name: "Test Dictation settings" })).toBeInTheDocument();
    });

    it("orders the editor's fields along the dictation path", async () => {
      setupSlots([AI_SLOT]);
      render(<DictationTab />);
      await userEvent.click(screen.getByRole("button", { name: "Edit Reply" }));
      const editor = screen.getByRole("group", { name: "Reply settings" });
      const order = [
        within(editor).getByRole("textbox", { name: "Name" }),
        within(editor).getByRole("button", { name: /^Change shortcut/ }),
        within(editor).getByRole("radiogroup", { name: "Style for Reply" }),
        within(editor).getByRole("button", { name: /^AI rewrite model for Reply/ }),
        within(editor).getByRole("textbox", { name: "Instructions" }),
        within(editor).getByRole("combobox", { name: "Output for Reply" }),
        within(editor).getByRole("button", { name: "Delete slot" }),
      ];
      for (let i = 1; i < order.length; i++) {
        expect(order[i - 1]!.compareDocumentPosition(order[i]!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      }
    });

    it("adds a slot, opens it, and focuses its name", async () => {
      setupSlots([TEST_SLOT]);
      render(<DictationTab />);
      await userEvent.click(screen.getByRole("button", { name: "Add slot" }));

      expect(slots()).toHaveLength(2);
      expect(slots()[1]).toMatchObject({ name: "Slot 2", style: "standard", model: "off", outputAction: "paste" });
      const name = screen.getByRole("textbox", { name: "Name" });
      expect(name).toHaveValue("Slot 2");
      expect(name).toHaveFocus();
      await userEvent.keyboard("Email");
      expect(slots()[1]!.name).toBe("Email");

      // Selected once on add; focusing it again keeps the text.
      await userEvent.tab();
      await userEvent.click(name);
      await userEvent.keyboard(" drafts");
      expect(slots()[1]!.name).toBe("Email drafts");
    });

    it("restores the name when it is left empty", async () => {
      setupSlots([TEST_SLOT]);
      render(<DictationTab />);
      await userEvent.click(screen.getByRole("button", { name: "Edit Test Dictation" }));
      const name = screen.getByRole("textbox", { name: "Name" });
      await userEvent.clear(name);
      expect(slots()[0]!.name).toBe("");
      await userEvent.tab();
      expect(slots()[0]!.name).toBe("Test Dictation");

      await userEvent.type(name, "  ");
      await userEvent.tab();
      expect(slots()[0]!.name).toBe("Test Dictation");
    });

    it("renames a slot, and the list follows", async () => {
      setupSlots([TEST_SLOT]);
      render(<DictationTab />);
      await userEvent.click(screen.getByRole("button", { name: "Edit Test Dictation" }));
      const name = screen.getByRole("textbox", { name: "Name" });
      await userEvent.clear(name);
      await userEvent.type(name, "Email");

      expect(slots()[0]!.name).toBe("Email");
      expect(screen.getByRole("button", { name: "Edit Email" })).toHaveAttribute("aria-expanded", "true");
    });

    it("asks before deleting a slot with a shortcut, and deletes only on confirm", async () => {
      setupSlots([TEST_SLOT, AI_SLOT], { [`global.dictation-${TEST_SLOT.id}`]: "Alt+D" });
      // Tauri's dialog plugin swaps window.confirm for an async one; a sync check on it always passes.
      const confirm = vi.spyOn(window, "confirm").mockImplementation(() => Promise.resolve(false) as never);
      render(<DictationTab />);
      await userEvent.click(screen.getByRole("button", { name: "Edit Test Dictation" }));
      await userEvent.click(screen.getByRole("button", { name: "Delete slot" }));

      const dialog = screen.getByRole("alertdialog", { name: "Delete “Test Dictation”?" });
      expect(slots()).toHaveLength(2);
      expect(confirm).not.toHaveBeenCalled();

      await userEvent.click(within(dialog).getByRole("button", { name: "Delete slot" }));
      expect(slots().map((s) => s.id)).toEqual([AI_SLOT.id]);
      expect(useAppStore.getState().settings.shortcutBindings).toEqual({});
      expect(screen.queryByRole("alertdialog")).toBeNull();
      expect(screen.getByRole("button", { name: "Edit Reply" })).toHaveFocus();
      confirm.mockRestore();
    });

    it("returns focus to Delete slot when the confirm is dismissed with Escape", async () => {
      setupSlots([AI_SLOT]);
      render(<DictationTab />);
      await userEvent.click(screen.getByRole("button", { name: "Edit Reply" }));
      await userEvent.click(screen.getByRole("button", { name: "Delete slot" }));
      await userEvent.keyboard("{Escape}");
      expect(screen.queryByRole("alertdialog")).toBeNull();
      expect(slots()).toHaveLength(1);
      expect(screen.getByRole("button", { name: "Delete slot" })).toHaveFocus();
    });

    it("keeps the slot when the delete is cancelled", async () => {
      setupSlots([AI_SLOT]);
      render(<DictationTab />);
      await userEvent.click(screen.getByRole("button", { name: "Edit Reply" }));
      await userEvent.click(screen.getByRole("button", { name: "Delete slot" }));
      await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
      expect(screen.queryByRole("alertdialog")).toBeNull();
      expect(slots()).toHaveLength(1);
    });

    it("won't delete the slot that is dictating right now", async () => {
      setupSlots([TEST_SLOT]);
      useAppStore.setState({ dictationSlotId: TEST_SLOT.id });
      render(<DictationTab />);
      await userEvent.click(screen.getByRole("button", { name: "Edit Test Dictation" }));
      const del = screen.getByRole("button", { name: "Delete slot" });
      expect(del).toBeDisabled();
      expect(del).toHaveAccessibleDescription("You can delete this slot once its dictation ends.");
      await userEvent.click(del);
      expect(slots()).toHaveLength(1);
      useAppStore.setState({ dictationSlotId: null });
    });

    it("asks before deleting a slot without a shortcut too, then offers to add one", async () => {
      setupSlots([TEST_SLOT]);
      render(<DictationTab />);
      await userEvent.click(screen.getByRole("button", { name: "Edit Test Dictation" }));
      await userEvent.click(screen.getByRole("button", { name: "Delete slot" }));
      const dialog = screen.getByRole("alertdialog", { name: "Delete “Test Dictation”?" });
      expect(slots()).toHaveLength(1);
      await userEvent.click(within(dialog).getByRole("button", { name: "Delete slot" }));
      expect(slots()).toEqual([]);
      expect(screen.getByText(/No slots yet/)).toBeInTheDocument();
      expect(screen.getByRole("button", { name: "Add slot" })).toHaveFocus();
    });

    it("records a shortcut and shows it on the slot's row", async () => {
      setupSlots([TEST_SLOT]);
      render(<DictationTab />);
      await userEvent.click(await openShortcutRecorder());
      expect(screen.getByRole("status")).toHaveTextContent("Press keys...");
      expect(screen.getByRole("status")).toHaveFocus();
      fireEvent.keyDown(window, { key: "k", code: "KeyK", altKey: true });
      fireEvent.keyUp(window, { key: "Alt", code: "AltLeft", altKey: false });

      expect(useAppStore.getState().settings.shortcutBindings).toEqual({
        [`global.dictation-${TEST_SLOT.id}`]: "Alt+K",
      });
      expect(screen.getByRole("button", { name: /^Change shortcut/ })).toHaveFocus();
    });

    it("refuses a shortcut another slot already uses", async () => {
      setupSlots([TEST_SLOT, AI_SLOT]);
      render(<DictationTab />);
      await userEvent.click(await openShortcutRecorder());
      fireEvent.keyDown(window, { key: "R", code: "KeyR", altKey: true, shiftKey: true });
      fireEvent.keyUp(window, { key: "Alt", code: "AltLeft" });
      expect(useAppStore.getState().settings.shortcutBindings).toEqual({});
    });

    it("shows the instructions only while the AI rewrite is on, and saves edits to them", async () => {
      setupSlots([TEST_SLOT, AI_SLOT]);
      render(<DictationTab />);
      await userEvent.click(screen.getByRole("button", { name: "Edit Test Dictation" }));
      expect(screen.queryByRole("textbox", { name: "Instructions" })).toBeNull();
      expect(screen.getByText("Off. Dictated text is never sent to a model.")).toBeInTheDocument();
      const order = "Runs after the style and can change its result.";
      expect(screen.queryByText(order)).toBeNull();

      await userEvent.click(screen.getByRole("button", { name: "Edit Reply" }));
      expect(screen.getByText(order)).toBeInTheDocument();
      const prompt = screen.getByRole("textbox", { name: "Instructions" });
      expect(prompt).toHaveValue(AI_SLOT.prompt);
      await userEvent.clear(prompt);
      expect(slots()[1]!.prompt).toBe("");
      expect(screen.getByText("With no instructions, the rewrite is skipped.")).toBeInTheDocument();
      expect(screen.queryByText(order)).toBeNull();
      expect(screen.getByRole("button", { name: "Edit Reply" })).toHaveTextContent("AI rewrite, no instructions");
      await userEvent.type(prompt, "Be brief.");
      expect(slots()[1]!.prompt).toBe("Be brief.");
    });

    it("changes the output", async () => {
      setupSlots([TEST_SLOT]);
      render(<DictationTab />);
      await userEvent.click(screen.getByRole("button", { name: "Edit Test Dictation" }));
      // Radix Select scrolls the picked option into view. jsdom has no scrollIntoView, so
      // give it one to spy on.
      Element.prototype.scrollIntoView = () => {};
      const scroll = vi.spyOn(Element.prototype, "scrollIntoView");
      const output = screen.getByRole("combobox", { name: "Output for Test Dictation" });
      expect(output).toHaveTextContent("Paste");
      output.focus();
      await userEvent.keyboard("{Enter}");
      await userEvent.click(await screen.findByRole("option", { name: "New note" }));
      expect(slots()[0]!.outputAction).toBe("new-note");
      expect(screen.getByRole("button", { name: "Edit Test Dictation" })).toHaveTextContent("Standard · New note");
      scroll.mockRestore();
      delete (Element.prototype as { scrollIntoView?: unknown }).scrollIntoView;
    });

    it("ignores a key pressed without Ctrl or Alt, Tab included, but takes a lone function key", async () => {
      setupSlots([TEST_SLOT]);
      render(<DictationTab />);
      await userEvent.click(await openShortcutRecorder());

      for (const [key, code] of [["Tab", "Tab"], ["a", "KeyA"], ["A", "KeyA"]] as const) {
        fireEvent.keyDown(window, { key, code, shiftKey: key === "A" });
        fireEvent.keyUp(window, { key, code });
      }
      expect(screen.getByRole("status")).toHaveTextContent("Press keys...");
      expect(useAppStore.getState().settings.shortcutBindings).toEqual({});

      fireEvent.keyDown(window, { key: "F5", code: "F5" });
      fireEvent.keyUp(window, { key: "F5", code: "F5" });
      expect(useAppStore.getState().settings.shortcutBindings).toEqual({
        [`global.dictation-${TEST_SLOT.id}`]: "F5",
      });
    });
  });
});
