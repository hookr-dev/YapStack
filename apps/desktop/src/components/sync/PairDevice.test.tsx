import { render, screen, cleanup, waitFor, within } from "@testing-library/react";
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
import type { DeviceRosterEntry, PairingOffer, SyncStatus, TrustedPairing } from "@/lib/sync";
import { SyncDevices } from "./SyncDevices";
import { formatSecondsLeft } from "./pairing-text";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());

const invokeMock = vi.mocked(invoke);

const SELF: DeviceRosterEntry = {
  fingerprint: "AAAABBBBCCCCDDDD",
  isSelf: true,
  pending: false,
  label: "Mac Studio",
  platform: "macos",
};

function status(roster: DeviceRosterEntry[] = [SELF]): SyncStatus {
  return {
    phase: "connected",
    serverUrl: "https://relay.example.com",
    email: "user@example.com",
    deviceFingerprint: SELF.fingerprint,
    roster,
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
  };
}

// Fixtures carry the generated wire type, whose field names the Rust test
// `the_screens_get_camel_case_fields` pins to the JSON the app sends.
const CODE = "YAPSTACK-PAIR-1.AQ";
const SHOWING: TrustedPairing = {
  phase: "showing",
  code: CODE,
  relay: "http://relay.home.arpa",
  plainHttp: true,
  secondsLeft: 299,
};
const ADDED: TrustedPairing = {
  phase: "added",
  name: "Work Laptop",
  number: "1735",
  fingerprint: "PPPPQQQQRRRRSSSS",
  finished: false,
  notFinished: false,
};
const LAPTOP: DeviceRosterEntry = {
  fingerprint: "PPPPQQQQRRRRSSSS",
  isSelf: false,
  pending: false,
  label: "Work Laptop",
  platform: "windows",
};

/** A relay that offers pairing, with `status` answering the poll and `overrides` the rest. */
function relay(
  poll: () => TrustedPairing | null,
  overrides: Record<string, (args?: Record<string, unknown>) => unknown> = {},
) {
  invokeMock.mockImplementation(async (cmd: string, args?: unknown) => {
    const handler = overrides[cmd];
    if (handler) return handler(args as Record<string, unknown>);
    switch (cmd) {
      case "sync_pairing_offered":
        return "offered" satisfies PairingOffer;
      case "sync_pair_start":
        return SHOWING;
      case "sync_pair_status":
        return poll();
      default:
        return null;
    }
  });
}

function renderList(roster: DeviceRosterEntry[] = [SELF]) {
  render(
    <SyncDevices
      roster={roster}
      status={status(roster)}
      emptyText="None"
      onRemove={vi.fn().mockResolvedValue(undefined)}
    />,
  );
}

async function openSheet() {
  await userEvent.click(screen.getByRole("button", { name: "Add device" }));
  return screen.findByRole("dialog");
}

beforeEach(() => {
  vi.clearAllMocks();
  useAppStore.setState({ refreshSyncStatus: vi.fn().mockResolvedValue(undefined) });
});
afterEach(() => cleanup());

describe("adding a device with a code", () => {
  it("shows the code, takes the number, checks the password and names the device", async () => {
    let next: TrustedPairing | null = SHOWING;
    relay(() => next, {
      sync_pair_compare: () => ({ phase: "checking", name: "Work Laptop" }),
      sync_pair_identity_check: () => ({ name: "Work Laptop", biometrics: false }),
      sync_pair_add_with_password: () => ADDED,
    });
    renderList();
    const sheet = await openSheet();
    await userEvent.click(await within(sheet).findByRole("button", { name: "Make a code" }));

    expect(await within(sheet).findByText(CODE)).toBeInTheDocument();
    expect(within(sheet).getByText(/Works once, for 4:59/)).toBeInTheDocument();
    // The same warning as the password sign-in.
    expect(within(sheet).getByText(/Others on the network can read your sign-in details/)).toBeInTheDocument();

    // The new computer connected: the poll moves on.
    next = { phase: "comparing" };
    const field = await within(sheet).findByLabelText(
      "The number on the new computer",
      {},
      { timeout: 3000 },
    );
    await userEvent.type(field, "17a35");
    expect(field).toHaveValue("1735");
    await userEvent.click(within(sheet).getByRole("button", { name: "Continue" }));
    expect(invokeMock).toHaveBeenCalledWith("sync_pair_compare", { number: "1735" });

    const password = await within(sheet).findByLabelText("Your account password");
    await userEvent.type(password, "secret");
    next = ADDED;
    await userEvent.click(within(sheet).getByRole("button", { name: "Add device" }));
    expect(invokeMock).toHaveBeenCalledWith("sync_pair_add_with_password", { password: "secret" });
    const added = await within(sheet).findByRole("status");
    expect(added).toHaveTextContent("Work Laptop was added with the number 1735.");
    // The device's name is isolated, so its direction can't reorder the sentence.
    expect(added.querySelector("bdi")).toHaveTextContent("Work Laptop");
    expect(within(sheet).getByText(/Finish on the new computer/)).toBeInTheDocument();
  });

  it("setup that didn't finish on the new computer offers to pair again or remove it", async () => {
    const notFinished: TrustedPairing = { ...ADDED, notFinished: true } as TrustedPairing;
    relay(() => notFinished, { sync_pair_start: () => notFinished });
    renderList([SELF, LAPTOP]);
    const sheet = await openSheet();
    await userEvent.click(await within(sheet).findByRole("button", { name: "Make a code" }));
    expect(await within(sheet).findByRole("status")).toHaveTextContent(
      "Setup didn't finish on Work Laptop.",
    );
    expect(within(sheet).getByRole("button", { name: "Remove Work Laptop" })).toBeInTheDocument();
    invokeMock.mockClear();
    relay(() => SHOWING);
    await userEvent.click(within(sheet).getByRole("button", { name: "Pair again" }));
    expect(invokeMock).toHaveBeenCalledWith("sync_pair_start");
    expect(await within(sheet).findByText(CODE)).toBeInTheDocument();
  });

  it("offers the fingerprint when it counts, and the password instead", async () => {
    relay(() => ({ phase: "checking", name: "Work Laptop" }), {
      sync_pair_start: () => ({ phase: "checking", name: "Work Laptop" }),
      sync_pair_identity_check: () => ({ name: "Work Laptop", biometrics: true }),
      sync_pair_add_with_biometrics: () => ADDED,
    });
    renderList();
    const sheet = await openSheet();
    await userEvent.click(await within(sheet).findByRole("button", { name: "Make a code" }));
    const finger = await within(sheet).findByRole("button", { name: "Use your fingerprint" });
    await userEvent.click(within(sheet).getByRole("button", { name: "Use your account password instead" }));
    expect(within(sheet).getByLabelText("Your account password")).toBeInTheDocument();
    expect(finger).not.toBeInTheDocument();
    await userEvent.click(within(sheet).getByRole("button", { name: "Use your fingerprint instead" }));
    await userEvent.click(within(sheet).getByRole("button", { name: "Use your fingerprint" }));
    expect(invokeMock).toHaveBeenCalledWith("sync_pair_add_with_biometrics");
  });

  it("a failed check says why and adds nothing", async () => {
    relay(() => ({ phase: "checking", name: "Work Laptop" }), {
      sync_pair_start: () => ({ phase: "checking", name: "Work Laptop" }),
      sync_pair_identity_check: () => ({ name: "Work Laptop", biometrics: false }),
      sync_pair_add_with_password: () => {
        throw "That isn't your account password. Try again.";
      },
    });
    renderList();
    const sheet = await openSheet();
    await userEvent.click(await within(sheet).findByRole("button", { name: "Make a code" }));
    await userEvent.type(await within(sheet).findByLabelText("Your account password"), "wrong");
    await userEvent.click(within(sheet).getByRole("button", { name: "Add device" }));
    expect(await within(sheet).findByText("Couldn't add the device")).toBeInTheDocument();
    expect(within(sheet).queryByRole("status")).not.toBeInTheDocument();
  });

  it("closing before the device was added stops the pairing", async () => {
    relay(() => SHOWING);
    renderList();
    const sheet = await openSheet();
    await userEvent.click(await within(sheet).findByRole("button", { name: "Make a code" }));
    await within(sheet).findByText(CODE);
    await userEvent.keyboard("{Escape}");
    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith("sync_pair_cancel"));
  });

  it("closing after the device was added stops nothing", async () => {
    relay(() => ADDED, { sync_pair_start: () => ADDED });
    renderList();
    const sheet = await openSheet();
    await userEvent.click(await within(sheet).findByRole("button", { name: "Make a code" }));
    await within(sheet).findByRole("status");
    await userEvent.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(invokeMock).not.toHaveBeenCalledWith("sync_pair_cancel");
  });

  it("a Relay without pairing says to update it, and keeps the password steps", async () => {
    invokeMock.mockImplementation(async (cmd: string) =>
      cmd === "sync_pairing_offered" ? ("notOffered" satisfies PairingOffer) : null,
    );
    renderList();
    const sheet = await openSheet();
    expect(await within(sheet).findByText(/Update the Relay to add devices with a code/)).toBeInTheDocument();
    expect(within(sheet).getByText("Install YapStack")).toBeInTheDocument();
    expect(within(sheet).queryByRole("button", { name: "Make a code" })).not.toBeInTheDocument();
  });

  it("a Relay that can't be reached says so, and asks again", async () => {
    let offer: PairingOffer = "unreachable";
    invokeMock.mockImplementation(async (cmd: string) =>
      cmd === "sync_pairing_offered" ? offer : cmd === "sync_pair_start" ? SHOWING : null,
    );
    renderList();
    const sheet = await openSheet();
    expect(await within(sheet).findByText(/Couldn't reach the Relay/)).toBeInTheDocument();
    expect(within(sheet).queryByText(/Update the Relay/)).not.toBeInTheDocument();
    expect(within(sheet).getByText("Install YapStack")).toBeInTheDocument();
    offer = "offered";
    await userEvent.click(within(sheet).getByRole("button", { name: "Try again" }));
    expect(await within(sheet).findByRole("button", { name: "Make a code" })).toBeInTheDocument();
  });
});

describe("the device list", () => {
  it("shows the number a device was paired with in its own place, and only for that device", () => {
    invokeMock.mockResolvedValue(null);
    renderList([
      SELF,
      { fingerprint: "PPPP", isSelf: false, pending: false, label: "Work Laptop", platform: "windows", pairedNumber: "1735" },
      { fingerprint: "QQQQ", isSelf: false, pending: false, label: "Home 1735", platform: "windows" },
    ]);
    const numbers = document.querySelectorAll("[data-paired-number]");
    expect(numbers).toHaveLength(1);
    expect(numbers[0]).toHaveTextContent("Number 1735");
  });
});

describe("formatSecondsLeft", () => {
  it("writes minutes and seconds", () => {
    expect(formatSecondsLeft(299)).toBe("4:59");
    expect(formatSecondsLeft(5)).toBe("0:05");
    expect(formatSecondsLeft(-3)).toBe("0:00");
  });
});
