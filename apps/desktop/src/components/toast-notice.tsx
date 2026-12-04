import { toast, type ExternalToast } from "sonner";
import { Notice, type NoticeProps } from "@/components/Notice";

/// Shows a Notice as a toast that stays until closed, the plain way to report
/// an error from a click. Running the action closes the toast first, so a
/// repeat failure shows afresh.
export function toastNotice(
  notice: Omit<NoticeProps, "onDismiss">,
  options: ExternalToast & { id: string },
) {
  const { action } = notice;
  const close = () => toast.dismiss(options.id);
  toast.custom(
    () => (
      <div className="w-(--width) rounded-lg bg-popover text-popover-foreground shadow-lg">
        <Notice
          {...notice}
          action={
            action && {
              label: action.label,
              run: () => {
                close();
                return action.run();
              },
            }
          }
          onDismiss={close}
        />
      </div>
    ),
    { duration: Infinity, ...options },
  );
}
