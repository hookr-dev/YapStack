import { act, render, screen, cleanup, waitFor, within } from "@testing-library/react";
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
import type { DeviceRosterEntry, RelayConnState, SyncStatus } from "@/lib/sync";
import { SETUP_QUESTION } from "./SetupChoices";
import { SyncSetupWizard, type WizardStart } from "./SyncSetupWizard";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("sonner", () => {
  const toast = Object.assign(vi.fn(), {
    success: vi.fn(),
    error: vi.fn(),
    dismiss: vi.fn(),
  });
  return { toast };
});
import { toast } from "sonner";

const invokeMock = vi.mocked(invoke);

const SELF: DeviceRosterEntry = {
  fingerprint: "AAAABBBBCCCCDDDD",
  isSelf: true,
  pending: false,
  label: "Mac Studio",
  platform: "macos",
};
const PEER: DeviceRosterEntry = {
  fingerprint: "PPPPQQQQRRRRSSSS",
  isSelf: false,
  pending: false,
  label: "Work Laptop",
  platform: "windows",
};

function makeStatus(overrides: Partial<SyncStatus> = {}): SyncStatus {
  return {
    phase: "connected",
    serverUrl: "https://relay.example.com",
    email: "user@example.com",
    deviceFingerprint: "AAAABBBBCCCCDDDD",
    roster: [SELF],
    vaultKeyEpoch: 0,
    rosterFingerprint: "EEEEFFFFGGGGHHHH",
    syncEnabled: false,
    lastError: null,
    pendingEntries: 0,
    pendingBytes: 0,
    ackedThisSession: 0,
    lastSuccess: null,
    pullBehind: 0,
    cryptoQuarantined: 0,
    audioUploadOutstanding: 0,
    audioBackfillOutstanding: 0,
    audioUploadFailed: 0,
    audioUploadedTotal: 0,
    audioBackfillComplete: true,
    ...overrides,
  };
}

// Exactly what Rust and the relay send.
const UNAUTHORIZED = 'relay error 401: {"code":"unauthorized","message":"invalid credentials"}';
const REFUSED =
  "error sending request for url (https://bad.example/sync/info): client error (Connect): tcp connect error: Connection refused (os error 61)";
const SEND_FAILED = "error sending request for url (https://relay.example.com/devices)";

const OK_CONN = (url: string): RelayConnState => ({
  kind: "ok",
  engineVersion: "0.16.3",
  protocolVersion: 1,
  latencyMs: 42,
  normalizedUrl: url,
  versionAdvisory: null,
});

/** Store-driven setup. `setSyncStatus` stays REAL so a step that receives a status
 *  (login finish, enable) drives the next step through the store like production. */
function setup({
  serverUrl = "",
  email = null as string | null,
  status = null as SyncStatus | null,
  relayConn = { kind: "idle" } as RelayConnState,
} = {}) {
  useAppStore.setState({
    syncConfig: { serverUrl, syncEnabled: false, email, deviceFingerprint: null },
    syncStatus: status,
    relayConn,
    refreshSyncStatus: vi.fn().mockResolvedValue(undefined),
    probeRelay: vi.fn().mockResolvedValue(undefined),
    resetProbe: vi.fn(),
  });
}

function renderWizard(start: WizardStart = "auto") {
  const onOpenChange = vi.fn();
  render(<SyncSetupWizard open onOpenChange={onOpenChange} start={start} />);
  return { onOpenChange, dialog: () => screen.getByRole("dialog") };
}

beforeEach(() => {
  vi.clearAllMocks();
  invokeMock.mockResolvedValue(null);
});
afterEach(() => cleanup());

describe("SyncSetupWizard — resume point", () => {
  it.each(["", "https://relay.example.com"])("asks first when signed out (saved Relay: '%s')", (serverUrl) => {
    setup({ serverUrl });
    const { dialog } = renderWizard();
    expect(within(dialog()).getByRole("heading", { name: SETUP_QUESTION })).toBeInTheDocument();
  });

  it("yes leads to signing in, and Back returns to the question", async () => {
    setup({ serverUrl: "https://relay.example.com", relayConn: OK_CONN("https://relay.example.com") });
    const { dialog } = renderWizard();
    await userEvent.click(within(dialog()).getByRole("button", { name: /^Yes, with the password/ }));
    expect(within(dialog()).getByText(/On your other device/)).toBeInTheDocument();
    await userEvent.click(within(dialog()).getByRole("button", { name: "Back" }));
    expect(within(dialog()).getByText(SETUP_QUESTION)).toBeInTheDocument();
    await userEvent.click(within(dialog()).getByRole("button", { name: /^Yes, with the password/ }));
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    expect(within(dialog()).getByRole("heading", { name: "Sign in" })).toBeInTheDocument();
  });

  it("no leads to creating an account, and a wrong answer can be corrected there", async () => {
    setup({ serverUrl: "https://relay.example.com", relayConn: OK_CONN("https://relay.example.com") });
    const { dialog } = renderWizard();
    await userEvent.click(within(dialog()).getByRole("button", { name: /^No/ }));
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    expect(within(dialog()).getByRole("heading", { name: "Create your account" })).toBeInTheDocument();
    await userEvent.click(within(dialog()).getByRole("button", { name: "Sign in" }));
    expect(within(dialog()).getByRole("heading", { name: "Sign in" })).toBeInTheDocument();
    await userEvent.click(within(dialog()).getByRole("button", { name: "Create one" }));
    expect(within(dialog()).getByRole("heading", { name: "Create your account" })).toBeInTheDocument();
  });

  it("moves focus into each new step", async () => {
    setup();
    const { dialog } = renderWizard();
    await userEvent.click(within(dialog()).getByRole("button", { name: /^Yes, with the password/ }));
    expect(within(dialog()).getByLabelText("Relay address")).toHaveFocus();
  });

  it("starts on turn-on for a signed-in, approved device", () => {
    setup({ email: "user@example.com", status: makeStatus() });
    const { dialog } = renderWizard();
    expect(within(dialog()).getByRole("button", { name: "Turn on sync" })).toBeInTheDocument();
  });

  it("starts on approval for a signed-in device that is still pending", () => {
    setup({
      email: "user@example.com",
      status: makeStatus({ roster: [{ ...SELF, pending: true }, PEER] }),
    });
    const { dialog } = renderWizard();
    expect(within(dialog()).getByText("Approve this device")).toBeInTheDocument();
  });
});

describe("SyncSetupWizard — server step", () => {
  it("probes when the field settles and continues once the probe saved the address", async () => {
    setup();
    const { dialog } = renderWizard("join");
    const input = within(dialog()).getByLabelText("Relay address");
    await userEvent.type(input, "https://relay.example.com");
    await userEvent.tab();
    await waitFor(() =>
      expect(useAppStore.getState().probeRelay).toHaveBeenCalledWith("https://relay.example.com"),
    );
    // Not yet: the probe has not come back.
    expect(within(dialog()).queryByRole("heading", { name: "Sign in" })).not.toBeInTheDocument();

    // The store's probe resolves + persists (what the real probeRelay does on success).
    act(() => {
      useAppStore.setState({
        relayConn: OK_CONN("https://relay.example.com"),
        syncConfig: { ...useAppStore.getState().syncConfig, serverUrl: "https://relay.example.com" },
      });
    });
    expect(within(dialog()).getByText(/Connected · 42 ms/)).toBeInTheDocument();
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    expect(within(dialog()).getByRole("heading", { name: "Sign in" })).toBeInTheDocument();
  });

  it("says why it failed, with a use-anyway escape hatch", async () => {
    setup({ serverUrl: "" });
    const { dialog } = renderWizard("join");
    await userEvent.type(within(dialog()).getByLabelText("Relay address"), "https://bad.example");
    act(() => {
      useAppStore.setState({
        relayConn: { kind: "unreachable", raw: REFUSED },
      });
    });
    expect(within(dialog()).getByText("Can't reach that Relay")).toBeInTheDocument();
    expect(within(dialog()).getByRole("alert")).toHaveTextContent("Nothing answered at your Relay's address.");
    await userEvent.click(within(dialog()).getByRole("button", { name: "Details" }));
    expect(within(dialog()).getByText(REFUSED)).toBeInTheDocument();
    await userEvent.click(within(dialog()).getByRole("button", { name: /Use this address anyway/ }));
    expect(useAppStore.getState().syncConfig.serverUrl).toBe("https://bad.example");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    expect(within(dialog()).getByRole("heading", { name: "Sign in" })).toBeInTheDocument();
  });
});

describe("SyncSetupWizard — a server without https", () => {
  const warning = /Others on the network can read your sign-in details/;
  async function enter(address: string) {
    setup({ serverUrl: "" });
    const { dialog } = renderWizard("join");
    await userEvent.type(within(dialog()).getByLabelText("Relay address"), address);
    expect(within(dialog()).queryByText(warning)).not.toBeInTheDocument();
    act(() => {
      useAppStore.setState({
        relayConn: OK_CONN(address),
        syncConfig: { ...useAppStore.getState().syncConfig, serverUrl: address },
      });
    });
    return dialog;
  }

  it("warns once the address is checked, and still lets you continue", async () => {
    const dialog = await enter("http://192.168.1.20:8080");
    expect(within(dialog()).getAllByText(warning)).toHaveLength(1);
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    expect(within(dialog()).getByRole("heading", { name: "Sign in" })).toBeInTheDocument();
  });

  it("says nothing for https or this computer", async () => {
    for (const address of ["https://relay.example.com", "http://localhost:8080"]) {
      const dialog = await enter(address);
      expect(within(dialog()).queryByText(warning)).not.toBeInTheDocument();
      cleanup();
    }
  });
});

describe("SyncSetupWizard — sign in", () => {
  function atAccount() {
    setup({ serverUrl: "https://relay.example.com", relayConn: OK_CONN("https://relay.example.com") });
    const w = renderWizard("join");
    return w;
  }

  it("runs the two-round login and lands on approval when this device is pending", async () => {
    const { dialog } = atAccount();
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_login_begin") return { saltMismatch: false };
      if (cmd === "sync_login_finish")
        return makeStatus({ roster: [{ ...SELF, pending: true }, PEER] });
      return null;
    });
    await userEvent.type(within(dialog()).getByLabelText("Email"), "user@example.com");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("sync_login_begin", {
        serverUrl: "https://relay.example.com",
        email: "user@example.com",
      }),
    );
    await userEvent.type(within(dialog()).getByLabelText(/Password for/), "hunter22");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Sign in/ }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("sync_login_finish", { password: "hunter22" }),
    );
    expect(await within(dialog()).findByText("Approve this device")).toBeInTheDocument();
    expect(within(dialog()).getByText("AAAA-BBBB-CCCC-DDDD")).toBeInTheDocument();
    expect(within(dialog()).getByText(/On Work Laptop, open Settings/)).toBeInTheDocument();
    // An address taken with "Use this address anyway" has now answered.
    expect(useAppStore.getState().resetProbe).toHaveBeenCalled();
  });

  it("a refused sign-in says what failed and why", async () => {
    const { dialog } = atAccount();
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_login_begin") return { saltMismatch: false };
      if (cmd === "sync_login_finish") throw "That password is wrong.";
      return null;
    });
    await userEvent.type(within(dialog()).getByLabelText("Email"), "user@example.com");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    await userEvent.type(await within(dialog()).findByLabelText(/Password for/), "wrong");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Sign in/ }));
    expect(await within(dialog()).findByText("Couldn't sign in")).toBeInTheDocument();
    expect(within(dialog()).getByText("That password is wrong.")).toBeInTheDocument();
  });

  describe("when this device's password storage can't be read", () => {
    const UNREADABLE = "Couldn't read this device's password storage. Try again.";
    const failOnce = (failing: string) => {
      let failed = false;
      invokeMock.mockImplementation(async (cmd: string) => {
        if (cmd === failing && !failed) {
          failed = true;
          throw UNREADABLE;
        }
        if (cmd === "sync_login_begin") return { saltMismatch: false };
        if (cmd === "sync_signup")
          return { recoveryCode: "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567", deviceFingerprint: "AAAA" };
        return makeStatus({ roster: [SELF, PEER] });
      });
    };
    /** Clicks, reads the sentence, and clicks again without typing anything. */
    const clickTwice = async (dialog: () => HTMLElement, button: RegExp, cmd: string) => {
      await userEvent.click(within(dialog()).getByRole("button", { name: button }));
      expect(await within(dialog()).findByText(UNREADABLE)).toBeInTheDocument();
      await userEvent.click(within(dialog()).getByRole("button", { name: button }));
      await waitFor(() => expect(within(dialog()).queryByText(UNREADABLE)).not.toBeInTheDocument());
      const sent = invokeMock.mock.calls.filter(([c]) => c === cmd).map(([, args]) => args);
      expect(sent).toHaveLength(2);
      expect(sent[1]).toEqual(sent[0]);
    };

    it.each(["sync_login_begin", "sync_login_finish", "sync_recover"])(
      "%s is tried again with one click",
      async (failing) => {
        const { dialog } = atAccount();
        await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
        failOnce(failing);
        await userEvent.type(within(dialog()).getByLabelText("Email"), "user@example.com");
        if (failing === "sync_login_begin") return clickTwice(dialog, /Continue/, failing);
        await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
        if (failing === "sync_login_finish") {
          await userEvent.type(await within(dialog()).findByLabelText(/Password for/), "hunter22");
          return clickTwice(dialog, /Sign in/, failing);
        }
        await userEvent.click(
          await within(dialog()).findByRole("button", { name: /Forgot your password/ }),
        );
        await userEvent.type(
          within(dialog()).getByLabelText("Recovery code"),
          "ABCD-EFGH-IJKL-MNOP-QRST-UVWX-YZ23-4567",
        );
        await clickTwice(dialog, /Recover/, failing);
      },
    );

    it("creating an account is tried again with one click", async () => {
      setup({
        serverUrl: "https://relay.example.com",
        relayConn: OK_CONN("https://relay.example.com"),
      });
      const { dialog } = renderWizard("create");
      await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
      failOnce("sync_signup");
      await userEvent.type(within(dialog()).getByLabelText("Email"), "new@example.com");
      await userEvent.type(within(dialog()).getByLabelText("Password"), "longenough");
      await userEvent.type(within(dialog()).getByLabelText("Confirm password"), "longenough");
      await clickTwice(dialog, /Create account/, "sync_signup");
    });
  });

  it("a well-formed but wrong recovery code is called wrong, with the Relay's answer in Details", async () => {
    const { dialog } = atAccount();
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_login_begin") return { saltMismatch: false };
      if (cmd === "sync_recover") throw UNAUTHORIZED;
      return null;
    });
    await userEvent.type(within(dialog()).getByLabelText("Email"), "user@example.com");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    await userEvent.click(
      await within(dialog()).findByRole("button", { name: /Forgot your password/ }),
    );
    await userEvent.type(
      within(dialog()).getByLabelText("Recovery code"),
      "ABCD-EFGH-IJKL-MNOP-QRST-UVWX-YZ23-4567",
    );
    await userEvent.click(within(dialog()).getByRole("button", { name: /Recover/ }));
    expect(
      await within(dialog()).findByText("The email or recovery code is wrong."),
    ).toBeInTheDocument();
    await userEvent.click(within(dialog()).getByRole("button", { name: "Details" }));
    expect(within(dialog()).getByText(UNAUTHORIZED)).toBeInTheDocument();
  });

  it("offers to take the server's device list after a sign-in refused for it", async () => {
    const { dialog } = atAccount();
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    let accepted = false;
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_login_begin") return { saltMismatch: false };
      if (cmd === "sync_refused_device_list")
        return {
          devices: [
            { name: "Mac Studio", fingerprint: "A", mark: "known" },
            { name: "Old phone", fingerprint: "B", mark: "new" },
          ],
          missing: ["Work Laptop"],
          savedMembersKnown: true,
          bringsBackRemoved: false,
          otherKey: false,
        };
      if (cmd === "sync_accept_device_list") {
        accepted = true;
        return null;
      }
      if (cmd === "sync_login_finish") {
        if (!accepted)
          throw "The device list on your Relay doesn't match the one this device last checked.";
        return makeStatus({ roster: [{ ...SELF, pending: true }, PEER] });
      }
      return null;
    });
    await userEvent.type(within(dialog()).getByLabelText("Email"), "user@example.com");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    await userEvent.type(await within(dialog()).findByLabelText(/Password for/), "hunter22");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Sign in/ }));
    expect(
      await within(dialog()).findByText(/restored from a backup. If it wasn't, stop/),
    ).toBeInTheDocument();
    expect(await within(dialog()).findByText("(not on this device's list)")).toBeInTheDocument();
    expect(within(dialog()).getByText("Not on it any more: Work Laptop")).toBeInTheDocument();
    await userEvent.click(
      within(dialog()).getByRole("button", { name: "It was restored. Use this list" }),
    );
    await waitFor(() => expect(accepted).toBe(true));
    expect(invokeMock).toHaveBeenCalledWith("sync_accept_device_list", {
      bringBackRemoved: false,
    });
    expect(await within(dialog()).findByText("Approve this device")).toBeInTheDocument();
    expect(invokeMock).toHaveBeenCalledWith("sync_login_finish", { password: "hunter22" });
  });

  it.each([
    [
      "The device list on your Relay is older than the one this device last checked.",
      "It was restored. Use this list",
    ],
    [
      "The device list on your Relay brings back a device that was removed from this account.",
      "Use this list",
    ],
  ])("makes bringing back a removed device an explicit choice (%s)", async (refusal, button) => {
    const { dialog } = atAccount();
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_login_begin") return { saltMismatch: false };
      if (cmd === "sync_refused_device_list")
        return {
          devices: [{ name: "Stolen laptop", fingerprint: "C", mark: "removed" }],
          missing: [],
          savedMembersKnown: true,
          bringsBackRemoved: true,
          otherKey: false,
        };
      if (cmd === "sync_login_finish") throw refusal;
      return null;
    });
    await userEvent.type(within(dialog()).getByLabelText("Email"), "user@example.com");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    await userEvent.type(await within(dialog()).findByLabelText(/Password for/), "hunter22");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Sign in/ }));
    expect(
      await within(dialog()).findByText("(removed earlier, on the list again)"),
    ).toBeInTheDocument();
    expect(within(dialog()).queryByText(/restored from a backup/) === null).toBe(
      button === "Use this list",
    );
    const use = within(dialog()).getByRole("button", { name: button });
    expect(use).toBeDisabled();
    await userEvent.click(within(dialog()).getByRole("checkbox", { name: /brings back a device/ }));
    expect(use).toBeEnabled();
    await userEvent.click(use);
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("sync_accept_device_list", {
        bringBackRemoved: true,
      }),
    );
  });

  it("makes using another key an explicit choice", async () => {
    const { dialog } = atAccount();
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_login_begin") return { saltMismatch: false };
      if (cmd === "sync_refused_device_list")
        return {
          devices: [{ name: "Mac Studio", fingerprint: "A", mark: "known" }],
          missing: [],
          savedMembersKnown: true,
          bringsBackRemoved: false,
          otherKey: true,
        };
      if (cmd === "sync_login_finish")
        throw "The account on your Relay has a different key from the one this device last used.";
      return null;
    });
    await userEvent.type(within(dialog()).getByLabelText("Email"), "user@example.com");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    await userEvent.type(await within(dialog()).findByLabelText(/Password for/), "hunter22");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Sign in/ }));
    expect(await within(dialog()).findByText(/set up again. If it wasn't, stop/)).toBeInTheDocument();
    const choice = await within(dialog()).findByRole("checkbox", { name: /under the new key/ });
    const use = within(dialog()).getByRole("button", { name: "Use this list" });
    expect(use).toBeDisabled();
    await userEvent.click(choice);
    await userEvent.click(use);
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("sync_accept_device_list", {
        bringBackRemoved: true,
      }),
    );
  });

  it("lets the person forget the account when the Relay was set up again", async () => {
    const { dialog } = atAccount();
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    let forgotten = false;
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_login_begin") return { saltMismatch: !forgotten };
      if (cmd === "sync_forget_account") {
        forgotten = true;
        return null;
      }
      return null;
    });
    await userEvent.type(within(dialog()).getByLabelText("Email"), "user@example.com");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    expect(await within(dialog()).findByText("Stopped for your safety")).toBeInTheDocument();
    await userEvent.click(
      within(dialog()).getByRole("button", { name: "The Relay was set up again" }),
    );
    expect(within(dialog()).getByText(/its saved device list still counts/)).toBeInTheDocument();
    await userEvent.click(
      within(dialog()).getByRole("button", { name: "Forget this account on this device" }),
    );
    expect(invokeMock).toHaveBeenCalledWith("sync_forget_account", {
      serverUrl: "https://relay.example.com",
      email: "user@example.com",
    });
    expect(await within(dialog()).findByLabelText(/Password for/)).toBeInTheDocument();
  });

  it("does not offer it for other sign-in errors", async () => {
    const { dialog } = atAccount();
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_login_begin") return { saltMismatch: false };
      if (cmd === "sync_login_finish") throw "Incorrect password.";
      return null;
    });
    await userEvent.type(within(dialog()).getByLabelText("Email"), "user@example.com");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    await userEvent.type(await within(dialog()).findByLabelText(/Password for/), "hunter22");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Sign in/ }));
    expect(await within(dialog()).findByText("Incorrect password.")).toBeInTheDocument();
    expect(within(dialog()).queryByRole("button", { name: /Use this list/ })).toBeNull();
  });

  it("after a recovery sign-in, offers a new password before moving on", async () => {
    const { dialog } = atAccount();
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_login_begin") return { saltMismatch: false };
      if (cmd === "sync_recover") return makeStatus({ roster: [SELF, PEER] });
      if (cmd === "sync_change_password") return undefined;
      return null;
    });
    await userEvent.type(within(dialog()).getByLabelText("Email"), "user@example.com");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    await userEvent.click(
      await within(dialog()).findByRole("button", { name: /Forgot your password/ }),
    );
    await userEvent.type(
      within(dialog()).getByLabelText("Recovery code"),
      "ABCD-EFGH-IJKL-MNOP-QRST-UVWX-YZ23-4567",
    );
    await userEvent.click(within(dialog()).getByRole("button", { name: /Recover/ }));
    expect(await within(dialog()).findByText("Set a new password")).toBeInTheDocument();
    await userEvent.type(within(dialog()).getByLabelText("New password"), "fresh-secret-1");
    await userEvent.type(
      within(dialog()).getByLabelText("Confirm new password"),
      "fresh-secret-1",
    );
    await userEvent.click(within(dialog()).getByRole("button", { name: "Change password" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("sync_change_password", {
        currentPassword: null,
        newPassword: "fresh-secret-1",
      }),
    );
    // Recovered as an approved member → lands on turn-on.
    expect(
      await within(dialog()).findByRole("heading", { name: "Turn on sync" }),
    ).toBeInTheDocument();
  });

  it.each([{ closes: true }, { closes: false }])(
    "a new password that fails says so once: closes=$closes",
    async ({ closes }) => {
      const { dialog } = atAccount();
      await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
      let fail = (_: string) => {};
      invokeMock.mockImplementation(async (cmd: string) => {
        if (cmd === "sync_login_begin") return { saltMismatch: false };
        if (cmd === "sync_recover") return makeStatus({ roster: [SELF, PEER] });
        if (cmd === "sync_change_password") await new Promise((_, reject) => (fail = reject));
        return null;
      });
      vi.mocked(toast.error).mockClear();
      await userEvent.type(within(dialog()).getByLabelText("Email"), "user@example.com");
      await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
      await userEvent.click(
        await within(dialog()).findByRole("button", { name: /Forgot your password/ }),
      );
      await userEvent.type(
        within(dialog()).getByLabelText("Recovery code"),
        "ABCD-EFGH-IJKL-MNOP-QRST-UVWX-YZ23-4567",
      );
      await userEvent.click(within(dialog()).getByRole("button", { name: /Recover/ }));
      const next = await within(dialog()).findByLabelText("New password");
      const confirm = within(dialog()).getByLabelText("Confirm new password");
      await userEvent.type(next, "fresh-secret-1");
      // The second Enter doesn't send it again, and nothing typed now would count.
      await userEvent.type(confirm, "fresh-secret-1{Enter}{Enter}");
      const sent = invokeMock.mock.calls.filter(([cmd]) => cmd === "sync_change_password");
      expect(sent).toHaveLength(1);
      expect(next).toHaveAttribute("readonly");
      expect(confirm).toHaveAttribute("readonly");

      if (closes) cleanup();
      await act(async () => fail("Couldn't reach your Relay. Check your connection and try again."));
      expect(toast.error).toHaveBeenCalledTimes(closes ? 1 : 0);
      if (closes) return;
      expect(within(dialog()).getByRole("alert")).toHaveTextContent("Couldn't reach your Relay");
      expect(confirm).not.toHaveAttribute("readonly");
    },
  );

  it("hard-stops on a salt mismatch and never shows the password field", async () => {
    const { dialog } = atAccount();
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    invokeMock.mockImplementation(async (cmd: string) =>
      cmd === "sync_login_begin" ? { saltMismatch: true } : null,
    );
    await userEvent.type(within(dialog()).getByLabelText("Email"), "user@example.com");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    expect(await within(dialog()).findByText("Stopped for your safety")).toBeInTheDocument();
    expect(within(dialog()).queryByLabelText(/Password/)).not.toBeInTheDocument();
  });

  it("lands on turn-on for an already-approved device, and Turn on enables sync", async () => {
    const { dialog } = atAccount();
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_login_begin") return { saltMismatch: false };
      if (cmd === "sync_login_finish") return makeStatus({ roster: [SELF, PEER] });
      if (cmd === "sync_enable") return makeStatus({ syncEnabled: true, roster: [SELF, PEER] });
      return null;
    });
    await userEvent.type(within(dialog()).getByLabelText("Email"), "user@example.com");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    await userEvent.type(await within(dialog()).findByLabelText(/Password for/), "hunter22");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Sign in/ }));
    const turnOn = await within(dialog()).findByRole("button", { name: "Turn on sync" });
    // Joining an account with peers: the copy says things download here.
    expect(within(dialog()).getByText(/download here/)).toBeInTheDocument();
    await userEvent.click(turnOn);
    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith("sync_enable"));
    expect(await within(dialog()).findByText("Sync is on")).toBeInTheDocument();
    expect(within(dialog()).getByText(/keeps in step with your other device/)).toBeInTheDocument();
  });

  it("says which recordings stay behind before an account switch can be confirmed", async () => {
    setup({ email: "new@example.com", status: makeStatus() });
    let answer!: (change: { recordingsLeft: number | null }) => void;
    invokeMock.mockImplementation((cmd: string) =>
      cmd === "sync_account_switch"
        ? new Promise((resolve) => {
            answer = resolve;
          })
        : Promise.resolve(null),
    );
    const { dialog } = renderWizard();
    const turnOn = within(dialog()).getByRole("button", { name: "Turn on sync" });
    expect(turnOn).toBeDisabled();
    await act(async () => answer({ recordingsLeft: 3 }));
    expect(
      within(dialog()).getByText(
        "3 recordings aren't on this device, so they stay with the old account.",
      ),
    ).toBeInTheDocument();
    expect(turnOn).toBeEnabled();
    expect(invokeMock).not.toHaveBeenCalledWith("sync_enable");
  });

  it("can still turn on sync when that can't be checked, without showing the raw error", async () => {
    setup({ email: "new@example.com", status: makeStatus() });
    vi.spyOn(console, "warn").mockImplementation(() => {});
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_account_switch") throw new Error("database is locked");
      return null;
    });
    const { dialog } = renderWizard();
    expect(
      await within(dialog()).findByText(/couldn't check which recordings are on this device/),
    ).toBeInTheDocument();
    expect(within(dialog()).queryByText(/database is locked/)).toBeNull();
    const turnOn = within(dialog()).getByRole("button", { name: "Turn on sync" });
    expect(turnOn).toBeEnabled();
    await userEvent.click(turnOn);
    expect(invokeMock).toHaveBeenCalledWith("sync_enable");
  });

  it("surfaces a turn-on failure and stays on the step", async () => {
    setup({ email: "user@example.com", status: makeStatus() });
    const { dialog } = renderWizard();
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_enable") throw new Error("cutover staging prep failed (live DB untouched): VACUUM INTO staging: database or disk is full");
      return null;
    });
    await userEvent.click(within(dialog()).getByRole("button", { name: "Turn on sync" }));
    expect(await within(dialog()).findByText("This computer's disk is full.")).toBeInTheDocument();
    expect(within(dialog()).getByRole("button", { name: "Turn on sync" })).toBeInTheDocument();
    expect(within(dialog()).queryByRole("button", { name: "Sign in again" })).not.toBeInTheDocument();
  });

  it("turning on sync with a sign-in the Relay turns down offers signing in again", async () => {
    setup({ email: "user@example.com", status: makeStatus() });
    const { dialog } = renderWizard();
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_enable") throw UNAUTHORIZED;
      return null;
    });
    await userEvent.click(within(dialog()).getByRole("button", { name: "Turn on sync" }));
    expect(
      await within(dialog()).findByText("Your Relay didn't accept this device's sign-in."),
    ).toBeInTheDocument();
    await userEvent.click(within(dialog()).getByRole("button", { name: "Sign in again" }));
    expect(within(dialog()).getByRole("heading", { name: "Sign in again" })).toBeInTheDocument();
  });
});

describe("SyncSetupWizard — create account", () => {
  it("forces the recovery code to be acknowledged and typed back before finishing", async () => {
    setup({ serverUrl: "https://relay.example.com", relayConn: OK_CONN("https://relay.example.com") });
    const { dialog, onOpenChange } = renderWizard("create");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_signup")
        return { recoveryCode: "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567", deviceFingerprint: "AAAABBBBCCCCDDDD" };
      return null;
    });
    await userEvent.type(within(dialog()).getByLabelText("Email"), "new@example.com");
    await userEvent.type(within(dialog()).getByLabelText("Password"), "longenough");
    await userEvent.type(within(dialog()).getByLabelText("Confirm password"), "longenough");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Create account/ }));

    expect(await within(dialog()).findByText("Save your recovery code")).toBeInTheDocument();
    expect(within(dialog()).getByText("ABCD-EFGH-IJKL-MNOP-QRST-UVWX-YZ23-4567")).toBeInTheDocument();
    // Locked: no close button, and Escape is refused with a toast.
    expect(within(dialog()).queryByRole("button", { name: "Close" })).not.toBeInTheDocument();
    await userEvent.keyboard("{Escape}");
    expect(onOpenChange).not.toHaveBeenCalledWith(false);

    const cont = within(dialog()).getByRole("button", { name: /Continue/ });
    expect(cont).toBeDisabled();
    await userEvent.click(within(dialog()).getByRole("checkbox"));
    await userEvent.click(cont);

    expect(within(dialog()).getByText("Type it back to confirm")).toBeInTheDocument();
    const finish = within(dialog()).getByRole("button", { name: /Finish/ });
    expect(finish).toBeDisabled();
    await userEvent.type(within(dialog()).getByRole("textbox"), "abcd-efgh-ijkl-mnop-qrst-uvwx-yz23-4567");
    expect(finish).toBeEnabled();
    await userEvent.click(finish);
    await waitFor(() => expect(useAppStore.getState().refreshSyncStatus).toHaveBeenCalled());
    expect(toast.error).not.toHaveBeenCalled();
  });
});

describe("SyncSetupWizard — approval step", () => {
  it("polls status and moves on by itself once the other device approves", async () => {
    vi.useFakeTimers();
    try {
      setup({
        email: "user@example.com",
        status: makeStatus({ roster: [{ ...SELF, pending: true }, PEER] }),
      });
      const { dialog } = renderWizard();
      expect(within(dialog()).getByText("Approve this device")).toBeInTheDocument();
      await vi.advanceTimersByTimeAsync(3100);
      expect(useAppStore.getState().refreshSyncStatus).toHaveBeenCalled();

      act(() => {
        useAppStore.setState({ syncStatus: makeStatus({ roster: [SELF, PEER] }) });
      });
      await vi.advanceTimersByTimeAsync(0);
      expect(within(dialog()).getByRole("button", { name: "Turn on sync" })).toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("SyncSetupWizard — approval can't be checked", () => {
  it("signing in when the first check failed waits for the Relay instead of moving on", async () => {
    setup({ serverUrl: "https://relay.example.com", relayConn: OK_CONN("https://relay.example.com") });
    const { dialog } = renderWizard("join");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_login_begin") return { saltMismatch: false };
      if (cmd === "sync_login_finish") return makeStatus({ roster: [], lastError: SEND_FAILED });
      return null;
    });
    await userEvent.type(within(dialog()).getByLabelText("Email"), "user@example.com");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    await userEvent.type(await within(dialog()).findByLabelText(/Password for/), "hunter22");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Sign in/ }));
    expect(await within(dialog()).findByText("Checking this device")).toBeInTheDocument();
    expect(within(dialog()).queryByRole("button", { name: "Turn on sync" })).not.toBeInTheDocument();
    // Nothing is claimed about who could approve it.
    expect(within(dialog()).queryByText(/approve this one/)).not.toBeInTheDocument();
    act(() => useAppStore.setState({ syncStatus: makeStatus() }));
    expect(await within(dialog()).findByRole("button", { name: "Turn on sync" })).toBeInTheDocument();
  });

  it("turning on sync where the Relay doesn't list this device offers to sign in again", async () => {
    const refused =
      "Your Relay doesn't list this device, so it can't sync yet. Update YapStack and the Relay, then sign in again.";
    setup({ email: "user@example.com", status: makeStatus() });
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_enable") throw refused;
      return null;
    });
    const { dialog } = renderWizard();
    const turnOn = await within(dialog()).findByRole("button", { name: "Turn on sync" });
    await waitFor(() => expect(turnOn).toBeEnabled());
    await userEvent.click(turnOn);
    expect(await within(dialog()).findByText(refused)).toBeInTheDocument();
    await userEvent.click(within(dialog()).getByRole("button", { name: "Sign in again" }));
    expect(await within(dialog()).findByRole("textbox", { name: "Email" })).toHaveValue("user@example.com");
  });

  const NOT_LISTED = "Your Relay doesn't list this device. Sign in again.";

  it("opening setup when the first check failed doesn't count as approved or as not listed", () => {
    setup({ email: "user@example.com", status: makeStatus({ roster: [], lastError: SEND_FAILED }) });
    const { dialog } = renderWizard();
    expect(within(dialog()).getByText("Checking this device")).toBeInTheDocument();
    expect(within(dialog()).queryByRole("button", { name: "Turn on sync" })).not.toBeInTheDocument();
    expect(within(dialog()).queryByText(NOT_LISTED)).not.toBeInTheDocument();
  });

  it("a remembered list isn't an approval: setup waits for one the Relay gives now", async () => {
    setup({ email: "user@example.com", status: makeStatus({ roster: [SELF, PEER] }) });
    const ui = (open: boolean) => <SyncSetupWizard open={open} onOpenChange={vi.fn()} />;
    const { rerender } = render(ui(false));
    act(() => {
      useAppStore.setState({ syncStatus: makeStatus({ roster: [], lastError: SEND_FAILED }) });
    });
    rerender(ui(true));
    // Long enough for a step that takes it for an approval to move on.
    await act(async () => {});
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByText("Checking this device")).toBeInTheDocument();
    expect(within(dialog).queryByRole("button", { name: "Turn on sync" })).not.toBeInTheDocument();
  });

  it.each([
    ["an empty list", { roster: [] }],
    ["only other devices", { roster: [PEER] }],
    ["this device as removed", { roster: [PEER], removed: true }],
  ])("a check that gives %s says what to do instead of waiting for ever", (_, list) => {
    setup({ email: "user@example.com", status: makeStatus({ roster: [{ ...SELF, pending: true }, PEER] }) });
    const { dialog } = renderWizard();
    act(() => useAppStore.setState({ syncStatus: makeStatus(list) }));
    expect(within(dialog()).getByRole("alert")).toHaveTextContent(NOT_LISTED);
    expect(within(dialog()).queryByText(/Asking your Relay|continues by itself/)).not.toBeInTheDocument();
    expect(within(dialog()).queryByRole("button", { name: "Turn on sync" })).not.toBeInTheDocument();
  });

  it("signs in again from there, without saying that the sign-in expired", async () => {
    setup({ email: "user@example.com", status: makeStatus({ roster: [PEER] }) });
    const { dialog } = renderWizard();
    await userEvent.click(within(dialog()).getByRole("button", { name: "Sign in again" }));
    expect(await within(dialog()).findByRole("textbox", { name: "Email" })).toHaveValue("user@example.com");
    expect(within(dialog()).queryByText(/expired/)).not.toBeInTheDocument();
  });

  it("a sign-in the Relay won't renew is said once, with the way out", () => {
    const waiting = makeStatus({ roster: [{ ...SELF, pending: true }, PEER] });
    setup({ email: "user@example.com", status: waiting });
    const { dialog } = renderWizard();
    act(() => {
      useAppStore.setState({
        syncStatus: { ...waiting, phase: "auth_expired", roster: [], lastError: "Your sign-in expired. Sign in again." },
      });
    });
    expect(within(dialog()).getAllByText(/sign-in expired/)).toHaveLength(1);
    expect(within(dialog()).getByRole("button", { name: "Sign in again" })).toBeInTheDocument();
  });

  it("a dropped connection keeps naming who can approve, and asks for nothing", () => {
    const waiting = makeStatus({ roster: [{ ...SELF, pending: true }, PEER] });
    setup({ email: "user@example.com", status: waiting });
    const { dialog } = renderWizard();
    act(() => {
      useAppStore.setState({ syncStatus: { ...waiting, roster: [], lastError: SEND_FAILED } });
    });
    expect(within(dialog()).getByText(/On Work Laptop, open Settings/)).toBeInTheDocument();
    expect(within(dialog()).queryByText(/nothing can approve/)).not.toBeInTheDocument();
    expect(within(dialog()).getByText("Your Relay couldn't be reached.")).toBeInTheDocument();
    // It keeps checking by itself, and signing in again wouldn't help.
    expect(within(dialog()).queryByRole("button", { name: "Sign in again" })).not.toBeInTheDocument();
  });

  it("doesn't take an empty device list for an approval, and offers signing in again", async () => {
    setup({
      serverUrl: "https://relay.example.com",
      email: "user@example.com",
      status: makeStatus({ roster: [{ ...SELF, pending: true }, PEER] }),
    });
    const { dialog } = renderWizard();
    act(() => {
      useAppStore.setState({
        syncStatus: makeStatus({ roster: [], lastError: UNAUTHORIZED }),
      });
    });
    expect(within(dialog()).queryByRole("button", { name: "Turn on sync" })).not.toBeInTheDocument();
    expect(within(dialog()).getByText("Your Relay didn't accept this device's sign-in.")).toBeInTheDocument();
    await userEvent.click(within(dialog()).getByRole("button", { name: "Sign in again" }));
    expect(within(dialog()).getByLabelText("Email")).toHaveValue("user@example.com");
  });
});

describe("SyncSetupWizard — expired session re-login", () => {
  it("doesn't turn sync on by itself where it was off", async () => {
    setup({ serverUrl: "https://relay.example.com", email: "user@example.com", status: makeStatus({ roster: [], lastError: UNAUTHORIZED }) });
    const { dialog } = renderWizard("sign-in");
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_login_begin") return { saltMismatch: false };
      if (cmd === "sync_login_finish") return makeStatus();
      return null;
    });
    await signInAgain(dialog);
    expect(await within(dialog()).findByRole("button", { name: "Turn on sync" })).toBeInTheDocument();
    expect(invokeMock).not.toHaveBeenCalledWith("sync_enable");
  });

  async function signInAgain(dialog: () => HTMLElement) {
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    await userEvent.type(await within(dialog()).findByLabelText(/Password for/), "hunter22");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Sign in/ }));
  }

  it("starts on the account step with the email locked and finishes after sign-in", async () => {
    setup({ serverUrl: "https://relay.example.com", email: "user@example.com", status: makeStatus({ phase: "auth_expired", syncEnabled: true }) });
    const { dialog } = renderWizard("sign-in");
    expect(within(dialog()).getByText("Sign in again")).toBeInTheDocument();
    const email = within(dialog()).getByLabelText("Email");
    expect(email).toHaveValue("user@example.com");
    expect(email).toBeDisabled();
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_login_begin") return { saltMismatch: false };
      if (cmd === "sync_login_finish") return makeStatus({ phase: "auth_expired", syncEnabled: true });
      if (cmd === "sync_enable") return makeStatus({ syncEnabled: true });
      return null;
    });
    await signInAgain(dialog);
    expect(await within(dialog()).findByText("You're signed in")).toBeInTheDocument();
    expect(invokeMock).toHaveBeenCalledWith("sync_enable");
  });

  it("says what another account keeps before sync starts again", async () => {
    setup({ serverUrl: "https://relay.example.com", email: "user@example.com", status: makeStatus({ phase: "auth_expired", syncEnabled: true }) });
    const { dialog } = renderWizard("sign-in");
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_login_begin") return { saltMismatch: false };
      if (cmd === "sync_login_finish") return makeStatus({ phase: "auth_expired", syncEnabled: true });
      if (cmd === "sync_account_switch") return { recordingsLeft: 1 };
      return null;
    });
    await signInAgain(dialog);
    expect(await within(dialog()).findByText(/1 recording isn't on this device/)).toBeInTheDocument();
    expect(within(dialog()).getByRole("button", { name: "Turn on sync" })).toBeEnabled();
    expect(invokeMock).not.toHaveBeenCalledWith("sync_enable");
  });

  it("offers Turn on sync, with the reason, when sync doesn't start again", async () => {
    setup({ serverUrl: "https://relay.example.com", email: "user@example.com", status: makeStatus({ phase: "auth_expired", syncEnabled: true }) });
    const { dialog } = renderWizard("sign-in");
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_login_begin") return { saltMismatch: false };
      if (cmd === "sync_login_finish") return makeStatus({ phase: "auth_expired", syncEnabled: true });
      if (cmd === "sync_enable") throw "database is locked";
      return null;
    });
    await signInAgain(dialog);
    expect(await within(dialog()).findByRole("button", { name: "Turn on sync" })).toBeEnabled();
    expect(within(dialog()).getByText("Your library is busy. Try again in a moment.")).toBeInTheDocument();
    expect(within(dialog()).queryByText("You're signed in")).not.toBeInTheDocument();
  });

  it("waits for approval when the device was removed meanwhile", async () => {
    setup({ serverUrl: "https://relay.example.com", email: "user@example.com", status: makeStatus({ phase: "auth_expired", syncEnabled: true }) });
    const { dialog } = renderWizard("sign-in");
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_login_begin") return { saltMismatch: false };
      if (cmd === "sync_login_finish") return makeStatus({ roster: [{ ...SELF, pending: true }, PEER] });
      return null;
    });
    await signInAgain(dialog);
    expect(await within(dialog()).findByText("Approve this device")).toBeInTheDocument();
    expect(invokeMock).not.toHaveBeenCalledWith("sync_enable");
  });

  it("starts sync after the recovery code, before offering a new password", async () => {
    setup({ serverUrl: "https://relay.example.com", email: "user@example.com", status: makeStatus({ phase: "auth_expired", syncEnabled: true }) });
    const { dialog } = renderWizard("sign-in");
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_login_begin") return { saltMismatch: false };
      if (cmd === "sync_recover") return makeStatus({ phase: "auth_expired", syncEnabled: true });
      if (cmd === "sync_enable") return makeStatus({ syncEnabled: true });
      return null;
    });
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    await userEvent.click(await within(dialog()).findByRole("button", { name: /Forgot your password/ }));
    await userEvent.type(
      within(dialog()).getByLabelText("Recovery code"),
      "ABCD-EFGH-IJKL-MNOP-QRST-UVWX-YZ23-4567",
    );
    await userEvent.click(within(dialog()).getByRole("button", { name: /^Recover/ }));
    expect(await within(dialog()).findByText("Set a new password")).toBeInTheDocument();
    expect(useAppStore.getState().syncStatus?.phase).toBe("connected");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Keep/ }));
    expect(await within(dialog()).findByText("You're signed in")).toBeInTheDocument();
    expect(invokeMock.mock.calls.filter(([cmd]) => cmd === "sync_enable")).toHaveLength(1);
  });
});

describe("SyncSetupWizard — declined, the list after a recovery, and the salt screen", () => {
  it("a declined request is said once, with Ask again", async () => {
    setup({
      serverUrl: "https://relay.example.com",
      email: "user@example.com",
      status: makeStatus({ roster: [{ ...SELF, pending: true }, PEER] }),
    });
    const { dialog } = renderWizard();
    act(() => {
      useAppStore.setState({ syncStatus: makeStatus({ roster: [PEER], declined: true }) });
    });
    expect(
      within(dialog()).getByText("Your request was declined on another device"),
    ).toBeInTheDocument();
    expect(within(dialog()).queryByText(/doesn't list this device/)).not.toBeInTheDocument();
    await userEvent.click(within(dialog()).getByRole("button", { name: "Ask again" }));
    expect(within(dialog()).getByLabelText("Email")).toHaveValue("user@example.com");
  });

  it("taking the list after a recovery code starts sync before offering a new password", async () => {
    setup({
      serverUrl: "https://relay.example.com",
      email: "user@example.com",
      status: makeStatus({ phase: "auth_expired", syncEnabled: true }),
    });
    const { dialog } = renderWizard("sign-in");
    let accepted = false;
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_login_begin") return { saltMismatch: false };
      if (cmd === "sync_refused_device_list")
        return {
          devices: [{ name: "Mac Studio", fingerprint: "A", mark: "known" }],
          missing: [],
          savedMembersKnown: true,
          bringsBackRemoved: false,
          otherKey: false,
        };
      if (cmd === "sync_accept_device_list") {
        accepted = true;
        return null;
      }
      if (cmd === "sync_recover") {
        if (!accepted)
          throw "The device list on your Relay is older than the one this device last checked.";
        return makeStatus({ phase: "auth_expired", syncEnabled: true });
      }
      if (cmd === "sync_enable") return makeStatus({ syncEnabled: true });
      return null;
    });
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    await userEvent.click(await within(dialog()).findByRole("button", { name: /Forgot your password/ }));
    await userEvent.type(
      within(dialog()).getByLabelText("Recovery code"),
      "ABCD-EFGH-IJKL-MNOP-QRST-UVWX-YZ23-4567",
    );
    await userEvent.click(within(dialog()).getByRole("button", { name: /^Recover/ }));
    await userEvent.click(
      await within(dialog()).findByRole("button", { name: "It was restored. Use this list" }),
    );
    expect(await within(dialog()).findByText("Set a new password")).toBeInTheDocument();
    expect(invokeMock.mock.calls.filter(([cmd]) => cmd === "sync_recover")).toHaveLength(2);
    expect(invokeMock).not.toHaveBeenCalledWith("sync_login_finish", expect.anything());
    // Sync was started (release's after-recovery step) before the new-password screen.
    expect(invokeMock.mock.calls.filter(([cmd]) => cmd === "sync_enable")).toHaveLength(1);
    expect(useAppStore.getState().syncStatus?.phase).toBe("connected");
  });

  it("a failed Forget on the salt screen says why, on that screen", async () => {
    setup({
      serverUrl: "https://relay.example.com",
      relayConn: OK_CONN("https://relay.example.com"),
    });
    const { dialog } = renderWizard("join");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_login_begin") return { saltMismatch: true };
      if (cmd === "sync_forget_account") throw "Couldn't read this device's saved accounts.";
      return null;
    });
    await userEvent.type(within(dialog()).getByLabelText("Email"), "user@example.com");
    await userEvent.click(within(dialog()).getByRole("button", { name: /Continue/ }));
    expect(await within(dialog()).findByText("Stopped for your safety")).toBeInTheDocument();
    await userEvent.click(
      within(dialog()).getByRole("button", { name: "The Relay was set up again" }),
    );
    await userEvent.click(
      within(dialog()).getByRole("button", { name: "Forget this account on this device" }),
    );
    expect(await within(dialog()).findByText("Couldn't start signing in")).toBeInTheDocument();
    expect(
      within(dialog()).getByText("Couldn't read this device's saved accounts."),
    ).toBeInTheDocument();
    expect(within(dialog()).getByText("Stopped for your safety")).toBeInTheDocument();
  });
});
