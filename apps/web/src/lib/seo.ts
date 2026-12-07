/**
 * JSON-LD builders. Only facts the repo documents: no ratings, reviews,
 * download counts or invented profiles.
 */
import { SITE } from "../config/site";

export type JsonLd = Record<string, unknown>;

export const abs = (path: string) => new URL(path, SITE.url).toString();

const ORG_ID = `${SITE.url}/#organization`;
const SITE_ID = `${SITE.url}/#website`;

export function organization(): JsonLd {
  return {
    "@context": "https://schema.org",
    "@type": "Organization",
    "@id": ORG_ID,
    name: SITE.name,
    url: `${SITE.url}/`,
    logo: abs("/icon-512.png"),
    sameAs: [SITE.repo],
  };
}

export function website(): JsonLd {
  return {
    "@context": "https://schema.org",
    "@type": "WebSite",
    "@id": SITE_ID,
    name: SITE.name,
    url: `${SITE.url}/`,
    description: SITE.tagline,
    publisher: { "@id": ORG_ID },
    inLanguage: "en",
  };
}

export function softwareApplication(opts: { screenshots: string[]; description?: string }): JsonLd {
  return {
    "@context": "https://schema.org",
    "@type": "SoftwareApplication",
    name: SITE.name,
    url: `${SITE.url}/`,
    description: opts.description ?? SITE.summary,
    applicationCategory: "ProductivityApplication",
    operatingSystem: SITE.operatingSystem,
    offers: { "@type": "Offer", price: "0", priceCurrency: "USD" },
    license: SITE.licenseUrl,
    downloadUrl: SITE.releases,
    codeRepository: SITE.repo,
    isAccessibleForFree: true,
    screenshot: opts.screenshots,
    publisher: { "@id": ORG_ID },
  };
}

export function softwareSourceCode(): JsonLd {
  return {
    "@context": "https://schema.org",
    "@type": "SoftwareSourceCode",
    name: SITE.name,
    url: SITE.repo,
    codeRepository: SITE.repo,
    license: SITE.licenseUrl,
    programmingLanguage: ["Rust", "TypeScript"],
    runtimePlatform: SITE.operatingSystem,
    targetProduct: { "@type": "SoftwareApplication", name: SITE.name, url: `${SITE.url}/` },
    publisher: { "@id": ORG_ID },
  };
}

export function breadcrumbs(items: { name: string; path: string }[]): JsonLd {
  return {
    "@context": "https://schema.org",
    "@type": "BreadcrumbList",
    itemListElement: items.map((it, i) => ({
      "@type": "ListItem",
      position: i + 1,
      name: it.name,
      item: abs(it.path),
    })),
  };
}

export function faqPage(faq: { q: string; a: string }[]): JsonLd {
  return {
    "@context": "https://schema.org",
    "@type": "FAQPage",
    mainEntity: faq.map((f) => ({
      "@type": "Question",
      name: f.q,
      acceptedAnswer: { "@type": "Answer", text: f.a },
    })),
  };
}

export function techArticle(opts: { headline: string; description: string; path: string; updated: string; keywords: string[] }): JsonLd {
  return {
    "@context": "https://schema.org",
    "@type": "TechArticle",
    headline: opts.headline,
    description: opts.description,
    url: abs(opts.path),
    mainEntityOfPage: abs(opts.path),
    dateModified: opts.updated,
    keywords: opts.keywords.join(", "),
    inLanguage: "en",
    author: { "@id": ORG_ID },
    publisher: { "@id": ORG_ID },
    about: { "@type": "SoftwareApplication", name: SITE.name },
  };
}

export function itemList(name: string, items: { name: string; path: string; description?: string }[]): JsonLd {
  return {
    "@context": "https://schema.org",
    "@type": "ItemList",
    name,
    numberOfItems: items.length,
    itemListElement: items.map((it, i) => ({
      "@type": "ListItem",
      position: i + 1,
      name: it.name,
      url: abs(it.path),
    })),
  };
}

/** Serialize for a <script type="application/ld+json"> without breaking out of it. */
export const ldJson = (data: JsonLd) => JSON.stringify(data).replace(/</g, "\\u003c");
