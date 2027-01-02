// YapStack Sync — frontend IPC seam + pure display logic.
//
// The crypto ceremonies (Argon2id stretch, envelope wrapping, roster signing)
// and the vault key at rest run in Rust (`yapstack-crypto` + OS keychain), NOT
// in the webview: keeping the master/vault keys out of the JS heap and out of
// localStorage is the whole point (CRYPTO_SPEC §10 and A8). This module is
// the thin, hand-typed `invoke` boundary the Rust `sync` commands implement,
// plus the pure formatting helpers the key-management UI renders.
//
// The commands are hand-typed here (not via the Specta bindings in
// `lib/types.ts`) on purpose: the Rust `sync` integration ships behind an
// off-by-default cargo feature (it links the pinned cr-sqlite CRR bundle, which
// needs nightly + panic=abort). Typing the boundary by hand keeps the frontend
// compiling and testable independent of that feature build. When the feature is
// enabled the Rust command names/shapes below are the contract both sides meet.

import { invoke } from "@tauri-apps/api/core";
import type {
  KeyStopDto,
  NewPairingDto,
  NewRecoveryCodeDto,
  PairingOfferDto,
  RecoveryCodeOutcome,
  RecoveryCodeStatusDto,
  TrustedPairingDto,
} from "./types";

/**
 * Default relay URL for a fresh install: none. Sync is self-hosted today (README), and the
 * Sync page gates account actions until a relay URL is entered, so a first-run user is
 * walked to the server step instead of failing against a host that does not exist. Set
 * this to the hosted relay's origin when one launches.
 */
export const DEFAULT_SYNC_SERVER_URL = "";

// ----- Wire types (contract with the Rust `sync` command surface) -----

/** `sync_probe` success (T025). A version gap rides here as `versionAdvisory` — it is
 *  advisory ("update this app"), never a probe failure. */
export interface RelayProbeOk {
  engineVersion: string;
  protocolVersion: number;
  /** Elapsed request→response head, milliseconds. */
  latencyMs: number;
  /** The URL actually probed after normalization (scheme prepended when schemeless,
   *  trailing slashes stripped) — echo/persist this, not the raw input. */
  normalizedUrl: string;
  /** Present ONLY when this client is behind the relay's published minimum. */
  versionAdvisory: RelayVersionAdvisory | null;
}

export interface RelayVersionAdvisory {
  /** Minimum client version the relay publishes (§0.3). */
  minClientVersion: string;
  /** Verbatim advisory line to surface. */
  raw: string;
}

/** Typed `sync_probe` failure. The `invoke` promise REJECTS with this object (not the ok
 *  payload); `kind` discriminates and `raw` is always the verbatim detail, surfaced to the
 *  user. `unreachable` also absorbs TLS errors that rustls cannot distinguish from a plain
 *  connect failure (the verbatim chain still rides in `raw`). */
export type RelayProbeError =
  | { kind: "unreachable"; raw: string }
  | { kind: "tls-error"; raw: string }
  | { kind: "not-a-relay"; raw: string };

/**
 * Store-side connection health for the relay URL field — a SEPARATE axis from
 * the sync `phase` (§1b two-tier rule: connection health short-circuits sync
 * phase in `deriveSyncDisplay`). Driven only by explicit probes today:
 *
 *   idle     — never probed / field just edited (reset).
 *   testing  — a probe is in flight.
 *   ok       — reachable relay; carries the T025 success payload. A version gap
 *              rides as `versionAdvisory` (advisory, still saveable) — it is NOT
 *              a failure kind (the §1b sketch predates T025; T025's shape wins).
 *   unreachable / tls-error / not-a-relay — the three typed probe failures, each
 *              with the verbatim `raw` chain (must-preserve).
 */
export type RelayConnState =
  | { kind: "idle" }
  | { kind: "testing" }
  | {
      kind: "ok";
      engineVersion: string;
      protocolVersion: number;
      latencyMs: number;
      normalizedUrl: string;
      versionAdvisory: RelayVersionAdvisory | null;
    }
  | { kind: "unreachable"; raw: string }
  | { kind: "tls-error"; raw: string }
  | { kind: "not-a-relay"; raw: string };

export type SyncPhase =
  | "disconnected"
  | "connecting"
  | "connected"
  | "syncing" // a push is in flight — unacked entries remain in the outbox (T024)
  | "catching_up" // outbox drained, but the PULL is still behind the relay tip (R12)
  | "auth_expired" // session expired; the drain stopped and needs a fresh sign-in (T023)
  | "unreachable" // drain hit a typed transport connectivity failure — relay unreachable (R3)
  | "error";

export interface DeviceRosterEntry {
  /** `SHA-256(ed25519_pub)` → base32 4×4, per CRYPTO_SPEC §7.5.5. */
  fingerprint: string;
  /** True for the device this app instance is running on. */
  isSelf: boolean;
  /** Pending devices are awaiting approval by an existing device. */
  pending: boolean;
  label: string | null;
  /** "macos" | "windows" | "linux" as reported at enrollment; null when unknown. */
  platform: string | null;
  /** RFC 3339 time of a pull the relay recorded for this device. Re-stamped at most hourly
   *  and also for pulls the relay refused, so show it only through
   *  {@link formatDeviceLastSeen}. Null when the relay has none. */
  lastSeen?: string | null;
  /** A waiting device's request, which Decline names (CRYPTO_SPEC §15.10). */
  requestId?: string | null;
  /** Decline is offered for this device: it waits, the Relay can decline, and the device
   *  list this device saved doesn't already list it. */
  canDecline?: boolean;
  /** The number shown when this device paired it (CRYPTO_SPEC §15.4 step 11). Null for a
   *  device it didn't pair. */
  pairedNumber?: string | null;
}

/** The trusted computer's side of a pairing (CRYPTO_SPEC §15.4), as the app sends it. The
 *  generated type, so the field names are the ones on the wire. */
export type TrustedPairing = TrustedPairingDto;

/** Whether the Relay offers pairing (§15.11): it does, it needs an update, or it can't be
 *  reached right now. */
export type PairingOffer = PairingOfferDto;

/** How the trusted computer checks the user before adding a device (PD1). */
export interface IdentityCheck {
  name: string;
  /** A fingerprint or face can be used. Otherwise the account password. */
  biometrics: boolean;
}

/** The new computer's side of a pairing (CRYPTO_SPEC §15.4), as the app sends it. */
export type NewPairing = NewPairingDto;

/** A pairing that ended, with nothing left to do on it: opening setup again starts fresh
 *  rather than showing the old reason. */
export function pairingIsOver(p: NewPairing | null): boolean {
  return p?.phase === "stopped" || (p?.phase === "otherAccount" && !p.ownId);
}

/** The question a paired computer asks before anything syncs (step 14). */
export interface PairedQuestion {
  number: string;
  name: string;
  email: string;
  relay: string;
  /** The address the account is saved under, for "Forget that account". */
  serverUrl: string;
}

/** Why Yes was refused. `forgetFirst`: this computer knows another account at that address,
 *  and forgetting it here is the way on. */
export interface PairedYesRefused {
  reason: string;
  forgetFirst: boolean;
}

/** A device that appeared on a checked device list since the one before (§15.9). */
export interface AddedDevice {
  name: string;
  fingerprint: string;
}

/** Devices other than this one that are awaiting approval (§7.5) — the approving side's
 *  to-do list. Empty before the first status fetch. */
export function pendingPeerDevices(status: SyncStatus | null): DeviceRosterEntry[] {
  return (status?.roster ?? []).filter((d) => d.pending && !d.isSelf);
}

/** True once the relay's device index lists THIS device as approved. Not the opposite of
 *  {@link isSelfPending}: when the index can't be read, neither is known. */
export function isSelfApproved(status: Pick<SyncStatus, "roster"> | null): boolean {
  return (status?.roster ?? []).some((d) => d.isSelf && !d.pending);
}

/** True while THIS device is enrolled but not yet approved by an existing device — it
 *  must wait (and cannot turn on sync) until then. */
export function isSelfPending(status: Pick<SyncStatus, "roster"> | null): boolean {
  return (status?.roster ?? []).some((d) => d.isSelf && d.pending);
}

export interface SyncStatus {
  phase: SyncPhase;
  serverUrl: string;
  /** Signed-in account email, null when signed out. */
  email: string | null;
  /** This device's fingerprint (base32 4×4), null before first enrollment. */
  deviceFingerprint: string | null;
  /** Signed device roster with per-entry pending/self flags. */
  roster: DeviceRosterEntry[];
  /** `vault_key_epoch` of the current signed roster (§7.4 anti-rollback). */
  vaultKeyEpoch: number | null;
  /** Roster fingerprint for out-of-band epoch comparison (§7.5.5). */
  rosterFingerprint: string | null;
  /** True once crr_migrate has run and the drain is live. */
  syncEnabled: boolean;
  /** Last connection / auth error surfaced verbatim (never auto-routed). */
  lastError: string | null;
  /** Unacked outbox entries still to push (0 == up to date). Drives the
   *  "Syncing — N remaining" indicator (T024). */
  pendingEntries: number;
  /** Total ciphertext bytes of those unacked entries (base64 upload is ~4/3). */
  pendingBytes: number;
  /** Entries acked since the current drain thread started (this session). */
  ackedThisSession: number;
  /** RFC3339 of the last fully-drained-and-reachable moment; null before the
   *  first successful drain. Rendered relative to now ("synced 2m ago"). */
  lastSuccess: string | null;
  /** R12: changesets still to PULL to reach the last-known relay tip (0 when caught
   *  up or the tip is unknown). Drives the "catching up (N to go)" copy. A device is
   *  "up to date" only when this is 0 AND `pendingEntries` is 0. */
  pullBehind: number;
  /** Item 1: DURABLE count of crypto-quarantined changesets — peer writes this device
   *  pulled but could not decrypt/decode (corruption, tampering, or a not-yet-arrived key
   *  epoch). Non-zero drives a persistent, non-dismissable warning row with a Retry
   *  affordance, shown INDEPENDENTLY of "up to date" (a caught-up device can still carry
   *  unreadable changesets). A potential tamper signal — never auto-dismissed. Optional so a
   *  legacy status snapshot (or a synthesized error-fallback state) reads as 0 via `?? 0`
   *  rather than forcing every SyncStatus producer to set it. */
  cryptoQuarantined?: number;
  /** Names of what stays on this device because it is over the 5 MB a relay accepts. */
  tooBigToSync?: string[];
  /** S2 — audio-upload lane, DISTINCT from changeset sync. Recordings still to
   *  seal+upload across both priorities (0 == every local recording is backed up). */
  audioUploadOutstanding: number;
  /** Of `audioUploadOutstanding`, the low-priority backfill of the existing library. */
  audioBackfillOutstanding: number;
  /** Audio blobs that failed to upload (needs attention; app-start + manual retry). */
  audioUploadFailed: number;
  /** Recordings made on this device whose audio is neither here nor on the relay. Optional so
   *  older status snapshots read as 0. */
  audioMissing?: number;
  /** Cumulative recordings the relay confirms it holds for this device. */
  audioUploadedTotal: number;
  /** Whether the one-time idempotent backfill walk has completed on this device. */
  audioBackfillComplete: boolean;
  /** This device was removed from the account by another device (§15.D): its sign-in is
   *  dying and writes are refused. Optional so older status snapshots read as false. */
  removed?: boolean;
  /** This device waited to join, and another device declined it (§15.10). */
  declined?: boolean;
  /** Devices added to the account since this device last checked, until dismissed (§15.9). */
  addedDevices?: AddedDevice[];
  /** Why sync stopped, when this device can't go on with the account's key. Optional so older
   *  status snapshots read as none. */
  keyStop?: KeyStopDto | null;
  /** Signing out may delete keys of the account that are nowhere else. Optional so older status
   *  snapshots read as false. */
  signingOutMayDeleteKeys?: boolean;
  /** ADR 0006 §5: a sync capability notice for lane status. Optional so older status
   *  snapshots read as none. */
  capabilityNotice?: SyncCapabilityNotice | null;
  /** ADR 0006 §5.9: this app is older than the relay's minimum, rechecked at drain
   *  start, on reconnect and every 15 min (last-seen kept while unreachable). Advisory. */
  versionAdvisory?: RelayVersionAdvisory | null;
  /** ADR 0006 §1: synced tables whose setup (a `CreateSyncTable` migration) didn't finish
   *  on this device. Non-empty shows the "restart to try again" notice. Optional so older
   *  status snapshots read as none. */
  syncTableSetupFailures?: string[];
  /** ADR 0006 §5.6: the workspace's levels as the relay last returned them (persisted per
   *  workspace), or null while no drain runs. UX only: read by
   *  {@link syncCapabilityFloorReached}, never an authorization to publish. */
  relayCapability?: { required: number; requested: number } | null;
}

/**
 * ADR 0006 §5.6, the UX-only feature gate: whether a feature that writes a table gated at
 * `level` is enabled. Always for level 0, and on a device that isn't syncing ("devices that
 * aren't syncing write freely"; the push path holds their rows once sync is enabled).
 * Whether it is syncing comes from `status`, or from `configSyncEnabled`
 * (`syncConfig.syncEnabled`, always loaded) before the first status arrives: a device that
 * never turned sync on has no status at all. A syncing device is off until a status
 * arrives, then on once the floor the relay last returned is at least `level`, an unknown
 * floor counting as 0. It never reads the roster.
 *
 * It looks at the floor only. A feature must also stay off while its own table is in
 * `status.syncTableSetupFailures` (its setup on this device didn't finish).
 */
export function syncCapabilityFloorReached(
  status: SyncStatus | null,
  configSyncEnabled: boolean,
  level: number,
): boolean {
  if (level <= 0) return true;
  if (!(status ? status.syncEnabled : configSyncEnabled)) return true;
  if (!status) return false;
  return (status.relayCapability?.required ?? 0) >= level;
}

/** One device holding up a sync capability raise (it reports a lower level). */
export interface CapabilityBlocker {
  label: string | null;
  platform: string | null;
  /** RFC 3339 time of the device's last pull. */
  lastSeen: string;
  /** Roster fingerprint when the device is in the current roster (so it can be removed). */
  fingerprint: string | null;
}

export type SyncCapabilityNotice =
  /** The relay refused this device's pull: only an app update clears it. */
  | { kind: "update-required" }
  /** Another device asked for a level this build lacks. A nudge, not a block. */
  | { kind: "another-device-needs-update" }
  /** This device's push is held until these devices update or are removed. */
  | { kind: "waiting-for-devices"; blockers: CapabilityBlocker[] }
  /** This device's push is held because the relay predates the capability gate. */
  | { kind: "relay-needs-update" };

export interface SignupRequest {
  serverUrl: string;
  email: string;
  password: string;
}

/** Returned ONCE from signup. The recovery code is shown exactly once and the
 *  UI MUST force the user to record it before proceeding (§6.1). */
export interface SignupResult {
  /** `AAAA-BBBB-…` 8×4 base32 recovery code (§6.1). Never persisted in JS. */
  recoveryCode: string;
  deviceFingerprint: string;
}

/** How a device on a refused list compares with the list this device saved. */
export type ServedDeviceMark = "known" | "new" | "removed";

export interface ServedDevice {
  name: string;
  fingerprint: string;
  mark: ServedDeviceMark;
}

/** A device list a sign-in was refused for (`sync_refused_device_list`). */
export interface RefusedDeviceList {
  devices: ServedDevice[];
  /** Names on the saved list that are not on this one. */
  missing: string[];
  /** False when the saved list's devices aren't known (saved by an earlier version). */
  savedMembersKnown: boolean;
  bringsBackRemoved: boolean;
  /** The list is signed with another vault key than the saved one. */
  otherKey: boolean;
}

export interface LoginBeginResult {
  /** True when the served `salt_enc` differs from this known device's cached
   *  baseline — a hostile-relay salt-substitution signal (§3.2 C3). The UI
   *  MUST refuse to proceed and surface the alert. */
  saltMismatch: boolean;
}

// ----- IPC boundary (implemented by the Rust `sync` feature) -----

/**
 * True when `err` is Tauri's rejection for an IPC command that is NOT REGISTERED in
 * this build — i.e. the whole `sync` cargo feature was compiled out, so none of the
 * `sync_*` commands exist.
 *
 * Error shape (verified against tauri 2.11, `src/webview/mod.rs`): when no invoke
 * handler claims the message, Tauri rejects the promise with the plain STRING
 * `Command <name> not found` — not an Error subclass, no code, no structured payload.
 * (The generated `generate_handler!` match returns `false` for an unknown command and
 * that fallback formats the message.)
 *
 * Matching is FULL EQUALITY against the specific command name, deliberately: a real
 * failure raised *by* a registered command can never be mistaken for "feature absent",
 * which is what a substring or /not found/ test would risk. `err` may arrive already
 * stringified (the store keeps `lastError` as a string), hence `unknown`.
 */
export function isCommandNotFound(err: unknown, command: string): boolean {
  const msg =
    typeof err === "string" ? err : err instanceof Error ? err.message : "";
  return msg === `Command ${command} not found`;
}

/** Resolves when the password change that is under way ends. It can outlive the screen that
 *  started it. */
export let passwordChange: Promise<void> | null = null;

export const syncCommands = {
  /** Typed relay probe (T025): reachability / TLS / not-a-relay are distinct classes and a
   *  version gap is advisory metadata on success. Normalizes the URL, enforces a 5s budget,
   *  and applies the 2xx-sentinel check (protocol_version + engine_version) so a bare proxy
   *  200 never reads as connected. Resolves with `RelayProbeOk`; REJECTS with a
   *  `RelayProbeError` the caller discriminates on `kind`. This is the only relay-metadata
   *  call. */
  probe: (serverUrl: string): Promise<RelayProbeOk> =>
    invoke("sync_probe", { serverUrl }),

  status: (): Promise<SyncStatus> => invoke("sync_status"),

  /** The person clicked Try again: read the password storage again if that failed, which may
   *  bring up the system's prompt, and start sync if it waits for that. */
  tryStorageAgain: (): Promise<void> => invoke("sync_try_storage_again"),

  /** Create account: derive keys, generate + wrap the vault key, store it in the
   *  OS keychain, self-enroll the epoch-0 roster (§3.2 C2). Returns the
   *  one-time recovery code for forced capture. */
  signup: (req: SignupRequest): Promise<SignupResult> =>
    invoke("sync_signup", { req }),

  /** Round 1 of two-round login (§3.2): send email, fetch `salt_enc`, run the
   *  known-device salt-mismatch check. */
  loginBegin: (serverUrl: string, email: string): Promise<LoginBeginResult> =>
    invoke("sync_login_begin", { serverUrl, email }),

  /** Round 2: derive `auth_key`, authenticate, unwrap the vault key, bootstrap
   *  the roster. New devices land `pending` until approved (§7.5). */
  loginFinish: (password: string): Promise<SyncStatus> =>
    invoke("sync_login_finish", { password }),

  /** Recover access with the base32 recovery code when the password is lost. */
  recover: (
    serverUrl: string,
    email: string,
    recoveryCode: string,
  ): Promise<SyncStatus> =>
    invoke("sync_recover", { serverUrl, email, recoveryCode }),

  /** After a sign-in was refused for the server's device list, take that exact list on the
   *  next sign-in to the same account (a server restored from a backup). */
  acceptDeviceList: (bringBackRemoved: boolean): Promise<void> =>
    invoke("sync_accept_device_list", { bringBackRemoved }),

  /** The device list the last sign-in was refused for, compared with the saved one. */
  refusedDeviceList: (): Promise<RefusedDeviceList | null> =>
    invoke("sync_refused_device_list"),

  /** Stop checking the salt this device remembers for an account. A new account on the server
   *  is then trusted, but a list that brings back a removed device still needs the restore
   *  prompt, and the same account is still compared with the saved device list. */
  forgetAccount: (serverUrl: string, email: string): Promise<void> =>
    invoke("sync_forget_account", { serverUrl, email }),

  /** Change the account password (CRYPTO_SPEC §4.3 / A9, SYNC_SPEC §5.6). `currentPassword`
   *  is required unless this device signed in with the recovery code in the last 15
   *  minutes. The salt, vault key and this device's tokens are unchanged; every other
   *  device is signed out by the relay and must sign in with the new password. */
  changePassword: (currentPassword: string | null, newPassword: string): Promise<void> => {
    const change = invoke<void>("sync_change_password", { currentPassword, newPassword });
    const over = () => {
      if (passwordChange === ended) passwordChange = null;
    };
    const ended = change.then(over, over);
    passwordChange = ended;
    return change;
  },

  /** Where the account's recovery code stands (CRYPTO_SPEC §16.7). This and
   *  `makeRecoveryCode` reject with a `RecoveryCodeStop`. */
  recoveryCodeStatus: (): Promise<RecoveryCodeStatusDto> => invoke("sync_recovery_code_status"),

  /** Check the owner and make a code that isn't active yet. Null asks for a fingerprint. */
  makeRecoveryCode: (password: string | null): Promise<NewRecoveryCodeDto> =>
    invoke("sync_make_recovery_code", { password }),

  /** Replace the old code with the one just made. Safe to call again. */
  activateRecoveryCode: (): Promise<RecoveryCodeOutcome> =>
    invoke("sync_activate_recovery_code"),

  /** Drop the code that was made. */
  cancelRecoveryCode: (): Promise<void> => invoke("sync_cancel_recovery_code"),

  dismissRecoveryCodeNotice: (version: number): Promise<void> =>
    invoke("sync_dismiss_recovery_code_notice", { version }),

  /** Turn sync on (SYNC_SPEC §6.1): refuse while pending/removed, run the idempotent
   *  cutover (the live DB becomes CRR-tracked, with a `.backup` kept), bind the account,
   *  then start the drain. Long-running on first enable. */
  enable: (): Promise<SyncStatus> => invoke("sync_enable"),

  /** Ask before `enable`: what stays with the old account if turning on sync switches this
   *  library to another one. Null when it doesn't. */
  accountSwitch: (): Promise<AccountSwitch | null> => invoke("sync_account_switch"),

  /** Approve a pending device by fingerprint: bump the roster counter, re-assert
   *  the live `vault_key_epoch`, re-sign, upload (§7.5.3). */
  approveDevice: (fingerprint: string): Promise<SyncStatus> =>
    invoke("sync_approve_device", { fingerprint }),

  signOut: (): Promise<void> => invoke("sync_sign_out"),

  /** Decline a waiting device's request to join, naming the request that was shown. */
  declineDevice: (fingerprint: string, requestId: string): Promise<SyncStatus> =>
    invoke("sync_decline_device", { fingerprint, requestId }),

  /** Dismiss the notice that a device was added. */
  dismissAddedDevice: (fingerprint: string): Promise<void> =>
    invoke("sync_dismiss_added_device", { fingerprint }),

  /** Whether the signed-in Relay offers pairing with a code. */
  pairingOffered: (): Promise<PairingOffer> => invoke("sync_pairing_offered"),

  /** Trusted computer: make a one-time code for a new device. */
  pairStart: (): Promise<TrustedPairing> => invoke("sync_pair_start"),

  /** Trusted computer: where the pairing is; null when none is open. */
  pairStatus: (): Promise<TrustedPairing | null> => invoke("sync_pair_status"),

  /** Trusted computer: the number shown on the new device. One try. */
  pairCompare: (number: string): Promise<TrustedPairing> =>
    invoke("sync_pair_compare", { number }),

  /** Trusted computer: how the user will be checked; null when nothing waits for it. */
  pairIdentityCheck: (): Promise<IdentityCheck | null> => invoke("sync_pair_identity_check"),

  /** Trusted computer: check with a fingerprint or face, then add the device. */
  pairAddWithBiometrics: (): Promise<TrustedPairing> =>
    invoke("sync_pair_add_with_biometrics"),

  /** Trusted computer: check with the account password, then add the device. */
  pairAddWithPassword: (password: string): Promise<TrustedPairing> =>
    invoke("sync_pair_add_with_password", { password }),

  /** Trusted computer: stop the pairing. */
  pairCancel: (): Promise<void> => invoke("sync_pair_cancel"),

  /** New computer: read a pasted code. Nothing is sent until the Relay is accepted. */
  pairReadCode: (text: string): Promise<NewPairing> => invoke("sync_pair_read_code", { text }),

  /** New computer: accept the Relay the code names and start. */
  pairAccept: (): Promise<NewPairing> => invoke("sync_pair_accept"),

  /** New computer: where the pairing is; null when none is open. */
  pairNewStatus: (): Promise<NewPairing | null> => invoke("sync_pair_new_status"),

  /** New computer: pair under a new id next time, after its own id was found on another
   *  account. Yes then replaces the old id. */
  pairStartAsNewDevice: (): Promise<void> => invoke("sync_pair_start_as_new_device"),

  /** New computer: stop the pairing. */
  pairNewCancel: (): Promise<void> => invoke("sync_pair_new_cancel"),

  /** New computer: the question that waits for an answer before anything syncs; null when none
   *  does. Rejects when the password storage can't be read, so nobody knows. */
  pairedQuestion: (): Promise<PairedQuestion | null> => invoke("sync_paired_question"),

  /** New computer: Yes. Signs this computer in; sync is then turned on. Rejects with a
   *  {@link PairedYesRefused}. */
  pairedYes: (): Promise<void> => invoke("sync_paired_yes"),

  /** New computer: No. Ends the sign-in and clears what was set up. */
  pairedNo: (): Promise<void> => invoke("sync_paired_no"),

  /** Remove another device from the account by fingerprint (§15.D): re-signs the roster
   *  without it and revokes its relay access. Never this device. */
  removeDevice: (fingerprint: string, password: string): Promise<SyncStatus> =>
    invoke("sync_remove_device", { fingerprint, password }),

  /** Turn sync off on this device while staying signed in: stops the lanes and persists
   *  the choice. The database stays prepared, so turning it back on resumes in place. */
  disable: (): Promise<SyncStatus> => invoke("sync_disable"),

  /** S2 manual-retry for the audio-upload lane: re-arm every `failed` blob so the
   *  uploader retries it next cycle. Resolves with the count re-armed. */
  retryFailedAudioUploads: (): Promise<number> =>
    invoke("audio_retry_failed_uploads"),

  /** Item 1 manual-retry for the crypto-quarantine warning: re-attempt decryption of every
   *  quarantined changeset under the current vault key + epoch (key-epoch recovery). Recovered
   *  changesets merge and leave the quarantine; corrupt/tampered ones stay flagged. Resolves
   *  with the number recovered. */
  retryCryptoQuarantine: (): Promise<number> =>
    invoke("sync_retry_crypto_quarantine"),

  /** S3 fetch-on-demand: resolve a missing part in D2 order (cache → fetch), joining the
   *  single in-flight download (one per part; concurrent views coalesce). Poll this while a
   *  track is fetching; it returns progress or a terminal state. `NotOnServer` stays the
   *  honest "audio is not on this device" case. `highPriority` (session view = true) puts the part
   *  in the queue's HIGH class ahead of background dictation prefetches, and promotes an
   *  already-queued normal part in place. */
  prepareAudioPart: (
    partId: string,
    opts?: { highPriority?: boolean },
  ): Promise<AudioPartPrepare> =>
    invoke("audio_prepare_part", {
      partId,
      highPriority: opts?.highPriority ?? false,
    }),

  /** S3: cancel an in-flight fetch AND reset the part's slot (also the retry seam — a
   *  subsequent `prepareAudioPart` starts a fresh download). */
  cancelAudioPart: (partId: string): Promise<void> =>
    invoke("audio_cancel_part", { partId }),

  /** S3.5 navigate-away: drop the part ONLY if it is still admission-queued; an in-flight
   *  download completes into the cache (bounded by the global cap). Resolves with whether
   *  a queued entry was dropped. */
  releaseAudioPart: (partId: string): Promise<boolean> =>
    invoke("audio_release_part", { partId }),

  /** Fetched-audio cache footprint (bytes + file count) for the sync panel row. */
  audioCacheStats: (): Promise<AudioCacheStats> => invoke("audio_cache_stats"),

  /** Clear the fetched-audio cache (skips in-flight fetches and their temps — never
   *  corrupts a running download; source audio is never touched). Resolves with the
   *  remaining footprint. */
  audioCacheClear: (): Promise<AudioCacheStats> => invoke("audio_cache_clear"),
};

export interface AccountSwitch {
  /** Recordings whose audio isn't on this device; null when they couldn't be counted. */
  recordingsLeft: number | null;
}

/** What to say before someone confirms an account switch, or null when nothing stays behind. */
export function recordingsLeftNotice(change: AccountSwitch | null): string | null {
  if (!change || change.recordingsLeft === 0) return null;
  const left = change.recordingsLeft;
  if (left === null) {
    return "Recordings that aren't on this device stay with the old account. YapStack couldn't count them.";
  }
  return left === 1
    ? "1 recording isn't on this device, so it stays with the old account."
    : `${left} recordings aren't on this device, so they stay with the old account.`;
}

/** For when even that can't be checked. It doesn't stop anyone from turning on sync. */
export const SWITCH_UNKNOWN_NOTICE =
  "YapStack couldn't check which recordings are on this device. If you're moving from another sync account, the ones that aren't here stay with it.";

/** Fetched-audio cache footprint as reported by `audio_cache_stats` / `audio_cache_clear`. */
export interface AudioCacheStats {
  bytes: number;
  files: number;
}

/**
 * S3 dictation fold-in — FIRE-AND-FORGET enqueue of a saved dictation's WAV onto the upload
 * queue. Dictation audio has no `session_audio_parts` row; the part identity is the
 * `dictation_history.id` itself. Mirrors {@link enqueueAudioForSession}: durable + idempotent
 * + backfill-healed, so we never await or surface failures (absent on no-sync builds).
 */
export function enqueueAudioForDictation(dictationId: string): void {
  if (!dictationId) return;
  void invoke("audio_enqueue_dictation", { dictationId }).catch(() => {});
}

// ----- S3 fetch-on-demand playback state machine (pure, unit-tested) -----

/** Per-part fetch state as reported by the Rust `audio_prepare_part` command (poll). */
export type AudioPartPrepare =
  | { state: "ready"; path: string }
  | { state: "fetching"; received: number; total: number }
  // Admitted but waiting for a global download permit (cap 2, FIFO).
  | { state: "queued" }
  | { state: "not_on_server" }
  // On neither this device nor the relay.
  | { state: "missing" }
  | { state: "unreachable" }
  // The relay rejected the bearer mid-fetch (401). Self-healing: the drain refreshes the
  // token and the cleared slot makes the next re-probe a real re-attempt.
  | { state: "auth_expired" }
  // The cache volume positively reported insufficient space; `needed` = clean-disk budget.
  | { state: "no_space"; needed: number }
  | { state: "verification_failed" }
  // Sealed with a key this device doesn't have.
  | { state: "key_missing" }
  | { state: "error"; message: string };

/**
 * Aggregate track-level fetch state (a track = the ordered parts of ONE session/dictation).
 * Playback is all-or-nothing (global-time seeking spans every part), so the track is only
 * `ready` when every missing part is cached. Distinct honest terminals, never silent.
 */
export type TrackFetch =
  | { kind: "ready" } // all (missing) parts are now local — build the player
  // Nothing has RESOLVED yet for this track (the presence probe or the first prepare
  // tick is still in flight). Never produced by `deriveTrackFetch` — it is the caller's
  // sentinel for "I do not know yet", so the UI can hold whatever is already on screen
  // instead of guessing "Fetching…" and flashing when the guess turns out wrong (D3).
  | { kind: "pending" }
  | {
      kind: "fetching";
      /** Track-level completion 0..100, weighted by PART (each missing part is one unit,
       *  an already-landed part is a full unit) — deliberately NOT `received/total`,
       *  which only covers the parts currently on the wire and therefore regresses at a
       *  part boundary. Non-decreasing over the life of one fetch by construction. */
      percent: number;
      /** Bytes received/expected across the parts currently DOWNLOADING (diagnostic;
       *  the headline percent is part-weighted — see above). */
      received: number;
      total: number;
      /** 1-based ordinal (among the missing parts) of the first in-flight part — the K in
       *  "Fetching part K of M". */
      currentPart: number;
      /** Total missing parts — the M. */
      totalParts: number;
    }
  | { kind: "queued" } // admitted, no part started yet (global cap busy)
  // A part is on neither this device nor the relay. `partial`: another part isn't known to be.
  | { kind: "missing"; partial: boolean }
  | { kind: "on_device" } // at least one part has no server copy — can't assemble YET (auto re-probed)
  | { kind: "unreachable" } // can't reach the sync server
  | { kind: "auth_expired" } // bearer rejected mid-fetch; re-probed until the drain refreshes it
  | { kind: "no_space"; needed: number } // disk precheck: not enough space on the cache volume
  | { kind: "verification_failed" } // a part failed to decrypt/verify (tamper signal)
  | { kind: "key_missing" } // a part was sealed with a key this device doesn't have
  | { kind: "error"; message: string };

/**
 * Reduce the per-part prepare states (of the MISSING parts only, in part_index order —
 * locally-present parts are excluded by the caller) into one track state. Precedence puts
 * the states that BLOCK assembly first: missing (nothing can complete the track) → verification failure → missing key → unreachable → auth_expired →
 * no_space → generic error → still fetching → queued → any part with no server copy
 * (`on_device`). `auth_expired` sits below unreachable (connectivity outranks a stale
 * credential) and above the generic error (it has its own self-healing copy). `on_device`
 * ranks BELOW fetching/queued (auto-fetch S3.5): a part the server lacks is re-probed on a
 * slow cadence while the rest keep downloading, and the fetch self-starts when the source
 * device's upload lands — so mid-download progress stays the honest headline. An empty
 * input means nothing is missing, i.e. `ready`. `presentParts` counts the excluded ones, for
 * the wording of `missing`. Pure so the player and its tests share one
 * source of truth.
 */
export function deriveTrackFetch(parts: AudioPartPrepare[], presentParts = 0): TrackFetch {
  if (parts.length === 0) return { kind: "ready" };
  if (parts.some((p) => p.state === "missing")) {
    return {
      kind: "missing",
      partial: presentParts > 0 || parts.some((p) => p.state !== "missing"),
    };
  }
  if (parts.some((p) => p.state === "verification_failed")) {
    return { kind: "verification_failed" };
  }
  if (parts.some((p) => p.state === "key_missing")) return { kind: "key_missing" };
  if (parts.some((p) => p.state === "unreachable")) return { kind: "unreachable" };
  if (parts.some((p) => p.state === "auth_expired")) return { kind: "auth_expired" };
  const noSpace = parts.find((p) => p.state === "no_space");
  if (noSpace && noSpace.state === "no_space") {
    return { kind: "no_space", needed: noSpace.needed };
  }
  const err = parts.find((p) => p.state === "error");
  if (err && err.state === "error") return { kind: "error", message: err.message };
  const firstFetching = parts.findIndex((p) => p.state === "fetching");
  if (firstFetching >= 0) {
    let received = 0;
    let total = 0;
    // Track-level completion measured over ALL the missing parts, not just the ones
    // currently on the wire. Each part contributes at most one unit; a part that has
    // already landed contributes its FULL unit. Summing bytes across only the in-flight
    // parts (the old math) made the denominator shrink as parts completed, so the bar
    // animated BACKWARDS at every part boundary — 90% of part 1, then 10% of part 2.
    // Part-weighting cannot regress: a part's own fraction only grows, and a part that
    // finishes converts its fraction into a full unit.
    let completion = 0;
    for (const p of parts) {
      if (p.state === "fetching") {
        const got = Math.max(0, p.received);
        const want = Math.max(0, p.total);
        received += got;
        total += want;
        completion += want > 0 ? Math.min(1, got / want) : 0;
      } else if (p.state === "ready") {
        completion += 1;
      }
    }
    const percent = Math.min(
      100,
      Math.max(0, Math.round((completion / parts.length) * 100)),
    );
    return {
      kind: "fetching",
      percent,
      received,
      total,
      currentPart: firstFetching + 1,
      totalParts: parts.length,
    };
  }
  if (parts.some((p) => p.state === "queued")) return { kind: "queued" };
  // No fetch in flight and a part has no server copy: waiting for the source device's
  // upload (the caller re-probes on the ON_DEVICE_REPROBE_MS cadence).
  if (parts.some((p) => p.state === "not_on_server")) return { kind: "on_device" };
  return { kind: "ready" };
}

/**
 * Aggregate in-progress copy: single-part tracks read "Fetching… N%", multi-part tracks
 * "Fetching part K of M — N%" (K = the first in-flight part's ordinal among the missing
 * parts, M = total missing). While the percent is unknown (total not yet declared) the
 * percent suffix is omitted.
 */
export function formatTrackFetchLabel(track: {
  percent: number;
  currentPart: number;
  totalParts: number;
}): string {
  const pct =
    Number.isFinite(track.percent) && track.percent > 0
      ? `${Math.min(100, Math.round(track.percent))}%`
      : null;
  if (track.totalParts > 1) {
    const base = `Fetching part ${track.currentPart} of ${track.totalParts}`;
    return pct ? `${base} — ${pct}` : `${base}…`;
  }
  return pct ? `Fetching… ${pct}` : "Fetching…";
}

/**
 * What a compact, single-glyph play affordance (a dictation feed row, a tray item) should
 * show for a track's fetch state. These surfaces have no room for a progress bar, so the
 * whole state collapses to three cases:
 *   - `idle`     — nothing in flight; render the normal play control.
 *   - `busy`     — a fetch is genuinely running; replace the glyph with a spinner and
 *                  disable the control. `label` carries the honest detail for the
 *                  tooltip/aria-label, since the glyph itself cannot.
 *   - `blocked`  — a terminal that needs attention. The control stays LIVE (clicking it
 *                  re-runs the fetch loudly and surfaces the reason as a toast) but the
 *                  label explains it in place, so the button is never silently dead.
 * Pure so every surface renders the same decision and the matrix is unit-testable.
 */
export type FetchGlyph =
  | { kind: "idle" }
  | { kind: "busy"; label: string }
  | { kind: "blocked"; label: string };

export function deriveFetchGlyph(track: TrackFetch | null): FetchGlyph {
  if (track === null) return { kind: "idle" };
  switch (track.kind) {
    case "ready":
      return { kind: "idle" };
    case "pending":
    case "queued":
      return { kind: "busy", label: "Waiting to fetch…" };
    case "fetching":
      return { kind: "busy", label: formatTrackFetchLabel(track) };
    case "missing":
      return { kind: "blocked", label: `${AUDIO_MISSING}. ${AUDIO_MISSING_WHY}` };
    case "on_device":
      return { kind: "blocked", label: "Audio isn't backed up to sync yet" };
    case "unreachable":
      return { kind: "blocked", label: "Can't reach Relay" };
    case "auth_expired":
      return { kind: "blocked", label: AUTH_EXPIRED_FETCH_COPY };
    case "no_space":
      return { kind: "blocked", label: formatNoSpace(track.needed) };
    case "verification_failed":
      return { kind: "blocked", label: "Audio failed verification" };
    case "key_missing":
      return { kind: "blocked", label: AUDIO_KEY_MISSING };
    case "error":
      return { kind: "blocked", label: track.message };
  }
}

/**
 * Ratchet a rendered progress percent so it can only ever move forward within ONE fetch
 * session. `deriveTrackFetch` is monotonic by construction, but the inputs are not
 * guaranteed to be: a re-probe can report a smaller `total`, a part can be re-queued
 * after a transient failure, and a stale poll response can land out of order. A progress
 * bar that walks backwards reads as a bug even when the number is momentarily true, so
 * the DISPLAY holds the high-water mark. Callers reset `peak` to 0 when a genuinely new
 * fetch starts (cancel + re-start, retry, track change). Pure & unit-testable.
 */
export function clampMonotonicPercent(peak: number, next: number): number {
  const bounded = Number.isFinite(next) ? Math.min(100, Math.max(0, next)) : 0;
  return Math.max(Number.isFinite(peak) ? peak : 0, bounded);
}

/**
 * Should the ratchet above be RELEASED — i.e. is this reading a genuine restart rather
 * than noise? The ratchet exists to absorb a stale or out-of-order poll; it must not
 * outlive the download it was guarding, or a part the backend re-queues (a transient
 * failure, a lost permit) re-downloads from zero behind a bar frozen at its old
 * high-water mark.
 *
 * Three signatures, each a real case the aggregate percent alone cannot express:
 *   - `wasFetching` false — the track left the fetching state and came back, so whatever
 *     returns is a fresh reading, not a continuation.
 *   - a fall to exactly 0 from a non-zero peak — the single-part re-queue (its byte
 *     counter restarts), which no proportional threshold can catch on a 1-part track.
 *   - a fall of a whole part's share of the track — one of several parts was re-queued
 *     while the others kept going. Byte jitter WITHIN a part is always smaller than this,
 *     and a part boundary only ever moves completion up, so neither can false-positive.
 *     The 1-point slack absorbs the rounding in `percent`.
 */
export function isFetchRestart(
  peak: number,
  next: { percent: number; totalParts: number },
  wasFetching: boolean,
): boolean {
  if (!wasFetching) return true;
  if (peak > 0 && next.percent === 0) return true;
  const share = 100 / Math.max(1, next.totalParts);
  return peak - next.percent >= share - 1;
}

/** "Not enough disk space (need ~X)" copy for the no_space terminal. */
export function formatNoSpace(needed: number): string {
  return `Not enough disk space (need ~${formatBytes(needed)})`;
}

/** Slow cadence for re-probing a track the server doesn't (fully) hold yet — also the
 *  auth-expired "reconnecting" cadence (the drain refreshes the bearer on its own). */
export const ON_DEVICE_REPROBE_MS = 30_000;

export const AUDIO_NOT_HERE = "Audio is not on this device";
export const AUDIO_MISSING = "Audio is missing";
export const AUDIO_MISSING_WHY = "It isn't on this device or your Relay.";
export const AUDIO_KEY_MISSING = "This computer doesn't have the key for this recording.";
export const AUDIO_PARTLY_MISSING = "Part of the audio is missing";
export const AUDIO_PARTLY_MISSING_WHY = "Some of it isn't on this device or your Relay.";

/** The auth-expired bar/toast copy — self-healing, no user action required. */
export const AUTH_EXPIRED_FETCH_COPY = "Sync session expired — reconnecting…";

/**
 * Poll scheduling for the auto-fetch effect: fast (600ms) while anything is downloading or
 * waiting for a permit, slow (30s) while the server lacks a blob (still-uploading re-probe —
 * the fetch self-starts when the upload lands) or while the bearer is expired (each re-probe
 * re-attempts with the freshly-persisted token once the drain refreshes it), and stop
 * (`null`) on ready, on missing audio + the terminals that need a user action (retry / free space /
 * verification). Pure so the cadence is unit-testable.
 */
export function nextPollDelayMs(track: TrackFetch): number | null {
  switch (track.kind) {
    // `pending` (nothing resolved yet) shares the fast cadence so the first real answer
    // lands promptly — the UI is holding its previous frame meanwhile.
    case "fetching":
    case "queued":
    case "pending":
      return 600;
    case "on_device":
    case "auth_expired":
      return ON_DEVICE_REPROBE_MS;
    default:
      return null;
  }
}

/**
 * S2 producer seam — FIRE-AND-FORGET enqueue of a finalized session's audio parts onto
 * the durable upload queue (NORMAL priority). Recording is NEVER blocked by this and the
 * queue is durable, so we intentionally do not await or surface failures here: on a
 * default (no-sync) build the command is absent and `invoke` rejects with "command not
 * found", which we swallow; when sync is off the command is a harmless no-op. The backfill
 * walk re-enqueues on next enable, so a dropped call is self-healing.
 */
export function enqueueAudioForSession(sessionId: string): void {
  if (!sessionId) return;
  void invoke("audio_enqueue_session", { sessionId }).catch(() => {});
}

// ----- Pure display / parsing helpers (unit-tested, no Tauri) -----

/**
 * Normalize user-entered recovery-code / fingerprint input: strip hyphens and
 * whitespace, uppercase. Base32 alphabet is case-insensitive (§6.1).
 */
export function normalizeCode(input: string): string {
  return input.replace(/[\s-]/g, "").toUpperCase();
}

/**
 * Group an already-base32 string into `groups` blocks of 4 joined by `-`.
 * Recovery code → 8 groups (32 chars, §6.1); device/roster fingerprint → 4
 * groups (16 chars, §7.5.5). Extra trailing chars (defensive) are appended
 * as a final short group rather than dropped.
 */
export function groupBase32(base32: string, groups: number): string {
  const clean = normalizeCode(base32);
  const wanted = clean.slice(0, groups * 4);
  const parts: string[] = [];
  for (let i = 0; i < wanted.length; i += 4) {
    parts.push(wanted.slice(i, i + 4));
  }
  const rest = clean.slice(groups * 4);
  if (rest) parts.push(rest);
  return parts.join("-");
}

/** Recovery code display grouping: 8 groups of 4 (§6.1). */
export function formatRecoveryCode(base32: string): string {
  return groupBase32(base32, 8);
}

/** Device / roster fingerprint display grouping: 4 groups of 4 (§7.5.5). */
export function formatFingerprint(base32: string): string {
  return groupBase32(base32, 4);
}

/**
 * The §7.5.4 roster check in plain words: "Security code XXXX-XXXX-XXXX-XXXX · key v3".
 * Shown on BOTH sides of the approval ceremony (the waiting device and the approver's
 * dialog) for the human to compare. Null when no roster has been received yet.
 */
export function formatSecurityCode(
  rosterFingerprint: string | null,
  vaultKeyEpoch: number | null,
): string | null {
  if (!rosterFingerprint) return null;
  const code = `Security code ${formatFingerprint(rosterFingerprint)}`;
  return vaultKeyEpoch != null ? `${code} · key v${vaultKeyEpoch}` : code;
}

/**
 * Validate that a normalized recovery-code entry is a plausible 32-char base32
 * string (RFC 4648 uppercase alphabet). Gates the wizard's recovery-code sign-in
 * step before the code is sent.
 */
export function isValidRecoveryCode(input: string): boolean {
  const clean = normalizeCode(input);
  return clean.length === 32 && /^[A-Z2-7]+$/.test(clean);
}

/** True when a pasted/typed server URL is a usable http(s) origin. */
export function isValidServerUrl(url: string): boolean {
  try {
    const u = new URL(url.trim());
    return u.protocol === "http:" || u.protocol === "https:";
  } catch {
    return false;
  }
}

/** True when signing in at this address would cross the network unencrypted. */
export function isUnencryptedServerUrl(url: string): boolean {
  if (!isValidServerUrl(url)) return false;
  const { protocol, hostname } = new URL(url.trim());
  return protocol === "http:" && !["localhost", "127.0.0.1", "[::1]"].includes(hostname);
}

/**
 * Compact "N items remaining" line for the in-flight push indicator (T024). The
 * byte figure is folded in only once it is meaningfully large so the line reads
 * naturally for a small handful of changes ("Syncing — 2 items remaining") vs a
 * big initial sync ("Syncing — 137 items remaining · 68.0 MB").
 */
export function formatSyncProgress(
  pendingEntries: number,
  pendingBytes: number,
): string {
  const noun = pendingEntries === 1 ? "item" : "items";
  const head = `${pendingEntries} ${noun} remaining`;
  // Only append a size once it clears ~1 MiB — below that it is noise.
  if (pendingBytes >= 1024 * 1024) {
    return `${head} · ${formatBytes(pendingBytes)}`;
  }
  return head;
}

/**
 * Copy for the PULL-side catch-up line (R12): the device has drained its own outbox
 * but is still applying peer changesets. Counts CHANGESETS (commit-ordered batches),
 * not individual cells — labelled "to go" so it never reads as an item/byte count. A
 * non-positive/degenerate count falls back to the plain active-sync phrasing.
 */
export function formatCatchingUp(behind: number): string {
  if (!Number.isFinite(behind) || behind <= 0) return "Syncing — catching up";
  const noun = behind === 1 ? "change" : "changes";
  return `Syncing — catching up (${behind} ${noun} to go)`;
}

/** Human byte size (MB/GB) for the sync backlog line. Base-1024, one decimal. */
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 MB";
  const mb = bytes / (1024 * 1024);
  if (mb < 1024) return `${mb.toFixed(1)} MB`;
  return `${(mb / 1024).toFixed(1)} GB`;
}

/**
 * Relative "last synced" phrasing from an RFC3339 timestamp, for the "Up to date"
 * line. Returns "just now" under a minute, then minutes / hours / days. `null`
 * (never synced) yields an empty string so the caller can omit the suffix.
 */
export function formatLastSynced(iso: string | null, now: number = Date.now()): string {
  if (!iso) return "";
  const then = Date.parse(iso);
  if (Number.isNaN(then)) return "";
  const secs = Math.max(0, Math.round((now - then) / 1000));
  if (secs < 60) return "just now";
  const mins = Math.round(secs / 60);
  if (mins < 60) return `${mins}m ago`;
  const hours = Math.round(mins / 60);
  if (hours < 24) return `${hours}h ago`;
  const days = Math.round(hours / 24);
  return `${days}d ago`;
}

/**
 * When another device last contacted the relay, worded no more precisely than the stamp
 * allows: the relay re-stamps at most once an hour, so a device that is online right now can
 * carry a stamp up to an hour old. "Seen", not "synced": the relay also stamps a pull it
 * refuses. Null when there is nothing to claim.
 */
export function formatDeviceLastSeen(
  iso: string | null | undefined,
  now: number = Date.now(),
): string | null {
  const at = iso ? Date.parse(iso) : NaN;
  if (Number.isNaN(at)) return null;
  const hours = Math.floor((now - at) / 3_600_000);
  if (hours < 1) return "Seen in the last hour";
  if (hours < 24) return `Last seen about ${hours === 1 ? "an hour" : `${hours} hours`} ago`;
  const days = Math.floor(hours / 24);
  if (days < 14) return `Last seen ${days === 1 ? "a day" : `${days} days`} ago`;
  if (days < 60) return `Last seen ${Math.floor(days / 7)} weeks ago`;
  if (days < 365) return `Last seen ${Math.floor(days / 30)} months ago`;
  return "Last seen over a year ago";
}

/** True when the address means "this computer", so no other device can reach it. */
export function isLoopbackUrl(url: string): boolean {
  try {
    const host = new URL(url).hostname;
    return host === "localhost" || host === "[::1]" || /^127(\.\d+){3}$/.test(host);
  } catch {
    return false;
  }
}

// ----- S2 audio-upload lane display -----

export type AudioBackupState =
  | "hidden"
  | "uploading"
  | "failed"
  | "incomplete"
  | "complete";

export interface AudioBackupDisplay {
  /** `hidden` when there is nothing to show (nothing outstanding, failed, or ever
   *  uploaded) — the card is omitted entirely. */
  state: AudioBackupState;
  /** The single steady-state line rendered in the card. */
  label: string;
}

type AudioLaneFields = Pick<
  SyncStatus,
  | "phase"
  | "audioUploadOutstanding"
  | "audioBackfillOutstanding"
  | "audioUploadFailed"
  | "audioUploadedTotal"
  | "audioBackfillComplete"
  | "keyStop"
>;

export function missingAudioLabel(s: Pick<SyncStatus, "audioMissing">): string | null {
  const n = s.audioMissing ?? 0;
  if (n <= 0) return null;
  return n === 1 ? "1 recording's audio is missing" : `${n} recordings' audio is missing`;
}

/**
 * Derive the audio-upload lane's steady-state line for the Sync panel. Precedence:
 * failures (needs attention) → anything left while sync is stopped → in-flight uploads (with the library-backfill nuance) →
 * an INCOMPLETE library walk → an "all backed up" resting state → hidden. Pure so the
 * panel and its tests share one source of truth. Distinct from the changeset
 * `deriveSyncDisplay` — audio is its own lane.
 *
 * On `incomplete`: the backfill walk marks itself done only when a pass enqueued every
 * local part. A part it stepped over (the DB was still write-locked after the busy-retry
 * budget — the boot-contention case) is NOT in the upload queue at all, so it appears in
 * none of the counts and the lane looks idle. The walk re-runs at next start and picks up
 * exactly those stragglers; nothing else can. In particular `retry_failed_audio_uploads`
 * cannot help — it re-pends rows that are already IN the queue, and a skipped part has no
 * row — so this state deliberately carries no Retry affordance.
 *
 * KNOWN LIMIT: the status DTO carries no count of local parts, so an incomplete walk on a
 * device that has never uploaded anything is indistinguishable from a device that has no
 * audio at all. We therefore only downgrade a claim we would otherwise OVERSTATE (the
 * "all backed up" line) and never manufacture a warning over `hidden`.
 */
export function deriveAudioBackup(s: AudioLaneFields): AudioBackupDisplay {
  // Nothing uploads until the user signs in again.
  if (
    s.phase === "auth_expired" &&
    !s.keyStop &&
    s.audioUploadOutstanding > 0 &&
    s.audioUploadFailed === 0
  ) {
    return { state: "incomplete", label: "Sign in again to sync" };
  }
  const out = Math.max(0, s.audioUploadOutstanding);
  const back = Math.max(0, s.audioBackfillOutstanding);
  const failed = Math.max(0, s.audioUploadFailed);
  const done = Math.max(0, s.audioUploadedTotal);

  if (failed > 0) {
    const noun = failed === 1 ? "recording" : "recordings";
    return { state: "failed", label: `${failed} ${noun} failed to back up` };
  }
  if (s.keyStop && (out > 0 || (done > 0 && !s.audioBackfillComplete))) {
    // Nothing is sent until the stop ends, and starting again doesn't end it.
    return { state: "incomplete", label: "Some audio not yet backed up" };
  }
  if (out > 0) {
    const noun = out === 1 ? "recording" : "recordings";
    const base = `Backing up ${out} ${noun}`;
    if (back >= out) {
      return { state: "uploading", label: `${base} from your existing library` };
    }
    if (back > 0) {
      return {
        state: "uploading",
        label: `${base} (${back} from your existing library)`,
      };
    }
    return { state: "uploading", label: base };
  }
  if (done > 0 && !s.audioBackfillComplete) {
    // The lane is quiescent but the walk never covered the whole library, so "N backed
    // up" would read as "everything is safe" when it is not.
    return {
      state: "incomplete",
      label: "Some audio not yet backed up — retries next launch",
    };
  }
  if (done > 0) {
    const noun = done === 1 ? "recording" : "recordings";
    return { state: "complete", label: `${done} ${noun} backed up` };
  }
  return { state: "hidden", label: "" };
}
