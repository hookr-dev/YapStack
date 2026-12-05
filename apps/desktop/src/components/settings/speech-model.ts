import type { ParakeetModelInfoDto, ParakeetVariantDto } from "@/lib/tauri";

/// Decimal units, like the download.
export function formatModelSize(bytes: number): string {
  return bytes >= 1_000_000_000
    ? `${(bytes / 1_000_000_000).toFixed(1)} GB`
    : `${Math.round(bytes / 1_000_000)} MB`;
}

/// The model this host should run: the CoreML model where the backend offers
/// it (Apple silicon), otherwise the selected one.
export function recommendedModel(
  models: ParakeetModelInfoDto[],
  selected: ParakeetVariantDto,
): ParakeetModelInfoDto | undefined {
  return (
    models.find((m) => m.variant === "TdtV3CoreMl") ??
    models.find((m) => m.variant === selected)
  );
}
