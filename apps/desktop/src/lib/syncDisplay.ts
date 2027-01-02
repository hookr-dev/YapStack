// Unified sync-display derivation — the single source of truth both the Settings
// → Sync badge (T027) and the app-wide ambient sidebar glyph (T028) render from,
// so the two surfaces can never disagree (plan §3: "recompute from live status;
// never latch"). Pure and fully testable — no Tauri, no store access.
//
// The precedence is the binding two-tier rule from SYNC_PAGE_REDESIGN.md §1b:
// connection health short-circuits sync phase. "Up to date" is impossible while
// unreachable, while `lastError` is set, or while anything is pending.

import {
  formatCatchingUp,
  formatLastSynced,
  formatSyncProgress,
  isSelfPending,
  pendingPeerDevices,
  type RelayConnState,
  type SyncStatus,
} from "./sync";

/** The mutually-exclusive display states (plan §3 table; `catching-up` added R12;
 *  `quarantined` added for the §11.3 crypto-quarantine honesty fix). */
export type SyncDisplayState =
  | "off"
  | "removed"
  | "waiting-approval"
  | "approval-needed"
  | "starting"
  | "stopped"
  | "update-needed"
  | "caught-up"
  | "quarantined"
  | "too-big"
  | "syncing"
  | "catching-up"
  | "backing-up"
  | "pending"
  | "auth-expired"
  | "unreachable"
  | "error";

export type SyncDisplayTone = "muted" | "active" | "attention" | "destructive";

/** Icon key from the single agreed lucide map (plan §3). Tone disambiguates the
 *  two `cloud-alert` uses (amber auth-expired vs destructive error). */
export type SyncDisplayIcon =
  | "cloud"
  | "cloud-check"
  | "refresh"
  | "cloud-alert"
  | "cloud-off"
  | "cloud-dot"
  | "device-alert";

export interface SyncDisplay {
  state: SyncDisplayState;
  label: string;
  tone: SyncDisplayTone;
  icon: SyncDisplayIcon;
  /** Animate the glyph: true only while sync is moving data (`syncing`, `catching-up`,
   *  `backing-up`). */
  motion: boolean;
  /** Only when it adds to `label`; the glyph falls back to the label. */
  tooltip?: string;
}

export interface SyncDisplayInput {
  /** Probe-derived relay connection health (§1b axis, separate from phase). */
  conn: RelayConnState;
  /** Live status snapshot; null before the first fetch. */
  status: SyncStatus | null;
  /** Durable signed-in handle (syncConfig.email != null). */
  signedIn: boolean;
  /** Whether the user has opted into (and migrated for) sync. */
  syncEnabled: boolean;
  /** Injected clock for deterministic tests; defaults to now. */
  now?: Date;
}

const OFF: SyncDisplay = {
  state: "off",
  label: "Sync is off",
  tone: "muted",
  icon: "cloud",
  motion: false,
};

/** Host for the "Can't reach <host>" tooltip; falls back to the raw URL. */
function hostOf(url: string): string {
  try {
    return new URL(url).host || url;
  } catch {
    return url;
  }
}

/**
 * Derive the one display object every sync surface renders. Precedence (binding,
 * plan §1b + R12 + §11.3 crypto-quarantine): off → removed → waiting-approval → approval-needed →
 * then everything in {@link deriveSyncHealth}.
 */
export function deriveSyncDisplay(input: SyncDisplayInput): SyncDisplay {
  const { status, signedIn } = input;

  // 1. Signed out — nothing to say.
  if (!signedIn) return OFF;

  // 1a. Another device removed this one. Nothing else is worth saying until it signs in again.
  if (status?.removed) {
    return {
      state: "removed",
      label: "Device removed",
      tone: "attention",
      icon: "device-alert",
      motion: false,
      tooltip: "This device was removed from your account",
    };
  }

  // 1b. The device-approval ceremony (§7.5) outranks every sync state, including "off":
  //     it is the one moment a person is standing at another machine waiting on this one.
  //     Both sides read from the relay's device index, which is empty whenever that fetch
  //     failed — so these never mask an unreachable/expired/error state.
  if (isSelfPending(status)) {
    return {
      state: "waiting-approval",
      label: "Waiting for approval",
      tone: "attention",
      icon: "device-alert",
      motion: false,
      tooltip: "Waiting for approval from one of your other devices",
    };
  }
  const pendingPeers = pendingPeerDevices(status).length;
  if (pendingPeers > 0) {
    const label =
      pendingPeers === 1
        ? "Approve new device"
        : `Approve ${pendingPeers} new devices`;
    return {
      state: "approval-needed",
      label,
      tone: "attention",
      icon: "device-alert",
      motion: false,
      tooltip:
        pendingPeers === 1
          ? "A new device is requesting access"
          : `${pendingPeers} new devices are requesting access`,
    };
  }

  return deriveSyncHealth(input);
}

/**
 * Whether sync itself is working on this device, leaving out requests from other devices.
 * The Sync page shows those in its device list, so a waiting request can't hide an
 * unreachable Relay there. Precedence: off → stopped → unreachable → auth-expired → update-needed →
 * error → syncing (push) → catching-up (pull behind) → backing-up (recordings) → pending →
 * quarantined → starting → too-big → caught-up.
 *
 * Connection failure short-circuits BEFORE any sync phase, "catching up" outranks "up to
 * date" so a pull backlog can never masquerade as green, and — at the caught-up slot only —
 * a nonzero crypto-quarantine count turns the ONLY green state into an amber "Synced — N
 * unreadable" warning, so an unreadable/tampered peer changeset can never hide behind plain
 * green. It sits at the caught-up slot (not higher) deliberately: unreachable/auth/error are
 * more urgent and actionable; syncing/catching-up are active transitions whose spinner is
 * honest and settle back to THIS amber when they finish; pending is a distinct non-green idle
 * state that resolves and then reveals the warning. The count is durable, so deferring it
 * behind those transient/idle states never loses it — it only ever replaces the green.
 */
export function deriveSyncHealth(input: SyncDisplayInput): SyncDisplay {
  const { conn, status, signedIn, syncEnabled } = input;
  const now = input.now ?? new Date();

  // 1. Signed in but sync not turned on — nothing to report.
  if (!signedIn || !syncEnabled) return OFF;

  const serverUrl = status?.serverUrl ?? "";
  const phase = status?.phase ?? null;
  const pendingEntries = status?.pendingEntries ?? 0;
  const pendingBytes = status?.pendingBytes ?? 0;
  const pullBehind = status?.pullBehind ?? 0;
  const cryptoQuarantined = status?.cryptoQuarantined ?? 0;
  const lastError = status?.lastError ?? null;
  const lastSuccess = status?.lastSuccess ?? null;
  const hasError = lastError != null && lastError !== "";

  // 1a. This device can't go on with the account's key, whatever the connection does.
  if (status?.keyStop) {
    return {
      state: "stopped",
      label: "Sync stopped",
      tone: "attention",
      icon: "cloud-alert",
      motion: false,
    };
  }

  // 2. Connection health short-circuits sync phase (§1b two-tier rule). The
  //    three typed probe failures all render as "unreachable". We derive this
  //    ONLY from probe results OR the drain's typed connectivity phase — never
  //    from parsing `lastError` strings. (R3: the drain now classifies a
  //    connect/timeout failure at the transport into phase=="unreachable", so a
  //    relay that dies mid-session feeds this amber state without string-matching
  //    the verbatim error.)
  if (
    conn.kind === "unreachable" ||
    conn.kind === "tls-error" ||
    conn.kind === "not-a-relay" ||
    phase === "unreachable"
  ) {
    return {
      state: "unreachable",
      label: "Can't reach Relay",
      tone: "attention",
      icon: "cloud-off",
      motion: false,
      tooltip: serverUrl ? `Can't reach ${hostOf(serverUrl)}` : "Can't reach Relay",
    };
  }

  // 3. Expired session — never conflated with a wrong/unreachable server.
  if (phase === "auth_expired") {
    return {
      state: "auth-expired",
      label: "Sign in again to sync",
      tone: "attention",
      icon: "cloud-alert",
      motion: false,
    };
  }

  // 3b. The relay refuses this version's pulls, so nothing arrives until it is updated. The
  //     drain reports that only in the notice, never in `lastError`, so without this a
  //     device that has stopped receiving changes would read "Up to date".
  if (status?.capabilityNotice?.kind === "update-required") {
    return {
      state: "update-needed",
      label: "Update YapStack to keep syncing",
      tone: "attention",
      icon: "cloud-alert",
      motion: false,
    };
  }

  // 4. Hard error — a failed phase OR any set lastError. Beats syncing so a
  //    stale/failed push never masquerades as progress, and gates out
  //    "Up to date" (plan §1b: no up-to-date while lastError is set).
  if (phase === "error" || hasError) {
    return {
      state: "error",
      label: "Sync error",
      tone: "destructive",
      icon: "cloud-alert",
      motion: false,
    };
  }

  // 5. Actively pushing. A held push (ADR 0006 §5.7) keeps phase "syncing" while its
  //    entries wait for another device or the relay to update, so it reads as queued below.
  //    The glyph turns for any push, however small: the status is polled every 2-5s, so a
  //    shown push lasts at least one poll and the turn can't strobe.
  const held =
    status?.capabilityNotice?.kind === "waiting-for-devices" ||
    status?.capabilityNotice?.kind === "relay-needs-update";
  if (phase === "syncing" && !held) {
    return {
      state: "syncing",
      label: `Syncing — ${formatSyncProgress(pendingEntries, pendingBytes)}`,
      tone: "active",
      icon: "refresh",
      motion: true,
    };
  }

  // 6. Outbox drained, but the PULL is still behind the relay tip (R12): a device is
  //    actively catching up on peer changesets and must NOT show the green "Up to date".
  //    Renders as an active-sync visual (same refresh glyph + motion as `syncing`) with
  //    honest "(N to go)" copy. The backend sets phase=="catching_up"; we ALSO fall in
  //    here on any pullBehind > 0 as a belt-and-suspenders guard so a phase/count mismatch
  //    can never leak a false "up to date".
  if (phase === "catching_up" || pullBehind > 0) {
    return {
      state: "catching-up",
      label: formatCatchingUp(pullBehind),
      tone: "active",
      icon: "refresh",
      motion: true,
    };
  }

  // 6b. Changes are in, but recordings are uploading at normal priority (new recordings,
  //     not the first-time library backfill, which the audio row reports on its own).
  //     Below the problem states so they still win, above queued so it reads as moving.
  const recordingsUploading =
    (status?.audioUploadOutstanding ?? 0) - (status?.audioBackfillOutstanding ?? 0);
  if (recordingsUploading > 0) {
    return {
      state: "backing-up",
      label: "Backing up recordings",
      tone: "active",
      icon: "refresh",
      motion: true,
    };
  }

  // 7. Idle with a PUSH backlog queued.
  if (pendingEntries > 0) {
    const noun = pendingEntries === 1 ? "change" : "changes";
    return {
      state: "pending",
      label: `${pendingEntries} to sync`,
      tone: "muted",
      icon: "cloud-dot",
      motion: false,
      tooltip: `${pendingEntries} ${noun} to sync`,
    };
  }

  // 8. Fully drained, reachable, no error, no push backlog, caught up on the pull — but one
  //    or more PEER changesets are cryptographically UNREADABLE (§11.3 crypto-quarantine: a
  //    decrypt/decode failure this device stored durably and ADVANCED past, so the watermark
  //    still reached the tip). We are honestly caught up AND carrying a standing warning, so we
  //    render amber "Synced — N unreadable" (the cloud-alert idiom) instead of the plain-green
  //    "Up to date". This is the FINDING fix: the count must never read as green. It replaces
  //    ONLY the green caught-up state (see the precedence note above), never a busier state.
  if (cryptoQuarantined > 0) {
    const noun = cryptoQuarantined === 1 ? "change" : "changes";
    const label = `Synced — ${cryptoQuarantined} ${noun} unreadable`;
    return {
      state: "quarantined",
      label,
      tone: "attention",
      icon: "cloud-alert",
      motion: false,
    };
  }

  // 8b. Nothing is queued because no cycle has finished since sync started: the first one
  //     still has to ask the relay. Claiming "up to date" here would be a guess.
  if (lastSuccess == null) {
    return {
      state: "starting",
      label: "Starting sync",
      tone: "muted",
      icon: "refresh",
      motion: false,
    };
  }

  // 8c. Same slot: something here is too big to send, so this device isn't fully synced.
  const tooBig = status?.tooBigToSync?.length ?? 0;
  if (tooBig > 0) {
    const label = `Synced — ${tooBig} ${tooBig === 1 ? "item" : "items"} too big`;
    return {
      state: "too-big",
      label,
      tone: "attention",
      icon: "cloud-alert",
      motion: false,
      tooltip: label,
    };
  }

  // 9. Fully drained, reachable, no error, no unreadable changesets, AND caught up on the pull
  //    → up to date. (Strictly gated: we can only reach here with pendingEntries == 0 AND
  //    !hasError AND pullBehind == 0 AND cryptoQuarantined == 0.)
  const rel = formatLastSynced(lastSuccess, now.getTime());
  return {
    state: "caught-up",
    label: rel ? `Up to date · synced ${rel}` : "Up to date",
    tone: "muted",
    icon: "cloud-check",
    motion: false,
  };
}
