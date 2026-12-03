import type { APIRoute } from "astro";

/** Everyone may crawl, AI crawlers included. Preview deploys add noindex via a Cloudflare rule (README). */
const AGENTS = ["*", "GPTBot", "OAI-SearchBot", "ChatGPT-User", "ClaudeBot", "Claude-User", "Claude-SearchBot", "PerplexityBot", "Google-Extended", "Applebot-Extended"];

export const GET: APIRoute = ({ site }) => {
  const groups = AGENTS.map((a) => `User-agent: ${a}\nAllow: /`).join("\n\n");
  const body = `${groups}\n\nSitemap: ${new URL("/sitemap-index.xml", site).href}\n`;
  return new Response(body, { headers: { "Content-Type": "text/plain; charset=utf-8" } });
};
