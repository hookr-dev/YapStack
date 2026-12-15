import { useEffect, useState } from "react";
import { toast } from "sonner";
import type { ModelRef, SlotModelChoice } from "@/lib/ai";
import { listChatContextModelRefs } from "@/lib/db";
import { useAppStore } from "@/stores/appStore";

/** Why a name is refused when only stored choices still use it. */
export const REMOVED_NAME_IN_USE = "Model choices still use this name for a provider you removed.";

/** Every model choice stored on this device, or null until the chats' are read. */
export function useStoredChoices(): (SlotModelChoice | null)[] | null {
  const aiConfig = useAppStore((s) => s.settings.aiConfig);
  const dictationSlots = useAppStore((s) => s.settings.dictation.slots);
  const insightSlots = useAppStore((s) => s.settings.insights.slots);
  const [chats, setChats] = useState<ModelRef[] | null>(null);
  useEffect(() => {
    listChatContextModelRefs().then(setChats, (e: unknown) =>
      toast.error(`Couldn't read your chats' models: ${e instanceof Error ? e.message : String(e)}`),
    );
  }, []);
  return (
    chats && [
      aiConfig.defaultModel,
      ...Object.values(aiConfig.usageDefaults),
      ...(aiConfig.favorites ?? []),
      ...dictationSlots.map((s) => s.model),
      ...insightSlots.map((s) => s.model),
      ...chats,
    ]
  );
}
