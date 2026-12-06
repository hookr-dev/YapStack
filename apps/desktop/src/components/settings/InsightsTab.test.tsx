import { render, screen, cleanup, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, it, expect, vi, afterEach } from "vitest";
import {
  tauriCoreMock,
  tauriEventMock,
  tauriWindowMock,
  tauriDpiMock,
  tauriWebviewWindowMock,
  tauriSqlMock,
  tauriCommandsMock,
} from "@/test/tauri-mocks";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

import { useAppStore } from "@/stores/appStore";
import { applyTemplate, type Insight } from "@/lib/insights";
import { InsightsTab } from "./InsightsTab";

const GLOSSARY: Insight = {
  id: "i1",
  name: "Acronyms",
  model: { kind: "ollama", label: "Ollama", model: "llama3.1:8b" },
  ...applyTemplate("glossary"),
};
const SUMMARY: Insight = { id: "i2", name: "Summary", model: "inherit", ...applyTemplate("summary") };

function setup(slots: Insight[], defaultInsightId: string | null = null) {
  useAppStore.setState((s) => ({
    settings: { ...s.settings, insights: { ...s.settings.insights, enabled: true, slots, defaultInsightId } },
    updateSettings: ((patch: Record<string, unknown>) =>
      useAppStore.setState((st) => ({ settings: { ...st.settings, ...patch } }))) as never,
  }));
}
const insights = () => useAppStore.getState().settings.insights;

afterEach(() => cleanup());

describe("InsightsTab", () => {
  it("lists each insight collapsed, with its type, cadence and model, and marks the default", () => {
    setup([GLOSSARY, SUMMARY], "i1");
    render(<InsightsTab />);
    const row = screen.getByRole("button", { name: "Edit Acronyms" });
    expect(row).toHaveAttribute("aria-expanded", "false");
    expect(row).toHaveTextContent("Glossary · Responsive · llama3.1:8b");
    expect(row).toHaveTextContent("Default");
    expect(screen.getByRole("button", { name: "Edit Summary" })).not.toHaveTextContent("Default");
    expect(screen.queryByRole("textbox", { name: "Prompt" })).toBeNull();
  });

  it("opens one insight at a time", async () => {
    setup([GLOSSARY, SUMMARY]);
    render(<InsightsTab />);
    await userEvent.click(screen.getByRole("button", { name: "Edit Acronyms" }));
    expect(screen.getByRole("group", { name: "Acronyms settings" })).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Edit Summary" }));
    expect(screen.queryByRole("group", { name: "Acronyms settings" })).toBeNull();
    expect(screen.getByRole("group", { name: "Summary settings" })).toBeInTheDocument();
  });

  it("adds an insight, opens it and focuses its name", async () => {
    setup([GLOSSARY]);
    render(<InsightsTab />);
    await userEvent.click(screen.getByRole("button", { name: "Add insight" }));
    expect(insights().slots).toHaveLength(2);
    const name = screen.getByRole("textbox", { name: "Name" });
    expect(name).toHaveValue("Insight 2");
    expect(name).toHaveFocus();
  });

  it("marks an edited prompt as Custom", async () => {
    setup([GLOSSARY]);
    render(<InsightsTab />);
    await userEvent.click(screen.getByRole("button", { name: "Edit Acronyms" }));
    await userEvent.type(screen.getByRole("textbox", { name: "Prompt" }), " Keep it short.");
    expect(insights().slots[0]!.type).toBe("custom");
    expect(insights().slots[0]!.prompt.endsWith(" Keep it short.")).toBe(true);
  });

  it("deletes only after the in-app confirm, and clears the default it was", async () => {
    setup([GLOSSARY, SUMMARY], "i1");
    render(<InsightsTab />);
    await userEvent.click(screen.getByRole("button", { name: "Edit Acronyms" }));
    await userEvent.click(screen.getByRole("button", { name: "Delete insight" }));

    const dialog = screen.getByRole("alertdialog", { name: "Delete “Acronyms”?" });
    expect(dialog).toHaveTextContent("It’s your default insight");
    expect(insights().slots).toHaveLength(2);

    await userEvent.click(within(dialog).getByRole("button", { name: "Delete insight" }));
    expect(insights().slots.map((s) => s.id)).toEqual(["i2"]);
    expect(insights().defaultInsightId).toBeNull();
    expect(screen.getByRole("button", { name: "Edit Summary" })).toHaveFocus();
  });

  it("keeps the insight when the delete is cancelled, and returns focus to Delete", async () => {
    setup([GLOSSARY]);
    render(<InsightsTab />);
    await userEvent.click(screen.getByRole("button", { name: "Edit Acronyms" }));
    await userEvent.click(screen.getByRole("button", { name: "Delete insight" }));
    await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(insights().slots).toHaveLength(1);
    expect(screen.getByRole("button", { name: "Delete insight" })).toHaveFocus();
  });

  it("returns focus to Delete when the confirm is dismissed with Escape", async () => {
    setup([GLOSSARY]);
    render(<InsightsTab />);
    await userEvent.click(screen.getByRole("button", { name: "Edit Acronyms" }));
    await userEvent.click(screen.getByRole("button", { name: "Delete insight" }));
    await userEvent.keyboard("{Escape}");
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(insights().slots).toHaveLength(1);
    expect(screen.getByRole("button", { name: "Delete insight" })).toHaveFocus();
  });

  it("restores an insight's name when it is left empty", async () => {
    setup([GLOSSARY]);
    render(<InsightsTab />);
    await userEvent.click(screen.getByRole("button", { name: "Edit Acronyms" }));
    const name = screen.getByRole("textbox", { name: "Name" });
    await userEvent.clear(name);
    expect(insights().slots[0]!.name).toBe("");
    await userEvent.tab();
    expect(insights().slots[0]!.name).toBe("Acronyms");
  });

  it("shows the custom cadence knobs inside the open insight", async () => {
    setup([{ ...GLOSSARY, trigger: { ...GLOSSARY.trigger, preset: "custom" } }]);
    render(<InsightsTab />);
    expect(screen.queryByRole("spinbutton", { name: "Threshold" })).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: "Edit Acronyms" }));
    const editor = screen.getByRole("group", { name: "Acronyms settings" });
    await userEvent.clear(within(editor).getByRole("spinbutton", { name: "Threshold" }));
    await userEvent.type(within(editor).getByRole("spinbutton", { name: "Threshold" }), "90");
    expect(insights().slots[0]!.trigger.thresholdWords).toBe(90);
  });

  it("keeps the Default mark while the insight is open", async () => {
    setup([GLOSSARY], "i1");
    render(<InsightsTab />);
    await userEvent.click(screen.getByRole("button", { name: "Edit Acronyms" }));
    expect(screen.getByRole("button", { name: "Edit Acronyms" })).toHaveTextContent("Default");
  });
});
