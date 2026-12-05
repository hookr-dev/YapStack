import { useState, type MouseEvent } from "react";
import { useAppStore } from "@/stores/appStore";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { PresenceChip } from "@/components/PresenceChip";
import {
  StatusCard,
  type StatusCardDestination,
} from "@/components/StatusCard";
import { useShellPresence } from "@/hooks/useShellPresence";

/// The title-bar status item: the presence chip, which opens the status
/// card. ⌥-click (Alt-click on Windows) skips the card and opens Diagnostics.
export function StatusItem() {
  const presence = useShellPresence();
  const [open, setOpen] = useState(false);
  const navigateTo = useAppStore((s) => s.navigateTo);
  const setSettingsRequest = useAppStore((s) => s.setSettingsRequest);

  const openSettings = (destination: StatusCardDestination) => {
    setOpen(false);
    setSettingsRequest(destination);
    navigateTo("settings");
  };

  // Runs before the trigger's own toggle; preventDefault skips that toggle,
  // so an ⌥-click never opens the card on its way to Diagnostics.
  const onTriggerClick = (e: MouseEvent) => {
    if (!e.altKey) return;
    e.preventDefault();
    openSettings("diagnostics");
  };

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild onClick={onTriggerClick}>
        <PresenceChip presence={presence} />
      </PopoverTrigger>
      <PopoverContent className="w-auto overflow-hidden p-0" align="end">
        <StatusCard presence={presence} onOpenSettings={openSettings} />
      </PopoverContent>
    </Popover>
  );
}
