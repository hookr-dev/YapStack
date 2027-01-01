import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  tauriCommandsMock,
  tauriCoreMock,
  tauriDpiMock,
  tauriEventMock,
  tauriOpenerMock,
  tauriSqlMock,
  tauriWebviewWindowMock,
  tauriWindowMock,
} from "@/test/tauri-mocks";
import { invoke } from "@tauri-apps/api/core";
import { useAppStore } from "@/stores/appStore";
import type { SyncStatus } from "@/lib/sync";
import type {
  RecoveryCodeNotice,
  RecoveryCodeOutcome,
  RecoveryCodeStatusDto,
  RecoveryCodeStop,
} from "@/lib/types";
import { SyncTab } from "./SyncTab";
import { forgetRemembered } from "./useRecoveryCode";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@tauri-apps/plugin-opener", () => tauriOpenerMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

const invokeMock = vi.mocked(invoke);

const CODE = "K7QMR2XJWD4TNB6HP3VZ8C5FLQ2YGA7S";
const SHOWN = "K7QM-R2XJ-WD4T-NB6H-P3VZ-8C5F-LQ2Y-GA7S";
const UNCONFIRMED: RecoveryCodeOutcome = { outcome: "unknown", why: { reason: "unreachable" } };

/** The commands as the app has them: a waiting code, and a scripted answer to each switch. */
let app: {
  status: Partial<RecoveryCodeStatusDto>;
  statusStop: RecoveryCodeStop | null;
  makeStops: RecoveryCodeStop[];
  outcomes: RecoveryCodeOutcome[];
};
const calls = (name: string) => invokeMock.mock.calls.filter(([cmd]) => cmd === name);

function syncStatus(overrides: Partial<SyncStatus> = {}): SyncStatus {
  return {
    phase: "connected",
    serverUrl: "https://relay.example.com",
    email: "user@example.com",
    deviceFingerprint: "AAAABBBBCCCCDDDD",
    roster: [
      { fingerprint: "AAAABBBBCCCCDDDD", isSelf: true, pending: false, label: "Mac", platform: "macos" },
    ],
    vaultKeyEpoch: 0,
    rosterFingerprint: "EEEEFFFFGGGGHHHH",
    syncEnabled: true,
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

function show(overrides?: Partial<SyncStatus>) {
  useAppStore.setState({
    syncStatus: syncStatus(overrides),
    relayConn: { kind: "idle" },
    settingsRequest: null,
    refreshSyncStatus: vi.fn().mockResolvedValue(undefined),
  });
  return render(<SyncTab />);
}

beforeEach(() => {
  vi.clearAllMocks();
  forgetRemembered();
  app = { status: {}, statusStop: null, makeStops: [], outcomes: [] };
  invokeMock.mockImplementation(async (cmd) => {
    switch (cmd) {
      case "sync_recovery_code_status":
        if (app.statusStop) throw app.statusStop;
        return {
          biometrics: true,
          problem: null,
          changedAt: null,
          waiting: false,
          lastCode: null,
          notice: null,
          ...app.status,
        } satisfies RecoveryCodeStatusDto;
      case "sync_make_recovery_code": {
        const stop = app.makeStops.shift();
        if (stop) throw stop;
        app.status.waiting = true;
        app.status.lastCode ??= "neverSent";
        return { recoveryCode: CODE };
      }
      case "sync_activate_recovery_code": {
        const result = app.outcomes.shift() ?? { outcome: "active" };
        const waits = result.outcome === "unknown" || (result.outcome === "notActive" && result.canRetry);
        app.status.waiting = waits;
        app.status.lastCode =
          result.outcome === "unknown" ? "unconfirmed" : waits ? "neverSent" : null;
        return result;
      }
      case "sync_cancel_recovery_code":
        app.status.waiting = false;
        if (app.status.lastCode === "neverSent") app.status.lastCode = null;
        return null;
      case "sync_dismiss_recovery_code_notice":
        app.status.notice = null;
        return null;
      default:
        return null;
    }
  });
});
afterEach(cleanup);

const click = async (name: string) =>
  userEvent.click(await screen.findByRole("button", { name }));
const dialog = (name: string) => screen.findByRole("dialog", { name });

async function makeCode() {
  await waitFor(() =>
    expect(screen.getByRole("button", { name: "Replace recovery code" })).toBeEnabled(),
  );
  await click("Replace recovery code");
  await click("Use Touch ID");
  await dialog("Save your new code");
}
async function switchCodes() {
  await makeCode();
  await click("I saved it");
  await userEvent.type(await screen.findByLabelText(/Last 4 characters/), "ga7s{Enter}");
}

describe("the recovery code's row", () => {
  it("says which code the account has", async () => {
    show();
    expect(await screen.findByText("Yours is from when you signed up.")).toBeInTheDocument();
    cleanup();
    app.status.changedAt = "2026-12-12T10:00:00Z";
    show();
    expect(await screen.findByText(/^Replaced on .*2026/)).toBeInTheDocument();
  });

  it.each<[RecoveryCodeStop, string, boolean]>([
    [{ reason: "relayNeedsUpdate" }, "Your Relay needs an update first.", false],
    [{ reason: "signedOut" }, "Your sign-in expired. Sign in again to replace the code.", false],
    [{ reason: "notApproved" }, "Only a device that's approved on your account can do this.", false],
    [{ reason: "unreachable" }, "Your Relay couldn't be reached.", true],
    [{ reason: "tooManyTries" }, "Your Relay got too many requests. Wait a few minutes.", true],
    [{ reason: "failed", message: "Your Relay sent an answer that can't be read." }, "Your Relay sent an answer that can't be read.", true],
  ])("while the Relay can't say, %o offers no Replace", async (stop, text, retry) => {
    app.status.problem = stop;
    show();
    expect(await screen.findByText(text)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Replace recovery code" })).toBeNull();
    const again = screen.queryByRole("button", { name: "Try again to check the recovery code" });
    expect(!!again).toBe(retry);
    if (again) {
      app.status.problem = null;
      await userEvent.click(again);
      expect(await screen.findByRole("button", { name: "Replace recovery code" })).toBeEnabled();
    }
  });

  // The status is the app's own question: it doesn't ask for the password storage again.
  it("Try again asks for the password storage first", async () => {
    app.status.problem = { reason: "failed", message: "This device's saved sign-in couldn't be read." };
    show();
    const again = await screen.findByRole("button", {
      name: "Try again to check the recovery code",
    });
    invokeMock.mockClear();
    app.status.problem = null;
    await userEvent.click(again);
    expect(await screen.findByRole("button", { name: "Replace recovery code" })).toBeEnabled();
    const asked = invokeMock.mock.calls.map(([cmd]) => cmd);
    expect(asked).toContain("sync_try_storage_again");
    expect(asked.indexOf("sync_try_storage_again")).toBeLessThan(
      asked.indexOf("sync_recovery_code_status"),
    );
  });

  it.each<[RecoveryCodeStop, string]>([
    [{ reason: "signedOut" }, "Your sign-in expired. Sign in again to replace the code."],
    [{ reason: "failed", message: "Couldn't open the keychain." }, "Couldn't open the keychain."],
  ])("says why there is no status at all: %o", async (stop, text) => {
    app.statusStop = stop;
    show();
    expect(await screen.findByText(text)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Replace recovery code" })).toBeNull();
  });

  it.each<[RecoveryCodeStop | null, string, string | null]>([
    [null, "Your last switch didn't reach your Relay, so make a new code.", "Replace recovery code"],
    [{ reason: "unreachable" }, "Your Relay couldn't be reached.", "Try again to check the recovery code"],
    [{ reason: "signedOut" }, "Sign in again to find out which one works.", null],
    [{ reason: "relayNeedsUpdate" }, "Your Relay needs an update first.", null],
  ])("after a restart with an unconfirmed code (%o) says to keep the codes", async (problem, why, button) => {
    app.status = { lastCode: "unconfirmed", problem };
    show();
    expect(await screen.findByText(`Keep the codes you saved. ${why}`)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Try again to switch recovery codes" })).toBeNull();
    if (button) expect(screen.getByRole("button", { name: button })).toBeEnabled();
    else expect(screen.queryByRole("button", { name: /recovery code/ })).toBeNull();
  });

  it("can be used again after the device was removed and approved with the dialog open", async () => {
    show();
    await screen.findByText(/signed up/);
    await click("Replace recovery code");
    await dialog("Replace recovery code");
    act(() => useAppStore.setState({ syncStatus: syncStatus({ removed: true }) }));
    expect(screen.queryByRole("dialog")).toBeNull();
    act(() => useAppStore.setState({ syncStatus: syncStatus() }));
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "Replace recovery code" })).toBeEnabled(),
    );
  });

  it("asks again after an outage only when sync gets through, not while the Relay stays down", async () => {
    app.status.problem = { reason: "unreachable" };
    show({ lastSuccess: "2026-12-28T10:00:00Z" });
    await screen.findByText("Your Relay couldn't be reached.");
    const poll = (overrides: Partial<SyncStatus>) =>
      act(async () => useAppStore.setState({ syncStatus: syncStatus(overrides) }));
    const asks = () => calls("sync_recovery_code_status").length;
    const before = asks();
    for (let i = 0; i < 5; i++) await poll({ lastSuccess: "2026-12-28T10:00:00Z", lastError: `${i}` });
    expect(asks()).toBe(before);

    // Sync got through, but this ask didn't. The next success is the next reason to ask.
    await poll({ lastSuccess: "2026-12-28T10:01:00Z" });
    await poll({ lastSuccess: "2026-12-28T10:01:00Z" });
    expect(asks()).toBe(before + 1);

    app.status.problem = null;
    await poll({ lastSuccess: "2026-12-28T10:01:30Z" });
    expect(await screen.findByText("Yours is from when you signed up.")).toBeInTheDocument();
    expect(asks()).toBe(before + 2);
    await poll({ lastSuccess: "2026-12-28T10:02:00Z" });
    expect(asks()).toBe(before + 2);
  });

  it("isn't there on a device that waits for approval", () => {
    show({
      roster: [
        { fingerprint: "AAAABBBBCCCCDDDD", isSelf: true, pending: true, label: null, platform: null },
      ],
    });
    expect(screen.queryByText("Recovery code")).toBeNull();
    expect(calls("sync_recovery_code_status")).toHaveLength(0);
  });
});

describe("the owner check", () => {
  it("asks for the password where no fingerprint counts", async () => {
    app.status.biometrics = false;
    app.makeStops = [{ reason: "wrongPassword" }];
    show();
    await screen.findByText(/signed up/);
    await click("Replace recovery code");
    expect(screen.queryByText(/fingerprint/)).toBeNull();
    await userEvent.type(screen.getByLabelText("Your account password"), "secret{Enter}");
    expect(await screen.findByText("That isn't your account password. Try again.")).toBeInTheDocument();
    await click("Make a new code");
    await dialog("Save your new code");
    expect(calls("sync_make_recovery_code").map(([, args]) => args)).toEqual([
      { password: "secret" },
      { password: "secret" },
    ]);
  });

  it("stays on the password once the fingerprint stopped counting", async () => {
    app.makeStops = [{ reason: "passwordNeeded" }, { reason: "wrongPassword" }];
    show();
    await screen.findByText(/signed up/);
    await click("Replace recovery code");
    await click("Use Touch ID");
    await userEvent.type(await screen.findByLabelText("Your account password"), "x{Enter}");
    await screen.findByText("That isn't your account password. Try again.");
    expect(screen.getByLabelText("Your account password")).toBeInTheDocument();
  });

  it.each<[RecoveryCodeStop, string]>([
    [{ reason: "checkNotPassed" }, "The check didn't pass. Try again, or use your account password."],
    [{ reason: "keyMismatch" }, "This device can't make a code that works for your account. Use another of your devices."],
    [{ reason: "unreachable" }, "Your Relay couldn't be reached."],
  ])("says why no code was made: %o", async (stop, text) => {
    app.makeStops = [stop];
    show();
    await screen.findByText(/signed up/);
    await click("Replace recovery code");
    await click("Use Touch ID");
    expect(await screen.findByText(text)).toBeInTheDocument();
    await userEvent.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});

describe("replacing the code", () => {
  it("shows it as not active, then switches once its end is typed back", async () => {
    show();
    await makeCode();
    const save = await dialog("Save your new code");
    expect(within(save).getByText(SHOWN)).toBeInTheDocument();
    expect(within(save).getByText("Not active yet")).toBeInTheDocument();
    expect(within(save).getByText("Keep older codes until you switch.")).toBeInTheDocument();

    await click("I saved it");
    const step = await dialog("Switch to the new code");
    expect(within(step).queryByText(SHOWN)).toBeNull();
    const field = within(step).getByLabelText(/Last 4 characters/);
    expect(field).toHaveFocus();
    await userEvent.type(field, "AAAA{Enter}");
    expect(within(step).getByText(/That doesn't match/)).toBeInTheDocument();
    expect(calls("sync_activate_recovery_code")).toHaveLength(0);

    await userEvent.clear(field);
    await userEvent.type(field, "ga7s{Enter}");
    const done = await dialog("Your new code is active");
    expect(within(done).getByRole("heading")).toHaveFocus();
    await click("Done");
    expect(calls("sync_cancel_recovery_code")).toHaveLength(0);
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "Replace recovery code" })).toHaveFocus(),
    );
  });

  it("takes the whole code pasted back", async () => {
    show();
    await makeCode();
    await click("I saved it");
    await userEvent.click(await screen.findByLabelText(/Last 4 characters/));
    await userEvent.paste(SHOWN);
    expect(screen.getByRole("button", { name: "Switch codes" })).toBeEnabled();
  });

  it("copies only when asked, and stores the code nowhere", async () => {
    const user = userEvent.setup();
    const write = vi.spyOn(navigator.clipboard, "writeText");
    show();
    await makeCode();
    expect(write).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "Copy recovery code" }));
    expect(write).toHaveBeenCalledWith(CODE);
    expect(screen.getByRole("button", { name: "Copied" })).toBeInTheDocument();
    expect(JSON.stringify(useAppStore.getState())).not.toContain(CODE);
    expect(JSON.stringify({ ...localStorage, ...sessionStorage })).not.toContain(CODE);
  });

  it("closing before the switch asks first, and can go back to the code", async () => {
    show();
    await makeCode();
    await userEvent.keyboard("{Escape}");
    await dialog("Discard the new code?");
    expect(calls("sync_cancel_recovery_code")).toHaveLength(0);
    await click("Go back");
    expect(await screen.findByText(SHOWN)).toBeInTheDocument();
    await click("Close");
    await click("Discard new code");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(calls("sync_cancel_recovery_code")).toHaveLength(1);
    expect(calls("sync_activate_recovery_code")).toHaveLength(0);
  });

  it("can't be closed while the switch is under way", async () => {
    let answer!: (o: RecoveryCodeOutcome) => void;
    show();
    await makeCode();
    const others = invokeMock.getMockImplementation()!;
    invokeMock.mockImplementation((cmd, args) =>
      cmd === "sync_activate_recovery_code"
        ? new Promise((resolve) => (answer = resolve))
        : others(cmd, args),
    );
    await click("I saved it");
    await userEvent.type(await screen.findByLabelText(/Last 4 characters/), "GA7S{Enter}");
    await userEvent.keyboard("{Escape}");
    await dialog("Switch to the new code");
    await act(async () => answer({ outcome: "active" }));
    await dialog("Your new code is active");
  });
});

describe("what became of the code", () => {
  it.each<[string, RecoveryCodeOutcome, string, RegExp]>([
    ["another device was first", { outcome: "replaced", device: "Office PC", thisDevice: false }, "The new code won't work", /^Office PC switched to a different code first\. Keep that one/],
    ["an unlisted device was first", { outcome: "replaced", device: null, thisDevice: false }, "The new code won't work", /^Another device switched to a different code first/],
    ["an earlier code from here was first", { outcome: "replaced", device: "Mac", thisDevice: true }, "The new code won't work", /^A code you made earlier on this device is already active/],
    ["not approved", { outcome: "notActive", why: { reason: "notApproved" }, canRetry: false }, "The new code won't work", /^Throw this one away and keep what you had before/],
    ["another key", { outcome: "notActive", why: { reason: "keyMismatch" }, canRetry: false }, "The new code won't work", /Use another of your devices/],
    // The code from before went with the old key, so nobody is told to keep it.
    ["key changed", { outcome: "notActive", why: { reason: "keyChanged" }, canRetry: false }, "The new code won't work", /^Your encryption key was changed on another device\. Make a new code\.$/],
    ["no code", { outcome: "notActive", why: { reason: "noCode" }, canRetry: false }, "The new code won't work", /cleared before you switched/],
    ["not sent", { outcome: "notActive", why: { reason: "unreachable" }, canRetry: true }, "The new code isn't active yet", /Keep all your codes until you've switched/],
    ["no answer", UNCONFIRMED, "Keep all your codes for now", /the new code or an older one could be/],
    ["signed out", { outcome: "unknown", why: { reason: "signedOut" } }, "Keep all your codes for now", /Sign in again, then come back here/],
    ["nothing left to send", { outcome: "unknown", why: { reason: "noCode" } }, "Keep all your codes for now", /can't be sent again, so make another/],
  ])("%s", async (_name, outcome, title, text) => {
    app.outcomes = [outcome];
    show();
    await switchCodes();
    expect(await dialog(title)).toHaveAccessibleDescription(text);
  });

  describe("when the key was changed meanwhile, no code works", () => {
    const changed: RecoveryCodeOutcome = {
      outcome: "notActive",
      why: { reason: "keyChanged" },
      canRetry: false,
    };
    const another = () => screen.getByRole("button", { name: "Make another code" });

    it("leads to another code", async () => {
      app.outcomes = [changed];
      show();
      await switchCodes();
      const step = await dialog("The new code won't work");
      expect(another()).toHaveFocus();
      expect(another()).toHaveAttribute("data-variant", "default");
      expect(screen.getByRole("button", { name: "Done" })).toHaveAttribute("data-variant", "outline");
      // Focus passes over the title, so the button says what happened.
      expect(another()).toHaveAccessibleDescription(
        /won't work.*Your encryption key was changed on another device/,
      );
      expect(step).toBeInTheDocument();
      await userEvent.keyboard("{Enter}");
      await dialog("Replace recovery code");
    });

    it("also when trying again finds it out", async () => {
      app.outcomes = [
        { outcome: "notActive", why: { reason: "unreachable" }, canRetry: true },
        changed,
      ];
      show();
      await switchCodes();
      await dialog("The new code isn't active yet");
      await click("Try again");
      await dialog("The new code won't work");
      expect(another()).toHaveFocus();
    });

    it("the other reasons keep Done as the main button", async () => {
      app.outcomes = [{ outcome: "notActive", why: { reason: "noCode" }, canRetry: false }];
      show();
      await switchCodes();
      const step = await dialog("The new code won't work");
      expect(within(step).getByRole("heading")).toHaveFocus();
      expect(another()).toHaveAttribute("data-variant", "outline");
      expect(screen.getByRole("button", { name: "Done" })).toHaveAttribute("data-variant", "default");
    });
  });

  it("keeps technical text behind Details", async () => {
    app.outcomes = [
      { outcome: "notActive", why: { reason: "failed", message: "crypto error: AEAD" }, canRetry: false },
    ];
    show();
    await switchCodes();
    await dialog("The new code won't work");
    expect(screen.queryByText("crypto error: AEAD")).toBeNull();
    await click("Details");
    expect(screen.getByText("crypto error: AEAD")).toBeInTheDocument();
  });

  it("keeps the technical text when the same code can be tried again", async () => {
    app.outcomes = [
      { outcome: "notActive", why: { reason: "failed", message: "database is locked" }, canRetry: true },
    ];
    show();
    await switchCodes();
    await dialog("The new code isn't active yet");
    await click("Details");
    expect(screen.getByText("database is locked")).toBeInTheDocument();
  });

  it("tries the same code again when it wasn't sent", async () => {
    app.outcomes = [{ outcome: "notActive", why: { reason: "unreachable" }, canRetry: true }];
    show();
    await switchCodes();
    await dialog("The new code isn't active yet");
    await click("Try again");
    await dialog("Your new code is active");
    expect(calls("sync_make_recovery_code")).toHaveLength(1);
  });

  it("says so each time trying again changes nothing", async () => {
    app.outcomes = [UNCONFIRMED, UNCONFIRMED, UNCONFIRMED];
    show();
    await switchCodes();
    await dialog("Keep all your codes for now");
    expect(screen.queryByRole("alert")).toBeNull();
    await click("Try again");
    const said = await screen.findByRole("alert");
    expect(said).toHaveTextContent("Tried again, but nothing changed.");
    await click("Try again");
    await waitFor(() => expect(screen.getByRole("alert")).not.toBe(said));
  });

  it("doesn't say nothing changed when the reason did", async () => {
    app.outcomes = [UNCONFIRMED, { outcome: "unknown", why: { reason: "signedOut" } }];
    show();
    await switchCodes();
    await dialog("Keep all your codes for now");
    await click("Try again");
    await screen.findByText(/Sign in again, then come back here/);
    expect(screen.queryByText("Tried again, but nothing changed.")).toBeNull();
  });

  it("keeps saying to keep both codes until a clear answer, even after leaving the page", async () => {
    app.outcomes = [UNCONFIRMED];
    const page = show();
    await switchCodes();
    await dialog("Keep all your codes for now");
    await click("Later");
    expect(await screen.findByText(/^Keep the codes you saved\./)).toBeInTheDocument();
    expect(calls("sync_cancel_recovery_code")).toHaveLength(0);
    expect(screen.queryByRole("button", { name: "Replace recovery code" })).toBeNull();

    page.unmount();
    show();
    expect(await screen.findByText(/^Keep the codes you saved\./)).toBeInTheDocument();
    await click("Try again to switch recovery codes");
    await dialog("Your new code is active");
    await click("Done");
    expect(await screen.findByRole("button", { name: "Replace recovery code" })).toBeInTheDocument();
  });

  it("keeps offering Try again while the Relay can't be reached", async () => {
    app.outcomes = [UNCONFIRMED];
    app.status.problem = null;
    show();
    await switchCodes();
    await dialog("Keep all your codes for now");
    app.status.problem = { reason: "unreachable" };
    await click("Later");
    await waitFor(() => expect(calls("sync_recovery_code_status").length).toBeGreaterThan(1));
    expect(screen.getByText(/^Keep the codes you saved\. Your Relay hasn't/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Try again to switch recovery codes" })).toBeEnabled();
  });

  it("replaces a code whose switch never arrived", async () => {
    app.status.lastCode = "unconfirmed";
    show();
    await screen.findByText(/^Keep the codes you saved\./);
    await makeCode();
    await click("I saved it");
    expect(await dialog("Switch to the new code")).toHaveAccessibleDescription(
      "Older codes stop working when you switch.",
    );
    await userEvent.type(screen.getByLabelText(/Last 4 characters/), "ga7s{Enter}");
    expect(await dialog("Your new code is active")).toHaveAccessibleDescription(
      "Older codes no longer work, so you can throw them away.",
    );
    await click("Done");
    await waitFor(() => expect(screen.queryByText(/^Keep the codes/)).toBeNull());
  });

  it("never offers to switch to another code that was left before it was saved", async () => {
    app.outcomes = [{ outcome: "unknown", why: { reason: "noCode" } }];
    const page = show();
    await switchCodes();
    await dialog("Keep all your codes for now");
    await click("Make another code");
    await click("Use Touch ID");
    await dialog("Save your new code");
    page.unmount();
    show();
    await screen.findByText(/^Keep the codes you saved\. Your last switch didn't/);
    expect(screen.queryByRole("button", { name: "Try again to switch recovery codes" })).toBeNull();
    expect(screen.getByRole("button", { name: "Replace recovery code" })).toBeEnabled();
    expect(calls("sync_activate_recovery_code")).toHaveLength(1);
  });

  it("never says the old code works after an unconfirmed switch, whatever stops the next try", async () => {
    app.outcomes = [
      UNCONFIRMED,
      { outcome: "unknown", why: { reason: "signedOut" } },
    ];
    show();
    await switchCodes();
    await dialog("Keep all your codes for now");
    await click("Try again");
    expect(await screen.findByText(/Sign in again, then come back here/)).toBeInTheDocument();
    expect(screen.queryByText(/old code/i)).toBeNull();
  });
});

describe("leaving while the switch is under way", () => {
  /** Holds back the Relay's answer to the switch. */
  function slowSwitch() {
    const others = invokeMock.getMockImplementation()!;
    const answers: ((outcome: RecoveryCodeOutcome) => void)[] = [];
    invokeMock.mockImplementation((cmd, args) => {
      if (cmd !== "sync_activate_recovery_code") return others(cmd, args);
      app.status.lastCode = "unconfirmed";
      return new Promise((resolve) => answers.push(resolve));
    });
    return async (outcome: RecoveryCodeOutcome, waiting = false) => {
      app.status.waiting = waiting;
      app.status.lastCode =
        outcome.outcome === "unknown" ? "unconfirmed" : waiting ? "neverSent" : null;
      await act(async () => answers.shift()!(outcome));
    };
  }
  async function leaveAndReturn() {
    const page = show();
    await switchCodes();
    page.unmount();
    show();
    await screen.findByText(/^Keep the codes you saved\./);
  }

  it("keeps the code and both options open until the answer", async () => {
    slowSwitch();
    await leaveAndReturn();
    act(() => void window.dispatchEvent(new Event("focus")));
    await waitFor(() => expect(calls("sync_recovery_code_status").length).toBeGreaterThan(2));
    expect(calls("sync_cancel_recovery_code")).toHaveLength(0);
    expect(screen.queryByText(/isn't active/)).toBeNull();
  });

  it.each<[string, RecoveryCodeOutcome, boolean, string, RegExp]>([
    ["active", { outcome: "active" }, false, "Your new recovery code is active", /Older codes no longer work/],
    ["replaced", { outcome: "replaced", device: "Office PC", thisDevice: false }, false, "The last recovery code you made here isn't active", /switched to a different code\s+first\. Keep that one and throw the last one away\.$/],
    ["replaced from here", { outcome: "replaced", device: "Mac", thisDevice: true }, false, "The last recovery code you made here isn't active", /Keep that one and throw the last one away\.$/],
    ["not active", { outcome: "notActive", why: { reason: "notApproved" }, canRetry: false }, false, "The last recovery code you made here isn't active", /keep what you had before/],
    ["not sent", { outcome: "notActive", why: { reason: "unreachable" }, canRetry: true }, true, "The last recovery code you made here isn't active", /keep what you had before/],
  ])("the page corrects itself once the answer is in: %s", async (_name, outcome, waiting, title, body) => {
    const answer = slowSwitch();
    await leaveAndReturn();
    await answer(outcome, waiting);
    expect(await screen.findByText(title)).toBeInTheDocument();
    expect(screen.getByText(body)).toBeInTheDocument();
    expect(screen.queryByText(/^Keep the codes you saved\./)).toBeNull();
    expect(await screen.findByRole("button", { name: "Replace recovery code" })).toBeEnabled();
    await click("Dismiss recovery code notice");
    expect(screen.queryByText(title)).toBeNull();
  });

  it("keeps saying to keep both when the answer never came", async () => {
    const answer = slowSwitch();
    await leaveAndReturn();
    await answer(UNCONFIRMED, true);
    expect(screen.getByText(/^Keep the codes you saved\./)).toBeInTheDocument();
    expect(calls("sync_cancel_recovery_code")).toHaveLength(0);
  });

  it("says what happened when the answer came before the page was opened again", async () => {
    const answer = slowSwitch();
    const page = show();
    await switchCodes();
    page.unmount();
    await answer({ outcome: "active" });
    show();
    expect(await screen.findByText("Your new recovery code is active")).toBeInTheDocument();
  });

  it("Try again joins the switch under way instead of sending another", async () => {
    const answer = slowSwitch();
    await leaveAndReturn();
    await click("Try again to switch recovery codes");
    await dialog("Checking your codes");
    expect(calls("sync_activate_recovery_code")).toHaveLength(1);
    await answer({ outcome: "active" });
    await dialog("Your new code is active");
    await click("Done");
    expect(screen.queryByText("Your new recovery code is active")).toBeNull();
  });
});

describe("closing while the codes are checked", () => {
  it.each<[string, RecoveryCodeOutcome, RegExp]>([
    ["active", { outcome: "active" }, /^Your new recovery code is active$/],
    ["no answer", UNCONFIRMED, /^Keep the codes you saved\./],
  ])("closes at once, and the page reports the result: %s", async (_name, outcome, text) => {
    app.outcomes = [UNCONFIRMED];
    show();
    await switchCodes();
    await click("Later");
    const others = invokeMock.getMockImplementation()!;
    let answer!: (o: RecoveryCodeOutcome) => void;
    invokeMock.mockImplementation((cmd, args) =>
      cmd === "sync_activate_recovery_code"
        ? new Promise((resolve) => (answer = resolve))
        : others(cmd, args),
    );
    await click("Try again to switch recovery codes");
    await dialog("Checking your codes");
    await click("Close");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByText(/^Keep the codes you saved\./)).toBeInTheDocument();
    if (outcome.outcome === "active") app.status = {};
    await act(async () => answer(outcome));
    expect(await screen.findByText(text)).toBeInTheDocument();
  });
});

describe("closing while a code is being made", () => {
  function slowMake() {
    const others = invokeMock.getMockImplementation()!;
    let finish!: (made: boolean) => void;
    invokeMock.mockImplementation((cmd, args) =>
      cmd === "sync_make_recovery_code"
        ? new Promise((resolve, reject) => {
            finish = (made) =>
              made ? resolve({ recoveryCode: CODE }) : reject({ reason: "checkNotPassed" });
          })
        : others(cmd, args),
    );
    return (made: boolean) => act(async () => finish(made));
  }
  const start = async () => {
    const page = show();
    await screen.findByText(/signed up/);
    await click("Replace recovery code");
    await click("Use Touch ID");
    return page;
  };

  it.each([true, false])("says it closes when done, and does (code made: %s)", async (made) => {
    const finish = slowMake();
    await start();
    await userEvent.keyboard("{Escape}");
    expect(screen.getByRole("alert")).toHaveTextContent(/^This closes as soon as the check is done/);
    await finish(made);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.queryByText(SHOWN)).toBeNull();
    expect(calls("sync_cancel_recovery_code")).toHaveLength(made ? 1 : 0);
  });

  it("drops a code made after the page was left, which nobody saw", async () => {
    const finish = slowMake();
    const page = await start();
    page.unmount();
    await finish(true);
    expect(calls("sync_cancel_recovery_code")).toHaveLength(1);
  });
});

describe("notices", () => {
  it.each<[RecoveryCodeNotice, string, RegExp]>([
    [{ kind: "changedElsewhere", device: "Office PC", version: 3, keyChanged: false }, "Your recovery code was replaced on Office PC", /remove that device/],
    [{ kind: "changedElsewhere", device: null, version: 3, keyChanged: false }, "Your recovery code was replaced on another device", /change your password/],
    [{ kind: "changedElsewhere", device: "Office PC", version: 3, keyChanged: true }, "Your encryption key and recovery code were changed on Office PC", /remove that device/],
    [{ kind: "changedElsewhere", device: null, version: 3, keyChanged: true }, "Your encryption key and recovery code were changed on another device", /change your password/],
    [{ kind: "wentBack", version: 3 }, "Your Relay went back to an older recovery code", /The code you saved last no longer works, so replace it here/],
    [{ kind: "lastCodeActive", version: 3 }, "Your new recovery code is active", /Older codes no longer work/],
    [{ kind: "earlierCodeActive", version: 3 }, "An earlier recovery code you made here is active", /^Can't tell which it is\? Replace it here\. Otherwise keep that one and throw the others away/],
    [{ kind: "lastCodeNotActive", version: 3 }, "The last recovery code you made here isn't active", /keep what you had before/],
  ])("%o stays until dismissed", async (notice, title, body) => {
    app.status.notice = notice;
    show();
    const card = (await screen.findByText(body)).closest<HTMLElement>("[role=status]")!;
    expect(card).toHaveTextContent(title);
    await click("Dismiss recovery code notice");
    await waitFor(() => expect(screen.queryByText(body)).toBeNull());
    expect(calls("sync_dismiss_recovery_code_notice")).toEqual([
      ["sync_dismiss_recovery_code_notice", { version: 3 }],
    ]);
  });

  it("says a code isn't active that was left before the switch, also when the Relay can't answer", async () => {
    app.status = { lastCode: "neverSent", problem: { reason: "unreachable" } };
    show();
    expect(
      await screen.findByText("The last recovery code you made here isn't active"),
    ).toBeInTheDocument();
    // Only the Relay's answer lets the app settle it.
    expect(screen.queryByRole("button", { name: "Dismiss recovery code notice" })).toBeNull();
  });

  it("a change on another device shows while the last code is unconfirmed", async () => {
    app.status = {
      lastCode: "unconfirmed",
      notice: { kind: "changedElsewhere", device: "Office PC", version: 2, keyChanged: false },
    };
    show();
    await screen.findByText(/^Keep the codes you saved\./);
    expect(screen.getByRole("button", { name: "Dismiss recovery code notice" })).toBeEnabled();
  });

  it("a Relay that went back shows only once no switch is unconfirmed", async () => {
    app.status = { lastCode: "unconfirmed", notice: { kind: "wentBack", version: 2 } };
    show();
    await screen.findByText(/^Keep the codes you saved\./);
    expect(screen.queryByText(/went back to an older/)).toBeNull();
    app.status.lastCode = null;
    act(() => void window.dispatchEvent(new Event("focus")));
    expect(await screen.findByText(/went back to an older/)).toBeInTheDocument();
  });

  it("says a code isn't active when its screen went away before the switch", async () => {
    app.status = { waiting: true, lastCode: "neverSent" };
    show();
    expect(
      await screen.findByText("The last recovery code you made here isn't active"),
    ).toBeInTheDocument();
    await click("Dismiss recovery code notice");
    expect(calls("sync_cancel_recovery_code")).toHaveLength(1);
    expect(screen.queryByText("The last recovery code you made here isn't active")).toBeNull();
  });

  it("one Dismiss is enough for an earlier code and the unsent one it speaks of", async () => {
    app.status = {
      waiting: true,
      lastCode: "neverSent",
      notice: { kind: "earlierCodeActive", version: 2 },
    };
    show();
    await screen.findByText("An earlier recovery code you made here is active");
    await click("Dismiss recovery code notice");
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: "Dismiss recovery code notice" })).toBeNull(),
    );
    expect(screen.queryByText(/you made here/)).toBeNull();
  });

  it("another notice leaves the unsent code to its own", async () => {
    app.status = {
      waiting: true,
      lastCode: "neverSent",
      notice: { kind: "changedElsewhere", device: "Office PC", version: 2, keyChanged: false },
    };
    show();
    await screen.findByText(/^Your recovery code was replaced on/);
    await click("Dismiss recovery code notice");
    expect(
      await screen.findByText("The last recovery code you made here isn't active"),
    ).toBeInTheDocument();
  });

  it("believes the Relay about a code that was sent before the page was reloaded", async () => {
    app.status = { waiting: true, notice: { kind: "lastCodeActive", version: 2 } };
    show();
    expect(await screen.findByText("Your new recovery code is active")).toBeInTheDocument();
  });

  it("leaves the waiting code alone while its dialog is open", async () => {
    show();
    await makeCode();
    act(() => void window.dispatchEvent(new Event("focus")));
    await dialog("Save your new code");
    expect(calls("sync_cancel_recovery_code")).toHaveLength(0);
  });
});
