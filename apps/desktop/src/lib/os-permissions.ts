import { toast } from "sonner";
import { commands, type PermissionStatusDto, type PrivacyPane } from "@/lib/tauri";

export const OPEN_SETTINGS_FAILED = "Couldn't open settings";

/// Opens the OS settings page for `pane`, and says so if it can't.
export async function openPrivacyPane(pane: PrivacyPane) {
  const r = await commands.openPrivacySettings(pane);
  if (r.status === "error") toast.error(OPEN_SETTINGS_FAILED, { description: r.error.message });
}

/// Paste on macOS keys ⌘V through System Events, which needs Accessibility
/// trusted and Automation not turned off. A first paste with Automation not
/// yet asked is fine: macOS asks then.
export function pasteBlockedBy(
  accessibility: PermissionStatusDto,
  automation: PermissionStatusDto,
): boolean {
  return accessibility === "NotDetermined" || accessibility === "Denied" || automation === "Denied";
}

/// Reads both permissions without prompting. A failed read doesn't block the
/// paste; the paste then reports its own error.
export async function isPasteBlocked(): Promise<boolean> {
  const [ax, ae] = await Promise.all([
    commands.checkAccessibilityPermission(),
    commands.checkAutomationPermission(),
  ]);
  return (
    ax.status === "ok" && ae.status === "ok" && pasteBlockedBy(ax.data, ae.data)
  );
}
