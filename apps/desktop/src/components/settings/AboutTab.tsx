import { useState, useEffect, type ReactNode } from "react";
import { useAppStore } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Progress } from "@/components/ui/progress";
import { Loader2 } from "lucide-react";
import { getVersion } from "@tauri-apps/api/app";
import { toast } from "sonner";
import { toastNotice } from "@/components/toast-notice";
import { checkForUpdate, downloadAndInstallUpdate } from "@/lib/updater";
import type { UpdateStatus } from "@/lib/updater";
import { trackUpdateInstallStarted, trackUpdateInstallFailed } from "@/lib/analytics";
import appMark from "@/assets/icon.svg";
import {
  ANALYTICS_DEFAULT,
  ANALYTICS_SUMMARY,
  LEAVES_AI,
  LEAVES_MODEL,
  LEAVES_SPEECH,
  LEAVES_SYNC,
  LEAVES_TITLE,
} from "./privacy-copy";
import { SettingRow, SettingsSection } from "./SettingRow";

export const UPDATE_CHECK_FAILED = "Couldn't check for updates.";
export const UPDATE_INSTALL_FAILED = "Couldn't install the update.";
export const UPDATE_FAILED_BODY = "This version of YapStack keeps working.";

/// Settings › About: version and updates, the welcome, and what leaves this
/// computer.
export function AboutTab({ onOpenGeneral }: { onOpenGeneral: () => void }) {
  return (
    <>
      <SettingsSection>
        <UpdatesRow />
        <WelcomeRow />
      </SettingsSection>
      <WhatLeaves onOpenGeneral={onOpenGeneral} />
      <p className="mt-8 px-1 text-xs/4 text-muted-foreground">
        ✨ by{" "}
        <a
          href="https://hookr.dev"
          target="_blank"
          rel="noopener noreferrer"
          className="transition-colors hover:text-foreground"
        >
          hookr.dev
        </a>
      </p>
    </>
  );
}

function UpdatesRow() {
  const isRecording = useAppStore((s) => s.liveTranscriptionActive);
  const storeUpdate = useAppStore((s) => s.updateAvailable);
  const [appVersion, setAppVersion] = useState("");
  const [checking, setChecking] = useState(false);
  const [updateStatus, setUpdateStatus] = useState<UpdateStatus | null>(
    storeUpdate ? { available: true, version: storeUpdate.version, body: storeUpdate.body } : null,
  );
  const [installing, setInstalling] = useState(false);
  const [installProgress, setInstallProgress] = useState(0);
  const [showRecordingWarning, setShowRecordingWarning] = useState(false);

  useEffect(() => {
    getVersion().then(setAppVersion).catch(() => {});
  }, []);

  useEffect(() => {
    if (storeUpdate && !updateStatus?.available) {
      setUpdateStatus({ available: true, version: storeUpdate.version, body: storeUpdate.body });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps -- intentionally omit updateStatus to avoid feedback loop
  }, [storeUpdate]);

  const handleCheckForUpdate = async () => {
    setChecking(true);
    setUpdateStatus(null);
    try {
      const status = await checkForUpdate();
      setUpdateStatus(status);
      if (status.available) {
        useAppStore.getState().setUpdateAvailable({
          version: status.version,
          body: status.body,
        });
      } else {
        toast.success("You're on the latest version");
      }
    } catch (e) {
      toastNotice(
        {
          tone: "error",
          title: UPDATE_CHECK_FAILED,
          body: UPDATE_FAILED_BODY,
          action: { label: "Try again", run: handleCheckForUpdate },
          details: e instanceof Error ? e.message : String(e),
        },
        { id: "update-check-failed" },
      );
    } finally {
      setChecking(false);
    }
  };

  const handleInstallUpdate = async () => {
    if (isRecording) {
      setShowRecordingWarning(true);
      return;
    }
    await doInstall();
  };

  const doInstall = async () => {
    if (!updateStatus?.available) return;
    setInstalling(true);
    setInstallProgress(0);
    trackUpdateInstallStarted({ version: updateStatus.version });
    try {
      await downloadAndInstallUpdate((progress) => {
        if (!progress.contentLength || progress.contentLength <= 0) return;
        const pct = Math.min(
          100,
          Math.round((progress.downloaded / progress.contentLength) * 100),
        );
        // Monotonic: a stale or repeated "Started" event must not pull the
        // bar backward. Same-value setState bails out, so this also avoids
        // re-renders for the many sub-1% chunk events.
        setInstallProgress((prev) => (pct > prev ? pct : prev));
      });
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      trackUpdateInstallFailed({ version: updateStatus.version, error: msg });
      toastNotice(
        {
          tone: "error",
          title: UPDATE_INSTALL_FAILED,
          body: UPDATE_FAILED_BODY,
          action: { label: "Try again", run: handleInstallUpdate },
          details: msg,
        },
        { id: "update-install-failed" },
      );
      setInstalling(false);
    }
  };

  return (
    <div data-setting-id="updates" className="py-3">
      <div className="flex items-center gap-3">
        <span className="flex size-9 flex-none items-center justify-center" aria-hidden>
          <span
            className="h-8 w-6.5 bg-foreground mask-contain mask-center mask-no-repeat"
            style={{ maskImage: `url("${appMark}")` }}
          />
        </span>
        <div className="min-w-0 flex-1">
          <div className="font-semibold">YapStack</div>
          <div className="text-xs/4 text-muted-foreground tabular-nums">
            {appVersion ? `Version ${appVersion}` : "Checking version..."}
          </div>
        </div>
        {!updateStatus?.available && (
          <Button
            size="compact"
            variant="secondary"
            disabled={checking}
            onClick={handleCheckForUpdate}
          >
            {checking && <Loader2 className="animate-spin" />}
            Check for updates
          </Button>
        )}
      </div>
      {updateStatus?.available && (
        <div className="mt-3 flex items-center gap-5 pl-12">
          <div className="min-w-0 flex-1">
            Version {updateStatus.version} is available
            {installing && (
              <div className="mt-1.5 space-y-1.5">
                <div className="flex items-center gap-1.5 text-xs/4 text-muted-foreground">
                  <Loader2 className="size-3 animate-spin" />
                  Installing update...
                </div>
                <Progress value={installProgress} className="h-1.5" />
              </div>
            )}
          </div>
          {!installing && (
            <Button size="compact" variant="default" onClick={handleInstallUpdate}>
              Install Update
            </Button>
          )}
        </div>
      )}

      <AlertDialog open={showRecordingWarning} onOpenChange={setShowRecordingWarning}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Recording in progress</AlertDialogTitle>
            <AlertDialogDescription>
              A recording session is currently active. Installing the update will
              restart the app and stop the recording. Do you want to continue?
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>Cancel</AlertDialogCancel>
            <AlertDialogAction
              onClick={() => {
                setShowRecordingWarning(false);
                doInstall();
              }}
            >
              Install Anyway
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}

function WelcomeRow() {
  const setWelcomeVisibility = useAppStore((s) => s.setWelcomeVisibility);
  return (
    <SettingRow
      id="welcome"
      label="Setup guide"
      description="Walk through the welcome again."
      control={
        <Button
          size="compact"
          variant="secondary"
          onClick={() => setWelcomeVisibility("open-at-start")}
        >
          Show the welcome
        </Button>
      }
    />
  );
}

function WhatLeaves({ onOpenGeneral }: { onOpenGeneral: () => void }) {
  const syncEnabled = useAppStore((s) => s.syncConfig.syncEnabled);
  const analyticsEnabled = useAppStore((s) => s.settings.analyticsEnabled);

  return (
    <SettingsSection id="what-leaves" title={LEAVES_TITLE}>
      <dl>
        <LeavesRow term="Speech recognition">{LEAVES_SPEECH}</LeavesRow>
        <LeavesRow term="Speech model">{LEAVES_MODEL}</LeavesRow>
        <LeavesRow term="AI">{LEAVES_AI}</LeavesRow>
        <LeavesRow term="Sync" state={syncEnabled ? "On" : "Off"}>
          {LEAVES_SYNC}
        </LeavesRow>
        <LeavesRow term="Analytics" state={analyticsEnabled ? "On" : "Off"}>
          {ANALYTICS_SUMMARY} {ANALYTICS_DEFAULT}{" "}
          <Button variant="inline" size="inline" onClick={onOpenGeneral}>
            Change in General
          </Button>
        </LeavesRow>
      </dl>
    </SettingsSection>
  );
}

function LeavesRow({
  term,
  state,
  children,
}: {
  term: string;
  state?: string;
  children: ReactNode;
}) {
  return (
    <div className="grid grid-cols-[140px_1fr_auto] gap-4 py-2">
      <dt>{term}</dt>
      <dd className="text-pretty text-muted-foreground">{children}</dd>
      <dd className="min-w-14 text-right text-muted-foreground">{state}</dd>
    </div>
  );
}
