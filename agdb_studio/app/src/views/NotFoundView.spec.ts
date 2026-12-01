import { describe, it, expect, vi } from "vitest";
import NotFoundView from "./NotFoundView.vue";
import { shallowMount, RouterLinkStub } from "@vue/test-utils";
import { ref } from "vue";

const isAdminView = ref(false);
vi.mock("@agdb-studio/profile/src/composables/admin", () => ({
  useAdmin: () => ({ isAdminView }),
}));

const mountView = () =>
  shallowMount(NotFoundView, {
    global: { stubs: { RouterLink: RouterLinkStub } },
  });

describe("NotFoundView", () => {
  it("tells the page is not found and links to the start page", () => {
    isAdminView.value = false;
    const wrapper = mountView();
    expect(wrapper.text()).toContain("404");
    expect(wrapper.text()).toContain("Page not found");
    expect(wrapper.findComponent(RouterLinkStub).props("to")).toBe("/");
  });

  it("links to the admin start page in the admin view", () => {
    isAdminView.value = true;
    expect(mountView().findComponent(RouterLinkStub).props("to")).toBe(
      "/admin",
    );
  });
});
