import { Settings } from "lucide-react";
import { SettingsPanel } from "@/components/SettingsPanel";
import { sidebarRowClass } from "@/components/sidebar-row";
import { SyncStatusGlyph } from "@/components/SyncStatusGlyph";
import type { DeviceRosterEntry, SyncStatus } from "@/lib/sync";
import type { KeyStopKind } from "@/lib/types";
import { button, click, type, until } from "./drive";
import type { GalleryState } from "./states";

const SERVER_URL = "https://relay.example.com";
const EMAIL = "you@example.com";
const HOUR = 3_600_000;
const ago = (ms: number) => new Date(Date.now() - ms).toISOString();

const device = (
  fingerprint: string,
  label: string,
  platform: string,
  rest: Partial<DeviceRosterEntry> = {},
): DeviceRosterEntry => ({ fingerprint, label, platform, isSelf: false, pending: false, ...rest });

const self = device("K7QMR2XJWD4TNB6H", "MacBook Pro", "macos", { isSelf: true });
const office = device("P3VZ8C5FLQ2YGA7S", "Office PC", "windows", { lastSeen: ago(20 * 60_000) });
const laptop = device("W6HTE4NKJX9RMD2B", "Old laptop", "windows", { lastSeen: ago(22 * 24 * HOUR) });
const asking = device("T5BGU7QLFA3CXZ8P", "Studio PC", "windows", { pending: true });

export function status(overrides: Partial<SyncStatus> = {}): SyncStatus {
  return {
    phase: "connected",
    serverUrl: SERVER_URL,
    email: EMAIL,
    deviceFingerprint: self.fingerprint,
    roster: [self, office, laptop],
    vaultKeyEpoch: 1,
    rosterFingerprint: "H4DNS8WYKE2QVJ6M",
    syncEnabled: true,
    lastError: null,
    pendingEntries: 0,
    pendingBytes: 0,
    ackedThisSession: 0,
    lastSuccess: ago(5_000),
    pullBehind: 0,
    cryptoQuarantined: 0,
    audioUploadOutstanding: 0,
    audioBackfillOutstanding: 0,
    audioUploadFailed: 0,
    audioUploadedTotal: 48,
    audioBackfillComplete: true,
    ...overrides,
  };
}

// What Rust and the Relay really send, so the page is judged on real text.
const UNREACHABLE = "relay unreachable: error sending request";
const NO_ANSWER = "error sending request for url (https://relay.example.com/devices)";
const UNAUTHORIZED = 'relay error 401: {"code":"unauthorized","message":"invalid credentials"}';
const CANT_RENEW = "Your sign-in expired. Sign in again.";
const EXPIRED = "Your session expired. Sign in again to resume sync.";

interface SyncFixture {
  id: string;
  label: string;
  sync: SyncStatus | null;
  email?: string | null;
}

const FIXTURES: SyncFixture[] = [
  { id: "off", label: "Off", sync: null, email: null },
  { id: "checking", label: "Checking on launch", sync: null },
  { id: "waiting", label: "Waiting for approval", sync: status({ syncEnabled: false, phase: "connecting", roster: [{ ...self, pending: true }, office] }) },
  { id: "waiting-unchecked", label: "Waiting, approval can't be checked", sync: status({ syncEnabled: false, phase: "connecting", roster: [{ ...self, pending: true }, office], lastError: NO_ANSWER }) },
  { id: "paused", label: "Signed in, sync off", sync: status({ syncEnabled: false, phase: "connecting" }) },
  { id: "not-listed", label: "Signed in, device not listed", sync: status({ syncEnabled: false, phase: "connecting", roster: [office] }) },
  { id: "paused-refused", label: "Sync off, sign-in turned down", sync: status({ syncEnabled: false, phase: "connecting", roster: [], lastError: UNAUTHORIZED }) },
  { id: "paused-expired", label: "Sync off, sign-in can't be renewed", sync: status({ syncEnabled: false, phase: "auth_expired", roster: [], lastError: CANT_RENEW }) },
  { id: "paused-unreachable", label: "Sync off, no answer", sync: status({ syncEnabled: false, phase: "connecting", roster: [], lastError: NO_ANSWER }) },
  { id: "paused-unreadable", label: "Sync off, unreadable changes", sync: status({ syncEnabled: false, phase: "connecting", cryptoQuarantined: 3 }) },
  { id: "starting", label: "Setting up: first check", sync: status({ lastSuccess: null, audioUploadedTotal: 0, roster: [self] }) },
  { id: "first-upload", label: "Setting up: first upload", sync: status({ phase: "syncing", lastSuccess: null, pendingEntries: 137, pendingBytes: 71_303_168, ackedThisSession: 263, audioUploadOutstanding: 42, audioBackfillOutstanding: 42, audioUploadedTotal: 6, roster: [self] }) },
  { id: "asking", label: "Another device asks to join", sync: status({ roster: [self, asking, office] }) },
  { id: "sending", label: "Sending a few changes", sync: status({ phase: "syncing", pendingEntries: 2 }) },
  { id: "recordings", label: "Backing up recordings", sync: status({ audioUploadOutstanding: 2, audioUploadedTotal: 46 }) },
  { id: "catching-up", label: "Getting changes", sync: status({ phase: "catching_up", pullBehind: 42 }) },
  { id: "up-to-date", label: "Up to date", sync: status() },
  { id: "expired", label: "Sign-in expired", sync: status({ phase: "auth_expired", roster: [], lastError: EXPIRED }) },
  { id: "unreachable", label: "Relay unreachable", sync: status({ phase: "unreachable", roster: [], lastError: UNREACHABLE }) },
  { id: "update", label: "Update needed", sync: status({ capabilityNotice: { kind: "update-required" } }) },
  { id: "update-expired", label: "Update needed, sign-in expired", sync: status({ phase: "auth_expired", roster: [], lastError: EXPIRED, capabilityNotice: { kind: "update-required" } }) },
  { id: "update-unreachable", label: "Update needed, Relay unreachable", sync: status({ phase: "unreachable", roster: [], lastError: UNREACHABLE, capabilityNotice: { kind: "update-required" } }) },
  {
    id: "blocked",
    label: "Waiting for other devices to update",
    sync: status({
      phase: "syncing",
      pendingEntries: 9,
      capabilityNotice: {
        kind: "waiting-for-devices",
        blockers: [{ label: laptop.label, platform: "windows", lastSeen: ago(22 * 24 * HOUR), fingerprint: laptop.fingerprint }],
      },
    }),
  },
  { id: "error", label: "Error, with failed recordings", sync: status({ lastError: "A queued change (#1182, ~31 MiB on the wire) is too large to sync and was held back.", audioUploadFailed: 2 }) },
  { id: "audio-missing", label: "Audio missing", sync: status({ audioMissing: 1 }) },
  { id: "audio-missing-only", label: "Audio missing, nothing backed up", sync: status({ audioMissing: 3, audioUploadedTotal: 0 }) },
  { id: "audio-missing-several", label: "Several missing", sync: status({ audioMissing: 3 }) },
  { id: "audio-missing-failed", label: "Audio missing, others failed", sync: status({ audioMissing: 3, audioUploadFailed: 2 }) },
  { id: "audio-missing-failed-one", label: "One missing, one failed", sync: status({ audioMissing: 1, audioUploadFailed: 1 }) },
  { id: "unreadable", label: "Unreadable changes", sync: status({ cryptoQuarantined: 3 }) },
  { id: "removed", label: "This device was removed", sync: status({ removed: true, roster: [office, laptop] }) },
  {
    id: "long-names",
    label: "Long device names",
    sync: status({
      roster: [
        { ...self, label: "Alexandria's MacBook Pro 16-inch for travel and field interviews (2026)" },
        { ...asking, label: "DESKTOP-9F3K2L1M8Q7R6T5V4W3X2Y1Z0-RESEARCH-LAB-WORKSTATION-NORTH-BUILDING" },
        office,
      ],
    }),
  },
];

/** Settings › Sync in each state the page can be in. */
export const SYNC_STATES: GalleryState[] = FIXTURES.map(syncPage);

export function syncPage({ id, label, sync, email = EMAIL }: SyncFixture): GalleryState {
  return {
    id: `sync-${id}`,
    label,
    width: 1100,
    height: 900,
    store: () => ({
      settingsRequest: "sync",
      syncStatus: sync,
      relayConn: { kind: "idle" },
      syncConfig: {
        serverUrl: email ? SERVER_URL : "",
        syncEnabled: !!sync?.syncEnabled,
        email,
        deviceFingerprint: null,
      },
      refreshSyncStatus: async () => {},
    }),
    commands: () => ({
      sync_recovery_code_status: {
        biometrics: true,
        problem: null,
        changedAt: null,
        waiting: false,
        lastCode: null,
        notice: null,
      },
    }),
    render: () => (
      <div className="flex h-screen bg-background text-foreground">
        <SettingsPanel />
      </div>
    ),
  };
}

// What `key_stop.rs` says.
const STOPS: Record<KeyStopKind, string> = {
  relayWentBack:
    "Your Relay went back to an earlier encryption key, so nothing is being sent. Update YapStack to go on. Don't sign out: that deletes this computer's newer keys.",
  notConfirmed:
    "Your account's encryption key was changed, but this computer couldn't confirm it. Sign in again to go on.",
  removedDeviceBack:
    "The device list on your Relay brings back a device that was removed. Nothing was changed. Update YapStack to go on.",
  otherKey:
    "The account on your Relay has a different key from this computer's. Nothing was changed. Update YapStack to go on.",
  earlierKeysUnreadable:
    "Your account's earlier keys on the Relay can't be opened. Nothing was changed. Ask whoever runs the Relay.",
  listDoesntFit:
    "The device list on your Relay doesn't fit this account's key. Nothing was changed. Ask whoever runs the Relay.",
};
const RESTORED =
  "The device list on your Relay is older than the one this device last checked. Nothing was changed. If you restored the Relay from a backup, sign in again.";

const stopped = (kind: KeyStopKind, rest: Partial<SyncStatus> = {}) =>
  status({ keyStop: { kind, message: STOPS[kind] }, signingOutMayDeleteKeys: true, ...rest });
const dialogError = () => until(() => document.querySelector("[role$=dialog] [role=alert]"));

interface StopFixture extends SyncFixture {
  commands?: Record<string, unknown>;
  drive?: () => Promise<void>;
}

const signInTo = async () => {
  await click("Sign in again");
  await click("Continue");
  await type("#wizard-password", "the password");
  await click("Sign in");
};

const STOP_FIXTURES: StopFixture[] = [
  { id: "went-back", label: "Relay on an earlier key", sync: stopped("relayWentBack") },
  { id: "not-confirmed", label: "Key change not confirmed", sync: stopped("notConfirmed") },
  { id: "removed-back", label: "List brings back a removed device", sync: stopped("removedDeviceBack") },
  { id: "other-key", label: "After signing in again: different key", sync: stopped("otherKey") },
  { id: "earlier-keys", label: "After signing in again: earlier keys don't open", sync: stopped("earlierKeysUnreadable") },
  { id: "list", label: "After signing in again: list doesn't fit", sync: stopped("listDoesntFit") },
  { id: "expired-off", label: "Stopped, sync off and sign-in expired", sync: stopped("otherKey", { syncEnabled: false, phase: "auth_expired", roster: [], lastError: CANT_RENEW }) },
  { id: "off", label: "Stopped, sync off", sync: stopped("relayWentBack", { syncEnabled: false, phase: "connecting" }) },
  { id: "expired", label: "Stopped, sign-in expired", sync: stopped("relayWentBack", { phase: "auth_expired", roster: [], lastError: EXPIRED }) },
  { id: "recordings", label: "Stopped with recordings left", sync: stopped("relayWentBack", { audioUploadOutstanding: 3 }) },
  {
    id: "add-device",
    label: "Add device: the account details can't be read",
    sync: status(),
    commands: {
      sync_pairing_offered: "offered",
      sync_pair_start: () => Promise.reject("This device's account details couldn't be read. Sign in again."),
    },
    drive: async () => { await click("Add device"); await click("Make a code"); await dialogError(); },
  },
  {
    id: "sign-in-refused",
    label: "Signing in again finds a different key",
    sync: stopped("notConfirmed"),
    commands: { sync_login_begin: { saltMismatch: false }, sync_login_finish: () => Promise.reject(STOPS.otherKey) },
    drive: async () => { await signInTo(); await dialogError(); },
  },
  {
    id: "sign-out",
    label: "Signing out while stopped",
    sync: stopped("relayWentBack"),
    drive: async () => { await click("Sign out"); await until(() => document.querySelector("[role=alertdialog]")); },
  },
  {
    id: "change-relay",
    label: "Changing the Relay while stopped",
    sync: stopped("relayWentBack"),
    drive: async () => { await click("Change Relay"); await until(() => document.querySelector("[role=alertdialog]")); },
  },
  {
    id: "password",
    label: "Changing the password while stopped",
    sync: stopped("relayWentBack"),
    drive: async () => { await click("Change password"); await until(() => document.querySelector("#pw-current")); },
  },
  {
    id: "restored",
    label: "Not stopped: removing a device after a restore",
    sync: status(),
    commands: { sync_remove_device: () => Promise.reject(RESTORED) },
    drive: async () => {
      await click("Details for Old laptop");
      await click("Remove Old laptop");
      await type("[role=alertdialog] input", "the password");
      await until(() => document.querySelector<HTMLButtonElement>("[role=alertdialog] button[type=submit]:enabled")).then((b) => b.click());
      await dialogError();
      await button("Sign in again");
    },
  },
  {
    id: "not-listed",
    label: "Setup: the Relay doesn't list this device",
    sync: status({ syncEnabled: false, phase: "connecting", roster: [office] }),
    drive: async () => { await click("Turn on sync"); await button("Sign in again"); },
  },
  {
    id: "not-listed-turn-on",
    label: "Turning on: the Relay doesn't list this device",
    sync: status({ syncEnabled: false, phase: "connecting" }),
    commands: {
      sync_account_switch: null,
      sync_enable: () => Promise.reject("Your Relay doesn't list this device, so it can't sync yet. Update YapStack and the Relay, then sign in again."),
    },
    drive: async () => {
      await click("Turn on sync");
      await until(() => document.querySelector<HTMLButtonElement>("[role=dialog] button:enabled.w-full")).then((b) => b.click());
      await dialogError();
    },
  },
];

const stopState = ({ commands, drive, ...page }: StopFixture): GalleryState => {
  const base = syncPage(page);
  return { ...base, id: `sync-stop-${page.id}`, commands: () => ({ ...base.commands?.(), ...commands }), drive };
};
// The narrowest window the app allows.
const narrow = (state: GalleryState): GalleryState => ({
  ...state,
  id: state.id.replace("stop-", "stop-narrow-"),
  label: `Narrowest window: ${state.label}`,
  width: 800,
  height: 600,
});

/** Settings › Sync when this device can't go on with the account's key, and what is near it. */
export const KEY_STOP_STATES: GalleryState[] = STOP_FIXTURES.flatMap((f) => [
  stopState(f),
  narrow(stopState(f)),
]);

/** The sidebar footer's Settings row and its sync glyph. */
export const SIDEBAR_SYNC_STATES: GalleryState[] = (
  [
    ["sending", "Sending a few changes"],
    ["catching-up", "Getting changes"],
    ["recordings", "Backing up recordings"],
    ["up-to-date", "Up to date"],
    ["blocked", "Waiting for other devices to update"],
    ["stop-went-back", "Sync stopped"],
  ] as const
).map(([id, label]) => {
  const page = [...SYNC_STATES, ...KEY_STOP_STATES].find((s) => s.id === `sync-${id}`)!;
  return {
    id: `sidebar-sync-${id}`,
    label,
    width: 240,
    height: 56,
    store: page.store,
    render: () => (
      <div className="border-t border-sidebar-border bg-sidebar px-2 py-2">
        <div className="flex items-center gap-1">
          <button className={sidebarRowClass(false, "flex-1")} aria-label="Settings">
            <Settings className="h-3.5 w-3.5 shrink-0" />
            Settings
          </button>
          <SyncStatusGlyph />
        </div>
      </div>
    ),
  };
});
