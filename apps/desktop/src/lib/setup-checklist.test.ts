import { describe, it, expect } from "vitest";
import {
  brokenRequiredRows,
  deriveSetupChecklist,
  firstUnsatisfiedRow,
  requiredDone,
  type SetupRowId,
  type SetupRowStatus,
  type SetupSnapshot,
} from "./setup-checklist";

/// A Mac on its very first launch, before anything has happened.
const FRESH: SetupSnapshot = {
  platform: "macos",
  enginePhase: "idle",
  micPermission: "NotDetermined",
  micHeard: false,
  captureSource: "Mixed",
  systemAudio: "NotDetermined",
  hasDictated: false,
  aiConnected: false,
  syncEnabled: false,
};

function statusOf(snapshot: SetupSnapshot, id: SetupRowId): SetupRowStatus | undefined {
  return deriveSetupChecklist(snapshot).find((r) => r.id === id)?.status;
}

describe("deriveSetupChecklist rows", () => {
  it.each<[string, Partial<SetupSnapshot>, SetupRowId, SetupRowStatus]>([
    ["speech not started", { enginePhase: "idle" }, "speech", "open"],
    ["speech downloading", { enginePhase: "downloading" }, "speech", "working"],
    ["speech getting ready", { enginePhase: "initializing" }, "speech", "working"],
    ["speech ready", { enginePhase: "ready" }, "speech", "done"],
    ["speech failed", { enginePhase: "error" }, "speech", "blocked"],
    ["mic untested", {}, "mic", "open"],
    ["mic heard this launch", { micPermission: "Granted", micHeard: true }, "mic", "done"],
    ["mic proven by an earlier dictation", { micPermission: "Granted", hasDictated: true }, "mic", "done"],
    ["mic denied", { micPermission: "Denied", micHeard: true }, "mic", "blocked"],
    ["no dictation yet", {}, "dictation", "open"],
    ["dictated", { hasDictated: true }, "dictation", "done"],
    ["system audio not asked", { systemAudio: "NotDetermined" }, "system-audio", "open"],
    ["system audio allowed", { systemAudio: "Granted" }, "system-audio", "done"],
    ["system audio denied", { systemAudio: "Denied" }, "system-audio", "blocked"],
    ["no AI provider", {}, "ai", "open"],
    ["AI provider connected", { aiConnected: true }, "ai", "done"],
    ["sync off", {}, "sync", "open"],
    ["sync on", { syncEnabled: true }, "sync", "done"],
  ])("%s", (_name, patch, id, status) => {
    expect(statusOf({ ...FRESH, ...patch }, id)).toBe(status);
  });

  it("asks about this computer's sound only on a Mac whose source includes it", () => {
    expect(statusOf({ ...FRESH, captureSource: "MicOnly" }, "system-audio")).toBeUndefined();
    expect(statusOf({ ...FRESH, platform: "windows" }, "system-audio")).toBeUndefined();
    expect(statusOf({ ...FRESH, captureSource: "SystemOnly" }, "system-audio")).toBe("open");
  });

  it("shows the Windows mic privacy row in place of the mic row only when Windows denies the mic", () => {
    const windows = { ...FRESH, platform: "windows" as const };
    expect(statusOf(windows, "windows-mic-privacy")).toBeUndefined();
    expect(statusOf(windows, "mic")).toBe("open");

    const denied = { ...windows, micPermission: "Denied" as const };
    expect(statusOf(denied, "windows-mic-privacy")).toBe("blocked");
    expect(statusOf(denied, "mic")).toBeUndefined();
    expect(statusOf({ ...FRESH, micPermission: "Denied" }, "windows-mic-privacy")).toBeUndefined();
  });

  it("requires speech and the mic, and nothing else", () => {
    const required = deriveSetupChecklist(FRESH)
      .filter((r) => r.required)
      .map((r) => r.id);
    expect(required).toEqual(["speech", "mic"]);
  });
});

describe("the Finish setup entry", () => {
  const finished = { ...FRESH, enginePhase: "ready" as const, micPermission: "Granted" as const, hasDictated: true };

  it("stays away when nothing required is broken, even with optional rows open", () => {
    expect(brokenRequiredRows(deriveSetupChecklist({ ...finished, micHeard: false }))).toBe(0);
    expect(brokenRequiredRows(deriveSetupChecklist({ ...finished, systemAudio: "Denied" }))).toBe(0);
  });

  it.each<[string, Partial<SetupSnapshot>]>([
    ["speech recognition fails", { enginePhase: "error" }],
    ["the mic is turned off", { micPermission: "Denied" }],
    ["Windows blocks the mic", { platform: "windows", micPermission: "Denied" }],
  ])("comes back when %s", (_name, patch) => {
    expect(brokenRequiredRows(deriveSetupChecklist({ ...finished, ...patch }))).toBe(1);
  });
});

/// Setup step by step. Each entry is what the person has done so far, as it
/// is persisted or reported by the OS, so it survives a quit. `micHeard` is
/// the only in-memory input and a quit clears it.
const STEPS: { did: string; state: Partial<SetupSnapshot>; resumesAt: SetupRowId | null }[] = [
  { did: "nothing yet", state: {}, resumesAt: "speech" },
  { did: "the download started", state: { enginePhase: "downloading" }, resumesAt: "mic" },
  { did: "speech became ready", state: { enginePhase: "ready" }, resumesAt: "mic" },
  { did: "allowed the mic", state: { enginePhase: "ready", micPermission: "Granted" }, resumesAt: "mic" },
  {
    did: "dictated once",
    state: { enginePhase: "ready", micPermission: "Granted", hasDictated: true },
    resumesAt: "system-audio",
  },
  {
    did: "allowed this computer's sound",
    state: { enginePhase: "ready", micPermission: "Granted", hasDictated: true, systemAudio: "Granted" },
    resumesAt: "ai",
  },
  {
    did: "connected AI",
    state: {
      enginePhase: "ready",
      micPermission: "Granted",
      hasDictated: true,
      systemAudio: "Granted",
      aiConnected: true,
    },
    resumesAt: "sync",
  },
  {
    did: "set up sync",
    state: {
      enginePhase: "ready",
      micPermission: "Granted",
      hasDictated: true,
      systemAudio: "Granted",
      aiConnected: true,
      syncEnabled: true,
    },
    resumesAt: null,
  },
];

describe("resume after a quit", () => {
  it.each(STEPS)("after a quit once $did, it resumes at $resumesAt", ({ state, resumesAt }) => {
    const relaunched = deriveSetupChecklist({ ...FRESH, ...state, micHeard: false });
    expect(firstUnsatisfiedRow(relaunched)).toBe(resumesAt);
  });

  it("a mic test this launch moves on from the mic, and a quit brings it back until a dictation proves it", () => {
    const allowed = { ...FRESH, enginePhase: "ready" as const, micPermission: "Granted" as const };
    expect(firstUnsatisfiedRow(deriveSetupChecklist({ ...allowed, micHeard: true }))).toBe("dictation");
    expect(requiredDone(deriveSetupChecklist({ ...allowed, micHeard: true }))).toBe(true);
    expect(firstUnsatisfiedRow(deriveSetupChecklist({ ...allowed, micHeard: false }))).toBe("mic");
  });
});
