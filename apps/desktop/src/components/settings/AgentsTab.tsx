import { useEffect, useId, useState, type ReactNode } from "react";
import { Check, ChevronRight, Copy, PlugZap, X } from "lucide-react";
import { useAppStore } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Separator } from "@/components/ui/separator";
import { Switch } from "@/components/ui/switch";
import {
  clearAgentActivity,
  clientName,
  describeRequest,
  describeVerdict,
  getAgentAccess,
  getAgentActivity,
  getAgentSnippet,
  MORE_CLIENTS,
  OTHER_CLIENT,
  PRIMARY_CLIENTS,
  setAgentAccessEnabled,
  setAgentView,
  testAgentConnection,
  viewFor,
  type AgentAccess,
  type AgentActivity,
  type AgentView,
  type ClientInfo,
  type HandshakeVerdict,
} from "@/lib/agents";
import { cn } from "@/lib/utils";

const sectionHeading = "text-xs font-medium text-muted-foreground";

export function AgentsTab() {
  const [access, setAccess] = useState<AgentAccess | null>(null);
  const [activity, setActivity] = useState<AgentActivity | null>(null);
  const [movePath, setMovePath] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [activityError, setActivityError] = useState<string | null>(null);

  useEffect(() => {
    const fail = (e: Error) => setError(e.message);
    getAgentAccess().then(setAccess, fail);
    getAgentActivity().then(setActivity, (e: Error) =>
      setActivityError(e.message),
    );
    getAgentSnippet(OTHER_CLIENT.id).then(
      (s) => setMovePath(s.kind === "moveToApplications" ? s.serverPath : null),
      fail,
    );
  }, []);

  const save = (change: Promise<AgentAccess>) => {
    setError(null);
    change.then(setAccess, (e: Error) => setError(e.message));
  };

  if (!access) {
    return error ? <ErrorLine message={error} /> : null;
  }

  const appsThisWeek = activity?.clientsThisWeek.length ?? 0;
  const status = access.enabled
    ? appsThisWeek === 0
      ? "On · no app has used it this week"
      : `On · ${appsThisWeek} ${appsThisWeek === 1 ? "app" : "apps"} used it this week`
    : "Off";

  return (
    <>
      <section data-setting-id="agent-access" aria-labelledby="agents-switch-label" className="space-y-3">
        <div className="flex items-start justify-between gap-4">
          <div className="space-y-1.5">
            <Label
              id="agents-switch-label"
              htmlFor="agents-enabled"
              className="text-xs"
            >
              Let AI apps on this computer read my YapStack library
            </Label>
            <p className="max-w-prose text-2xs leading-relaxed text-muted-foreground">
              Apps you connect can search and read your sessions, notes and
              dictations, including ones synced from your other devices.
              YapStack never sends your library anywhere; the app you connect
              may send what it reads to its AI provider.
            </p>
            <p className="max-w-prose text-2xs leading-relaxed text-muted-foreground">
              Your library is stored unencrypted on this computer. This switch
              and the choices below limit what YapStack hands to connected apps.
              They don't stop other software running as you from opening the
              library, and they don't control what an app does with what it
              reads.
            </p>
            <p
              className={cn(
                "text-2xs font-medium",
                access.enabled ? "text-foreground" : "text-muted-foreground",
              )}
            >
              Status: {status}
            </p>
          </div>
          <Switch
            id="agents-enabled"
            size="sm"
            checked={access.enabled}
            onCheckedChange={(enabled) => save(setAgentAccessEnabled(enabled))}
          />
        </div>
        {error && <ErrorLine message={error} />}
      </section>

      <Separator />

      <section data-setting-id="agent-view" aria-labelledby="agents-view-heading" className="space-y-3">
        <h3 id="agents-view-heading" className={sectionHeading}>
          What apps can read by default
        </h3>
        <ViewEditor
          view={access.defaultView}
          onChange={(view) => save(setAgentView(null, view))}
        />
      </section>

      <Separator />

      <section data-setting-id="agent-setup" aria-labelledby="agents-setup-heading" className="space-y-3">
        <h3 id="agents-setup-heading" className={sectionHeading}>
          Set up an app
        </h3>
        {movePath && (
          <p className="text-2xs leading-relaxed break-all text-destructive">
            Move YapStack to your Applications folder first. It is running from{" "}
            {movePath}, a temporary location macOS removes, so setup text
            pointing there would stop working.
          </p>
        )}
        {!access.enabled && (
          <p className="text-2xs text-muted-foreground">
            Access is off, so a connected app is told that until you turn it on
            above.
          </p>
        )}
        <ul className="divide-y">
          {PRIMARY_CLIENTS.map((c) => (
            <ClientRow
              key={c.id}
              info={c}
              access={access}
              canCopy={!movePath}
              save={save}
            />
          ))}
        </ul>
        <Collapsible className="group/more">
          <CollapsibleTrigger className={foldTrigger}>
            <ChevronRight
              className={foldChevron("group-data-[state=open]/more:rotate-90")}
              aria-hidden
            />
            {MORE_CLIENTS.length} more apps
          </CollapsibleTrigger>
          <CollapsibleContent>
            <ul className="divide-y">
              {MORE_CLIENTS.map((c) => (
                <ClientRow
                  key={c.id}
                  info={c}
                  access={access}
                  canCopy={!movePath}
                  save={save}
                />
              ))}
            </ul>
          </CollapsibleContent>
        </Collapsible>
        <ul className="border-t">
          <ClientRow
            info={OTHER_CLIENT}
            access={access}
            canCopy={!movePath}
            save={save}
          />
        </ul>
      </section>

      <Separator />

      <section data-setting-id="agent-activity" aria-labelledby="agents-activity-heading" className="space-y-3">
        <div className="flex items-center justify-between">
          <h3 id="agents-activity-heading" className={sectionHeading}>
            Recent activity
          </h3>
          <Button
            size="xs"
            variant="ghost"
            disabled={!activity?.recent.length}
            onClick={() =>
              clearAgentActivity().then(
                () => setActivity({ recent: [], clientsThisWeek: [] }),
                (e: Error) => setActivityError(e.message),
              )
            }
          >
            Clear
          </Button>
        </div>
        {activityError && <ErrorLine message={activityError} />}
        {!activity ? null : activity.recent.length ? (
          <ol className="space-y-1">
            {activity.recent.map((r, i) => (
              <li key={`${r.at}-${i}`} className="flex gap-3 text-2xs">
                <time
                  dateTime={r.at}
                  className="w-16 shrink-0 tabular-nums text-muted-foreground"
                >
                  {formatWhen(r.at)}
                </time>
                <span className="w-24 shrink-0 truncate font-medium">
                  {clientName(r.client)}
                </span>
                <span className="min-w-0 text-muted-foreground">
                  {describeRequest(r)}
                </span>
              </li>
            ))}
          </ol>
        ) : (
          <p className="text-2xs text-muted-foreground">
            No app has read your library yet. Requests show up here once a
            connected app uses it.
          </p>
        )}
        <p className="text-2xs text-muted-foreground">
          No queries or content are recorded.
        </p>
      </section>
    </>
  );
}

const foldTrigger =
  "inline-flex items-center gap-1 rounded-sm text-2xs font-medium text-muted-foreground transition-colors duration-(--duration-state) ease-(--ease-state) hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/50 focus-visible:outline-none";

const foldChevron = (openRotation: string) =>
  cn(
    "size-3.5 transition-transform duration-(--duration-state) ease-(--ease-state)",
    openRotation,
  );

function ErrorLine({ message }: { message: string }) {
  return (
    <p role="alert" className="text-2xs text-destructive">
      {message}
    </p>
  );
}

function formatWhen(at: string): string {
  const d = new Date(at);
  const sameDay = d.toDateString() === new Date().toDateString();
  return sameDay
    ? d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })
    : d.toLocaleDateString([], { month: "short", day: "numeric" });
}

type TestState =
  | { phase: "idle" }
  | { phase: "running" }
  | { phase: "done"; verdict: HandshakeVerdict };

function ClientRow({
  info,
  access,
  canCopy,
  save,
}: {
  info: ClientInfo;
  access: AgentAccess;
  canCopy: boolean;
  save: (change: Promise<AgentAccess>) => void;
}) {
  const [copied, setCopied] = useState(false);
  const [test, setTest] = useState<TestState>({ phase: "idle" });
  const [rowError, setRowError] = useState<string | null>(null);
  const ownView =
    access.clients.find((c) => c.client === info.id)?.view ?? null;
  const view = viewFor(access, info.id);

  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(false), 2000);
    return () => clearTimeout(timer);
  }, [copied]);

  const copy = async () => {
    setRowError(null);
    try {
      const snippet = await getAgentSnippet(info.id);
      if (snippet.kind !== "ready") {
        setRowError("Move YapStack to your Applications folder first.");
        return;
      }
      await navigator.clipboard.writeText(snippet.text);
      setCopied(true);
    } catch (e) {
      setRowError((e as Error).message);
    }
  };

  const runTest = async () => {
    setRowError(null);
    setTest({ phase: "running" });
    try {
      setTest({ phase: "done", verdict: await testAgentConnection(info.id) });
    } catch (e) {
      setTest({ phase: "idle" });
      setRowError((e as Error).message);
    }
  };

  const verdictTone =
    test.phase !== "done"
      ? ""
      : test.verdict.verdict === "answers"
        ? "text-foreground"
        : test.verdict.verdict === "accessOff"
          ? "text-muted-foreground"
          : "text-destructive";

  return (
    <li className="space-y-1.5 py-2.5">
      <div className="flex items-center gap-3">
        <div className="min-w-0 flex-1">
          <p className="text-xs font-medium">{info.name}</p>
          <p className="text-2xs text-muted-foreground">{info.pasteInto}</p>
        </div>
        <Button
          size="xs"
          variant="outline"
          disabled={!canCopy}
          aria-label={
            copied
              ? `Copied setup for ${info.name}`
              : `Copy setup for ${info.name}`
          }
          onClick={copy}
        >
          {copied ? <Check aria-hidden /> : <Copy aria-hidden />}
          {copied ? "Copied" : "Copy setup"}
        </Button>
        <Button
          size="xs"
          variant="outline"
          disabled={test.phase === "running"}
          aria-label={`Test ${info.name}`}
          onClick={runTest}
        >
          <PlugZap aria-hidden />
          {test.phase === "running" ? "Testing…" : "Test"}
        </Button>
      </div>
      {test.phase === "done" && (
        <p role="status" className={cn("text-2xs", verdictTone)}>
          {describeVerdict(test.verdict, view)}
        </p>
      )}
      {rowError && <ErrorLine message={rowError} />}
      <Collapsible className="group/own">
        <CollapsibleTrigger className={foldTrigger}>
          <ChevronRight
            className={foldChevron("group-data-[state=open]/own:rotate-90")}
            aria-hidden
          />
          What {info.name === OTHER_CLIENT.name ? "other apps" : info.name} can
          read
          {ownView ? " · its own choices" : ""}
        </CollapsibleTrigger>
        <CollapsibleContent className="space-y-3 pt-2 pl-4">
          <SwitchRow
            label="Same as the default"
            checked={ownView === null}
            onChange={(same) =>
              save(setAgentView(info.id, same ? null : access.defaultView))
            }
          />
          {ownView && (
            <ViewEditor
              view={ownView}
              onChange={(v) => save(setAgentView(info.id, v))}
            />
          )}
        </CollapsibleContent>
      </Collapsible>
    </li>
  );
}

function SwitchRow({
  label,
  description,
  checked,
  disabled,
  onChange,
  children,
}: {
  label: string;
  description?: string;
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
  children?: ReactNode;
}) {
  const id = useId();
  return (
    <div className="space-y-2">
      <div className="flex items-center justify-between gap-4">
        <div className="space-y-0.5">
          <Label
            htmlFor={id}
            className={cn("text-xs", disabled && "text-muted-foreground")}
          >
            {label}
          </Label>
          {description && (
            <p className="text-2xs text-muted-foreground">{description}</p>
          )}
        </div>
        <Switch
          id={id}
          size="sm"
          checked={checked}
          disabled={disabled}
          onCheckedChange={onChange}
        />
      </div>
      {children}
    </div>
  );
}

/// Kinds, dictation options and hidden folders. The last kind left on can't
/// be turned off: an app that should see nothing is simply not connected.
function ViewEditor({
  view,
  onChange,
}: {
  view: AgentView;
  onChange: (v: AgentView) => void;
}) {
  const folders = useAppStore((s) => s.folders);
  const kindsOn = [view.transcripts, view.notes, view.dictations].filter(
    Boolean,
  ).length;
  const set = (patch: Partial<AgentView>) => onChange({ ...view, ...patch });
  const lastKind = (on: boolean) =>
    on && kindsOn === 1
      ? "One kind stays on. To share nothing, turn access off."
      : undefined;
  const folderName = (id: string) =>
    folders.find((f) => f.id === id)?.name ?? "Deleted folder";
  const addable = folders.filter((f) => !view.hiddenFolders.includes(f.id));

  return (
    <div className="space-y-3">
      <SwitchRow
        label="Meeting and session transcripts"
        description={lastKind(view.transcripts)}
        checked={view.transcripts}
        disabled={view.transcripts && kindsOn === 1}
        onChange={(transcripts) => set({ transcripts })}
      />
      <SwitchRow
        label="Notes"
        description={lastKind(view.notes)}
        checked={view.notes}
        disabled={view.notes && kindsOn === 1}
        onChange={(notes) => set({ notes })}
      />
      <SwitchRow
        label="Dictations"
        description={
          lastKind(view.dictations) ??
          "Dictations saved as notes. Pasted and copied ones stay hidden unless you include them."
        }
        checked={view.dictations}
        disabled={view.dictations && kindsOn === 1}
        onChange={(dictations) => set({ dictations })}
      >
        <div className="space-y-2 border-l pl-4">
          <SwitchRow
            label="Include dictations pasted or copied into other apps"
            checked={view.dictationsSentElsewhere}
            disabled={!view.dictations}
            onChange={(dictationsSentElsewhere) =>
              set({ dictationsSentElsewhere })
            }
          />
          <SwitchRow
            label="Include the words as heard, before clean-up"
            checked={view.rawDictationText}
            disabled={!view.dictations}
            onChange={(rawDictationText) => set({ rawDictationText })}
          />
        </div>
      </SwitchRow>
      <div className="space-y-2">
        <p className="text-xs">Hide these folders</p>
        <div className="flex flex-wrap items-center gap-1.5">
          {view.hiddenFolders.map((id) => (
            <span
              key={id}
              className="inline-flex h-6 items-center gap-1 rounded-md border bg-muted/50 pr-1 pl-2 text-2xs"
            >
              {folderName(id)}
              <button
                type="button"
                aria-label={`Show ${folderName(id)} again`}
                className="rounded-sm p-0.5 text-muted-foreground hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/50 focus-visible:outline-none"
                onClick={() =>
                  set({
                    hiddenFolders: view.hiddenFolders.filter((f) => f !== id),
                  })
                }
              >
                <X className="size-3" aria-hidden />
              </button>
            </span>
          ))}
          {addable.length > 0 && (
            <Select
              value=""
              onValueChange={(id) =>
                set({ hiddenFolders: [...view.hiddenFolders, id] })
              }
            >
              <SelectTrigger
                size="sm"
                className="text-2xs data-[size=sm]:h-6"
                aria-label="Hide a folder"
              >
                <SelectValue placeholder="Add folder" />
              </SelectTrigger>
              <SelectContent>
                {addable.map((f) => (
                  <SelectItem key={f.id} value={f.id} className="text-xs">
                    {f.name}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          )}
          {view.hiddenFolders.length === 0 && addable.length === 0 && (
            <span className="text-2xs text-muted-foreground">
              You have no folders yet.
            </span>
          )}
        </div>
        <p className="text-2xs text-muted-foreground">
          Sessions in a hidden folder, or in any folder inside it, stay hidden
          even when they are filed elsewhere too.
        </p>
      </div>
    </div>
  );
}
