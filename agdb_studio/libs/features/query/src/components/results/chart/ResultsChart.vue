<script lang="ts" setup>
import type { QueryResult } from "@agnesoft/agdb_api";
import { computed, nextTick, ref, useTemplateRef } from "vue";
import { onClickOutside, useElementSize } from "@vueuse/core";
import { LuSlidersHorizontal } from "@kalimahapps/vue-icons";
import {
  chartLabel,
  chartTitle,
  isSafeKey,
  isSplit,
  ownEntry,
  resultKeys,
  showableChart,
  suggestChart,
  type ChartConfig,
} from "../../../utils/chartConfig";
import {
  computeChart,
  computeSeries,
  type ChartPoint,
  type ChartQuery,
} from "../../../utils/chartData";
import {
  OTHER_COLOR,
  distinctSlots,
  formatValue,
  itemColor,
  itemName,
  paletteColor,
} from "../../../utils/chartScale";
import type { ChartStyleItem } from "./ChartStyle.vue";
import ChartSettings from "./ChartSettings.vue";
import ChartStyleDialog from "./ChartStyleDialog.vue";
import ChartBar from "./ChartBar.vue";
import ChartLine, { type LineSeries } from "./ChartLine.vue";
import type { CsvCell } from "@agdb-studio/common/src/utils/export/csv";
import ChartDonut from "./ChartDonut.vue";
import ChartStat from "./ChartStat.vue";

const props = defineProps<{
  results: QueryResult[];
  /** Unset shows a chart suggested from the results. */
  config?: ChartConfig;
  /** The queries of the batch, for charts by query. */
  queries?: ChartQuery[];
  /** The query has run (else there is nothing to chart yet). */
  ran?: boolean;
  /** Settings in a popover instead of a strip, e.g. on a dashboard widget. */
  compact?: boolean;
}>();

const emit = defineEmits<{
  "update:config": [config: ChartConfig];
}>();

/** The chart as stored (or suggested), and as it can be shown. */
const saved = computed(() => props.config ?? suggestChart(props.results));
const chart = computed(() => showableChart(saved.value));
const keys = computed(() => resultKeys(props.results));
const data = computed(() =>
  computeChart(props.results, chart.value, props.queries),
);
const label = computed(() => chartTitle(chart.value));

/** A line per query of the batch, along the property grouped by. */
const series = computed(() => {
  const { groupBy, measure } = chart.value;
  if (!isSplit(chart.value) || groupBy.by !== "property") return undefined;
  return computeSeries(
    props.results,
    groupBy.key,
    measure,
    seriesQueries.value,
  );
});

/**
 * The queries with the colour each line has: the one picked for it, else its
 * row's, so that the lines left take colours none of these has.
 */
const seriesQueries = computed<ChartQuery[]>(() =>
  props.results.map((_, i) => {
    const query = props.queries?.[i];
    const slot =
      ownEntry(chart.value.colors, query?.rowId ?? `query-${i}`) ?? query?.slot;
    return {
      label: query?.label ?? `#${i + 1}`,
      ...(query?.rowId === undefined ? {} : { rowId: query.rowId }),
      ...(slot === undefined ? {} : { slot }),
    };
  }),
);

/** Donut slices need a positive share of the whole. */
const positive = computed(() =>
  chart.value.kind === "donut"
    ? data.value.points.filter((p) => p.value > 0)
    : data.value.points,
);

/**
 * The slot an item is drawn in unless one is picked for it: its query's row
 * colour, else a slice one the others do not have and a bar the chart's
 * colour. (A line takes its series slot.)
 */
const defaultSlot = (point: ChartPoint, index: number): number =>
  chart.value.kind === "donut"
    ? (donutSlots.value[index] ?? 0)
    : (point.defaultSlot ?? chart.value.color ?? 0);

/**
 * Slices keep apart: those without a picked or row colour take the colours
 * no other slice has.
 */
const donutSlots = computed(() =>
  // "Other" (always last) is neutral and takes none.
  distinctSlots(
    positive.value
      .filter((p) => !p.other)
      .map((p) => ownEntry(chart.value.colors, p.itemKey) ?? p.defaultSlot),
  ),
);

/** What colours and names can be picked for: bars, slices or lines. */
const items = computed<ChartStyleItem[]>(() => {
  const { kind } = chart.value;
  if (series.value) {
    return series.value.series.flatMap((s) =>
      s.itemKey === undefined || !isSafeKey(s.itemKey)
        ? []
        : [{ itemKey: s.itemKey, label: s.label, defaultSlot: s.slot ?? 0 }],
    );
  }
  if (kind !== "bar" && kind !== "donut") return [];
  return positive.value.flatMap((p, i) =>
    p.itemKey === undefined || p.other || !isSafeKey(p.itemKey)
      ? []
      : [
          {
            itemKey: p.itemKey,
            label: p.label,
            defaultSlot: defaultSlot(p, i),
            ...(kind === "bar" && p.defaultSlot !== undefined
              ? { ownDefault: true }
              : {}),
          },
        ],
  );
});

/** The points as drawn: with their picked names and colours. */
const shown = computed(() =>
  positive.value.map((p, i): ChartPoint => ({
    ...p,
    label: itemName(chart.value.names, p, p.label),
    ...(p.other
      ? {}
      : { color: itemColor(chart.value.colors, p, defaultSlot(p, i)) }),
  })),
);

/** What the line chart draws: the series, or the one line of the points. */
const lines = computed<{
  xs: { key: string; label: string }[];
  series: LineSeries[];
}>(() => {
  if (series.value) {
    return {
      xs: series.value.xs,
      series: series.value.series.map((s) => {
        const name = itemName(chart.value.names, s, s.label);
        return {
          key: s.key,
          label: name,
          // A given name is shown at the line's end, shortened as needed.
          ...(name === s.label ? { short: s.short } : {}),
          color:
            s.slot === undefined
              ? OTHER_COLOR
              : itemColor(chart.value.colors, s, s.slot),
          values: s.values,
        };
      }),
    };
  }
  return {
    // Not renamed: the X labels place the points along a number or date axis.
    xs: positive.value,
    series: [
      {
        key: "value",
        label: label.value,
        color: paletteColor(chart.value.color ?? 0),
        values: positive.value.map((p) => p.value),
      },
    ],
  };
});

const hasData = computed(() =>
  series.value ? series.value.xs.length > 0 : shown.value.length > 0,
);

/** Why there is no chart, with what to do about it. */
const empty = computed<string | undefined>(() => {
  if (!props.ran) return "Nothing to chart yet — run the query.";
  if (hasData.value) return undefined;
  const { groupBy, measure } = chart.value;
  const has = (key: string) => keys.value.some((k) => k.key === key);
  if (!props.results.length) return "The query returned no results.";
  if (
    chart.value.kind !== "stat" &&
    groupBy.by === "property" &&
    !has(groupBy.key)
  ) {
    return `No element has "${groupBy.key}" — pick another property to group by.`;
  }
  if (chart.value.kind === "donut" && data.value.points.length) {
    return "A donut needs positive values — try a bar chart.";
  }
  if (measure.aggregate !== "count") {
    return `No element has a number in "${measure.key}" — pick another value to show.`;
  }
  /* v8 ignore next -- @preserve: counts give a point for every key or query */
  return "A donut needs positive values — try a bar chart.";
});

/** What was left out of the chart, so a smaller number is not a surprise. */
const footnote = computed(() => {
  if (empty.value) return undefined;
  const notes: string[] = [];
  const { skipped, folded } = series.value ?? data.value;
  const { groupBy, measure } = chart.value;
  if (skipped) {
    const keysUsed = [
      ...(chart.value.kind !== "stat" && groupBy.by === "property"
        ? [groupBy.key]
        : []),
      ...(measure.aggregate !== "count" ? [measure.key] : []),
    ];
    notes.push(
      `${skipped} ${skipped === 1 ? "element" : "elements"} without ${keysUsed
        .map((k) => `"${k}"`)
        .join(" or ")} left out`,
    );
  }
  if (folded && series.value) {
    notes.push(`${folded} more queries in "Other"`);
  } else if (folded) {
    const what = groupBy.by === "query" ? "queries" : "groups";
    notes.push(`${folded} smaller ${what} in "Other"`);
  }
  const dropped = data.value.points.length - positive.value.length;
  if (dropped) {
    const groups = dropped === 1 ? "group" : "groups";
    notes.push(`${dropped} ${groups} of zero or less not shown`);
  }
  return notes.join(" · ") || undefined;
});

const area = useTemplateRef<HTMLElement>("area");
const { width, height } = useElementSize(area);
const size = computed(() => ({
  width: Math.floor(width.value),
  height: Math.floor(height.value),
}));

const settingsOpen = ref(false);
/** The title, colours and names, in a dialog (over the popover's place). */
const styleOpen = ref(false);
const openStyle = () => {
  settingsOpen.value = false;
  styleOpen.value = true;
};

const root = useTemplateRef<HTMLElement>("root");
/**
 * Closes the dialog, giving the focus back to where it was opened from: the
 * Style button, or (its popover closed) the settings button.
 */
const closeStyle = async () => {
  styleOpen.value = false;
  await nextTick();
  root.value
    ?.querySelector<HTMLElement>(
      props.compact
        ? '[data-testid="chart-settings-toggle"]'
        : '[data-testid="chart-style-toggle"]',
    )
    ?.focus();
};
const popover = useTemplateRef<HTMLElement>("popover");
onClickOutside(popover, () => (settingsOpen.value = false));

const update = (next: ChartConfig) => emit("update:config", next);

/** The chart's numbers, as in its data table, e.g. for a CSV file. */
const exportTable = (): { headers: string[]; rows: CsvCell[][] } => {
  const { groupBy, kind } = chart.value;
  const first = groupBy.by === "query" ? "query" : groupBy.key;
  if (series.value) {
    const { xs, series: shownLines } = lines.value;
    return {
      headers: [first, ...shownLines.map((s) => s.label)],
      rows: xs.map((x, i) => [x.label, ...shownLines.map((s) => s.values[i])]),
    };
  }
  const points = kind === "line" ? positive.value : shown.value;
  return {
    headers: [first, label.value],
    rows: empty.value ? [] : points.map((p) => [p.label, p.value]),
  };
};

defineExpose({ exportTable });
</script>

<template>
  <div
    ref="root"
    class="results-chart"
    :class="{ compact }"
    data-testid="results-chart"
  >
    <ChartSettings
      v-if="!compact"
      class="strip no-print"
      :config="chart"
      :saved="saved"
      :keys="keys"
      :queries="results.length"
      @update:config="update"
      @style="openStyle"
    />
    <div class="head">
      <span class="title" data-testid="chart-title">{{ label }}</span>
      <div
        v-if="compact"
        ref="popover"
        class="settings-control"
        @keydown.esc.stop="settingsOpen = false"
      >
        <button
          type="button"
          class="settings-toggle no-print"
          title="Chart settings"
          aria-label="Chart settings"
          :aria-expanded="settingsOpen"
          data-testid="chart-settings-toggle"
          @click="settingsOpen = !settingsOpen"
        >
          <LuSlidersHorizontal />
        </button>
        <ChartSettings
          v-if="settingsOpen"
          class="popover"
          :config="chart"
          :saved="saved"
          :keys="keys"
          :queries="results.length"
          @update:config="update"
          @style="openStyle"
        />
      </div>
    </div>
    <div ref="area" class="area">
      <p v-if="empty" class="empty" data-testid="chart-empty">{{ empty }}</p>
      <template v-else-if="size.width > 0 && size.height > 0">
        <ChartStat
          v-if="chart.kind === 'stat'"
          :value="shown[0]?.value ?? 0"
          :label="label"
        />
        <ChartBar
          v-else-if="chart.kind === 'bar'"
          :points="shown"
          :width="size.width"
          :height="size.height"
          :label="label"
        />
        <ChartLine
          v-else-if="chart.kind === 'line'"
          :xs="lines.xs"
          :series="lines.series"
          :axis="series?.axis ?? data.axis"
          :width="size.width"
          :height="size.height"
          :label="label"
        />
        <ChartDonut
          v-else
          :points="shown"
          :width="size.width"
          :height="size.height"
          :label="label"
        />
      </template>
    </div>
    <ChartStyleDialog
      v-if="styleOpen"
      :config="chart"
      :saved="saved"
      :items="items"
      :generated-title="chartLabel(chart)"
      @update:config="update"
      @close="closeStyle"
    />
    <p v-if="footnote" class="footnote" data-testid="chart-footnote">
      {{ footnote }}
    </p>
    <!-- The chart's numbers for screen readers. -->
    <table v-if="!empty" class="visually-hidden" data-testid="chart-data-table">
      <caption>
        {{
          label
        }}
      </caption>
      <template v-if="series">
        <thead>
          <tr>
            <td />
            <th v-for="s in lines.series" :key="s.key" scope="col">
              {{ s.label }}
            </th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="(x, i) in series.xs" :key="x.key">
            <th scope="row">{{ x.label }}</th>
            <td v-for="s in series.series" :key="s.key">
              {{ s.values[i] === undefined ? "–" : formatValue(s.values[i]) }}
            </td>
          </tr>
        </tbody>
      </template>
      <tbody v-else>
        <!-- A single line's X labels are its data's, not renamed. -->
        <tr
          v-for="point in chart.kind === 'line' ? positive : shown"
          :key="point.key"
        >
          <th scope="row">{{ point.label }}</th>
          <td>{{ formatValue(point.value) }}</td>
        </tr>
      </tbody>
    </table>
  </div>
</template>

<style lang="less" scoped>
.results-chart {
  position: relative;
  display: flex;
  flex-direction: column;
  gap: 0.5rem;
  height: 100%;
  min-height: 20rem;
  padding: 0.75rem;
  border: 1px solid var(--color-border);
  border-radius: 4px;
  background-color: var(--graph-background);
  // The widget around it is the frame.
  &.compact {
    gap: 0.25rem;
    min-height: 0;
    padding: 0.25rem;
    border: none;
    .head {
      min-height: 1.25rem;
    }
  }
}
.strip {
  padding-bottom: 0.5rem;
  border-bottom: 1px solid var(--color-border);
}
.head {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  min-height: 1.5rem;
}
.title {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--color-text-muted);
  font-size: 0.8rem;
}
// The popover is placed within the chart (not under the button), so it
// stays inside a small widget and scrolls there.
.settings-control {
  margin-left: auto;
}
.settings-toggle {
  display: flex;
  align-items: center;
  justify-content: center;
  width: 1.5rem;
  height: 1.5rem;
  padding: 0;
  border: none;
  border-radius: 0.25rem;
  background: transparent;
  color: var(--color-text-muted);
  cursor: pointer;
  &:hover,
  &[aria-expanded="true"] {
    background: var(--color-background-mute);
    color: var(--color-text);
  }
}
.popover {
  position: absolute;
  top: 2.25rem;
  right: 0.5rem;
  z-index: var(--z-index-dropdown);
  // One column that scrolls when the widget is short: wrapping (as the
  // strip does) would start a second column beside it instead.
  flex-direction: column;
  flex-wrap: nowrap;
  align-items: stretch;
  width: max-content;
  max-width: min(20rem, calc(100% - 1rem));
  max-height: calc(100% - 2.75rem);
  overflow: hidden auto;
  padding: 0.6rem;
  border: 1px solid var(--color-border);
  border-radius: 0.375rem;
  background: var(--color-background);
  box-shadow: 0 4px 12px rgb(0 0 0 / 15%);
  > :deep(*) {
    flex-shrink: 0;
    min-width: 0;
  }
  :deep(.field) {
    justify-content: space-between;
  }
  // The chart types wrap in a narrow widget rather than widen it.
  :deep(.kinds) {
    flex-wrap: wrap;
  }
  :deep(.style-toggle) {
    align-self: flex-start;
  }
}
.area {
  position: relative;
  flex: 1;
  min-height: 0;
  // Tooltips and value labels may reach past the plot.
  overflow: visible;
}
.empty {
  display: flex;
  align-items: center;
  justify-content: center;
  height: 100%;
  margin: 0;
  padding: 0 1rem;
  color: var(--color-text-muted);
  text-align: center;
}
.footnote {
  margin: 0;
  color: var(--color-text-muted);
  font-size: 0.75rem;
}
.visually-hidden {
  position: absolute;
  width: 1px;
  height: 1px;
  overflow: hidden;
  clip-path: inset(50%);
  white-space: nowrap;
}
/* Printed from the browser (Ctrl+P), the chart keeps its screen size:
   it shrinks to fit the page instead of being cut off. */
@media print {
  .area :deep(svg) {
    max-width: 100%;
    height: auto;
  }
}
</style>
