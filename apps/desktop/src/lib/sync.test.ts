import { describe, it, expect, vi, beforeEach } from "vitest";
import {
  normalizeCode,
  groupBase32,
  formatRecoveryCode,
  formatDeviceLastSeen,
  formatFingerprint,
  isLoopbackUrl,
  isSelfApproved,
  isValidRecoveryCode,
  isUnencryptedServerUrl,
  isValidServerUrl,
  recordingsLeftNotice,
  isCommandNotFound,
  formatSyncProgress,
  formatCatchingUp,
  formatBytes,
  formatLastSynced,
  deriveAudioBackup,
  enqueueAudioForSession,
  enqueueAudioForDictation,
  deriveTrackFetch,
  deriveFetchGlyph,
  clampMonotonicPercent,
  isFetchRestart,
  formatTrackFetchLabel,
  formatNoSpace,
  nextPollDelayMs,
  AUTH_EXPIRED_FETCH_COPY,
  ON_DEVICE_REPROBE_MS,
  syncCapabilityFloorReached,
  type AudioPartPrepare,
  type SyncStatus,
} from "./sync";

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock }));

describe("normalizeCode", () => {
  it("strips hyphens/whitespace and uppercases", () => {
    expect(normalizeCode(" aaaa-bbbb cccc ")).toBe("AAAABBBBCCCC");
  });
});

describe("groupBase32", () => {
  it("groups into N blocks of 4", () => {
    expect(groupBase32("AAAABBBBCCCCDDDD", 4)).toBe("AAAA-BBBB-CCCC-DDDD");
  });
  it("only takes the first N*4 chars for the primary groups", () => {
    // 8 groups from a 32-char code
    const code = "A".repeat(32);
    expect(formatRecoveryCode(code)).toBe(
      "AAAA-AAAA-AAAA-AAAA-AAAA-AAAA-AAAA-AAAA",
    );
  });
});

describe("formatFingerprint", () => {
  it("renders 4 groups of 4 for a 16-char fingerprint", () => {
    expect(formatFingerprint("ABCD2345EFGH6789")).toBe("ABCD-2345-EFGH-6789");
  });
});

describe("isValidRecoveryCode", () => {
  it("accepts a 32-char base32 code (case/hyphen-insensitive)", () => {
    expect(isValidRecoveryCode("aaaa-bbbb-cccc-dddd-eeee-ffff-gggg-2345")).toBe(
      true,
    );
  });
  it("rejects wrong length or non-base32 chars", () => {
    expect(isValidRecoveryCode("AAAA")).toBe(false);
    // 0, 1, 8, 9 are not in the RFC 4648 base32 alphabet
    expect(isValidRecoveryCode("0".repeat(32))).toBe(false);
  });
  it("R3/R1: gates out a long non-base32 string the old length-only check accepted", () => {
    // The LoginDialog recover button previously gated only on `trim().length < 32`, so a 40-
    // char string of invalid alphabet ("8" ∉ base32) would ENABLE recover and fail server-
    // side. isValidRecoveryCode rejects it (right length AND alphabet), so the button stays
    // disabled — the fix wired into LoginDialog.
    expect("8".repeat(40).length >= 32).toBe(true); // the old gate would have passed this
    expect(isValidRecoveryCode("8".repeat(40))).toBe(false);
    // And a well-formed hyphen/lowercase code (normalized to 32 base32 chars) is accepted.
    expect(isValidRecoveryCode("aaaa-bbbb-cccc-dddd-eeee-ffff-gggg-2345")).toBe(
      true,
    );
  });
});

describe("isValidServerUrl", () => {
  it("accepts http/https origins", () => {
    expect(isValidServerUrl("https://sync.yapstack.app")).toBe(true);
    expect(isValidServerUrl("http://localhost:8080")).toBe(true);
  });
  it("rejects junk and non-http schemes", () => {
    expect(isValidServerUrl("not a url")).toBe(false);
    expect(isValidServerUrl("ftp://x")).toBe(false);
  });
});

describe("recordingsLeftNotice", () => {
  it("says nothing when it isn't a switch or everything comes along", () => {
    expect(recordingsLeftNotice(null)).toBeNull();
    expect(recordingsLeftNotice({ recordingsLeft: 0 })).toBeNull();
  });
  it("counts what stays, or says it couldn't", () => {
    expect(recordingsLeftNotice({ recordingsLeft: 1 })).toMatch(/^1 recording isn't/);
    expect(recordingsLeftNotice({ recordingsLeft: 12 })).toMatch(/^12 recordings aren't/);
    expect(recordingsLeftNotice({ recordingsLeft: null })).toMatch(/couldn't count them/);
  });
});

describe("isUnencryptedServerUrl", () => {
  it("is true for http to another computer", () => {
    for (const url of ["http://192.168.1.20:8080", "HTTP://nas.local", "http://localhost.example.com"]) {
      expect(isUnencryptedServerUrl(url), url).toBe(true);
    }
  });
  it("is false for https, this computer, and half-typed addresses", () => {
    for (const url of [
      "https://nas.local",
      "http://localhost:8080",
      "http://127.0.0.1:8080/",
      "http://[::1]:8080",
      "http://",
    ]) {
      expect(isUnencryptedServerUrl(url), url).toBe(false);
    }
  });
});

describe("formatSyncProgress", () => {
  it("pluralizes and omits size below ~1 MiB", () => {
    expect(formatSyncProgress(1, 500)).toBe("1 item remaining");
    expect(formatSyncProgress(3, 1024)).toBe("3 items remaining");
  });
  it("appends the byte size once it is meaningfully large", () => {
    // 68 MiB across a big initial sync.
    expect(formatSyncProgress(137, 68 * 1024 * 1024)).toBe(
      "137 items remaining · 68.0 MB",
    );
  });
});

describe("formatCatchingUp", () => {
  it("phrases the pull backlog as changesets to go (plural)", () => {
    expect(formatCatchingUp(1650)).toBe("Syncing — catching up (1650 changes to go)");
  });
  it("uses the singular noun for one changeset", () => {
    expect(formatCatchingUp(1)).toBe("Syncing — catching up (1 change to go)");
  });
  it("falls back to plain phrasing for a non-positive count", () => {
    expect(formatCatchingUp(0)).toBe("Syncing — catching up");
    expect(formatCatchingUp(-5)).toBe("Syncing — catching up");
  });
});

describe("isCommandNotFound", () => {
  it("matches Tauri's exact unregistered-command rejection for that command", () => {
    // The literal shape tauri 2.11 rejects with (src/webview/mod.rs) when no
    // invoke handler claims the message: a plain string, not an Error.
    expect(isCommandNotFound("Command sync_status not found", "sync_status")).toBe(true);
    // Tolerates an Error wrapper without loosening the message test.
    expect(
      isCommandNotFound(new Error("Command sync_status not found"), "sync_status"),
    ).toBe(true);
  });

  it("does not match a different command's absence", () => {
    expect(isCommandNotFound("Command sync_probe not found", "sync_status")).toBe(false);
  });

  it("does not match real errors raised by a registered command", () => {
    for (const real of [
      "relay unreachable: connection refused",
      "sync_status failed: keychain entry not found",
      "Command failed: not found",
      "not found",
      "Command sync_status not found (device offline)",
      "",
    ]) {
      expect(isCommandNotFound(real, "sync_status")).toBe(false);
    }
  });

  it("returns false for non-string, non-Error values", () => {
    expect(isCommandNotFound(null, "sync_status")).toBe(false);
    expect(isCommandNotFound(undefined, "sync_status")).toBe(false);
    expect(isCommandNotFound({ message: "Command sync_status not found" }, "sync_status")).toBe(
      false,
    );
  });
});

describe("formatBytes", () => {
  it("renders MB below a GB and GB above", () => {
    expect(formatBytes(0)).toBe("0 MB");
    expect(formatBytes(5 * 1024 * 1024)).toBe("5.0 MB");
    expect(formatBytes(2 * 1024 * 1024 * 1024)).toBe("2.0 GB");
  });
});

describe("formatLastSynced", () => {
  const now = Date.parse("2026-07-07T12:00:00Z");
  it("returns empty string when never synced", () => {
    expect(formatLastSynced(null, now)).toBe("");
    expect(formatLastSynced("not-a-date", now)).toBe("");
  });
  it("phrases sub-minute as just now, then m/h/d", () => {
    expect(formatLastSynced("2026-07-07T11:59:30Z", now)).toBe("just now");
    expect(formatLastSynced("2026-07-07T11:58:00Z", now)).toBe("2m ago");
    expect(formatLastSynced("2026-07-07T09:00:00Z", now)).toBe("3h ago");
    expect(formatLastSynced("2026-07-05T12:00:00Z", now)).toBe("2d ago");
  });
});

describe("formatDeviceLastSeen", () => {
  const now = Date.parse("2026-12-13T12:00:00Z");
  const HOUR = 3_600_000;
  it.each([
    [0, "Seen in the last hour"],
    [-5 * 60_000, "Seen in the last hour"],
    [59 * 60_000, "Seen in the last hour"],
    [HOUR, "Last seen about an hour ago"],
    [5 * HOUR, "Last seen about 5 hours ago"],
    [24 * HOUR, "Last seen a day ago"],
    [13 * 24 * HOUR, "Last seen 13 days ago"],
    [22 * 24 * HOUR, "Last seen 3 weeks ago"],
    [90 * 24 * HOUR, "Last seen 3 months ago"],
    [400 * 24 * HOUR, "Last seen over a year ago"],
  ])("%d ms ago reads '%s'", (ms, text) => {
    expect(formatDeviceLastSeen(new Date(now - ms).toISOString(), now)).toBe(text);
  });

  it("claims nothing without a time", () => {
    for (const none of [null, undefined, "", "not a date"]) {
      expect(formatDeviceLastSeen(none, now)).toBeNull();
    }
  });
});

describe("isLoopbackUrl", () => {
  it("is true only for addresses that mean this computer", () => {
    for (const url of ["http://localhost:8787", "http://127.0.0.1", "http://[::1]:8787"]) {
      expect(isLoopbackUrl(url), url).toBe(true);
    }
    for (const url of ["http://192.168.1.4:8787", "https://localhost.example.com", "nonsense"]) {
      expect(isLoopbackUrl(url), url).toBe(false);
    }
  });
});

describe("isSelfApproved", () => {
  const status = (roster: unknown[]) => ({ roster }) as unknown as Parameters<typeof isSelfApproved>[0];
  it("needs this device listed and not pending", () => {
    expect(isSelfApproved(status([{ isSelf: true, pending: false }]))).toBe(true);
    expect(isSelfApproved(status([{ isSelf: true, pending: true }]))).toBe(false);
    expect(isSelfApproved(status([{ isSelf: false, pending: false }]))).toBe(false);
    expect(isSelfApproved(status([]))).toBe(false);
    expect(isSelfApproved(null)).toBe(false);
  });
});

describe("deriveAudioBackup", () => {
  const base = {
    phase: "connected" as const,
    audioUploadOutstanding: 0,
    audioBackfillOutstanding: 0,
    audioUploadFailed: 0,
    audioUploadedTotal: 0,
    // The steady state: a walk has covered the whole library at least once.
    audioBackfillComplete: true,
  };

  it("is hidden when nothing is outstanding, failed, or ever uploaded", () => {
    expect(deriveAudioBackup(base).state).toBe("hidden");
  });

  it("failures take precedence and pluralize", () => {
    expect(deriveAudioBackup({ ...base, audioUploadFailed: 1 })).toEqual({
      state: "failed",
      label: "1 recording failed to back up",
    });
    // Failed wins even while uploads are outstanding.
    const d = deriveAudioBackup({
      ...base,
      audioUploadFailed: 3,
      audioUploadOutstanding: 5,
    });
    expect(d.state).toBe("failed");
    expect(d.label).toBe("3 recordings failed to back up");
  });

  it("claims no progress while sync is stopped", () => {
    const stopped = { ...base, keyStop: { kind: "relayWentBack", message: "Why." } } as const;
    const left = { state: "incomplete", label: "Some audio not yet backed up" };
    expect(deriveAudioBackup({ ...stopped, audioUploadOutstanding: 3 })).toEqual(left);
    // Signing in again may not get it going either.
    expect(
      deriveAudioBackup({ ...stopped, phase: "auth_expired", audioUploadOutstanding: 3 }),
    ).toEqual(left);
    expect(
      deriveAudioBackup({ ...stopped, audioUploadedTotal: 2, audioBackfillComplete: false }),
    ).toEqual(left);
    expect(deriveAudioBackup({ ...stopped, audioUploadedTotal: 2 }).label).toBe("2 recordings backed up");
    expect(deriveAudioBackup({ ...stopped, audioUploadFailed: 1 }).state).toBe("failed");
  });

  it("doesn't say it is backing up once the sign-in has ended", () => {
    const ended = { ...base, phase: "auth_expired" as const, audioUploadedTotal: 7 };
    expect(deriveAudioBackup({ ...ended, audioUploadOutstanding: 2 }).label).toBe(
      "Sign in again to sync",
    );
    expect(deriveAudioBackup(ended).label).toBe("7 recordings backed up");
  });

  it("in-flight uploads show a count, singular/plural", () => {
    expect(deriveAudioBackup({ ...base, audioUploadOutstanding: 1 })).toEqual({
      state: "uploading",
      label: "Backing up 1 recording",
    });
    expect(deriveAudioBackup({ ...base, audioUploadOutstanding: 4 }).label).toBe(
      "Backing up 4 recordings",
    );
  });

  it("distinguishes existing-library backfill", () => {
    // Entirely backfill.
    expect(
      deriveAudioBackup({
        ...base,
        audioUploadOutstanding: 6,
        audioBackfillOutstanding: 6,
      }).label,
    ).toBe("Backing up 6 recordings from your existing library");
    // Mixed new + backfill.
    expect(
      deriveAudioBackup({
        ...base,
        audioUploadOutstanding: 10,
        audioBackfillOutstanding: 4,
      }).label,
    ).toBe("Backing up 10 recordings (4 from your existing library)");
  });

  it("rests on an all-backed-up line once idle", () => {
    expect(deriveAudioBackup({ ...base, audioUploadedTotal: 1 })).toEqual({
      state: "complete",
      label: "1 recording backed up",
    });
    expect(
      deriveAudioBackup({ ...base, audioUploadedTotal: 42 }).label,
    ).toBe("42 recordings backed up");
  });

  it("refuses the all-backed-up line while the library walk is incomplete", () => {
    // A part the walk stepped over (boot write-lock) is in NO count — the lane looks
    // idle and "42 recordings backed up" would read as "everything is safe".
    expect(
      deriveAudioBackup({
        ...base,
        audioUploadedTotal: 42,
        audioBackfillComplete: false,
      }),
    ).toEqual({
      state: "incomplete",
      label: "Some audio not yet backed up — retries next launch",
    });
  });

  it("lets real work outrank the incomplete-walk caveat", () => {
    // Something actionable (or visibly moving) is the better headline; the walk still
    // re-runs next launch either way.
    expect(
      deriveAudioBackup({
        ...base,
        audioUploadedTotal: 5,
        audioUploadFailed: 2,
        audioBackfillComplete: false,
      }).state,
    ).toBe("failed");
    expect(
      deriveAudioBackup({
        ...base,
        audioUploadedTotal: 5,
        audioUploadOutstanding: 3,
        audioBackfillComplete: false,
      }).state,
    ).toBe("uploading");
  });

  it("stays hidden on an incomplete walk that has never uploaded anything", () => {
    // Known limit: with no local-part count in the DTO this is indistinguishable from a
    // device with no audio at all, so we downgrade an overstatement but never invent a
    // warning.
    expect(
      deriveAudioBackup({ ...base, audioBackfillComplete: false }).state,
    ).toBe("hidden");
  });
});

describe("isFetchRestart (ratchet release)", () => {
  const at = (percent: number, totalParts = 1) => ({ percent, totalParts });

  it("treats a return from any non-fetching state as a fresh reading", () => {
    expect(isFetchRestart(80, at(10), false)).toBe(true);
    // …including the very first fetching frame, where there is nothing to continue.
    expect(isFetchRestart(0, at(0), false)).toBe(true);
  });

  it("catches a single-part re-queue, whose counter restarts at zero", () => {
    expect(isFetchRestart(80, at(0), true)).toBe(true);
  });

  it("catches one part of several being re-queued", () => {
    // 4 parts: a whole part's share (25 points) disappears.
    expect(isFetchRestart(70, at(45, 4), true)).toBe(true);
  });

  it("holds through byte jitter inside a part (the stale-poll case the ratchet is for)", () => {
    expect(isFetchRestart(70, at(66, 4), true)).toBe(false);
    expect(isFetchRestart(40, at(38), true)).toBe(false);
  });

  it("never fires on forward progress, including across a part boundary", () => {
    expect(isFetchRestart(45, at(50, 2), true)).toBe(false);
    expect(isFetchRestart(45, at(45, 2), true)).toBe(false);
  });
});

describe("enqueueAudioForSession (fire-and-forget)", () => {
  beforeEach(() => invokeMock.mockReset());

  it("invokes the enqueue command with the session id", () => {
    invokeMock.mockResolvedValue(2);
    enqueueAudioForSession("sess-1");
    expect(invokeMock).toHaveBeenCalledWith("audio_enqueue_session", {
      sessionId: "sess-1",
    });
  });

  it("attaches a catch so a rejection is swallowed (fire-and-forget)", () => {
    // The swallow mechanism is `invoke(...).catch(...)`. Assert the `.catch` is attached
    // (so a no-sync build's "command not found" rejection never surfaces) via a thenable
    // spy — never create a real rejected promise, which would trip the unhandled-rejection
    // watcher regardless of the handler.
    const catchSpy = vi.fn().mockReturnValue(undefined);
    invokeMock.mockReturnValue({ catch: catchSpy });
    expect(() => enqueueAudioForSession("sess-2")).not.toThrow();
    expect(invokeMock).toHaveBeenCalledWith("audio_enqueue_session", {
      sessionId: "sess-2",
    });
    expect(catchSpy).toHaveBeenCalledTimes(1);
  });

  it("is a no-op for an empty session id", () => {
    enqueueAudioForSession("");
    expect(invokeMock).not.toHaveBeenCalled();
  });
});

describe("deriveTrackFetch (S3 player state machine)", () => {
  const ready = (path = "/c/x.wav"): AudioPartPrepare => ({ state: "ready", path });
  const fetching = (received: number, total: number): AudioPartPrepare => ({
    state: "fetching",
    received,
    total,
  });

  it("is ready when nothing is missing (empty input)", () => {
    expect(deriveTrackFetch([])).toEqual({ kind: "ready" });
  });

  it("is ready when every missing part is now cached (fetch complete)", () => {
    expect(deriveTrackFetch([ready(), ready("/c/y.wav")])).toEqual({ kind: "ready" });
  });

  it("keeps fetching as the headline while another part has no server copy yet", () => {
    // Auto-fetch S3.5: a not-yet-uploaded part is re-probed on the slow cadence while the
    // rest keep downloading — mid-download progress stays the honest headline.
    // The percent is TRACK-level: part 1 is 10% of the way through, part 2 has not
    // started, so the track is 5% done — not 10%, which would be the (misleading)
    // in-flight-only figure that has to fall back down once part 2 begins.
    expect(deriveTrackFetch([fetching(10, 100), { state: "not_on_server" }])).toEqual({
      kind: "fetching",
      percent: 5,
      received: 10,
      total: 100,
      currentPart: 1,
      totalParts: 2,
    });
  });

  it("is on_device when a part has no server copy and nothing is in flight", () => {
    expect(
      deriveTrackFetch([ready(), { state: "not_on_server" }]),
    ).toEqual({ kind: "on_device" });
  });

  it("aggregates progress across in-flight parts into a percent", () => {
    // Part-weighted: part 1 is 50% done, part 2 is 16.7% done → (0.5 + 0.167) / 2 = 33%.
    // `received`/`total` stay the raw byte tallies of the in-flight parts (diagnostic).
    const t = deriveTrackFetch([fetching(50, 100), fetching(50, 300)]);
    expect(t).toEqual({
      kind: "fetching",
      percent: 33,
      received: 100,
      total: 400,
      currentPart: 1,
      totalParts: 2,
    });
  });

  it("reports the FIRST in-flight part's ordinal among the missing parts (the K)", () => {
    const t = deriveTrackFetch([ready(), fetching(5, 10), { state: "queued" }]);
    expect(t).toMatchObject({ kind: "fetching", currentPart: 2, totalParts: 3 });
  });

  it("reports fetching with 0% when the total is not yet known", () => {
    expect(deriveTrackFetch([fetching(0, 0)])).toEqual({
      kind: "fetching",
      percent: 0,
      received: 0,
      total: 0,
      currentPart: 1,
      totalParts: 1,
    });
  });

  it("is queued while parts wait for a download permit and none is in flight", () => {
    expect(
      deriveTrackFetch([{ state: "queued" }, { state: "queued" }]),
    ).toEqual({ kind: "queued" });
    // A queued part never outranks live progress.
    expect(
      deriveTrackFetch([{ state: "queued" }, fetching(1, 2)]),
    ).toMatchObject({ kind: "fetching", currentPart: 2, totalParts: 2 });
  });

  it("surfaces no_space (disk precheck) over fetching/queued with the needed budget", () => {
    expect(
      deriveTrackFetch([
        { state: "no_space", needed: 1_500_000_000 },
        fetching(1, 2),
        { state: "queued" },
      ]),
    ).toEqual({ kind: "no_space", needed: 1_500_000_000 });
  });

  it("surfaces unreachable (transient) over not_on_server", () => {
    expect(
      deriveTrackFetch([{ state: "unreachable" }, { state: "not_on_server" }]),
    ).toEqual({ kind: "unreachable" });
  });

  it("ranks auth_expired below unreachable and above no_space/error/fetching", () => {
    // Connectivity outranks a stale credential…
    expect(
      deriveTrackFetch([{ state: "auth_expired" }, { state: "unreachable" }]),
    ).toEqual({ kind: "unreachable" });
    // …but the expired bearer outranks everything that needs a user action or is in
    // flight (its self-healing copy is the honest headline).
    expect(
      deriveTrackFetch([
        { state: "auth_expired" },
        { state: "no_space", needed: 1 },
        { state: "error", message: "x" },
        fetching(1, 2),
        { state: "queued" },
        { state: "not_on_server" },
      ]),
    ).toEqual({ kind: "auth_expired" });
  });

  it("surfaces verification failure with highest precedence (tamper signal)", () => {
    expect(
      deriveTrackFetch([
        { state: "verification_failed" },
        { state: "unreachable" },
        fetching(1, 2),
      ]),
    ).toEqual({ kind: "verification_failed" });
  });

  it("tells a missing key from damage, and damage counts first", () => {
    const keyMissing: AudioPartPrepare = { state: "key_missing" };
    expect(deriveTrackFetch([fetching(1, 2), keyMissing])).toEqual({ kind: "key_missing" });
    expect(deriveTrackFetch([keyMissing, { state: "verification_failed" }])).toEqual({
      kind: "verification_failed",
    });
    expect(nextPollDelayMs({ kind: "key_missing" })).toBeNull();
  });

  it("tells audio that is all missing from audio of which a part is", () => {
    const missing: AudioPartPrepare = { state: "missing" };
    expect(deriveTrackFetch([missing, missing])).toEqual({ kind: "missing", partial: false });
    expect(deriveTrackFetch([missing], 1)).toEqual({ kind: "missing", partial: true });
    expect(deriveTrackFetch([ready(), missing])).toEqual({ kind: "missing", partial: true });
    expect(deriveTrackFetch([ready()], 1)).toEqual({ kind: "ready" });
  });

  it("is missing as soon as one part is, whatever the others do", () => {
    expect(
      deriveTrackFetch([
        ready(),
        { state: "verification_failed" },
        fetching(1, 2),
        { state: "not_on_server" },
        { state: "missing" },
      ]),
    ).toEqual({ kind: "missing", partial: true });
  });

  it("surfaces a generic error message", () => {
    expect(
      deriveTrackFetch([{ state: "error", message: "disk full" }, fetching(1, 2)]),
    ).toEqual({ kind: "error", message: "disk full" });
  });

  it("counts a landed part at FULL weight so a part boundary cannot go backwards", () => {
    // The exact frame the old math got wrong: part 1 is nearly done, then it lands and
    // part 2 opens at zero. Summing only the in-flight parts reported 90% then 0%.
    const beforeBoundary = deriveTrackFetch([fetching(90, 100), { state: "queued" }]);
    const afterBoundary = deriveTrackFetch([ready(), fetching(0, 100)]);
    expect(beforeBoundary).toMatchObject({ kind: "fetching", percent: 45 });
    expect(afterBoundary).toMatchObject({ kind: "fetching", percent: 50 });
    expect((afterBoundary as { percent: number }).percent).toBeGreaterThanOrEqual(
      (beforeBoundary as { percent: number }).percent,
    );
  });

  it("never regresses across a whole 3-part fetch", () => {
    const timeline: AudioPartPrepare[][] = [
      [fetching(0, 100), { state: "queued" }, { state: "queued" }],
      [fetching(60, 100), { state: "queued" }, { state: "queued" }],
      [ready(), fetching(20, 400), { state: "queued" }],
      [ready(), ready(), fetching(10, 50)],
      [ready(), ready(), fetching(50, 50)],
    ];
    const percents = timeline.map((parts) => {
      const t = deriveTrackFetch(parts);
      return t.kind === "fetching" ? t.percent : 100;
    });
    expect(percents).toEqual([0, 20, 35, 73, 100]);
    for (let i = 1; i < percents.length; i++) {
      expect(percents[i]).toBeGreaterThanOrEqual(percents[i - 1]);
    }
  });

  it("ignores a part whose size the server has not declared yet (no divide-by-zero)", () => {
    expect(deriveTrackFetch([ready(), fetching(0, 0)])).toMatchObject({
      kind: "fetching",
      percent: 50,
    });
  });
});

describe("clampMonotonicPercent (display ratchet)", () => {
  it("moves forward with progress", () => {
    expect(clampMonotonicPercent(10, 40)).toBe(40);
  });
  it("refuses to move backwards (a stale or re-queued poll must not rewind the bar)", () => {
    expect(clampMonotonicPercent(90, 10)).toBe(90);
  });
  it("bounds the input to 0..100 and treats a non-finite reading as no progress", () => {
    expect(clampMonotonicPercent(0, 140)).toBe(100);
    expect(clampMonotonicPercent(0, -5)).toBe(0);
    expect(clampMonotonicPercent(25, NaN)).toBe(25);
    expect(clampMonotonicPercent(NaN, 25)).toBe(25);
  });
  it("starts from zero, so a caller that resets the peak gets a fresh ramp", () => {
    expect(clampMonotonicPercent(0, 3)).toBe(3);
  });
});

describe("deriveFetchGlyph (compact play affordances)", () => {
  it("is idle with no fetch, and once the track is ready", () => {
    expect(deriveFetchGlyph(null)).toEqual({ kind: "idle" });
    expect(deriveFetchGlyph({ kind: "ready" })).toEqual({ kind: "idle" });
  });

  it("is busy — with honest detail — while the fetch is actually running", () => {
    expect(deriveFetchGlyph({ kind: "pending" })).toEqual({
      kind: "busy",
      label: "Waiting to fetch…",
    });
    expect(deriveFetchGlyph({ kind: "queued" })).toEqual({
      kind: "busy",
      label: "Waiting to fetch…",
    });
    expect(
      deriveFetchGlyph({
        kind: "fetching",
        percent: 42,
        received: 42,
        total: 100,
        currentPart: 1,
        totalParts: 1,
      }),
    ).toEqual({ kind: "busy", label: "Fetching… 42%" });
  });

  it("blocks (never silently) on every terminal, carrying the reason", () => {
    expect(deriveFetchGlyph({ kind: "missing", partial: false })).toEqual({
      kind: "blocked",
      label: "Audio is missing. It isn't on this device or your Relay.",
    });
    expect(deriveFetchGlyph({ kind: "on_device" })).toEqual({
      kind: "blocked",
      label: "Audio isn't backed up to sync yet",
    });
    expect(deriveFetchGlyph({ kind: "unreachable" })).toEqual({
      kind: "blocked",
      label: "Can't reach Relay",
    });
    expect(deriveFetchGlyph({ kind: "auth_expired" })).toEqual({
      kind: "blocked",
      label: AUTH_EXPIRED_FETCH_COPY,
    });
    expect(deriveFetchGlyph({ kind: "verification_failed" })).toEqual({
      kind: "blocked",
      label: "Audio failed verification",
    });
    expect(deriveFetchGlyph({ kind: "key_missing" })).toEqual({
      kind: "blocked",
      label: "This computer doesn't have the key for this recording.",
    });
    expect(deriveFetchGlyph({ kind: "no_space", needed: 1024 * 1024 })).toEqual({
      kind: "blocked",
      label: "Not enough disk space (need ~1.0 MB)",
    });
    expect(deriveFetchGlyph({ kind: "error", message: "boom" })).toEqual({
      kind: "blocked",
      label: "boom",
    });
  });
});

describe("formatTrackFetchLabel (aggregate copy)", () => {
  it("single-part → 'Fetching… N%'", () => {
    expect(
      formatTrackFetchLabel({ percent: 42, currentPart: 1, totalParts: 1 }),
    ).toBe("Fetching… 42%");
  });
  it("single-part with unknown percent → 'Fetching…'", () => {
    expect(
      formatTrackFetchLabel({ percent: 0, currentPart: 1, totalParts: 1 }),
    ).toBe("Fetching…");
  });
  it("multi-part → 'Fetching part K of M — N%'", () => {
    expect(
      formatTrackFetchLabel({ percent: 37, currentPart: 2, totalParts: 3 }),
    ).toBe("Fetching part 2 of 3 — 37%");
  });
  it("multi-part with unknown percent omits the suffix", () => {
    expect(
      formatTrackFetchLabel({ percent: 0, currentPart: 1, totalParts: 4 }),
    ).toBe("Fetching part 1 of 4…");
  });
});

describe("formatNoSpace", () => {
  it("renders the honest need-~X copy from the byte budget", () => {
    expect(formatNoSpace(2 * 1024 * 1024 * 1024)).toBe(
      "Not enough disk space (need ~2.0 GB)",
    );
  });
});

describe("nextPollDelayMs (auto-fetch cadence)", () => {
  const fetching = (): ReturnType<typeof deriveTrackFetch> =>
    deriveTrackFetch([{ state: "fetching", received: 1, total: 2 }]);
  it("polls fast while downloading or waiting for a permit", () => {
    expect(nextPollDelayMs(fetching())).toBe(600);
    expect(nextPollDelayMs({ kind: "queued" })).toBe(600);
    // Nothing resolved yet — the fast cadence gets the first real answer on screen.
    expect(nextPollDelayMs({ kind: "pending" })).toBe(600);
  });
  it("re-probes on the slow 30s cadence while the server lacks a blob", () => {
    expect(nextPollDelayMs({ kind: "on_device" })).toBe(30_000);
    expect(ON_DEVICE_REPROBE_MS).toBe(30_000);
  });
  it("re-probes on the slow cadence while the bearer is expired (self-healing)", () => {
    expect(nextPollDelayMs({ kind: "auth_expired" })).toBe(30_000);
  });
  it("stops on ready and on the terminals that need a user action", () => {
    expect(nextPollDelayMs({ kind: "ready" })).toBeNull();
    expect(nextPollDelayMs({ kind: "missing", partial: true })).toBeNull();
    expect(nextPollDelayMs({ kind: "unreachable" })).toBeNull();
    expect(nextPollDelayMs({ kind: "no_space", needed: 1 })).toBeNull();
    expect(nextPollDelayMs({ kind: "verification_failed" })).toBeNull();
    expect(nextPollDelayMs({ kind: "error", message: "x" })).toBeNull();
  });
});

describe("prepareAudioPart / cancelAudioPart / enqueueAudioForDictation IPC", () => {
  beforeEach(() => invokeMock.mockReset());

  it("prepareAudioPart invokes with the part id (normal class) and returns the DTO", async () => {
    const { syncCommands } = await import("./sync");
    invokeMock.mockResolvedValue({ state: "fetching", received: 1, total: 2 });
    const r = await syncCommands.prepareAudioPart("part-9");
    expect(invokeMock).toHaveBeenCalledWith("audio_prepare_part", {
      partId: "part-9",
      highPriority: false,
    });
    expect(r).toEqual({ state: "fetching", received: 1, total: 2 });
  });

  it("prepareAudioPart forwards the high-priority class (session-view promotion)", async () => {
    const { syncCommands } = await import("./sync");
    invokeMock.mockResolvedValue({ state: "queued" });
    await syncCommands.prepareAudioPart("part-9", { highPriority: true });
    expect(invokeMock).toHaveBeenCalledWith("audio_prepare_part", {
      partId: "part-9",
      highPriority: true,
    });
  });

  it("cancelAudioPart invokes with the part id", async () => {
    const { syncCommands } = await import("./sync");
    invokeMock.mockResolvedValue(undefined);
    await syncCommands.cancelAudioPart("part-9");
    expect(invokeMock).toHaveBeenCalledWith("audio_cancel_part", { partId: "part-9" });
  });

  it("releaseAudioPart invokes cancel-if-queued semantics with the part id", async () => {
    const { syncCommands } = await import("./sync");
    invokeMock.mockResolvedValue(true);
    await expect(syncCommands.releaseAudioPart("part-9")).resolves.toBe(true);
    expect(invokeMock).toHaveBeenCalledWith("audio_release_part", { partId: "part-9" });
  });

  it("audioCacheStats / audioCacheClear round-trip the cache footprint", async () => {
    const { syncCommands } = await import("./sync");
    invokeMock.mockResolvedValue({ bytes: 42, files: 2 });
    await expect(syncCommands.audioCacheStats()).resolves.toEqual({
      bytes: 42,
      files: 2,
    });
    expect(invokeMock).toHaveBeenCalledWith("audio_cache_stats");
    invokeMock.mockResolvedValue({ bytes: 0, files: 0 });
    await expect(syncCommands.audioCacheClear()).resolves.toEqual({
      bytes: 0,
      files: 0,
    });
    expect(invokeMock).toHaveBeenCalledWith("audio_cache_clear");
  });

  it("enqueueAudioForDictation is fire-and-forget and no-ops on empty id", () => {
    const catchSpy = vi.fn();
    invokeMock.mockReturnValue({ catch: catchSpy });
    enqueueAudioForDictation("dict-1");
    expect(invokeMock).toHaveBeenCalledWith("audio_enqueue_dictation", {
      dictationId: "dict-1",
    });
    expect(catchSpy).toHaveBeenCalledTimes(1);
    invokeMock.mockReset();
    enqueueAudioForDictation("");
    expect(invokeMock).not.toHaveBeenCalled();
  });
});

describe("syncCapabilityFloorReached", () => {
  const status = (over: Partial<SyncStatus>): SyncStatus => ({
    phase: "connected",
    serverUrl: "https://relay.example",
    email: "user@example.com",
    deviceFingerprint: null,
    roster: [],
    vaultKeyEpoch: 1,
    rosterFingerprint: null,
    syncEnabled: true,
    lastError: null,
    pendingEntries: 0,
    pendingBytes: 0,
    ackedThisSession: 0,
    lastSuccess: null,
    pullBehind: 0,
    audioUploadOutstanding: 0,
    audioBackfillOutstanding: 0,
    audioUploadFailed: 0,
    audioUploadedTotal: 0,
    audioBackfillComplete: true,
    ...over,
  });
  const floor = (required: number) => ({ relayCapability: { required, requested: required } });

  it.each([
    // [what, status, syncConfig.syncEnabled, level, enabled]
    ["level 0 is never gated", status(floor(0)), true, 0, true],
    ["a negative level is never gated", status({}), true, -1, true],
    ["no status yet, sync never turned on: writes freely", null, false, 1, true],
    ["no status yet, sync on: off until the first poll", null, true, 1, false],
    ["no status yet, level 0", null, true, 0, true],
    ["sync off writes freely", status({ syncEnabled: false, ...floor(0) }), true, 1, true],
    ["the status wins over the config", status(floor(0)), false, 1, false],
    ["floor below the level", status(floor(0)), true, 1, false],
    ["floor at the level", status(floor(1)), true, 1, true],
    ["floor above the level", status(floor(2)), true, 1, true],
    ["floor one short", status(floor(1)), true, 2, false],
    ["unknown floor (null) counts as 0", status({ relayCapability: null }), true, 1, false],
    ["unknown floor (older snapshot) counts as 0", status({}), true, 1, false],
    [
      "requested alone never enables",
      status({ relayCapability: { required: 0, requested: 5 } }),
      true,
      1,
      false,
    ],
  ] as const)("%s", (_what, s, configEnabled, level, enabled) => {
    expect(syncCapabilityFloorReached(s, configEnabled, level)).toBe(enabled);
  });

  it("never reads the roster", () => {
    const peer = {
      fingerprint: "AAAA",
      isSelf: false,
      pending: false,
      label: "Old laptop",
      platform: "windows",
    };
    expect(syncCapabilityFloorReached(status({ roster: [peer], ...floor(1) }), true, 1)).toBe(true);
    expect(syncCapabilityFloorReached(status({ roster: [], ...floor(0) }), true, 1)).toBe(false);
  });
});
