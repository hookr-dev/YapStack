import { useAppStore } from "@/stores/appStore";
import { addRecentModel, toggleModelRef, type ModelRef, type Provider } from "@/lib/ai";

/**
 * Writes for the picker's per-user model preferences: favorites and recently
 * used models (portable references on the AI config) and each provider's
 * hidden and hand-added model ids. None of these changes a stored choice or what a feature runs.
 */

export function toggleFavorite(ref: ModelRef) {
  const { settings, updateSettings } = useAppStore.getState();
  const config = settings.aiConfig;
  updateSettings({ aiConfig: { ...config, favorites: toggleModelRef(config.favorites ?? [], ref) } });
}

/** Remember a pick, and the model it replaced, for the picker's Recent models. */
export function recordRecentModel(picked: ModelRef, replaced: ModelRef | null) {
  const { settings, updateSettings } = useAppStore.getState();
  const config = settings.aiConfig;
  updateSettings({ aiConfig: { ...config, recents: addRecentModel(config.recents ?? [], picked, replaced) } });
}

function patchProvider(id: string, patch: (p: Provider) => Partial<Provider>) {
  const { settings, updateSettings } = useAppStore.getState();
  const config = settings.aiConfig;
  updateSettings({
    aiConfig: {
      ...config,
      providers: config.providers.map((p) => (p.id === id ? { ...p, ...patch(p) } : p)),
    },
  });
}

const without = (ids: string[] | undefined, id: string) => (ids ?? []).filter((x) => x !== id);

export function setModelHidden(providerId: string, model: string, hidden: boolean) {
  patchProvider(providerId, (p) => ({
    hiddenModels: hidden ? [...without(p.hiddenModels, model), model] : without(p.hiddenModels, model),
  }));
}

/** Add a model id by hand. Adding an id that was hidden shows it again. */
export function addCustomModel(providerId: string, model: string) {
  patchProvider(providerId, (p) => ({
    customModels: [...without(p.customModels, model), model],
    hiddenModels: without(p.hiddenModels, model),
  }));
}

export function removeCustomModel(providerId: string, model: string) {
  patchProvider(providerId, (p) => ({ customModels: without(p.customModels, model) }));
}
