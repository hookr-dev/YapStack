import { Separator } from "@/components/ui/separator";
import { ModelsSection } from "@/components/ai/ModelsSection";
import { ProvidersSection } from "@/components/ai/ProvidersSection";

export function AITab() {
  return (
    <>
      <ProvidersSection />
      <Separator />
      <ModelsSection />
    </>
  );
}
