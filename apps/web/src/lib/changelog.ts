/**
 * Reads the repo CHANGELOG.md (Keep a Changelog format) at build time and
 * splits it into releases. [Unreleased] keeps CHANGELOG.md's own name and is
 * left out when it has no entries (as it does right after a release is cut).
 */
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { marked } from "marked";
import { SITE } from "../config/site";

export interface Release {
  id: string;
  /** "Unreleased" or the version, e.g. "1.0.0-alpha.12". */
  name: string;
  version?: string;
  date?: string;
  unreleased: boolean;
  githubUrl?: string;
  /** Rendered HTML of the release body (### sections and their lists). */
  html: string;
  /** "### Added" etc., in order, with ids for the on-page TOC. */
  sections: { id: string; title: string }[];
}

/** Astro runs with apps/web as cwd (pnpm --filter / the package scripts). */
const CHANGELOG_PATH = resolve(process.cwd(), "../../CHANGELOG.md");

const slug = (s: string) =>
  s
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-|-$/g, "");

/** Site-relative URLs for docs that live in the repo, so links don't 404 on yapstack.app. */
function absolutizeRepoLinks(md: string) {
  return md.replace(/\]\((?!https?:|#|mailto:)([^)\s]+)\)/g, (_, href: string) => `](${SITE.repo}/blob/main/${href.replace(/^\.\//, "")})`);
}

export function loadReleases(): Release[] {
  let raw: string;
  try {
    raw = readFileSync(CHANGELOG_PATH, "utf8");
  } catch {
    console.warn("[changelog] CHANGELOG.md not found; rendering an empty changelog.");
    return [];
  }
  // Drop trailing link reference definitions ("[1.0.0]: https://...").
  const body = raw.replace(/^\[[^\]]+\]:\s+\S+\s*$/gm, "");
  const chunks = body.split(/^## /m).slice(1);
  const releases = chunks.map((chunk) => {
    const nl = chunk.indexOf("\n");
    const heading = chunk.slice(0, nl).trim();
    const rest = chunk.slice(nl + 1).trim();
    const m = heading.match(/^\[?([^\]\s]+)\]?(?:\s*-\s*(\d{4}-\d{2}-\d{2}))?/);
    const label = m?.[1] ?? heading;
    const unreleased = /^unreleased$/i.test(label);
    const version = unreleased ? undefined : label.replace(/^v/, "");
    const id = unreleased ? "unreleased" : `v${slug(version!)}`;
    const sections: Release["sections"] = [];
    const renderer = new marked.Renderer();
    renderer.heading = ({ tokens, depth }) => {
      const text = marked.Parser.parseInline(tokens);
      const plain = text.replace(/<[^>]+>/g, "");
      const hid = `${id}-${slug(plain)}`;
      sections.push({ id: hid, title: plain });
      const tag = depth <= 3 ? "h3" : "h4";
      return `<${tag} id="${hid}">${text}</${tag}>`;
    };
    const html = marked.parse(absolutizeRepoLinks(rest), { renderer, async: false, gfm: true }) as string;
    return {
      id,
      name: unreleased ? "Unreleased" : version!,
      version,
      date: m?.[2],
      unreleased,
      githubUrl: version ? `${SITE.repo}/releases/tag/v${version}` : undefined,
      html,
      sections,
    };
  });
  return releases.filter((r) => !r.unreleased || r.html.trim());
}

/** Human date, e.g. "4 July 2026". */
export const formatDay = (iso: string) =>
  new Date(`${iso}T00:00:00Z`).toLocaleDateString("en-GB", { day: "numeric", month: "long", year: "numeric", timeZone: "UTC" });
