import { useEffect, useState } from "react";
import { useAppStore } from "@/stores/appStore";
import { Separator } from "@/components/ui/separator";
import { ModelsSection } from "@/components/ai/ModelsSection";
import { ProvidersSection } from "@/components/ai/ProvidersSection";

export function AITab() {
  // Consume the one-shot settingsRequest exactly once on mount. If the user
  // arrived via "Add provider" from a feature surface, open the provider
  // editor automatically.
  const initialRequest = useAppStore.getState().settingsRequest;
  const setSettingsRequest = useAppStore((s) => s.setSettingsRequest);

  const [autoOpenProviderEditor, setAutoOpenProviderEditor] = useState(
    initialRequest === "ai-add-provider",
  );

  useEffect(() => {
    if (initialRequest !== null) setSettingsRequest(null);
    // Intentional: run once on mount.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return (
    <>
      <ProvidersSection
        autoOpenEditor={autoOpenProviderEditor}
        onAutoOpenConsumed={() => setAutoOpenProviderEditor(false)}
      />
      <Separator />
      <ModelsSection />
    </>
  );
}
