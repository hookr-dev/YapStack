/** Build-time OG image per page: /og/<path>.png (see lib/og.ts). */
import type { APIRoute, GetStaticPaths } from "astro";
import { allEntries, COLLECTION_LABEL, type CollectionName } from "../../lib/content";
import { ogSlug, renderOg, type OgInput } from "../../lib/og";

export const getStaticPaths = (async () => {
  const pages: { params: { slug: string }; props: OgInput }[] = [
    { params: { slug: "home" }, props: { heading: "Meeting notes and dictation that stay on your computer", sub: "Record, transcribe and dictate on-device. No bots, no YapStack account." } },
  ];
  const seen = new Set(["home"]);
  for (const e of await allEntries()) {
    const slug = ogSlug(e.data.path);
    if (seen.has(slug) || slug === "404") continue;
    seen.add(slug);
    const section = COLLECTION_LABEL[e.collection as CollectionName] || undefined;
    pages.push({ params: { slug }, props: { heading: e.data.h1, sub: e.data.summary, section } });
  }
  if (!seen.has("changelog")) pages.push({ params: { slug: "changelog" }, props: { heading: "Changelog", sub: "What changed in each YapStack release." } });
  return pages;
}) satisfies GetStaticPaths;

export const GET: APIRoute = async ({ props }) => {
  const png = await renderOg(props as OgInput);
  return new Response(new Uint8Array(png), { headers: { "Content-Type": "image/png" } });
};
