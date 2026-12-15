import { useEffect, useRef, type ReactNode } from "react";

/** The big icon at the top of a setup step. */
export function StepIcon({ children }: { children: ReactNode }) {
  return (
    <div className="mb-4 flex h-12 w-12 items-center justify-center rounded-full bg-primary/10 text-primary [&>svg]:h-6 [&>svg]:w-6">
      {children}
    </div>
  );
}

/** Takes focus when a step arrives with nothing focused in it, so the new step is read out
 *  and Tab starts from its top. */
export function StepHeading({ title, children }: { title: string; children?: ReactNode }) {
  const ref = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    const step = ref.current?.closest("[data-wizard-step]");
    if (!step?.contains(document.activeElement)) ref.current?.focus();
  }, []);
  return (
    <>
      <h2
        ref={ref}
        tabIndex={-1}
        className={`text-lg font-semibold outline-none ${children ? "mb-0.5" : "mb-6"}`}
      >
        {title}
      </h2>
      {children && <p className="mb-6 text-sm text-pretty text-muted-foreground">{children}</p>}
    </>
  );
}
