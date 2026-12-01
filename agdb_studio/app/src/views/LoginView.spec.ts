import { describe, expect, it, vi } from "vitest";
import LoginView from "./LoginView.vue";
import { mount } from "@vue/test-utils";

vi.mock("@agdb-studio/profile/src/components/LoginForm.vue", () => ({
  default: vi.fn(),
}));
vi.mock(
  "@agdb-studio/notification/src/components/NotificationViewer.vue",
  () => ({ default: { template: '<div class="notifications" />' } }),
);

describe("LoginView", () => {
  it("renders properly", () => {
    const wrapper = mount(LoginView);
    expect(wrapper.find("h1").text()).toBe("Log in");
    expect(wrapper.find(".notifications").exists()).toBe(true);
  });
});
