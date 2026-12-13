import { useState } from "react";
import { ChevronRight, CircleAlert, Copy, Info, X } from "lucide-react";
import { toast } from "sonner";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import { cn } from "@/lib/utils";

export const DETAILS_COPIED = "Copied. Paste it into your support message.";
export const DETAILS_COPY_FAILED =
  "Couldn't copy. Select the text and copy it yourself.";

export interface NoticeAction {
  label: string;
  /// The button stays disabled until the returned promise settles, so a
  /// double click runs the action once. Callers handle their own rejection.
  run: () => Promise<void>;
}

export interface NoticeProps {
  tone: "neutral" | "error";
  /// What happened, in the person's terms.
  title: string;
  /// What still works or was kept, in one sentence.
  body?: string;
  action?: NoticeAction;
  /// The raw message for support, collapsed behind "Details".
  details?: string | null;
  /// Shows a close button.
  onDismiss?: () => void;
}

/// The toggle that shows raw details. Goes in a `Collapsible` with [`DetailsContent`].
function DetailsTrigger() {
  return (
    <CollapsibleTrigger className="group flex items-center gap-0.5 text-2xs text-muted-foreground hover:text-foreground">
      <ChevronRight
        className="size-3 transition-transform duration-(--duration-state) ease-(--ease-state) group-data-[state=open]:rotate-90"
        aria-hidden
      />
      Details
    </CollapsibleTrigger>
  );
}

/// The raw message, selectable and with a button that copies it.
function DetailsContent({ details }: { details: string }) {
  const copyDetails = () => {
    navigator.clipboard
      .writeText(details)
      .then(() => toast.success(DETAILS_COPIED))
      .catch(() => toast.error(DETAILS_COPY_FAILED));
  };
  return (
    <CollapsibleContent className="mt-2 space-y-1.5">
      <pre className="max-h-32 overflow-auto rounded-sm bg-muted/60 px-2 py-1.5 font-mono text-2xs whitespace-pre-wrap break-words text-muted-foreground select-text">
        {details}
      </pre>
      <Button size="inline" variant="ghost" onClick={copyDetails}>
        <Copy aria-hidden />
        Copy details
      </Button>
    </CollapsibleContent>
  );
}

/// The raw message for support on its own, for places that say what happened in
/// their own layout.
export function RawDetails({ details }: { details: string }) {
  return (
    <Collapsible className="w-full min-w-0">
      <DetailsTrigger />
      <DetailsContent details={details} />
    </Collapsible>
  );
}

/// The four-part notice: what happened, what was kept, one action, and the
/// raw details behind a toggle. Neutral reads as information; error uses the
/// destructive token and is announced.
export function Notice({
  tone,
  title,
  body,
  action,
  details,
  onDismiss,
}: NoticeProps) {
  const [pending, setPending] = useState(false);
  const Icon = tone === "error" ? CircleAlert : Info;

  const runAction = () => {
    if (!action) return;
    setPending(true);
    action.run().finally(() => setPending(false));
  };

  return (
    <Alert
      role={tone === "error" ? "alert" : "status"}
      className={cn(
        "gap-y-1 px-3 py-2.5",
        onDismiss && "pr-9",
        tone === "error"
          ? "border-destructive/40 bg-destructive/5"
          : "bg-muted/40",
      )}
    >
      <Icon
        className={cn(
          "size-3.5!",
          tone === "error" ? "text-destructive" : "text-muted-foreground",
        )}
        aria-hidden
      />
      <AlertTitle className="line-clamp-none text-xs font-medium text-foreground">
        {title}
      </AlertTitle>
      {(body || action || details) && (
        <AlertDescription className="gap-2 text-xs">
          {body && <p>{body}</p>}
          {(action || details) && (
            <Collapsible className="w-full">
              <div className="flex items-center gap-3">
                {action && (
                  <Button
                    size="xs"
                    variant="outline"
                    disabled={pending}
                    onClick={runAction}
                  >
                    {action.label}
                  </Button>
                )}
                {details && (
                  <DetailsTrigger />
                )}
              </div>
              {details && (
                <DetailsContent details={details} />
              )}
            </Collapsible>
          )}
        </AlertDescription>
      )}
      {onDismiss && (
        <Button
          size="icon-xs"
          variant="ghost"
          className="absolute top-1.5 right-1.5 text-muted-foreground"
          aria-label="Dismiss"
          onClick={onDismiss}
        >
          <X aria-hidden />
        </Button>
      )}
    </Alert>
  );
}
