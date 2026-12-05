import { useState } from "react";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { SettingsSection } from "@/components/settings/SettingRow";
import { ConnectFlow, type ConnectRequest } from "./ConnectFlow";
import { ProvidersList } from "./ProvidersList";

/** Settings → AI → Providers: the list, with Connect in a dialog. */
export function ProvidersSection() {
  const [connecting, setConnecting] = useState<ConnectRequest | null>(null);
  const close = () => setConnecting(null);

  return (
    <>
      <SettingsSection
        id="providers"
        title="Providers"
        description="The AI services and local servers YapStack can use."
      >
        <ProvidersList onConnect={setConnecting} />
      </SettingsSection>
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
    </>
  );
}
