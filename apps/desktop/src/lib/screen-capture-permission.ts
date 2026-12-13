import type { CaptureSourceDto, ScreenCapturePermissionDto } from "@/lib/types";

/**
 * macOS gates system-audio capture on the Screen Recording permission. The OS
 * only reports granted or not granted, so "Denied" is derived: not granted
 * after the app has already asked once. "Requested" is in memory only: the
 * prompt was shown this launch, and macOS applies a grant only after a
 * relaunch. "Unavailable" is every other platform, where system audio needs no
 * permission.
 */
export type ScreenCapturePermission =
  | "Granted"
  | "NotDetermined"
  | "Requested"
  | "Denied"
  | "Unavailable";

export const SCREEN_CAPTURE_SETTINGS_URL =
  "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";

export function deriveScreenCapturePermission(
  status: ScreenCapturePermissionDto,
  requestedBefore: boolean,
): ScreenCapturePermission {
  if (status === "NotDetermined" && requestedBefore) return "Denied";
  return status;
}

export function includesSystemAudio(source: CaptureSourceDto): boolean {
  return source !== "MicOnly";
}

/**
 * The source capture actually runs with. The stored preference is never
 * rewritten; without the permission, capture runs mic-only.
 */
export function effectiveCaptureSource(
  source: CaptureSourceDto,
  permission: ScreenCapturePermission | null,
): CaptureSourceDto {
  if (permission === "Granted" || permission === "Unavailable") return source;
  return "MicOnly";
}
