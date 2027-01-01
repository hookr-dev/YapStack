import { useState, type ReactNode } from "react";
import { AlertTriangle, Loader2, RefreshCw } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Progress } from "@/components/ui/progress";
import { SettingsSection } from "@/components/settings/SettingRow";
import { SyncGlyphIcon } from "@/components/SyncStatusGlyph";
import {
  formatBytes,
  formatDeviceLastSeen,
  formatLastSynced,
  isSelfPending,
  syncCommands,
  type DeviceRosterEntry,
  type RelayProbeError,
  type SyncStatus,
} from "@/lib/sync";
import { RawDetails } from "@/components/Notice";
import type { SyncDisplay } from "@/lib/syncDisplay";
import type { KeyStopKind } from "@/lib/types";
import { describeSyncError } from "@/lib/syncErrors";
import { useAppStore } from "@/stores/appStore";
import { cn } from "@/lib/utils";
import { InlineError } from "./ConfirmAction";
import { RemoveDevice } from "./SyncDevices";
import type { WizardStart } from "./SyncSetupWizard";
import { approvalInstruction, errorText, hostOf, platformName } from "./sync-page";
import { useAttempt } from "./useAttempt";
import type { KnownDevices } from "./useKnownDevices";

/// Where this signed-in device stands, before how well sync is doing.
export type SyncStage =
  | "checking"
  | "removed"
  | "declined"
  | "expired"
  | "waiting"
  | "paused"
  | "on";

interface Line {
  title: string;
  detail?: ReactNode;
  /** The error as it was reported, to be put in plain words. */
  reason?: string | null;
  actions?: ReactNode;
}

/// The top of the page: one line that says where sync stands, with the action
/// it needs, and a row for each other problem that stands beside it.
export function SyncStatusCard({
  stage,
  status,
  health,
  devices,
  signOut,
  onOpenWizard,
  onRemoveDevice,
}: {
  stage: SyncStage;
  status: SyncStatus | null;
  health: SyncDisplay;
  devices: KnownDevices;
  signOut: ReactNode;
  onOpenWizard: (start: WizardStart) => void;
  onRemoveDevice?: (device: DeviceRosterEntry, password: string) => Promise<void>;
}) {
  const relayConn = useAppStore((s) => s.relayConn);
  const refreshSyncStatus = useAppStore((s) => s.refreshSyncStatus);
  const resetProbe = useAppStore((s) => s.resetProbe);
  const savedServerUrl = useAppStore((s) => s.syncConfig.serverUrl);
  const serverUrl = status?.serverUrl || savedServerUrl;
  const [probeReason, setProbeReason] = useState<string | null>(null);

  const retry = useAttempt(async () => {
    setProbeReason(null);
    if (health.state === "unreachable") {
      try {
        await syncCommands.probe(serverUrl);
        resetProbe();
      } catch (e) {
        setProbeReason((e as Partial<RelayProbeError>)?.raw ?? errorText(e));
      }
    }
    await syncCommands.tryStorageAgain();
    await refreshSyncStatus();
  });

  const tryAgain = (
    <Button size="compact" variant="secondary" disabled={retry.busy} onClick={retry.run}>
      {retry.busy ? <Spinner /> : <RefreshCw aria-hidden />}
      Try again
    </Button>
  );
  const signInAgain = (variant: "default" | "secondary") => (
    <Button size="compact" variant={variant} onClick={() => onOpenWizard("sign-in")}>
      Sign in
    </Button>
  );

  const stopActions = (action: "sign-in" | "update" | null) => {
    const signIn = action === "sign-in" || status?.phase === "auth_expired";
    if (!action && !signIn) return null;
    return (
      <>
        {action === "update" && <CheckForUpdates variant="default" />}
        {signIn && (
          <Button
            size="compact"
            variant={action === "update" ? "secondary" : "default"}
            onClick={() => onOpenWizard("sign-in")}
          >
            Sign in again
          </Button>
        )}
      </>
    );
  };
  const keyStop = status?.keyStop;
  const stoppedLine = (stop: NonNullable<typeof keyStop>): Line => ({
    title: "Sync stopped on this computer",
    detail: stop.message,
    actions: stopActions(KEY_STOP_ACTION[stop.kind]),
  });
  // Turning on sync can't help either.
  const stoppedWhileOff = !!keyStop && (stage === "expired" || stage === "paused");

  const stageLine = (): Line | null => {
    if (stoppedWhileOff) return stoppedLine(keyStop);
    switch (stage) {
      case "checking":
        return {
          title: "Checking sync",
          detail: serverUrl ? `Asking ${hostOf(serverUrl)}.` : undefined,
        };
      case "removed":
        return {
          title: "This device was removed",
          detail:
            "Another device removed it from your account. To use sync here again, sign out, then sign in and approve it from another device.",
          actions: signOut,
        };
      case "declined":
        return {
          title: "Your request was declined on another device",
          detail: "Asking again needs your password.",
          actions: (
            <>
              <Button size="compact" onClick={() => onOpenWizard("sign-in")}>
                Ask again
              </Button>
              {signOut}
            </>
          ),
        };
      case "waiting":
        return {
          title: "Waiting for approval",
          detail: approvalInstruction(devices),
          actions: (
            <Button size="compact" onClick={() => onOpenWizard("auto")}>
              Show codes
            </Button>
          ),
        };
      case "expired":
        return {
          title: "Your sign-in expired",
          detail: isSelfPending(devices)
            ? "Sign in again to finish adding this device."
            : "Sync is off. Sign in again before turning it on.",
          actions: signInAgain("default"),
        };
      case "paused":
        return {
          title: "Sync is off",
          detail: "Changes made here wait until you turn it on.",
          actions: (
            <Button size="compact" onClick={() => onOpenWizard("auto")}>
              Turn on sync
            </Button>
          ),
        };
      case "on":
        return null;
    }
  };

  // Title and detail already say that it can't be reached; the reason is for anything beyond
  // that.
  const unreachable =
    probeReason ?? status?.lastError ?? ("raw" in relayConn ? relayConn.raw : null);

  const healthLine = (): Line => {
    const pending = status?.pendingEntries ?? 0;
    if (health.state === "stopped" && keyStop) return stoppedLine(keyStop);
    switch (health.state) {
      case "unreachable":
        return {
          title: "Can't reach your Relay",
          detail: `Changes made here wait until ${hostOf(serverUrl)} answers.`,
          reason: unreachable,
          actions: tryAgain,
        };
      case "auth-expired":
        return {
          title: "Your sign-in expired",
          detail: "Sign in again to keep syncing.",
          actions: signInAgain("default"),
        };
      case "update-needed":
        return {
          title: "Update YapStack to keep syncing",
          detail: "Your account has changes this version can't apply.",
          actions: <CheckForUpdates variant="default" />,
        };
      case "error":
        return { title: "Sync has a problem", reason: status?.lastError, actions: tryAgain };
      case "syncing":
        return { title: "Syncing", detail: leftToSend(pending, status?.pendingBytes ?? 0) };
      case "catching-up": {
        const behind = status?.pullBehind ?? 0;
        return {
          title: "Getting changes from your other devices",
          detail: behind > 0 ? `${behind} ${behind === 1 ? "change" : "changes"} to go` : undefined,
        };
      }
      case "backing-up":
        return { title: "Backing up recordings" };
      case "pending":
        return { title: `${pending} ${pending === 1 ? "change" : "changes"} waiting to be sent` };
      case "starting":
        return { title: "Starting sync", detail: "Checking for changes." };
      default:
        return {
          title: "Up to date",
          detail: status?.lastSuccess ? `Synced ${formatLastSynced(status.lastSuccess)}` : undefined,
        };
    }
  };

  const stopped = stage !== "on";
  const line = stageLine() ?? healthLine();
  const unreadable = status?.cryptoQuarantined ?? 0;
  // Sync off, and the Relay's device list couldn't be read. That doesn't change what the line
  // above says, so it gets its own.
  const checkError =
    (stage === "paused" || stage === "waiting") && status?.lastError ? status.lastError : null;
  const unreadableLeads = !stopped && health.state === "quarantined";
  const tooBig = status?.tooBigToSync ?? [];
  const tooBigLeads = !stopped && health.state === "too-big";

  return (
    <SettingsSection id="sync">
      {unreadableLeads ? (
        <UnreadableChanges count={unreadable} syncing heading />
      ) : tooBigLeads ? (
        <TooBigToSync names={tooBig} heading />
      ) : (
        <StatusRow
          heading
          icon={
            <SyncGlyphIcon
              icon={stoppedWhileOff ? "cloud-alert" : stopped ? STAGE_ICON[stage] : health.icon}
              tone={stopped ? "attention" : health.tone}
              motion={stage === "checking" || (!stopped && health.motion)}
              className="size-5"
            />
          }
          {...line}
        >
          {!stopped && health.state === "syncing" && <SendProgress status={status} />}
        </StatusRow>
      )}

      {stage === "on" && health.state === "update-needed" && status?.lastError && (
        <StatusRow alert icon={<ProblemIcon destructive />} title="Sync has a problem" reason={status.lastError} actions={tryAgain} />
      )}
      {checkError && (
        <StatusRow
          icon={<ProblemIcon />}
          title={
            stage === "waiting" ? "Couldn't check for the approval" : "Couldn't check your devices"
          }
          reason={checkError}
          actions={
            describeSyncError(checkError).kind === "auth" ? signInAgain("secondary") : tryAgain
          }
        />
      )}
      {!unreadableLeads && unreadable > 0 && (
        <UnreadableChanges count={unreadable} syncing={stage === "on"} />
      )}
      {!tooBigLeads && tooBig.length > 0 && <TooBigToSync names={tooBig} />}
      {status && stage !== "removed" && (
        <UpdateNotices
          status={status}
          leading={stage === "on" ? health.state : null}
          onRemoveDevice={onRemoveDevice}
        />
      )}
    </SettingsSection>
  );
}

/// What leads on from each stop. Where it's the Relay that is wrong, nothing here does.
const KEY_STOP_ACTION: Record<KeyStopKind, "sign-in" | "update" | null> = {
  notConfirmed: "sign-in",
  relayWentBack: "update",
  removedDeviceBack: "update",
  otherKey: "update",
  earlierKeysUnreadable: null,
  listDoesntFit: null,
};

const STAGE_ICON = {
  checking: "refresh",
  removed: "device-alert",
  declined: "device-alert",
  waiting: "device-alert",
  expired: "cloud-alert",
  paused: "cloud-off",
} as const;

function leftToSend(entries: number, bytes: number): string {
  const count = `${entries} ${entries === 1 ? "change" : "changes"} left to send`;
  return bytes >= 1024 * 1024 ? `${count} · ${formatBytes(bytes)}` : count;
}

function Spinner() {
  return <Loader2 className="animate-spin motion-reduce:animate-none" aria-hidden />;
}

function ProblemIcon({ destructive }: { destructive?: boolean }) {
  return (
    <AlertTriangle
      className={cn("size-5 shrink-0", destructive ? "text-destructive" : "text-foreground")}
      aria-hidden
    />
  );
}

/// An icon, what's going on, and what to do about it. The `heading` row is the
/// page's one status line: changes to its title are announced, and it takes
/// focus when the control that had it is gone.
function StatusRow({
  icon,
  title,
  detail,
  reason,
  actions,
  heading,
  alert,
  children,
}: Line & { icon: ReactNode; heading?: boolean; alert?: boolean; children?: ReactNode }) {
  const error = reason ? describeSyncError(reason) : null;
  return (
    <div
      role={alert ? "alert" : undefined}
      className="flex flex-wrap items-start gap-x-6 gap-y-2 py-3"
    >
      <div className="flex min-w-0 flex-1 basis-72 gap-3">
        {icon}
        <div className="min-w-0 flex-1">
          <div role={heading ? "status" : undefined}>
            <h3
              className="font-medium text-pretty outline-none"
              {...(heading && { tabIndex: -1, "data-sync-heading": "" })}
            >
              {title}
            </h3>
          </div>
          {detail && (
            <p className="mt-0.5 max-w-[60ch] text-xs/4 text-pretty break-words text-muted-foreground">
              {detail}
            </p>
          )}
          {error && (
            <div className="mt-0.5 max-w-[60ch] space-y-1 text-xs/4 text-muted-foreground">
              {error.kind !== "unreachable" || !detail ? (
                <p className="text-pretty break-words">{error.reason}</p>
              ) : null}
              {error.details && <RawDetails details={error.details} />}
            </div>
          )}
          {children}
        </div>
      </div>
      {actions && <div className="flex min-h-6 flex-none items-center gap-2 max-sm:pl-8">{actions}</div>}
    </div>
  );
}

/// How much of a large upload is done, held under 100% while any is left.
function SendProgress({ status }: { status: SyncStatus | null }) {
  if (!status) return null;
  const total = status.ackedThisSession + status.pendingEntries;
  if (status.pendingBytes <= 0 || total <= 0) return null;
  const percent = Math.min(99, Math.round((status.ackedThisSession / total) * 100));
  return (
    <Progress
      value={percent}
      aria-label="Changes sent"
      className="mt-2 h-1.5 [&>*]:motion-reduce:transition-none"
    />
  );
}

/// Changes from other devices that couldn't be decrypted here. It can't be
/// dismissed: the count can mean tampering.
function UnreadableChanges({
  count,
  syncing,
  heading,
}: {
  count: number;
  /** Off, they can't be tried again: that needs sync's keys in use. */
  syncing: boolean;
  heading?: boolean;
}) {
  const refreshSyncStatus = useAppStore((s) => s.refreshSyncStatus);
  const [stillUnreadable, setStillUnreadable] = useState(false);
  const retry = useAttempt(async () => {
    setStillUnreadable(false);
    const recovered = await syncCommands.retryCryptoQuarantine();
    setStillUnreadable(recovered === 0);
    await refreshSyncStatus();
  });
  const one = count === 1;
  return (
    <StatusRow
      heading={heading}
      alert={!heading}
      icon={<ProblemIcon destructive />}
      title={`${count} ${one ? "change" : "changes"} can't be read here`}
      detail={
        <>
          {one ? "It came from another device and is" : "They came from your other devices and are"}{" "}
          kept. A device's key may not have arrived yet or, rarely, something was tampered with on
          the way.{" "}
          {syncing
            ? "Try again once every device is approved."
            : "Turn on sync to try again."}
        </>
      }
      actions={
        syncing && (
          <Button size="compact" variant="secondary" disabled={retry.busy} onClick={retry.run}>
            {retry.busy ? <Spinner /> : <RefreshCw aria-hidden />}
            Try again
          </Button>
        )
      }
    >
      {retry.reason && <InlineError reason={retry.reason} />}
      {stillUnreadable && (
        <p role="alert" className="mt-1 text-xs/4 text-destructive">
          {one ? "It still can't be read." : "They still can't be read."}
        </p>
      )}
    </StatusRow>
  );
}

/// What is on this device only, because the Relay would turn it down.
function TooBigToSync({ names, heading }: { names: string[]; heading?: boolean }) {
  return (
    <StatusRow
      heading={heading}
      alert={!heading}
      icon={<ProblemIcon />}
      title="Too big to sync"
      detail="Over 5 MB, so the latest version is only on this device. Shorten it to sync it."
    >
      <ul className="mt-2 space-y-0.5 text-xs/4 break-words">
        {names.map((name, i) => (
          <li key={i}>{name}</li>
        ))}
      </ul>
    </StatusRow>
  );
}

/// Updates this device, another device or the Relay needs (ADR 0006 §5).
/// `leading` is what the status line already says, so it isn't said twice.
function UpdateNotices({
  status,
  leading,
  onRemoveDevice,
}: {
  status: SyncStatus;
  leading: SyncDisplay["state"] | null;
  onRemoveDevice?: (device: DeviceRosterEntry, password: string) => Promise<void>;
}) {
  const notice = status.capabilityNotice;
  const icon = <ProblemIcon />;
  return (
    <>
      {notice?.kind === "update-required" && leading !== "update-needed" && (
        <StatusRow
          alert
          icon={icon}
          title="Update YapStack to keep syncing"
          detail="Your account has changes this version can't apply."
          actions={<CheckForUpdates />}
        />
      )}
      {notice?.kind === "another-device-needs-update" && (
        <StatusRow
          alert
          icon={icon}
          title="Another device needs you to update YapStack"
          detail="It can't share some changes until this device runs a newer version."
          actions={<CheckForUpdates />}
        />
      )}
      {status.versionAdvisory &&
        notice?.kind !== "update-required" &&
        notice?.kind !== "another-device-needs-update" && (
          <StatusRow
            alert
            icon={icon}
            title="Your Relay asks for a newer YapStack"
            detail={`It needs version ${status.versionAdvisory.minClientVersion} or newer.`}
            actions={<CheckForUpdates />}
          />
        )}
      {notice?.kind === "relay-needs-update" && (
        <StatusRow
          alert
          icon={icon}
          title="Your Relay needs an update"
          detail="Changes made on this device are waiting until the Relay is updated. Changes from your other devices still arrive."
        />
      )}
      {notice?.kind === "waiting-for-devices" && (
        <StatusRow
          alert
          icon={icon}
          title="Waiting for other devices to update"
          detail="Some changes from here wait until every device used in the last 30 days runs a newer YapStack. Update these, or remove any you no longer use."
        >
          <ul className="mt-2 space-y-1.5 text-xs/4">
            {notice.blockers.map((blocker, i) => {
              const device = status.roster.find(
                (d) => blocker.fingerprint && d.fingerprint === blocker.fingerprint && !d.isSelf,
              );
              const facts = [platformName(blocker.platform), formatDeviceLastSeen(blocker.lastSeen)];
              return (
                <li key={blocker.fingerprint ?? i} className="flex items-center justify-between gap-3">
                  <span className="min-w-0 break-words text-muted-foreground">
                    <span className="text-foreground">{blocker.label ?? "Unnamed device"}</span>
                    {facts.filter(Boolean).map((fact) => ` · ${fact}`)}
                  </span>
                  {device && onRemoveDevice && (
                    <RemoveDevice device={device} onRemove={onRemoveDevice} />
                  )}
                </li>
              );
            })}
          </ul>
        </StatusRow>
      )}
      {(status.syncTableSetupFailures?.length ?? 0) > 0 && (
        <StatusRow
          alert
          icon={icon}
          title="Part of this device's sync setup didn't finish"
          detail="Some changes from your other devices are kept, but won't show until it does. Restart YapStack to try again."
        />
      )}
    </>
  );
}

function CheckForUpdates({ variant = "secondary" }: { variant?: "default" | "secondary" }) {
  const setSettingsRequest = useAppStore((s) => s.setSettingsRequest);
  return (
    <Button size="compact" variant={variant} onClick={() => setSettingsRequest("about")}>
      Check for updates
    </Button>
  );
}
