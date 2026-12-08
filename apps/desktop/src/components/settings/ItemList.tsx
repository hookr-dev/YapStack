import {
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type ComponentProps,
  type ReactNode,
} from "react";
import { ChevronDown, Trash2 } from "lucide-react";
import { Button, buttonVariants } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { cn } from "@/lib/utils";
import { SettingDescription, SettingRow } from "./SettingRow";

/// Item editors are dense, so the controls in their well are 12px (owner,
/// 2026-12-05); the shared primitives stay 14px everywhere else. Important,
/// because each primitive sets its own size under its own data attribute.
const ITEM_EDITOR_CONTROLS = [
  "[&_[data-slot=input]]:text-xs!",
  "[&_[data-slot=select-trigger]]:text-xs!",
  "[&_[data-slot=button]]:text-xs!",
  "[&_[data-slot=segmented-control]]:text-xs!",
  "[&_[data-slot=model-picker-trigger]]:text-xs!",
].join(" ");

/// One item of a settings list: a row that opens its editor in place. The row
/// shows the name, a one-line summary and a trailing hint (a shortcut, a
/// badge); the open editor sits in a muted well under it. The row's hover fill
/// and the well run edge to edge across the card's padding, and the card clips
/// them to its corners.
export function ItemRow({
  id,
  name,
  summary,
  trailing,
  trailingText,
  open,
  onToggle,
  children,
}: {
  id: string;
  name: string;
  summary: string;
  trailing?: ReactNode;
  /** What `trailing` says, for screen readers (it may be key caps). */
  trailingText?: string;
  open: boolean;
  onToggle: (id: string) => void;
  children: ReactNode;
}) {
  const panelId = `${useId()}-panel`;
  const itemRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (open) itemRef.current?.scrollIntoView?.({ block: "nearest" });
  }, [open]);

  return (
    <div ref={itemRef} data-item-id={id}>
      <div className="-mx-4">
        <button
          type="button"
          data-item-header={id}
          aria-expanded={open}
          aria-controls={panelId}
          aria-label={`Edit ${name}`}
          aria-description={trailingText ? `${summary} · ${trailingText}` : summary}
          onClick={() => onToggle(id)}
          className="flex min-h-16 w-full items-center gap-4 px-4 py-3 text-left outline-none transition-colors duration-(--duration-state) ease-(--ease-state) hover:bg-accent/60 focus-visible:ring-[3px] focus-visible:ring-ring/50 focus-visible:ring-inset"
        >
          <span className="min-w-0 flex-1">
            <span className="block truncate font-medium">{name}</span>
            <span className="mt-0.5 block truncate text-xs/4 text-muted-foreground">{summary}</span>
          </span>
          {trailing}
          <ChevronDown
            aria-hidden
            className={cn(
              "size-4 shrink-0 text-muted-foreground transition-transform duration-(--duration-state) ease-(--ease-state)",
              open && "rotate-180",
            )}
          />
        </button>
      </div>
      {open && (
        <div
          id={panelId}
          role="group"
          aria-label={`${name} settings`}
          className={cn("-mx-4 bg-muted/50 px-4 py-1.5", ITEM_EDITOR_CONTROLS)}
        >
          {children}
        </div>
      )}
    </div>
  );
}

/// A field in an item editor: a settings row at the editor's tighter rhythm.
/// `field` names it for Settings search to land on.
export function ItemField({
  field,
  className,
  ...props
}: ComponentProps<typeof SettingRow> & { field?: string }) {
  return (
    <div data-item-field={field}>
      <SettingRow {...props} className={cn("min-h-0 py-2", className)} />
    </div>
  );
}

/// An item's name. It selects its text once when the item was just added, and
/// an emptied name goes back to what it was when the field lost focus.
export function ItemNameField({
  value,
  fallback,
  description,
  autoFocus,
  onFocused,
  onChange,
}: {
  value: string;
  /** The name to keep when there was none to go back to. */
  fallback: string;
  description?: ReactNode;
  autoFocus: boolean;
  onFocused: () => void;
  onChange: (name: string) => void;
}) {
  const id = useId();
  const ref = useRef<HTMLInputElement>(null);
  const before = useRef(value);

  useEffect(() => {
    if (!autoFocus) return;
    ref.current?.focus();
    ref.current?.select();
    onFocused();
  }, [autoFocus, onFocused]);

  return (
    <ItemField
      field="name"
      label={
        <Label htmlFor={id} className="text-sm/5 font-normal">
          Name
        </Label>
      }
      description={description}
      control={
        <Input
          ref={ref}
          id={id}
          density="compact"
          value={value}
          onFocus={() => {
            before.current = value;
          }}
          onChange={(e) => onChange(e.target.value)}
          onBlur={(e) => {
            const next = e.currentTarget.value.trim() || before.current.trim() || fallback;
            if (next !== value) onChange(next);
          }}
          className="w-48"
        />
      }
    />
  );
}

/// An item's prompt: captioned, 12px, three lines that grow to a capped
/// height and then scroll.
export function ItemPromptField({
  label = "Instructions",
  value,
  placeholder,
  hint,
  onChange,
}: {
  label?: string;
  value: string;
  placeholder: string;
  hint?: ReactNode;
  onChange: (value: string) => void;
}) {
  const id = useId();
  const ref = useRef<HTMLTextAreaElement>(null);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${el.scrollHeight + el.offsetHeight - el.clientHeight}px`;
  }, [value]);

  return (
    <div data-item-field="prompt" className="py-2">
      <Label htmlFor={id} className="text-xs/4 font-normal text-muted-foreground">
        {label}
      </Label>
      <Textarea
        ref={ref}
        id={id}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        placeholder={placeholder}
        rows={3}
        className="mt-1.5 max-h-32 min-h-0 resize-none overflow-y-auto rounded-sm bg-card px-2 py-1.5 text-xs/5 shadow-none focus-visible:border-foreground/35 focus-visible:ring-0"
      />
      {hint && <SettingDescription className="mt-1">{hint}</SettingDescription>}
    </div>
  );
}

/// The last line of an item editor: "Delete <noun>", confirmed in an in-app
/// dialog. `disabledReason` blocks the delete and says why.
export function ItemDeleteButton({
  name,
  noun,
  consequence,
  disabledReason,
  onConfirm,
}: {
  name: string;
  noun: string;
  consequence: ReactNode;
  disabledReason?: string;
  onConfirm: () => void;
}) {
  const [open, setOpen] = useState(false);
  const confirmed = useRef(false);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const hintId = useId();

  return (
    <div className="flex items-center gap-3 pt-2 pb-1.5">
      <Button
        ref={buttonRef}
        variant="inline-destructive"
        size="compact"
        className="-ml-0.5 px-0"
        disabled={!!disabledReason}
        aria-describedby={disabledReason ? hintId : undefined}
        onClick={() => setOpen(true)}
      >
        <Trash2 />
        Delete {noun}
      </Button>
      {disabledReason && (
        <SettingDescription className="mt-0">
          <span id={hintId}>{disabledReason}</span>
        </SettingDescription>
      )}
      <AlertDialog open={open} onOpenChange={setOpen}>
        <AlertDialogContent
          onCloseAutoFocus={(e) => {
            // Kept: back to Delete. Deleted: its button is gone and the list
            // already moved focus to the neighbouring item.
            e.preventDefault();
            if (!confirmed.current) buttonRef.current?.focus();
            confirmed.current = false;
          }}
        >
          <AlertDialogHeader>
            <AlertDialogTitle>Delete “{name}”?</AlertDialogTitle>
            <AlertDialogDescription>{consequence}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>Cancel</AlertDialogCancel>
            <AlertDialogAction
              className={buttonVariants({ variant: "destructive" })}
              onClick={() => {
                confirmed.current = true;
                onConfirm();
              }}
            >
              Delete {noun}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
