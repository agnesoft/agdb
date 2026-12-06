import { mockNuxtImport } from "@nuxt/test-utils/runtime";
import { describe, it, expect, vi, beforeEach } from "vitest";
import { jsonLd, structuredData, usePageSeo } from "./usePageSeo";

const { useSeoMetaMock, useHeadMock } = vi.hoisted(() => ({
  useSeoMetaMock: vi.fn(),
  useHeadMock: vi.fn(),
}));

mockNuxtImport("useSeoMeta", () => useSeoMetaMock);
mockNuxtImport("useHead", () => useHeadMock);
mockNuxtImport("useSiteConfig", () => () => ({ url: "https://example.com" }));

const SITE = "https://example.com";

describe("usePageSeo", () => {
  beforeEach(() => {
    useSeoMetaMock.mockClear();
    useHeadMock.mockClear();
  });

  it("escapes < so the JSON-LD cannot close its script tag", () => {
    expect(jsonLd({ a: "</script>" })).toBe('{"a":"\\u003c/script>"}');
  });

  it("describes the home page as source code", () => {
    const data = structuredData(
      { path: "/", title: "agdb", description: "Graph database" },
      SITE,
    );
    expect(data).toMatchObject({
      "@type": "SoftwareSourceCode",
      url: "https://example.com",
      codeRepository: "https://github.com/agnesoft/agdb",
    });
  });

  it("describes docs pages as articles and blog posts as blog posts", () => {
    const docs = structuredData(
      { path: "/docs/guides/quickstart", title: "Quickstart", description: "" },
      SITE,
    );
    const blog = structuredData(
      { path: "/blog/why-graph", title: "Why graph?", description: "" },
      SITE,
    );
    expect(docs).toMatchObject({
      "@type": "TechArticle",
      headline: "Quickstart",
      url: "https://example.com/docs/guides/quickstart",
    });
    expect(blog).toMatchObject({ "@type": "BlogPosting" });
  });

  it("describes the blog index as an article, not a blog post", () => {
    const blogIndex = structuredData(
      { path: "/blog", title: "Blog", description: "" },
      SITE,
    );
    expect(blogIndex).toMatchObject({ "@type": "TechArticle" });
  });

  it("sets canonical, markdown alternate and social meta of a page", () => {
    usePageSeo({
      path: "/docs/guides/quickstart",
      title: "Quickstart",
      description: "Start here",
    });

    expect(useSeoMetaMock).toHaveBeenCalledWith(
      expect.objectContaining({
        title: "Quickstart",
        description: "Start here",
        ogUrl: "https://example.com/docs/guides/quickstart",
        ogType: "article",
        ogImage: "https://example.com/images/og.png",
      }),
    );
    const head = useHeadMock.mock.calls[0]![0];
    expect(head.link).toEqual([
      {
        rel: "canonical",
        href: "https://example.com/docs/guides/quickstart",
      },
      {
        rel: "alternate",
        type: "text/markdown",
        href: "https://example.com/raw/docs/guides/quickstart.md",
      },
    ]);
    expect(head.script[0].type).toBe("application/ld+json");
    expect(JSON.parse(head.script[0].innerHTML).headline).toBe("Quickstart");
  });

  it("has no markdown alternate on the home page", () => {
    usePageSeo({ path: "/", title: "agdb", description: "Graph database" });

    expect(useSeoMetaMock).toHaveBeenCalledWith(
      expect.objectContaining({ ogType: "website" }),
    );
    expect(useHeadMock.mock.calls[0]![0].link).toEqual([
      { rel: "canonical", href: "https://example.com" },
    ]);
  });
});
