import { useAppStore } from "@/stores/appStore";
import { PROVIDER_KINDS, type AIProviderKind, type Provider } from "@/lib/ai";
import { cn } from "@/lib/utils";
import { PROVIDER_MARKS, monogramLetter, providerGlyphs, type ProviderGlyph } from "./providerMarks";

/** The glyph for a kind and account label: the provider's own when it exists here, else the kind's. */
function glyphFor(providers: Provider[], kind: AIProviderKind, label?: string): ProviderGlyph {
  const provider = label === undefined ? undefined : providers.find((p) => p.kind === kind && p.label === label);
  if (provider) return providerGlyphs(providers).get(provider.id)!;
  return PROVIDER_MARKS[kind] ? { mark: kind } : { monogram: monogramLetter(label ?? PROVIDER_KINDS[kind].name) };
}

/**
 * A provider's logo mark, or its monogram tile, in the current text colour.
 * Pass the account label to tell two accounts of one kind apart; without it
 * the kind's own mark is drawn (the Connect rows).
 */
export function ProviderMark({
  kind,
  label,
  className,
}: {
  kind: AIProviderKind;
  label?: string;
  className?: string;
}) {
  const providers = useAppStore((s) => s.settings.aiConfig.providers);
  return <GlyphView glyph={glyphFor(providers, kind, label)} className={className} />;
}

export function GlyphView({ glyph, className }: { glyph: ProviderGlyph; className?: string }) {
  if ("mark" in glyph) {
    return (
      <svg
        viewBox="0 0 24 24"
        fill="currentColor"
        fillRule="evenodd"
        aria-hidden
        className={cn("size-3.5 shrink-0", className)}
      >
        {PROVIDER_MARKS[glyph.mark]!.map((p, i) => (
          <path key={i} d={p.d} fillOpacity={p.opacity} />
        ))}
      </svg>
    );
  }
  // A key-shaped tile: a rounded square with a heavier bottom edge.
  return (
    <span
      aria-hidden
      className={cn(
        "inline-flex size-3.5 shrink-0 items-center justify-center rounded-[3px] border border-b-2 border-current text-[11px] leading-none font-semibold",
        glyph.monogram.length > 1 && "w-auto px-0.5",
        className,
      )}
    >
      {glyph.monogram}
    </span>
  );
}
