import { useEffect } from "react";
import { toast } from "sonner";
import { downloadUpdate, installDownloadedUpdate } from "@/lib/updater";
import { useAppStore } from "@/stores/appStore";
import {
  trackUpdateAvailable,
  trackUpdateInstallFailed,
  trackUpdateInstallStarted,
} from "@/lib/analytics";

const CHECK_INTERVAL_MS = 4 * 60 * 60 * 1000; // 4 hours

type StoreState = ReturnType<typeof useAppStore.getState>;

async function doCheck() {
  try {
    const update = await downloadUpdate();
    if (update) {
      trackUpdateAvailable({ version: update.version });
      useAppStore.getState().setUpdateAvailable(update);
      useAppStore.setState({ updateReady: true });
    }
  } catch {
    // Silently ignore — offline, rate-limited, no published release, etc.
    // The next check tries again.
  }
}

async function install() {
  const { updateAvailable } = useAppStore.getState();
  const version = updateAvailable?.version ?? "";
  trackUpdateInstallStarted({ version });
  try {
    await installDownloadedUpdate();
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e);
    trackUpdateInstallFailed({ version, error: msg });
    useAppStore.setState({ updateAfterRecording: false });
    toast.error("Update failed: " + msg.slice(0, 100));
  }
}

/** What pressing the update pill does: restart into the downloaded update
 *  now, or, while a recording runs or saves, queue it for when it has
 *  finished saving; pressed again, the queue is cancelled. Restarting can't
 *  be held back by the quit guard, so this is what keeps an update from
 *  cutting a recording. */
export function pressUpdatePill() {
  const { activeSessionId, updateAfterRecording } = useAppStore.getState();
  if (updateAfterRecording) {
    useAppStore.setState({ updateAfterRecording: false });
  } else if (activeSessionId) {
    useAppStore.setState({ updateAfterRecording: true });
  } else {
    void install();
  }
}

/** The words on the update pill, or null when there is no pill. */
export function updatePillLabel(s: StoreState): string | null {
  if (!s.updateReady || !s.updateAvailable) return null;
  if (s.updateAvailable.version === s.updateDismissedVersion) return null;
  if (s.updateAfterRecording) return "Restarts after this recording · Cancel";
  if (s.activeSessionId) return "Restart after this recording";
  return "Update ready · Restart";
}

/** Checks for an update on launch and every few hours, downloads it in the
 *  background, and installs a queued update once the recording is saved.
 *  Mounted in MainApp. */
export function useUpdateCheck() {
  useEffect(() => {
    const timer = setTimeout(doCheck, 5000);
    const interval = setInterval(doCheck, CHECK_INTERVAL_MS);
    const unsubscribe = useAppStore.subscribe((s, prev) => {
      const sessionEnded = prev.activeSessionId !== null && s.activeSessionId === null;
      if (sessionEnded && s.updateAfterRecording) void install();
    });

    return () => {
      clearTimeout(timer);
      clearInterval(interval);
      unsubscribe();
    };
  }, []);
}
