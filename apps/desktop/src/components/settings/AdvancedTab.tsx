import { useAppStore } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  AlertDialogTrigger,
} from "@/components/ui/alert-dialog";
import { toast } from "sonner";
import { Diagnostics } from "./Diagnostics";
import { SettingRow, SettingsSection } from "./SettingRow";
import { SpeechDetails } from "./SpeechDetails";

/// Settings › Advanced: the technical truth, kept out of the default views,
/// and the destructive data actions, kept away from everyday settings.
export function AdvancedTab() {
  return (
    <>
      <SettingsSection id="speech-details" title="Speech details">
        <SpeechDetails />
      </SettingsSection>
      <Diagnostics />
      <YourData />
    </>
  );
}

function YourData() {
  const clearAllSessions = useAppStore((s) => s.clearAllSessions);
  return (
    <SettingsSection title="Your data">
      <SettingRow
        id="clear-all-sessions"
        label="Delete all sessions"
        description="Permanently deletes every session and transcript."
        control={
          <AlertDialog>
            <AlertDialogTrigger asChild>
              <Button variant="secondary" size="compact">
                Delete all…
              </Button>
            </AlertDialogTrigger>
            <AlertDialogContent>
              <AlertDialogHeader>
                <AlertDialogTitle>Delete all sessions?</AlertDialogTitle>
                <AlertDialogDescription>
                  This can't be undone.
                </AlertDialogDescription>
              </AlertDialogHeader>
              <AlertDialogFooter>
                <AlertDialogCancel>Cancel</AlertDialogCancel>
                <AlertDialogAction
                  className="bg-destructive text-white hover:bg-destructive/90"
                  onClick={() => {
                    clearAllSessions();
                    toast.success("All sessions cleared");
                  }}
                >
                  Delete all
                </AlertDialogAction>
              </AlertDialogFooter>
            </AlertDialogContent>
          </AlertDialog>
        }
      />
    </SettingsSection>
  );
}
