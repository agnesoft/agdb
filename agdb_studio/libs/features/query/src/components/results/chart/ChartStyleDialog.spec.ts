import { describe, expect, it } from "vitest";
import { mount } from "@vue/test-utils";
import ChartStyleDialog from "./ChartStyleDialog.vue";
import type { ChartConfig } from "../../../utils/chartConfig";

const bar: ChartConfig = {
  kind: "bar",
  groupBy: { by: "property", key: "type" },
  measure: { aggregate: "count" },
};

const mountDialog = () =>
  mount(ChartStyleDialog, {
    props: {
      config: bar,
      items: [{ itemKey: "book", label: "book", defaultSlot: 0 }],
      generatedTitle: "Count by type",
    },
    attachTo: document.body,
    global: { stubs: { teleport: true } },
  });

const find = (wrapper: ReturnType<typeof mountDialog>, testId: string) =>
  wrapper.find(`[data-testid="${testId}"]`);

describe("ChartStyleDialog", () => {
  it("is a labelled dialog that starts at its first field", () => {
    const wrapper = mountDialog();
    const dialog = wrapper.find('[role="dialog"]');
    expect(dialog.attributes("aria-modal")).toBe("true");
    const heading = wrapper.find(`#${dialog.attributes("aria-labelledby")}`);
    expect(heading.text()).toBe("Chart style");
    expect(document.activeElement).toBe(
      find(wrapper, "chart-style-title").element,
    );
    wrapper.unmount();
  });

  it("passes the edits on", async () => {
    const wrapper = mountDialog();
    await find(wrapper, "chart-style-title").setValue("Stock");
    expect(
      wrapper.emitted<[ChartConfig]>("update:config")?.at(-1)?.[0],
    ).toEqual({ ...bar, title: "Stock" });
    wrapper.unmount();
  });

  const key = (k: string, init: KeyboardEventInit = {}) =>
    document.dispatchEvent(new KeyboardEvent("keydown", { key: k, ...init }));

  it("closes by its buttons, Escape or the backdrop", async () => {
    const wrapper = mountDialog();
    await find(wrapper, "chart-style-close").trigger("click");
    await find(wrapper, "chart-style-done").trigger("click");
    // Escape wherever the focus is (a picked colour leaves it on the page).
    (document.activeElement as HTMLElement).blur();
    key("Escape");
    expect(wrapper.emitted("close")).toHaveLength(3);
    const backdrop = find(wrapper, "chart-style-dialog");
    await backdrop.trigger("pointerdown");
    await backdrop.trigger("click");
    expect(wrapper.emitted("close")).toHaveLength(4);
    wrapper.unmount();
  });

  it("stays open for clicks inside, or dragged out of it", async () => {
    const wrapper = mountDialog();
    await wrapper.find('[role="dialog"]').trigger("click");
    // Selecting text: pressed in the title, released over the backdrop.
    await find(wrapper, "chart-style-title").trigger("pointerdown");
    await find(wrapper, "chart-style-dialog").trigger("click");
    expect(wrapper.emitted("close")).toBeUndefined();
    wrapper.unmount();
  });

  it("lets an open swatch picker take Escape first", async () => {
    const wrapper = mountDialog();
    const picker = wrapper.findAll(".color-swatch-picker")[0]!;
    await picker.find('[data-testid="swatch-trigger"]').trigger("click");
    await picker.find('[data-testid="swatch"]').trigger("keydown", {
      key: "Escape",
    });
    expect(wrapper.emitted("close")).toBeUndefined();
    wrapper.unmount();
  });

  it("keeps Tab within it", () => {
    const wrapper = mountDialog();
    const focusables = wrapper
      .find('[role="dialog"]')
      .findAll("button:not([disabled]), input:not([disabled])")
      .map((w) => w.element);
    const first = focusables[0]!;
    const last = focusables.at(-1)!;
    (last as HTMLElement).focus();
    key("Tab");
    expect(document.activeElement).toBe(first);
    key("Tab", { shiftKey: true });
    expect(document.activeElement).toBe(last);
    key("Tab", { shiftKey: true });
    expect(document.activeElement).toBe(focusables.at(-2));
    key("Tab");
    expect(document.activeElement).toBe(last);
    // From the page behind (or nowhere), into it.
    (document.activeElement as HTMLElement).blur();
    key("Tab");
    expect(document.activeElement).toBe(first);
    key("Enter");
    expect(wrapper.emitted("close")).toBeUndefined();
    wrapper.unmount();
  });
});
