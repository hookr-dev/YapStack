/**
 * llms.txt (https://llmstxt.org) and llms-full.txt, generated from the
 * content collections. The full file carries each page's markdown body with
 * the MDX components turned back into plain markdown.
 */
import { SITE } from "../config/site";
import { home } from "../data/home";
import { loadAll, type AnyEntry, type CollectionName } from "./content";
import { abs } from "./seo";

const SECTIONS: { collection: CollectionName; title: string }[] = [
  { collection: "features", title: "Features" },
  { collection: "platforms", title: "Platforms" },
  { collection: "useCases", title: "Use cases" },
  { collection: "alternatives", title: "Comparisons" },
  { collection: "guides", title: "Guides" },
  { collection: "pages", title: "Project and policies" },
];

const skip = (e: AnyEntry) => e.data.noindex || e.data.path === "/404/";

const attr = (tag: string, name: string) => tag.match(new RegExp(`\\b${name}=(?:"([^"]*)"|'([^']*)')`))?.slice(1).find(Boolean);

/** MDX body -> plain markdown: components become text, imports/exports vanish. */
export function mdxToMarkdown(entry: AnyEntry): string {
  let md = entry.body ?? "";
  md = md.replace(/^(import|export)\s.*$/gm, "");
  md = md.replace(/<Kbd\b[^>]*\/>/g, (t) => [attr(t, "mac"), attr(t, "win")].filter(Boolean).join(" / "));
  md = md.replace(/<Screenshot\b[^>]*\/>/g, (t) => {
    const c = attr(t, "caption");
    return c ? `*Screenshot: ${c}*` : "";
  });
  md = md.replace(/<Demo\b[^>]*\/>/g, (t) => {
    const c = attr(t, "caption");
    return c ? `*${c}*` : "";
  });
  md = md.replace(/<Callout\b([^>]*)>([\s\S]*?)<\/Callout>/g, (_, a: string, inner: string) => {
    const title = attr(a, "title");
    const lines = inner.trim().split("\n");
    return [title ? `> **${title}**` : null, ...lines.map((l) => `> ${l}`)].filter((x) => x !== null).join("\n");
  });
  md = md.replace(/<FeatureLinks\b[^>]*\/>/g, (t) => {
    const paths = [...t.matchAll(/"(\/[^"]*\/)"/g)].map((m) => `- ${abs(m[1]!)}`);
    return paths.length ? `Related:\n${paths.join("\n")}` : "";
  });
  md = md.replace(/<CompareTable\s*\/>/g, () => {
    const d = entry.data as { competitor?: string; comparison?: { row: string; yapstack: string; competitor: string }[] };
    if (!d.comparison?.length) return "";
    const esc = (s: string) => s.replace(/\|/g, "\\|");
    return [`| | YapStack | ${d.competitor} |`, "| --- | --- | --- |", ...d.comparison.map((r) => `| ${esc(r.row)} | ${esc(r.yapstack)} | ${esc(r.competitor)} |`)].join("\n");
  });
  md = md.replace(/<Download\s*\/>/g, `Download: ${SITE.releases}`);
  // Markdown links to internal paths become absolute.
  md = md.replace(/\]\((\/[^)\s]*)\)/g, (_, p: string) => `](${abs(p)})`);
  return md.replace(/\n{3,}/g, "\n\n").trim();
}

export async function llmsTxt(): Promise<string> {
  const all = await loadAll();
  const out = [`# ${SITE.name}`, "", `> ${SITE.summary}`, ""];
  out.push(
    "YapStack is in alpha. It is free, licensed AGPL-3.0-only, and has no paid tier. Downloads (macOS .dmg, Windows x64 .exe) are on GitHub Releases.",
    "",
    `- [Home](${abs("/")}): what YapStack does, in one page`,
    `- [Download](${SITE.releases}): latest release on GitHub`,
    `- [Source code](${SITE.repo}): GitHub repository`,
    `- [Changelog](${abs("/changelog/")}): what changed in each release`,
    `- [Full text](${abs("/llms-full.txt")}): every page of this site in one file`,
    "",
  );
  for (const s of SECTIONS) {
    const list = all[s.collection].filter((e) => !skip(e));
    if (!list.length) continue;
    out.push(`## ${s.title}`, "");
    for (const e of list) out.push(`- [${e.data.navLabel}](${abs(e.data.path)}): ${e.data.summary}`);
    out.push("");
  }
  return out.join("\n");
}

/** The homepage is not a content entry: its copy lives in data/home.ts. */
function homeMarkdown(): string[] {
  const out = ["---", "", `# ${home.hero.headline}`, "", `URL: ${abs("/")}`, "", home.hero.subhead, "", home.worksWith.line, ""];
  for (const c of home.chapters) {
    out.push(`## ${c.title}`, "", c.body, "", ...c.points.map((p) => `- ${p}`), "");
  }
  out.push("## FAQ", "");
  for (const f of home.faq) out.push(`**${f.q}**`, "", f.a, "");
  return out;
}

export async function llmsFullTxt(): Promise<string> {
  const all = await loadAll();
  const out = [`# ${SITE.name}`, "", `> ${SITE.summary}`, "", ...homeMarkdown()];
  for (const s of SECTIONS) {
    for (const e of all[s.collection].filter((x) => !skip(x))) {
      const d = e.data;
      out.push("---", "", `# ${d.h1}`, "", `URL: ${abs(d.path)}`, "", d.lede, "", mdxToMarkdown(e), "");
      if (d.faq?.length) {
        out.push("## FAQ", "");
        for (const f of d.faq) out.push(`**${f.q}**`, "", f.a, "");
      }
    }
  }
  return out.join("\n");
}
