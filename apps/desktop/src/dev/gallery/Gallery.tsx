import { useEffect } from "react";
import { Link2 } from "lucide-react";
import { TooltipProvider } from "@/components/ui/tooltip";
import { GALLERY, type GalleryState } from "./states";

const THEMES = ["light", "dark"] as const;
export type GalleryTheme = (typeof THEMES)[number];

function frameUrl(id: string, theme: GalleryTheme) {
  return `?window=gallery&state=${encodeURIComponent(id)}&theme=${theme}`;
}

/** One state, alone in its own document so its store and events can't leak
 *  into another state's. Sets `data-gallery-ready` once driven to its state and painted. */
export function GalleryFrame({ state }: { state: GalleryState }) {
  useEffect(() => {
    let live = true;
    void Promise.resolve(state.drive?.()).then(() =>
      requestAnimationFrame(() =>
        requestAnimationFrame(() => {
          if (live) document.documentElement.dataset.galleryReady = "true";
        }),
      ),
    );
    return () => {
      live = false;
    };
  }, [state]);
  return <TooltipProvider>{state.render()}</TooltipProvider>;
}

function StateRow({ state }: { state: GalleryState }) {
  return (
    <section
      id={state.id}
      data-gallery-state={state.id}
      data-width={state.width}
      data-height={state.height}
      className="grid scroll-mt-16 grid-cols-[13rem_1fr] gap-x-6 border-t border-border py-4 first:border-t-0"
    >
      <div className="min-w-0">
        <h3 className="text-sm font-medium text-foreground">{state.label}</h3>
        <a
          href={`#${state.id}`}
          className="mt-1 inline-flex items-center gap-1 font-mono text-2xs text-muted-foreground hover:text-foreground"
        >
          <Link2 className="h-3 w-3" aria-hidden />
          {state.id}
        </a>
      </div>
      <div className="flex flex-wrap gap-4">
        {THEMES.map((theme) => (
          <figure key={theme}>
            <figcaption className="mb-1 text-2xs text-muted-foreground">
              {theme === "dark" ? "Dark" : "Light"} · {state.width}×{state.height}
            </figcaption>
            <div className={theme === "dark" ? "dark" : undefined}>
              <div className="overflow-hidden rounded-md border border-border bg-muted">
                <iframe
                  title={`${state.label}, ${theme}`}
                  src={frameUrl(state.id, theme)}
                  width={state.width}
                  height={state.height}
                  loading="lazy"
                  className="block"
                />
              </div>
            </div>
          </figure>
        ))}
      </div>
    </section>
  );
}

export function GalleryIndex() {
  const count = GALLERY.reduce((n, g) => n + g.states.length, 0);
  return (
    <div className="min-h-screen bg-background text-foreground">
      <header className="sticky top-0 z-10 flex h-12 items-center gap-3 border-b border-border bg-background px-5">
        <h1 className="text-sm font-semibold">State gallery</h1>
        <p className="text-xs text-muted-foreground">
          {count} states in light and dark. Dev builds only. Fixtures live in src/dev/gallery.
        </p>
      </header>
      <div className="flex">
        <nav
          aria-label="States"
          className="sticky top-12 h-[calc(100vh-3rem)] w-56 shrink-0 overflow-y-auto border-r border-border px-3 py-4"
        >
          {GALLERY.map((group) => (
            <div key={group.title} className="mb-4">
              <p className="px-2 pb-1 text-xs font-medium text-foreground">{group.title}</p>
              <ul>
                {group.states.map((s) => (
                  <li key={s.id}>
                    <a
                      href={`#${s.id}`}
                      className="block truncate rounded px-2 py-0.5 text-xs text-muted-foreground hover:bg-muted hover:text-foreground"
                    >
                      {s.label}
                    </a>
                  </li>
                ))}
              </ul>
            </div>
          ))}
        </nav>
        <main className="min-w-0 flex-1 px-6 pb-16">
          {GALLERY.map((group) => (
            <div key={group.title} className="pt-8">
              <h2 className="pb-2 text-base font-semibold">{group.title}</h2>
              {group.states.map((s) => (
                <StateRow key={s.id} state={s} />
              ))}
            </div>
          ))}
        </main>
      </div>
    </div>
  );
}
