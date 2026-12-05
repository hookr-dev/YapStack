import { Separator } from "@/components/ui/separator";
import { Diagnostics } from "./Diagnostics";
import { SpeechDetails } from "./SpeechDetails";

/// Settings › Advanced: the technical truth, kept out of the default views.
export function AdvancedTab() {
  return (
    <div className="max-w-3xl space-y-5">
      <Diagnostics />
      <Separator />
      <section aria-labelledby="speech-details-heading" className="space-y-3">
        <h3 id="speech-details-heading" className="text-sm font-medium">
          Speech details
        </h3>
        <SpeechDetails />
      </section>
    </div>
  );
}
