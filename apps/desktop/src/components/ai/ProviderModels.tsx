import { useMemo, useState } from "react";
import { Search, Star, X } from "lucide-react";
import { useAppStore } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { sameModelRef, type ModelRef, type Provider } from "@/lib/ai";
import { catalogueFor, type CatalogueModel, type ModelGroup } from "@/lib/model-catalogue";
import { cn } from "@/lib/utils";
import { addCustomModel, removeCustomModel, setModelHidden, toggleFavorite } from "./modelPreferences";

const GROUP_LABEL: Record<ModelGroup, string> = {
  recommended: "Recommended",
  added: "Added by you",
  listed: "Listed",
  more: "More models",
  older: "Older models",
};

const plural = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;

/**
 * One provider's models: star favorites, hide models from every picker, and
 * add a model id the provider doesn't list. Nothing here changes which model
 * a feature uses.
 */
export function ProviderModelsDialog({ providerId, onClose }: { providerId: string; onClose: () => void }) {
  const provider = useAppStore((s) => s.settings.aiConfig.providers.find((p) => p.id === providerId));
  const favorites = useAppStore((s) => s.settings.aiConfig.favorites);
  return (
    <Dialog open={!!provider} onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="flex max-h-[min(36rem,calc(100vh-4rem))] max-w-lg flex-col gap-3">
        {provider && <ProviderModels provider={provider} favorites={favorites ?? []} />}
      </DialogContent>
    </Dialog>
  );
}

function ProviderModels({ provider, favorites }: { provider: Provider; favorites: ModelRef[] }) {
  const catalogue = useMemo(() => catalogueFor(provider), [provider]);
  const [filter, setFilter] = useState("");
  const [adding, setAdding] = useState("");

  const refOf = (model: string): ModelRef => ({ kind: provider.kind, label: provider.label, model });
  const isFavorite = (model: string) => favorites.some((f) => sameModelRef(f, refOf(model)));
  const needle = filter.trim().toLowerCase();
  const matches = (m: CatalogueModel) =>
    needle === "" || m.id.toLowerCase().includes(needle) || m.name.toLowerCase().includes(needle);

  const all = [...catalogue.models, ...catalogue.hidden];
  const favoriteCount = all.filter((m) => isFavorite(m.id)).length;
  const counts = [
    plural(all.length, "model"),
    plural(favoriteCount, "favorite"),
    `${catalogue.hidden.length} hidden`,
  ].join(" · ");

  const shownGroups = (["recommended", "added", "listed", "more", "older"] as const)
    .map((group) => ({
      group,
      models: catalogue.models.filter((m) => m.group === group && matches(m)),
    }))
    .filter((g) => g.models.length > 0);
  const hidden = catalogue.hidden.filter(matches);

  const newId = adding.trim();
  const alreadyOffered = catalogue.models.some((m) => m.id === newId);

  const row = (m: CatalogueModel, isHidden: boolean) => (
    <li key={m.id} className="flex min-h-9 items-center gap-2 px-1">
      <button
        type="button"
        aria-label={isFavorite(m.id) ? `Remove ${m.name} from favorites` : `Add ${m.name} to favorites`}
        aria-pressed={isFavorite(m.id)}
        onClick={() => toggleFavorite(refOf(m.id))}
        className="flex size-6 shrink-0 items-center justify-center rounded text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
      >
        <Star className={cn("size-3.5", isFavorite(m.id) && "fill-current text-foreground")} />
      </button>
      <span className={cn("flex min-w-0 flex-1 items-baseline gap-1.5 text-xs", isHidden && "text-muted-foreground")}>
        <span className="truncate">{m.name}</span>
        {m.name !== m.id && <span className="truncate text-[11px] text-muted-foreground">{m.id}</span>}
      </span>
      {m.group === "added" && (
        <Button
          variant="ghost"
          size="icon"
          className="size-6 text-muted-foreground hover:text-foreground"
          aria-label={`Remove ${m.id}`}
          onClick={() => removeCustomModel(provider.id, m.id)}
        >
          <X className="size-3.5" />
        </Button>
      )}
      <Switch
        checked={!isHidden}
        onCheckedChange={(show) => setModelHidden(provider.id, m.id, !show)}
        aria-label={`Show ${m.name} in the picker`}
      />
    </li>
  );

  return (
    <>
      <DialogHeader>
        <DialogTitle>{provider.label} models</DialogTitle>
        <DialogDescription>
          {counts}. Star the ones you use most; they open first in every model picker.
        </DialogDescription>
      </DialogHeader>

      <div className="relative">
        <Search className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
        <Input
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
          placeholder="Filter models"
          aria-label="Filter models"
          className="h-8 pl-8 text-xs"
        />
      </div>

      <div className="-mx-1 min-h-0 flex-1 overflow-y-auto">
        {shownGroups.length === 0 && hidden.length === 0 && (
          <p className="px-1 py-4 text-center text-xs text-muted-foreground">
            {needle ? "No models match." : "No models listed yet. Add one by its id below."}
          </p>
        )}
        {shownGroups.map(({ group, models }, i) => (
          <section key={group} className="pb-2">
            <h4 className="flex px-1 pt-1 pb-0.5 text-[11px] font-medium text-muted-foreground">
              <span className="flex-1">{GROUP_LABEL[group]}</span>
              {i === 0 && <span className="font-normal">In picker</span>}
            </h4>
            <ul>{models.map((m) => row(m, false))}</ul>
          </section>
        ))}
        {hidden.length > 0 && (
          <section className="pb-2">
            <h4 className="px-1 pt-1 pb-0.5 text-[11px] font-medium text-muted-foreground">
              Hidden from the picker
            </h4>
            <ul>{hidden.map((m) => row(m, true))}</ul>
          </section>
        )}
        {catalogue.notText.length > 0 && needle === "" && (
          <p className="px-1 pt-1 text-[11px] text-muted-foreground">
            Left out: {plural(catalogue.notText.length, "model")} {provider.label} lists that can&rsquo;t
            write text here, such as embeddings, speech, images and moderation.
          </p>
        )}
      </div>

      <form
        className="flex items-center gap-2 border-t border-border pt-3"
        onSubmit={(e) => {
          e.preventDefault();
          if (newId === "" || alreadyOffered) return;
          addCustomModel(provider.id, newId);
          setAdding("");
        }}
      >
        <Input
          value={adding}
          onChange={(e) => setAdding(e.target.value)}
          placeholder="Add a model by its id"
          aria-label="Model id to add"
          className="h-8 flex-1 text-xs"
          spellCheck={false}
          autoComplete="off"
        />
        <Button type="submit" size="sm" variant="secondary" disabled={newId === "" || alreadyOffered}>
          Add
        </Button>
      </form>
      {alreadyOffered && (
        <p className="-mt-1 text-[11px] text-muted-foreground">{newId} is already in the list.</p>
      )}
    </>
  );
}
