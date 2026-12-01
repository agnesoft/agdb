import { describe, expect, it, vi } from "vitest";
vi.mock("@agnesoft/agdb_api", async (importOriginal) => {
  return await importOriginal<typeof import("@agnesoft/agdb_api")>();
});
import { mount } from "@vue/test-utils";
import { nextTick } from "vue";
import ResultsTable from "./ResultsTable.vue";
import { setupPrintTheme } from "@agdb-studio/common/src/composables/print/print";

const s = (value: string) => ({ String: value });

describe("ResultsTable", () => {
  it("renders one column per distinct key and edge endpoints", () => {
    const wrapper = mount(ResultsTable, {
      props: {
        results: [
          {
            result: 2,
            elements: [
              {
                id: 1,
                from: 0,
                to: 0,
                values: [{ key: s("name"), value: s("A") }],
              },
              {
                id: -2,
                from: 1,
                to: 3,
                values: [{ key: s("w"), value: { I64: 5 } }],
              },
            ],
          },
        ],
      },
    });
    const headers = wrapper.findAll("th").map((th) => th.text());
    expect(headers).toEqual(["", "id", "from", "to", "name", "w"]);
    const rows = wrapper.findAll("[data-testid=results-table-row]");
    expect(rows[0]?.findAll("td").map((td) => td.text())).toEqual([
      "⋮",
      "1",
      "",
      "",
      "A",
      "",
    ]);
    expect(rows[1]?.findAll("td").map((td) => td.text())).toEqual([
      "⋮",
      "-2",
      "1",
      "3",
      "",
      "5",
    ]);
  });

  it("labels id 0 rows and hides their menu", async () => {
    const wrapper = mount(ResultsTable, {
      props: {
        results: [
          {
            result: 1,
            elements: [
              {
                id: 0,
                from: 0,
                to: 0,
                values: [{ key: s("idx"), value: { U64: 3 } }],
              },
            ],
          },
        ],
      },
    });
    expect(wrapper.find("th").exists()).toBe(true);
    expect(wrapper.findAll("th").map((th) => th.text())).toEqual([
      "",
      "id",
      "idx",
    ]);
    expect(wrapper.text()).toContain("(database)");
    expect(wrapper.find("[data-testid=results-row-menu]").exists()).toBe(false);
    await wrapper
      .find("[data-testid=results-table-row]")
      .trigger("contextmenu");
    expect(wrapper.emitted("menu")).toBeUndefined();
  });

  it("emits menu events from the button and context menu", async () => {
    const element = { id: 1, from: 0, to: 0, values: [] };
    const wrapper = mount(ResultsTable, {
      props: { results: [{ result: 1, elements: [element] }] },
    });
    // A pointer click has a position (and a click count, detail).
    const pointer = (type: string, clientX: number, clientY: number) =>
      new MouseEvent(type, { bubbles: true, detail: 1, clientX, clientY });
    wrapper
      .find("[data-testid=results-row-menu]")
      .element.dispatchEvent(pointer("click", 3, 4));
    wrapper
      .find("[data-testid=results-table-row]")
      .element.dispatchEvent(pointer("contextmenu", 5, 6));
    expect(wrapper.emitted("menu")).toEqual([
      [element, 3, 4],
      [element, 5, 6],
    ]);
  });

  it("opens the menu below its button when pressed with a key", async () => {
    const element = { id: 1, from: 0, to: 0, values: [] };
    const wrapper = mount(ResultsTable, {
      props: { results: [{ result: 1, elements: [element] }] },
    });
    const button = wrapper.find("[data-testid=results-row-menu]");
    expect(button.attributes("aria-label")).toBe("Actions for element 1");
    vi.spyOn(button.element, "getBoundingClientRect").mockReturnValue({
      left: 10,
      bottom: 30,
    } as DOMRect);
    // A key press clicks with no pointer position (detail 0).
    await button.trigger("click");
    expect(wrapper.emitted("menu")).toEqual([[element, 10, 30]]);
  });

  it("shows an empty state", () => {
    const wrapper = mount(ResultsTable, { props: { results: [] } });
    expect(wrapper.text()).toContain("No elements.");
  });
});

describe("ResultsTable deduplication and aliases", () => {
  const node = (id: number, key: string, value: string) => ({
    id,
    from: 0,
    to: 0,
    values: [{ key: s(key), value: s(value) }],
  });

  it("shows an element several queries returned once, with its results", () => {
    const wrapper = mount(ResultsTable, {
      props: {
        results: [
          { result: 1, elements: [node(1, "name", "A")] },
          {
            result: 2,
            elements: [node(1, "role", "admin"), node(2, "name", "B")],
          },
        ],
        aliasOf: (id: number) => (id === 1 ? "alice" : undefined),
      },
    });
    const headers = wrapper.findAll("th").map((th) => th.text());
    expect(headers).toEqual(["", "id", "alias", "result", "name", "role"]);
    const rows = wrapper
      .findAll("[data-testid=results-table-row]")
      .map((row) => row.findAll("td").map((td) => td.text()));
    expect(rows).toEqual([
      ["⋮", "1", "alice", "#0, #1", "A", "admin"],
      ["⋮", "2", "", "#1", "B", ""],
    ]);
  });

  it("pages through big results", async () => {
    const many = (count: number) => [
      {
        result: count,
        elements: Array.from({ length: count }, (_, i) => ({
          id: i + 1,
          from: 0,
          to: 0,
          values: [],
        })),
      },
    ];
    const wrapper = mount(ResultsTable, { props: { results: many(250) } });
    const rows = () => wrapper.findAll("[data-testid=results-table-row]");
    const firstId = () => rows()[0]?.find(".id").text();
    const prev = () => wrapper.find("[data-testid=results-prev]");
    const next = () => wrapper.find("[data-testid=results-next]");
    const label = () => wrapper.find("[data-testid=results-page]").text();

    expect(rows()).toHaveLength(100);
    expect(label()).toBe("Rows 1–100 of 250");
    expect(prev().attributes("disabled")).toBeDefined();

    await next().trigger("click");
    await next().trigger("click");
    expect(rows()).toHaveLength(50);
    expect(firstId()).toBe("201");
    expect(label()).toBe("Rows 201–250 of 250");
    expect(next().attributes("disabled")).toBeDefined();

    await prev().trigger("click");
    expect(firstId()).toBe("101");

    // New results start on the first page.
    await wrapper.setProps({ results: many(120) });
    await nextTick();
    expect(firstId()).toBe("1");

    // A printout has every row.
    const stopPrint = setupPrintTheme();
    window.dispatchEvent(new Event("beforeprint"));
    await nextTick();
    expect(rows()).toHaveLength(120);
    window.dispatchEvent(new Event("afterprint"));
    stopPrint();
    await nextTick();
    expect(rows()).toHaveLength(100);

    await wrapper.setProps({ results: many(20) });
    expect(wrapper.find("[data-testid=results-pager]").exists()).toBe(false);
  });
});
