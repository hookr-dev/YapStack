import type {
  RecoveryCodeNotice,
  RecoveryCodeOutcome,
  RecoveryCodeStatusDto,
  RecoveryCodeStop,
} from "@/lib/types";
import type { GalleryState } from "./states";
import { status, syncPage } from "./sync-states";

const CODE = "K7QMR2XJWD4TNB6HP3VZ8C5FLQ2YGA7S";
const never = () => new Promise(() => {});

const recovery = (overrides: Partial<RecoveryCodeStatusDto> = {}): RecoveryCodeStatusDto => ({
  biometrics: true,
  problem: null,
  changedAt: null,
  waiting: false,
  lastCode: null,
  notice: null,
  ...overrides,
});

const rejects = (reason: RecoveryCodeStop) => () => Promise.reject(reason);
const outcome = (result: RecoveryCodeOutcome) => ({ sync_activate_recovery_code: () => result });
const UNCONFIRMED: RecoveryCodeOutcome = { outcome: "unknown", why: { reason: "unreachable" } };
const notActive = (why: RecoveryCodeStop, canRetry = false) =>
  outcome({ outcome: "notActive", why, canRetry });

// ----- Getting there -----

async function until<T>(find: () => T | null | undefined): Promise<T> {
  for (const end = Date.now() + 10_000; ; ) {
    const found = find();
    if (found) return found;
    if (Date.now() > end) throw new Error(`Never got there: ${find}`);
    await new Promise((r) => setTimeout(r, 20));
  }
}

const button = (name: string) =>
  until(() =>
    [...document.querySelectorAll("button")].find(
      (b) => !b.disabled && (b.getAttribute("aria-label") ?? b.textContent?.trim()) === name,
    ),
  );
const click = async (name: string) => (await button(name)).click();
const heading = (text: string) =>
  until(() =>
    [...document.querySelectorAll("[data-slot=dialog-title]")].find((h) => h.textContent === text),
  );

async function type(selector: string, text: string) {
  const input = await until(() => document.querySelector<HTMLInputElement>(selector));
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, text);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

const showRow = async () => {
  const label = await until(() =>
    [...document.querySelectorAll("[data-settings-card] div")].find(
      (d) => d.childElementCount === 0 && d.textContent === "Recovery code",
    ),
  );
  label.scrollIntoView?.({ block: "center" });
};
const open = () => click("Replace recovery code");
const toSave = async () => {
  await open();
  await click("Use Touch ID");
  await heading("Save your new code");
};
const toSwitch = async () => {
  await toSave();
  await click("I saved it");
  await heading("Switch to the new code");
};
const send = async () => {
  await toSwitch();
  await type("#recovery-code-end", CODE.slice(-4));
  await click("Switch codes");
};
const sendTo = (title: string) => async () => {
  await send();
  await heading(title);
};

// ----- The states -----

interface Fixture {
  id: string;
  label: string;
  now?: Partial<RecoveryCodeStatusDto>;
  commands?: Record<string, unknown>;
  drive?: () => Promise<void>;
  narrow?: boolean;
}

const notice = (n: RecoveryCodeNotice) => ({ changedAt: "2026-12-12T10:00:00Z", notice: n });

const FIXTURES: Fixture[] = [
  { id: "row", label: "Row, code from sign-up", drive: showRow },
  { id: "row-replaced", label: "Row, replaced once", now: { changedAt: "2026-12-12T10:00:00Z" }, drive: showRow },
  { id: "row-relay-update", label: "Row, Relay needs an update", now: { problem: { reason: "relayNeedsUpdate" } }, drive: showRow },
  { id: "row-unreachable", label: "Row, Relay unreachable", now: { problem: { reason: "unreachable" } }, drive: showRow },
  {
    id: "row-unsettled",
    label: "Row, switch not confirmed",
    drive: async () => {
      await sendTo("Keep all your codes for now")();
      await click("Later");
      await button("Try again to switch recovery codes");
      await showRow();
    },
  },
  { id: "row-restarted", label: "Row, switch never arrived", now: { lastCode: "unconfirmed" }, drive: showRow },
  { id: "row-restarted-offline", label: "Row, not confirmed before a restart, Relay unreachable", now: { lastCode: "unconfirmed", problem: { reason: "unreachable" } }, drive: showRow },
  { id: "notice-elsewhere", label: "Notice, replaced on another device", now: notice({ kind: "changedElsewhere", device: "Office PC", version: 2 }) },
  { id: "notice-went-back", label: "Notice, Relay went back to an older code", now: notice({ kind: "wentBack", version: 2 }) },
  { id: "notice-active", label: "Notice, last code is active", now: notice({ kind: "lastCodeActive", version: 2 }) },
  { id: "notice-earlier-active", label: "Notice, an earlier code is active", now: notice({ kind: "earlierCodeActive", version: 2 }) },
  { id: "notice-not-active", label: "Notice, last code isn't active", now: notice({ kind: "lastCodeNotActive", version: 2 }) },
  { id: "check", label: "1. Check, Touch ID", drive: async () => { await open(); await button("Use Touch ID"); } },
  { id: "check-password", label: "1. Check, password (Windows)", now: { biometrics: false }, drive: async () => { await open(); await heading("Replace recovery code"); } },
  {
    id: "check-wrong-password",
    label: "1. Check, wrong password",
    now: { biometrics: false },
    commands: { sync_make_recovery_code: rejects({ reason: "wrongPassword" }) },
    drive: async () => {
      await open();
      await type("#recovery-code-password", "not the password");
      await click("Make a new code");
      await until(() => document.querySelector("[role=dialog] [role=alert]"));
    },
  },
  ...(
    [
      ["check-not-passed", "1. Check, Touch ID not matched", { reason: "checkNotPassed" }],
      ["check-password-needed", "1. Check, Touch ID no longer counts", { reason: "passwordNeeded" }],
      ["check-key-mismatch", "1. Check, this device can't make one", { reason: "keyMismatch" }],
    ] as [string, string, RecoveryCodeStop][]
  ).map(([id, label, why]) => ({
    id,
    label,
    commands: { sync_make_recovery_code: rejects(why) },
    drive: async () => {
      await open();
      await click("Use Touch ID");
      await until(() => document.querySelector("[role=dialog] [role=alert]"));
    },
  })),
  {
    id: "check-closing",
    label: "1. Check, closed while it runs",
    commands: { sync_make_recovery_code: never },
    drive: async () => {
      await open();
      await click("Use Touch ID");
      await click("Close");
      await until(() => document.querySelector("[role=dialog] [role=alert]"));
    },
  },
  { id: "save", label: "2. Save the new code", drive: toSave },
  { id: "switch", label: "3. Switch", drive: toSwitch },
  { id: "switch-mismatch", label: "3. Switch, wrong characters", drive: async () => { await toSwitch(); await type("#recovery-code-end", "AAAA"); } },
  { id: "switching", label: "3. Switching", commands: { sync_activate_recovery_code: never }, drive: send },
  { id: "discard", label: "Closing before the switch", drive: async () => { await toSave(); await click("Cancel"); await heading("Discard the new code?"); } },
  { id: "active", label: "4. Active", drive: sendTo("Your new code is active") },
  { id: "unknown", label: "4. Not confirmed", commands: outcome(UNCONFIRMED), drive: sendTo("Keep all your codes for now") },
  { id: "unknown-again", label: "4. Not confirmed again", commands: outcome(UNCONFIRMED), drive: async () => { await sendTo("Keep all your codes for now")(); await click("Try again"); await until(() => document.querySelector("[role=dialog] [role=alert]")); } },
  { id: "unknown-signed-out", label: "4. Not confirmed, signed out", commands: outcome({ outcome: "unknown", why: { reason: "signedOut" } }), drive: sendTo("Keep all your codes for now") },
  { id: "unknown-no-code", label: "4. Not confirmed, can't be sent again", commands: outcome({ outcome: "unknown", why: { reason: "noCode" } }), drive: sendTo("Keep all your codes for now") },
  {
    id: "settling",
    label: "Trying again from the row",
    drive: async () => {
      await sendTo("Keep all your codes for now")();
      await click("Later");
      await click("Try again to switch recovery codes");
      await heading("Checking your codes");
    },
  },
  { id: "replaced", label: "4. Another device was first", commands: outcome({ outcome: "replaced", device: "Office PC", thisDevice: false }), drive: sendTo("The new code won't work") },
  { id: "replaced-here", label: "4. An earlier code from here was first", commands: outcome({ outcome: "replaced", device: "MacBook Pro", thisDevice: true }), drive: sendTo("The new code won't work") },
  { id: "not-active-retry", label: "4. Not active, can try again", commands: notActive({ reason: "unreachable" }, true), drive: sendTo("The new code isn't active yet") },
  { id: "not-active-retry-failed", label: "4. Not active, can try again, technical reason", commands: notActive({ reason: "failed", message: "database is locked" }, true), drive: sendTo("The new code isn't active yet") },
  { id: "not-active", label: "4. Not active, not approved", commands: notActive({ reason: "notApproved" }), drive: sendTo("The new code won't work") },
  { id: "not-active-no-code", label: "4. Not active, code dropped", commands: notActive({ reason: "noCode" }), drive: sendTo("The new code won't work") },
  { id: "not-active-failed", label: "4. Not active, technical reason", commands: notActive({ reason: "failed", message: "crypto error: AEAD open failed" }), drive: sendTo("The new code won't work") },
  { id: "narrow-notice", label: "Narrowest window, notice", narrow: true, now: notice({ kind: "changedElsewhere", device: "DESKTOP-9F3K2L1M8Q7R6T5V4W3X2Y1Z0-RESEARCH-LAB", version: 2 }) },
  { id: "narrow-save", label: "Narrowest window, save", narrow: true, drive: toSave },
  { id: "narrow-wrong", label: "Narrowest window, wrong characters", narrow: true, drive: async () => { await toSwitch(); await type("#recovery-code-end", "AAAA"); } },
  { id: "narrow-unknown", label: "Narrowest window, not confirmed", narrow: true, commands: outcome(UNCONFIRMED), drive: sendTo("Keep all your codes for now") },
];

/** Settings › Sync with the recovery code's row, notices and each step of replacing it. */
export const RECOVERY_CODE_STATES: GalleryState[] = FIXTURES.map((f) => ({
  ...syncPage({ id: f.id, label: f.label, sync: status() }),
  id: `recovery-code-${f.id}`,
  // The narrowest window the app allows.
  ...(f.narrow ? { width: 800, height: 600 } : {}),
  commands: () => {
    let waiting = false;
    return {
      sync_recovery_code_status: () => recovery({ ...f.now, ...(waiting && { waiting, lastCode: "unconfirmed" }) }),
      sync_make_recovery_code: { recoveryCode: CODE },
      sync_activate_recovery_code: { outcome: "active" },
      ...f.commands,
      ...((f.id === "row-unsettled" || f.id === "settling") && {
        sync_activate_recovery_code: () => {
          if (waiting) return never();
          waiting = true;
          return UNCONFIRMED;
        },
      }),
    };
  },
  drive: f.drive,
}));
