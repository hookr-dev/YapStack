import { openUrl } from "@tauri-apps/plugin-opener";
import { VolumeOff } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useAppStore } from "@/stores/appStore";
import {
  includesSystemAudio,
  SCREEN_CAPTURE_SETTINGS_URL,
} from "@/lib/screen-capture-permission";

/** Shown on a live recording that runs mic-only because macOS Screen Recording is off. */
export function SystemAudioOffNotice() {
  const permission = useAppStore((s) => s.screenCapturePermission);
  const wantsSystemAudio = useAppStore((s) =>
    includesSystemAudio(s.settings.captureSource),
  );
  if (!wantsSystemAudio) return null;
  if (permission !== "Denied" && permission !== "Requested") return null;

  return (
    <div
      role="status"
      className="flex items-center gap-3 border-b bg-muted/40 px-4 py-1.5 text-xs text-muted-foreground"
    >
      <VolumeOff className="size-3.5 shrink-0" aria-hidden />
      <p className="min-w-0 flex-1">
        {permission === "Requested"
          ? "System audio is off until YapStack restarts. If you allowed Screen Recording, quit and reopen YapStack to include the other side of calls."
          : "System audio is off. Allow YapStack in System Settings › Privacy › Screen Recording to include the other side of calls."}
      </p>
      <Button
        variant="outline"
        size="xs"
        className="shrink-0"
        onClick={() => void openUrl(SCREEN_CAPTURE_SETTINGS_URL)}
      >
        Open System Settings
      </Button>
    </div>
  );
}
