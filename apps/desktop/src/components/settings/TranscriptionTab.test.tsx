import { act, render, screen, cleanup } from "@testing-library/react";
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
import { COREML_SWITCH_FAILED, useAppStore } from "@/stores/appStore";
import { PREPARING_MODEL_DETAIL } from "@/hooks/usePreparingModel";
import type { EngineDescriptorDto } from "@/lib/types";
import { TranscriptionTab } from "./TranscriptionTab";
import {
  DOWNLOAD_FAILED_TITLE,
  FLOW_TRANSCRIPT_LOCAL,
  FLOW_TRANSCRIPT_SYNCED,
  LANGUAGE_UNSUPPORTED_TITLE,
  MODEL_DELETE_FAILED_TITLE,
  SETUP_FAILED_TITLE,
  SHEET_STAYS_LOCAL,
  SHEET_SYNCED,
  SPEECH_MODEL_NAME,
} from "./transcription-copy";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@tauri-apps/plugin-sql", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

// Mirror of the Rust CATALOGUE: Parakeet is the only engine (ADR 0005).
const PARAKEET: EngineDescriptorDto = {
  kind: "Parakeet",
  display_name: "Parakeet",
  languages: ["en", "de", "fr"],
  supports_diarization: true,
};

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

/// Gate G-J: terms that never show in the default view of this page.
const BANNED_TERMS =
  /\b(parakeet|tdt|nvidia|fluidaudio|onnx|engine|cpu|gpu|webgpu|neural engine|core ml|coreml|int8|buffer|backfill|chunks?|diarization|kbps|cadence)\b/i;

type State = ReturnType<typeof useAppStore.getState>;

function settingsWith(overrides: Partial<State["settings"]> = {}) {
  return { ...useAppStore.getState().settings, language: "en", ...overrides };
}

function setup(overrides: Partial<State> = {}) {
  useAppStore.setState({
    engineCatalogue: [PARAKEET],
    enginePhase: "ready",
    engineError: null,
    modelDownloadProgress: null,
    loadedEngineInfo: null,
    initializingParakeet: null,
    parakeetModels: [INT8],
    syncConfig: { ...useAppStore.getState().syncConfig, syncEnabled: false },
    settings: settingsWith({
      selectedParakeetVariant: "TdtV3Int8",
      coreMlSwitchFailure: null,
    }),
    updateSettings: vi.fn(),
    ...overrides,
  });
}

async function openSpeechDetails() {
  await userEvent.click(
    screen.getByRole("button", { name: /Speech details/ }),
  );
}

beforeEach(() => {
  vi.clearAllMocks();
});

afterEach(() => {
  cleanup();
});

describe("TranscriptionTab — default view", () => {
  it.each<[string, Partial<State>]>([
    ["ready", {}],
    ["downloading", { enginePhase: "downloading", modelDownloadProgress: 42 }],
    [
      "failed",
      { enginePhase: "error", engineError: "Parakeet engine failed on CPU" },
    ],
    [
      "switch failed",
      {
        settings: settingsWith({
          selectedParakeetVariant: "TdtV3Int8",
          coreMlSwitchFailure: { variant: "TdtV3CoreMl", appVersion: "1.0.0" },
        }),
      },
    ],
    [
      "synced, on the Neural Engine",
      {
        syncConfig: {
          ...useAppStore.getState().syncConfig,
          syncEnabled: true,
        },
        loadedEngineInfo: {
          engine: "Parakeet",
          accel: "ane",
          modelDir: null,
          accelFallback: null,
          accelPartial: false,
        },
      },
    ],
  ])("shows no speech jargon while %s", (_, overrides) => {
    setup(overrides);
    render(<TranscriptionTab />);
    expect(document.body.textContent).not.toMatch(BANNED_TERMS);
    expect(document.body.textContent).not.toMatch(/nothing is uploaded/i);
  });

  it("has no speaker switch or model picker", () => {
    setup();
    render(<TranscriptionTab />);
    expect(screen.queryByRole("switch")).toBeNull();
    expect(screen.queryByRole("combobox")).toBeNull();
  });

  it("says speech recognition is ready and discloses the download size and host", () => {
    setup({ parakeetModels: [INT8, COREML] });
    render(<TranscriptionTab />);
    expect(screen.getByText("Ready")).toBeInTheDocument();
    expect(
      screen.getByText(
        "Speech recognition was a one-time 632 MB download from huggingface.co.",
      ),
    ).toBeInTheDocument();
  });

  it("shows download progress on the speech recognition step", () => {
    setup({
      enginePhase: "downloading",
      modelDownloadProgress: 41.6,
      parakeetModels: [{ ...INT8, downloaded: false }],
    });
    render(<TranscriptionTab />);
    expect(screen.getByText("Downloading · 42%")).toBeInTheDocument();
    expect(
      screen.getByText(
        "Speech recognition is a one-time 670 MB download from huggingface.co.",
      ),
    ).toBeInTheDocument();
  });

  it("mentions sync only when sync is on", () => {
    setup();
    const { unmount } = render(<TranscriptionTab />);
    expect(screen.getByText(FLOW_TRANSCRIPT_LOCAL)).toBeInTheDocument();
    expect(screen.queryByText(FLOW_TRANSCRIPT_SYNCED)).toBeNull();
    unmount();

    setup({
      syncConfig: { ...useAppStore.getState().syncConfig, syncEnabled: true },
    });
    render(<TranscriptionTab />);
    expect(screen.getByText(FLOW_TRANSCRIPT_SYNCED)).toBeInTheDocument();
  });

  it("says the speech model is being prepared once a CoreML load runs past 3 s", () => {
    vi.useFakeTimers();
    try {
      setup({
        enginePhase: "initializing",
        initializingParakeet: { variant: "TdtV3CoreMl", startedAt: Date.now() },
        parakeetModels: [COREML],
      });
      render(<TranscriptionTab />);
      expect(screen.queryByText(PREPARING_MODEL_DETAIL)).toBeNull();
      act(() => vi.advanceTimersByTime(3_000));
      expect(screen.getByText(PREPARING_MODEL_DETAIL)).toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("TranscriptionTab — the (i) sheet", () => {
  it("names the speech model and where it runs", async () => {
    setup({
      loadedEngineInfo: {
        engine: "Parakeet",
        accel: "ane",
        modelDir: null,
        accelFallback: null,
        accelPartial: false,
      },
    });
    render(<TranscriptionTab />);
    await userEvent.click(
      screen.getByRole("button", { name: "About how your words get here" }),
    );
    expect(screen.getByText(SPEECH_MODEL_NAME)).toBeInTheDocument();
    expect(screen.getByText("Neural Engine")).toBeInTheDocument();
    expect(screen.getByText(SHEET_STAYS_LOCAL)).toBeInTheDocument();
  });

  it("says synced transcripts leave this computer, encrypted, when sync is on", async () => {
    setup({
      syncConfig: { ...useAppStore.getState().syncConfig, syncEnabled: true },
    });
    render(<TranscriptionTab />);
    await userEvent.click(
      screen.getByRole("button", { name: "About how your words get here" }),
    );
    expect(screen.getByText(SHEET_SYNCED)).toBeInTheDocument();
    expect(screen.queryByText(SHEET_STAYS_LOCAL)).toBeNull();
  });
});

describe("TranscriptionTab — languages", () => {
  it("lists the auto-detected languages behind See the list", async () => {
    setup();
    render(<TranscriptionTab />);
    expect(screen.queryByText("English, French, German")).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: /See the list/ }));
    expect(screen.getByText("English, French, German")).toBeInTheDocument();
  });

  it("shows a notice for a persisted language that isn't supported, without rewriting it", () => {
    const updateSettings = vi.fn();
    setup({ updateSettings, settings: settingsWith({ language: "ja" }) });
    render(<TranscriptionTab />);
    expect(screen.getByRole("status")).toHaveTextContent(
      LANGUAGE_UNSUPPORTED_TITLE("Japanese"),
    );
    expect(updateSettings).not.toHaveBeenCalled();
  });

  it("shows no language notice for a supported language", () => {
    setup({ settings: settingsWith({ language: "de" }) });
    render(<TranscriptionTab />);
    expect(screen.queryByRole("status")).toBeNull();
  });
});

describe("TranscriptionTab — setup notices", () => {
  it("shows a setup failure with Retry, and the raw message only behind Details", async () => {
    const autoSetup = vi.fn().mockResolvedValue(undefined);
    setup({ enginePhase: "error", engineError: "network unreachable", autoSetup });
    render(<TranscriptionTab />);

    expect(screen.getByRole("alert")).toHaveTextContent(SETUP_FAILED_TITLE);
    expect(screen.queryByText("network unreachable")).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: /Details/ }));
    expect(screen.getByText("network unreachable")).toBeInTheDocument();

    await userEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(autoSetup).toHaveBeenCalledExactlyOnceWith({ retry: true });
  });

  it("calls it a download failure when no speech model is on disk", () => {
    setup({
      enginePhase: "error",
      engineError: "offline",
      parakeetModels: [{ ...INT8, downloaded: false }],
    });
    render(<TranscriptionTab />);
    expect(screen.getByRole("alert")).toHaveTextContent(DOWNLOAD_FAILED_TITLE);
  });

  it("disables Retry while setup is running, so a double click retries once", async () => {
    let finish: () => void = () => {};
    const autoSetup = vi.fn(
      () => new Promise<void>((resolve) => (finish = resolve)),
    );
    setup({ enginePhase: "error", engineError: "offline", autoSetup });
    render(<TranscriptionTab />);

    const retry = screen.getByRole("button", { name: "Retry" });
    await userEvent.dblClick(retry);
    expect(autoSetup).toHaveBeenCalledTimes(1);
    expect(retry).toBeDisabled();
    await act(async () => finish());
    expect(retry).toBeEnabled();
  });

  it("offers to try the faster speech setup again after a failed switch", async () => {
    const retryCoreMlSwitch = vi.fn().mockResolvedValue(undefined);
    setup({
      parakeetModels: [INT8, COREML],
      retryCoreMlSwitch,
      settings: settingsWith({
        selectedParakeetVariant: "TdtV3Int8",
        coreMlSwitchFailure: { variant: "TdtV3CoreMl", appVersion: "1.0.0" },
      }),
    });
    render(<TranscriptionTab />);

    expect(screen.getByText(COREML_SWITCH_FAILED)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(retryCoreMlSwitch).toHaveBeenCalledTimes(1);
  });

  it("puts a refused retry's reason behind Details", async () => {
    setup({
      retryCoreMlSwitch: vi
        .fn()
        .mockRejectedValue(new Error("live transcription is running")),
      settings: settingsWith({
        coreMlSwitchFailure: { variant: "TdtV3CoreMl", appVersion: "1.0.0" },
      }),
    });
    render(<TranscriptionTab />);

    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    await userEvent.click(screen.getByRole("button", { name: /Details/ }));
    expect(
      screen.getByText("live transcription is running"),
    ).toBeInTheDocument();
  });

  it("doesn't offer it without a recorded failure", () => {
    setup();
    render(<TranscriptionTab />);
    expect(screen.queryByRole("button", { name: "Try again" })).toBeNull();
  });
});

describe("TranscriptionTab — Speech details fold", () => {
  it("starts closed and stays closed on the next visit", async () => {
    setup();
    const { unmount } = render(<TranscriptionTab />);
    const fold = screen.getByRole("button", { name: /Speech details/ });
    expect(fold).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByText(SPEECH_MODEL_NAME)).toBeNull();

    await userEvent.click(fold);
    expect(screen.getByText(SPEECH_MODEL_NAME)).toBeInTheDocument();
    unmount();

    render(<TranscriptionTab />);
    expect(
      screen.getByRole("button", { name: /Speech details/ }),
    ).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByText(SPEECH_MODEL_NAME)).toBeNull();
  });

  it("names the host and the size on disk", async () => {
    setup({ parakeetModels: [INT8, COREML] });
    render(<TranscriptionTab />);
    await openSpeechDetails();
    expect(screen.getByText("· 1.3 GB on disk")).toBeInTheDocument();
  });

  it("shows one model row where the faster setup isn't offered (Windows, Intel)", async () => {
    setup();
    render(<TranscriptionTab />);
    await openSpeechDetails();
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
    render(<TranscriptionTab />);
    await openSpeechDetails();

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
      downloadParakeetModel,
    });
    render(<TranscriptionTab />);
    await openSpeechDetails();
    await userEvent.click(
      screen.getByRole("button", { name: `Download ${COREML.display_name}` }),
    );
    expect(downloadParakeetModel).toHaveBeenCalledExactlyOnceWith("TdtV3CoreMl");
  });

  it.each(["downloading", "initializing"] as const)(
    "offers no Delete on any row while speech recognition is %s",
    async (phase) => {
      // autoSetup persists the variant only after the load, so int8 is
      // still selected while the CoreML model compiles.
      setup({
        enginePhase: phase,
        initializingParakeet: { variant: "TdtV3CoreMl", startedAt: Date.now() },
        parakeetModels: [INT8, COREML],
      });
      render(<TranscriptionTab />);
      await openSpeechDetails();
      expect(screen.queryByRole("button", { name: /^Delete / })).toBeNull();
    },
  );

  it("offers Delete on the selected model once its setup failed", async () => {
    setup({
      enginePhase: "error",
      engineError: "request timed out after 190s",
      parakeetModels: [COREML],
      settings: settingsWith({ selectedParakeetVariant: "TdtV3CoreMl" }),
    });
    render(<TranscriptionTab />);
    await openSpeechDetails();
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
    render(<TranscriptionTab />);
    await openSpeechDetails();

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
