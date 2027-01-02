import { useCallback, useEffect, useRef, useState } from "react";
import { Loader2, RefreshCw } from "lucide-react";
import { toast } from "sonner";
import { useAppStore } from "@/stores/appStore";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { SettingRow, SettingsSection } from "@/components/settings/SettingRow";
import {
  deriveAudioBackup,
  missingAudioLabel,
  formatBytes,
  isCommandNotFound,
  isSelfPending,
  passwordChange,
  syncCommands,
  type AudioCacheStats,
  type DeviceRosterEntry,
  type SyncStatus,
} from "@/lib/sync";
import { RawDetails } from "@/components/Notice";
import { deriveSyncHealth } from "@/lib/syncDisplay";
import { describeSyncError } from "@/lib/syncErrors";
import { ActionError, ConfirmAction, InlineError } from "./ConfirmAction";
import { RecoveryCodeNoticeCard, RecoveryCodeRow } from "./RecoveryCode";
import { SelfHostingLink } from "./SelfHostingLink";
import { SignInAgain } from "./sign-in-again";
import { SETUP_QUESTION, SetupChoices } from "./SetupChoices";
import { AddedDevices, SyncDevices } from "./SyncDevices";
import { SyncSetupWizard, type WizardStart } from "./SyncSetupWizard";
import { SyncStatusCard, type SyncStage } from "./SyncStatusCard";
import { errorText, focusSyncHeading, hostOf } from "./sync-page";
import { useAttempt } from "./useAttempt";
import { useKnownDevices, type KnownDevices } from "./useKnownDevices";
import { useRecoveryCode } from "./useRecoveryCode";

/** Idle refresh cadence for the page — the status poll and the downloaded-audio row
 *  share it so the whole page moves on one clock. */
const IDLE_POLL_MS = 5000;

/**
 * Settings → Sync. Signed out, it asks whether the person already uses YapStack on another
 * device and opens the {@link SyncSetupWizard} on that path. Signed in, it answers in order:
 * is sync working ({@link SyncStatusCard}), which devices are on it ({@link SyncDevices}),
 * and what can be done here (recordings, account, turning off). The order never changes with
 * the state, so a problem doesn't move the controls.
 */
export function SyncTab() {
  const syncStatus = useAppStore((s) => s.syncStatus);
  const relayConn = useAppStore((s) => s.relayConn);
  const savedEmail = useAppStore((s) => s.syncConfig.email);
  const setSyncConfig = useAppStore((s) => s.setSyncConfig);
  const setSyncStatus = useAppStore((s) => s.setSyncStatus);
  const refreshSyncStatus = useAppStore((s) => s.refreshSyncStatus);
  const resetProbe = useAppStore((s) => s.resetProbe);
  const settingsRequest = useAppStore((s) => s.settingsRequest);
  const setSettingsRequest = useAppStore((s) => s.setSettingsRequest);

  const [wizard, setWizard] = useState<{ open: boolean; start: WizardStart }>({
    open: false,
    start: "auto",
  });
  const wizardOpener = useRef<Element | null>(null);
  const openWizard = (start: WizardStart) => {
    wizardOpener.current = document.activeElement;
    setWizard({ open: true, start });
  };
  const focusAfterWizard = () => {
    const opener = wizardOpener.current;
    // What opened it is often gone, replaced by the state setup led to. On a Mac, clicking a
    // button doesn't focus it, so what had focus may be something else.
    if (opener instanceof HTMLButtonElement && opener.isConnected) {
      opener.focus();
    } else {
      focusSyncHeading();
    }
  };

  useEffect(() => {
    void refreshSyncStatus();
  }, [refreshSyncStatus]);

  // A `"sync-setup"` deep link opens the wizard once this tab is mounted, then clears itself.
  useEffect(() => {
    if (settingsRequest === "sync-setup") {
      setSettingsRequest(null);
      openWizard("auto");
    }
  }, [settingsRequest, setSettingsRequest]);

  const signedIn = !!syncStatus?.email;
  const syncEnabled = !!syncStatus?.syncEnabled;
  const phase = syncStatus?.phase ?? "disconnected";

  // Poll while the page is open so progress feels live: faster during an active
  // push; a gentle idle cadence keeps "synced Nm ago" fresh and catches the
  // transition INTO syncing. Only runs while this tab is mounted.
  useEffect(() => {
    if (!signedIn) return;
    const active = phase === "syncing" || phase === "catching_up";
    const id = window.setInterval(
      () => void refreshSyncStatus(),
      active ? 1500 : IDLE_POLL_MS,
    );
    return () => window.clearInterval(id);
  }, [signedIn, phase, refreshSyncStatus]);

  const devices = useKnownDevices(syncStatus);
  const approved = !devices.removed && !devices.declined && !isSelfPending(devices);
  const recovery = useRecoveryCode(
    signedIn && approved ? `${syncStatus.serverUrl} ${syncStatus.email}` : null,
    phase === "auth_expired" || phase === "unreachable" ? phase : "ok",
    syncStatus?.lastSuccess ?? null,
  );

  // A paired computer that hasn't answered the question yet (CRYPTO_SPEC §15.4 step 14).
  const [pairedWaiting, setPairedWaiting] = useState(false);
  useEffect(() => {
    if (signedIn || wizard.open) return;
    let live = true;
    syncCommands
      .pairedQuestion()
      .then((q) => live && setPairedWaiting(!!q))
      .catch(() => {}); // not known, so what the page says stays
    return () => {
      live = false;
    };
  }, [signedIn, wizard.open]);

  const removeDevice = async (device: DeviceRosterEntry, password: string) => {
    setSyncStatus(await syncCommands.removeDevice(device.fingerprint, password));
  };
  const dismissAdded = async (fingerprint: string) => {
    await syncCommands.dismissAddedDevice(fingerprint);
    await refreshSyncStatus();
  };
  const turnOff = async () => {
    setSyncStatus(await syncCommands.disable());
    setSyncConfig({ syncEnabled: false });
  };
  const signOut = async () => {
    await syncCommands.signOut();
    setSyncStatus(null);
    setSyncConfig({ email: null, syncEnabled: false });
    resetProbe();
  };

  // A build compiled WITHOUT the `sync` cargo feature registers none of the `sync_*`
  // commands, so the mount status call rejects with Tauri's exact "Command sync_status
  // not found" (parked in `lastError`). Say so instead of rendering dead controls.
  if (
    syncStatus?.phase === "error" &&
    isCommandNotFound(syncStatus.lastError, "sync_status")
  ) {
    return (
      <SettingsSection>
        <SettingRow
          id="sync"
          label="Sync"
          aside={
            <Badge variant="outline" className="ml-1 text-2xs">
              Not in this build
            </Badge>
          }
          description={
            <>
              This build doesn't include sync. Official releases do. To build it
              yourself, compile with{" "}
              <code className="rounded bg-muted px-1 py-0.5 font-mono">--features sync</code>{" "}
              and point it at your own Relay: see{" "}
              <span className="font-medium text-foreground">docs/self-hosting.md</span>.
            </>
          }
        />
      </SettingsSection>
    );
  }

  const wizardEl = (
    // Keyed so it keeps its place when sync turning on or off swaps the page around it.
    <SignInAgain.Provider key="sync-setup" value={null}>
      <SyncSetupWizard
        open={wizard.open}
        start={wizard.start}
        onOpenChange={(open) => setWizard((w) => ({ ...w, open }))}
        onClosed={focusAfterWizard}
      />
    </SignInAgain.Provider>
  );

  // Signed in on an earlier launch, and the first status hasn't arrived.
  const checking = !syncStatus && savedEmail != null;

  if (!signedIn && !checking) {
    return (
      <>
        {syncStatus?.lastError && (
          <StatusCheckFailed reason={syncStatus.lastError} onRetry={refreshSyncStatus} />
        )}
        {pairedWaiting && (
          <SettingsSection>
            <SettingRow
              label="Finish adding this computer"
              description="It was paired with your other computer and waits for your answer. Nothing syncs until then."
              control={
                <Button size="compact" onClick={() => openWizard("pair")}>
                  Continue
                </Button>
              }
            />
          </SettingsSection>
        )}
        <SettingsSection
          id="sync"
          title={
            <span tabIndex={-1} data-sync-heading="" className="outline-none">
              {SETUP_QUESTION}
            </span>
          }
          description="Sync keeps your notes and recordings the same on all of them."
          footer={<SelfHostingLink />}
        >
          <SetupChoices onChoose={openWizard} />
        </SettingsSection>
        {wizardEl}
      </>
    );
  }

  const stage = stageOf(syncStatus, devices);
  const health = deriveSyncHealth({ conn: relayConn, status: syncStatus, signedIn, syncEnabled });
  // Only an approved device may approve or remove others.
  const onRemoveDevice = approved ? removeDevice : undefined;
  // Signing out can delete keys that are nowhere else.
  const keysAtRisk = syncStatus?.keyStop
    ? "Your notes stay here, but this may delete keys your Relay no longer has. Changes that need them couldn't be read again."
    : null;
  const signOutButton = (
    <SignOut
      label="Sign out"
      title="Sign out of sync on this device?"
      description={
        keysAtRisk ??
        (onRemoveDevice
          ? "Your notes stay here, and signing back in won't need a new approval."
          : "Your notes stay here.")
      }
      onSignOut={signOut}
    />
  );

  const signInAgain = () => openWizard("sign-in");
  return (
    <SignInAgain.Provider value={signInAgain}>
      <SyncStatusCard
        stage={stage}
        status={syncStatus}
        health={health}
        devices={devices}
        signOut={signOutButton}
        onOpenWizard={openWizard}
        onRemoveDevice={onRemoveDevice}
      />

      {syncStatus && (
        <AddedDevices status={syncStatus} onDismiss={dismissAdded} onRemove={onRemoveDevice} />
      )}

      {syncStatus && approved && (
        <RecoveryCodeNoticeCard recovery={recovery} stopped={!!syncStatus.keyStop} />
      )}

      {syncStatus && (
        <SyncDevices
          roster={devices.roster}
          status={syncStatus}
          emptyText={
            phase === "auth_expired"
              ? "Sign in again to see your devices."
              : "Your devices show here once they can be checked."
          }
          onRemove={onRemoveDevice}
        />
      )}

      {syncStatus && syncEnabled && <RecordingsSection status={syncStatus} />}

      {syncStatus && (
        <SettingsSection title="Account">
          <SettingRow
            label="Email"
            description={<span className="break-words">{syncStatus.email}</span>}
            control={approved && <ChangePasswordDialog stopped={!!syncStatus.keyStop} />}
          />
          {approved && <RecoveryCodeRow recovery={recovery} />}
          <SettingRow
            label="Relay"
            description={<span className="break-words">{hostOf(syncStatus.serverUrl)}</span>}
            control={
              <SignOut
                label="Change"
                accessibleLabel="Change Relay"
                confirmLabel="Sign out"
                title="Change Relay?"
                description={
                  keysAtRisk ??
                  "You'll be signed out here, and your notes stay. Then set up sync with the new Relay."
                }
                onSignOut={signOut}
              />
            }
          />
        </SettingsSection>
      )}

      {syncStatus && (
        <SettingsSection title="This device">
          {syncEnabled && (
            <SettingRow
              label="Turn off sync"
              description="You stay signed in."
              control={
                <ConfirmAction
                  trigger={
                    <Button size="compact" variant="secondary">
                      Turn off
                    </Button>
                  }
                  title="Turn off sync on this device?"
                  description="Changes made here wait until you turn it back on. Nothing is deleted."
                  confirmLabel="Turn off sync"
                  failure="Couldn't turn off sync"
                  onConfirm={turnOff}
                />
              }
            />
          )}
          <SettingRow label="Sign out of sync" control={signOutButton} />
        </SettingsSection>
      )}

      {wizardEl}
    </SignInAgain.Provider>
  );
}

function stageOf(status: SyncStatus | null, devices: KnownDevices): SyncStage {
  if (!status) return "checking";
  if (devices.removed) return "removed";
  if (devices.declined) return "declined";
  if (status.syncEnabled) return "on";
  if (status.phase === "auth_expired") return "expired";
  if (isSelfPending(devices)) return "waiting";
  // Off is this device's own setting, so it's known even while the Relay can't be read.
  return "paused";
}

/** The saved sign-in couldn't be read, so "signed out" below may be wrong. */
function StatusCheckFailed({ reason, onRetry }: { reason: string; onRetry: () => Promise<void> }) {
  const retry = useAttempt(async () => {
    await syncCommands.tryStorageAgain();
    await onRetry();
  });
  return (
    <SettingsSection id="sync">
      <div role="alert">
        <SettingRow
          label="Can't check sync"
          description={describeSyncError(reason).reason}
          control={<RetryButton busy={retry.busy} onClick={retry.run} />}
        >
          <RawDetails details={reason} />
        </SettingRow>
      </div>
    </SettingsSection>
  );
}

function SignOut({
  label,
  accessibleLabel,
  confirmLabel = label,
  title,
  description,
  onSignOut,
}: {
  label: string;
  accessibleLabel?: string;
  confirmLabel?: string;
  title: string;
  description: string;
  onSignOut: () => Promise<void>;
}) {
  return (
    <ConfirmAction
      trigger={
        <Button size="compact" variant="secondary" aria-label={accessibleLabel}>
          {label}
        </Button>
      }
      title={title}
      description={description}
      confirmLabel={confirmLabel}
      failure="Couldn't sign out"
      onConfirm={onSignOut}
    />
  );
}

function RetryButton({ busy, onClick }: { busy: boolean; onClick: () => void }) {
  return (
    <Button size="compact" variant="secondary" onClick={onClick} disabled={busy}>
      {busy ? (
        <Loader2 className="animate-spin motion-reduce:animate-none" aria-hidden />
      ) : (
        <RefreshCw aria-hidden />
      )}
      Try again
    </Button>
  );
}

// --- Recordings --------------------------------------------------------------------

/** Recordings going to the Relay and ones kept from other devices. Absent while there is
 *  neither. */
function RecordingsSection({ status }: { status: SyncStatus }) {
  const refreshSyncStatus = useAppStore((s) => s.refreshSyncStatus);
  const { stats, clear } = useDownloadedAudio();
  const retry = useAttempt(async () => {
    await syncCommands.retryFailedAudioUploads();
    await refreshSyncStatus();
  });

  // Once the upload row has said anything this visit it rests rather than unmounting, so
  // the rows below don't jump while they're being read.
  const audio = deriveAudioBackup(status);
  const reported = useRef(false);
  const missing = missingAudioLabel(status);
  if (audio.state !== "hidden" || missing) reported.current = true;
  const showUploads = reported.current;
  const showDownloads = !!stats && stats.bytes > 0;
  if (!showUploads && !showDownloads) return null;

  return (
    <SettingsSection title="Recordings on this device">
      {showUploads && (
        <SettingRow
          className="view-enter"
          label="Audio backup"
          description={
            <>
              {(audio.state !== "hidden" || !missing) && (
                <p className={audio.state === "failed" ? "text-destructive" : undefined}>
                  {audio.state === "hidden" ? "Nothing waiting" : audio.label}
                </p>
              )}
              {missing && (
                <p>
                  <span className="text-foreground">{missing}</span>
                  {". It isn't on this device or your Relay."}
                </p>
              )}
            </>
          }
          control={
            audio.state === "failed" && <RetryButton busy={retry.busy} onClick={retry.run} />
          }
        >
          {retry.reason && <InlineError reason={retry.reason} />}
        </SettingRow>
      )}
      {showDownloads && (
        <SettingRow
          className="view-enter"
          label="Downloaded audio"
          description={`${formatBytes(stats.bytes)} from your other devices, kept for playback until you clear it.`}
          control={
            <ConfirmAction
              trigger={
                <Button size="compact" variant="secondary" aria-label="Clear downloaded audio">
                  Clear
                </Button>
              }
              title="Clear downloaded audio?"
              description={`Frees ${formatBytes(stats.bytes)}. You can download it again anytime.`}
              confirmLabel="Clear"
              failure="Couldn't clear it"
              onConfirm={clear}
            />
          }
        />
      )}
    </SettingsSection>
  );
}

/** Audio pulled from other devices, which is kept until it's cleared. Clearing is safe
 *  against downloads in flight: the Rust command skips them. */
function useDownloadedAudio() {
  const [stats, setStats] = useState<AudioCacheStats | null>(null);
  const refresh = useCallback(async () => {
    try {
      const s = await syncCommands.audioCacheStats();
      setStats(s && typeof s.bytes === "number" ? s : null);
    } catch {
      setStats(null); // command unavailable → no row
    }
  }, []);
  useEffect(() => {
    void refresh();
    // The cache grows while the page is open (auto-fetch runs from any view).
    const id = window.setInterval(() => void refresh(), IDLE_POLL_MS);
    return () => window.clearInterval(id);
  }, [refresh]);

  const clear = async () => {
    const remaining = await syncCommands.audioCacheClear();
    setStats(remaining);
    if (remaining.bytes > 0) {
      toast.info(`${formatBytes(remaining.bytes)} is still downloading and was kept`);
    }
  };
  return { stats, clear };
}

// --- Account -----------------------------------------------------------------------

/**
 * Change the account password from the Account row (CRYPTO_SPEC §4.3 / A9, SYNC_SPEC
 * §5.6). Asks for the current password (re-authentication) and the new one twice. The
 * encryption key and this device's sign-in are unchanged; every other device is signed
 * out by the relay and asks for the new password (its local data is untouched).
 */
function ChangePasswordDialog({ stopped }: { stopped: boolean }) {
  const [open, setOpen] = useState(false);
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const [next2, setNext2] = useState("");
  // One change at a time, also when this was left and opened again meanwhile.
  const [running] = useState(passwordChange);
  const [busy, setBusy] = useState(running !== null);
  useEffect(() => void running?.then(() => setBusy(false)), [running]);
  const [error, setError] = useState<string | null>(null);
  // Without a connection a change can take minutes, so the dialog can be closed meanwhile.
  const closed = useRef(true);
  useEffect(
    () => () => {
      closed.current = true;
    },
    [],
  );
  const show = (o: boolean) => {
    closed.current = !o;
    setOpen(o);
    if (!o && !busy) reset();
  };
  const valid = current.length > 0 && next.length >= 8 && next === next2;
  const reset = () => {
    setCurrent("");
    setNext("");
    setNext2("");
    setError(null);
  };
  const submit = async () => {
    setBusy(true);
    setError(null);
    try {
      await syncCommands.changePassword(current, next);
      toast.success("Password changed.");
      closed.current = true;
      setOpen(false);
      reset();
    } catch (e) {
      if (closed.current) {
        reset();
        toast.error("Couldn't change your password", {
          description: describeSyncError(errorText(e)).reason,
        });
      } else {
        setError(errorText(e));
      }
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog
      open={open}
      onOpenChange={show}
    >
      <DialogTrigger asChild>
        <Button size="compact" variant="secondary">
          Change password
        </Button>
      </DialogTrigger>
      <DialogContent className="sm:max-w-sm">
        <DialogHeader>
          <DialogTitle>Change password</DialogTitle>
          <DialogDescription>
            Your other devices will ask for the new password.
            {/* Not while signing out would delete keys. */}
            {!stopped && " Forgot the current one? Sign out and use your recovery code."}
          </DialogDescription>
        </DialogHeader>
        <div className="space-y-3">
          <div className="space-y-1.5">
            <Label htmlFor="pw-current" className="text-xs text-muted-foreground">
              Current password
            </Label>
            <Input
              id="pw-current"
              readOnly={busy}
              autoFocus
              type="password"
              autoComplete="current-password"
              value={current}
              onChange={(e) => setCurrent(e.target.value)}
            />
          </div>
          <div className="space-y-1.5">
            <Label htmlFor="pw-next" className="text-xs text-muted-foreground">
              New password
            </Label>
            <Input
              id="pw-next"
              readOnly={busy}
              type="password"
              autoComplete="new-password"
              value={next}
              onChange={(e) => setNext(e.target.value)}
            />
          </div>
          <div className="space-y-1.5">
            <Label htmlFor="pw-next-2" className="text-xs text-muted-foreground">
              Confirm new password
            </Label>
            <Input
              id="pw-next-2"
              readOnly={busy}
              type="password"
              autoComplete="new-password"
              value={next2}
              onChange={(e) => setNext2(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && valid && !busy && void submit()}
            />
            {next && next.length < 8 && (
              <p className="text-2xs text-muted-foreground">At least 8 characters.</p>
            )}
            {next2 && next !== next2 && (
              <p className="text-2xs text-destructive">Passwords don't match.</p>
            )}
          </div>
          <ActionError title="Couldn't change your password" reason={error} />
        </div>
        <DialogFooter>
          <Button variant="outline" size="sm" onClick={() => show(false)}>
            {busy ? "Close" : "Cancel"}
          </Button>
          <Button size="sm" disabled={!valid || busy} onClick={() => void submit()}>
            {busy && <Loader2 className="animate-spin motion-reduce:animate-none" aria-hidden />}
            Change password
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
