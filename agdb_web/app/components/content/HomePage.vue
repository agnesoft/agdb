<script setup lang="ts">
import type { ButtonProps, PageCardProps } from "@nuxt/ui";

const heroLinks = [
  {
    label: "Quickstart",
    to: "/docs/guides/quickstart",
    size: "xl",
    trailingIcon: "i-lucide-arrow-right",
  },
  {
    label: "Why agdb?",
    to: "/whyagdb",
    size: "xl",
    color: "neutral",
    variant: "outline",
  },
  {
    label: "GitHub",
    to: "https://github.com/agnesoft/agdb",
    target: "_blank",
    size: "xl",
    color: "neutral",
    variant: "ghost",
    icon: "i-simple-icons-github",
  },
] satisfies ButtonProps[];

const features = [
  {
    icon: "i-lucide-code",
    title: "No query language",
    description:
      "Queries are objects built in your application's language with a builder. No text to parse, no SQL injection, no context switching.",
  },
  {
    icon: "i-lucide-gauge",
    title: "Constant-time queries",
    description:
      "The cost of lookups and traversals depends on the part of the graph you query, not on the size of the database.",
  },
  {
    icon: "i-lucide-share-2",
    title: "Typed, schema-less graph",
    description:
      "Nodes and edges carry typed key-value properties. Map your own structs with a derive and change the data with no migrations.",
  },
  {
    icon: "i-lucide-shield-check",
    title: "ACID and persistent",
    description:
      "A single, platform-agnostic, memory-mapped file with a write-ahead log. Or keep it purely in memory.",
  },
  {
    icon: "i-lucide-network",
    title: "Server and cluster",
    description:
      "Run it embedded, as a server with users, roles and backups, or as a Raft cluster. TLS is built in.",
  },
  {
    icon: "i-lucide-feather",
    title: "Small and safe",
    description:
      "Written in safe Rust with a minimal footprint. No third-party runtime dependencies by default.",
  },
] satisfies PageCardProps[];

const products = [
  {
    icon: "i-lucide-database",
    title: "Db",
    description: "The embedded database. Add it to any Rust application.",
    to: "/docs/guides/quickstart",
  },
  {
    icon: "i-lucide-server",
    title: "Server",
    description: "agdb over HTTP: users, roles, backups and clustering.",
    to: "/docs/references/server",
  },
  {
    icon: "i-lucide-monitor",
    title: "Studio",
    description:
      "The web GUI of the server: run queries, explore the graph, build dashboards.",
    to: "/docs/references/studio",
  },
  {
    icon: "i-lucide-plug",
    title: "API clients",
    description: "OpenAPI clients for Rust, TypeScript, PHP and more.",
    to: "/api-docs/openapi",
  },
  {
    icon: "i-lucide-cloud",
    title: "Cloud",
    description: "Hosted agdb, managed for you. Available on request.",
    to: "/enterprise/cloud",
  },
] satisfies PageCardProps[];

const ctaLinks = [
  {
    label: "Book a consultation",
    to: "/enterprise/consultation",
    size: "lg",
  },
  {
    label: "Enterprise",
    to: "/enterprise",
    size: "lg",
    color: "neutral",
    variant: "outline",
  },
] satisfies ButtonProps[];
</script>

<template>
  <div class="home-page">
    <UPageHero
      orientation="horizontal"
      title="The application native graph database"
      description="Write queries in the language of your application, not a query language. Get the same performance with ten records or ten billion."
      :links="heroLinks"
    >
      <div class="hero-code">
        <slot name="code" />
      </div>
    </UPageHero>

    <UPageSection
      title="Why agdb"
      description="A database that is native to your application: simple to build with, use and scale."
    >
      <UPageGrid>
        <UPageCard
          v-for="feature of features"
          :key="feature.title"
          v-bind="feature"
          variant="subtle"
        />
      </UPageGrid>
    </UPageSection>

    <UPageSection
      title="One database, everywhere"
      description="Start embedded and move to a server or a cluster when you need it. The queries stay the same."
    >
      <div class="products">
        <UPageCard
          v-for="product of products"
          :key="product.title"
          v-bind="product"
          spotlight
          spotlight-color="primary"
        />
      </div>
    </UPageSection>

    <UPageSection
      title="Use it from any language"
      description="Official clients for Rust, TypeScript, PHP and Python. Generate a client for any other language from the OpenAPI specification."
    >
      <LanguageIcons />
    </UPageSection>

    <UPageSection>
      <UPageCTA
        title="Not sure agdb fits your project?"
        description="Talk to the people who build it. We help with architecture, performance tuning and integration. The first 30 minutes are free."
        :links="ctaLinks"
        variant="subtle"
      />
    </UPageSection>
  </div>
</template>

<style scoped lang="less">
.hero-code {
  min-width: 0;

  display: flex;
  flex-direction: column;
  gap: 1rem;

  // The code blocks' own margins would push them below the hero text.
  > :deep(*) {
    margin: 0;
  }
}

.products {
  display: grid;
  gap: 1rem;
  grid-template-columns: repeat(auto-fit, minmax(12rem, 1fr));
}
</style>
