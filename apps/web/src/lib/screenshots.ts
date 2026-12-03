/** Absolute URLs of the optimised dark screenshots, for JSON-LD and OG. */
import { getImage } from "astro:assets";
import type { ImageMetadata } from "astro";
import { abs } from "./seo";

const files = import.meta.glob<{ default: ImageMetadata }>("../assets/screenshots/*.webp", { eager: true });

export async function screenshotUrl(name: string, theme: "dark" | "light" = "dark"): Promise<string | undefined> {
  const src = files[`../assets/screenshots/${name}-${theme}.webp`]?.default;
  if (!src) return undefined;
  const img = await getImage({ src, format: "webp", width: Math.min(1600, src.width) });
  return abs(img.src);
}
