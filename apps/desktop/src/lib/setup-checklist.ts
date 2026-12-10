import type { EnginePhase } from "@/stores/appStore";
import type { CaptureSourceDto } from "@/lib/tauri";
import type { ScreenCapturePermission } from "@/lib/screen-capture-permission";

export type Platform = "macos" | "windows" | "other";

/// A permission as setup sees it. "Unavailable" means this platform (or this
/// build) has no way to read it.
export type PermissionState = "Granted" | "Denied" | "NotDetermined" | "Unavailable";

/// Everything the setup flow reads. Built fresh from live state on every
/// render and never stored, so setup resumes after a quit.
export interface SetupSnapshot {
  platform: Platform;
  enginePhase: EnginePhase;
  micPermission: PermissionState;
  /// The mic check has heard sound this launch. In memory only.
  micHeard: boolean;
  captureSource: CaptureSourceDto;
  systemAudio: ScreenCapturePermission;
  hasDictated: boolean;
  /// A dictation slot is set to paste.
  pastes: boolean;
  accessibility: PermissionState;
  automation: PermissionState;
  /// A paste this launch was stopped for want of permission. In memory only.
  pasteBlocked: boolean;
  aiConnected: boolean;
}

export type SetupRowId =
  | "speech"
  | "mic"
  | "windows-mic-privacy"
  | "system-audio"
  | "paste"
  | "dictation"
  | "ai";

/// done: nothing to do. working: the app is on it (a download, a first read).
/// open: the person hasn't done it yet. blocked: something is off and needs them.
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

/// "Requested" counts as blocked: macOS applies a Screen Recording grant only
/// after a relaunch, so the relaunch helper is the next step.
function permissionStatus(permission: ScreenCapturePermission): SetupRowStatus {
  if (permission === "Granted") return "done";
  if (permission === "Denied" || permission === "Requested") return "blocked";
  return "open";
}

export function deriveSetupChecklist(s: SetupSnapshot): SetupRow[] {
  const rows: SetupRow[] = [
    { id: "speech", required: true, status: ENGINE_STATUS[s.enginePhase] },
  ];

  // A dictation already proves the mic was heard on an earlier launch.
  const heard = s.micHeard || s.hasDictated;
  if (s.platform === "windows") {
    // Windows reads the mic from capture: denied means its privacy switch is
    // off, and nothing read yet means capture hasn't opened the mic.
    rows.push(
      {
        id: "windows-mic-privacy",
        required: true,
        status:
          s.micPermission === "Denied" ? "blocked" : s.micPermission === "Granted" ? "done" : "working",
      },
      { id: "mic", required: true, status: heard ? "done" : "open" },
    );
  } else {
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

  if (s.platform === "macos" && s.pastes) {
    // Automation not yet asked is fine: macOS asks on the first paste.
    const status: SetupRowStatus =
      s.automation === "Denied" || s.pasteBlocked
        ? "blocked"
        : s.accessibility === "Granted"
          ? "done"
          : "open";
    rows.push({ id: "paste", required: false, status });
  }

  rows.push({ id: "ai", required: false, status: s.aiConnected ? "done" : "open" });
  return rows;
}

/// One screen of the setup flow, in the order they're shown.
export type SetupStepId =
  | "welcome"
  | "windows-mic"
  | "mic"
  | "system-audio"
  | "speech"
  | "practice"
  | "ai"
  | "done";

/// The rows each step settles, in the order the steps are shown. A step with
/// rows shows only when its first row applies here, and that row is the
/// step's own status. The rest ride along: the practice step asks about paste
/// once a dictation lands.
const STEP_ROWS: Record<SetupStepId, SetupRowId[]> = {
  welcome: [],
  "windows-mic": ["windows-mic-privacy"],
  mic: ["mic"],
  "system-audio": ["system-audio"],
  speech: ["speech"],
  practice: ["dictation", "paste"],
  ai: ["ai"],
  done: [],
};

const STEP_ORDER = Object.keys(STEP_ROWS) as SetupStepId[];

export function setupSteps(rows: SetupRow[]): SetupStepId[] {
  return STEP_ORDER.filter((step) => {
    const [own] = STEP_ROWS[step];
    return own === undefined || rows.some((r) => r.id === own);
  });
}

/// A step's own status, or null for the welcome and done screens.
export function stepStatus(rows: SetupRow[], step: SetupStepId): SetupRowStatus | null {
  const [own] = STEP_ROWS[step];
  return rows.find((r) => r.id === own)?.status ?? null;
}

/// Where the flow opens. "start" is the welcome screen. "resume" is the first
/// step still waiting on the person, except that it stays the welcome screen
/// while that step is the mic or earlier: hearing the mic is in memory only,
/// so that is every launch before a first dictation. "blocked" is the first
/// step with something off.
export type SetupEntry = "start" | "resume" | "blocked";

export function entryStep(rows: SetupRow[], entry: SetupEntry): SetupStepId {
  if (entry === "start") return "welcome";
  const steps = setupSteps(rows);
  const hasBlocked = (step: SetupStepId) =>
    STEP_ROWS[step].some((id) => rows.find((r) => r.id === id)?.status === "blocked");
  if (entry === "blocked") return steps.find(hasBlocked) ?? "welcome";

  const next =
    steps.find((step) => stepStatus(rows, step) === "open" || hasBlocked(step)) ?? "done";
  return steps.indexOf(next) <= steps.indexOf("mic") ? "welcome" : next;
}

/// Rows that are broken: what brings back the "Finish setup" entry for
/// someone who already finished setup. Only a feature the person uses can
/// break: an optional row is blocked only for a capture source or a
/// dictation output they chose.
export function blockedRows(rows: SetupRow[]): number {
  return rows.filter((r) => r.status === "blocked").length;
}
