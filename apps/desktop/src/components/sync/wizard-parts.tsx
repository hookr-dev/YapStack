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

/** A code the person has to read or copy, set large in the middle of its own box. */
export function CodeBlock({
  label,
  code,
  footnote,
}: {
  label: ReactNode;
  code: string;
  footnote?: ReactNode;
}) {
  return (
    <div className="rounded-lg border bg-muted/40 p-3 text-center">
      <div className="mb-1 text-2xs text-muted-foreground">{label}</div>
      {/* A recovery code breaks after its fourth group, so its two lines line up. */}
      <p className="mx-auto w-fit max-w-[22ch] text-left font-mono text-base tracking-wide select-text">
        {code}
      </p>
      {footnote && <p className="mt-1.5 text-2xs text-muted-foreground">{footnote}</p>}
    </div>
  );
}
