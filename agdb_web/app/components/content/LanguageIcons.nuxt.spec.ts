import { describe, it, expect } from "vitest";
import { defineComponent, h } from "vue";
import { mount } from "@vue/test-utils";
import LanguageIcons from "./LanguageIcons.vue";

const NuxtLink = defineComponent({
  name: "NuxtLink",
  props: { to: { type: String, required: true } },
  setup(props, { slots }) {
    return () => h("a", { href: props.to }, slots.default?.());
  },
});

describe("LanguageIcons", () => {
  it("renders links to API docs languages", async () => {
    const wrapper = mount(LanguageIcons, {
      global: { stubs: { NuxtLink } },
    });

    const rust = wrapper.find('a[href="/api-docs/rust"]');
    const ts = wrapper.find('a[href="/api-docs/typescript"]');
    const php = wrapper.find('a[href="/api-docs/php"]');
    const python = wrapper.find('a[href="/api-docs/python"]');

    expect(rust.exists()).toBe(true);
    expect(ts.exists()).toBe(true);
    expect(php.exists()).toBe(true);
    expect(python.exists()).toBe(true);

    const alts = wrapper.findAll("img").map((img) => img.attributes("alt"));
    expect(alts).toEqual([
      "Rust client",
      "TypeScript client",
      "JavaScript client",
      "PHP client",
      "Python client",
    ]);
  });
});
