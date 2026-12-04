import { useId, type ReactNode } from "react";
import { Label } from "@/components/ui/label";
import { cn } from "@/lib/utils";

/// A titled run of setting rows. Whitespace, not a box, sets it apart. `id`
/// is the search index id when the whole section is one indexed row.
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
  return (
    <section
      data-setting-id={id}
      aria-labelledby={title ? headingId : undefined}
      className={cn("mt-6.5", title ? "first:mt-2.5" : "first:mt-0", className)}
    >
      {title && (
        <h3
          id={headingId}
          className="mb-0.5 flex items-baseline gap-2 font-medium text-muted-foreground"
        >
          {title}
          {description && <span className="text-2xs font-normal">{description}</span>}
        </h3>
      )}
      {children}
      {footer && (
        <div className="mt-1.5 flex flex-wrap items-center gap-2 text-2xs/3.5 text-muted-foreground">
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
      className={cn("flex min-h-8.5 items-start gap-5 py-2", inset && "pl-5", className)}
    >
      <div className="min-w-0 flex-1 pt-0.5">
        <div className="flex items-center gap-1">
          {htmlFor ? (
            <Label
              htmlFor={htmlFor}
              className="text-body leading-(--text-body--line-height) font-normal"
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
      {control && <div className="flex min-h-5.5 flex-none items-center gap-2">{control}</div>}
    </div>
  );
}

/// The muted 11px line under a setting's label.
export function SettingDescription({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  return (
    <div className={cn("mt-0.5 max-w-[58ch] text-2xs/3.5 text-pretty text-muted-foreground", className)}>
      {children}
    </div>
  );
}
