import { flushPromises, mount } from "@vue/test-utils";
import AgdbDropdown from "./AgdbDropdown.vue";
import { describe, beforeEach, vi, it, expect } from "vitest";
import DropdownContent from "./DropdownContent.vue";

describe("AgdbDropdown", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });
  it("should open and close on click", async () => {
    const wrapper = mount(AgdbDropdown, {
      slots: {
        content: "<div>content</div>",
        trigger: "<div>trigger</div>",
      },
    });
    const trigger = wrapper.find(".trigger");
    const dropdown = wrapper.findComponent(DropdownContent);
    expect(dropdown.isVisible()).toBe(false);
    trigger.trigger("click");
    await wrapper.vm.$nextTick();
    expect(dropdown.isVisible()).toBe(true);
    trigger.trigger("click");
    await wrapper.vm.$nextTick();
    expect(dropdown.isVisible()).toBe(false);
  });

  it("should close when clicking outside", async () => {
    const wrapper = mount(AgdbDropdown, {
      slots: {
        content: "<div>content</div>",
        trigger: "<div>trigger</div>",
      },
    });
    const trigger = wrapper.find(".trigger");
    const dropdown = wrapper.findComponent(DropdownContent);
    expect(dropdown.isVisible()).toBe(false);
    trigger.trigger("click");
    await wrapper.vm.$nextTick();
    expect(dropdown.isVisible()).toBe(true);
    document.body.click();
    await wrapper.vm.$nextTick();
    document.body.click();
    await wrapper.vm.$nextTick();
    expect(dropdown.isVisible()).toBe(false);
  });

  describe("keyboard", () => {
    const mountMenu = () =>
      mount(AgdbDropdown, {
        attachTo: document.body,
        props: { label: "Actions for main" },
        slots: {
          trigger: "<span>trigger</span>",
          content:
            "<ul role='menu'><li><a href='#' role='menuitem' tabindex='-1' class='first'>One</a></li></ul>",
        },
      });

    it("names the trigger and points it at the open content", async () => {
      const wrapper = mountMenu();
      const trigger = wrapper.find(".trigger");
      expect(trigger.attributes("aria-label")).toBe("Actions for main");
      expect(trigger.attributes("aria-controls")).toBeUndefined();
      await trigger.trigger("click");
      const id = trigger.attributes("aria-controls");
      expect(document.getElementById(id!)).not.toBeNull();
      wrapper.unmount();
    });

    it("opens with arrows and moves focus to the first item", async () => {
      const wrapper = mountMenu();
      const trigger = wrapper.find(".trigger");
      await trigger.trigger("keydown", { key: "Enter" });
      expect(trigger.attributes("aria-expanded")).toBe("false");
      await trigger.trigger("keydown", { key: "ArrowDown" });
      await flushPromises();
      expect(document.activeElement?.className).toBe("first");
      wrapper.unmount();
    });

    it("closes with Escape and returns focus to the trigger", async () => {
      const wrapper = mountMenu();
      const trigger = wrapper.find(".trigger");
      await trigger.trigger("keydown", { key: "ArrowUp" });
      await flushPromises();
      const item = document.querySelector<HTMLElement>(".first")!;
      item.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
      );
      await flushPromises();
      expect(trigger.attributes("aria-expanded")).toBe("false");
      expect(document.activeElement).toBe(trigger.element);
      wrapper.unmount();
    });

    it("closes on Tab, letting focus move on", async () => {
      const wrapper = mountMenu();
      const trigger = wrapper.find(".trigger");
      await trigger.trigger("click");
      await flushPromises();
      document
        .querySelector(".first")!
        .dispatchEvent(
          new KeyboardEvent("keydown", { key: "Tab", bubbles: true }),
        );
      document
        .querySelector(".first")
        ?.dispatchEvent(
          new KeyboardEvent("keydown", { key: "a", bubbles: true }),
        );
      await flushPromises();
      expect(trigger.attributes("aria-expanded")).toBe("false");
      wrapper.unmount();
    });

    it("returns focus to the trigger after a choice", async () => {
      const wrapper = mountMenu();
      const trigger = wrapper.find(".trigger");
      await trigger.trigger("click");
      await flushPromises();
      (document.querySelector(".first") as HTMLElement).click();
      await flushPromises();
      expect(document.activeElement).toBe(trigger.element);
      wrapper.unmount();
    });
  });
});
