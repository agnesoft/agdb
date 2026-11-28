import { afterEach, describe, expect, it, vi } from "vitest";
import { mount } from "@vue/test-utils";
import ChartStyle, { type ChartStyleItem } from "./ChartStyle.vue";
import type { ChartConfig } from "../../../utils/chartConfig";

const bar: ChartConfig = {
  kind: "bar",
  groupBy: { by: "property", key: "type" },
  measure: { aggregate: "count" },
};

const items: ChartStyleItem[] = [
  { itemKey: "book", label: "book", defaultSlot: 0 },
  { itemKey: "pen", label: "pen", defaultSlot: 0 },
];

const mountStyle = (
  config: ChartConfig = bar,
  extra: { saved?: ChartConfig; items?: ChartStyleItem[] } = {},
) =>
  mount(ChartStyle, {
    props: {
      config,
      items: extra.items ?? items,
      generatedTitle: "Count by type",
      ...(extra.saved ? { saved: extra.saved } : {}),
    },
  });

const lastUpdate = (wrapper: ReturnType<typeof mountStyle>) =>
  wrapper.emitted<[ChartConfig]>("update:config")?.at(-1)?.[0];

const find = (wrapper: ReturnType<typeof mountStyle>, testId: string) =>
  wrapper.find(`[data-testid="${testId}"]`);

/** Picks swatch `slot` (or the default) in the picker at `index`. */
const pick = async (
  wrapper: ReturnType<typeof mountStyle>,
  index: number,
  slot: number | "default",
) => {
  const picker = wrapper.findAll(".color-swatch-picker")[index]!;
  await picker.find('[data-testid="swatch-trigger"]').trigger("click");
  await picker
    .find(
      slot === "default"
        ? '[data-testid="swatch-none"]'
        : `[aria-label="Colour ${slot + 1}"]`,
    )
    .trigger("click");
};

describe("ChartStyle", () => {
  it("sets and clears the title", async () => {
    const wrapper = mountStyle();
    const title = find(wrapper, "chart-style-title");
    expect(title.attributes("placeholder")).toBe("Count by type");
    await title.setValue("  Stock  ");
    expect(lastUpdate(wrapper)).toEqual({ ...bar, title: "Stock" });

    const titled = mountStyle({ ...bar, title: "Stock" });
    expect(
      (find(titled, "chart-style-title").element as HTMLInputElement).value,
    ).toBe("Stock");
    await find(titled, "chart-style-title").setValue(" ");
    expect(lastUpdate(titled)).toEqual(bar);
  });

  it("sets the chart colour of bars and single lines", async () => {
    const wrapper = mountStyle();
    await pick(wrapper, 0, 3);
    expect(lastUpdate(wrapper)).toEqual({ ...bar, color: 3 });

    const coloured = mountStyle({ ...bar, color: 3 });
    await pick(coloured, 0, "default");
    expect(lastUpdate(coloured)).toEqual(bar);

    const line = mountStyle({ ...bar, kind: "line" }, { items: [] });
    expect(find(line, "chart-style-color").exists()).toBe(true);
    const split = mountStyle({ ...bar, kind: "line", split: { by: "query" } });
    expect(find(split, "chart-style-color").exists()).toBe(false);
    const donut = mountStyle({ ...bar, kind: "donut" });
    expect(find(donut, "chart-style-color").exists()).toBe(false);
    // Bars that all take their own (row) colours leave it nothing to colour.
    const rowColoured = mountStyle(bar, {
      items: [
        { itemKey: "a", label: "#1 a", defaultSlot: 3, ownDefault: true },
      ],
    });
    expect(find(rowColoured, "chart-style-color").exists()).toBe(false);
  });

  it("picks and clears an item's colour", async () => {
    const donut: ChartConfig = { ...bar, kind: "donut" };
    const wrapper = mountStyle(donut);
    await pick(wrapper, 1, 5);
    expect(lastUpdate(wrapper)).toEqual({ ...donut, colors: { pen: 5 } });

    const picked = mountStyle({ ...donut, colors: { book: 1, pen: 5 } });
    await pick(picked, 1, "default");
    expect(lastUpdate(picked)).toEqual({ ...donut, colors: { book: 1 } });

    // The last colour cleared leaves no map behind.
    const one = mountStyle({ ...donut, colors: { pen: 5 } });
    await pick(one, 1, "default");
    expect(lastUpdate(one)).toEqual(donut);
  });

  it("drops the oldest colours past the cap", async () => {
    const colors = Object.fromEntries(
      Array.from({ length: 200 }, (_, i) => [`g${i}`, 1]),
    );
    const wrapper = mountStyle({ ...bar, kind: "donut", colors });
    await pick(wrapper, 1, 5);
    const kept = lastUpdate(wrapper)?.colors ?? {};
    expect(Object.keys(kept)).toHaveLength(200);
    expect(kept.g0).toBeUndefined();
    expect(Object.keys(kept).at(-1)).toBe("pen");
  });

  it("renames items; the data's own name or none clears it", async () => {
    const wrapper = mountStyle();
    const names = () => wrapper.findAll('[data-testid="chart-style-name"]');
    // The data's names stay in view beside the renames.
    expect(wrapper.findAll(".data-label").map((l) => l.text())).toEqual([
      "book",
      "pen",
    ]);
    await names()[0]!.setValue("Books");
    expect(lastUpdate(wrapper)).toEqual({ ...bar, names: { book: "Books" } });

    const named = mountStyle({ ...bar, names: { book: "Books", pen: "Pens" } });
    const inputs = named.findAll('[data-testid="chart-style-name"]');
    await inputs[1]!.setValue("pen");
    expect(lastUpdate(named)).toEqual({ ...bar, names: { book: "Books" } });
    await inputs[1]!.setValue("");
    expect(lastUpdate(named)).toEqual({ ...bar, names: { book: "Books" } });
  });

  it("shows the default colour as such until one is picked", async () => {
    const wrapper = mountStyle(bar, {
      items: [{ itemKey: "a", label: "#1 a", defaultSlot: 4 }],
    });
    const item = wrapper.findAll(".color-swatch-picker")[1]!;
    // The trigger shows the colour drawn; "Default colour" is the pick.
    expect(
      item.find('[data-testid="swatch-trigger"]').attributes("style"),
    ).toBeDefined();
    await item.find('[data-testid="swatch-trigger"]').trigger("click");
    expect(
      item.find('[data-testid="swatch-none"]').attributes("aria-pressed"),
    ).toBe("true");
    expect(item.find(".swatch.default").attributes("aria-label")).toBe(
      "Colour 5",
    );
    expect(find(wrapper, "chart-style-reset").attributes("disabled")).toBe("");
  });

  it("ignores inherited members as an item's colour or name", () => {
    const wrapper = mountStyle(
      { ...bar, names: { book: "Books" }, colors: { book: 1 } },
      {
        items: [
          { itemKey: "constructor", label: "constructor", defaultSlot: 0 },
        ],
      },
    );
    const name = find(wrapper, "chart-style-name").element as HTMLInputElement;
    expect(name.value).toBe("");
  });

  /** Mounted as a parent would use it: the emitted config comes back. */
  const mountBound = (config: ChartConfig = bar) => {
    const wrapper = mount(ChartStyle, {
      props: {
        config,
        items,
        generatedTitle: "Count by type",
        "onUpdate:config": (next: ChartConfig) =>
          wrapper.setProps({ config: next }),
      },
    });
    return wrapper;
  };

  type Input = ReturnType<ReturnType<typeof mountStyle>["find"]>;

  const typeInto = async (input: Input, text: string) => {
    (input.element as HTMLInputElement).value = text;
    await input.trigger("input");
  };

  const valueOf = (input: Input) => (input.element as HTMLInputElement).value;

  it("shows the text kept when left: trimmed, or none", async () => {
    const wrapper = mountBound();
    const title = find(wrapper, "chart-style-title");
    await title.setValue("   ");
    expect(valueOf(title)).toBe("");
    const name = wrapper.findAll('[data-testid="chart-style-name"]')[0]!;
    await name.setValue(" book ");
    expect(valueOf(name)).toBe("");
    await name.setValue(" Books ");
    expect(valueOf(name)).toBe("Books");
  });

  describe("while typing", () => {
    afterEach(() => vi.useRealTimers());

    it("keeps the text as typed while edits apply", async () => {
      vi.useFakeTimers();
      const wrapper = mountBound();
      const title = find(wrapper, "chart-style-title");
      await typeInto(title, "Top ");
      vi.advanceTimersByTime(300);
      await wrapper.vm.$nextTick();
      expect(wrapper.props("config").title).toBe("Top");
      // The space stays for the next word.
      expect(valueOf(title)).toBe("Top ");
      await typeInto(title, "Top sellers");
      vi.advanceTimersByTime(300);
      await wrapper.vm.$nextTick();
      expect(wrapper.props("config").title).toBe("Top sellers");

      // Typing a rename through the data's own name does not clear it.
      const name = wrapper.findAll('[data-testid="chart-style-name"]')[0]!;
      await typeInto(name, "boo");
      vi.advanceTimersByTime(300);
      await typeInto(name, "book");
      vi.advanceTimersByTime(300);
      await wrapper.vm.$nextTick();
      expect(wrapper.props("config").names).toBeUndefined();
      expect(valueOf(name)).toBe("book");
      await typeInto(name, "books");
      await name.trigger("change");
      expect(wrapper.props("config").names).toEqual({ book: "books" });
      expect(valueOf(name)).toBe("books");
    });

    it("applies typed text when the panel closes before the pause", async () => {
      vi.useFakeTimers();
      const updates: ChartConfig[] = [];
      const wrapper = mount(ChartStyle, {
        props: {
          config: bar,
          items,
          generatedTitle: "Count by type",
          "onUpdate:config": (next: ChartConfig) => updates.push(next),
        },
      });
      await typeInto(find(wrapper, "chart-style-title"), "Stock");
      expect(updates).toEqual([]);
      wrapper.unmount();
      expect(updates).toEqual([{ ...bar, title: "Stock" }]);
    });

    it("applies the text after a pause", async () => {
      vi.useFakeTimers();
      const wrapper = mountStyle();
      const title = find(wrapper, "chart-style-title");
      (title.element as HTMLInputElement).value = "Sto";
      await title.trigger("input");
      (title.element as HTMLInputElement).value = "Stock ";
      await title.trigger("input");
      expect(lastUpdate(wrapper)).toBeUndefined();
      vi.advanceTimersByTime(300);
      expect(wrapper.emitted("update:config")).toHaveLength(1);
      expect(lastUpdate(wrapper)).toEqual({ ...bar, title: "Stock" });
      // Spaces typed stay in the input until it is left.
      expect((title.element as HTMLInputElement).value).toBe("Stock ");

      const name = wrapper.findAll('[data-testid="chart-style-name"]')[1]!;
      (name.element as HTMLInputElement).value = "Pens";
      await name.trigger("input");
      vi.advanceTimersByTime(300);
      expect(lastUpdate(wrapper)).toEqual({ ...bar, names: { pen: "Pens" } });
    });

    it("applies at once when left, or not after a reset", async () => {
      vi.useFakeTimers();
      const wrapper = mountStyle({ ...bar, title: "Old" });
      const title = find(wrapper, "chart-style-title");
      (title.element as HTMLInputElement).value = "New";
      await title.trigger("input");
      await title.trigger("change");
      vi.advanceTimersByTime(300);
      expect(wrapper.emitted("update:config")).toHaveLength(1);

      await title.trigger("input");
      await find(wrapper, "chart-style-reset").trigger("click");
      vi.advanceTimersByTime(300);
      expect(lastUpdate(wrapper)).toEqual(bar);

      expect(wrapper.emitted("update:config")).toHaveLength(2);
    });
  });

  it("names the items as the chart draws them", () => {
    const caption = (config: ChartConfig) =>
      mountStyle(config).find(".items-caption").text();
    expect(caption(bar)).toBe("Bars");
    expect(caption({ ...bar, kind: "donut" })).toBe("Slices");
    expect(caption({ ...bar, kind: "line", split: { by: "query" } })).toBe(
      "Lines",
    );
  });

  it("changes the stored chart, not the one shown", async () => {
    const saved: ChartConfig = {
      ...bar,
      kind: "donut",
      measure: { aggregate: "avg", key: "price" },
    };
    const shown: ChartConfig = {
      ...saved,
      measure: { aggregate: "sum", key: "price" },
    };
    const wrapper = mountStyle(shown, { saved });
    await find(wrapper, "chart-style-title").setValue("Prices");
    expect(lastUpdate(wrapper)).toEqual({ ...saved, title: "Prices" });
  });

  it("resets the style", async () => {
    expect(find(mountStyle(), "chart-style-reset").attributes("disabled")).toBe(
      "",
    );
    for (const style of [
      { title: "Stock" },
      { color: 0 },
      { colors: { book: 1 } },
      { names: { book: "Books" } },
    ]) {
      const wrapper = mountStyle({ ...bar, ...style });
      await find(wrapper, "chart-style-reset").trigger("click");
      expect(lastUpdate(wrapper)).toEqual(bar);
    }
  });

  it("hides the item list when nothing can be picked", () => {
    const wrapper = mountStyle({ ...bar, kind: "stat" }, { items: [] });
    expect(find(wrapper, "chart-style-items").exists()).toBe(false);
  });
});
