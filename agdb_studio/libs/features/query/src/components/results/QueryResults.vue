<script lang="ts" setup>
import type { DbElement, DbKeyValue, QueryResult } from "@agnesoft/agdb_api";
import {
  computed,
  inject,
  onMounted,
  onUnmounted,
  ref,
  useId,
  useTemplateRef,
  watch,
  type Component,
  type Ref,
} from "vue";
import QueryGraph from "../graph/QueryGraph.vue";
import GraphContextMenu from "../graph/GraphContextMenu.vue";
import ElementDetailsPanel from "../graph/ElementDetailsPanel.vue";
import ResultsTable from "./ResultsTable.vue";
import ResultsJson from "./ResultsJson.vue";
import ResultScalar from "./ResultScalar.vue";
import ResultsChart from "./chart/ResultsChart.vue";
import ColorsPanel from "../graph/ColorsPanel.vue";
import {
  AkChevronDownSmall,
  LuBraces,
  LuChartColumn,
  LuPalette,
  LuSigma,
  LuTable2,
  LuWaypoints,
} from "@kalimahapps/vue-icons";
import ExportMenu from "@agdb-studio/common/src/components/export/ExportMenu.vue";
import { useResultsExportItems } from "../../composables/resultsExportItems";
import { onClickOutside } from "@vueuse/core";
import { useAnchoredPopover } from "../../composables/anchoredPopover";
import { rampGradient } from "../../utils/graphStyle";
import ColorLegend from "../graph/ColorLegend.vue";
import { hasSizing } from "../../utils/graphSizeRules";
import { useGraphPalette, useGraphRamps } from "../../composables/graphPalette";
import {
  hasColoring,
  resolveColor,
  type PaletteSlot,
} from "../../utils/graphColorRules";
import {
  elementLabel,
  provideGraphActions,
} from "../../composables/graphActions";
import { useQueryStore } from "../../composables/queryStore";
import { MAX_GRAPH_NODES } from "../../composables/graphData";
import {
  convertElementsToGraphData,
  dedupeResultElements,
} from "../../utils/graphDataUtils";
import {
  classifyResults,
  scalarLabel,
  summarizeResults,
  type ResultView,
} from "../../utils/resultShape";
import {
  resultKeys,
  suggestChart,
  type ChartConfig,
} from "../../utils/chartConfig";
import type { ChartQuery } from "../../utils/chartData";

const props = defineProps<{
  /**
   * Keep a chosen view, and pins of elements missing from the results, even
   * when the results change, e.g. on a dashboard re-running a saved query
   * whose results may briefly be empty.
   */
  keepView?: boolean;
  /**
   * Little room (e.g. a dashboard widget): chart settings open in a popover,
   * the summary is one line and the views and colours are icon buttons.
   */
  compact?: boolean;
  /**
   * Where the toolbar is shown instead of above the results (e.g. a widget
   * header); the element must be in the page when the results mount.
   */
  toolbarTo?: HTMLElement;
  /**
   * What the print button prints instead of the results alone (e.g. the
   * whole widget, with the toolbar in its header).
   */
  printTarget?: HTMLElement | null;
  /**
   * Even less room (e.g. a narrow widget): the views are in a menu behind one
   * button, and the summary is shown at the top of that menu.
   */
  collapseViews?: boolean;
}>();

const queryId = inject<Ref<string | undefined>>("queryId");
const queryStore = useQueryStore();
const actions = provideGraphActions(queryId, {
  keepMissingPins: props.keepView,
});

const query = computed(() =>
  queryId?.value ? queryStore.getQuery(queryId.value)?.value : undefined,
);

const lastTab = computed(() => query.value?.lastExecutedTab);

const mainResults = computed<QueryResult[]>(() =>
  lastTab.value ? (query.value?.results[lastTab.value] ?? []) : [],
);

// The steps that produced the results, not the builder's current (maybe unrun) rows.
const stepTypes = computed(() =>
  lastTab.value ? (query.value?.executedStepTypes?.[lastTab.value] ?? []) : [],
);

/** Before the first run the (empty) graph is shown, as before. */
const autoView = computed<Exclude<ResultView, "json">>(() =>
  lastTab.value ? classifyResults(mainResults.value, stepTypes.value) : "graph",
);

// A view picked earlier (kept in the store, e.g. for a dashboard widget) wins.
const storedView = query.value?.view;
const view = ref<ResultView>(storedView ?? autoView.value);
const pinned = ref(storedView !== undefined);
let lastAutoView = autoView.value;

const storeView = (next: ResultView | undefined) => {
  if (queryId?.value) queryStore.setView(queryId.value, next);
};

// After each run pick the best view, unless the user chose one and the
// shape of the results did not change (or the view is kept).
watch(
  () => query.value?.lastRun,
  () => {
    const auto = autoView.value;
    const shapeChanged = !props.keepView && auto !== lastAutoView;
    if (!pinned.value || shapeChanged) {
      view.value = auto;
      if (pinned.value) storeView(undefined);
      pinned.value = false;
    }
    lastAutoView = auto;
  },
);

const selectView = (next: ResultView) => {
  // A chart starts from one that fits the results, and is kept with them.
  // Before any results it stays unset (the chart view suggests one as they
  // come); one set up for other results (keys they lack) starts over, but
  // not for results without elements, which say what is missing instead.
  const saved = query.value?.chart;
  if (
    next === "chart" &&
    lastTab.value &&
    (!saved ||
      (mainResults.value.some((r) => r.elements.length) && !chartFits(saved)))
  ) {
    setChart(suggestChart(mainResults.value));
  }
  view.value = next;
  pinned.value = true;
  storeView(next);
};

const viewOptions = computed(() => {
  const options: { key: ResultView; label: string; icon: Component }[] = [
    { key: "graph", label: "Graph", icon: LuWaypoints },
    { key: "table", label: "Table", icon: LuTable2 },
    { key: "chart", label: "Chart", icon: LuChartColumn },
    { key: "json", label: "JSON", icon: LuBraces },
  ];
  if (autoView.value === "scalar" || view.value === "scalar") {
    options.unshift({ key: "scalar", label: "Summary", icon: LuSigma });
  }
  return options;
});

const summaries = computed(() => summarizeResults(mainResults.value));

/** The view shown, for the button of the collapsed views. */
const currentOption = computed(
  () =>
    viewOptions.value.find((option) => option.key === view.value) ??
    viewOptions.value[0],
);

const viewsOpen = ref(false);
const viewsToggle = ref<HTMLElement>();
const viewsMenuEl = ref<HTMLElement>();
const viewsMenuStyle = useAnchoredPopover(viewsToggle, viewsMenuEl);
const viewsMenuId = useId();
// Like the colours panel: focus moves to the view shown when it opens.
watch(viewsMenuEl, (el) =>
  el?.querySelector<HTMLElement>("[aria-pressed=true]")?.focus(),
);
const closeViews = () => {
  viewsOpen.value = false;
  viewsToggle.value?.focus();
};
const pickView = (next: ResultView) => {
  selectView(next);
  closeViews();
};
onClickOutside(viewsMenuEl, () => (viewsOpen.value = false), {
  ignore: [viewsToggle],
});
// Gone with the room for the full views: not left open for when it returns.
watch(
  () => props.collapseViews,
  (collapse) => {
    if (!collapse) viewsOpen.value = false;
  },
);

const chips = computed(() =>
  summaries.value.map((summary) => {
    const parts = [`result: ${summary.result.toLocaleString()}`];
    if (summary.nodes) parts.push(`${summary.nodes} nodes`);
    if (summary.edges) parts.push(`${summary.edges} edges`);
    if (summary.other) parts.push(`${summary.other} other`);
    if (summaries.value.length > 1) parts.unshift(`#${summary.index + 1}`);
    return { index: summary.index, label: parts.join(" · ") };
  }),
);

/** Elements returned by more than one query of the batch counted once. */
const uniqueElements = computed(() => dedupeResultElements(mainResults.value));

/** Distinct elements, shown when queries of the batch returned some of the same ones. */
const uniqueCount = computed(() => {
  const total = mainResults.value.reduce((n, r) => n + r.elements.length, 0);
  const unique = uniqueElements.value.length;
  return unique < total ? unique : undefined;
});

const extraCounts = computed(() => {
  const count = (results?: QueryResult[]) =>
    (results ?? []).reduce((sum, r) => sum + r.elements.length, 0);
  return {
    context: count(query.value?.results.context),
    expanded: count(query.value?.results.expanded),
  };
});

const lastRunLabel = computed(() =>
  query.value?.lastRun ? query.value.lastRun.toLocaleTimeString() : "",
);

const scalar = computed(() => ({
  label: scalarLabel(stepTypes.value, lastTab.value === "exec_mut"),
  value: mainResults.value.reduce((sum, r) => sum + r.result, 0),
}));

/**
 * The summary on one line (compact), counting the elements as the graph and
 * table show them (once); the chips and counts are in its details.
 */
const shortSummary = computed(() => {
  const parts: string[] = [];
  const queries = summaries.value.length;
  if (queries > 1) parts.push(`${queries} queries`);
  // Id 0 rows (not elements) are never merged: each query's are counted.
  const { nodes, edges, other } = uniqueElements.value.reduce(
    (counts, { element }) => {
      if (element.id > 0) counts.nodes++;
      else if (element.id < 0) counts.edges++;
      else counts.other++;
      return counts;
    },
    { nodes: 0, edges: 0, other: 0 },
  );
  if (nodes) parts.push(`${nodes} nodes`);
  if (edges) parts.push(`${edges} edges`);
  if (other) parts.push(`${other} other`);
  if (!nodes && !edges && !other) {
    parts.push(`result: ${scalar.value.value.toLocaleString()}`);
  }
  return parts.join(" · ");
});

/** What the compact summary leaves out: the chips and the other counts. */
const summaryLines = computed(() =>
  [
    ...chips.value.map((chip) => chip.label),
    uniqueCount.value !== undefined
      ? `unique: ${uniqueCount.value} (elements returned by more than one query are shown once)`
      : "",
    extraCounts.value.context ? `context: ${extraCounts.value.context}` : "",
    extraCounts.value.expanded ? `expanded: ${extraCounts.value.expanded}` : "",
  ].filter(Boolean),
);

/** The chip lines only when they add to the one line (e.g. several queries). */
const extraLines = computed(() =>
  summaryLines.value.length > 1 ? summaryLines.value : [],
);

const summaryTooltip = computed(() =>
  [
    ...extraLines.value,
    lastRunLabel.value ? `run at ${lastRunLabel.value}` : "",
  ]
    .filter(Boolean)
    .join("\n"),
);

/** The chart uses only keys the results have. */
const chartFits = (chart: ChartConfig): boolean => {
  const keys = new Set(resultKeys(mainResults.value).map((k) => k.key));
  const used = [
    ...(chart.groupBy.by === "property" ? [chart.groupBy.key] : []),
    ...(chart.measure.aggregate === "count" ? [] : [chart.measure.key]),
  ];
  return used.every((key) => keys.has(key));
};

const setChart = (config: ChartConfig) => {
  if (queryId?.value) queryStore.setChart(queryId.value, config);
};

/** The queries of the batch, as the chart names and colours them by query. */
const chartQueries = computed<ChartQuery[]>(() =>
  actions.colorQueries.value.map((q) => ({
    label: `#${q.index + 1} ${q.label}`,
    rowId: q.rowId,
    ...(q.slot === undefined ? {} : { slot: q.slot }),
  })),
);

const menuActions = computed(() =>
  actions.menu.value ? actions.getActions(actions.menu.value.element) : [],
);

const openTableMenu = (element: DbElement, x: number, y: number) => {
  const known = actions.elementsById.value.get(element.id);
  const converted = convertElementsToGraphData([element], "query");
  const graphElement = known ?? converted.nodes[0] ?? converted.links[0];
  /* v8 ignore else -- @preserve: id 0 rows have no menu */
  if (graphElement) actions.openMenu(graphElement, x, y);
};

const palette = useGraphPalette();
const ramps = useGraphRamps();
const colorsOpen = ref(false);
const colorsToggle = ref<HTMLElement>();
const colorsPanelEl = ref<HTMLElement>();
/** Out of the results (and a small widget's clipping) into the viewport. */
const colorsPanelStyle = useAnchoredPopover(colorsToggle, colorsPanelEl);
const colorsPanelId = useId();
// Teleported to the end of the page, so focus moves into it when it opens,
// and back to the toggle when it closes from the keyboard or its button.
watch(colorsPanelEl, (el) => el?.focus());
const closeColors = () => {
  colorsOpen.value = false;
  colorsToggle.value?.focus();
};
// The toggle closes it on its own; ignored so it doesn't reopen right away.
onClickOutside(colorsPanelEl, () => (colorsOpen.value = false), {
  // The graph's context menu (also teleported) changes the colours too.
  ignore: [colorsToggle, ".graph-context-menu"],
});
/** Colours or sizes are set, so the style button shows as in use. */
const colored = computed(
  () => hasColoring(query.value?.colors) || hasSizing(query.value?.sizes),
);
/** The colours in use, shown on the toolbar button. */
const usedColors = computed(() => [
  ...new Set(
    actions.colorLegend.value.flatMap((entry) => {
      // A gradient (by value or distance) shows as one dot per scale, not per step.
      const color =
        "ramp" in entry.color
          ? rampGradient(ramps.value[entry.color.scale], "to bottom")
          : resolveColor(palette.value, ramps.value, entry.color);
      return color ? [color] : [];
    }),
  ),
]);
const menuColor = computed(() => {
  const element = actions.menu.value?.element;
  return element ? query.value?.colors?.elements[element.id] : undefined;
});
const setMenuColor = (slot: PaletteSlot | undefined) => {
  const element = actions.menu.value?.element;
  /* v8 ignore else -- @preserve: the menu is open while picking */
  if (element) actions.setElementColor(element, slot);
};

const saving = ref(false);
const saveValues = async (values: DbKeyValue[], original: DbKeyValue[]) => {
  const element = actions.selectedElement.value;
  /* v8 ignore next -- @preserve */
  if (!element) return;
  saving.value = true;
  try {
    await actions.saveValues(element, values, original);
  } finally {
    saving.value = false;
  }
};

const resultsSection = useTemplateRef<HTMLElement>("resultsSection");
const chartView =
  useTemplateRef<InstanceType<typeof ResultsChart>>("chartView");

const exportItems = useResultsExportItems({
  results: () => mainResults.value,
  extra: () => query.value?.results,
  aliasOf: actions.aliasOf,
  ran: () => !!lastTab.value,
  chart: () => view.value === "chart",
  chartTable: () => chartView.value?.exportTable(),
  printTarget: () => props.printTarget ?? resultsSection.value,
});

/**
 * Escape closes the top layer only: the context menu (which closes itself),
 * then the views menu, then the colours panel, then adding an edge.
 */
const onKeydown = (event: KeyboardEvent) => {
  if (event.key !== "Escape" || actions.menu.value) return;
  if (viewsOpen.value) {
    closeViews();
    return;
  }
  if (colorsOpen.value) {
    closeColors();
    return;
  }
  if (actions.pendingEdgeSourceId.value !== undefined) actions.cancelAddEdge();
};

onMounted(() => document.addEventListener("keydown", onKeydown));
onUnmounted(() => document.removeEventListener("keydown", onKeydown));
</script>

<template>
  <section
    ref="resultsSection"
    class="query-results print-expand"
    :class="{ 'toolbar-elsewhere': !!toolbarTo }"
    data-testid="query-results"
  >
    <Teleport :to="toolbarTo" :disabled="!toolbarTo">
      <div class="results-toolbar" :class="{ compact }">
        <div
          v-if="!collapseViews"
          class="summary"
          data-testid="results-summary"
        >
          <span
            v-if="compact && lastTab"
            class="short-summary"
            :title="summaryTooltip"
          >
            {{ shortSummary }}
            <span v-if="lastRunLabel" class="last-run">{{ lastRunLabel }}</span>
            <span class="visually-hidden">
              {{ extraLines.join("; ") }}
            </span>
          </span>
          <template v-else-if="lastTab">
            <span
              v-for="chip in chips"
              :key="chip.index"
              class="chip"
              data-testid="results-chip"
            >
              {{ chip.label }}
            </span>
            <span
              v-if="uniqueCount !== undefined"
              class="chip chip-muted"
              data-testid="results-unique-chip"
              title="Elements returned by more than one query are shown once in the graph and table"
            >
              unique: {{ uniqueCount }}
            </span>
            <span v-if="extraCounts.context" class="chip chip-muted">
              context: {{ extraCounts.context }}
            </span>
            <span v-if="extraCounts.expanded" class="chip chip-muted">
              expanded: {{ extraCounts.expanded }}
            </span>
            <span v-if="lastRunLabel" class="last-run">{{ lastRunLabel }}</span>
          </template>
          <span v-else class="last-run">Run a query to see results.</span>
        </div>
        <div class="toolbar-actions no-print">
          <ExportMenu
            :items="exportItems"
            :compact="compact"
            label="Export"
            test-id="results-export"
          />
          <div v-if="view !== 'chart'" class="colors-control">
            <button
              ref="colorsToggle"
              type="button"
              class="button colors-button"
              :class="{ colored }"
              :aria-expanded="colorsOpen"
              :aria-controls="colorsPanelId"
              data-testid="colors-toggle"
              :aria-label="compact ? 'Style' : undefined"
              title="Colour and size nodes and edges by query, by property or one by one"
              @click="colorsOpen = !colorsOpen"
            >
              <LuPalette class="colors-icon" />
              <span v-if="!compact">Style</span>
              <span
                v-if="usedColors.length"
                class="used-colors"
                aria-hidden="true"
              >
                <span
                  v-for="color in usedColors"
                  :key="color"
                  :style="{ background: color }"
                ></span>
              </span>
            </button>
            <Teleport to="body">
              <div
                v-if="colorsOpen"
                :id="colorsPanelId"
                ref="colorsPanelEl"
                class="colors-popover"
                tabindex="-1"
                :style="colorsPanelStyle"
              >
                <ColorsPanel
                  class="colors-popover-panel"
                  :palette="palette"
                  :ramps="ramps"
                  :queries="actions.colorQueries.value"
                  :rules="actions.colorRules.value"
                  :keys="actions.valueIndex.value"
                  :elements="actions.colorElements.value"
                  :has-search-start="actions.searchStartId.value !== undefined"
                  :element-label="actions.labelOfId"
                  :show-sizes="view === 'graph'"
                  :sizes="actions.sizeRules.value"
                  :size-keys="actions.sizeKeys.value"
                  :size-legend="actions.sizeLegend.value"
                  @row-color="actions.setRowColor"
                  @each-query="actions.colorEachQuery()"
                  @update:rules="actions.setColorRules"
                  @distance-start="actions.colorByDistance('start')"
                  @element-color="actions.setElementColorById"
                  @clear-all="actions.clearColors()"
                  @size-rule="actions.setSizeRule"
                  @close="closeColors"
                />
              </div>
            </Teleport>
          </div>
          <div v-if="collapseViews" class="views-control">
            <button
              ref="viewsToggle"
              type="button"
              class="button views-button"
              :aria-expanded="viewsOpen"
              :aria-controls="viewsMenuId"
              :title="`View: ${currentOption?.label}`"
              :aria-label="`View: ${currentOption?.label}`"
              data-testid="views-toggle"
              @click="viewsOpen = !viewsOpen"
            >
              <component :is="currentOption?.icon" class="view-icon" />
              <AkChevronDownSmall class="views-chevron" />
            </button>
            <Teleport to="body">
              <div
                v-if="viewsOpen"
                :id="viewsMenuId"
                ref="viewsMenuEl"
                class="views-menu"
                role="group"
                aria-label="Result view"
                :style="viewsMenuStyle"
                data-testid="views-menu"
              >
                <div
                  v-if="lastTab"
                  class="views-summary"
                  data-testid="results-summary"
                >
                  <span>{{ shortSummary }}</span>
                  <span v-if="lastRunLabel" class="last-run">
                    {{ lastRunLabel }}
                  </span>
                  <span
                    v-for="line in extraLines"
                    :key="line"
                    class="views-summary-line"
                  >
                    {{ line }}
                  </span>
                </div>
                <button
                  v-for="option in viewOptions"
                  :key="option.key"
                  type="button"
                  class="views-option"
                  :class="{ active: view === option.key }"
                  :aria-pressed="view === option.key"
                  :data-testid="`view-${option.key}`"
                  @click="pickView(option.key)"
                >
                  <component :is="option.icon" class="view-icon" />
                  {{ option.label }}
                </button>
              </div>
            </Teleport>
          </div>
          <div v-else class="view-toggle" role="group" aria-label="Result view">
            <button
              v-for="option in viewOptions"
              :key="option.key"
              type="button"
              class="button button-tab"
              :class="{ active: view === option.key }"
              :aria-pressed="view === option.key"
              :data-testid="`view-${option.key}`"
              :title="compact ? option.label : undefined"
              :aria-label="compact ? option.label : undefined"
              @click="selectView(option.key)"
            >
              <component :is="option.icon" class="view-icon" />
              <span v-if="!compact">{{ option.label }}</span>
            </button>
          </div>
        </div>
      </div>
    </Teleport>

    <p
      v-if="query?.error"
      class="callout callout-error run-error"
      role="alert"
      data-testid="query-run-error"
    >
      <strong>The query failed:</strong> {{ query.error }}
    </p>
    <div
      class="results-body"
      :class="{ stale: query?.isRunning }"
      :aria-busy="query?.isRunning ? 'true' : undefined"
    >
      <p
        v-if="view === 'graph' && actions.hiddenNodeCount.value > 0"
        class="callout callout-warning graph-capped"
        role="status"
        data-testid="graph-capped"
      >
        The graph shows the first {{ MAX_GRAPH_NODES.toLocaleString() }} of
        {{
          (
            actions.graphData.value.nodes.length + actions.hiddenNodeCount.value
          ).toLocaleString()
        }}
        nodes. Use the table to see them all, or narrow the query.
      </p>
      <QueryGraph v-if="view === 'graph'" :compact="compact" />
      <ResultsTable
        v-else-if="view === 'table'"
        :results="mainResults"
        :alias-of="actions.aliasOf"
        @menu="openTableMenu"
      />
      <ResultsChart
        v-else-if="view === 'chart'"
        ref="chartView"
        :results="mainResults"
        :config="query?.chart"
        :queries="chartQueries"
        :ran="!!lastTab"
        :compact="compact"
        @update:config="setChart"
      />
      <ResultsJson v-else-if="view === 'json'" :results="mainResults" />
      <ResultScalar v-else :label="scalar.label" :value="scalar.value" />
      <!-- After the view chain: between its v-if and v-else it would break it. -->
      <ColorLegend
        v-if="
          view === 'graph' &&
          (actions.colorLegend.value.length || actions.sizeLegend.value.length)
        "
        :entries="actions.colorLegend.value"
        :sizes="actions.sizeLegend.value"
        :palette="palette"
        :ramps="ramps"
        @edit="colorsOpen = true"
      />

      <div
        v-if="actions.pendingEdgeSourceId.value !== undefined"
        class="add-edge-banner"
        data-testid="add-edge-banner"
      >
        Adding edge from node {{ actions.pendingEdgeSourceId.value }} — select
        the target node in the graph (Esc to cancel)
        <button
          type="button"
          class="button"
          data-testid="add-edge-cancel"
          @click="actions.cancelAddEdge()"
        >
          Cancel
        </button>
      </div>

      <ElementDetailsPanel
        v-if="actions.selectedElement.value"
        :element="actions.selectedElement.value"
        :mode="actions.panelMode.value"
        :saving="saving"
        @close="actions.closePanel()"
        @edit="actions.editElement(actions.selectedElement.value)"
        @cancel="actions.cancelEdit()"
        @dirty="actions.setUnsavedEdits"
        @save="saveValues"
        @retry="actions.loadValues(actions.selectedElement.value.id)"
      />
    </div>

    <GraphContextMenu
      v-if="actions.menu.value"
      :x="actions.menu.value.x"
      :y="actions.menu.value.y"
      :title="elementLabel(actions.describeElement(actions.menu.value.element))"
      :actions="menuActions"
      :palette="palette"
      :color="menuColor"
      @color="setMenuColor"
      @close="actions.closeMenu()"
    />
  </section>
</template>

<style lang="less" scoped>
.run-error {
  margin-bottom: 0.5rem;
}
.results-body.stale {
  opacity: 0.6;
  transition: opacity 0.2s;
}
.query-results {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  grid-template-rows: max-content 1fr;
  gap: 0.5rem;
  min-width: 0;
  min-height: 0;
}
.query-results.toolbar-elsewhere {
  grid-template-rows: 1fr;
}
.results-toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 0.5rem;
  &.compact {
    flex-wrap: nowrap;
    min-width: 0;
    .summary {
      min-width: 0;
      flex-wrap: nowrap;
      font-size: 0.75rem;
    }
    .toolbar-actions {
      flex: none;
      gap: 0.4rem;
    }
    .view-toggle .button-tab {
      width: 1.6rem;
      height: 1.5rem;
      padding: 0;
    }
    .colors-button {
      height: 1.5rem;
      padding: 0 0.4rem;
    }
    :deep(.export-toggle) {
      width: 1.6rem;
      height: 1.5rem;
    }
  }
}
.short-summary,
.compact .summary > .last-run {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--color-text-muted);
}
.short-summary {
  .last-run {
    margin-left: 0.35rem;
    opacity: 0.75;
  }
}
.summary {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 0.4rem;
  font-size: 0.85rem;
}
.chip {
  padding: 0.15rem 0.6rem;
  border-radius: 1rem;
  border: 1px solid var(--color-border);
  background-color: var(--color-background-mute);
}
.chip-muted,
.last-run {
  color: var(--color-text-muted);
}
.toolbar-actions {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 0.5rem 0.75rem;
}
.colors-control {
  position: relative;
}
.toolbar-actions :deep(.export-toggle.button) {
  height: 1.9rem;
  padding: 0 0.7rem;
  font-size: 0.85rem;
  --backgroundColor: transparent;
  --borderColor: var(--color-border);
}
.colors-button {
  display: flex;
  align-items: center;
  gap: 0.35rem;
  height: 1.9rem;
  padding: 0 0.7rem;
  font-size: 0.85rem;
  --backgroundColor: transparent;
  --borderColor: var(--color-border);
  &.colored {
    border-color: var(--color-text-muted);
  }
}
.colors-icon {
  font-size: 1rem;
}
.used-colors {
  display: inline-flex;
  gap: 2px;
  span {
    width: 0.55rem;
    height: 0.55rem;
    border-radius: 50%;
  }
}
.colors-popover {
  position: fixed;
  z-index: var(--z-index-popover);
  display: flex;
  flex-direction: column;

  &:focus {
    outline: none;
  }
}
// Shrinks to the room the popover has, scrolling inside it; nested to win
// over the panel's own limits whatever order the styles load in.
.colors-popover .colors-popover-panel {
  min-height: 0;
  max-width: 100%;
  max-height: none;
}
// One switch of joined buttons; the chosen view is marked underneath.
.view-toggle {
  display: flex;
  border: 1px solid var(--color-border);
  border-radius: 0.3rem;
  .button-tab {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 0.35rem;
    height: 1.9rem;
    padding: 0 0.7rem;
    border: none;
    border-radius: 0;
    font-size: 0.85rem;
    --color: var(--color-text-muted);
    & + .button-tab {
      border-left: 1px solid var(--color-border);
    }
    // Inside the switch's border, so its fill doesn't show at the corners.
    &:first-child {
      border-radius: calc(0.3rem - 1px) 0 0 calc(0.3rem - 1px);
    }
    &:last-child {
      border-radius: 0 calc(0.3rem - 1px) calc(0.3rem - 1px) 0;
    }
    &.active {
      --backgroundColor: var(--color-background-mute);
      --color: var(--color-text);
      box-shadow: inset 0 -2px 0 var(--color-text);
    }
  }
}
.view-icon {
  flex: none;
  font-size: 0.95rem;
}
.views-button {
  display: flex;
  align-items: center;
  gap: 0.1rem;
  height: 1.5rem;
  padding: 0 0.15rem 0 0.4rem;
  --backgroundColor: transparent;
  --borderColor: var(--color-border);
}
.views-chevron {
  font-size: 0.9rem;
  color: var(--color-text-muted);
}
.views-menu {
  position: fixed;
  z-index: var(--z-index-popover);
  display: flex;
  flex-direction: column;
  min-width: 10rem;
  padding: 0.25rem;
  overflow-y: auto;
  border: 1px solid var(--color-border);
  border-radius: 0.375rem;
  background: var(--color-background);
}
.views-summary {
  display: flex;
  flex-wrap: wrap;
  column-gap: 0.35rem;
  padding: 0.25rem 0.5rem 0.4rem;
  margin-bottom: 0.25rem;
  border-bottom: 1px solid var(--color-border);
  font-size: 0.75rem;
  color: var(--color-text-muted);
}
.views-summary-line {
  flex-basis: 100%;
}
.views-option {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  height: 1.75rem;
  padding: 0 0.5rem;
  border: none;
  border-radius: 0.25rem;
  background: transparent;
  color: var(--color-text-muted);
  font-size: 0.85rem;
  text-align: left;
  cursor: pointer;
  &:hover {
    background: var(--color-background-mute);
  }
  &.active {
    color: var(--color-text);
    background: var(--color-background-mute);
  }
}
.results-body {
  position: relative;
  min-width: 0;
  min-height: 0;
}
.add-edge-banner {
  position: absolute;
  top: 0.5rem;
  left: 50%;
  transform: translateX(-50%);
  display: flex;
  align-items: center;
  gap: 0.75rem;
  padding: 0.4rem 0.75rem;
  border-radius: 0.5rem;
  border: 1px solid var(--graph-selected-color);
  background-color: var(--color-background-mute);
  z-index: 2;
}
// Top left: the colour legend takes the bottom left corner.
.graph-capped {
  position: absolute;
  top: 0.5rem;
  left: 0.5rem;
  max-width: calc(100% - 1rem);
  padding: 0.3rem 0.6rem;
  font-size: 0.85rem;
  pointer-events: none;
  z-index: 2;
}
</style>
