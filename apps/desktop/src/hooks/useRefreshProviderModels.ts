import { useState } from "react";
import { toast } from "sonner";
import { useAppStore } from "@/stores/appStore";
import { fetchCustomModels, type Provider } from "@/lib/ai";

export function useRefreshProviderModels() {
  const updateSettings = useAppStore((s) => s.updateSettings);
  const [refreshingId, setRefreshingId] = useState<string | null>(null);

  async function refresh(providerId: string): Promise<void> {
    // Read live state — the caller may have just saved this provider a tick ago.
    const initial = useAppStore.getState().settings.aiConfig;
    const provider = initial.providers.find((p) => p.id === providerId);
    if (!provider) return;

    setRefreshingId(providerId);
    try {
      const models = await fetchCustomModels(provider.baseUrl, provider.apiKey);
      // Re-resolve target — another window may have mutated state during the fetch.
      const latest = useAppStore.getState().settings.aiConfig;
      const target = latest.providers.find((p) => p.id === providerId);
      if (!target) return;
      const next: Provider = {
        id: target.id,
        kind: target.kind,
        label: target.label,
        baseUrl: target.baseUrl,
        apiKey: target.apiKey,
        availableModels: models,
        fetchedAt: new Date().toISOString(),
      };
      updateSettings({
        aiConfig: {
          ...latest,
          providers: latest.providers.map((p) => (p.id === providerId ? next : p)),
        },
      });
      if (models.length === 0) {
        toast.warning(
          `${target.label}: server reported no models. You can still type a model id in the model picker.`,
        );
      } else {
        toast.success(
          `${target.label}: ${models.length} model${models.length === 1 ? "" : "s"} available.`,
        );
      }
    } catch (e) {
      const message = e instanceof Error ? e.message : String(e);
      const latest = useAppStore.getState().settings.aiConfig;
      if (latest.providers.some((p) => p.id === providerId)) {
        updateSettings({
          aiConfig: {
            ...latest,
            providers: latest.providers.map((p) =>
              p.id === providerId ? { ...p, fetchError: message } : p,
            ),
          },
        });
      }
      toast.error(`Couldn't fetch models: ${message}`);
    } finally {
      setRefreshingId(null);
    }
  }

  return { refresh, refreshingId };
}
