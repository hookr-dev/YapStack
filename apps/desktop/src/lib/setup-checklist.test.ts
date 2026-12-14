import { describe, it, expect } from "vitest";
import {
  blockedRows,
  deriveSetupChecklist,
  entryStep,
  setupSteps,
  stepStatus,
  type SetupRowId,
  type SetupRowStatus,
  type SetupSnapshot,
  type SetupStepId,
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
  pastes: true,
  accessibility: "NotDetermined",
  automation: "NotDetermined",
  pasteBlocked: false,
  aiConnected: false,
};

const WINDOWS: SetupSnapshot = { ...FRESH, platform: "windows" };

function statusOf(snapshot: SetupSnapshot, id: SetupRowId): SetupRowStatus | undefined {
  return deriveSetupChecklist(snapshot).find((r) => r.id === id)?.status;
}

function stepsFor(snapshot: SetupSnapshot): SetupStepId[] {
  return setupSteps(deriveSetupChecklist(snapshot));
}

function resumesAt(snapshot: SetupSnapshot): SetupStepId {
  return entryStep(deriveSetupChecklist(snapshot), "resume");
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
    ["system audio asked this launch", { systemAudio: "Requested" }, "system-audio", "blocked"],
    ["paste not yet allowed", {}, "paste", "open"],
    ["paste allowed, System Events not yet asked", { accessibility: "Granted" }, "paste", "done"],
    ["paste allowed", { accessibility: "Granted", automation: "Granted" }, "paste", "done"],
    ["paste's System Events turned off", { accessibility: "Granted", automation: "Denied" }, "paste", "blocked"],
    ["a paste this launch was stopped", { pasteBlocked: true }, "paste", "blocked"],
    ["no AI provider", {}, "ai", "open"],
    ["AI provider connected", { aiConnected: true }, "ai", "done"],
  ])("%s", (_name, patch, id, status) => {
    expect(statusOf({ ...FRESH, ...patch }, id)).toBe(status);
  });

  it.each<[string, Partial<SetupSnapshot>, SetupRowStatus, SetupRowStatus]>([
    ["capture hasn't opened the mic yet", { micPermission: "NotDetermined" }, "working", "open"],
    ["the switch is on", { micPermission: "Granted" }, "done", "open"],
    ["the switch is on and the mic heard", { micPermission: "Granted", micHeard: true }, "done", "done"],
    ["the switch is off", { micPermission: "Denied" }, "blocked", "open"],
  ])("Windows: %s", (_name, patch, privacy, mic) => {
    expect(statusOf({ ...WINDOWS, ...patch }, "windows-mic-privacy")).toBe(privacy);
    expect(statusOf({ ...WINDOWS, ...patch }, "mic")).toBe(mic);
  });

  it("asks about this computer's sound only on a Mac whose source includes it", () => {
    expect(statusOf({ ...FRESH, captureSource: "MicOnly" }, "system-audio")).toBeUndefined();
    expect(statusOf(WINDOWS, "system-audio")).toBeUndefined();
    expect(statusOf({ ...FRESH, captureSource: "SystemOnly" }, "system-audio")).toBe("open");
  });

  it("asks about paste only on a Mac with a dictation slot that pastes", () => {
    expect(statusOf({ ...FRESH, pastes: false }, "paste")).toBeUndefined();
    expect(statusOf(WINDOWS, "paste")).toBeUndefined();
  });

  it("requires speech and the mic, and nothing else", () => {
    const required = (s: SetupSnapshot) =>
      deriveSetupChecklist(s)
        .filter((r) => r.required)
        .map((r) => r.id);
    expect(required(FRESH)).toEqual(["speech", "mic"]);
    expect(required(WINDOWS)).toEqual(["speech", "windows-mic-privacy", "mic"]);
  });
});

describe("the setup steps", () => {
  it("a Mac recording both sides: welcome, mic, this computer's audio, speech, practice, AI, done", () => {
    expect(stepsFor(FRESH)).toEqual(["welcome", "mic", "system-audio", "speech", "practice", "ai", "done"]);
  });

  it("a mic-only Mac skips this computer's audio", () => {
    expect(stepsFor({ ...FRESH, captureSource: "MicOnly" })).toEqual([
      "welcome",
      "mic",
      "speech",
      "practice",
      "ai",
      "done",
    ]);
  });

  it("Windows checks its mic switch first, in place of this computer's audio", () => {
    expect(stepsFor(WINDOWS)).toEqual(["welcome", "windows-mic", "mic", "speech", "practice", "ai", "done"]);
  });

  it("each step reads its status from its row; the welcome and done screens have none", () => {
    const rows = deriveSetupChecklist({ ...FRESH, enginePhase: "downloading", hasDictated: true });
    expect(stepStatus(rows, "speech")).toBe("working");
    expect(stepStatus(rows, "practice")).toBe("done");
    expect(stepStatus(rows, "mic")).toBe("done");
    expect(stepStatus(rows, "welcome")).toBeNull();
    expect(stepStatus(rows, "done")).toBeNull();
  });
});

/// Setup step by step. Each entry is what the person has done so far, as it
/// is persisted or reported by the OS, so it survives a quit. `micHeard` is
/// the only in-memory input and a quit clears it.
const DICTATED: Partial<SetupSnapshot> = { enginePhase: "ready", micPermission: "Granted", hasDictated: true };
const RESUMES: { did: string; state: Partial<SetupSnapshot>; at: SetupStepId }[] = [
  { did: "nothing yet", state: {}, at: "welcome" },
  { did: "the download started", state: { enginePhase: "downloading" }, at: "welcome" },
  { did: "allowed the mic", state: { enginePhase: "ready", micPermission: "Granted" }, at: "welcome" },
  { did: "dictated once", state: DICTATED, at: "system-audio" },
  { did: "allowed this computer's audio, paste still not allowed", state: { ...DICTATED, systemAudio: "Granted" }, at: "ai" },
  {
    did: "allowed paste",
    state: { ...DICTATED, systemAudio: "Granted", accessibility: "Granted" },
    at: "ai",
  },
  {
    did: "connected AI",
    state: { ...DICTATED, systemAudio: "Granted", accessibility: "Granted", aiConnected: true },
    at: "done",
  },
];

describe("resume after a quit", () => {
  it.each(RESUMES)("after a quit once $did, it opens at $at", ({ state, at }) => {
    expect(resumesAt({ ...FRESH, ...state, micHeard: false })).toBe(at);
  });

  it("a broken download after the mic is proven opens at the speech step", () => {
    expect(resumesAt({ ...FRESH, ...DICTATED, systemAudio: "Granted", enginePhase: "error" })).toBe("speech");
  });

  it("About opens at the welcome screen whatever is done", () => {
    const rows = deriveSetupChecklist({ ...FRESH, ...DICTATED, systemAudio: "Granted", aiConnected: true });
    expect(entryStep(rows, "start")).toBe("welcome");
  });
});

describe("opening at the first step with something off", () => {
  it.each<[string, SetupSnapshot, SetupStepId]>([
    ["the mic is off on a Mac", { ...FRESH, micPermission: "Denied" }, "mic"],
    ["Windows blocks the mic", { ...WINDOWS, micPermission: "Denied" }, "windows-mic"],
    ["the download failed", { ...FRESH, enginePhase: "error" }, "speech"],
    ["a paste was stopped", { ...FRESH, pasteBlocked: true }, "practice"],
    ["nothing is off", FRESH, "welcome"],
  ])("%s", (_name, snapshot, step) => {
    expect(entryStep(deriveSetupChecklist(snapshot), "blocked")).toBe(step);
  });
});

describe("the Finish setup entry", () => {
  const finished: SetupSnapshot = {
    ...FRESH,
    enginePhase: "ready",
    micPermission: "Granted",
    hasDictated: true,
    accessibility: "Granted",
  };

  it("stays away when nothing is broken, even with optional rows open", () => {
    expect(blockedRows(deriveSetupChecklist({ ...finished, micHeard: false }))).toBe(0);
    expect(blockedRows(deriveSetupChecklist({ ...finished, systemAudio: "NotDetermined" }))).toBe(0);
    expect(blockedRows(deriveSetupChecklist({ ...finished, platform: "windows" }))).toBe(0);
  });

  it.each<[string, Partial<SetupSnapshot>]>([
    ["speech recognition fails", { enginePhase: "error" }],
    ["the mic is turned off", { micPermission: "Denied" }],
    ["Windows blocks the mic", { platform: "windows", micPermission: "Denied" }],
    ["Screen Recording is turned off for a source that needs it", { systemAudio: "Denied" }],
    ["a paste is stopped for want of permission", { pasteBlocked: true }],
  ])("comes back when %s", (_name, patch) => {
    expect(blockedRows(deriveSetupChecklist({ ...finished, ...patch }))).toBe(1);
  });
});
