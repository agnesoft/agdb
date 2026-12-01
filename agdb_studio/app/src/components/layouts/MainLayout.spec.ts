import { describe, it, expect, vi } from "vitest";
import { mount } from "@vue/test-utils";
import MainLayout from "./MainLayout.vue";
import { createRouter, createWebHistory } from "vue-router";
import { ref } from "vue";

const isAdminView = ref(false);

vi.mock("@agdb-studio/profile/src/composables/admin", () => {
  return {
    useAdmin: () => ({
      isAdminView,
      isAdmin: { value: true },
    }),
  };
});

const routes = [
  { path: "/", name: "home", component: { template: "<div>Home</div>" } },
  {
    path: "/db",
    name: "db",
    component: { template: "<div>Databases</div>" },
  },
  {
    path: "/query/:owner/:db",
    name: "query",
    component: { template: "<div>Query</div>" },
  },
  {
    path: "/admin",
    name: "admin",
    children: [
      {
        path: "users",
        name: "admin-users",
        component: { template: "<div>Admin Users</div>" },
      },
      {
        path: "db",
        name: "admin-db",
        component: { template: "<div>Admin DB</div>" },
      },
    ],
  },
];

const router = createRouter({
  history: createWebHistory("/studio"),
  routes,
});

describe("MainLayout", () => {
  it("renders user navigation links", async () => {
    isAdminView.value = false;
    const wrapper = mount(MainLayout, {
      global: {
        plugins: [router],
      },
    });
    await router.push("/");

    const links = wrapper.findAllComponents({ name: "RouterLink" });
    expect(links.length).toBeGreaterThan(1);

    // home page link exists
    expect(
      links.find((link) => link.props("to") === "/")?.text(),
    ).toBeDefined();

    // db page link exists
    expect(links.find((link) => link.props("to") === "/db")?.text()).toContain(
      "Databases",
    );

    // dashboards page link exists
    expect(
      links.find((link) => link.props("to") === "/dashboards")?.text(),
    ).toContain("Dashboards");

    expect(wrapper.find(".admin-label").exists()).toBe(false);
  });

  it("marks the section of the current page, also of pages under it", async () => {
    isAdminView.value = false;
    const wrapper = mount(MainLayout, { global: { plugins: [router] } });
    await router.push("/query/ann/shop");
    const current = wrapper.findAll("nav a.current");
    expect(current.map((link) => link.text())).toEqual(["Databases"]);
    expect(current[0]!.attributes("aria-current")).toBe("page");
    await router.push("/");
    expect(wrapper.findAll("nav a.current")).toHaveLength(0);
  });

  it("renders the router view", async () => {
    isAdminView.value = false;
    const wrapper = mount(MainLayout, {
      global: {
        plugins: [router],
      },
    });

    await router.push("/db");
    await router.isReady();

    expect(wrapper.text()).toContain("Databases");
  });

  it("renders admin navigation links", async () => {
    isAdminView.value = true;
    const wrapper = mount(MainLayout, {
      global: {
        plugins: [router],
      },
    });

    await router.push("/admin");
    await router.isReady();

    const links = wrapper.findAllComponents({ name: "RouterLink" });
    expect(links.length).toBeGreaterThan(1);

    // admin status page link exists
    expect(
      links.find(
        (link) => link.props("to") === "/admin" && link.text() === "Status",
      ),
    ).toBeDefined();

    // admin users page link exists
    expect(
      links.find((link) => link.props("to") === "/admin/users")?.text(),
    ).toContain("Users");

    // admin db page link exists
    expect(
      links.find((link) => link.props("to") === "/admin/db")?.text(),
    ).toContain("Databases");

    // admin dashboards page link exists
    expect(
      links.find((link) => link.props("to") === "/admin/dashboards")?.text(),
    ).toContain("Dashboards");

    expect(wrapper.find(".admin-label").exists()).toBe(true);
  });

  it("renders skip navigation link", async () => {
    const wrapper = mount(MainLayout, {
      global: {
        plugins: [router],
      },
    });
    await router.push("/");

    const skipLink = wrapper.find(".skip-nav");
    expect(skipLink.exists()).toBe(true);
    expect(skipLink.attributes("href")).toBe("#main-content");
    expect(skipLink.text()).toBe("Skip to content");
    expect(wrapper.find("main#main-content").exists()).toBe(true);
  });

  it("renders nav with aria-label", async () => {
    const wrapper = mount(MainLayout, {
      global: {
        plugins: [router],
      },
    });
    await router.push("/");

    const nav = wrapper.find("nav");
    expect(nav.attributes("aria-label")).toBe("Main navigation");
  });

  it("opens the navigation from the menu button on narrow screens", async () => {
    isAdminView.value = false;
    await router.push("/");
    const wrapper = mount(MainLayout, {
      global: { plugins: [router] },
      attachTo: document.body,
    });
    const toggle = wrapper.find("[data-testid=nav-toggle]");
    const nav = wrapper.find("nav");
    expect(toggle.attributes("aria-controls")).toBe(nav.attributes("id"));
    expect(toggle.attributes("aria-expanded")).toBe("false");
    expect(toggle.attributes("aria-label")).toBe("Open menu");

    await toggle.trigger("click");
    expect(toggle.attributes("aria-expanded")).toBe("true");
    expect(toggle.attributes("aria-label")).toBe("Close menu");
    expect(nav.classes()).toContain("open");

    // Escape closes it and gives focus back to the button.
    await nav.trigger("keydown", { key: "Escape" });
    expect(nav.classes()).not.toContain("open");
    expect(document.activeElement).toBe(toggle.element);
    // Escape while closed changes nothing.
    await nav.trigger("keydown", { key: "Escape" });
    expect(nav.classes()).not.toContain("open");

    // Going to another page closes it too.
    await toggle.trigger("click");
    await router.push("/db");
    await wrapper.vm.$nextTick();
    expect(nav.classes()).not.toContain("open");
    wrapper.unmount();
  });
});
