import { render, screen, cleanup } from "@testing-library/react";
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
import { SpeechDetails } from "./SpeechDetails";
import { MODEL_DELETE_FAILED_TITLE, SPEECH_MODEL_NAME } from "./transcription-copy";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/plugin-sql", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

const INT8 = {
  variant: "TdtV3Int8" as const,
  downloaded: true,
  display_name: "Parakeet TDT v3 · CPU/GPU",
  // The catalog's per-file byte counts, summed.
  approximate_size_bytes: 670_386_003,
};
const COREML = {
  variant: "TdtV3CoreMl" as const,
  downloaded: true,
  display_name: "Parakeet TDT v3 · Neural Engine",
  approximate_size_bytes: 632_159_036,
};

type State = ReturnType<typeof useAppStore.getState>;

function settingsWith(overrides: Partial<State["settings"]> = {}) {
  return { ...useAppStore.getState().settings, ...overrides };
}

function setup(overrides: Partial<State> = {}) {
  useAppStore.setState({
    enginePhase: "ready",
    engineError: null,
    modelDownloadProgress: null,
    loadedEngineInfo: null,
    initializingParakeet: null,
    parakeetModels: [INT8],
    recommendedParakeetVariant: "TdtV3Int8",
    settings: settingsWith({
      selectedParakeetVariant: "TdtV3Int8",
      coreMlSwitchFailure: null,
    }),
    ...overrides,
  });
}

beforeEach(() => {
  vi.clearAllMocks();
});

afterEach(() => {
  cleanup();
});

describe("SpeechDetails", () => {
  it("names the model, the host and the size on disk", () => {
    setup({ parakeetModels: [INT8, COREML] });
    render(<SpeechDetails />);
    expect(screen.getByText(SPEECH_MODEL_NAME)).toBeInTheDocument();
    expect(screen.getByText("· 1.3 GB on disk")).toBeInTheDocument();
  });

  it("shows one model row where the faster setup isn't offered (Windows, Intel)", () => {
    setup();
    render(<SpeechDetails />);
    expect(screen.getByText(INT8.display_name)).toBeInTheDocument();
    expect(screen.getByText("In use")).toBeInTheDocument();
    expect(screen.queryByText(COREML.display_name)).toBeNull();
    expect(
      screen.queryByRole("button", { name: `Delete ${INT8.display_name}` }),
    ).toBeNull();
  });

  it("shows each model's size and deletes the one not in use", async () => {
    const deleteParakeetModel = vi.fn().mockResolvedValue(undefined);
    setup({ parakeetModels: [INT8, COREML], deleteParakeetModel });
    render(<SpeechDetails />);

    expect(screen.getByText("670 MB")).toBeInTheDocument();
    expect(screen.getByText("632 MB")).toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("button", { name: `Delete ${COREML.display_name}` }),
    );
    expect(deleteParakeetModel).toHaveBeenCalledExactlyOnceWith("TdtV3CoreMl");
  });

  it("re-downloads a missing model", async () => {
    const downloadParakeetModel = vi.fn().mockResolvedValue(undefined);
    setup({
      parakeetModels: [INT8, { ...COREML, downloaded: false }],
      recommendedParakeetVariant: "TdtV3CoreMl",
      downloadParakeetModel,
    });
    render(<SpeechDetails />);
    await userEvent.click(
      screen.getByRole("button", { name: `Download ${COREML.display_name}` }),
    );
    expect(downloadParakeetModel).toHaveBeenCalledExactlyOnceWith("TdtV3CoreMl");
  });

  it.each(["downloading", "initializing"] as const)(
    "offers no Delete on any row while speech recognition is %s",
    (phase) => {
      // autoSetup persists the variant only after the load, so int8 is
      // still selected while the CoreML model compiles.
      setup({
        enginePhase: phase,
        initializingParakeet: { variant: "TdtV3CoreMl", startedAt: Date.now() },
        parakeetModels: [INT8, COREML],
      });
      render(<SpeechDetails />);
      expect(screen.queryByRole("button", { name: /^Delete / })).toBeNull();
    },
  );

  it("offers Delete on the selected model once its setup failed", () => {
    setup({
      enginePhase: "error",
      engineError: "request timed out after 190s",
      parakeetModels: [COREML],
      settings: settingsWith({ selectedParakeetVariant: "TdtV3CoreMl" }),
    });
    render(<SpeechDetails />);
    expect(screen.queryByText("In use")).toBeNull();
    expect(
      screen.getByRole("button", { name: `Delete ${COREML.display_name}` }),
    ).toBeInTheDocument();
  });

  it("shows a refused delete as a Notice whose Try again repeats it", async () => {
    const deleteParakeetModel = vi
      .fn()
      .mockRejectedValue(new Error("Cannot delete the active model"));
    setup({ parakeetModels: [INT8, COREML], deleteParakeetModel });
    render(<SpeechDetails />);

    await userEvent.click(
      screen.getByRole("button", { name: `Delete ${COREML.display_name}` }),
    );
    expect(screen.getByRole("alert")).toHaveTextContent(
      MODEL_DELETE_FAILED_TITLE,
    );
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(deleteParakeetModel).toHaveBeenCalledTimes(2);
    expect(deleteParakeetModel).toHaveBeenLastCalledWith("TdtV3CoreMl");
  });
});
