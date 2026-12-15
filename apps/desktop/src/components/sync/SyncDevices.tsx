import { useEffect, useState, type ReactNode } from "react";
import { AlertTriangle, MonitorSmartphone, Plus } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Sheet, SheetContent, SheetHeader, SheetTitle, SheetTrigger } from "@/components/ui/sheet";
import { SettingRow, SettingsSection } from "@/components/settings/SettingRow";
import {
  syncCommands,
  formatDeviceLastSeen,
  formatFingerprint,
  isLoopbackUrl,
  type DeviceRosterEntry,
  type PairingOffer,
  type SyncStatus,
} from "@/lib/sync";
import { ConfirmAction } from "./ConfirmAction";
import { DeviceApprovalDialog } from "./DeviceApprovalDialog";
import { PairDevice } from "./PairDevice";
import { SETUP_QUESTION } from "./SetupChoices";
import { platformName } from "./sync-page";

const deviceName = (device: DeviceRosterEntry) => device.label ?? "Unnamed device";

/// Devices added to the account on another device (CRYPTO_SPEC §15.9), from the signed device
/// list this device checked. Each stays until dismissed, whatever the Relay lists.
export function AddedDevices({
  status,
  onDismiss,
  onRemove,
}: {
  status: SyncStatus;
  onDismiss: (fingerprint: string) => Promise<void>;
  onRemove?: (device: DeviceRosterEntry, password: string) => Promise<void>;
}) {
  const added = status.addedDevices ?? [];
  if (added.length === 0) return null;
  return (
    <SettingsSection>
      {added.map((a) => {
        const listed = status.roster.find((d) => d.fingerprint === a.fingerprint);
        const device: DeviceRosterEntry = listed ?? {
          fingerprint: a.fingerprint,
          isSelf: false,
          pending: false,
          label: a.name,
          platform: null,
        };
        return (
          <SettingRow
            key={a.fingerprint}
            label={
              <span className="flex items-center gap-2">
                <MonitorSmartphone className="size-4 shrink-0" aria-hidden />
                <span className="break-words">{`${a.name} was added to your account`}</span>
              </span>
            }
            control={
              <div className="flex gap-2">
                <DeviceDetails device={device} onRemove={onRemove} review />
                <Button
                  size="compact"
                  variant="ghost"
                  aria-label={`Dismiss ${a.name}`}
                  onClick={() => void onDismiss(a.fingerprint)}
                >
                  Dismiss
                </Button>
              </div>
            }
          />
        );
      })}
    </SettingsSection>
  );
}

/// The account's devices: this one, then any asking to join, then the rest.
/// `onRemove` is absent on a device that isn't approved itself, which can
/// neither approve nor remove others.
export function SyncDevices({
  roster,
  status,
  emptyText,
  onRemove,
}: {
  roster: DeviceRosterEntry[];
  status: SyncStatus;
  /** Why the list is empty. */
  emptyText: string;
  onRemove?: (device: DeviceRosterEntry, password: string) => Promise<void>;
}) {
  const self = roster.filter((d) => d.isSelf);
  const asking = roster.filter((d) => d.pending && !d.isSelf);
  const others = roster.filter((d) => !d.pending && !d.isSelf);

  return (
    <SettingsSection
      title="Devices"
      footer={
        onRemove && (
          <AddDevice
            email={status.email ?? ""}
            serverUrl={status.serverUrl}
            roster={roster}
            onRemove={onRemove}
          />
        )
      }
    >
      {roster.length === 0 && <p className="py-3 text-muted-foreground">{emptyText}</p>}
      {self.map((d) => (
        <DeviceRow
          key={d.fingerprint}
          device={d}
          facts={["This device", platformName(d.platform)]}
        />
      ))}
      {asking.map((d) => (
        <DeviceRow
          key={d.fingerprint}
          device={d}
          facts={["Wants to join", platformName(d.platform)]}
          highlight
          control={
            onRemove && (
              <DeviceApprovalDialog
                device={d}
                rosterFingerprint={status.rosterFingerprint}
                vaultKeyEpoch={status.vaultKeyEpoch}
              />
            )
          }
        />
      ))}
      {others.map((d) => (
        <DeviceRow
          key={d.fingerprint}
          device={d}
          facts={[platformName(d.platform), formatDeviceLastSeen(d.lastSeen)]}
          control={<DeviceDetails device={d} onRemove={onRemove} />}
        />
      ))}
    </SettingsSection>
  );
}

function DeviceRow({
  device,
  facts,
  highlight,
  control,
}: {
  device: DeviceRosterEntry;
  facts: (string | null)[];
  highlight?: boolean;
  control?: ReactNode;
}) {
  const text = facts.filter(Boolean).join(" · ");
  return (
    <SettingRow
      label={
        <span className="flex min-w-0 flex-wrap items-baseline gap-x-2">
          <bdi className="min-w-0 break-words">{deviceName(device)}</bdi>
          {device.pairedNumber && <PairedNumber number={device.pairedNumber} />}
        </span>
      }
      description={text && (highlight ? <span className="text-foreground">{text}</span> : text)}
      control={control}
    />
  );
}

/// The number a device was paired with here, in its own labelled place: the new computer asks
/// whether this list shows it (CRYPTO_SPEC §15.4 step 14).
function PairedNumber({ number }: { number: string }) {
  return (
    <span className="shrink-0 text-xs text-muted-foreground" data-paired-number="">
      Number <span className="font-mono font-semibold text-foreground tabular-nums">{number}</span>
    </span>
  );
}

/// What's known about another device, and its removal.
function DeviceDetails({
  device,
  onRemove,
  review = false,
}: {
  device: DeviceRosterEntry;
  onRemove?: (device: DeviceRosterEntry, password: string) => Promise<void>;
  /** Opened from the notice that the device was added. */
  review?: boolean;
}) {
  const facts: [string, ReactNode][] = [
    ["System", platformName(device.platform) ?? "Unknown"],
    [
      "Last seen",
      formatDeviceLastSeen(device.lastSeen)?.replace(/^(Last seen|Seen) /, "") ?? "Unknown",
    ],
    [
      "Device code",
      <span className="font-mono select-text">{formatFingerprint(device.fingerprint)}</span>,
    ],
    ...(device.pairedNumber
      ? ([["Paired with number", <span className="font-mono tabular-nums">{device.pairedNumber}</span>]] as [
          string,
          ReactNode,
        ][])
      : []),
  ];
  return (
    <Dialog>
      <DialogTrigger asChild>
        <Button
          size="compact"
          variant="secondary"
          aria-label={`${review ? "Review" : "Details for"} ${deviceName(device)}`}
        >
          {review ? "Review" : "Details"}
        </Button>
      </DialogTrigger>
      <DialogContent className="sm:max-w-md">
        <DialogHeader className="min-w-0 pr-6">
          <DialogTitle className="leading-snug break-words">{deviceName(device)}</DialogTitle>
          <DialogDescription className="sr-only">About this device</DialogDescription>
        </DialogHeader>
        <dl className="divide-y rounded-lg border bg-card px-4 text-sm">
          {facts.map(([term, value]) => (
            <div key={term} className="flex justify-between gap-6 py-2.5">
              <dt className="text-muted-foreground">{term}</dt>
              <dd className="text-right first-letter:uppercase">{value}</dd>
            </div>
          ))}
        </dl>
        {onRemove && (
          <div className="flex">
            <RemoveDevice device={device} onRemove={onRemove} />
          </div>
        )}
      </DialogContent>
    </Dialog>
  );
}

/// Removes another device from the account, which the relay allows only with
/// the account's password.
export function RemoveDevice({
  device,
  onRemove,
}: {
  device: DeviceRosterEntry;
  onRemove: (device: DeviceRosterEntry, password: string) => Promise<void>;
}) {
  const [password, setPassword] = useState("");
  const name = deviceName(device);
  const inputId = `remove-pw-${device.fingerprint}`;
  return (
    <ConfirmAction
      trigger={
        <Button size="compact" variant="secondary" aria-label={`Remove ${name}`}>
          Remove device
        </Button>
      }
      title={`Remove ${name}?`}
      description="It's signed out and can't send changes, but keeps what it already has. If someone else has it and knows your password, change your password too."
      confirmLabel="Remove device"
      failure="Couldn't remove it"
      destructive
      disabled={password.length === 0}
      onConfirm={() => onRemove(device, password)}
      onClosed={() => setPassword("")}
    >
      <div className="space-y-1.5">
        <Label htmlFor={inputId} className="text-xs text-muted-foreground">
          Your password
        </Label>
        <Input
          id={inputId}
          type="password"
          autoComplete="current-password"
          value={password}
          onChange={(e) => setPassword(e.target.value)}
        />
      </div>
    </ConfirmAction>
  );
}

/// How another device joins: with a code made here, when the Relay offers it, or by signing in
/// there and being approved here.
function AddDevice({
  email,
  serverUrl,
  roster,
  onRemove,
}: {
  email: string;
  serverUrl: string;
  roster: DeviceRosterEntry[];
  onRemove: (device: DeviceRosterEntry, password: string) => Promise<void>;
}) {
  const [open, setOpen] = useState(false);
  // Remove for a device just added whose setup didn't finish, once the list shows it.
  const removeDevice = (fingerprint: string) => {
    const device = roster.find((d) => d.fingerprint === fingerprint);
    return device ? <RemoveDevice device={device} onRemove={onRemove} /> : null;
  };
  return (
    <Sheet open={open} onOpenChange={setOpen}>
      <SheetTrigger asChild>
        <Button size="compact" variant="secondary">
          <Plus aria-hidden />
          Add device
        </Button>
      </SheetTrigger>
      <SheetContent className="overflow-y-auto motion-reduce:data-[state=closed]:animate-none motion-reduce:data-[state=open]:animate-none sm:max-w-md">
        <SheetHeader className="p-0">
          <SheetTitle>Add device</SheetTitle>
        </SheetHeader>
        {open && (
          <AddDeviceBody email={email} serverUrl={serverUrl} removeDevice={removeDevice} />
        )}
      </SheetContent>
    </Sheet>
  );
}

function AddDeviceBody({
  email,
  serverUrl,
  removeDevice,
}: {
  email: string;
  serverUrl: string;
  removeDevice: (fingerprint: string) => ReactNode;
}) {
  // Pairing with a code where the Relay offers it; otherwise, or when asked, the password.
  const [offer, setOffer] = useState<PairingOffer | null>(null);
  const [asked, setAsked] = useState(0);
  const [password, setPassword] = useState(false);
  useEffect(() => {
    let live = true;
    setOffer(null);
    syncCommands
      .pairingOffered()
      .then((next) => live && setOffer(next))
      .catch(() => live && setOffer("unreachable"));
    return () => {
      live = false;
    };
  }, [asked]);
  if (offer === null) return null;
  if (offer === "notOffered" || offer === "unreachable") {
    return (
      <>
        <div className="mb-4 rounded-md bg-muted/50 p-2.5 text-sm text-pretty">
          {offer === "notOffered" ? (
            "Update the Relay to add devices with a code. Until then, sign in on the other device."
          ) : (
            <>
              Couldn't reach the Relay to check whether it adds devices with a code.{" "}
              <button
                type="button"
                className="underline underline-offset-2"
                onClick={() => setAsked((n) => n + 1)}
              >
                Try again
              </button>
            </>
          )}
        </div>
        <PasswordGuide email={email} serverUrl={serverUrl} />
      </>
    );
  }
  if (!password) {
    return (
      <div className="mt-4 space-y-6">
        <PairDevice removeDevice={removeDevice} />
        <button
          type="button"
          className="text-xs text-muted-foreground underline-offset-2 hover:underline"
          onClick={() => setPassword(true)}
        >
          Sign in with the password on the other device instead
        </button>
      </div>
    );
  }
  return <PasswordGuide email={email} serverUrl={serverUrl} />;
}

/// Signing in on the other device, then approving it here.
function PasswordGuide({ email, serverUrl }: { email: string; serverUrl: string }) {
  return (
    <>
      <p className="text-sm text-muted-foreground">Do the first two steps on the other device.</p>
        <ol className="mt-4 space-y-5 text-sm">
          <GuideStep n={1} title="Install YapStack">
            It runs on Mac and Windows.
          </GuideStep>
          <GuideStep n={2} title="Open Settings > Sync and sign in">
            To “{SETUP_QUESTION}”, choose “Yes, with the password”. Then enter:
            <dl className="mt-2 space-y-1.5 rounded-md bg-muted/50 p-2.5 select-text">
              <Detail term="Relay" value={serverUrl} />
              <Detail term="Email" value={email} />
              <Detail term="Password" value="The one for this account" plain />
            </dl>
            {isLoopbackUrl(serverUrl) && (
              <p className="mt-2 flex gap-1.5 text-foreground">
                <AlertTriangle className="size-3.5 shrink-0" aria-hidden />
                This address only works on this computer. Use one the other device can reach, such
                as this computer's address on your network.
              </p>
            )}
          </GuideStep>
          <GuideStep n={3} title="Approve it here">
            It shows up under Devices. Choose Review and compare the codes.
          </GuideStep>
        </ol>
    </>
  );
}

function Detail({ term, value, plain }: { term: string; value: string; plain?: boolean }) {
  return (
    <div className="flex gap-3">
      <dt className="w-16 shrink-0">{term}</dt>
      <dd className={plain ? "min-w-0" : "min-w-0 font-mono break-all text-foreground"}>{value}</dd>
    </div>
  );
}

function GuideStep({ n, title, children }: { n: number; title: string; children: ReactNode }) {
  return (
    <li className="flex gap-3">
      <span
        aria-hidden
        className="flex size-5 shrink-0 items-center justify-center rounded-full bg-primary/10 text-2xs font-semibold text-primary"
      >
        {n}
      </span>
      <div className="min-w-0 flex-1 space-y-0.5">
        <p className="font-medium">{title}</p>
        <div className="text-xs/4 text-muted-foreground">{children}</div>
      </div>
    </li>
  );
}
