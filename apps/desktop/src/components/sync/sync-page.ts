import type { SyncStatus } from "@/lib/sync";

export const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e));

/// Moves focus to the line that says where sync stands, for actions that remove
/// the control they were started from.
export function focusSyncHeading() {
  document.querySelector<HTMLElement>("[data-sync-heading]")?.focus();
}

export function hostOf(url: string): string {
  try {
    return new URL(url).host || url;
  } catch {
    return url;
  }
}

/// OS as the device reported it, as the word people use for it.
export function platformName(platform: string | null): string | null {
  switch (platform) {
    case "macos":
      return "Mac";
    case "windows":
      return "Windows";
    case "linux":
      return "Linux";
    default:
      return null;
  }
}

/// Where to go to approve this device.
export function approvalInstruction(status: SyncStatus | null): string {
  const approvers = (status?.roster ?? []).filter((d) => !d.isSelf && !d.pending);
  if (approvers.length === 0) {
    return "No approved device is on this account, so nothing can approve this one. Sign in on a device you've used with this account before.";
  }
  const named = approvers.map((d) => d.label).filter((l): l is string => !!l);
  const where = named.length > 0 ? named.join(" or ") : "a device that already syncs";
  return `On ${where}, open Settings > Sync and choose Review.`;
}
