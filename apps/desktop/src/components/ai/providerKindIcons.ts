import { Cpu, Network, Server, Sparkles, SquareTerminal, AppWindow, type LucideIcon } from "lucide-react";
import type { AIProviderKind } from "@/lib/ai";

export const PROVIDER_KIND_ICONS: Record<AIProviderKind, LucideIcon> = {
  openai: Sparkles,
  openrouter: Network,
  ollama: Cpu,
  lmstudio: AppWindow,
  llamacpp: SquareTerminal,
  custom: Server,
};
