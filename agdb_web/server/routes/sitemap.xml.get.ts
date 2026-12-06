import { withBase } from "ufo";
import { queryCollection } from "@nuxt/content/server";
import type { Collections } from "@nuxt/content";

const escapeXml = (value: string): string =>
  value
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&apos;");

export default eventHandler(async (event) => {
  const siteUrl = getSiteConfig(event).url;
  const pages = await queryCollection(event, "docs" as keyof Collections)
    .select("path", "stem")
    .all();

  // The ".navigation.yml" files only title the folders, they are no pages.
  const paths = [
    "/",
    ...pages
      .filter((page) => !page.stem.endsWith(".navigation"))
      .map((page) => page.path)
      .sort(),
  ];

  const urls = paths
    .map((path) => `  <url><loc>${escapeXml(withBase(path, siteUrl))}</loc></url>`)
    .join("\n");

  setHeader(event, "Content-Type", "application/xml; charset=utf-8");
  return `<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
${urls}
</urlset>
`;
});
