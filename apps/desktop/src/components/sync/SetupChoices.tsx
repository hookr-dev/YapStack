import { ChevronRight, CloudUpload, KeyRound, Link2, type LucideIcon } from "lucide-react";

export const SETUP_QUESTION = "Do you already use YapStack on another device?";

/// Whether this computer joins an account that already exists, with a code from a device on
/// it or with the password, or starts one.
export type SetupPath = "pair" | "join" | "create";

const CHOICES: { path: SetupPath; icon: LucideIcon; title: string; detail: string }[] = [
  {
    path: "pair",
    icon: Link2,
    title: "Yes, with a code",
    detail: "Make one on that device under Settings > Sync > Add device.",
  },
  {
    path: "join",
    icon: KeyRound,
    title: "Yes, with the password",
    detail: "Sign in to the account that device syncs with.",
  },
  {
    path: "create",
    icon: CloudUpload,
    title: "No, set up sync",
    detail: "Create an account on a Relay, a small server you run.",
  },
];

/// The two answers to `SETUP_QUESTION`, as rows for a settings card.
export function SetupChoices({ onChoose }: { onChoose: (path: SetupPath) => void }) {
  return CHOICES.map(({ path, icon: Icon, title, detail }) => (
    <div key={path} className="-mx-4">
      <button
        type="button"
        onClick={() => onChoose(path)}
        className="flex min-h-16 w-full items-center gap-4 px-4 py-3 text-left outline-none transition-colors duration-(--duration-state) ease-(--ease-state) hover:bg-accent/60 focus-visible:ring-[3px] focus-visible:ring-ring/50 focus-visible:ring-inset"
      >
        <Icon className="size-5 shrink-0 text-muted-foreground" aria-hidden />
        <span className="min-w-0 flex-1">
          <span className="block font-medium">{title}</span>
          <span className="mt-0.5 block text-xs/4 text-pretty text-muted-foreground">{detail}</span>
        </span>
        <ChevronRight className="size-4 shrink-0 text-muted-foreground" aria-hidden />
      </button>
    </div>
  ));
}
