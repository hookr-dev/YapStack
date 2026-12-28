import { useCallback, useEffect, useId, useRef, useState } from "react";
import { Check, ChevronRight, X } from "lucide-react";
import { useAppStore } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import {
  clearAgentActivity,
  clientName,
  describeRequest,
  describeVerdict,
  getAgentAccess,
  getAgentActivity,
  getAgentSnippet,
  joinNames,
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
import { EVENTS, listenEvent } from "@/lib/events";
import { useAgentConnections } from "@/hooks/useAgentConnections";
import { cn } from "@/lib/utils";
import { SettingDescription, SettingRow, SettingsSection } from "./SettingRow";

export function AgentsTab() {
  const [access, setAccess] = useState<AgentAccess | null>(null);
  const [activity, setActivity] = useState<AgentActivity | null>(null);
  const [movePath, setMovePath] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [activityError, setActivityError] = useState<string | null>(null);

  const connections = useAgentConnections();
  const activityLoads = useRef(0);

  // Only the latest load counts, so a slow reply can't bring back older rows.
  const loadActivity = useCallback(() => {
    const load = ++activityLoads.current;
    getAgentActivity().then(
      (next) => {
        if (load !== activityLoads.current) return;
        setActivity(next);
        setActivityError(null);
      },
      (e: Error) => {
        if (load === activityLoads.current) setActivityError(e.message);
      },
    );
  }, []);

  useEffect(() => {
    const unlisten = listenEvent(EVENTS.AGENT_REQUESTS, loadActivity);
    unlisten.then(loadActivity);
    return () => {
      unlisten.then((fn) => fn());
    };
  }, [loadActivity]);

  useEffect(() => {
    const fail = (e: Error) => setError(e.message);
    getAgentAccess().then(setAccess, fail);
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
  const connected = connections?.connected ?? [];
  const status = !access.enabled
    ? "Off"
    : connected.length > 0
      ? `On · ${joinNames(connected.map((a) => clientName(a.client)))} connected`
      : appsThisWeek === 0
        ? "On · no app has used it this week"
        : `On · ${appsThisWeek} ${appsThisWeek === 1 ? "app" : "apps"} used it this week`;

  return (
    <>
      <SettingsSection>
        <SettingRow
          id="agent-access"
          label="Let AI apps read my library"
          htmlFor="agents-enabled"
          description={
            <>
              <p>
                Apps you connect can search and read your sessions, notes and
                dictations, including ones synced from your other devices.
              </p>
              <p className={cn("mt-1", access.enabled && "text-foreground")}>
                Status: {status}
              </p>
            </>
          }
          control={
            <Switch
              id="agents-enabled"
              size="md"
              checked={access.enabled}
              onCheckedChange={(enabled) => save(setAgentAccessEnabled(enabled))}
            />
          }
        >
          {error && <ErrorLine message={error} />}
        </SettingRow>
      </SettingsSection>

      <SettingsSection
        id="agent-view"
        title="What apps can read"
        description="The default for every app. Each app below can narrow it."
        footer={
          <p className="max-w-[60ch] text-pretty">
            Letting apps read your library doesn't upload it, but a connected app
            may send what it reads to its AI provider. Your library is stored
            unencrypted on this computer, and these choices don't stop other
            software running as you from opening it.
          </p>
        }
      >
        <ViewEditor
          view={access.defaultView}
          onChange={(view) => save(setAgentView(null, view))}
        />
      </SettingsSection>

      <SettingsSection id="agent-setup" title="Set up an app">
        {movePath && (
          <SettingDescription className="mb-1 max-w-none break-all text-destructive">
            Move YapStack to your Applications folder first. It is running from{" "}
            {movePath}, which macOS removes later.
          </SettingDescription>
        )}
        {!access.enabled && (
          <SettingDescription className="mb-1">
            Access is off. Connected apps are told so until you turn it on.
          </SettingDescription>
        )}
        {PRIMARY_CLIENTS.map((c) => (
          <ClientRow
            key={c.id}
            info={c}
            access={access}
            canCopy={!movePath}
            save={save}
          />
        ))}
        <Collapsible className="group/more">
          <CollapsibleTrigger className={cn(foldTrigger, "my-2")}>
            <ChevronRight
              className={foldChevron("group-data-[state=open]/more:rotate-90")}
              aria-hidden
            />
            {MORE_CLIENTS.length} more apps
          </CollapsibleTrigger>
          <CollapsibleContent>
            {MORE_CLIENTS.map((c) => (
              <ClientRow
                key={c.id}
                info={c}
                access={access}
                canCopy={!movePath}
                save={save}
              />
            ))}
          </CollapsibleContent>
        </Collapsible>
        <ClientRow
          info={OTHER_CLIENT}
          access={access}
          canCopy={!movePath}
          save={save}
        />
      </SettingsSection>

      {/* Named once its rows are in, so a link here scrolls to its full height. */}
      <SettingsSection
        id={activity || activityError ? "agent-activity" : undefined}
        className="scroll-mt-4"
        title="Recent activity"
        footer={
          <>
            <span>No queries or content are recorded.</span>
            <Button
              size="compact"
              variant="quiet"
              className="ml-auto"
              data-skip-reveal-focus
              disabled={!activity?.recent.length}
              onClick={() =>
                clearAgentActivity().then(loadActivity, (e: Error) =>
                  setActivityError(e.message),
                )
              }
            >
              Clear
            </Button>
          </>
        }
      >
        {activityError && <ErrorLine message={activityError} />}
        {!activity ? null : activity.recent.length ? (
          <ol>
            {activity.recent.map((r, i) => (
              <li key={`${r.at}-${i}`} className="flex min-h-8.5 items-start gap-3 py-2">
                <time
                  dateTime={r.at}
                  className="w-16 shrink-0 text-muted-foreground tabular-nums"
                >
                  {formatWhen(r.at)}
                </time>
                <span className="w-24 shrink-0 truncate">
                  {clientName(r.client)}
                </span>
                <span className="min-w-0 text-muted-foreground tabular-nums">
                  {describeRequest(r)}
                </span>
              </li>
            ))}
          </ol>
        ) : (
          <p className="py-3 text-muted-foreground">
            No app has read your library yet.
          </p>
        )}
      </SettingsSection>
    </>
  );
}

const foldTrigger =
  "inline-flex items-center gap-1 rounded-sm text-xs font-medium text-muted-foreground transition-colors duration-(--duration-state) ease-(--ease-state) hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/50 focus-visible:outline-none";

const foldChevron = (openRotation: string) =>
  cn(
    "size-3.5 transition-transform duration-(--duration-state) ease-(--ease-state)",
    openRotation,
  );

function ErrorLine({ message }: { message: string }) {
  return (
    <p role="alert" className="mt-1 text-xs/4 text-destructive">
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
    <Collapsible className="group/own">
      <SettingRow
        label={info.name}
        description={info.pasteInto}
        control={
          <>
            <Button
              size="compact"
              variant="secondary"
              disabled={!canCopy}
              aria-label={
                copied
                  ? `Copied setup for ${info.name}`
                  : `Copy setup for ${info.name}`
              }
              onClick={copy}
            >
              {copied && <Check aria-hidden />}
              {copied ? "Copied" : "Copy setup"}
            </Button>
            <Button
              size="compact"
              variant="secondary"
              disabled={test.phase === "running"}
              aria-label={`Test ${info.name}`}
              onClick={runTest}
            >
              {test.phase === "running" ? "Testing…" : "Test"}
            </Button>
          </>
        }
      >
        {test.phase === "done" && (
          <p role="status" className={cn("mt-1 text-xs/4", verdictTone)}>
            {describeVerdict(test.verdict, view)}
          </p>
        )}
        {rowError && <ErrorLine message={rowError} />}
        <CollapsibleTrigger className={cn(foldTrigger, "mt-1")}>
          <ChevronRight
            className={foldChevron("group-data-[state=open]/own:rotate-90")}
            aria-hidden
          />
          What {info.name === OTHER_CLIENT.name ? "other apps" : info.name} can
          read
          {ownView ? " · its own choices" : ""}
        </CollapsibleTrigger>
      </SettingRow>
      <CollapsibleContent>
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
  );
}

function SwitchRow({
  label,
  description,
  checked,
  disabled,
  inset,
  onChange,
}: {
  label: string;
  description?: string;
  checked: boolean;
  disabled?: boolean;
  inset?: boolean;
  onChange: (checked: boolean) => void;
}) {
  const id = useId();
  return (
    <SettingRow
      label={
        <span className={cn(disabled && "text-muted-foreground")}>{label}</span>
      }
      htmlFor={id}
      description={description}
      inset={inset}
      control={
        <Switch
          id={id}
          size="md"
          checked={checked}
          disabled={disabled}
          onCheckedChange={onChange}
        />
      }
    />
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
    <>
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
          "Dictations saved as notes."
        }
        checked={view.dictations}
        disabled={view.dictations && kindsOn === 1}
        onChange={(dictations) => set({ dictations })}
      />
      <SwitchRow
        label="Include dictations pasted or copied into other apps"
        checked={view.dictationsSentElsewhere}
        disabled={!view.dictations}
        inset
        onChange={(dictationsSentElsewhere) => set({ dictationsSentElsewhere })}
      />
      <SwitchRow
        label="Include the words as heard, before clean-up"
        checked={view.rawDictationText}
        disabled={!view.dictations}
        inset
        onChange={(rawDictationText) => set({ rawDictationText })}
      />
      <SettingRow
        label="Hide these folders"
        description="Also hides subfolders, and sessions that are filed here and elsewhere. Also hides dictated notes you've deleted."
        control={
          addable.length > 0 && (
            <Select
              value=""
              onValueChange={(id) =>
                set({ hiddenFolders: [...view.hiddenFolders, id] })
              }
            >
              <SelectTrigger size="xs" aria-label="Hide a folder">
                <SelectValue placeholder="Add folder" />
              </SelectTrigger>
              <SelectContent>
                {addable.map((f) => (
                  <SelectItem key={f.id} value={f.id}>
                    {f.name}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          )
        }
      >
        {view.hiddenFolders.length > 0 && (
          <div className="mt-1.5 flex flex-wrap gap-1.5">
            {view.hiddenFolders.map((id) => (
              <span
                key={id}
                className="inline-flex h-5.5 items-center gap-0.5 rounded-sm bg-muted pr-0.5 pl-2"
              >
                {folderName(id)}
                <button
                  type="button"
                  aria-label={`Show ${folderName(id)} again`}
                  className="grid size-4.5 place-items-center rounded-sm text-muted-foreground outline-none hover:bg-accent hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/50"
                  onClick={() =>
                    set({
                      hiddenFolders: view.hiddenFolders.filter((f) => f !== id),
                    })
                  }
                >
                  <X className="size-2.5" aria-hidden />
                </button>
              </span>
            ))}
          </div>
        )}
        {view.hiddenFolders.length === 0 && addable.length === 0 && (
          <SettingDescription>You have no folders yet.</SettingDescription>
        )}
      </SettingRow>
    </>
  );
}
