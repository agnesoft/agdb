import { beforeEach, describe, expect, it, vi } from "vitest";
vi.mock("@agnesoft/agdb_api", async (importOriginal) => {
  return await importOriginal<typeof import("@agnesoft/agdb_api")>();
});
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { defineComponent, h, nextTick, ref } from "vue";
import {
  QueryBuilder,
  type DbKeyValue,
  type QueryResult,
  type QueryType,
} from "@agnesoft/agdb_api";

const { exec, execMut, captured, downloadFile, downloadJson, printElement } =
  vi.hoisted(() => ({
    downloadFile: vi.fn(),
    downloadJson: vi.fn(),
    printElement: vi.fn(),
    exec: vi.fn(),
    execMut: vi.fn(),
    captured: { actions: undefined as unknown },
  }));

vi.mock("../../composables/dbExec", () => ({
  useDbExec: () => ({ exec, execMut, route: { params: {} } }),
  useMinimalRoute: () => ({ params: { owner: "ann", db: "mydb" } }),
}));
vi.mock("@agdb-studio/common/src/utils/export/download", async (original) => ({
  ...(await original<
    typeof import("@agdb-studio/common/src/utils/export/download")
  >()),
  downloadFile,
  downloadJson,
}));
vi.mock(
  "@agdb-studio/common/src/composables/print/print",
  async (original) => ({
    ...(await original<
      typeof import("@agdb-studio/common/src/composables/print/print")
    >()),
    printElement,
  }),
);

vi.mock("../graph/QueryGraph.vue", async () => {
  const { useGraphActions } = await import("../../composables/graphActions");
  return {
    default: defineComponent({
      setup() {
        captured.actions = useGraphActions();
        return () => h("div", { class: "mock-query-graph" });
      },
    }),
  };
});

import QueryResults from "./QueryResults.vue";
import ColorsPanel from "../graph/ColorsPanel.vue";
import { useQueryStore } from "../../composables/queryStore";
import { MAX_GRAPH_NODES } from "../../composables/graphData";
import type { GraphActions } from "../../composables/graphActions";
import type { GraphNode, QueryStep } from "../../composables/types";

const store = useQueryStore();
const el = (id: number, from = 0, to = 0) => ({ id, from, to, values: [] });

/** Stored values by element id, served to `select().ids()` queries. */
const db = new Map<number, DbKeyValue[]>();
const serveStoredValues = async (queries: QueryType[]) =>
  queries.map((query) => {
    const ids =
      "SelectValues" in query && "Ids" in query.SelectValues.ids
        ? query.SelectValues.ids.Ids.flatMap((id) =>
            "Id" in id ? [id.Id] : [],
          )
        : [];
    const elements = ids.flatMap((id) => {
      const values = db.get(id);
      return values ? [{ id, from: 0, to: 0, values }] : [];
    });
    return { result: elements.length, elements };
  });

const run = async (
  results: QueryResult[],
  steps: QueryStep["type"][] = ["select"],
  tab: "exec" | "exec_mut" = "exec",
) => {
  const query = store.getQuery("q1");
  if (!query) throw new Error("missing query");
  query.value.rows[tab] = [
    { id: "r", steps: steps.map((type) => ({ id: type, type })) },
  ];
  // Sets lastRun too, like a real run.
  store.setQueryResults("q1", tab, results, {
    stepTypes: steps,
    rowIds: ["r"],
  });
  await nextTick();
};

const mountResults = (
  props: {
    keepView?: boolean;
    compact?: boolean;
    toolbarTo?: HTMLElement;
    collapseViews?: boolean;
  } = {},
) =>
  mount(QueryResults, {
    props,
    attachTo: document.body,
    global: { provide: { queryId: ref("q1") } },
  });

const actions = () => captured.actions as GraphActions;
/** The colours panel, teleported out of the results. */
const panel = (wrapper: VueWrapper) => wrapper.findComponent(ColorsPanel);

describe("QueryResults", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    exec.mockReset();
    exec.mockResolvedValue(undefined);
    db.clear();
    store.clearQueries();
    store.addQuery({ id: "q1" });
    captured.actions = undefined;
    document.body.innerHTML = "";
  });

  it("shows the graph and a hint before the first run", () => {
    const wrapper = mountResults();
    expect(wrapper.find(".mock-query-graph").exists()).toBe(true);
    expect(wrapper.text()).toContain("Run a query to see results.");
    expect(wrapper.find("[data-testid=view-scalar]").exists()).toBe(false);
    wrapper.unmount();
  });

  it("shows why the last run failed and dims results while running", async () => {
    const wrapper = mountResults();
    expect(wrapper.find("[data-testid=query-run-error]").exists()).toBe(false);

    store.setQueryError("q1", "Database not found");
    await nextTick();
    const error = wrapper.find("[data-testid=query-run-error]");
    expect(error.attributes("role")).toBe("alert");
    expect(error.text()).toContain("Database not found");

    store.getQuery("q1")!.value.isRunning = true;
    await nextTick();
    const body = wrapper.find(".results-body");
    expect(body.classes()).toContain("stale");
    expect(body.attributes("aria-busy")).toBe("true");
    wrapper.unmount();
  });

  it("says when the graph leaves nodes out", async () => {
    const wrapper = mountResults();
    await run([{ result: 2, elements: [el(1), el(2)] }]);
    expect(wrapper.find("[data-testid=graph-capped]").exists()).toBe(false);

    const many = Array.from({ length: MAX_GRAPH_NODES + 5 }, (_, i) =>
      el(i + 1),
    );
    await run([{ result: many.length, elements: many }]);
    const note = wrapper.find("[data-testid=graph-capped]");
    expect(note.text()).toContain(MAX_GRAPH_NODES.toLocaleString());
    expect(note.text()).toContain((MAX_GRAPH_NODES + 5).toLocaleString());
    wrapper.unmount();
  });

  it("shows a scalar card for node count", async () => {
    const wrapper = mountResults();
    await run([{ result: 42, elements: [] }], ["select", "select.node_count"]);
    expect(wrapper.find("[data-testid=result-scalar]").text()).toContain(
      "Node count",
    );
    expect(wrapper.find("[data-testid=result-scalar]").text()).toContain("42");
    expect(wrapper.find("[data-testid=view-scalar]").exists()).toBe(true);
    expect(wrapper.find("[data-testid=results-chip]").text()).toBe(
      "result: 42",
    );
    wrapper.unmount();
  });

  it("labels mutation results as affected", async () => {
    const wrapper = mountResults();
    await run([{ result: 2, elements: [] }], ["insert"], "exec_mut");
    expect(wrapper.find("[data-testid=result-scalar]").text()).toContain(
      "Affected",
    );
    wrapper.unmount();
  });

  it("uses the table for metadata and the graph for elements", async () => {
    const wrapper = mountResults();
    await run([{ result: 1, elements: [el(1)] }], ["select", "select.keys"]);
    expect(wrapper.find("[data-testid=results-table]").exists()).toBe(true);
    await run([{ result: 2, elements: [el(1), el(-2, 1, 1)] }]);
    expect(wrapper.find(".mock-query-graph").exists()).toBe(true);
    expect(wrapper.find("[data-testid=results-chip]").text()).toContain(
      "1 nodes · 1 edges",
    );
    wrapper.unmount();
  });

  it("keeps a chosen view until the result shape changes", async () => {
    const wrapper = mountResults();
    await run([{ result: 1, elements: [el(1)] }]);
    await wrapper.find("[data-testid=view-json]").trigger("click");
    expect(wrapper.find("[data-testid=results-json]").exists()).toBe(true);

    await run([{ result: 1, elements: [el(2)] }]);
    expect(wrapper.find("[data-testid=results-json]").exists()).toBe(true);

    await run([{ result: 0, elements: [] }]);
    expect(wrapper.find("[data-testid=result-scalar]").exists()).toBe(true);

    await wrapper.find("[data-testid=view-table]").trigger("click");
    expect(wrapper.find("[data-testid=results-table]").exists()).toBe(true);
    wrapper.unmount();
  });

  it("keeps the chosen view in the store and starts from it", async () => {
    store.setView("q1", "json");
    const wrapper = mountResults();
    expect(wrapper.find("[data-testid=results-json]").exists()).toBe(true);
    // A run with results of the shape shown so far keeps a stored view.
    await run([{ result: 1, elements: [el(1)] }]);
    expect(wrapper.find("[data-testid=results-json]").exists()).toBe(true);
    await wrapper.find("[data-testid=view-table]").trigger("click");
    expect(store.getQuery("q1")?.value.view).toBe("table");
    // A different shape picks the view again and forgets the choice.
    await run([{ result: 0, elements: [] }]);
    expect(wrapper.find("[data-testid=result-scalar]").exists()).toBe(true);
    expect(store.getQuery("q1")?.value.view).toBeUndefined();
    wrapper.unmount();
  });

  it("switches views without a query store entry", async () => {
    const wrapper = mount(QueryResults, {
      attachTo: document.body,
      global: { provide: { queryId: ref(undefined) } },
    });
    await wrapper.find("[data-testid=view-json]").trigger("click");
    expect(wrapper.find("[data-testid=results-json]").exists()).toBe(true);
    expect(store.getQuery("q1")?.value.view).toBeUndefined();
    wrapper.unmount();
  });

  it("keeps a stored view across shape changes when asked to", async () => {
    store.setView("q1", "table");
    const wrapper = mountResults({ keepView: true });
    await run([{ result: 1, elements: [el(1)] }]);
    await run([{ result: 0, elements: [] }]);
    await run([{ result: 1, elements: [el(1)] }]);
    expect(wrapper.find("[data-testid=results-table]").exists()).toBe(true);
    expect(store.getQuery("q1")?.value.view).toBe("table");
    wrapper.unmount();
  });

  it("shows chips for batches, context, expanded elements and other ids", async () => {
    const wrapper = mountResults();
    store.setQueryResults("q1", "context", [{ result: 1, elements: [el(5)] }]);
    await run([
      { result: 1, elements: [el(0)] },
      { result: 1, elements: [el(1)] },
    ]);
    store.appendExpandedResults("q1", [{ result: 1, elements: [el(6)] }]);
    await nextTick();
    const chips = wrapper.findAll("[data-testid=results-chip]");
    expect(chips[0]?.text()).toContain("#1 · result: 1 · 1 other");
    expect(chips[1]?.text()).toContain("#2");
    expect(wrapper.text()).toContain("context: 1");
    expect(wrapper.text()).toContain("expanded: 1");
    wrapper.unmount();
  });

  it("counts unique elements when queries return the same ones", async () => {
    const wrapper = mountResults();
    await run([{ result: 1, elements: [el(1)] }]);
    expect(wrapper.find("[data-testid=results-unique-chip]").exists()).toBe(
      false,
    );
    await run([
      { result: 2, elements: [el(1), el(2)] },
      { result: 1, elements: [el(1)] },
    ]);
    expect(wrapper.find("[data-testid=results-unique-chip]").text()).toBe(
      "unique: 2",
    );
    wrapper.unmount();
  });

  it("opens the context menu and runs actions", async () => {
    const wrapper = mountResults();
    await run([{ result: 1, elements: [el(1)] }]);
    const node = actions().elementsById.value.get(1) as GraphNode;
    actions().openMenu(node, 10, 10);
    await nextTick();
    const menu = document.querySelector("[data-testid=graph-context-menu]");
    expect(menu?.textContent).toContain("node 1");
    document
      .querySelector<HTMLElement>("[data-testid=menu-item-view]")
      ?.click();
    await nextTick();
    expect(
      document.querySelector("[data-testid=graph-context-menu]"),
    ).toBeNull();
    expect(wrapper.find("[data-testid=element-details-panel]").exists()).toBe(
      true,
    );

    actions().openMenu(node, 10, 10);
    await nextTick();
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    await nextTick();
    expect(actions().menu.value).toBeUndefined();
    wrapper.unmount();
  });

  it("opens the menu from table rows, also for elements not in the graph", async () => {
    const wrapper = mountResults();
    // A dangling edge (its nodes are not loaded) is not part of the graph.
    await run(
      [{ result: 2, elements: [el(1), el(-7, 8, 9)] }],
      ["select", "select.keys"],
    );
    const buttons = wrapper.findAll("[data-testid=results-row-menu]");
    await buttons[0]?.trigger("click", { clientX: 1, clientY: 2 });
    expect(actions().menu.value?.element.id).toBe(1);
    await buttons[1]?.trigger("click", { clientX: 1, clientY: 2 });
    expect(actions().menu.value?.element.id).toBe(-7);
    wrapper.unmount();
  });

  it("edits, cancels, saves and closes the details panel", async () => {
    db.set(1, []);
    exec.mockImplementation(serveStoredValues);
    execMut.mockResolvedValue([]);
    const wrapper = mountResults();
    await run([{ result: 1, elements: [el(1)] }], ["select", "select.keys"]);
    const node = actions().elementsById.value.get(1) as GraphNode;
    actions().viewElement(node);
    await flushPromises();

    await wrapper.find("[data-testid=panel-edit]").trigger("click");
    expect(actions().panelMode.value).toBe("edit");
    await wrapper.find("[data-testid=panel-cancel]").trigger("click");
    expect(actions().panelMode.value).toBe("view");

    await wrapper.find("[data-testid=panel-edit]").trigger("click");
    await wrapper.find("[data-testid=panel-add-row]").trigger("click");
    await wrapper.find("[data-testid=panel-key-input]").setValue("k");
    await wrapper.find("form").trigger("submit");
    await flushPromises();
    expect(execMut).toHaveBeenCalled();
    expect(actions().panelMode.value).toBe("view");

    await wrapper.find("[data-testid=panel-close]").trigger("click");
    expect(wrapper.find("[data-testid=element-details-panel]").exists()).toBe(
      false,
    );
    wrapper.unmount();
  });

  it("shows all stored values, not only those the query returned", async () => {
    db.set(1, [{ key: { String: "name" }, value: { String: "Alice" } }]);
    exec.mockImplementation(serveStoredValues);
    const wrapper = mountResults();
    // e.g. select().edge_count(): only a computed value comes back.
    await run([
      {
        result: 1,
        elements: [
          {
            id: 1,
            from: 0,
            to: 0,
            values: [{ key: { String: "edge_count" }, value: { U64: 0 } }],
          },
        ],
      },
    ]);
    await flushPromises();
    const node = actions().elementsById.value.get(1);
    if (!node) throw new Error("missing node");
    actions().viewElement(node);
    await nextTick();

    const stored = wrapper.findAll("[data-testid=panel-value-row]");
    // The trailing × removes the value.
    expect(stored.map((row) => row.text())).toEqual(["nameAlicestring ×"]);
    const fromQuery = wrapper.findAll("[data-testid=panel-query-value-row]");
    expect(fromQuery.map((row) => row.text())).toEqual(["edge_count0u64"]);
    // Hover tooltips get the same data.
    expect(actions().describeElement(node).values).toEqual([
      { key: "name", value: "Alice" },
    ]);
    wrapper.unmount();
  });

  it("retries loading stored values from the panel", async () => {
    exec.mockRejectedValueOnce(new Error("offline"));
    const wrapper = mountResults();
    await run([{ result: 1, elements: [el(1)] }]);
    await flushPromises();
    const node = actions().elementsById.value.get(1);
    if (!node) throw new Error("missing node");
    // Opening the panel retries once; let that fail too.
    exec.mockRejectedValueOnce(new Error("offline"));
    actions().viewElement(node);
    await flushPromises();
    expect(wrapper.find("[data-testid=panel-values-error]").exists()).toBe(
      true,
    );
    expect(
      wrapper.find<HTMLButtonElement>("[data-testid=panel-edit]").element
        .disabled,
    ).toBe(true);

    db.set(1, []);
    exec.mockImplementation(serveStoredValues);
    await wrapper.find("[data-testid=panel-values-retry]").trigger("click");
    await flushPromises();
    expect(wrapper.find("[data-testid=panel-values-error]").exists()).toBe(
      false,
    );
    wrapper.unmount();
  });

  it("does not write back values another client changed while editing", async () => {
    const kv = (value: number) => ({
      key: { String: "k" },
      value: { I64: value },
    });
    db.set(1, [kv(1)]);
    exec.mockImplementation(serveStoredValues);
    execMut.mockResolvedValue([]);
    const wrapper = mountResults();
    await run([{ result: 1, elements: [el(1)] }]);
    const node = actions().elementsById.value.get(1);
    if (!node) throw new Error("missing node");
    actions().editElement(node);
    await flushPromises();
    await wrapper.find("[data-testid=panel-add-row]").trigger("click");
    const keyInputs = wrapper.findAll("[data-testid=panel-key-input]");
    await keyInputs[1]?.setValue("other");

    // Another client changes "k"; a new run reloads the stored values.
    db.set(1, [kv(2)]);
    const query = store.getQuery("q1");
    if (!query) throw new Error("missing query");
    query.value.lastRun = new Date(Date.now() + 1000);
    await flushPromises();
    // The edits in progress survive the reload.
    expect(
      wrapper.findAll<HTMLInputElement>("[data-testid=panel-key-input]")[1]
        ?.element.value,
    ).toBe("other");

    await wrapper.find("form").trigger("submit");
    await flushPromises();

    // Only the new row is inserted; "k" is neither removed nor overwritten.
    expect(execMut).toHaveBeenCalledTimes(1);
    const sent = JSON.stringify(execMut.mock.calls[0]?.[0]);
    expect(sent).toContain("other");
    expect(sent).not.toContain('"I64":1');
    expect(sent).not.toContain("RemoveValues");
    wrapper.unmount();
  });

  it("shows the add-edge banner and cancels it", async () => {
    const wrapper = mountResults();
    await run([{ result: 1, elements: [el(1)] }]);
    const node = actions().elementsById.value.get(1) as GraphNode;

    actions().startAddEdge(node);
    await nextTick();
    expect(wrapper.find("[data-testid=add-edge-banner]").text()).toContain(
      "node 1",
    );
    await wrapper.find("[data-testid=add-edge-cancel]").trigger("click");
    expect(wrapper.find("[data-testid=add-edge-banner]").exists()).toBe(false);

    actions().startAddEdge(node);
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "a" }));
    expect(actions().pendingEdgeSourceId.value).toBe(1);
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    expect(actions().pendingEdgeSourceId.value).toBeUndefined();
    // Escape outside add-edge mode is a no-op.
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));

    // With the colours panel open, Escape only closes the panel.
    actions().startAddEdge(node);
    await wrapper.get("[data-testid=colors-toggle]").trigger("click");
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    await nextTick();
    expect(panel(wrapper).exists()).toBe(false);
    expect(actions().pendingEdgeSourceId.value).toBe(1);
    wrapper.unmount();
  });

  it("labels results by the steps that ran, not later builder edits", async () => {
    const wrapper = mountResults();
    await run([{ result: 42, elements: [] }], ["select", "select.node_count"]);
    const query = store.getQuery("q1");
    if (!query) throw new Error("missing query");
    query.value.rows.exec = [{ id: "r", steps: [{ id: "s", type: "select" }] }];
    await nextTick();
    expect(wrapper.find("[data-testid=result-scalar]").text()).toContain(
      "Node count",
    );
    wrapper.unmount();
  });

  it("loads stored values once per run, without stale values in between", async () => {
    const valueLoads = () =>
      exec.mock.calls.filter(
        (call) =>
          !(call[0] as QueryType[]).some((q) => "SelectAllAliases" in q),
      ).length;
    db.set(1, [{ key: { String: "k" }, value: { I64: 1 } }]);
    exec.mockImplementation(serveStoredValues);
    const wrapper = mountResults();
    await run([{ result: 1, elements: [el(1)] }]);
    await flushPromises();
    expect(valueLoads()).toBe(1);

    // A mutation run changes the value; the next run must not show the old one.
    db.set(1, [{ key: { String: "k" }, value: { I64: 2 } }]);
    let release = () => {};
    exec.mockImplementationOnce(
      (queries: QueryType[]) =>
        new Promise((resolve) => {
          release = () => resolve(serveStoredValues(queries));
        }),
    );
    await run([{ result: 1, elements: [el(1)] }]);
    const node = actions().elementsById.value.get(1);
    if (!node) throw new Error("missing node");
    expect(actions().describeElement(node).valuesState).toBe("loading");
    release();
    await flushPromises();
    expect(valueLoads()).toBe(2);
    expect(actions().describeElement(node).values).toEqual([
      { key: "k", value: "2" },
    ]);
    wrapper.unmount();
  });

  it("renders without a query id", () => {
    const wrapper = mount(QueryResults);
    expect(wrapper.text()).toContain("Run a query to see results.");
    wrapper.unmount();
  });
  it("colours queries and single elements from the panel, with a legend", async () => {
    const wrapper = mountResults();
    await run([{ result: 1, elements: [el(1)] }]);
    expect(wrapper.find("[data-testid=color-legend]").exists()).toBe(false);
    // Only the graph is shown, with or without a legend.
    const onlyGraph = () => {
      expect(wrapper.find(".mock-query-graph").exists()).toBe(true);
      expect(wrapper.find("[data-testid=results-table]").exists()).toBe(false);
      expect(wrapper.find(".result-scalar").exists()).toBe(false);
    };
    onlyGraph();
    const toggle = wrapper.get("[data-testid=colors-toggle]");
    expect(toggle.classes()).not.toContain("active");

    await toggle.trigger("click");
    // Colour the query of the run.
    const queryLine = panel(wrapper).get("[data-testid=colors-query]");
    expect(queryLine.text()).toContain("select");
    await queryLine.findAll("[data-testid=swatch]")[1]?.trigger("click");
    expect(store.getQuery("q1")?.value.colors?.rows.r).toBe(1);
    expect(toggle.classes()).toContain("colored");
    expect(toggle.findAll(".used-colors span")).toHaveLength(1);
    // A slot beyond the palette, e.g. from a stored config, has no dot.
    store.getQuery("q1")!.value.colors!.rows.r = 99; // A slot beyond the palette
    await nextTick();
    expect(toggle.findAll(".used-colors span")).toHaveLength(0);
    store.getQuery("q1")!.value.colors!.rows.r = 1; // Restore a valid slot
    await nextTick();
    expect(wrapper.get("[data-testid=color-legend]").text()).toContain(
      "query 0",
    );
    onlyGraph();

    // The legend opens the panel again once closed.
    await panel(wrapper).get("[aria-label='Close style']").trigger("click");
    expect(panel(wrapper).exists()).toBe(false);
    await wrapper.get("[data-testid=color-legend-edit]").trigger("click");
    expect(panel(wrapper).exists()).toBe(true);

    // Manual colour from the context menu.
    const node = actions().elementsById.value.get(1) as GraphNode;
    actions().openMenu(node, 10, 10);
    await nextTick();
    document
      .querySelectorAll<HTMLElement>(
        "[data-testid=menu-colors] [data-testid=swatch]",
      )[2]
      ?.click();
    await nextTick();
    expect(store.getQuery("q1")?.value.colors?.elements[1]).toBe(2);
    expect(actions().menu.value).toBeUndefined();
    // The panel lists it and can clear it.
    const element = panel(wrapper).get("[data-testid=colors-element]");
    expect(element.text()).toContain("node 1");
    await element.get("[data-testid=swatch-none]").trigger("click");
    expect(store.getQuery("q1")?.value.colors?.elements[1]).toBeUndefined();
    actions().setElementColor(node, 2);
    actions().openMenu(node, 10, 10);
    await nextTick();
    expect(
      document
        .querySelectorAll("[data-testid=menu-colors] [data-testid=swatch]")[2]
        ?.getAttribute("aria-pressed"),
    ).toBe("true");
    actions().closeMenu();

    await panel(wrapper).get("[data-testid=color-clear-all]").trigger("click");
    expect(store.getQuery("q1")?.value.colors).toBeUndefined();
    expect(wrapper.find("[data-testid=color-legend]").exists()).toBe(false);
    await panel(wrapper).get("[aria-label='Close style']").trigger("click");
    expect(panel(wrapper).exists()).toBe(false);
    wrapper.unmount();
  });
  it("sizes nodes from the panel in the graph view, with a legend", async () => {
    const wrapper = mountResults();
    await run([{ result: 3, elements: [el(1), el(2), el(-3, 1, 2)] }]);
    await wrapper.get("[data-testid=colors-toggle]").trigger("click");
    await panel(wrapper)
      .get("[data-testid=size-rule-nodes-by]")
      .setValue("degree:all");
    expect(store.getQuery("q1")?.value.sizes).toEqual({
      nodes: { kind: "degree", direction: "all" },
    });
    await nextTick();
    // Both nodes have one connection.
    const legend = wrapper.get("[data-testid=size-legend-entry]");
    expect(legend.get(".legend-label").text()).toBe("nodes: connections");
    expect(legend.findAll(".scale-end").map((end) => end.text())).toEqual([
      "1",
      "1",
    ]);
    expect(
      panel(wrapper).get("[data-testid=size-rule-nodes-range]").text(),
    ).toBe("1 – 1");

    // Sizes are drawn by the graph only.
    await panel(wrapper).get("[aria-label='Close style']").trigger("click");
    await wrapper.get("[data-testid=view-table]").trigger("click");
    await wrapper.get("[data-testid=colors-toggle]").trigger("click");
    expect(panel(wrapper).find("[data-testid=sizes]").exists()).toBe(false);
    wrapper.unmount();
  });
  it("colours by distance from the search start and shows gradients on the toggle", async () => {
    const wrapper = mountResults();
    const elements = [
      {
        id: 1,
        from: 0,
        to: 0,
        values: [{ key: { String: "n" }, value: { I64: 1 } }],
      },
      {
        id: 2,
        from: 0,
        to: 0,
        values: [{ key: { String: "n" }, value: { I64: 3 } }],
      },
      { id: -3, from: 1, to: 2, values: [] },
    ];
    await run([{ result: 3, elements }], ["search"]);
    store.getQuery("q1")!.value.executedQueries = {
      exec: [QueryBuilder.search().from(1).query()],
    };
    await nextTick();
    await wrapper.get("[data-testid=colors-toggle]").trigger("click");
    await panel(wrapper)
      .get("[data-testid=colors-distance-start]")
      .trigger("click");
    expect(store.getQuery("q1")?.value.colors?.rules).toEqual([
      {
        kind: "distance",
        id: expect.any(String),
        from: "start",
        scale: "teal",
      },
    ]);
    expect(
      wrapper
        .get("[data-testid=color-legend] [data-testid=color-legend-scale]")
        .text(),
    ).toMatch(/0\s*1/);

    store.setColorRules("q1", [{ kind: "gradient", id: "g", key: "n" }]);
    await nextTick();
    const dots = wrapper.findAll(".used-colors span");
    expect(dots).toHaveLength(1);
    expect(dots[0]!.attributes("style")).toContain("linear-gradient");
    wrapper.unmount();
  });
  it("gives each query of the run its own colour", async () => {
    const wrapper = mountResults();
    const query = store.getQuery("q1")!;
    query.value.rows.exec = ["a", "b"].map((id) => ({
      id,
      steps: [{ id: `s${id}`, type: "select" as const }],
    }));
    store.setQueryResults(
      "q1",
      "exec",
      [
        { result: 1, elements: [el(1)] },
        { result: 1, elements: [el(2)] },
      ],
      { stepTypes: ["select"], rowIds: ["a", "b"] },
    );
    await nextTick();
    await wrapper.get("[data-testid=colors-toggle]").trigger("click");
    await panel(wrapper)
      .get("[data-testid=colors-each-query]")
      .trigger("click");
    expect(query.value.colors?.rows).toEqual({ a: 0, b: 1 });
    wrapper.unmount();
  });
  it("closes the colours panel on a click outside or Escape, not on its toggle", async () => {
    const wrapper = mountResults();
    await run([{ result: 1, elements: [el(1)] }]);
    const toggle = wrapper.get("[data-testid=colors-toggle]");
    await toggle.trigger("click");
    // Out of the results, so a small widget doesn't clip it.
    const popover = panel(wrapper).element.parentElement!;
    expect(popover.parentElement).toBe(document.body);
    expect(popover.getAttribute("style")).toContain("max-height");

    // Inside the panel it stays open.
    panel(wrapper).element.dispatchEvent(
      new PointerEvent("pointerdown", { bubbles: true }),
    );
    await nextTick();
    expect(panel(wrapper).exists()).toBe(true);
    // The toggle closes it, without the outside click reopening it.
    toggle.element.dispatchEvent(
      new PointerEvent("pointerdown", { bubbles: true }),
    );
    await toggle.trigger("click");
    expect(panel(wrapper).exists()).toBe(false);

    await toggle.trigger("click");
    // A click right after another one is dropped as the same click.
    await new Promise((resolve) => setTimeout(resolve));
    document.body.dispatchEvent(
      new PointerEvent("pointerdown", { bubbles: true }),
    );
    document.body.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    await nextTick();
    expect(panel(wrapper).exists()).toBe(false);

    // The graph's context menu, also teleported, keeps it open.
    await toggle.trigger("click");
    await new Promise((resolve) => setTimeout(resolve));
    const menu = document.createElement("div");
    menu.className = "graph-context-menu";
    document.body.append(menu);
    menu.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
    menu.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    await nextTick();
    expect(panel(wrapper).exists()).toBe(true);
    menu.remove();

    // Focus moves into it, and back to the toggle on Escape.
    const popoverEl = panel(wrapper).element.parentElement!;
    expect(document.activeElement).toBe(popoverEl);
    expect(toggle.attributes("aria-controls")).toBe(popoverEl.id);
    // With the context menu open over it, Escape closes the menu only.
    actions().openMenu(actions().elementsById.value.get(1)!, 0, 0);
    await nextTick();
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    await nextTick();
    expect(actions().menu.value).toBeUndefined();
    expect(panel(wrapper).exists()).toBe(true);
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    await nextTick();
    expect(panel(wrapper).exists()).toBe(false);
    expect(document.activeElement).toBe(toggle.element);

    // Its close button gives the focus back too.
    await toggle.trigger("click");
    (document.activeElement as HTMLElement).blur();
    await panel(wrapper).get("[aria-label='Close style']").trigger("click");
    expect(panel(wrapper).exists()).toBe(false);
    expect(document.activeElement).toBe(toggle.element);
    wrapper.unmount();
  });
  const exportItem = async (wrapper: VueWrapper, key: string) => {
    await wrapper.get("[data-testid=results-export-menu]").trigger("click");
    await wrapper.get(`[data-testid=results-export-${key}]`).trigger("click");
  };

  it("offers only the print before the first run", async () => {
    const wrapper = mountResults();
    await wrapper.get("[data-testid=results-export-menu]").trigger("click");
    for (const key of ["csv", "json"])
      expect(
        wrapper
          .get(`[data-testid=results-export-${key}]`)
          .attributes("disabled"),
      ).toBeDefined();
    expect(
      wrapper.find("[data-testid=results-export-chart-csv]").exists(),
    ).toBe(false);
    await wrapper.get("[data-testid=results-export-print]").trigger("click");
    expect(printElement).toHaveBeenCalledWith(
      wrapper.get("[data-testid=query-results]").element,
    );
    wrapper.unmount();
  });

  it("exports the results as a table and as JSON", async () => {
    const wrapper = mountResults();
    const results = [
      {
        result: 1,
        elements: [
          {
            id: 1,
            from: 0,
            to: 0,
            values: [{ key: { String: "name" }, value: { String: "=x" } }],
          },
        ],
      },
    ];
    await run(results);
    const query = store.getQuery("q1")!;
    query.value.results.context = [{ result: 1, elements: [el(2)] }];

    await exportItem(wrapper, "csv");
    expect(downloadFile.mock.calls[0]![0]).toMatch(
      /^ann-mydb-results-.*\.csv$/,
    );
    expect(downloadFile.mock.calls[0]![1]).toBe("\uFEFFid,name\r\n1,'=x\r\n");
    expect(downloadFile.mock.calls[0]![2]).toBe("text/csv;charset=utf-8");

    await exportItem(wrapper, "json");
    expect(downloadJson.mock.calls[0]![0]).toMatch(
      /^ann-mydb-results-.*\.json$/,
    );
    expect(downloadJson.mock.calls[0]![1]).toEqual({
      results,
      context: [{ result: 1, elements: [el(2)] }],
    });
    wrapper.unmount();
  });

  it("exports the chart's numbers in the chart view", async () => {
    const wrapper = mountResults();
    const query = store.getQuery("q1")!;
    query.value.rows.exec = ["a", "b"].map((id) => ({
      id,
      steps: [{ id: `s${id}`, type: "select" as const }],
    }));
    store.setQueryResults(
      "q1",
      "exec",
      [
        { result: 3, elements: [] },
        { result: 5, elements: [] },
      ],
      { stepTypes: ["select"], rowIds: ["a", "b"] },
    );
    await nextTick();
    await wrapper.get("[data-testid=view-chart]").trigger("click");
    await exportItem(wrapper, "chart-csv");
    expect(downloadFile.mock.calls[0]![0]).toMatch(/^ann-mydb-chart-.*\.csv$/);
    expect(downloadFile.mock.calls[0]![1]).toBe(
      "\uFEFFquery,Count by query\r\n#1 select,3\r\n#2 select,5\r\n",
    );
    wrapper.unmount();
  });

  it("charts the results, starting from a suggested chart kept in the store", async () => {
    const wrapper = mountResults();
    const query = store.getQuery("q1")!;
    query.value.rows.exec = ["a", "b"].map((id) => ({
      id,
      steps: [{ id: `s${id}`, type: "select" as const }],
    }));
    store.setQueryResults(
      "q1",
      "exec",
      [
        { result: 3, elements: [] },
        { result: 5, elements: [] },
      ],
      { stepTypes: ["select"], rowIds: ["a", "b"] },
    );
    await nextTick();
    expect(wrapper.find("[data-testid=colors-toggle]").exists()).toBe(true);
    await wrapper.get("[data-testid=view-chart]").trigger("click");
    expect(query.value.view).toBe("chart");
    // A batch of counts: one bar per query.
    expect(query.value.chart).toEqual({
      kind: "bar",
      groupBy: { by: "query" },
      measure: { aggregate: "count" },
    });
    expect(wrapper.get("[data-testid=chart-title]").text()).toBe(
      "Count by query",
    );
    expect(wrapper.get("[data-testid=chart-data-table]").text()).toContain(
      "#1 select3",
    );
    // Colours are for the graph.
    expect(wrapper.find("[data-testid=colors-toggle]").exists()).toBe(false);
    await wrapper.get("[data-testid=chart-kind-donut]").trigger("click");
    expect(query.value.chart?.kind).toBe("donut");
    // Picking the chart again keeps the one set up.
    await wrapper.get("[data-testid=view-table]").trigger("click");
    await wrapper.get("[data-testid=view-chart]").trigger("click");
    expect(query.value.chart?.kind).toBe("donut");
    wrapper.unmount();
  });

  it("suggests a chart once there are results, and again for other results", async () => {
    const wrapper = mountResults();
    const query = store.getQuery("q1")!;
    const typed = (id: number, team: string) => ({
      id,
      from: 0,
      to: 0,
      values: [{ key: { String: "team" }, value: { String: team } }],
    });
    // Before the first run there is nothing to fit a chart to.
    await wrapper.get("[data-testid=view-chart]").trigger("click");
    expect(query.value.chart).toBeUndefined();
    await run([
      {
        result: 3,
        elements: [typed(1, "red"), typed(2, "red"), typed(3, "blue")],
      },
    ]);
    await wrapper.get("[data-testid=view-table]").trigger("click");
    await wrapper.get("[data-testid=view-chart]").trigger("click");
    expect(query.value.chart).toEqual({
      kind: "bar",
      groupBy: { by: "property", key: "team" },
      measure: { aggregate: "count" },
    });
    // A chart of keys the results lack starts over; one that fits is kept.
    store.setChart("q1", {
      kind: "donut",
      groupBy: { by: "property", key: "colour" },
      measure: { aggregate: "count" },
    });
    await wrapper.get("[data-testid=view-table]").trigger("click");
    await wrapper.get("[data-testid=view-chart]").trigger("click");
    expect(query.value.chart?.groupBy).toEqual({ by: "property", key: "team" });
    store.setChart("q1", {
      kind: "stat",
      groupBy: { by: "query" },
      measure: { aggregate: "sum", key: "team" },
    });
    await wrapper.get("[data-testid=view-table]").trigger("click");
    await wrapper.get("[data-testid=view-chart]").trigger("click");
    expect(query.value.chart?.kind).toBe("stat");
    // A run without elements keeps the chart set up (it says what is missing).
    store.setChart("q1", {
      kind: "bar",
      groupBy: { by: "property", key: "colour" },
      measure: { aggregate: "count" },
    });
    await run([{ result: 0, elements: [] }]);
    await wrapper.get("[data-testid=view-table]").trigger("click");
    await wrapper.get("[data-testid=view-chart]").trigger("click");
    expect(query.value.chart?.groupBy).toEqual({
      by: "property",
      key: "colour",
    });
    wrapper.unmount();
  });

  it("opens the chart settings in a popover when compact", async () => {
    store.setView("q1", "chart");
    const wrapper = mountResults({ compact: true });
    await run([{ result: 1, elements: [el(1)] }]);
    expect(wrapper.find("[data-testid=chart-settings]").exists()).toBe(false);
    expect(wrapper.find("[data-testid=chart-settings-toggle]").exists()).toBe(
      true,
    );
    wrapper.unmount();
  });

  it("sums the results up on one line when compact", async () => {
    const wrapper = mountResults({ compact: true });
    await run([
      { result: 2, elements: [el(1), el(-2, 1, 1)] },
      { result: 1, elements: [el(1)] },
    ]);
    expect(wrapper.find("[data-testid=results-chip]").exists()).toBe(false);
    const summary = wrapper.get(".short-summary");
    // Element 1 from both queries is counted once, as the graph shows it.
    expect(summary.text()).toMatch(/^2 queries · 1 nodes · 1 edges/);
    // The details are read out after the line, as the tooltip shows them.
    const details = summary.get(".visually-hidden").text();
    expect(details).toMatch(
      /^#1 · result: 2 · 1 nodes · 1 edges; #2 · result: 1 · 1 nodes; unique: 2/,
    );
    // The run time is shown on the line already, and in the tooltip.
    expect(details).not.toContain("run at");
    expect(summary.attributes("title")).toContain("run at");
    expect(summary.attributes("title")).toContain(
      "#1 · result: 2 · 1 nodes · 1 edges",
    );
    expect(summary.attributes("title")).toContain("unique: 2");
    await run([{ result: 1, elements: [el(0)] }], ["select", "select.keys"]);
    expect(wrapper.get(".short-summary").text()).toMatch(/^1 other/);
    await run([{ result: 42, elements: [] }], ["select", "select.node_count"]);
    expect(wrapper.get(".short-summary").text()).toMatch(/^result: 42/);
    wrapper.unmount();
  });

  it("shows the views and colours as labelled icons when compact", async () => {
    const wrapper = mountResults({ compact: true });
    await run([{ result: 1, elements: [el(1)] }]);
    const table = wrapper.get("[data-testid=view-table]");
    expect(table.text()).toBe("");
    expect(table.attributes("aria-label")).toBe("Table");
    expect(wrapper.get("[data-testid=colors-toggle]").text()).toBe("");
    await table.trigger("click");
    expect(table.attributes("aria-pressed")).toBe("true");
    expect(wrapper.find("[data-testid=results-table]").exists()).toBe(true);
    wrapper.unmount();
  });

  it("shows the toolbar in a given place", async () => {
    const target = document.createElement("div");
    document.body.appendChild(target);
    const wrapper = mountResults({ compact: true, toolbarTo: target });
    await run([{ result: 1, elements: [el(1)] }]);
    expect(target.querySelector("[data-testid=results-summary]")).not.toBe(
      null,
    );
    expect(wrapper.element.querySelector("[data-testid=results-summary]")).toBe(
      null,
    );
    expect(wrapper.classes()).toContain("toolbar-elsewhere");
    wrapper.unmount();
    target.remove();
  });

  it("puts the views and the summary in a menu when collapsed", async () => {
    const wrapper = mountResults({ compact: true, collapseViews: true });
    await run([
      { result: 2, elements: [el(1), el(-2, 1, 1)] },
      { result: 1, elements: [el(1)] },
    ]);
    const menu = () => document.querySelector("[data-testid=views-menu]");
    const toggle = wrapper.get("[data-testid=views-toggle]");
    expect(toggle.attributes("aria-label")).toBe("View: Graph");
    expect(wrapper.find("[data-testid=results-summary]").exists()).toBe(false);
    expect(wrapper.find("[data-testid=view-table]").exists()).toBe(false);
    expect(menu()).toBe(null);

    await toggle.trigger("click");
    expect(toggle.attributes("aria-expanded")).toBe("true");
    const summary = menu()?.querySelector("[data-testid=results-summary]");
    expect(summary?.textContent).toContain("2 queries · 1 nodes · 1 edges");
    expect(summary?.textContent).toContain("#2 · result: 1 · 1 nodes");
    // Focus is on the view shown.
    expect(document.activeElement?.getAttribute("data-testid")).toBe(
      "view-graph",
    );

    menu()?.querySelector<HTMLElement>("[data-testid=view-table]")?.click();
    await nextTick();
    expect(menu()).toBe(null);
    expect(wrapper.find("[data-testid=results-table]").exists()).toBe(true);
    expect(toggle.attributes("aria-label")).toBe("View: Table");
    expect(document.activeElement).toBe(toggle.element);
    wrapper.unmount();
  });

  it("closes the views menu on Escape and on a click outside", async () => {
    const wrapper = mountResults({ compact: true, collapseViews: true });
    await run([{ result: 1, elements: [el(1)] }]);
    const menu = () => document.querySelector("[data-testid=views-menu]");
    const toggle = wrapper.get("[data-testid=views-toggle]");
    await toggle.trigger("click");
    // One query: the line says it all, without the per-query lines.
    expect(menu()?.querySelector(".views-summary-line")).toBe(null);
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    await nextTick();
    expect(menu()).toBe(null);
    expect(document.activeElement).toBe(toggle.element);

    await toggle.trigger("click");
    // A click right after another one is dropped as the same click.
    await new Promise((resolve) => setTimeout(resolve));
    document.body.dispatchEvent(
      new PointerEvent("pointerdown", { bubbles: true }),
    );
    document.body.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    await nextTick();
    expect(menu()).toBe(null);
    wrapper.unmount();
  });

  it("closes the views menu when the views are shown in full", async () => {
    const wrapper = mountResults({ compact: true, collapseViews: true });
    await run([{ result: 1, elements: [el(1)] }]);
    const menu = () => document.querySelector("[data-testid=views-menu]");
    await wrapper.get("[data-testid=views-toggle]").trigger("click");
    await wrapper.setProps({ collapseViews: false });
    // Escape goes on to the colours panel, not to the menu gone.
    await wrapper.get("[data-testid=colors-toggle]").trigger("click");
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    await nextTick();
    expect(panel(wrapper).exists()).toBe(false);
    await wrapper.setProps({ collapseViews: true });
    expect(menu()).toBe(null);
    wrapper.unmount();
  });

  it("does not repeat the line in its details for one query", async () => {
    const wrapper = mountResults({ compact: true });
    await run([{ result: 1, elements: [el(1)] }]);
    const summary = wrapper.get(".short-summary");
    expect(summary.get(".visually-hidden").text()).toBe("");
    expect(summary.attributes("title")).toMatch(/^run at /);
    wrapper.unmount();
  });

  it("keeps offering the summary view while it is the kept view", async () => {
    const wrapper = mountResults({
      compact: true,
      keepView: true,
      collapseViews: true,
    });
    await run([{ result: 42, elements: [] }], ["select", "select.node_count"]);
    await wrapper.get("[data-testid=views-toggle]").trigger("click");
    document.querySelector<HTMLElement>("[data-testid=view-scalar]")?.click();
    await nextTick();

    await run([{ result: 1, elements: [el(1)] }]);
    expect(wrapper.find("[data-testid=result-scalar]").exists()).toBe(true);
    const toggle = wrapper.get("[data-testid=views-toggle]");
    expect(toggle.attributes("aria-label")).toBe("View: Summary");

    await toggle.trigger("click");
    document.querySelector<HTMLElement>("[data-testid=view-table]")?.click();
    await nextTick();
    await toggle.trigger("click");
    expect(
      document.querySelector<HTMLElement>("[data-testid=view-scalar]"),
    ).toBe(null);
    wrapper.unmount();
  });

  it("charts without a query store entry", async () => {
    const wrapper = mount(QueryResults, {
      global: { provide: { queryId: ref(undefined) } },
    });
    await wrapper.get("[data-testid=view-chart]").trigger("click");
    expect(wrapper.get("[data-testid=chart-empty]").text()).toMatch(
      /run the query/,
    );
    // Nowhere to keep a chart: the settings change nothing.
    const line = () => wrapper.get("[data-testid=chart-kind-line]");
    await line().trigger("click");
    expect(line().attributes("aria-pressed")).toBe("false");
    wrapper.unmount();
  });
});
