import { withBase } from "ufo";

export type PageSeo = {
  path: string;
  title: string;
  description: string;
};

export const OG_IMAGE = "/images/og.png";
export const REPOSITORY = "https://github.com/agnesoft/agdb";

// Keeps "</script>" in a title or description from closing the JSON-LD tag.
export const jsonLd = (data: object): string =>
  JSON.stringify(data).replaceAll("<", "\\u003c");

const isBlogPost = (path: string): boolean => path.startsWith("/blog/");

export const structuredData = (page: PageSeo, siteUrl: string): object => {
  const url = withBase(page.path, siteUrl);

  if (page.path === "/") {
    return {
      "@context": "https://schema.org",
      "@type": "SoftwareSourceCode",
      name: "agdb",
      description: page.description,
      url,
      codeRepository: REPOSITORY,
      programmingLanguage: ["Rust", "TypeScript", "Python", "PHP"],
      license: `${REPOSITORY}/blob/main/LICENSE`,
    };
  }

  return {
    "@context": "https://schema.org",
    "@type": isBlogPost(page.path) ? "BlogPosting" : "TechArticle",
    headline: page.title,
    description: page.description,
    url,
    image: withBase(OG_IMAGE, siteUrl),
    isPartOf: { "@type": "WebSite", name: "agdb", url: siteUrl },
  };
};

// Canonical URL, social preview, structured data and, for the content pages,
// the link to the markdown version served under /raw for AI agents.
export const usePageSeo = (page: PageSeo) => {
  const siteUrl = useSiteConfig().url;
  const url = withBase(page.path, siteUrl);
  const image = withBase(OG_IMAGE, siteUrl);

  useSeoMeta({
    title: page.title,
    ogTitle: page.title,
    description: page.description,
    ogDescription: page.description,
    ogUrl: url,
    ogType: page.path === "/" ? "website" : "article",
    ogImage: image,
    twitterImage: image,
  });

  useHead({
    link: [
      { rel: "canonical", href: url },
      ...(page.path === "/"
        ? []
        : [
            {
              rel: "alternate" as const,
              type: "text/markdown",
              href: withBase(`/raw${page.path}.md`, siteUrl),
            },
          ]),
    ],
    script: [
      {
        type: "application/ld+json",
        innerHTML: jsonLd(structuredData(page, siteUrl)),
      },
    ],
  });
};
