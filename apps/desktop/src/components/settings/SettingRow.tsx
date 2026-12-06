import { createContext, useContext, useId, type ReactNode } from "react";
import { Label } from "@/components/ui/label";
import { cn } from "@/lib/utils";

/// Set inside a section's card, so a section nested in it draws no card of
/// its own.
const InSectionCard = createContext(false);

/// A hairline between each row and the next, except above a dependent row.
const DIVIDED = "[&>*+*:not([data-inset])]:rounded-none [&>*+*:not([data-inset])]:border-t";

/// A titled group of setting rows: the heading sits above a card that holds
/// the rows, with a hairline between each row and the next. A dependent
/// (`inset`) row stays joined to the row above it. A section nested in
/// another one is a titled run inside the outer card. `id` is the search
/// index id when the whole section is one indexed row.
export function SettingsSection({
  id,
  title,
  description,
  footer,
  className,
  children,
}: {
  id?: string;
  title?: ReactNode;
  description?: ReactNode;
  footer?: ReactNode;
  className?: string;
  children: ReactNode;
}) {
  const headingId = useId();
  const nested = useContext(InSectionCard);
  return (
    <section
      data-setting-id={id}
      aria-labelledby={title ? headingId : undefined}
      className={cn(nested ? "pt-3" : "mt-8 first:mt-0", className)}
    >
      {title && (
        <div className={nested ? "mb-0.5" : "mb-2 px-1"}>
          <h3 id={headingId} className="flex items-center gap-1 font-semibold">
            {title}
          </h3>
          {description && (
            <p className="mt-0.5 max-w-[60ch] text-xs/4 text-pretty text-muted-foreground">
              {description}
            </p>
          )}
        </div>
      )}
      {nested ? (
        <div className={DIVIDED}>{children}</div>
      ) : (
        <div data-settings-card className={cn("overflow-clip rounded-lg border bg-card px-4", DIVIDED)}>
          <InSectionCard.Provider value>{children}</InSectionCard.Provider>
        </div>
      )}
      {footer && (
        <div className={cn("mt-2 flex flex-wrap items-center gap-2 text-xs/4 text-muted-foreground", nested ? "pb-3" : "px-1")}>
          {footer}
        </div>
      )}
    </section>
  );
}

/// One setting: its label and description on the left, its control on the
/// right, sized to its content. `id` is the row's search index id.
export function SettingRow({
  id,
  label,
  htmlFor,
  aside,
  description,
  control,
  inset,
  className,
  children,
}: {
  id?: string;
  label: ReactNode;
  htmlFor?: string;
  /// Sits right after the label, e.g. an info button.
  aside?: ReactNode;
  description?: ReactNode;
  control?: ReactNode;
  inset?: boolean;
  className?: string;
  children?: ReactNode;
}) {
  return (
    <div
      data-setting-id={id}
      data-inset={inset || undefined}
      className={cn("flex min-h-12 items-start gap-6 py-3", inset && "-mt-1.5 pl-5", className)}
    >
      <div className="min-w-0 flex-1 pt-0.5">
        <div className="flex items-center gap-1">
          {htmlFor ? (
            <Label
              htmlFor={htmlFor}
              className="text-sm/5 font-normal"
            >
              {label}
            </Label>
          ) : (
            label
          )}
          {aside}
        </div>
        {description && <SettingDescription>{description}</SettingDescription>}
        {children}
      </div>
      {control && <div className="flex min-h-6 flex-none items-center gap-2">{control}</div>}
    </div>
  );
}

/// The muted 12px line under a setting's label.
export function SettingDescription({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  return (
    <div className={cn("mt-0.5 max-w-[60ch] text-xs/4 text-pretty text-muted-foreground", className)}>
      {children}
    </div>
  );
}
