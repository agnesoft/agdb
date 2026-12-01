import { describe, beforeEach, afterEach, vi, it, expect } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import AgdbMenu from "./AgdbMenu.vue";

const submenuActions = [
  {
    key: "convert",
    label: "Convert",
    actions: [{ key: "memory", label: "Memory", action: vi.fn() }],
  },
];

const openSubmenuWithin = async (viewportWidth: number, right: number) => {
  vi.spyOn(document.documentElement, "clientWidth", "get").mockReturnValue(
    viewportWidth,
  );
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
    right,
  } as DOMRect);
  const wrapper = mount(AgdbMenu, { props: { actions: submenuActions } });
  await wrapper.find(".menu-item[data-key='convert']").trigger("mouseover");
  await flushPromises();
  return wrapper;
};

describe("AgdbMenu", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });
  afterEach(() => {
    vi.restoreAllMocks();
  });
  it("should run action on click", () => {
    const actionMock = vi.fn();
    const wrapper = mount(AgdbMenu, {
      props: {
        actions: [
          {
            key: "convert",
            label: "Convert",
          },
          {
            key: "backup",
            label: "Backup",
            action: actionMock,
          },
        ],
      },
    });

    expect(wrapper.find(".agdb-menu").exists()).toBe(true);
    expect(wrapper.find(".agdb-menu").text()).toContain("Convert");

    const backup = wrapper.find(".menu-item[data-key='backup']");
    backup.trigger("click");
    expect(actionMock).toHaveBeenCalled();
  });

  it("should render the sub menu on hover", async () => {
    const wrapper = mount(AgdbMenu, {
      props: {
        actions: [
          {
            key: "convert",
            label: "Convert",
            actions: [
              {
                key: "memory",
                label: "Memory",
                action: vi.fn(),
              },
              {
                key: "file",
                label: "File",
                action: vi.fn(),
              },
              {
                key: "mapped",
                label: "Mapped",
                action: vi.fn(),
              },
            ],
          },
        ],
      },
    });

    const convert = wrapper.find(".menu-item[data-key='convert']");
    await convert.trigger("mouseover");

    expect(wrapper.find(".sub-menu").exists()).toBe(true);
    expect(wrapper.find(".sub-menu").text()).toContain("Memory");

    await wrapper.trigger("mouseleave");

    expect(wrapper.find(".sub-menu").exists()).toBe(false);
  });

  it("should open the sub menu to the right when it fits", async () => {
    const wrapper = await openSubmenuWithin(1280, 1200);

    expect(wrapper.find(".sub-menu").classes()).not.toContain("sub-menu-left");
  });

  it("should open the sub menu to the left when it overflows the viewport", async () => {
    const wrapper = await openSubmenuWithin(1280, 1407);

    expect(wrapper.find(".sub-menu").classes()).toContain("sub-menu-left");
  });

  it("should not re-measure while the same sub menu stays open", async () => {
    const wrapper = await openSubmenuWithin(1280, 1407);
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      right: 0,
    } as DOMRect);

    await wrapper.find(".menu-item[data-key='memory']").trigger("mouseover");
    await flushPromises();

    expect(wrapper.find(".sub-menu").classes()).toContain("sub-menu-left");
  });
  it("keeps a surrounding dropdown open when a submenu parent is clicked", async () => {
    const outer = vi.fn();
    const wrapper = mount(
      {
        components: { AgdbMenu },
        setup: () => ({ actions: submenuActions, outer }),
        template: `<div @click="outer"><AgdbMenu :actions="actions" /></div>`,
      },
      { attachTo: document.body },
    );

    await wrapper.find(".menu-item[data-key='convert']").trigger("click");
    expect(outer).not.toHaveBeenCalled();
    expect(wrapper.find(".sub-menu").exists()).toBe(true);

    await wrapper.find(".sub-menu .menu-item").trigger("click");
    expect(outer).toHaveBeenCalledOnce();
    wrapper.unmount();
  });

  describe("keyboard", () => {
    const run = vi.fn();
    const actions = [
      { key: "one", label: "One", action: run },
      {
        key: "more",
        label: "More",
        actions: [
          { key: "a", label: "A", action: run },
          { key: "b", label: "B", action: run },
        ],
      },
      { key: "three", label: "Three", action: run },
    ];
    const mountMenu = () =>
      mount(AgdbMenu, {
        props: { actions, label: "Row actions" },
        attachTo: document.body,
      });
    const items = (wrapper: ReturnType<typeof mountMenu>) =>
      wrapper.findAll(":scope > li > [role=menuitem]");
    const press = (key: string) =>
      document.activeElement!.dispatchEvent(
        new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }),
      );
    const focused = () => document.activeElement?.textContent?.trim();

    it("uses menu roles", () => {
      const wrapper = mountMenu();
      expect(wrapper.attributes("role")).toBe("menu");
      expect(wrapper.attributes("aria-label")).toBe("Row actions");
      expect(wrapper.find("li").attributes("role")).toBe("none");
      const more = items(wrapper)[1]!;
      expect(more.attributes("aria-haspopup")).toBe("menu");
      expect(more.attributes("aria-expanded")).toBe("false");
      expect(items(wrapper)[0]!.attributes("aria-haspopup")).toBeUndefined();
      wrapper.unmount();
    });

    it("moves between items and wraps around", async () => {
      const wrapper = mountMenu();
      (items(wrapper)[0]!.element as HTMLElement).focus();
      press("ArrowDown");
      expect(focused()).toBe("More");
      press("End");
      expect(focused()).toBe("Three");
      press("ArrowDown");
      expect(focused()).toBe("One");
      press("ArrowUp");
      expect(focused()).toBe("Three");
      press("Home");
      expect(focused()).toBe("One");
      // Other keys are left alone.
      const event = new KeyboardEvent("keydown", {
        key: "x",
        cancelable: true,
      });
      document.activeElement!.dispatchEvent(event);
      expect(event.defaultPrevented).toBe(false);
      wrapper.unmount();
    });

    it("chooses with Enter or Space", async () => {
      const wrapper = mountMenu();
      (items(wrapper)[0]!.element as HTMLElement).focus();
      press("Enter");
      press(" ");
      expect(run).toHaveBeenCalledTimes(2);
      wrapper.unmount();
    });

    it("opens a submenu with ArrowRight or Enter and leaves it with ArrowLeft", async () => {
      const wrapper = mountMenu();
      (items(wrapper)[1]!.element as HTMLElement).focus();
      press("ArrowRight");
      await flushPromises();
      expect(focused()).toBe("A");
      expect(items(wrapper)[1]!.attributes("aria-expanded")).toBe("true");

      // Keys in the submenu stay there.
      press("ArrowDown");
      expect(focused()).toBe("B");

      press("ArrowLeft");
      await flushPromises();
      expect(focused()).toBe("More");
      expect(wrapper.find(".sub-menu").exists()).toBe(false);

      press("Enter");
      await flushPromises();
      expect(focused()).toBe("A");
      press(" ");
      expect(run).toHaveBeenCalledOnce();
      wrapper.unmount();
    });

    it("ignores ArrowRight on an item without a submenu", async () => {
      const wrapper = mountMenu();
      (items(wrapper)[0]!.element as HTMLElement).focus();
      press("ArrowRight");
      await flushPromises();
      expect(focused()).toBe("One");
      wrapper.unmount();
    });
  });

  it("shows a choice as radio items, the chosen one checked", () => {
    const wrapper = mount(AgdbMenu, {
      props: {
        actions: [
          { key: "light", label: "Light", checked: true },
          { key: "dark", label: "Dark", checked: false },
          { key: "plain", label: "Plain" },
        ],
      },
    });
    const links = wrapper.findAll("a");
    expect(links.map((a) => a.attributes("role"))).toEqual([
      "menuitemradio",
      "menuitemradio",
      "menuitem",
    ]);
    expect(links.map((a) => a.attributes("aria-checked"))).toEqual([
      "true",
      "false",
      undefined,
    ]);
    expect(links[1]?.find(".check-icon").classes()).toContain("unchecked");
    expect(links[2]?.find(".check-icon").exists()).toBe(false);
  });
});
