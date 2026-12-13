import {
  act,
  render,
  screen,
  cleanup,
  waitFor,
  within,
} from "@testing-library/react";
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
  tauriOpenerMock,
} from "@/test/tauri-mocks";
import { useAppStore } from "@/stores/appStore";
import type { SyncStatus, RelayConnState, DeviceRosterEntry } from "@/lib/sync";
import { SETUP_QUESTION } from "./SetupChoices";
import { SyncTab } from "./SyncTab";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@tauri-apps/plugin-opener", () => tauriOpenerMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

function makeStatus(overrides: Partial<SyncStatus> = {}): SyncStatus {
  return {
    phase: "connected",
    serverUrl: "https://relay.example.com",
    email: "user@example.com",
    deviceFingerprint: "AAAABBBBCCCCDDDD",
    roster: [
      { fingerprint: "AAAABBBBCCCCDDDD", isSelf: true, pending: false, label: null, platform: null },
    ],
    vaultKeyEpoch: 0,
    rosterFingerprint: "EEEEFFFFGGGGHHHH",
    syncEnabled: true,
    lastError: null,
    pendingEntries: 0,
    pendingBytes: 0,
    ackedThisSession: 0,
    lastSuccess: new Date().toISOString(),
    pullBehind: 0,
    cryptoQuarantined: 0,
    audioUploadOutstanding: 0,
    audioBackfillOutstanding: 0,
    audioUploadFailed: 0,
    audioUploadedTotal: 0,
    // Healthy default: a backfill walk has covered this device's library at least once.
    // Tests that care about the incomplete-walk caveat opt in explicitly.
    audioBackfillComplete: true,
    ...overrides,
  };
}

/** Drive the component purely from store state; stub the actions so the mount
 *  status-refresh never overwrites the fixture. */
function setup({
  status = null,
  relayConn = { kind: "idle" } as RelayConnState,
  serverUrl = "https://sync.yapstack.app",
  email = null as string | null,
}: {
  status?: SyncStatus | null;
  relayConn?: RelayConnState;
  serverUrl?: string;
  email?: string | null;
} = {}) {
  useAppStore.setState({
    syncConfig: {
      serverUrl,
      syncEnabled: false,
      email,
      deviceFingerprint: null,
    },
    syncStatus: status,
    relayConn,
    settingsRequest: null,
    refreshSyncStatus: vi.fn().mockResolvedValue(undefined),
    probeRelay: vi.fn().mockResolvedValue(undefined),
    resetProbe: vi.fn(),
    setSyncConfig: vi.fn(),
    setSyncStatus: vi.fn(),
  });
}

beforeEach(() => vi.clearAllMocks());
afterEach(() => cleanup());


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

const RELAY_OK: RelayConnState = {
  kind: "ok",
  engineVersion: "0.16.3",
  protocolVersion: 1,
  latencyMs: 42,
  normalizedUrl: "https://relay.example.com",
  versionAdvisory: null,
};

describe("SyncTab — build without the sync feature", () => {
  /** What `refreshSyncStatus` parks in the store when `sync_status` is not a
   *  registered command: phase "error" + Tauri's verbatim rejection string. */
  const missing = () =>
    makeStatus({
      phase: "error",
      email: null,
      syncEnabled: false,
      roster: [],
      lastError: "Command sync_status not found",
    });

  it("renders the not-in-this-build placeholder instead of the setup question", () => {
    setup({ status: missing() });
    render(<SyncTab />);
    expect(screen.getByText("Not in this build")).toBeInTheDocument();
    expect(screen.getByText("docs/self-hosting.md")).toBeInTheDocument();
    expect(screen.queryByText(SETUP_QUESTION)).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Try again" })).not.toBeInTheDocument();
  });

  it("any other failed check says why and can be tried again, above the question", async () => {
    setup({
      status: makeStatus({
        phase: "error",
        email: null,
        syncEnabled: false,
        roster: [],
        lastError: "keychain locked",
      }),
    });
    render(<SyncTab />);
    expect(screen.queryByText("Not in this build")).not.toBeInTheDocument();
    const alert = screen.getByRole("alert");
    expect(within(alert).getByText("Can't check sync")).toBeInTheDocument();
    expect(within(alert).getByText("keychain locked")).toBeInTheDocument();
    expect(screen.getByText(SETUP_QUESTION)).toBeInTheDocument();
    vi.mocked(useAppStore.getState().refreshSyncStatus).mockClear();
    await userEvent.click(within(alert).getByRole("button", { name: "Try again" }));
    expect(useAppStore.getState().refreshSyncStatus).toHaveBeenCalledOnce();
  });
});

describe("SyncTab — not set up", () => {
  it("signed out: asks the question, with nothing to configure", () => {
    setup();
    render(<SyncTab />);
    expect(screen.getByText(SETUP_QUESTION)).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "How to run a Relay" })).toBeInTheDocument();
    for (const title of ["Devices", "Account", "This device"]) {
      expect(screen.queryByText(title)).not.toBeInTheDocument();
    }
  });

  it("yes goes to the Relay of the other device, then to signing in", async () => {
    setup({ serverUrl: "https://relay.example.com", relayConn: RELAY_OK });
    render(<SyncTab />);
    await userEvent.click(screen.getByRole("button", { name: /^Yes, add this computer/ }));
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByText(/On your other device, open Settings > Sync/)).toBeInTheDocument();
    // Answered on the page, so it isn't asked again.
    expect(within(dialog).queryByText(SETUP_QUESTION)).not.toBeInTheDocument();
    await userEvent.click(within(dialog).getByRole("button", { name: /Continue/ }));
    expect(within(dialog).getByRole("heading", { name: "Sign in" })).toBeInTheDocument();
    expect(within(dialog).queryByLabelText("Confirm password")).not.toBeInTheDocument();
  });

  it("no explains what a Relay is, then creates an account", async () => {
    setup({ serverUrl: "https://relay.example.com", relayConn: RELAY_OK });
    render(<SyncTab />);
    await userEvent.click(screen.getByRole("button", { name: /^No, set up sync/ }));
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByText(/A Relay is a small server you run/)).toBeInTheDocument();
    await userEvent.click(within(dialog).getByRole("button", { name: /Continue/ }));
    expect(within(dialog).getByRole("heading", { name: "Create your account" })).toBeInTheDocument();
    expect(within(dialog).getByLabelText("Confirm password")).toBeInTheDocument();
  });

  it("while the first status is on its way, doesn't ask someone who is signed in", () => {
    setup({ email: "user@example.com", serverUrl: "https://relay.example.com" });
    render(<SyncTab />);
    expect(screen.getByText("Checking sync")).toBeInTheDocument();
    expect(screen.queryByText(SETUP_QUESTION)).not.toBeInTheDocument();
  });

  it("sync off with an unreadable device list says why instead of offering Turn on sync", async () => {
    setup({
      email: "user@example.com",
      status: makeStatus({ syncEnabled: false, roster: [], lastError: "relay error 401: token expired" }),
    });
    render(<SyncTab />);
    expect(screen.getByText("Can't check sync")).toBeInTheDocument();
    expect(screen.getByText("relay error 401: token expired")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Turn on sync" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Try again" })).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Sign in" }));
    expect(within(screen.getByRole("dialog")).getByText("Sign in again")).toBeInTheDocument();
  });

  it("a signed-in device with sync off is offered 'Turn on sync'", async () => {
    setup({
      email: "user@example.com",
      status: makeStatus({ syncEnabled: false, roster: [SELF] }),
    });
    render(<SyncTab />);
    expect(screen.getByText("Sync is off")).toBeInTheDocument();
    expect(screen.getByText("user@example.com")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Turn on sync" }));
    // Resumes at the turn-on step, not the intro.
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByRole("button", { name: "Turn on sync" })).toBeInTheDocument();
  });

  it("a device waiting for approval says so and resumes at the approval step", async () => {
    setup({
      email: "user@example.com",
      status: makeStatus({
        syncEnabled: false,
        rosterFingerprint: "EEEEFFFFGGGGHHHH",
        vaultKeyEpoch: 3,
        roster: [{ ...SELF, pending: true }, PEER],
      }),
    });
    render(<SyncTab />);
    expect(screen.getByText("Waiting for approval")).toBeInTheDocument();
    expect(screen.getByText("On Work Laptop, open Settings > Sync and choose Review.")).toBeInTheDocument();
    // It can't manage the account until it's approved.
    for (const name of ["Turn on sync", "Add device", "Change password"]) {
      expect(screen.queryByRole("button", { name })).not.toBeInTheDocument();
    }
    await userEvent.click(screen.getByRole("button", { name: "Show codes" }));
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByText("Approve this device")).toBeInTheDocument();
    expect(within(dialog).getByText("AAAA-BBBB-CCCC-DDDD")).toBeInTheDocument();
    expect(within(dialog).getByText(/Security code EEEE-FFFF-GGGG-HHHH · key v3/)).toBeInTheDocument();
    expect(within(dialog).getByText(/On Work Laptop, open Settings/)).toBeInTheDocument();
  });

  it("a 'sync-setup' deep link opens the wizard on mount and clears itself", async () => {
    setup();
    const setSettingsRequest = vi.fn();
    useAppStore.setState({ settingsRequest: "sync-setup", setSettingsRequest });
    render(<SyncTab />);
    await waitFor(() => expect(screen.getByRole("dialog")).toBeInTheDocument());
    expect(setSettingsRequest).toHaveBeenCalledWith(null);
  });
});

describe("SyncTab — on", () => {
  it("answers in order: sync status, devices, then what can be done", () => {
    setup({ email: "user@example.com", status: makeStatus({ roster: [PEER, SELF], audioUploadedTotal: 2 }) });
    render(<SyncTab />);
    const order = ["Up to date", "Devices", "Mac Studio", "Work Laptop", "Recordings on this device", "Account", "Turn off sync", "Sign out of sync"];
    const nodes = order.map((text) => screen.getByText(text));
    for (let i = 1; i < nodes.length; i++) {
      expect(
        nodes[i - 1].compareDocumentPosition(nodes[i]) & Node.DOCUMENT_POSITION_FOLLOWING,
        `${order[i]} comes after ${order[i - 1]}`,
      ).toBeTruthy();
    }
    expect(screen.getByText("This device · Mac")).toBeInTheDocument();
    expect(screen.queryByText(SETUP_QUESTION)).not.toBeInTheDocument();
  });

  it("says when another device was seen, and claims nothing when that isn't known", () => {
    const threeHoursAgo = new Date(Date.now() - 3 * 3_600_000).toISOString();
    setup({
      email: "user@example.com",
      status: makeStatus({
        roster: [SELF, { ...PEER, lastSeen: threeHoursAgo }, { ...PEER, fingerprint: "ZZZZ", label: "Attic PC", lastSeen: null }],
      }),
    });
    render(<SyncTab />);
    expect(screen.getByText("Windows · Last seen about 3 hours ago")).toBeInTheDocument();
    expect(screen.getByText("Windows")).toBeInTheDocument();
    expect(screen.queryByText(/Last synced/)).not.toBeInTheDocument();
  });

  it("Details shows a device's system, last seen and code", async () => {
    setup({ email: "user@example.com", status: makeStatus({ roster: [SELF, PEER] }) });
    render(<SyncTab />);
    await userEvent.click(screen.getByRole("button", { name: "Details for Work Laptop" }));
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByText("Windows")).toBeInTheDocument();
    expect(within(dialog).getByText("Unknown")).toBeInTheDocument();
    expect(within(dialog).getByText("PPPP-QQQQ-RRRR-SSSS")).toBeInTheDocument();
  });

  const asking = (overrides: Partial<SyncStatus> = {}) =>
    makeStatus({
      rosterFingerprint: "EEEEFFFFGGGGHHHH",
      vaultKeyEpoch: 2,
      roster: [SELF, { ...PEER, pending: true }],
      ...overrides,
    });

  it("a device asking to join is reviewed with both codes before it can be approved", async () => {
    setup({ email: "user@example.com", status: asking() });
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockImplementation(async (cmd: string) =>
      cmd === "sync_approve_device" ? makeStatus({ roster: [SELF, PEER] }) : null,
    );
    render(<SyncTab />);
    // The request doesn't hide how sync is doing.
    expect(screen.getByText("Up to date")).toBeInTheDocument();
    expect(screen.getByText("Wants to join · Windows")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Review Work Laptop" }));
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByText("PPPP-QQQQ-RRRR-SSSS")).toBeInTheDocument();
    expect(within(dialog).getByText(/Security code EEEE-FFFF-GGGG-HHHH · key v2/)).toBeInTheDocument();
    const approve = within(dialog).getByRole("button", { name: "Approve device" });
    expect(approve).toBeDisabled();
    await userEvent.click(within(dialog).getByRole("checkbox"));
    await userEvent.click(approve);
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("sync_approve_device", { fingerprint: PEER.fingerprint }),
    );
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  });

  it("a request to join doesn't hide a problem with sync", () => {
    setup({ email: "user@example.com", status: asking({ lastError: "pull refused" }) });
    render(<SyncTab />);
    expect(screen.getByRole("status")).toHaveTextContent("Sync has a problem");
    expect(screen.getByText("pull refused")).toBeInTheDocument();
  });

  it("a failed approval says why and stays open", async () => {
    setup({ email: "user@example.com", status: asking() });
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === "sync_approve_device") throw "relay error 409: roster changed";
      return null;
    });
    render(<SyncTab />);
    await userEvent.click(screen.getByRole("button", { name: "Review Work Laptop" }));
    const dialog = screen.getByRole("dialog");
    await userEvent.click(within(dialog).getByRole("checkbox"));
    await userEvent.click(within(dialog).getByRole("button", { name: "Approve device" }));
    expect(await within(dialog).findByText("Couldn't approve it")).toBeInTheDocument();
    expect(within(dialog).getByText("relay error 409: roster changed")).toBeInTheDocument();
  });

  it("a device asking to join can be reviewed while sync is off here", () => {
    setup({ email: "user@example.com", status: asking({ syncEnabled: false }) });
    render(<SyncTab />);
    expect(screen.getByRole("button", { name: "Review Work Laptop" })).toBeInTheDocument();
  });

  it("Add device gives the address and email to enter there", async () => {
    setup({ email: "user@example.com", status: makeStatus({ roster: [SELF] }) });
    render(<SyncTab />);
    await userEvent.click(screen.getByRole("button", { name: "Add device" }));
    const sheet = screen.getByRole("dialog");
    expect(within(sheet).getByText("https://relay.example.com")).toBeInTheDocument();
    expect(within(sheet).getByText("user@example.com")).toBeInTheDocument();
    expect(within(sheet).getByText(/Choose Review and compare the codes/)).toBeInTheDocument();
    expect(within(sheet).queryByText(/only works on this computer/)).not.toBeInTheDocument();
  });

  it("Add device warns when the address only works on this computer", async () => {
    setup({ email: "user@example.com", status: makeStatus({ serverUrl: "http://localhost:8787" }) });
    render(<SyncTab />);
    await userEvent.click(screen.getByRole("button", { name: "Add device" }));
    expect(screen.getByText(/only works on this computer/)).toBeInTheDocument();
  });

  it.each<[string, Partial<SyncStatus>, string]>([
    ["Syncing", { phase: "syncing", pendingEntries: 3 }, "3 changes left to send"],
    ["Getting changes from your other devices", { phase: "catching_up", pullBehind: 1 }, "1 change to go"],
    ["2 changes waiting to be sent", { pendingEntries: 2 }, ""],
    ["Starting sync", { lastSuccess: null }, "Checking for changes."],
    ["Up to date", {}, "Synced just now"],
  ])("says '%s'", (title, status, detail) => {
    setup({ email: "user@example.com", status: makeStatus(status) });
    render(<SyncTab />);
    // Announced when it changes; the count beside it is not.
    expect(screen.getByRole("status")).toHaveTextContent(new RegExp(`^${title}$`));
    if (detail) expect(screen.getByText(detail)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Try again" })).not.toBeInTheDocument();
  });

  it("a large upload shows progress, never finished while changes are left", () => {
    setup({
      email: "user@example.com",
      status: makeStatus({ phase: "syncing", pendingEntries: 1, pendingBytes: 4096, ackedThisSession: 9999 }),
    });
    render(<SyncTab />);
    const bar = screen.getByRole("progressbar", { name: "Changes sent" });
    expect(bar.firstElementChild).toHaveStyle({ transform: "translateX(-1%)" });
  });

  describe("Relay unreachable", () => {
    const down = () =>
      makeStatus({ phase: "unreachable", roster: [], lastError: "connection refused" });

    it("shows the reason, and why the device list is empty", () => {
      setup({ email: "user@example.com", status: down() });
      render(<SyncTab />);
      expect(screen.getByText("Can't reach your Relay")).toBeInTheDocument();
      expect(screen.getByText("connection refused")).toBeInTheDocument();
      expect(screen.getByText("Your devices show here once your Relay answers.")).toBeInTheDocument();
    });

    it("Try again asks the Relay, then shows the reason it gives now", async () => {
      setup({ email: "user@example.com", status: down() });
      const { invoke } = await import("@tauri-apps/api/core");
      vi.mocked(invoke).mockImplementation(async (cmd: string) => {
        if (cmd === "sync_probe") throw { kind: "timeout", raw: "timed out after 5 s" };
        return null;
      });
      render(<SyncTab />);
      await userEvent.click(screen.getByRole("button", { name: "Try again" }));
      expect(await screen.findByText("timed out after 5 s")).toBeInTheDocument();
      expect(useAppStore.getState().resetProbe).not.toHaveBeenCalled();
    });

    it("Try again clears an old failed check once the Relay answers", async () => {
      setup({
        email: "user@example.com",
        status: makeStatus(),
        relayConn: { kind: "unreachable", raw: "connection refused" },
      });
      const { invoke } = await import("@tauri-apps/api/core");
      vi.mocked(invoke).mockResolvedValue({});
      render(<SyncTab />);
      await userEvent.click(screen.getByRole("button", { name: "Try again" }));
      await waitFor(() => expect(useAppStore.getState().resetProbe).toHaveBeenCalledOnce());
    });

    it("keeps the devices it knew, and a removal in progress, when the connection drops", async () => {
      setup({ email: "user@example.com", status: makeStatus({ roster: [SELF, PEER] }) });
      render(<SyncTab />);
      await userEvent.click(screen.getByRole("button", { name: "Details for Work Laptop" }));
      await userEvent.click(screen.getByRole("button", { name: "Remove Work Laptop" }));
      await userEvent.type(screen.getByLabelText("Your password"), "hunter22");
      act(() => useAppStore.setState({ syncStatus: down() }));
      expect(screen.getByLabelText("Your password")).toHaveValue("hunter22");
      act(() => useAppStore.setState({ syncStatus: { ...down(), email: "other@example.com" } }));
      expect(screen.queryByText("Work Laptop")).not.toBeInTheDocument();
    });
  });

  it("update needed: the way to update leads, and an error beside it still shows", async () => {
    setup({
      email: "user@example.com",
      status: makeStatus({ capabilityNotice: { kind: "update-required" }, lastError: "pull refused" }),
    });
    const setSettingsRequest = vi.fn();
    useAppStore.setState({ setSettingsRequest });
    render(<SyncTab />);
    expect(screen.getByRole("status")).toHaveTextContent("Update YapStack to keep syncing");
    expect(screen.getAllByText("Update YapStack to keep syncing")).toHaveLength(1);
    expect(screen.getByText("pull refused")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Check for updates" }));
    expect(setSettingsRequest).toHaveBeenCalledWith("about");
  });

  it("unreadable changes can be tried again, and says when that didn't help", async () => {
    setup({ email: "user@example.com", status: makeStatus({ cryptoQuarantined: 3 }) });
    const { invoke } = await import("@tauri-apps/api/core");
    let result: () => unknown = () => 0;
    vi.mocked(invoke).mockImplementation(async (cmd: string) =>
      cmd === "sync_retry_crypto_quarantine" ? result() : null,
    );
    render(<SyncTab />);
    expect(screen.getByText("3 changes can't be read here")).toBeInTheDocument();
    expect(screen.queryByText("Up to date")).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("They still can't be read.")).toBeInTheDocument();
    result = () => {
      throw "vault locked";
    };
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("vault locked")).toBeInTheDocument();
  });

  it("an expired sign-in offers Sign in, which opens the wizard with the email locked", async () => {
    setup({
      email: "user@example.com",
      status: makeStatus({ phase: "auth_expired", roster: [SELF] }),
    });
    render(<SyncTab />);
    expect(screen.getByText(/Your sign-in expired/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Sign in" }));
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByText("Sign in again")).toBeInTheDocument();
    expect(within(dialog).getByLabelText("Email")).toHaveValue("user@example.com");
    expect(within(dialog).getByLabelText("Email")).toBeDisabled();
  });

  it("keeps the sign-in window where it was when the page changes behind it", async () => {
    setup({
      email: "user@example.com",
      status: makeStatus({ phase: "auth_expired", roster: [SELF] }),
    });
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockImplementation(async (cmd: string) =>
      cmd === "sync_login_begin" ? { saltMismatch: false } : null,
    );
    render(<SyncTab />);
    await userEvent.click(screen.getByRole("button", { name: "Sign in" }));
    await userEvent.click(screen.getByRole("button", { name: /Continue/ }));
    await userEvent.type(await screen.findByLabelText(/Password for/), "hunter22");
    act(() => {
      useAppStore.setState({ syncStatus: makeStatus({ syncEnabled: false, roster: [SELF] }) });
    });
    expect(screen.getByLabelText(/Password for/)).toHaveValue("hunter22");
  });

  it("Turn off sync routes through a confirmation and keeps the user signed in", async () => {
    setup({ email: "user@example.com", status: makeStatus({ roster: [SELF] }) });
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockImplementation(async (cmd: string) =>
      cmd === "sync_disable"
        ? makeStatus({ syncEnabled: false, roster: [SELF] })
        : makeStatus({ roster: [SELF] }),
    );
    render(<SyncTab />);
    await userEvent.click(screen.getByRole("button", { name: "Turn off" }));
    const dialog = screen.getByRole("alertdialog");
    expect(within(dialog).getByText("Turn off sync on this device?")).toBeInTheDocument();
    await userEvent.click(within(dialog).getByRole("button", { name: "Turn off sync" }));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("sync_disable"));
    expect(useAppStore.getState().syncConfig.syncEnabled).toBe(false);
    expect(useAppStore.getState().syncConfig.email).toBe("user@example.com");
  });

  it("Remove confirms with the password, then calls the command with its fingerprint", async () => {
    setup({ email: "user@example.com", status: makeStatus({ roster: [SELF, PEER] }) });
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockImplementation(async (cmd: string) =>
      cmd === "sync_remove_device" ? makeStatus({ roster: [SELF] }) : makeStatus({ roster: [SELF, PEER] }),
    );
    render(<SyncTab />);
    // This device has no Details, so no Remove.
    expect(screen.queryByRole("button", { name: "Details for Mac Studio" })).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Details for Work Laptop" }));
    await userEvent.click(screen.getByRole("button", { name: `Remove ${PEER.label}` }));
    const dialog = screen.getByRole("alertdialog");
    const confirm = within(dialog).getByRole("button", { name: "Remove device" });
    expect(confirm).toBeDisabled();
    await userEvent.type(within(dialog).getByLabelText("Your password"), "hunter22");
    await userEvent.click(confirm);
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("sync_remove_device", {
        fingerprint: PEER.fingerprint,
        password: "hunter22",
      }),
    );
    // The page now reflects the shrunken roster.
    await waitFor(() =>
      expect(useAppStore.getState().setSyncStatus).toHaveBeenCalledWith(
        expect.objectContaining({ roster: [SELF] }),
      ),
    );
  });

  it("a held push names the blocking devices and offers Remove for roster members", async () => {
    setup({
      email: "user@example.com",
      status: makeStatus({
        roster: [SELF, PEER],
        lastError: "HTTP 403 Forbidden from the relay on pull",
        capabilityNotice: {
          kind: "waiting-for-devices",
          blockers: [
            { label: PEER.label, platform: "windows", lastSeen: new Date().toISOString(), fingerprint: PEER.fingerprint },
            { label: "old install", platform: null, lastSeen: new Date().toISOString(), fingerprint: null },
          ],
        },
      }),
    });
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockImplementation(async () => makeStatus({ roster: [SELF] }));
    render(<SyncTab />);
    const alert = screen.getByText("Waiting for other devices to update").closest("[role=alert]") as HTMLElement;
    expect(within(alert).getByText("Work Laptop")).toBeInTheDocument();
    expect(within(alert).getByText("old install")).toBeInTheDocument();
    // An unrelated error from the other direction is still shown next to the notice.
    expect(screen.getByText("Sync has a problem")).toBeInTheDocument();
    expect(screen.getByText("HTTP 403 Forbidden from the relay on pull")).toBeInTheDocument();
    // Only the roster member gets Remove, and it is the same password-confirmed removal.
    const removes = within(alert).getAllByRole("button", { name: /^Remove / });
    expect(removes).toHaveLength(1);
    await userEvent.click(removes[0]);
    const dialog = screen.getByRole("alertdialog");
    await userEvent.type(within(dialog).getByLabelText("Your password"), "hunter22");
    await userEvent.click(within(dialog).getByRole("button", { name: "Remove device" }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("sync_remove_device", {
        fingerprint: PEER.fingerprint,
        password: "hunter22",
      }),
    );
  });

  it("the relay's version advisory shows in lane status", () => {
    setup({
      email: "user@example.com",
      status: makeStatus({
        versionAdvisory: {
          minClientVersion: "1.0.0-alpha.13",
          raw: "This app is version 1.0.0-alpha.12; the relay requires at least 1.0.0-alpha.13. Update YapStack to keep syncing.",
        },
      }),
    });
    render(<SyncTab />);
    expect(screen.getByText(/the relay requires at least 1\.0\.0-alpha\.13/)).toBeInTheDocument();
  });

  it("update required and the another-device nudge each get their own notice", () => {
    setup({
      email: "user@example.com",
      status: makeStatus({ capabilityNotice: { kind: "update-required" } }),
    });
    const { unmount } = render(<SyncTab />);
    expect(screen.getByText("Update YapStack to keep syncing")).toBeInTheDocument();
    unmount();
    setup({
      email: "user@example.com",
      status: makeStatus({ capabilityNotice: { kind: "another-device-needs-update" } }),
    });
    render(<SyncTab />);
    expect(screen.getByText("Another device needs you to update YapStack")).toBeInTheDocument();
  });

  it("a relay without the capability gate asks for a server update", () => {
    setup({
      email: "user@example.com",
      status: makeStatus({ capabilityNotice: { kind: "relay-needs-update" } }),
    });
    render(<SyncTab />);
    expect(screen.getByText("Your Relay needs an update")).toBeInTheDocument();
    expect(
      screen.getByText(
        "Changes made on this device are waiting until the Relay is updated. Changes from your other devices still arrive.",
      ),
    ).toBeInTheDocument();
    expect(screen.queryByText("Waiting for other devices to update")).not.toBeInTheDocument();
  });

  it("a synced table whose setup didn't finish asks for a restart", () => {
    setup({ email: "user@example.com", status: makeStatus({ syncTableSetupFailures: [] }) });
    const { unmount } = render(<SyncTab />);
    expect(screen.queryByText("Part of this device's sync setup didn't finish")).not.toBeInTheDocument();
    unmount();

    setup({
      email: "user@example.com",
      status: makeStatus({ syncTableSetupFailures: ["artifacts"] }),
    });
    render(<SyncTab />);
    expect(screen.getByText("Part of this device's sync setup didn't finish")).toBeInTheDocument();
    expect(
      screen.getByText(
        "Some changes from your other devices are kept, but won't show until it does. Restart YapStack to try again.",
      ),
    ).toBeInTheDocument();
    expect(screen.queryByText("artifacts")).not.toBeInTheDocument();
  });

  it("a removed device is told so, offered Sign out, and cannot remove others", async () => {
    setup({ email: "user@example.com", status: makeStatus({ roster: [PEER], removed: true }) });
    render(<SyncTab />);
    expect(screen.getByText("This device was removed")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: `Remove ${PEER.label}` })).not.toBeInTheDocument();
    await userEvent.click(screen.getAllByRole("button", { name: "Sign out" })[0]);
    const dialog = screen.getByRole("alertdialog");
    expect(within(dialog).queryByText(/new approval/)).not.toBeInTheDocument();
    await userEvent.click(within(dialog).getByRole("button", { name: "Sign out" }));
    await waitFor(() =>
      expect(useAppStore.getState().setSyncStatus).toHaveBeenCalledWith(null),
    );
  });

  it("a removed device with sync off is told that instead of Turn on sync", () => {
    setup({
      email: "user@example.com",
      status: makeStatus({ syncEnabled: false, roster: [PEER], removed: true }),
    });
    render(<SyncTab />);
    expect(screen.getByText("This device was removed")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Turn on sync" })).not.toBeInTheDocument();
  });

  it("routes sign-out through a confirmation", async () => {
    setup({ email: "user@example.com", status: makeStatus({ roster: [SELF] }) });
    render(<SyncTab />);
    await userEvent.click(screen.getByRole("button", { name: "Sign out" }));
    const dialog = screen.getByRole("alertdialog");
    expect(within(dialog).getByText("Sign out of sync on this device?")).toBeInTheDocument();
    await userEvent.click(within(dialog).getByRole("button", { name: "Sign out" }));
    await waitFor(() =>
      expect(useAppStore.getState().setSyncStatus).toHaveBeenCalledWith(null),
    );
  });

  it("Change password asks for the current password and calls the command", async () => {
    setup({ email: "user@example.com", status: makeStatus({ roster: [SELF] }) });
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockImplementation(async (cmd: string) =>
      cmd === "sync_change_password" ? undefined : makeStatus({ roster: [SELF] }),
    );
    render(<SyncTab />);
    await userEvent.click(screen.getByRole("button", { name: "Change password" }));
    const dialog = screen.getByRole("dialog");
    const submit = within(dialog).getByRole("button", { name: "Change password" });
    expect(submit).toBeDisabled();
    await userEvent.type(within(dialog).getByLabelText("Current password"), "old-secret");
    await userEvent.type(within(dialog).getByLabelText("New password"), "new-secret-1");
    await userEvent.type(within(dialog).getByLabelText("Confirm new password"), "new-secret-2");
    expect(within(dialog).getByText("Passwords don't match.")).toBeInTheDocument();
    expect(submit).toBeDisabled();
    await userEvent.clear(within(dialog).getByLabelText("Confirm new password"));
    await userEvent.type(within(dialog).getByLabelText("Confirm new password"), "new-secret-1");
    await userEvent.click(submit);
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("sync_change_password", {
        currentPassword: "old-secret",
        newPassword: "new-secret-1",
      }),
    );
  });

  it("shows an error with its reason and a way to try again", async () => {
    setup({
      email: "user@example.com",
      status: makeStatus({ roster: [SELF], lastError: "relay unreachable: connection refused" }),
    });
    render(<SyncTab />);
    expect(screen.getByText("Sync has a problem")).toBeInTheDocument();
    expect(screen.getByText("relay unreachable: connection refused")).toBeInTheDocument();
    vi.mocked(useAppStore.getState().refreshSyncStatus).mockClear();
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(useAppStore.getState().refreshSyncStatus).toHaveBeenCalledOnce();
  });

  it("Change Relay signs out after confirming", async () => {
    setup({ email: "user@example.com", status: makeStatus() });
    render(<SyncTab />);
    expect(screen.getByText("relay.example.com")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Change Relay" }));
    await userEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Sign out" }));
    await waitFor(() => expect(useAppStore.getState().setSyncStatus).toHaveBeenCalledWith(null));
  });

  // A failure leaves the dialog open with the reason, and changes nothing on the page.
  it.each([
    { open: ["Turn off"], confirm: "Turn off sync", command: "sync_disable", title: "Couldn't turn off sync" },
    { open: ["Sign out"], confirm: "Sign out", command: "sync_sign_out", title: "Couldn't sign out" },
    {
      open: ["Details for Work Laptop", "Remove Work Laptop"],
      confirm: "Remove device",
      command: "sync_remove_device",
      title: "Couldn't remove it",
    },
  ])("$title: says why", async ({ open, confirm, command, title }) => {
    setup({ email: "user@example.com", status: makeStatus({ roster: [SELF, PEER] }) });
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === command) throw "relay error 500";
      return null;
    });
    render(<SyncTab />);
    for (const name of open) await userEvent.click(screen.getByRole("button", { name }));
    const dialog = screen.getByRole("alertdialog");
    const password = within(dialog).queryByLabelText("Your password");
    if (password) await userEvent.type(password, "hunter22");
    await userEvent.click(within(dialog).getByRole("button", { name: confirm }));
    expect(await within(dialog).findByText(title)).toBeInTheDocument();
    expect(within(dialog).getByText("relay error 500")).toBeInTheDocument();
    expect(useAppStore.getState().setSyncStatus).not.toHaveBeenCalled();
  });

  it("a password that couldn't be changed says why", async () => {
    setup({ email: "user@example.com", status: makeStatus() });
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === "sync_change_password") throw "wrong password";
      return null;
    });
    render(<SyncTab />);
    await userEvent.click(screen.getByRole("button", { name: "Change password" }));
    const dialog = screen.getByRole("dialog");
    await userEvent.type(within(dialog).getByLabelText("Current password"), "nope");
    await userEvent.type(within(dialog).getByLabelText("New password"), "new-secret-1");
    await userEvent.type(within(dialog).getByLabelText("Confirm new password"), "new-secret-1");
    await userEvent.click(within(dialog).getByRole("button", { name: "Change password" }));
    expect(await within(dialog).findByText("Couldn't change your password")).toBeInTheDocument();
    expect(within(dialog).getByText("wrong password")).toBeInTheDocument();
  });
});

describe("SyncTab — audio backup row (S2)", () => {
  it("is hidden when there is no audio activity", () => {
    setup({ status: makeStatus() });
    render(<SyncTab />);
    expect(screen.queryByText("Audio backup")).not.toBeInTheDocument();
  });

  it("shows an in-flight upload count with the library-backfill nuance", () => {
    setup({
      status: makeStatus({
        audioUploadOutstanding: 10,
        audioBackfillOutstanding: 4,
      }),
    });
    render(<SyncTab />);
    expect(screen.getByText("Audio backup")).toBeInTheDocument();
    expect(
      screen.getByText("Backing up 10 recordings (4 from your existing library)"),
    ).toBeInTheDocument();
  });

  it("shows an all-backed-up resting line", () => {
    setup({ status: makeStatus({ audioUploadedTotal: 7 }) });
    render(<SyncTab />);
    expect(screen.getByText("7 recordings backed up")).toBeInTheDocument();
  });

  it("surfaces failures with a Retry that re-arms the lane", async () => {
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockResolvedValue(3);
    setup({ status: makeStatus({ audioUploadFailed: 2 }) });
    render(<SyncTab />);
    expect(
      screen.getByText("2 recordings failed to back up"),
    ).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    await waitFor(() =>
      expect(vi.mocked(invoke)).toHaveBeenCalledWith(
        "audio_retry_failed_uploads",
      ),
    );
  });

  it("says why retrying the recordings failed", async () => {
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockRejectedValue("database is locked");
    setup({ status: makeStatus({ audioUploadFailed: 2 }) });
    render(<SyncTab />);
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("database is locked")).toBeInTheDocument();
  });

  it("is not shown before sync is enabled", () => {
    setup({
      status: makeStatus({ syncEnabled: false, audioUploadOutstanding: 5 }),
    });
    render(<SyncTab />);
    expect(screen.queryByText("Audio backup")).not.toBeInTheDocument();
  });

  it("says so when the library walk never finished, instead of claiming all-backed-up", () => {
    // The boot-contention case the owner hit: the walk stepped over parts that are
    // therefore in NO queue and NO count. Nothing here is outstanding or failed.
    setup({
      status: makeStatus({
        audioUploadedTotal: 42,
        audioBackfillComplete: false,
      }),
    });
    render(<SyncTab />);
    expect(screen.queryByText("42 recordings backed up")).not.toBeInTheDocument();
    expect(
      screen.getByText("Some audio not yet backed up — retries next launch"),
    ).toBeInTheDocument();
    // No Retry: `audio_retry_failed_uploads` re-pends rows already IN the queue, and a
    // skipped part has no row. Only the next launch's walk can pick it up.
    expect(screen.queryByRole("button", { name: "Try again" })).not.toBeInTheDocument();
  });

  it("collapses to a resting line — not an unmount — once the counts fall back to zero", () => {
    // Unmounting a card from the MIDDLE of the stack jumps every card below it while
    // the user is reading them.
    setup({ status: makeStatus({ audioUploadOutstanding: 2 }) });
    const { rerender } = render(<SyncTab />);
    expect(screen.getByText("Backing up 2 recordings")).toBeInTheDocument();

    act(() => {
      useAppStore.setState({ syncStatus: makeStatus() });
    });
    rerender(<SyncTab />);

    expect(screen.queryByText("Backing up 2 recordings")).not.toBeInTheDocument();
    expect(screen.getByText("Nothing waiting")).toBeInTheDocument();
  });

  it("animates in rather than popping into the stack", () => {
    setup({ status: makeStatus({ audioUploadOutstanding: 1 }) });
    const { container } = render(<SyncTab />);
    const row = screen.getByText("Audio backup").closest(".view-enter");
    expect(row).toBeTruthy();
    expect(container).toBeTruthy();
  });
});

describe("SyncTab — downloaded-audio row (S3.5)", () => {
  async function mockCache(bytes: number, files: number) {
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === "audio_cache_stats") return { bytes, files };
      if (cmd === "audio_cache_clear") return { bytes: 0, files: 0 };
      return null;
    });
    return vi.mocked(invoke);
  }

  it("shows the downloaded-audio row once the cache holds fetched audio", async () => {
    await mockCache(5 * 1024 * 1024, 3);
    setup({ email: "user@example.com", status: makeStatus() });
    render(<SyncTab />);
    expect(await screen.findByText(/5\.0 MB from your other devices/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Clear downloaded audio" })).toBeInTheDocument();
  });

  it("is hidden while the cache is empty", async () => {
    const invoke = await mockCache(0, 0);
    setup({ email: "user@example.com", status: makeStatus() });
    render(<SyncTab />);
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("audio_cache_stats"),
    );
    expect(screen.queryByText("Downloaded audio")).not.toBeInTheDocument();
  });

  it("clears only through the confirm dialog, then hides the emptied row", async () => {
    const invoke = await mockCache(5 * 1024 * 1024, 3);
    setup({ email: "user@example.com", status: makeStatus() });
    render(<SyncTab />);
    await userEvent.click(await screen.findByRole("button", { name: "Clear downloaded audio" }));
    // No clear before the confirm.
    expect(invoke).not.toHaveBeenCalledWith("audio_cache_clear");
    const dialog = screen.getByRole("alertdialog");
    expect(
      within(dialog).getByText("Clear downloaded audio?"),
    ).toBeInTheDocument();
    await userEvent.click(within(dialog).getByRole("button", { name: "Clear" }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("audio_cache_clear"),
    );
    // The refreshed (now empty) footprint hides the row.
    await waitFor(() =>
      expect(screen.queryByText("Downloaded audio")).not.toBeInTheDocument(),
    );
  });

  it("picks the cache up on the panel's idle poll, not only on mount", async () => {
    // Auto-fetch fills this cache from any view. Refreshing only on mount meant the
    // row materialised on the NEXT visit to Settings, shoving the cards below it.
    let bytes = 0;
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === "audio_cache_stats") return { bytes, files: bytes > 0 ? 1 : 0 };
      return null;
    });
    setup({ email: "user@example.com", status: makeStatus() });
    vi.useFakeTimers();
    try {
      render(<SyncTab />);
      await vi.advanceTimersByTimeAsync(0);
      expect(invoke).toHaveBeenCalledWith("audio_cache_stats");
      expect(screen.queryByText("Downloaded audio")).not.toBeInTheDocument();

      // A background fetch lands while the panel sits open.
      bytes = 2 * 1024 * 1024;
      await vi.advanceTimersByTimeAsync(5000);
      expect(screen.getByText(/2\.0 MB from your other devices/)).toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  it("animates in rather than popping into the stack", async () => {
    await mockCache(5 * 1024 * 1024, 3);
    setup({ email: "user@example.com", status: makeStatus() });
    render(<SyncTab />);
    const row = (await screen.findByText("Downloaded audio")).closest(".view-enter");
    expect(row).toBeTruthy();
  });
});
