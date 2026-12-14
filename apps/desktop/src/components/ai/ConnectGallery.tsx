import { useEffect, useState } from "react";
import { ChevronRight, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { SettingRow, SettingsSection } from "@/components/settings/SettingRow";
import { PROVIDER_KINDS, fetchModelList, kindsIn, type AIProviderKind } from "@/lib/ai";
import { catalogueFor } from "@/lib/model-catalogue";
import { ProviderMark } from "./ProviderMark";

/** What the probe found at a local server's default address. */
type LocalServer =
  | { state: "checking" }
  | { state: "running"; models: number }
  | { state: "not-running" };

/**
 * Look for each local server at its default address once, when the gallery
 * opens. Only loopback addresses are probed, so nothing leaves this computer.
 */
function useLocalServers(kinds: AIProviderKind[]): Partial<Record<AIProviderKind, LocalServer>> {
  const [found, setFound] = useState<Partial<Record<AIProviderKind, LocalServer>>>(() =>
    Object.fromEntries(kinds.map((kind) => [kind, { state: "checking" }])),
  );
  const key = kinds.join(",");
  useEffect(() => {
    let live = true;
    for (const kind of key ? (key.split(",") as AIProviderKind[]) : []) {
      fetchModelList(kind, PROVIDER_KINDS[kind].defaultBaseUrl).then(
        (availableModels) => {
          const models = catalogueFor({ kind, availableModels }).models.length;
          if (live) setFound((f) => ({ ...f, [kind]: { state: "running", models } }));
        },
        () => {
          if (live) setFound((f) => ({ ...f, [kind]: { state: "not-running" } }));
        },
      );
    }
    return () => {
      live = false;
    };
  }, [key]);
  return found;
}

/**
 * Connect a provider: the cloud accounts first as tiles with their marks,
 * then the servers on this computer with what the probe found, then any
 * other OpenAI-compatible address. Kinds that already have a provider are
 * left out; their row's menu adds another account.
 */
export function ConnectGallery({
  connectedKinds,
  onConnect,
}: {
  connectedKinds: ReadonlySet<AIProviderKind>;
  onConnect: (kind: AIProviderKind) => void;
}) {
  const open = (kinds: AIProviderKind[]) => kinds.filter((k) => !connectedKinds.has(k));
  const cloud = open(kindsIn("cloud"));
  const local = open(kindsIn("local"));
  const custom = open(kindsIn("custom"));
  const servers = useLocalServers(local);
  const running = (k: AIProviderKind) => (servers[k]?.state === "running" ? 0 : 1);
  const localByStatus = [...local].sort((a, b) => running(a) - running(b));

  return (
    <>
      {cloud.length > 0 && (
        <GalleryGroup title="Cloud" note="Text is sent to the provider you pick.">
          <div className="grid grid-cols-2 gap-2 py-3">
            {cloud.map((kind) => (
              <CloudTile key={kind} kind={kind} onConnect={() => onConnect(kind)} />
            ))}
          </div>
        </GalleryGroup>
      )}
      {local.length > 0 && (
        <GalleryGroup title="On this computer" note="Nothing leaves this computer.">
          <ul>
            {localByStatus.map((kind) => (
              <GalleryRow key={kind} kind={kind} onConnect={() => onConnect(kind)}>
                <LocalStatus server={servers[kind]} />
              </GalleryRow>
            ))}
          </ul>
        </GalleryGroup>
      )}
      {custom.length > 0 && (
        <GalleryGroup title="Other">
          <ul>
            {custom.map((kind) => (
              <GalleryRow key={kind} kind={kind} onConnect={() => onConnect(kind)}>
                {PROVIDER_KINDS[kind].tagline}
              </GalleryRow>
            ))}
          </ul>
        </GalleryGroup>
      )}
    </>
  );
}

function GalleryGroup({
  title,
  note,
  children,
}: {
  title: string;
  note?: string;
  children: React.ReactNode;
}) {
  return (
    <SettingsSection title={title} description={note}>
      {children}
    </SettingsSection>
  );
}

function CloudTile({ kind, onConnect }: { kind: AIProviderKind; onConnect: () => void }) {
  const info = PROVIDER_KINDS[kind];
  return (
    <button
      type="button"
      onClick={onConnect}
      aria-label={`Connect ${info.name}`}
      className="group flex min-w-0 items-center gap-3 rounded-md border border-border bg-card px-3 py-2.5 text-left transition-colors hover:bg-accent focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 focus-visible:outline-none"
    >
      <ProviderMark kind={kind} className="size-5 text-foreground" />
      <span className="min-w-0 flex-1">
        <span className="block truncate text-sm font-medium">{info.name}</span>
        <span className="block text-xs text-muted-foreground">{info.tagline}</span>
      </span>
      <ChevronRight className="size-3.5 shrink-0 text-muted-foreground transition-colors group-hover:text-foreground" />
    </button>
  );
}

function GalleryRow({
  kind,
  onConnect,
  children,
}: {
  kind: AIProviderKind;
  onConnect: () => void;
  children: React.ReactNode;
}) {
  const info = PROVIDER_KINDS[kind];
  return (
    <li>
      <SettingRow
        label={
          <span className="flex min-w-0 items-center gap-2">
            <ProviderMark kind={kind} className="size-4 text-muted-foreground" />
            {info.name}
          </span>
        }
        description={<span className="flex min-w-0 items-center gap-1.5">{children}</span>}
        control={
          <Button size="compact" variant="secondary" onClick={onConnect} aria-label={`Connect ${info.name}`}>
            Connect
          </Button>
        }
      />
    </li>
  );
}

function LocalStatus({ server }: { server: LocalServer | undefined }) {
  if (!server || server.state === "checking") {
    return (
      <>
        <Loader2 className="size-3 animate-spin" aria-hidden />
        <span>Looking for it…</span>
      </>
    );
  }
  if (server.state === "not-running") return <span>Not running</span>;
  return (
    <span className="text-foreground">
      Running · {server.models} model{server.models === 1 ? "" : "s"}
    </span>
  );
}
