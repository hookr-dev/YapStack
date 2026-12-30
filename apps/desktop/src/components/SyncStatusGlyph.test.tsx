import { act, render, screen, waitFor } from "@testing-library/react";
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
import { TooltipProvider } from "@/components/ui/tooltip";
import { SyncStatusGlyph } from "./SyncStatusGlyph";
import type { RelayConnState, SyncStatus } from "@/lib/sync";

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("sonner", () => {
  const toast = Object.assign(vi.fn(), { dismiss: vi.fn() });
  return { toast };
});
import { toast } from "sonner";

const invokeMock = vi.mocked(invoke);

function baseStatus(over: Partial<SyncStatus> = {}): SyncStatus {
  return {
    phase: "connected",
    serverUrl: "https://sync.yapstack.app",
    email: "user@example.com",
    deviceFingerprint: "AAAA-BBBB-CCCC-DDDD",
    roster: [],
    vaultKeyEpoch: null,
    rosterFingerprint: null,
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
    audioBackfillComplete: false,
    ...over,
  };
}

/** Seed store + make the poll's `sync_status` fetch resolve the same status, so the
 *  first tick re-sets an identical value (no visual change) rather than clobbering. */
function seed({
  status,
  conn = { kind: "idle" },
  email = "user@example.com",
  syncEnabled = true,
}: {
  status: SyncStatus | null;
  conn?: RelayConnState;
  email?: string | null;
  syncEnabled?: boolean;
}) {
  invokeMock.mockImplementation(async (cmd: string) =>
    cmd === "sync_status" ? status : null,
  );
  useAppStore.setState({
    syncStatus: status,
    relayConn: conn,
    syncConfig: {
      ...useAppStore.getState().syncConfig,
      email,
      syncEnabled,
    },
  });
}

function renderGlyph() {
  return render(
    <TooltipProvider>
      <SyncStatusGlyph />
    </TooltipProvider>,
  );
}

/** Render + let the poll's first tick settle (so its async setSyncStatus runs
 *  inside act and never leaks into the next test). */
async function renderSettled() {
  const utils = renderGlyph();
  await waitFor(() => expect(invokeMock).toHaveBeenCalledWith("sync_status"));
  return utils;
}

beforeEach(() => {
  vi.clearAllMocks();
  invokeMock.mockResolvedValue(null);
  useAppStore.setState({
    syncStatus: null,
    relayConn: { kind: "idle" },
    syncConfig: {
      ...useAppStore.getState().syncConfig,
      email: null,
      syncEnabled: false,
    },
  });
});

describe("SyncStatusGlyph — visibility", () => {
  it("renders nothing when the user never engaged sync", () => {
    seed({ status: null, email: null, syncEnabled: false });
    const { container } = renderGlyph();
    expect(container.firstChild).toBeNull();
    // Never engaged → never polls.
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it("hides and stops polling on a no-sync build (missing sync_status command)", async () => {
    seed({ status: null });
    invokeMock.mockRejectedValue(new Error("Command sync_status not found"));
    const { container } = renderGlyph();
    await waitFor(() => expect(container.firstChild).toBeNull());
    // Status fetched exactly once; the parked missing-command error stops rescheduling.
    expect(invokeMock).toHaveBeenCalledTimes(1);
    expect(invokeMock).toHaveBeenCalledWith("sync_status");
  });
});

describe("SyncStatusGlyph — icon + tone per state", () => {
  it("caught-up → CloudCheck, muted", async () => {
    seed({ status: baseStatus() });
    const { container } = await renderSettled();
    const icon = container.querySelector(".lucide-cloud-check");
    expect(icon).toBeTruthy();
    expect(icon).toHaveClass("text-muted-foreground");
  });

  it("syncing → RefreshCw, active", async () => {
    seed({ status: baseStatus({ phase: "syncing", pendingEntries: 5 }) });
    const { container } = await renderSettled();
    const icon = container.querySelector(".lucide-refresh-cw");
    expect(icon).toBeTruthy();
    expect(icon).toHaveClass("text-primary");
  });

  it("pending idle backlog → Cloud + dot, muted", async () => {
    seed({ status: baseStatus({ phase: "connected", pendingEntries: 2 }) });
    const { container } = await renderSettled();
    // cloud-dot composes a base Cloud with a bg-current dot.
    expect(container.querySelector(".lucide-cloud")).toBeTruthy();
    expect(container.querySelector(".bg-current")).toBeTruthy();
  });

  it("auth expired → CloudAlert, attention ink", async () => {
    seed({ status: baseStatus({ phase: "auth_expired" }) });
    const { container } = await renderSettled();
    const icon = container.querySelector(".lucide-cloud-alert");
    expect(icon).toBeTruthy();
    expect(icon).toHaveClass("text-foreground");
  });

  it("unreachable relay → CloudOff, attention ink", async () => {
    seed({
      status: baseStatus(),
      conn: { kind: "unreachable", raw: "error sending request for url (https://relay.example.com/sync/info): client error (Connect): tcp connect error: Connection refused (os error 61)" },
    });
    const { container } = await renderSettled();
    const icon = container.querySelector(".lucide-cloud-off");
    expect(icon).toBeTruthy();
    expect(icon).toHaveClass("text-foreground");
  });

  it("caught-up WITH unreadable changesets → CloudAlert, attention ink, never animates (the FINDING)", async () => {
    // §11.3 crypto-quarantine honesty: a caught-up device with undecryptable peer changesets
    // must render the cloud-alert warning, NEVER the plain-green CloudCheck.
    seed({ status: baseStatus({ phase: "connected", pendingEntries: 0, cryptoQuarantined: 2 }) });
    const { container } = await renderSettled();
    const icon = container.querySelector(".lucide-cloud-alert");
    expect(icon).toBeTruthy();
    expect(icon).toHaveClass("text-foreground");
    expect(icon).not.toHaveClass("animate-spin");
    // Categorically not the green up-to-date glyph.
    expect(container.querySelector(".lucide-cloud-check")).toBeNull();
  });

  it("error → CloudAlert, destructive, never animates", async () => {
    seed({ status: baseStatus({ phase: "error", lastError: 'relay error 500: {"code":"internal","message":"internal error"}' }) });
    const { container } = await renderSettled();
    const icon = container.querySelector(".lucide-cloud-alert");
    expect(icon).toBeTruthy();
    expect(icon).toHaveClass("text-destructive");
    expect(icon).not.toHaveClass("animate-spin");
  });
});

describe("SyncStatusGlyph — device approval ceremony", () => {
  const self = { fingerprint: "SELF", isSelf: true, pending: false, label: null, platform: null };
  const peer = { fingerprint: "PEER", isSelf: false, pending: true, label: "Laptop", platform: null };

  it("a peer requesting access → MonitorSmartphone, attention ink, plus a persistent toast with a Review action", async () => {
    const setSettingsRequest = vi.fn();
    const navigateTo = vi.fn();
    seed({ status: baseStatus({ roster: [self, peer] }) });
    useAppStore.setState({ setSettingsRequest, navigateTo });
    const { container } = await renderSettled();
    const icon = container.querySelector(".lucide-monitor-smartphone");
    expect(icon).toBeTruthy();
    expect(icon).toHaveClass("text-foreground");

    expect(toast).toHaveBeenCalledWith(
      "A new device is requesting access",
      expect.objectContaining({ id: "sync-device-approval", duration: Infinity }),
    );
    const opts = vi.mocked(toast).mock.calls[0]![1] as unknown as {
      action: { onClick: () => void };
    };
    opts.action.onClick();
    expect(setSettingsRequest).toHaveBeenCalledWith("sync");
    expect(navigateTo).toHaveBeenCalledWith("settings");
  });

  it("this device awaiting approval → same glyph, shown even though sync is off", async () => {
    seed({
      status: baseStatus({ syncEnabled: false, roster: [{ ...self, pending: true }] }),
      syncEnabled: false,
    });
    const { container } = await renderSettled();
    expect(container.querySelector(".lucide-monitor-smartphone")).toBeTruthy();
    // Waiting is this device's own state — nothing for the user to approve here.
    expect(toast).not.toHaveBeenCalled();
  });

  it("no requests → no toast", async () => {
    seed({ status: baseStatus({ roster: [self] }) });
    await renderSettled();
    expect(toast).not.toHaveBeenCalled();
  });
});

describe("SyncStatusGlyph — interaction", () => {
  it("password storage that can't be read shows an error that leads to the Sync settings", async () => {
    const setSettingsRequest = vi.fn();
    const navigateTo = vi.fn();
    seed({ status: null });
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "sync_status") throw "Couldn't read this device's password storage. Try again.";
      return null;
    });
    useAppStore.setState({ setSettingsRequest, navigateTo });

    const { container } = await renderSettled();
    await waitFor(() => expect(container.querySelector(".text-destructive")).toBeInTheDocument());
    await userEvent.click(screen.getByRole("button"));
    expect(setSettingsRequest).toHaveBeenCalledWith("sync");
    expect(navigateTo).toHaveBeenCalledWith("settings");
  });

  it("click requests the Sync settings tab and navigates to settings", async () => {
    const setSettingsRequest = vi.fn();
    const navigateTo = vi.fn();
    seed({ status: baseStatus() });
    useAppStore.setState({ setSettingsRequest, navigateTo });

    await renderSettled();
    await userEvent.click(screen.getByRole("button"));

    expect(setSettingsRequest).toHaveBeenCalledWith("sync");
    expect(navigateTo).toHaveBeenCalledWith("settings");
  });
});

describe("SyncStatusGlyph — app-wide polling", () => {
  // The cadence test swaps the store action for a spy; put the real one back so a
  // later test still exercises the actual fetch-and-park path.
  const realRefreshSyncStatus = useAppStore.getState().refreshSyncStatus;
  afterEach(() => {
    vi.useRealTimers();
    useAppStore.setState({ refreshSyncStatus: realRefreshSyncStatus });
  });

  it("polls at the 2s syncing cadence via refreshSyncStatus and stops on unmount", async () => {
    vi.useFakeTimers();
    const refreshSyncStatus = vi.fn().mockResolvedValue(undefined);
    seed({ status: baseStatus({ phase: "syncing", pendingEntries: 5 }) });
    useAppStore.setState({ refreshSyncStatus });

    const { unmount } = renderGlyph();

    // The first tick fires immediately.
    await vi.advanceTimersByTimeAsync(1);
    expect(refreshSyncStatus).toHaveBeenCalledTimes(1);

    // Nothing further well before the 2s syncing cadence elapses.
    await vi.advanceTimersByTimeAsync(1500);
    expect(refreshSyncStatus).toHaveBeenCalledTimes(1);

    // Fires past ~2s — and before the 5s idle cadence would have — proving the
    // tighter syncing cadence is in effect.
    await vi.advanceTimersByTimeAsync(1000);
    expect(refreshSyncStatus).toHaveBeenCalledTimes(2);

    unmount();
    await vi.advanceTimersByTimeAsync(10000);
    // Cleanup cleared the pending timer — no further polls after unmount.
    expect(refreshSyncStatus).toHaveBeenCalledTimes(2);
  });

  it("keeps polling when a REGISTERED command fails with 'not found' text", async () => {
    // Full equality against "Command sync_status not found" only: a runtime failure
    // whose text merely CONTAINS "not found" must never read as "feature absent"
    // and disable the glyph for the rest of the session.
    vi.useFakeTimers();
    seed({ status: null });
    invokeMock.mockRejectedValue(new Error("audio blob not found on relay"));

    const { container } = renderGlyph();
    await vi.advanceTimersByTimeAsync(1);
    expect(invokeMock).toHaveBeenCalledTimes(1);
    // Still available: the verbatim error renders and the idle cadence keeps going.
    expect(container.firstChild).not.toBeNull();
    await vi.advanceTimersByTimeAsync(5000);
    expect(invokeMock).toHaveBeenCalledTimes(2);
  });
});

describe("SyncStatusGlyph — poll cadence", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  /** The delay of the poll's next tick after the first one settles. */
  async function nextPollDelay(status: SyncStatus): Promise<number | undefined> {
    const timeout = vi.spyOn(globalThis, "setTimeout");
    seed({ status });
    await renderSettled();
    const delays = () =>
      timeout.mock.calls.map(([, ms]) => ms).filter((ms) => ms === 2000 || ms === 5000);
    await waitFor(() => expect(delays().length).toBeGreaterThan(0));
    return delays()[0];
  }

  it.each([
    ["syncing", baseStatus({ phase: "syncing", pendingEntries: 1 }), 2000],
    ["catching up", baseStatus({ phase: "catching_up", pullBehind: 3 }), 2000],
    ["new recordings uploading", baseStatus({ audioUploadOutstanding: 1 }), 2000],
    [
      "only the first-time library backfill uploading",
      baseStatus({ audioUploadOutstanding: 42, audioBackfillOutstanding: 42 }),
      5000,
    ],
    ["up to date", baseStatus(), 5000],
  ])("checks again after the right delay when %s", async (_name, status, delay) => {
    expect(await nextPollDelay(status)).toBe(delay);
  });
});

describe("SyncGlyphIcon — turns only while sync is moving data", () => {
  function reduceMotion(on: boolean) {
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      writable: true,
      value: vi.fn((query: string) => ({
        matches: on && query === "(prefers-reduced-motion: reduce)",
        media: query,
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
      })),
    });
  }

  afterEach(() => {
    Reflect.deleteProperty(window, "matchMedia");
  });

  const spins = (container: HTMLElement) =>
    container.querySelector("svg")?.classList.contains("animate-spin") ?? false;

  it.each([
    ["a small push", baseStatus({ phase: "syncing", pendingEntries: 1 })],
    ["a large push", baseStatus({ phase: "syncing", pendingEntries: 40 })],
    ["catching up", baseStatus({ phase: "catching_up", pullBehind: 12 })],
    ["recordings uploading", baseStatus({ audioUploadOutstanding: 2 })],
  ])("turns slowly for %s", async (_name, status) => {
    reduceMotion(false);
    seed({ status });
    const { container } = await renderSettled();
    const icon = container.querySelector(".lucide-refresh-cw");
    expect(icon).toHaveClass("animate-spin", "[animation-duration:2s]", "motion-reduce:animate-none");
  });

  it.each([
    ["up to date", baseStatus()],
    ["starting", baseStatus({ lastSuccess: null })],
    ["changes queued", baseStatus({ pendingEntries: 2 })],
    [
      "only the first-time library backfill uploading",
      baseStatus({ audioUploadOutstanding: 42, audioBackfillOutstanding: 42 }),
    ],
    [
      "a held push",
      baseStatus({ phase: "syncing", pendingEntries: 9, capabilityNotice: { kind: "relay-needs-update" } }),
    ],
    ["an error", baseStatus({ phase: "error", lastError: "boom" })],
    ["sign-in expired", baseStatus({ phase: "auth_expired" })],
    ["relay unreachable", baseStatus({ phase: "unreachable" })],
  ])("stays still when %s", async (_name, status) => {
    reduceMotion(false);
    seed({ status });
    const { container } = await renderSettled();
    expect(container.querySelector("svg")).toBeTruthy();
    expect(spins(container)).toBe(false);
  });

  it("follows Reduce Motion when it is switched while the icon is showing", async () => {
    let reduce = false;
    const listeners = new Set<() => void>();
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      writable: true,
      value: vi.fn((query: string) => ({
        get matches() {
          return reduce && query === "(prefers-reduced-motion: reduce)";
        },
        media: query,
        addEventListener: (_: string, fn: () => void) => listeners.add(fn),
        removeEventListener: (_: string, fn: () => void) => listeners.delete(fn),
      })),
    });
    const flip = (on: boolean) =>
      act(() => {
        reduce = on;
        listeners.forEach((fn) => fn());
      });

    seed({ status: baseStatus({ phase: "syncing", pendingEntries: 40 }) });
    const { container, unmount } = await renderSettled();
    expect(spins(container)).toBe(true);
    flip(true);
    expect(spins(container)).toBe(false);
    flip(false);
    expect(spins(container)).toBe(true);
    unmount();
    expect(listeners.size).toBe(0);
  });

  it("stays still under Reduce Motion, even while syncing", async () => {
    reduceMotion(true);
    seed({ status: baseStatus({ phase: "syncing", pendingEntries: 40 }) });
    const { container } = await renderSettled();
    expect(container.querySelector(".lucide-refresh-cw")).toBeTruthy();
    expect(spins(container)).toBe(false);
  });
});
