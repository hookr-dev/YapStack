import { Network, Server, Sparkles, type LucideIcon } from "lucide-react";
import type { AIProviderKind } from "@/lib/ai";

export const PROVIDER_KIND_ICONS: Record<AIProviderKind, LucideIcon> = {
  openai: Sparkles,
  openrouter: Network,
  custom: Server,
};
