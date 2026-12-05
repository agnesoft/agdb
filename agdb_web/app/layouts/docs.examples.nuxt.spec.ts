import { mountSuspended } from "@nuxt/test-utils/runtime";
import { describe, it, expect, vi } from "vitest";
import { defineComponent, h, ref } from "vue";
import DocsLayout from "./docs.vue";

const { useRoute } = vi.hoisted(() => {
  return {
    useRoute: vi.fn(() => ({ path: "/docs/examples" })),
  };
});

vi.mock("vue-router", async (orig) => {
  const mod = await orig();
  return {
    ...(mod as object),
    useRoute,
  };
});

const UContainer = defineComponent({
  name: "UContainer",
  setup(_, { slots }) {
    return () => h("div", slots.default?.());
  },
});
const UPage = defineComponent({
  name: "UPage",
  setup(_, { slots }) {
    return () => h("div", [slots.left?.(), slots.default?.()]);
  },
});
const UPageAside = defineComponent({
  name: "UPageAside",
  setup(_, { slots }) {
    return () => h("aside", slots.default?.());
  },
});

// This stub exposes the navigation it receives from the layout
const UContentNavigation = defineComponent({
  name: "UContentNavigation",
  props: { navigation: { type: Array, default: () => [] }, highlight: Boolean },
  setup(props) {
    return () =>
      h("div", { "data-navigation": JSON.stringify(props.navigation) });
  },
});

const renderedNavigation = (
  wrapper: Awaited<ReturnType<typeof mountSuspended>>,
) =>
  JSON.parse(
    wrapper.find("[data-navigation]").attributes("data-navigation") ?? "null",
  );

describe("DocsLayout navigation", () => {
  it("passes the examples pages through without external links", async () => {
    useRoute.mockReturnValue({ path: "/docs/examples" });

    const navigation = [
      {
        title: "Docs",
        path: "/docs",
        children: [
          { title: "Guides", path: "/docs/guides" },
          {
            title: "Examples",
            path: "/docs/examples",
            children: [
              { title: "Overview", path: "/docs/examples" },
              { title: "App db", path: "/docs/examples/app-db" },
            ],
          },
          { title: "References", path: "/docs/references" },
        ],
      },
    ];

    const wrapper = await mountSuspended(DocsLayout, {
      global: {
        provide: { navigation: ref(navigation) },
        stubs: { UContainer, UPage, UPageAside, UContentNavigation },
      },
    });

    expect(renderedNavigation(wrapper)).toEqual(navigation[0]!.children);
  });

  it("shows the children of other top sections", async () => {
    // Switch route to API docs
    useRoute.mockReturnValue({ path: "/api-docs" });
    const navigation = [
      {
        title: "API",
        path: "/api-docs",
        children: [{ title: "OpenAPI", path: "/api-docs/openapi" }],
      },
    ];

    const wrapper = await mountSuspended(DocsLayout, {
      global: {
        provide: { navigation: ref(navigation) },
        stubs: { UContainer, UPage, UPageAside, UContentNavigation },
      },
    });

    expect(renderedNavigation(wrapper)).toEqual(navigation[0]!.children);
  });

  it("handles missing top section (no children)", async () => {
    // Route points to /docs but navigation has no matching section
    useRoute.mockReturnValue({ path: "/docs/anything" });
    const navigation: Array<{
      title?: string;
      path?: string;
      children?: unknown[];
    }> = [];

    const wrapper = await mountSuspended(DocsLayout, {
      global: {
        provide: { navigation: ref(navigation) },
        stubs: { UContainer, UPage, UPageAside, UContentNavigation },
      },
    });

    expect(renderedNavigation(wrapper)).toEqual([]);
  });

  it("handles missing navigation injection (defaults to empty)", async () => {
    useRoute.mockReturnValue({ path: "/docs/examples" });

    const wrapper = await mountSuspended(DocsLayout, {
      global: {
        // No navigation provided
        stubs: { UContainer, UPage, UPageAside, UContentNavigation },
      },
    });

    expect(renderedNavigation(wrapper)).toEqual([]);
  });
});
