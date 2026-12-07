import { relaunch } from "@tauri-apps/plugin-process";
import { Button } from "@/components/ui/button";
import type { PrivacyPane } from "@/lib/tauri";
import { openPrivacyPane } from "@/lib/os-permissions";
import { isWindows } from "@/lib/utils";
import {
  HELPER_STEP,
  HELPER_STEP_RELAUNCH,
  OPEN_SYSTEM_SETTINGS,
  OPEN_WINDOWS_SETTINGS,
  QUIT_AND_REOPEN,
} from "./welcome-copy";

/// The label of a link to the OS privacy settings.
export const OPEN_PRIVACY_SETTINGS = isWindows
  ? OPEN_WINDOWS_SETTINGS
  : OPEN_SYSTEM_SETTINGS;

/// Opens the OS privacy settings page for `pane`.
export function PrivacyPaneButton({ pane }: { pane: PrivacyPane }) {
  return (
    <Button size="xs" variant="outline" onClick={() => void openPrivacyPane(pane)}>
      {OPEN_PRIVACY_SETTINGS}
    </Button>
  );
}

/// A permission the OS has turned off: what to do, and a link to the exact
/// settings page. The window's focus re-check picks up the change.
export function PermissionHelper({
  pane,
  needsRelaunch = false,
}: {
  pane: PrivacyPane;
  needsRelaunch?: boolean;
}) {
  return (
    <div className="space-y-2">
      <p>{needsRelaunch ? HELPER_STEP_RELAUNCH : HELPER_STEP}</p>
      <div className="flex items-center gap-2">
        <PrivacyPaneButton pane={pane} />
        {needsRelaunch && (
          <Button size="xs" variant="ghost" onClick={() => void relaunch()}>
            {QUIT_AND_REOPEN}
          </Button>
        )}
      </div>
    </div>
  );
}
