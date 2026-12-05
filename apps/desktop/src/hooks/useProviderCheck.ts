import { useState } from "react";
import { useAppStore } from "@/stores/appStore";
import { describeModelListError, fetchModelList, type Provider } from "@/lib/ai";

/**
 * Re-list a saved provider's models and record the outcome on the provider:
 * a fresh catalogue on success, or the plain-words failure for its status
 * line. A failed check keeps the last-known catalogue.
 */
export function useProviderCheck() {
  const [checkingId, setCheckingId] = useState<string | null>(null);

  async function check(providerId: string): Promise<void> {
    const provider = useAppStore
      .getState()
      .settings.aiConfig.providers.find((p) => p.id === providerId);
    if (!provider) return;

    setCheckingId(providerId);
    let patch: Partial<Provider>;
    try {
      const models = await fetchModelList(provider.kind, provider.baseUrl, provider.apiKey);
      patch = { availableModels: models, fetchError: undefined };
    } catch (e) {
      patch = { fetchError: describeModelListError(e, provider.kind, provider.baseUrl).summary };
    } finally {
      setCheckingId(null);
    }
    // Read state again: the provider may have changed or gone during the fetch.
    const { settings, updateSettings } = useAppStore.getState();
    const config = settings.aiConfig;
    if (!config.providers.some((p) => p.id === providerId)) return;
    const fetchedAt = new Date().toISOString();
    updateSettings({
      aiConfig: {
        ...config,
        providers: config.providers.map((p) =>
          p.id === providerId ? { ...p, ...patch, fetchedAt } : p,
        ),
      },
    });
  }

  return { check, checkingId };
}
