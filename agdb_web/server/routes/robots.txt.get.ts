import { withBase } from "ufo";

// Search engines and AI crawlers are welcome: the docs are meant to be found
// and quoted. The sitemap lists every page and llms.txt the markdown versions.
const AI_CRAWLERS = [
  "GPTBot",
  "OAI-SearchBot",
  "ChatGPT-User",
  "ClaudeBot",
  "Claude-SearchBot",
  "Claude-User",
  "PerplexityBot",
  "Perplexity-User",
  "Google-Extended",
  "Applebot-Extended",
  "CCBot",
];

const robotsTxt = (siteUrl: string): string =>
  [
    "User-agent: *",
    "Allow: /",
    "",
    ...AI_CRAWLERS.map((bot) => `User-agent: ${bot}`),
    "Allow: /",
    "",
    `Sitemap: ${withBase("/sitemap.xml", siteUrl)}`,
    "",
    "# Documentation for LLMs:",
    `# ${withBase("/llms.txt", siteUrl)}`,
    `# ${withBase("/llms-full.txt", siteUrl)}`,
    "",
  ].join("\n");

export default eventHandler((event) => {
  setHeader(event, "Content-Type", "text/plain; charset=utf-8");
  return robotsTxt(getSiteConfig(event).url);
});
