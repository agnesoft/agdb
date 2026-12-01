import { beforeEach, describe, expect, it, vi } from "vitest";
import { mount } from "@vue/test-utils";
import { ref, type Ref } from "vue";
import { useAdmin } from "@agdb-studio/router/src/admin";

const { data, observer, size } = vi.hoisted(() => ({
  size: { width: 0 },
  data: {
    error: undefined as unknown as import("vue").Ref<string | undefined>,
    loading: undefined as unknown as import("vue").Ref<boolean>,
    revision: undefined as unknown as import("vue").Ref<number>,
    query: undefined as unknown as import("vue").Ref<
      { lastRun?: Date } | undefined
    >,
    run: vi.fn(),
    displayChanged: undefined as unknown as import("vue").Ref<boolean>,
    resetDisplay: vi.fn(),
    shownWidget: vi.fn(),
  },
  observer: {
    callback: undefined as
      undefined | ((entries: { isIntersecting: boolean }[]) => void),
  },
}));
vi.mock("../composables/widgetQuery", () => ({ useWidgetQuery: () => data }));
vi.mock("@vueuse/core", async (importOriginal) => {
  const { ref: vueRef } = await import("vue");
  return {
    ...(await importOriginal<typeof import("@vueuse/core")>()),
    // The width the test sets, read when the widget mounts.
    useElementSize: () => ({ width: vueRef(size.width) }),
    useIntersectionObserver: (
      _target: unknown,
      callback: typeof observer.callback,
    ) => {
      observer.callback = callback;
    },
  };
});
vi.mock("@agdb-studio/query/src/components/results/QueryResults.vue", () => ({
  default: {
    name: "QueryResults",
    props: {
      keepView: Boolean,
      compact: Boolean,
      toolbarTo: Object,
      printTarget: Object,
      collapseViews: Boolean,
    },
    template: '<div class="results" />',
  },
}));

import DashboardWidget from "./DashboardWidget.vue";
import { printElement } from "@agdb-studio/common/src/composables/print/print";
import { createWidget } from "../utils/dashboardDocument";

const stubs = {
  RouterLink: { props: ["to"], template: '<a class="link"><slot /></a>' },
  SpinnerIcon: { template: '<div class="spinner" />' },
};

const widget = createWidget({
  owner: "o",
  db: "d",
  title: "Users",
  rows: {
    exec: [
      { id: "r1", query: 'select().ids("users")' },
      { id: "r2", query: "select().ids(1)" },
    ],
    context: [{ id: "c1", query: "select().aliases()" }],
  },
});

const mountWidget = (props: Record<string, unknown>) =>
  mount(DashboardWidget, {
    props: { widget, size: { cols: 2, rows: 1 }, ...props },
    global: { stubs },
  });

describe("DashboardWidget", () => {
  beforeEach(() => {
    data.error = ref(undefined);
    data.loading = ref(false);
    data.revision = ref(1);
    data.query = ref({ lastRun: new Date() });
    data.run.mockClear();
    data.displayChanged = ref(false);
    data.resetDisplay.mockClear();
    data.shownWidget.mockReset();
    observer.callback = undefined;
    size.width = 0;
  });

  it("shows the query results off screen for a print", async () => {
    window.print = vi.fn();
    const wrapper = mountWidget({});
    await printElement();
    expect(wrapper.find(".results").exists()).toBe(true);
    window.dispatchEvent(new Event("afterprint"));
    await wrapper.vm.$nextTick();
    expect(wrapper.find(".results").exists()).toBe(false);
  });

  it("leaves its results off screen for the print of another part", async () => {
    window.print = vi.fn();
    const wrapper = mountWidget({});
    await printElement(document.createElement("div"));
    expect(wrapper.find(".results").exists()).toBe(false);
    window.dispatchEvent(new Event("afterprint"));
  });

  it("shows the query results only while on screen", async () => {
    const wrapper = mountWidget({});
    expect(wrapper.text()).toContain("Users");
    expect(wrapper.text()).toContain("o/d");
    expect(wrapper.find(".results").exists()).toBe(false);
    observer.callback?.([{ isIntersecting: true }]);
    await wrapper.vm.$nextTick();
    expect(wrapper.find(".results").exists()).toBe(true);
    // The saved view stays even when a refresh changes the result shape.
    expect(
      wrapper.findComponent({ name: "QueryResults" }).props("keepView"),
    ).toBe(true);
    observer.callback?.([]);
    await wrapper.vm.$nextTick();
    expect(wrapper.find(".results").exists()).toBe(false);
  });

  it("maximizes over the page and shows the results", async () => {
    const wrapper = mountWidget({});
    const toggle = wrapper.find('[data-testid="widget-maximize"]');
    expect(toggle.attributes("aria-label")).toBe("Maximize");
    await toggle.trigger("click");
    expect(wrapper.find("section").classes()).toContain("maximized");
    expect(wrapper.find("section").attributes("style")).toBeUndefined();
    expect(wrapper.find(".results").exists()).toBe(true);
    expect(toggle.attributes("aria-label")).toBe("Restore");
    await toggle.trigger("click");
    expect(wrapper.find("section").classes()).not.toContain("maximized");
  });

  it("spans its grid size", () => {
    const wrapper = mountWidget({ size: { cols: 3, rows: 2 } });
    const style = wrapper.find("section").attributes("style");
    expect(style).toContain("span 3");
    expect(style).toContain("span 2");
    expect(wrapper.find("section").attributes("data-cols")).toBe("3");
  });

  it("shows errors and the first load", async () => {
    data.query.value = {};
    data.loading.value = true;
    const wrapper = mountWidget({});
    expect(wrapper.find(".spinner").exists()).toBe(true);
    data.error.value = "No access";
    await wrapper.vm.$nextTick();
    expect(wrapper.find('[data-testid="widget-error"]').text()).toBe(
      "No access",
    );
  });

  it("refreshes on click and when the refresh key changes, and links to the query", async () => {
    const wrapper = mountWidget({ refreshKey: 0 });
    await wrapper.find('[data-testid="widget-refresh"]').trigger("click");
    await wrapper.setProps({ refreshKey: 1 });
    expect(data.run).toHaveBeenCalledTimes(2);
    const link = wrapper.findComponent(stubs.RouterLink);
    expect(link.props("to")).toEqual({
      name: "query",
      params: { owner: "o", db: "d" },
      query: {
        exec: ['select().ids("users")', "select().ids(1)"],
        context: ["select().aliases()"],
      },
    });
  });

  it("offers the edit actions in its menu", async () => {
    const wrapper = mountWidget({ first: true, last: false });
    const toggle = wrapper.find('[data-testid="widget-menu"]');
    expect(wrapper.find('[data-testid="widget-edit"]').exists()).toBe(false);
    await toggle.trigger("click");
    expect(toggle.attributes("aria-expanded")).toBe("true");
    expect(
      wrapper.find('[data-testid="widget-move-up"]').attributes("disabled"),
    ).toBeDefined();
    await wrapper.find('[data-testid="widget-move-up"]').trigger("click");
    await wrapper.find('[data-testid="widget-move-down"]').trigger("click");
    await wrapper.find('[data-testid="widget-size-4x3"]').trigger("click");
    expect(wrapper.emitted("move")).toEqual([[1]]);
    expect(wrapper.emitted("resize")).toEqual([[{ cols: 4, rows: 3 }]]);
    // Moves and sizes keep the menu open for more of them.
    await wrapper.find('[data-testid="widget-edit"]').trigger("click");
    expect(wrapper.emitted("edit")).toHaveLength(1);
    expect(wrapper.find('[data-testid="widget-edit"]').exists()).toBe(false);
    await toggle.trigger("click");
    await wrapper.find('[data-testid="widget-remove"]').trigger("click");
    expect(wrapper.emitted("remove")).toHaveLength(1);
    expect(wrapper.find('[data-testid="widget-remove"]').exists()).toBe(false);
  });

  it("closes the menu on Escape, with focus back on its button, and on a click outside", async () => {
    const wrapper = mount(DashboardWidget, {
      props: { widget, size: { cols: 2, rows: 1 } },
      global: { stubs },
      attachTo: document.body,
    });
    const toggle = wrapper.find('[data-testid="widget-menu"]');
    await toggle.trigger("click");
    await wrapper
      .find('[data-testid="widget-size-1x1"]')
      .trigger("keydown", { key: "Escape" });
    expect(wrapper.find(".menu-items").exists()).toBe(false);
    expect(document.activeElement).toBe(toggle.element);
    await toggle.trigger("click");
    // The outside click handler skips clicks in the same tick as the last one.
    await new Promise((resolve) => setTimeout(resolve));
    document.body.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    document.body.click();
    await wrapper.vm.$nextTick();
    expect(wrapper.find(".menu-items").exists()).toBe(false);
    wrapper.unmount();
  });

  it("shows the results' controls in its header", async () => {
    const wrapper = mountWidget({});
    observer.callback?.([{ isIntersecting: true }]);
    await wrapper.vm.$nextTick();
    const results = wrapper.findComponent({ name: "QueryResults" });
    expect(results.props("compact")).toBe(true);
    expect(results.props("toolbarTo")).toBe(
      wrapper.find("header .results-controls").element,
    );
    // Its print button prints the whole widget, header included.
    expect(results.props("printTarget")).toBe(wrapper.element);
    wrapper.unmount();
  });

  it("puts the views in a menu when narrow", async () => {
    const collapsed = async (width: number) => {
      size.width = width;
      const wrapper = mountWidget({});
      observer.callback?.([{ isIntersecting: true }]);
      await wrapper.vm.$nextTick();
      const value = wrapper
        .findComponent({ name: "QueryResults" })
        .props("collapseViews");
      // The header's narrow styles follow the same width.
      expect(wrapper.classes("narrow")).toBe(value);
      wrapper.unmount();
      return value;
    };
    expect(await collapsed(320)).toBe(true);
    expect(await collapsed(600)).toBe(false);
    // Not measured yet (e.g. hidden): the full controls.
    expect(await collapsed(0)).toBe(false);
  });

  it("shows the database and the summary in a narrow widget's print", async () => {
    window.print = vi.fn();
    size.width = 320;
    const wrapper = mountWidget({});
    observer.callback?.([{ isIntersecting: true }]);
    await wrapper.vm.$nextTick();
    expect(wrapper.classes("narrow")).toBe(true);
    const printed = printElement();
    await wrapper.vm.$nextTick();
    expect(wrapper.classes("narrow")).toBe(false);
    await printed;
    window.dispatchEvent(new Event("afterprint"));
    await wrapper.vm.$nextTick();
    expect(wrapper.classes("narrow")).toBe(true);
    wrapper.unmount();
  });

  it("does not repeat the database next to a title naming it", () => {
    const wrapper = mountWidget({ widget: { ...widget, title: "o/d" } });
    expect(wrapper.find("[data-testid=widget-db]").exists()).toBe(false);
    expect(wrapper.find("h3").text()).toBe("o/d");
    wrapper.unmount();
  });

  it("shows the database next to another title", () => {
    const wrapper = mountWidget({});
    expect(wrapper.get("[data-testid=widget-db]").text()).toBe("o/d");
    wrapper.unmount();
  });

  it("names a widget without a title", () => {
    const wrapper = mountWidget({ widget: { ...widget, title: "" } });
    expect(wrapper.find("h3").text()).toBe("Untitled");
  });

  it("moves earlier when not first", async () => {
    const wrapper = mountWidget({ first: false, last: true });
    await wrapper.find('[data-testid="widget-menu"]').trigger("click");
    await wrapper.find('[data-testid="widget-move-up"]').trigger("click");
    expect(wrapper.emitted("move")).toEqual([[-1]]);
  });

  it("offers to save or reset a changed view", async () => {
    const wrapper = mountWidget({});
    const note = () => wrapper.find('[data-testid="widget-view-changed"]');
    expect(note().exists()).toBe(false);
    data.displayChanged.value = true;
    await wrapper.vm.$nextTick();
    expect(note().text()).toContain("Unsaved view");
    const shown = { ...widget, view: "table" as const };
    data.shownWidget.mockReturnValue(shown);
    await wrapper.find('[data-testid="widget-view-save"]').trigger("click");
    expect(wrapper.emitted("update")).toEqual([[shown]]);
    await wrapper.find('[data-testid="widget-view-reset"]').trigger("click");
    expect(data.resetDisplay).toHaveBeenCalled();
  });

  it("shows a read-only widget without the actions that change it", async () => {
    data.displayChanged.value = true;
    const wrapper = mountWidget({ readOnly: true });
    await wrapper.vm.$nextTick();
    expect(wrapper.find('[data-testid="widget-menu"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="widget-view-save"]').exists()).toBe(
      false,
    );
    // The view can still be reset, it changes nothing saved.
    expect(wrapper.find('[data-testid="widget-view-reset"]').exists()).toBe(
      true,
    );
    expect(wrapper.find('[data-testid="widget-refresh"]').exists()).toBe(true);
  });

  it("links to the admin query editor in the admin view", () => {
    const { isAdmin, isAdminView } = useAdmin();
    (isAdmin as Ref<boolean>).value = true;
    (isAdminView as Ref<boolean>).value = true;
    const link = mountWidget({}).findComponent(stubs.RouterLink);
    expect(link.props("to")).toMatchObject({ name: "admin-query" });
  });
});
