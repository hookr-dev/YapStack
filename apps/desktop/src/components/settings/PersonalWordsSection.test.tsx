import { act, render, screen, cleanup, renderHook } from "@testing-library/react";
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
import { useAppStore } from "@/stores/appStore";
import type { PersonalWord } from "@/stores/appStore";
import { commands } from "@/lib/tauri";
import { usePolishLexicon } from "@/hooks/usePolishLexicon";
import { AlwaysWriteAsDialog } from "@/components/AlwaysWriteAsDialog";
import { PersonalWordsSection } from "./PersonalWordsSection";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

const words = () => useAppStore.getState().settings.personalWords;
const setWords = (personalWords: PersonalWord[]) =>
  useAppStore.setState((s) => ({ settings: { ...s.settings, personalWords } }));

beforeEach(() => {
  vi.clearAllMocks();
  setWords([{ id: "k", spelling: "Kubernetes", soundsLike: ["cooper netties"] }]);
});

afterEach(cleanup);

describe("PersonalWordsSection", () => {
  it("adds a word with its sounds-like phrases", async () => {
    const user = userEvent.setup();
    render(<PersonalWordsSection />);

    await user.type(screen.getByLabelText("Spelling"), "YapStack");
    await user.type(screen.getByLabelText("Sounds like"), "yap stack, yak stack");
    await user.click(screen.getByRole("button", { name: "Add" }));

    expect(words()[1]).toMatchObject({ spelling: "YapStack", soundsLike: ["yap stack", "yak stack"] });
    expect(screen.getByText("sounds like yap stack, yak stack")).toBeInTheDocument();
    expect(screen.getByLabelText("Spelling")).toHaveValue("");
  });

  it("edits a word in place and cancels with Escape", async () => {
    const user = userEvent.setup();
    render(<PersonalWordsSection />);

    await user.click(screen.getByRole("button", { name: "Edit Kubernetes" }));
    const hints = screen.getAllByLabelText("Sounds like")[1];
    await user.clear(hints);
    await user.type(hints, "cooper netties, cube a netties");
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(words()[0].soundsLike).toEqual(["cooper netties", "cube a netties"]);

    await user.click(screen.getByRole("button", { name: "Edit Kubernetes" }));
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("button", { name: "Save" })).not.toBeInTheDocument();
  });

  it("deletes a word", async () => {
    const user = userEvent.setup();
    render(<PersonalWordsSection />);

    await user.click(screen.getByRole("button", { name: "Delete Kubernetes" }));

    expect(words()).toEqual([]);
    expect(screen.queryByText("Kubernetes")).not.toBeInTheDocument();
  });

  it("stops adding at the limit", () => {
    setWords(
      Array.from({ length: 500 }, (_, i) => ({ id: `${i}`, spelling: `w${i}`, soundsLike: [] })),
    );
    render(<PersonalWordsSection />);
    expect(screen.queryByRole("button", { name: "Add" })).not.toBeInTheDocument();
    expect(screen.getByText(/You’ve saved 500 words/)).toBeInTheDocument();
  }, 20_000);
});

describe("AlwaysWriteAsDialog", () => {
  it("saves the selected phrase as a sounds-like hint of the typed spelling", async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();
    render(<AlwaysWriteAsDialog heard="cube a netties" onClose={onClose} />);

    const spelling = screen.getByLabelText("Write");
    await user.clear(spelling);
    await user.type(spelling, "Kubernetes");
    await user.click(screen.getByRole("button", { name: "Save" }));

    expect(words()[0].soundsLike).toEqual(["cooper netties", "cube a netties"]);
    expect(onClose).toHaveBeenCalled();
  });
});

describe("usePolishLexicon", () => {
  it("sends the words to the backend without their ids, and again when they change", () => {
    renderHook(() => usePolishLexicon());
    expect(commands.setPolishLexicon).toHaveBeenLastCalledWith([
      { spelling: "Kubernetes", soundsLike: ["cooper netties"] },
    ]);

    act(() => setWords([]));
    expect(commands.setPolishLexicon).toHaveBeenLastCalledWith([]);
  });
});
