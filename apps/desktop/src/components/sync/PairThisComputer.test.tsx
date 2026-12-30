import { render, screen, cleanup, waitFor } from "@testing-library/react";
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
import { invoke } from "@tauri-apps/api/core";
import { useAppStore } from "@/stores/appStore";
import type { DbSession } from "@/lib/db";
import type { NewPairing, PairedQuestion, SyncStatus } from "@/lib/sync";
import { SyncSetupWizard, type WizardStart } from "./SyncSetupWizard";
import { notesSentence } from "./pairing-text";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

const invokeMock = vi.mocked(invoke);

const QUESTION: PairedQuestion = {
  number: "1735",
  name: "Studio Mac",
  email: "user@example.com",
  relay: "relay.example.com",
  serverUrl: "https://relay.example.com",
};
const SIGNED_IN = { phase: "connected", email: "user@example.com" } as SyncStatus;

type Handlers = Record<string, (args?: Record<string, unknown>) => unknown>;

/** Answers the pairing commands from `handlers`; anything else gets null. */
function commands(handlers: Handlers) {
  invokeMock.mockImplementation(async (cmd: string, args?: unknown) => {
    const handler = handlers[cmd];
    return handler ? handler(args as Record<string, unknown>) : null;
  });
}

const onOpenChange = vi.fn();
function renderWizard(start: WizardStart = "pair") {
  render(<SyncSetupWizard open onOpenChange={onOpenChange} start={start} />);
}

beforeEach(() => {
  vi.clearAllMocks();
  useAppStore.setState({
    syncStatus: null,
    sessions: [{ id: "a" }, { id: "b" }, { id: "c" }] as DbSession[],
    setSyncStatus: vi.fn(),
    resetProbe: vi.fn(),
  });
});
afterEach(() => cleanup());

describe("pairing this computer", () => {
  it("reads the code, shows the Relay and the number, then asks before anything syncs", async () => {
    let state: NewPairing | null = null;
    let question: PairedQuestion | null = null;
    commands({
      sync_pair_read_code: () => ({ phase: "read", relay: "http://relay.home.arpa", plainHttp: true }),
      sync_pair_accept: () => {
        state = { phase: "connecting" };
        return state;
      },
      sync_pair_new_status: () => state,
      sync_paired_question: () => question,
      sync_paired_yes: () => {
        question = null;
      },
      sync_enable: () => SIGNED_IN,
    });
    renderWizard();
    await userEvent.type(await screen.findByLabelText("Code"), " YAPSTACK-PAIR-1.AQ ");
    await userEvent.click(screen.getByRole("button", { name: "Continue" }));
    expect(invokeMock).toHaveBeenCalledWith("sync_pair_read_code", { text: " YAPSTACK-PAIR-1.AQ " });

    // Nothing is sent before the Relay is accepted.
    expect(await screen.findByText("http://relay.home.arpa")).toBeInTheDocument();
    expect(screen.getByText(/Others on the network can read your sign-in details/)).toBeInTheDocument();
    expect(invokeMock).not.toHaveBeenCalledWith("sync_pair_accept");
    await userEvent.click(screen.getByRole("button", { name: "Use this Relay" }));

    state = { phase: "showing", number: "1735", name: "Studio Mac" };
    expect(await screen.findByLabelText("1 7 3 5", {}, { timeout: 3000 })).toBeInTheDocument();
    expect(screen.getByText("Studio Mac")).toBeInTheDocument();

    question = QUESTION;
    state = { phase: "joined", ...QUESTION };
    expect(
      await screen.findByRole("heading", { name: /Does its device list show Studio Mac with this number\?/ }, { timeout: 3000 }),
    ).toBeInTheDocument();
    expect(screen.getByText("relay.example.com")).toBeInTheDocument();
    expect(screen.getByText("user@example.com")).toBeInTheDocument();
    expect(screen.getByText("The 3 notes on this computer will be uploaded.")).toBeInTheDocument();
    expect(invokeMock).not.toHaveBeenCalledWith("sync_enable");

    await userEvent.click(screen.getByRole("button", { name: "Yes, start sync" }));
    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith("sync_enable"));
    const calls = invokeMock.mock.calls.map(([cmd]) => cmd);
    expect(calls.indexOf("sync_paired_yes")).toBeLessThan(calls.indexOf("sync_enable"));
  });

  it("a question left waiting comes back when setup opens", async () => {
    commands({ sync_paired_question: () => QUESTION });
    renderWizard("auto");
    expect(
      await screen.findByRole("heading", { name: /Does its device list show Studio Mac/ }),
    ).toBeInTheDocument();
  });

  it("No clears this computer and starts again", async () => {
    let question: PairedQuestion | null = QUESTION;
    commands({
      sync_paired_question: () => question,
      sync_paired_no: () => {
        question = null;
      },
    });
    renderWizard();
    await userEvent.click(await screen.findByRole("button", { name: "No, it doesn't" }));
    expect(invokeMock).toHaveBeenCalledWith("sync_paired_no");
    expect(await screen.findByLabelText("Code")).toBeInTheDocument();
    expect(invokeMock).not.toHaveBeenCalledWith("sync_enable");
  });

  it("Not now closes and answers nothing", async () => {
    commands({ sync_paired_question: () => QUESTION });
    renderWizard();
    await userEvent.click(await screen.findByRole("button", { name: "Not now" }));
    expect(onOpenChange).toHaveBeenCalledWith(false);
    expect(invokeMock).not.toHaveBeenCalledWith("sync_paired_yes");
    expect(invokeMock).not.toHaveBeenCalledWith("sync_paired_no");
  });

  it("a Yes the Relay refuses says so and syncs nothing", async () => {
    let question: PairedQuestion | null = QUESTION;
    commands({
      sync_paired_question: () => question,
      sync_paired_yes: () => {
        question = null;
        throw { reason: "Sign in again.", forgetFirst: false };
      },
    });
    renderWizard();
    await userEvent.click(await screen.findByRole("button", { name: "Yes, start sync" }));
    expect(await screen.findByText("Sync isn't set up here")).toBeInTheDocument();
    expect(screen.getByText("Sign in again.")).toBeInTheDocument();
    expect(invokeMock).not.toHaveBeenCalledWith("sync_enable");
  });

  it("a Yes refused for another account known here leads to forgetting it", async () => {
    let question: PairedQuestion | null = QUESTION;
    commands({
      sync_paired_question: () => question,
      sync_paired_yes: () => {
        question = null;
        throw { reason: "This device knows another account at this address.", forgetFirst: true };
      },
    });
    renderWizard();
    await userEvent.click(await screen.findByRole("button", { name: "Yes, start sync" }));
    await userEvent.click(
      await screen.findByRole("button", { name: "Forget that account on this computer" }),
    );
    expect(invokeMock).toHaveBeenCalledWith("sync_forget_account", {
      serverUrl: "https://relay.example.com",
      email: "user@example.com",
    });
    expect(await screen.findByLabelText("Code")).toBeInTheDocument();
  });

  describe("while the password storage can't be read", () => {
    const UNREADABLE = "Couldn't read this device's password storage. Try again.";
    let readable = true;
    let question: PairedQuestion | null = QUESTION;
    beforeEach(() => {
      readable = true;
      question = QUESTION;
      commands({
        sync_paired_question: () => {
          if (!readable) throw UNREADABLE;
          return question;
        },
        sync_paired_yes: () => {
          if (!readable) throw { reason: UNREADABLE, forgetFirst: false };
          question = null;
        },
        sync_enable: () => SIGNED_IN,
      });
    });
    const yes = () => screen.findByRole("button", { name: "Yes, start sync" });

    it("a failed Yes keeps the question, and a second one works", async () => {
      renderWizard();
      await yes();
      readable = false;
      await userEvent.click(await yes());
      expect(await screen.findByText(UNREADABLE)).toBeInTheDocument();
      expect(screen.queryByText("Sync isn't set up here")).not.toBeInTheDocument();
      expect(screen.getByLabelText("1 7 3 5")).toBeInTheDocument();
      expect(invokeMock).not.toHaveBeenCalledWith("sync_enable");

      readable = true;
      await userEvent.click(await yes());
      await waitFor(() => expect(invokeMock).toHaveBeenCalledWith("sync_enable"));
    });

    it.each(["pair", "auto"] as const)(
      "setup reopened after a failed Yes (%s) asks again once it can be read",
      async (start) => {
        renderWizard();
        await yes();
        readable = false;
        await userEvent.click(await yes());
        await screen.findByText(UNREADABLE);
        cleanup();

        renderWizard(start);
        expect(await screen.findByText(UNREADABLE)).toBeInTheDocument();
        expect(screen.queryByLabelText("Code")).not.toBeInTheDocument();
        await userEvent.click(screen.getByRole("button", { name: "Try again" }));
        expect(invokeMock).toHaveBeenCalledWith("sync_try_storage_again");
        expect(await screen.findByText(UNREADABLE)).toBeInTheDocument();

        readable = true;
        await userEvent.click(await screen.findByRole("button", { name: "Try again" }));
        await userEvent.click(await yes());
        await waitFor(() => expect(invokeMock).toHaveBeenCalledWith("sync_enable"));
      },
    );

    it("a question that is really gone leads to a new code", async () => {
      renderWizard();
      await yes();
      readable = false;
      await userEvent.click(await yes());
      await screen.findByText(UNREADABLE);
      cleanup();
      renderWizard();
      await screen.findByText(UNREADABLE);
      readable = true;
      question = null;
      await userEvent.click(screen.getByRole("button", { name: "Try again" }));
      expect(await screen.findByLabelText("Code")).toBeInTheDocument();
      expect(screen.queryByText(UNREADABLE)).not.toBeInTheDocument();
    });
  });

  it("an offline Yes keeps the question", async () => {
    commands({
      sync_paired_question: () => QUESTION,
      sync_paired_yes: () => {
        throw "Your Relay can't be reached. Try again.";
      },
    });
    renderWizard();
    await userEvent.click(await screen.findByRole("button", { name: "Yes, start sync" }));
    expect(await screen.findByText("Couldn't finish")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Yes, start sync" })).toBeEnabled();
  });

  it("another account known here can be forgotten under the address it was saved with", async () => {
    commands({
      sync_pair_new_status: () => ({
        phase: "knowsAnotherAccount",
        relay: "relay.example.com",
        serverUrl: "https://relay.example.com",
        email: "user@example.com",
      }),
    });
    renderWizard();
    await userEvent.click(
      await screen.findByRole("button", { name: "Forget that account on this computer" }),
    );
    expect(invokeMock).toHaveBeenCalledWith("sync_forget_account", {
      serverUrl: "https://relay.example.com",
      email: "user@example.com",
    });
    expect(await screen.findByLabelText("Code")).toBeInTheDocument();
  });

  it("its own id on another account offers to start again as a new device", async () => {
    let state: NewPairing | null = { phase: "otherAccount", ownId: true };
    commands({
      sync_pair_new_status: () => state,
      sync_pair_start_as_new_device: () => {
        state = null;
      },
    });
    renderWizard();
    await userEvent.click(await screen.findByRole("button", { name: "Start again as a new device" }));
    expect(invokeMock).toHaveBeenCalledWith("sync_pair_start_as_new_device");
    expect(await screen.findByLabelText("Code")).toBeInTheDocument();
  });

  it("an id made for pairing on another account is replaced, and a new code is asked for", async () => {
    let state: NewPairing = { phase: "showing", number: "1735", name: "Studio Mac" };
    commands({ sync_pair_new_status: () => state });
    renderWizard();
    await screen.findByLabelText("1 7 3 5");
    state = { phase: "otherAccount", ownId: false };
    expect(
      await screen.findByText(/already linked to another account on that Relay. It now uses a new id/, {}, { timeout: 3000 }),
    ).toBeInTheDocument();
    expect(screen.getByLabelText("Code")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Start again as a new device" })).not.toBeInTheDocument();
  });

  it("shows the name it has there apart from the sentence around it", async () => {
    const showing: NewPairing = { phase: "showing", number: "1735", name: "\u05de\u05d7\u05e9\u05d1 1" };
    commands({ sync_pair_new_status: () => showing });
    renderWizard();
    const line = await screen.findByText(/This computer shows there as/);
    expect(line.querySelector("bdi")).toHaveTextContent("\u05de\u05d7\u05e9\u05d1 1");
  });

  it("the question isolates the name, and answers in the spec's words", async () => {
    commands({ sync_paired_question: () => QUESTION });
    renderWizard();
    const heading = await screen.findByRole("heading", { name: /Does its device list show/ });
    expect(heading.querySelector("bdi")).toHaveTextContent("Studio Mac");
    expect(screen.getByRole("button", { name: "Yes, start sync" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "No, it doesn't" })).toBeInTheDocument();
  });

  it("a pairing that stopped is over: opening setup starts fresh", async () => {
    const stopped: NewPairing = { phase: "stopped", reason: "The code ran out." };
    commands({ sync_pair_new_status: () => stopped });
    renderWizard();
    expect(await screen.findByLabelText("Code")).toBeInTheDocument();
    expect(screen.queryByText("The code ran out.")).not.toBeInTheDocument();
    expect(invokeMock).toHaveBeenCalledWith("sync_pair_new_cancel");
  });

  it("a stopped pairing doesn't jump past the setup question", async () => {
    const stopped: NewPairing = { phase: "stopped", reason: "The code ran out." };
    commands({ sync_pair_new_status: () => stopped });
    renderWizard("auto");
    expect(await screen.findByRole("button", { name: /^Yes, with a code/ })).toBeInTheDocument();
    expect(screen.queryByLabelText("Code")).not.toBeInTheDocument();
  });

  it("the paste step goes back to the question, or on to the password", async () => {
    commands({});
    renderWizard("auto");
    await userEvent.click(await screen.findByRole("button", { name: /^Yes, with a code/ }));
    await screen.findByLabelText("Code");
    await userEvent.click(screen.getByRole("button", { name: "Back" }));
    await userEvent.click(await screen.findByRole("button", { name: /^Yes, with a code/ }));
    await userEvent.click(await screen.findByRole("button", { name: "Use the password instead" }));
    expect(await screen.findByText("Connect to your Relay")).toBeInTheDocument();
    expect(screen.queryByLabelText("Code")).not.toBeInTheDocument();
  });

  it("closing while it talks to the other computer stops the pairing", async () => {
    commands({ sync_pair_new_status: () => ({ phase: "showing", number: "1735", name: "Studio Mac" }) });
    const { unmount } = render(<SyncSetupWizard open onOpenChange={onOpenChange} start="pair" />);
    await screen.findByLabelText("1 7 3 5");
    unmount();
    expect(invokeMock).toHaveBeenCalledWith("sync_pair_new_cancel");
  });
});

describe("notesSentence", () => {
  it("counts the notes", () => {
    expect(notesSentence(0)).toBe("This computer has no notes yet.");
    expect(notesSentence(1)).toBe("The 1 note on this computer will be uploaded.");
    expect(notesSentence(12)).toBe("The 12 notes on this computer will be uploaded.");
  });
});
