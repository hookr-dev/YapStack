import { useState } from "react";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { ConnectFlow, type ConnectRequest } from "./ConnectFlow";
import { ProvidersList } from "./ProvidersList";

/** Settings → AI → Providers: the list, with Connect in a dialog. */
export function ProvidersSection() {
  const [connecting, setConnecting] = useState<ConnectRequest | null>(null);
  const close = () => setConnecting(null);

  return (
    <div data-setting-id="providers" className="space-y-2">
      <div>
        <h4 className="text-[11px] font-medium uppercase text-muted-foreground">Providers</h4>
        <p className="text-[11px] text-muted-foreground">
          The AI services and local servers YapStack can use.
        </p>
      </div>
      <ProvidersList onConnect={setConnecting} />
      <Dialog open={connecting !== null} onOpenChange={(open) => !open && close()}>
        <DialogContent className="max-w-md">
          {connecting && (
            <ConnectFlow
              request={connecting}
              onDone={close}
              onCancel={close}
              Title={DialogTitle}
              Description={DialogDescription}
            />
          )}
        </DialogContent>
      </Dialog>
    </div>
  );
}
