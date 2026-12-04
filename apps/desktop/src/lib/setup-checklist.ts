import type { EnginePhase } from "@/stores/appStore";
import type { CaptureSourceDto } from "@/lib/tauri";

export type Platform = "macos" | "windows" | "other";

/// A permission as the checklist sees it. "Unavailable" means this platform
/// (or this build) has no way to read it.
export type PermissionState = "Granted" | "Denied" | "NotDetermined" | "Unavailable";

/// Everything the welcome checklist reads. Built fresh from live state on
/// every render and never stored, so the checklist resumes after a quit.
export interface SetupSnapshot {
  platform: Platform;
  enginePhase: EnginePhase;
  micPermission: PermissionState;
  /// The mic test has heard sound this launch. In memory only.
  micHeard: boolean;
  captureSource: CaptureSourceDto;
  systemAudio: PermissionState;
  hasDictated: boolean;
  aiConnected: boolean;
  syncEnabled: boolean;
}

export type SetupRowId =
  | "speech"
  | "mic"
  | "windows-mic-privacy"
  | "system-audio"
  | "dictation"
  | "ai"
  | "sync";

/// done: nothing to do. working: the app is on it (a download). open: the
/// person hasn't done it yet. blocked: something is broken and needs them.
export type SetupRowStatus = "done" | "working" | "open" | "blocked";

export interface SetupRow {
  id: SetupRowId;
  required: boolean;
  status: SetupRowStatus;
}

const ENGINE_STATUS: Record<EnginePhase, SetupRowStatus> = {
  idle: "open",
  downloading: "working",
  initializing: "working",
  ready: "done",
  error: "blocked",
};

function permissionStatus(permission: PermissionState): SetupRowStatus {
  if (permission === "Granted") return "done";
  if (permission === "Denied") return "blocked";
  return "open";
}

export function deriveSetupChecklist(s: SetupSnapshot): SetupRow[] {
  const rows: SetupRow[] = [
    { id: "speech", required: true, status: ENGINE_STATUS[s.enginePhase] },
  ];

  if (s.platform === "windows" && s.micPermission === "Denied") {
    rows.push({ id: "windows-mic-privacy", required: true, status: "blocked" });
  } else {
    // A dictation already proves the mic was heard on an earlier launch.
    const heard = s.micHeard || s.hasDictated;
    rows.push({
      id: "mic",
      required: true,
      status: s.micPermission === "Denied" ? "blocked" : heard ? "done" : "open",
    });
  }

  rows.push({ id: "dictation", required: false, status: s.hasDictated ? "done" : "open" });

  if (s.platform === "macos" && s.captureSource !== "MicOnly") {
    rows.push({ id: "system-audio", required: false, status: permissionStatus(s.systemAudio) });
  }

  rows.push(
    { id: "ai", required: false, status: s.aiConnected ? "done" : "open" },
    { id: "sync", required: false, status: s.syncEnabled ? "done" : "open" },
  );
  return rows;
}

/// The row the welcome opens on: the first one that still needs the person.
export function firstUnsatisfiedRow(rows: SetupRow[]): SetupRowId | null {
  return rows.find((r) => r.status === "open" || r.status === "blocked")?.id ?? null;
}

export function requiredDone(rows: SetupRow[]): boolean {
  return rows.every((r) => !r.required || r.status === "done");
}

/// Required rows that are broken: what brings back the "Finish setup" entry
/// for someone who already finished the welcome.
export function brokenRequiredRows(rows: SetupRow[]): number {
  return rows.filter((r) => r.required && r.status === "blocked").length;
}
