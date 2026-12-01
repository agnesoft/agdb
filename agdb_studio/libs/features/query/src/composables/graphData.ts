import { computed, type Ref } from "vue";
import { useQueryStore } from "./queryStore";
import type { GraphData, GraphElement } from "./types";
import {
  convertElementsToGraphData,
  dedupeResultElements,
  filterDanglingLinks,
  mergeGraphData,
} from "../utils/graphDataUtils";

/** Most nodes the graph draws; it gets too slow to use with more. */
export const MAX_GRAPH_NODES = 2000;

/**
 * Reactive graph data of a query: main results merged with context results
 * and on-demand expanded elements (both shown as "context").
 */
export const useGraphData = (queryId: Ref<string | undefined> | undefined) => {
  const queryStore = useQueryStore();

  const query = computed(() => {
    if (!queryId?.value) return undefined;
    return queryStore.getQuery(queryId.value)?.value;
  });

  /** Merged graph data including links whose endpoints are not loaded. */
  const unfilteredGraphData = computed<GraphData>(() => {
    const results = query.value?.results;
    if (!results) return { nodes: [], links: [] };

    const activeTab = query.value?.lastExecutedTab ?? "exec";
    // An element several queries returned is shown once.
    const deduped = dedupeResultElements(results[activeTab] ?? []);
    const queryGraphData = convertElementsToGraphData(
      deduped.map((d) => d.element),
      "query",
      new Map(deduped.map((d) => [d.element.id, d.resultIndexes])),
    );

    const contextElements = [
      ...(results.context ?? []),
      ...(results.expanded ?? []),
    ].flatMap((r) => r.elements);

    if (contextElements.length === 0) {
      return queryGraphData;
    }

    return mergeGraphData(
      queryGraphData,
      convertElementsToGraphData(contextElements, "context"),
    );
  });

  /** Nodes left out of the graph because there are too many (query nodes are kept first). */
  const hiddenNodeCount = computed(() =>
    Math.max(0, unfilteredGraphData.value.nodes.length - MAX_GRAPH_NODES),
  );

  const graphData = computed<GraphData>(() => {
    const data = unfilteredGraphData.value;
    return filterDanglingLinks(
      hiddenNodeCount.value > 0
        ? { ...data, nodes: data.nodes.slice(0, MAX_GRAPH_NODES) }
        : data,
    );
  });

  /** Lookup of every known element by id (including dangling links). */
  const elementsById = computed(() => {
    const map = new Map<number, GraphElement>();
    for (const node of unfilteredGraphData.value.nodes) map.set(node.id, node);
    for (const link of unfilteredGraphData.value.links) map.set(link.id, link);
    return map;
  });

  return { query, graphData, elementsById, hiddenNodeCount };
};
