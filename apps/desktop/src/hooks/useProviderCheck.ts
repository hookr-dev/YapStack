import { useSyncExternalStore } from "react";
import { useAppStore } from "@/stores/appStore";
import { describeModelListError, fetchModelList, type Provider } from "@/lib/ai";

/** How old a model list gets before opening a picker checks it again. */
const LIST_MAX_AGE_MS = 24 * 60 * 60 * 1000;
/** How long after a failed check opening a picker tries again. */
const RETRY_AFTER_FAILURE_MS = 60 * 60 * 1000;

const running = new Map<string, Promise<void>>();
let checkingIds: ReadonlySet<string> = new Set();
const listeners = new Set<() => void>();

function publish() {
  checkingIds = new Set(running.keys());
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** The ids of the providers being checked now, whoever asked. */
export function useCheckingProviders(): ReadonlySet<string> {
  return useSyncExternalStore(subscribe, () => checkingIds);
}

/**
 * Re-list a saved provider's models and record the outcome on the provider:
 * a fresh list on success, or the plain-words failure for its status line. A
 * failed check keeps the last-known list. Asking again while a check runs
 * waits for that one.
 */
export function checkProvider(providerId: string): Promise<void> {
  const current = running.get(providerId);
  if (current) return current;
  const check = runCheck(providerId).finally(() => {
    running.delete(providerId);
    publish();
  });
  running.set(providerId, check);
  publish();
  return check;
}

async function runCheck(providerId: string): Promise<void> {
  const provider = useAppStore
    .getState()
    .settings.aiConfig.providers.find((p) => p.id === providerId);
  if (!provider) return;

  let patch: Partial<Provider>;
  try {
    const models = await fetchModelList(provider.kind, provider.baseUrl, provider.apiKey);
    patch = { availableModels: models, fetchError: undefined };
  } catch (e) {
    patch = { fetchError: describeModelListError(e, provider.kind, provider.baseUrl).summary };
  }
  // Patch the state as it is now: other checks may have finished meanwhile,
  // and an answer for an address or key since replaced no longer applies.
  const { settings, updateSettings } = useAppStore.getState();
  const config = settings.aiConfig;
  const now = config.providers.find((p) => p.id === providerId);
  if (!now || now.baseUrl !== provider.baseUrl || now.apiKey !== provider.apiKey) return;
  const fetchedAt = new Date().toISOString();
  updateSettings({
    aiConfig: {
      ...config,
      providers: config.providers.map((p) => (p.id === providerId ? { ...p, ...patch, fetchedAt } : p)),
    },
  });
}

/** True when a provider that's on was last checked too long ago, or never. */
function isDue(provider: Provider, now: number): boolean {
  if (!provider.enabled) return false;
  const checked = Date.parse(provider.fetchedAt ?? "");
  if (Number.isNaN(checked)) return true;
  return now - checked > (provider.fetchError ? RETRY_AFTER_FAILURE_MS : LIST_MAX_AGE_MS);
}

/** Check every provider whose list is due, each at its own address. */
export function refreshDueProviders(): void {
  const now = Date.now();
  for (const provider of useAppStore.getState().settings.aiConfig.providers) {
    if (isDue(provider, now)) void checkProvider(provider.id);
  }
}
