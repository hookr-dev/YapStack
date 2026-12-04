import { openUrl } from "@tauri-apps/plugin-opener";
import { VolumeOff } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { useAppStore } from "@/stores/appStore";
import {
  includesSystemAudio,
  SCREEN_CAPTURE_SETTINGS_URL,
} from "@/lib/screen-capture-permission";

async function openScreenRecordingSettings() {
  try {
    await openUrl(SCREEN_CAPTURE_SETTINGS_URL);
  } catch (e) {
    console.error("Failed to open System Settings:", e);
    toast.error("Couldn't open System Settings");
  }
}

/** Shown on a live recording that runs mic-only because macOS Screen Recording is off. */
export function SystemAudioOffNotice() {
  const show = useAppStore(
    (s) =>
      s.screenCapturePermission === "Denied" &&
      includesSystemAudio(s.settings.captureSource),
  );
  if (!show) return null;

  return (
    <div
      role="status"
      className="flex items-center gap-3 border-b bg-muted/40 px-4 py-1.5 text-xs text-muted-foreground"
    >
      <VolumeOff className="size-3.5 shrink-0" aria-hidden />
      <p className="min-w-0 flex-1">
        System audio is off. Allow YapStack in System Settings › Privacy ›
        Screen Recording to include the other side of calls.
      </p>
      <Button
        variant="outline"
        size="xs"
        className="shrink-0"
        onClick={() => void openScreenRecordingSettings()}
      >
        Open System Settings
      </Button>
    </div>
  );
}
