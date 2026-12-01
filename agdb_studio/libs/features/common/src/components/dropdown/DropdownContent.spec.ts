import { mount } from "@vue/test-utils";
import { describe, beforeEach, vi, it, expect } from "vitest";
import DropdownContent from "./DropdownContent.vue";

describe("DropdownContent", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });
  it("should render the content", () => {
    const wrapper = mount(DropdownContent, {
      props: {
        opened: true,
        buttonRef: undefined,
      },
      slots: {
        default: "<div>content</div>",
      },
    });
    expect(wrapper.html()).toContain("content");
  });
  const place = async (
    trigger: Partial<DOMRect>,
    content: Partial<DOMRect>,
    viewport = { width: 100, height: 100 },
  ) => {
    window.innerHeight = viewport.height;
    window.innerWidth = viewport.width;
    const buttonRef = document.createElement("div");
    buttonRef.getBoundingClientRect = () => trigger as DOMRect;
    const wrapper = mount(DropdownContent, {
      props: { opened: false, buttonRef },
      slots: { default: "<div>content</div>" },
    });
    await wrapper.setProps({ opened: true });
    wrapper.element.getBoundingClientRect = () => content as DOMRect;
    window.dispatchEvent(new Event("resize"));
    await wrapper.vm.$nextTick();
    return wrapper;
  };

  it("places the content under the trigger", async () => {
    const wrapper = await place(
      { top: 10, bottom: 20, left: 10 },
      { width: 30, height: 30 },
    );
    expect(wrapper.attributes("style")).toContain("left: 10px; top: 22px;");
    expect(wrapper.classes()).not.toContain("measuring");
  });

  it("keeps the content inside the viewport and above the trigger when needed", async () => {
    const wrapper = await place(
      { top: 80, bottom: 90, left: 90 },
      { width: 30, height: 40 },
    );
    expect(wrapper.attributes("style")).toContain("left: 70px; top: 38px;");
  });

  it("moves up just enough to fit when there is no room above either, and never left of 0", async () => {
    const wrapper = await place(
      { top: 20, bottom: 30, left: 10 },
      { width: 200, height: 90 },
    );
    expect(wrapper.attributes("style")).toContain("left: 0px; top: 10px;");
  });

  it("starts at the top when it is taller than the viewport", async () => {
    const wrapper = await place(
      { top: 20, bottom: 30, left: 10 },
      { width: 20, height: 150 },
    );
    expect(wrapper.attributes("style")).toContain("top: 0px;");
  });

  it("follows the trigger on scroll and stops listening when closed", async () => {
    const trigger = { top: 10, bottom: 20, left: 10 };
    const wrapper = await place(trigger, { width: 10, height: 10 });
    trigger.bottom = 50;
    document.dispatchEvent(new Event("scroll"));
    await wrapper.vm.$nextTick();
    expect(wrapper.attributes("style")).toContain("top: 52px;");

    await wrapper.setProps({ opened: false });
    trigger.bottom = 70;
    window.dispatchEvent(new Event("resize"));
    await wrapper.setProps({ opened: true });
    expect(wrapper.classes()).toContain("measuring");
    wrapper.unmount();
  });

  it("is not placed without a trigger", async () => {
    const wrapper = mount(DropdownContent, {
      props: { opened: true },
      slots: { default: "<div>content</div>" },
    });
    await wrapper.vm.$nextTick();
    expect(wrapper.classes()).toContain("measuring");
  });
});
