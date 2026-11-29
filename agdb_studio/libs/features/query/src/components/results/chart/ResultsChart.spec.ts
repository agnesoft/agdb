import { afterEach, describe, expect, it, vi } from "vitest";
vi.mock("@agnesoft/agdb_api", async (importOriginal) => {
  return await importOriginal<typeof import("@agnesoft/agdb_api")>();
});
const { size } = vi.hoisted(() => ({
  size: { width: 400, height: 200 },
}));
vi.mock("@vueuse/core", async (importOriginal) => {
  const { ref } = await import("vue");
  return {
    ...(await importOriginal<typeof import("@vueuse/core")>()),
    // jsdom lays nothing out.
    useElementSize: () => ({
      width: ref(size.width),
      height: ref(size.height),
    }),
  };
});
import { mount } from "@vue/test-utils";
import ResultsChart from "./ResultsChart.vue";
import type { ChartConfig } from "../../../utils/chartConfig";
import type { ChartQuery } from "../../../utils/chartData";
import {
  chartElement as el,
  chartResult as result,
} from "../../../utils/chartTestData";

const shop = [
  result([
    el(1, { type: "book", price: 10 }),
    el(2, { type: "book", price: 30 }),
    el(3, { type: "pen", price: 2 }),
    el(4, { price: 7 }),
  ]),
];

const config = (change: Partial<ChartConfig> = {}): ChartConfig => ({
  kind: "bar",
  groupBy: { by: "property", key: "type" },
  measure: { aggregate: "count" },
  ...change,
});

const mountChart = (
  props: Partial<InstanceType<typeof ResultsChart>["$props"]> = {},
) =>
  mount(ResultsChart, {
    props: { results: shop, ran: true, ...props },
    attachTo: document.body,
    // The style dialog renders in place, where the wrapper finds it.
    global: { stubs: { teleport: true } },
  });

const text = (wrapper: ReturnType<typeof mountChart>, testId: string) =>
  wrapper.find(`[data-testid="${testId}"]`).text();

describe("ResultsChart", () => {
  it("shows a suggested chart until one is set up", () => {
    const wrapper = mountChart();
    expect(text(wrapper, "chart-title")).toBe("Count by type");
    expect(wrapper.find('[data-testid="chart-bar"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="chart-settings"]').exists()).toBe(true);
    // The numbers for screen readers.
    expect(text(wrapper, "chart-data-table")).toContain("book2");
    expect(text(wrapper, "chart-footnote")).toBe(
      '1 element without "type" left out',
    );
  });

  it("draws each chart type", () => {
    const kinds = {
      line: "chart-line",
      donut: "chart-donut",
      stat: "chart-stat",
    } as const;
    for (const [kind, testId] of Object.entries(kinds)) {
      const wrapper = mountChart({
        config: config({ kind: kind as ChartConfig["kind"] }),
      });
      expect(wrapper.find(`[data-testid="${testId}"]`).exists()).toBe(true);
    }
    const stat = mountChart({
      config: config({
        kind: "stat",
        measure: { aggregate: "sum", key: "price" },
      }),
    });
    expect(stat.find('[data-testid="chart-stat"]').text()).toContain("49");
  });

  it("passes setting changes on", async () => {
    const wrapper = mountChart({ config: config() });
    await wrapper.find('[data-testid="chart-kind-line"]').trigger("click");
    expect(wrapper.emitted("update:config")?.[0]?.[0]).toEqual(
      config({ kind: "line" }),
    );
  });

  it("says what is missing instead of an empty chart", () => {
    const empty = (props: Parameters<typeof mountChart>[0]) =>
      mountChart(props).find('[data-testid="chart-empty"]').text();
    expect(empty({ ran: false })).toMatch(/run the query/);
    expect(empty({ results: [], config: config() })).toMatch(/no results/);
    expect(
      empty({ config: config({ groupBy: { by: "property", key: "color" } }) }),
    ).toMatch(/No element has "color"/);
    expect(
      empty({ config: config({ measure: { aggregate: "sum", key: "size" } }) }),
    ).toMatch(/number in "size"/);
    expect(
      empty({
        results: [result([], 0)],
        config: config({ kind: "donut", groupBy: { by: "query" } }),
      }),
    ).toMatch(/positive values/);
    // Values that are all zero or less are there, just not for a donut.
    expect(
      empty({
        results: [result([el(1, { type: "a", price: -3 })])],
        config: config({
          kind: "donut",
          measure: { aggregate: "sum", key: "price" },
        }),
      }),
    ).toMatch(/positive values/);
    // Grouped by query, every query has a count to show.
    const byQuery = mountChart({
      results: [result([el(1, { type: "a" })])],
      config: config({ groupBy: { by: "query" } }),
    });
    expect(byQuery.find('[data-testid="chart-empty"]').exists()).toBe(false);
  });

  it("notes what was left out of the chart", () => {
    const wrapper = mountChart({
      results: [
        result([
          ...Array.from({ length: 7 }, (_, i) =>
            el(i + 1, { type: `t${i}`, price: i - 1 }),
          ),
          el(20, { type: "x" }),
          el(21, { type: "y" }),
        ]),
      ],
      config: config({
        kind: "donut",
        measure: { aggregate: "sum", key: "price" },
      }),
    });
    expect(text(wrapper, "chart-footnote")).toBe(
      '2 elements without "type" or "price" left out · 3 smaller groups in "Other" · 1 group of zero or less not shown',
    );
  });

  it("names folded queries as queries", () => {
    const wrapper = mountChart({
      results: [1, 2, 3, 4, 5, 6].map((count) => result([], count)),
      config: config({ kind: "donut", groupBy: { by: "query" } }),
    });
    expect(text(wrapper, "chart-footnote")).toBe(
      '2 smaller queries in "Other"',
    );
  });

  it("shows a donut of an average as a sum", () => {
    const wrapper = mountChart({
      config: config({
        kind: "donut",
        measure: { aggregate: "avg", key: "price" },
      }),
    });
    expect(text(wrapper, "chart-title")).toBe("Sum of price by type");
  });

  it("changes the stored chart, not the one shown", async () => {
    const avg = config({
      kind: "donut",
      measure: { aggregate: "avg", key: "price" },
    });
    const wrapper = mountChart({ config: avg });
    await wrapper.find('[data-testid="chart-kind-bar"]').trigger("click");
    expect(wrapper.emitted("update:config")?.[0]?.[0]).toEqual({
      ...avg,
      kind: "bar",
    });
  });

  it("draws a line per query of the batch", () => {
    const batch = [
      result([el(1, { type: "book" }), el(2, { type: "pen" })]),
      result([el(3, { type: "pen" }), el(4, {})]),
    ];
    const wrapper = mountChart({
      results: batch,
      queries: [{ label: "#1 books" }, { label: "#2 pens" }],
      config: config({ kind: "line", split: { by: "query" } }),
    });
    expect(text(wrapper, "chart-title")).toBe("Count by type, per query");
    expect(wrapper.findAll(".line")).toHaveLength(2);
    expect(wrapper.find(".line").attributes("style")).toContain(
      "--graph-palette-1",
    );
    // A column per query; "–" where a query has no such group.
    const table = wrapper.find('[data-testid="chart-data-table"]');
    expect(table.findAll("thead th").map((th) => th.text())).toEqual([
      "#1 books",
      "#2 pens",
    ]);
    expect(table.findAll("tbody tr").map((tr) => tr.text())).toEqual([
      "book1–",
      "pen11",
    ]);
    expect(text(wrapper, "chart-footnote")).toBe(
      '1 element without "type" left out',
    );
    // Missing keys say so, as for one line.
    expect(
      mountChart({
        results: batch,
        config: config({
          kind: "line",
          split: { by: "query" },
          groupBy: { by: "property", key: "colour" },
        }),
      })
        .find('[data-testid="chart-empty"]')
        .text(),
    ).toMatch(/No element has "colour"/);
  });

  it("folds the queries past the palette into a grey Other line", () => {
    const wrapper = mountChart({
      results: Array.from({ length: 6 }, (_, i) =>
        result([el(i + 1, { type: "t" })]),
      ),
      config: config({ kind: "line", split: { by: "query" } }),
    });
    const lines = wrapper.findAll(".line");
    expect(lines).toHaveLength(5);
    expect(lines[4]!.attributes("style")).toContain("--graph-uncolored-color");
    expect(text(wrapper, "chart-footnote")).toBe('2 more queries in "Other"');
  });

  it("draws a saved line by query as bars", () => {
    const wrapper = mountChart({
      config: config({ kind: "line", groupBy: { by: "query" } }),
    });
    expect(wrapper.find('[data-testid="chart-bar"]').exists()).toBe(true);
  });

  it("waits for the chart area to be laid out", () => {
    size.width = 0;
    const wrapper = mountChart();
    expect(wrapper.find('[data-testid="chart-bar"]').exists()).toBe(false);
    size.width = 400;
  });

  it("opens the settings in a popover when compact", async () => {
    const wrapper = mountChart({ compact: true, config: config() });
    const settings = () => wrapper.find('[data-testid="chart-settings"]');
    expect(settings().exists()).toBe(false);
    const toggle = wrapper.find('[data-testid="chart-settings-toggle"]');
    await toggle.trigger("click");
    expect(toggle.attributes("aria-expanded")).toBe("true");
    await wrapper.find('[data-testid="chart-kind-stat"]').trigger("click");
    expect(wrapper.emitted("update:config")).toHaveLength(1);
    await settings().trigger("keydown", { key: "Escape" });
    expect(settings().exists()).toBe(false);
    await toggle.trigger("click");
    // The outside click handler skips clicks in the same tick as the last one.
    await new Promise((resolve) => setTimeout(resolve));
    document.body.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    document.body.click();
    await wrapper.vm.$nextTick();
    expect(settings().exists()).toBe(false);
    wrapper.unmount();
  });

  describe("style", () => {
    afterEach(() => vi.useRealTimers());

    const fills = (wrapper: ReturnType<typeof mountChart>) =>
      wrapper
        .findAll('[data-testid="chart-bar"] path')
        .map((p) => p.attributes("style"));

    it("shows a custom title and given names", () => {
      const wrapper = mountChart({
        config: config({ title: "Stock", names: { book: "Books" } }),
      });
      expect(text(wrapper, "chart-title")).toBe("Stock");
      expect(text(wrapper, "chart-bar")).toContain("Books");
      const table = wrapper.find('[data-testid="chart-data-table"]');
      expect(table.find("caption").text()).toBe("Stock");
      expect(table.findAll("tbody th").map((th) => th.text())).toEqual([
        "Books",
        "pen",
      ]);
    });

    it("colours bars with the chart colour and picked colours", () => {
      const wrapper = mountChart({
        config: config({ color: 2, colors: { pen: 5 } }),
      });
      const [book, pen] = fills(wrapper);
      expect(book).toContain("--graph-palette-3");
      expect(pen).toContain("--graph-palette-6");
    });

    it("colours bars by query as their rows, unless picked", () => {
      const wrapper = mountChart({
        results: [result([], 3), result([], 1)],
        queries: [
          { label: "#1 a", rowId: "a", slot: 4 },
          { label: "#2 b", rowId: "b" },
        ],
        config: config({ groupBy: { by: "query" } }),
      });
      const [a, b] = fills(wrapper);
      expect(a).toContain("--graph-palette-5");
      expect(b).toContain("--graph-palette-1");
    });

    it("keeps row colours of bars by query over the chart colour", () => {
      const wrapper = mountChart({
        results: [result([], 3), result([], 1)],
        queries: [
          { label: "#1 a", rowId: "a", slot: 4 },
          { label: "#2 b", rowId: "b" },
        ],
        config: config({ groupBy: { by: "query" }, color: 2 }),
      });
      const [a, b] = fills(wrapper);
      expect(a).toContain("--graph-palette-5");
      expect(b).toContain("--graph-palette-3");
    });

    it("keeps donut slices and lines by query apart from row colours", () => {
      const queries = [
        { label: "#1 a", rowId: "a", slot: 1 },
        { label: "#2 b", rowId: "b" },
      ];
      const donut = mountChart({
        results: [result([], 3), result([], 1)],
        queries,
        config: config({ kind: "donut", groupBy: { by: "query" } }),
      });
      const slices = donut
        .findAll('[data-testid="chart-donut"] path')
        .map((p) => p.attributes("style"));
      expect(slices[0]).toContain("--graph-palette-2");
      expect(slices[1]).toContain("--graph-palette-1");

      const lines = mountChart({
        results: [
          result([el(1, { type: "book" })]),
          result([el(2, { type: "pen" })]),
        ],
        queries,
        config: config({ kind: "line", split: { by: "query" } }),
      }).findAll(".line");
      expect(lines[0]!.attributes("style")).toContain("--graph-palette-2");
      expect(lines[1]!.attributes("style")).toContain("--graph-palette-1");
    });

    it("keeps default colours apart from picked ones", () => {
      const three = [
        result([
          el(1, { type: "a" }),
          el(2, { type: "a" }),
          el(3, { type: "a" }),
          el(4, { type: "b" }),
          el(5, { type: "b" }),
          el(6, { type: "c" }),
        ]),
      ];
      // "a" takes the colour "c" had by default: only "c" moves, to the
      // one "a" left; "b" keeps its own.
      const slices = mountChart({
        results: three,
        config: config({ kind: "donut", colors: { a: 2 } }),
      })
        .findAll('[data-testid="chart-donut"] path')
        .map((p) => p.attributes("style"));
      expect(slices[0]).toContain("--graph-palette-3");
      expect(slices[1]).toContain("--graph-palette-2");
      expect(slices[2]).toContain("--graph-palette-1");

      const lines = mountChart({
        results: [
          result([el(1, { type: "book" })]),
          result([el(2, { type: "pen" })]),
        ],
        queries: [
          { label: "#1 a", rowId: "a" },
          { label: "#2 b", rowId: "b" },
        ],
        config: config({
          kind: "line",
          split: { by: "query" },
          colors: { b: 0 },
        }),
      }).findAll(".line");
      expect(lines[0]!.attributes("style")).toContain("--graph-palette-2");
      expect(lines[1]!.attributes("style")).toContain("--graph-palette-1");
    });

    it("offers the chart colour while some bar takes it", async () => {
      const chartColor = async (queries: ChartQuery[]) => {
        const wrapper = mountChart({
          results: [result([], 3), result([], 1)],
          queries,
          config: config({ groupBy: { by: "query" } }),
        });
        await wrapper
          .find('[data-testid="chart-style-toggle"]')
          .trigger("click");
        return wrapper.find('[data-testid="chart-style-color"]').exists();
      };
      expect(
        await chartColor([
          { label: "#1 a", rowId: "a", slot: 1 },
          { label: "#2 b", rowId: "b" },
        ]),
      ).toBe(true);
      expect(
        await chartColor([
          { label: "#1 a", rowId: "a", slot: 1 },
          { label: "#2 b", rowId: "b", slot: 2 },
        ]),
      ).toBe(false);
    });

    it("opens the style in a dialog, closing the compact settings", async () => {
      const wrapper = mountChart({ compact: true, config: config() });
      const dialog = () => wrapper.find('[data-testid="chart-style-dialog"]');
      const openStyle = async () => {
        await wrapper
          .find('[data-testid="chart-settings-toggle"]')
          .trigger("click");
        await wrapper
          .find('[data-testid="chart-style-toggle"]')
          .trigger("click");
      };
      await openStyle();
      expect(dialog().exists()).toBe(true);
      expect(wrapper.find('[data-testid="chart-settings"]').exists()).toBe(
        false,
      );
      // Edits made in it apply to the chart.
      await wrapper.find('[data-testid="chart-style-title"]').setValue("Stock");
      expect(
        wrapper.emitted<[ChartConfig]>("update:config")?.at(-1)?.[0],
      ).toEqual(config({ title: "Stock" }));
      await wrapper.find('[data-testid="chart-style-done"]').trigger("click");
      expect(dialog().exists()).toBe(false);
      wrapper.unmount();
    });

    it("offers the lines per query, not Other, for colours and names", async () => {
      const batch = Array.from({ length: 6 }, (_, i) =>
        result([el(i + 1, { type: "book" })]),
      );
      const wrapper = mountChart({
        results: batch,
        queries: batch.map((_, i) => ({
          label: `#${i + 1} q`,
          rowId: `r${i}`,
        })),
        config: config({ kind: "line", split: { by: "query" } }),
      });
      await wrapper.find('[data-testid="chart-style-toggle"]').trigger("click");
      expect(wrapper.findAll(".data-label").map((l) => l.text())).toEqual([
        "#1 q",
        "#2 q",
        "#3 q",
        "#4 q",
      ]);
      wrapper.unmount();
    });

    it("applies a title typed just before the dialog closes", async () => {
      vi.useFakeTimers();
      const wrapper = mountChart({ config: config() });
      await wrapper.find('[data-testid="chart-style-toggle"]').trigger("click");
      const title = wrapper.find('[data-testid="chart-style-title"]');
      (title.element as HTMLInputElement).value = "Stock";
      await title.trigger("input");
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
      await wrapper.vm.$nextTick();
      expect(wrapper.find('[data-testid="chart-style-dialog"]').exists()).toBe(
        false,
      );
      expect(
        wrapper.emitted<[ChartConfig]>("update:config")?.at(-1)?.[0],
      ).toEqual(config({ title: "Stock" }));
      wrapper.unmount();
    });

    it.each([
      { compact: false, back: "chart-style-toggle" },
      { compact: true, back: "chart-settings-toggle" },
    ])(
      "gives the focus back to where the dialog was opened (compact: $compact)",
      async ({ compact, back }) => {
        const wrapper = mountChart({ compact, config: config() });
        if (compact) {
          await wrapper
            .find('[data-testid="chart-settings-toggle"]')
            .trigger("click");
        }
        await wrapper
          .find('[data-testid="chart-style-toggle"]')
          .trigger("click");
        await wrapper.find('[data-testid="chart-style-done"]').trigger("click");
        await wrapper.vm.$nextTick();
        expect(
          (document.activeElement as HTMLElement).getAttribute("data-testid"),
        ).toBe(back);
        wrapper.unmount();
      },
    );

    it("reads a single line's X labels as they are, not renamed", () => {
      const wrapper = mountChart({
        config: config({ kind: "line", names: { book: "Books" } }),
      });
      const table = wrapper.find('[data-testid="chart-data-table"]');
      expect(table.findAll("tbody th").map((th) => th.text())).toEqual([
        "book",
        "pen",
      ]);
    });

    it("offers no style for groups whose value cannot key one", async () => {
      const wrapper = mountChart({
        results: [result([el(1, { type: "" }), el(2, { type: "pen" })])],
        config: config(),
      });
      await wrapper.find('[data-testid="chart-style-toggle"]').trigger("click");
      expect(wrapper.findAll(".data-label").map((l) => l.text())).toEqual([
        "pen",
      ]);
    });

    it("ignores inherited members as names and colours", () => {
      const wrapper = mountChart({
        results: [
          result([el(1, { type: "constructor" }), el(2, { type: "toString" })]),
        ],
        config: config({ names: { book: "Books" }, colors: { book: 1 } }),
      });
      expect(text(wrapper, "chart-bar")).toContain("constructor");
      expect(text(wrapper, "chart-bar")).not.toContain("native code");
      for (const fill of fills(wrapper)) {
        expect(fill).toContain("--graph-palette-1)");
      }
    });

    it("colours donut slices as picked, else by place", () => {
      const wrapper = mountChart({
        config: config({ kind: "donut", colors: { pen: 6 } }),
      });
      const slices = wrapper
        .findAll('[data-testid="chart-donut"] path')
        .map((p) => p.attributes("style"));
      expect(slices[0]).toContain("--graph-palette-1");
      expect(slices[1]).toContain("--graph-palette-7");
    });

    it("names and colours lines per query; one line takes the chart colour", () => {
      const batch = [
        result([el(1, { type: "book" })]),
        result([el(2, { type: "pen" })]),
      ];
      const split = mountChart({
        results: batch,
        queries: [
          { label: "#1 a", rowId: "a" },
          { label: "#2 b", rowId: "b", slot: 3 },
        ],
        config: config({
          kind: "line",
          split: { by: "query" },
          names: { a: "Books" },
          colors: { a: 5 },
        }),
      });
      const lines = split.findAll(".line");
      expect(lines[0]!.attributes("style")).toContain("--graph-palette-6");
      expect(lines[1]!.attributes("style")).toContain("--graph-palette-4");
      expect(text(split, "chart-line-legend")).toContain("Books");
      const table = split.find('[data-testid="chart-data-table"]');
      expect(table.findAll("thead th").map((th) => th.text())).toEqual([
        "Books",
        "#2 b",
      ]);

      const one = mountChart({ config: config({ kind: "line", color: 1 }) });
      expect(one.find(".line").attributes("style")).toContain(
        "--graph-palette-2",
      );
    });

    it("offers the drawn items for colours and names", async () => {
      const wrapper = mountChart({ config: config() });
      await wrapper.find('[data-testid="chart-style-toggle"]').trigger("click");
      const names = wrapper.findAll('[data-testid="chart-style-name"]');
      expect(wrapper.findAll(".data-label").map((l) => l.text())).toEqual([
        "book",
        "pen",
      ]);
      expect(
        wrapper
          .find('[data-testid="chart-style-title"]')
          .attributes("placeholder"),
      ).toBe("Count by type");
      await names[0]!.setValue("Books");
      expect(
        wrapper.emitted<[ChartConfig]>("update:config")?.at(-1)?.[0],
      ).toEqual(config({ names: { book: "Books" } }));
    });

    it("offers no items for a stat or a single line", async () => {
      for (const kind of ["stat", "line"] as const) {
        const wrapper = mountChart({ config: config({ kind }) });
        await wrapper
          .find('[data-testid="chart-style-toggle"]')
          .trigger("click");
        expect(wrapper.find('[data-testid="chart-style-items"]').exists()).toBe(
          false,
        );
      }
    });
  });

  describe("exportTable", () => {
    const exported = (props: Parameters<typeof mountChart>[0]) =>
      (
        mountChart(props).vm as unknown as {
          exportTable: () => { headers: string[]; rows: unknown[][] };
        }
      ).exportTable();

    it("gives the bars with their names", () => {
      expect(
        exported({ config: config({ names: { book: "Books" } }) }),
      ).toEqual({
        headers: ["type", "Count by type"],
        rows: [
          ["Books", 2],
          ["pen", 1],
        ],
      });
    });

    it("gives the points of a line", () => {
      expect(exported({ config: config({ kind: "line" }) }).rows).toEqual([
        ["book", 2],
        ["pen", 1],
      ]);
    });

    it("gives a column per query of a split line", () => {
      expect(
        exported({
          results: [
            result([el(1, { type: "book" }), el(2, { type: "pen" })]),
            result([el(3, { type: "pen" })]),
          ],
          queries: [{ label: "#1 books" }, { label: "#2 pens" }],
          config: config({ kind: "line", split: { by: "query" } }),
        }),
      ).toEqual({
        headers: ["type", "#1 books", "#2 pens"],
        rows: [
          ["book", 1, undefined],
          ["pen", 1, 1],
        ],
      });
    });

    it("gives the queries of a chart by query and no rows when empty", () => {
      expect(
        exported({ config: config({ groupBy: { by: "query" } }) }).headers,
      ).toEqual(["query", "Count by query"]);
      expect(
        exported({
          config: config({ groupBy: { by: "property", key: "colour" } }),
        }).rows,
      ).toEqual([]);
    });
  });
});
