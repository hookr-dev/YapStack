import { useState, useEffect, type ReactNode } from "react";
import { useAppStore } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { Separator } from "@/components/ui/separator";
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
import { PlayCircle, RefreshCw, Download, Loader2 } from "lucide-react";
import { getVersion } from "@tauri-apps/api/app";
import { toast } from "sonner";
import { toastNotice } from "@/components/toast-notice";
import { checkForUpdate, downloadAndInstallUpdate } from "@/lib/updater";
import type { UpdateStatus } from "@/lib/updater";
import { trackUpdateInstallStarted, trackUpdateInstallFailed } from "@/lib/analytics";
import {
  ANALYTICS_DEFAULT,
  ANALYTICS_SUMMARY,
  LEAVES_AI,
  LEAVES_MODEL,
  LEAVES_SPEECH,
  LEAVES_SYNC,
  LEAVES_TITLE,
} from "./privacy-copy";

/// Settings › About: version and updates, the welcome, and what leaves this
/// computer.
export const UPDATE_CHECK_FAILED = "Couldn't check for updates.";
export const UPDATE_INSTALL_FAILED = "Couldn't install the update.";
export const UPDATE_FAILED_BODY = "This version of YapStack keeps working.";

export function AboutTab({ onOpenGeneral }: { onOpenGeneral: () => void }) {
  return (
    <div className="max-w-3xl space-y-5">
      <UpdatesRow />
      <Separator />
      <WelcomeRow />
      <Separator />
      <WhatLeaves onOpenGeneral={onOpenGeneral} />
      <p className="pt-6 text-center text-2xs text-muted-foreground">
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
    </div>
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
    <div className="space-y-2">
      <div className="flex items-center justify-between">
        <div className="space-y-0.5">
          <Label className="text-xs">YapStack</Label>
          <p className="text-2xs text-muted-foreground">
            {appVersion ? `Version ${appVersion}` : "Checking version..."}
          </p>
        </div>
        {!updateStatus?.available && (
          <Button
            size="sm"
            variant="outline"
            className="text-xs gap-1.5"
            disabled={checking}
            onClick={handleCheckForUpdate}
          >
            {checking ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <RefreshCw className="h-3.5 w-3.5" />
            )}
            Check for updates
          </Button>
        )}
      </div>
      {updateStatus?.available && (
        <div className="space-y-2">
          <p className="text-xs text-muted-foreground">
            Version {updateStatus.version} is available
          </p>
          {installing ? (
            <div className="space-y-1.5">
              <div className="flex items-center gap-2">
                <Loader2 className="h-3.5 w-3.5 animate-spin text-muted-foreground" />
                <span className="text-xs text-muted-foreground">Installing update...</span>
              </div>
              <Progress value={installProgress} className="h-1.5" />
            </div>
          ) : (
            <Button
              size="sm"
              variant="default"
              className="text-xs gap-1.5"
              onClick={handleInstallUpdate}
            >
              <Download className="h-3.5 w-3.5" />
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
  const updateSettings = useAppStore((s) => s.updateSettings);
  return (
    <div className="flex items-center justify-between">
      <div className="space-y-0.5">
        <Label className="text-xs">Welcome</Label>
        <p className="text-2xs text-muted-foreground">
          Walk through the setup guide again
        </p>
      </div>
      <Button
        size="sm"
        variant="outline"
        className="text-xs gap-1.5"
        onClick={() => {
          const { initial: _, ...rest } = useAppStore.getState().settings.onboarding?.completedFlows ?? {};
          updateSettings({ onboarding: { completedFlows: rest } });
          useAppStore.getState().navigateTo("note-list");
        }}
      >
        <PlayCircle className="h-3.5 w-3.5" />
        Show the welcome
      </Button>
    </div>
  );
}

function WhatLeaves({ onOpenGeneral }: { onOpenGeneral: () => void }) {
  const syncEnabled = useAppStore((s) => s.syncConfig.syncEnabled);
  const analyticsEnabled = useAppStore((s) => s.settings.analyticsEnabled);

  return (
    <section aria-labelledby="what-leaves-heading" className="space-y-3">
      <h3 id="what-leaves-heading" className="text-xs font-medium text-muted-foreground">
        {LEAVES_TITLE}
      </h3>
      <dl className="grid grid-cols-[8.5rem_1fr] gap-x-4 gap-y-3 text-xs">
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
    </section>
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
    <>
      <dt className="flex items-baseline gap-2 font-medium text-foreground">
        {term}
        {state && <span className="text-2xs font-normal text-muted-foreground">{state}</span>}
      </dt>
      <dd className="leading-relaxed text-muted-foreground">{children}</dd>
    </>
  );
}
