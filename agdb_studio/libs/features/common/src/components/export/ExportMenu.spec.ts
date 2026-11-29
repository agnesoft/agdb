import { describe, expect, it, vi } from "vitest";
import { mount } from "@vue/test-utils";
import { LuPrinter } from "@kalimahapps/vue-icons";
import ExportMenu from "./ExportMenu.vue";

const mountMenu = (props: Record<string, unknown> = {}) => {
  const csv = vi.fn();
  const print = vi.fn();
  const wrapper = mount(ExportMenu, {
    attachTo: document.body,
    props: {
      items: [
        { key: "csv", label: "CSV", run: csv },
        { key: "print", label: "Print", icon: LuPrinter, run: print },
        { key: "off", label: "Off", run: vi.fn(), disabled: true, title: "No" },
      ],
      ...props,
    },
  });
  return { wrapper, csv, print };
};

describe("ExportMenu", () => {
  it("opens the entries and runs one, closing the menu", async () => {
    const { wrapper, csv } = mountMenu();
    const toggle = wrapper.find("[data-testid='export-menu']");
    expect(toggle.text()).toBe("Export");
    expect(wrapper.find("[role='menu']").exists()).toBe(false);

    await toggle.trigger("click");
    expect(toggle.attributes("aria-expanded")).toBe("true");
    const off = wrapper.find("[data-testid='export-off']");
    expect(off.attributes("disabled")).toBeDefined();
    expect(off.attributes("title")).toBe("No");

    await wrapper.find("[data-testid='export-csv']").trigger("click");
    expect(csv).toHaveBeenCalledOnce();
    expect(wrapper.find("[role='menu']").exists()).toBe(false);
    wrapper.unmount();
  });

  it("shows only the icon when compact, with its own label and test id", () => {
    const { wrapper } = mountMenu({
      compact: true,
      label: "Export results",
      testId: "results-export",
    });
    const toggle = wrapper.find("[data-testid='results-export-menu']");
    expect(toggle.text()).toBe("");
    expect(toggle.attributes("aria-label")).toBe("Export results");
    expect(toggle.classes()).toContain("compact");
    expect(toggle.classes()).not.toContain("button");
    wrapper.unmount();
  });

  it("closes on Escape, focusing its button, and on a click outside", async () => {
    const { wrapper } = mountMenu();
    const toggle = wrapper.find("[data-testid='export-menu']");
    await toggle.trigger("click");
    await wrapper.find(".export-menu").trigger("keydown", { key: "Escape" });
    expect(wrapper.find("[role='menu']").exists()).toBe(false);
    expect(document.activeElement).toBe(toggle.element);

    await toggle.trigger("click");
    // The outside click handler skips clicks in the same tick as the last one.
    await new Promise((resolve) => setTimeout(resolve));
    document.body.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    document.body.click();
    await wrapper.vm.$nextTick();
    expect(wrapper.find("[role='menu']").exists()).toBe(false);
    wrapper.unmount();
  });
});
