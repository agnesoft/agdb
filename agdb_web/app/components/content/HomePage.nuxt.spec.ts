import { mountSuspended } from "@nuxt/test-utils/runtime";
import { describe, it, expect } from "vitest";
import { h } from "vue";
import HomePage from "./HomePage.vue";

const mountHomePage = () =>
  mountSuspended(HomePage, {
    slots: { code: () => h("pre", { "data-testid": "code" }, "cargo add agdb") },
  });

describe("HomePage", () => {
  it("renders the hero with its links", async () => {
    const wrapper = await mountHomePage();

    expect(wrapper.text()).toContain("The application native graph database");
    for (const href of [
      "/docs/guides/quickstart",
      "/whyagdb",
      "https://github.com/agnesoft/agdb",
    ]) {
      expect(wrapper.find(`a[href="${href}"]`).exists()).toBe(true);
    }
  });

  it("renders the code slot in the hero", async () => {
    const wrapper = await mountHomePage();

    expect(wrapper.find(".hero-code [data-testid='code']").exists()).toBe(
      true,
    );
  });

  it("renders the features", async () => {
    const wrapper = await mountHomePage();

    for (const title of [
      "No query language",
      "Constant-time queries",
      "Typed, schema-less graph",
      "ACID and persistent",
      "Server and cluster",
      "Small and safe",
    ]) {
      expect(wrapper.text()).toContain(title);
    }
  });

  it("links each product card", async () => {
    const wrapper = await mountHomePage();

    const productLinks = wrapper
      .findAll(".products a")
      .map((link) => link.attributes("href"));
    expect(productLinks).toEqual([
      "/docs/guides/quickstart",
      "/docs/references/server",
      "/docs/references/studio",
      "/api-docs/openapi",
      "/enterprise/cloud",
    ]);
  });

  it("links the call to action to consultation and enterprise", async () => {
    const wrapper = await mountHomePage();

    for (const href of ["/enterprise/consultation", "/enterprise"]) {
      expect(wrapper.find(`a[href="${href}"]`).exists()).toBe(true);
    }
  });

  it("links the client languages", async () => {
    const wrapper = await mountHomePage();

    expect(wrapper.text()).toContain("Use it from any language");
    expect(wrapper.find('a[href="/api-docs/rust"]').exists()).toBe(true);
  });
});
