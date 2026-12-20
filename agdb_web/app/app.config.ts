export default defineAppConfig({
  ui: {
    colors: {
      primary: "agdb",
      neutral: "neutral",
    },
    // Headings are semibold, as in agdb studio.
    prose: {
      h1: { slots: { base: "font-semibold" } },
      h2: { slots: { base: "font-semibold [&>a>code]:font-semibold" } },
      h3: { slots: { base: "font-semibold [&>a>code]:font-semibold" } },
      h4: { slots: { base: "font-semibold" } },
    },
    pageHeader: { slots: { title: "font-semibold" } },
    pageHero: { slots: { title: "font-semibold" } },
    pageSection: { slots: { title: "font-semibold" } },
    pageCTA: { slots: { title: "font-semibold" } },
    footer: {
      slots: {
        root: "border-t border-default",
        left: "text-sm text-muted",
      },
    },
  },
  seo: {
    siteName: "agdb - Application Native Database",
  },
  header: {
    title: "",
    to: "/",
    logo: {
      alt: "",
      light: "",
      dark: "",
    },
    search: true,
    colorMode: true,
    internalLinks: [
      { label: "API", to: "/api-docs/openapi" },
      { label: "Docs", to: "/docs/guides/quickstart" },
      { label: "Support and services", to: "/enterprise" },
      { label: "Blog", to: "/blog" },
    ],
    links: [
      {
        icon: "i-simple-icons-github",
        to: "https://github.com/agnesoft/agdb",
        target: "_blank",
        "aria-label": "GitHub",
      },
    ],
  },
  footer: {
    credits: `Copyright © ${new Date().getFullYear()} agdb`,
    colorMode: false,
    links: [
      {
        icon: "i-simple-icons-github",
        to: "https://github.com/agnesoft/agdb",
        target: "_blank",
        "aria-label": "agdb on GitHub",
      },
    ],
  },
  toc: {
    title: "Table of Contents",
    bottom: {
      title: "Community",
      edit: "https://github.com/agnesoft/agdb/edit/main/agdb_web/content",
      links: [
        {
          icon: "i-lucide-star",
          label: "Star on GitHub",
          to: "https://github.com/agnesoft/agdb",
          target: "_blank",
        },
      ],
    },
  },
});
