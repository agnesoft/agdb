<script lang="ts" setup>
import { computed, onBeforeUnmount, ref, useId } from "vue";
import { LuRotateCcw } from "@kalimahapps/vue-icons";
import {
  CHART_STYLE_FIELDS,
  MAX_CHART_TITLE,
  MAX_ITEM_NAME,
  MAX_STYLE_ENTRIES,
  isSafeKey,
  isSplit,
  ownEntry,
  unstyledChart,
  type ChartConfig,
} from "../../../utils/chartConfig";
import type { PaletteSlot } from "../../../utils/graphColorRules";
import { useGraphPalette } from "../../../composables/graphPalette";
import ColorSwatchPicker from "../../graph/ColorSwatchPicker.vue";

/** A bar, slice or line whose colour and name can be picked. */
export type ChartStyleItem = {
  /** What its colour and name are stored under. */
  itemKey: string;
  /** Its name from the data. */
  label: string;
  /** The slot it is drawn in unless one is picked. */
  defaultSlot: PaletteSlot;
  /** Its default is its own (its query's row colour), not the chart's. */
  ownDefault?: boolean;
};

const props = defineProps<{
  /** The chart as shown. */
  config: ChartConfig;
  /** The chart as stored, which changes apply to (see `ChartSettings`). */
  saved?: ChartConfig;
  items: ChartStyleItem[];
  /** The title shown when none is given. */
  generatedTitle: string;
}>();

const emit = defineEmits<{
  "update:config": [config: ChartConfig];
}>();

const palette = useGraphPalette();
const titleId = useId();
const base = computed(() => props.saved ?? props.config);

/**
 * One colour for the whole chart: bars (while some bar takes it), or a
 * single line.
 */
const hasChartColor = computed(() => {
  if (props.config.kind === "bar") {
    return !props.items.length || props.items.some((i) => !i.ownDefault);
  }
  return props.config.kind === "line" && !isSplit(props.config);
});

const styled = computed(() =>
  CHART_STYLE_FIELDS.some((field) => base.value[field] !== undefined),
);

/** What the items are, as the chart draws them. */
const itemsCaption = computed(() => {
  if (props.config.kind === "donut") return "Slices";
  if (props.config.kind === "line") return "Lines";
  return "Bars";
});

/** The config with `field` set, or left out when `value` is unset. */
const withField = <K extends (typeof CHART_STYLE_FIELDS)[number]>(
  field: K,
  value: ChartConfig[K] | undefined,
): ChartConfig => {
  const next: ChartConfig = { ...base.value };
  if (value === undefined) delete next[field];
  else next[field] = value;
  return next;
};

/**
 * A map with `key` set (as its last entry), or left out; an empty map is left
 * out as a whole. Past `MAX_STYLE_ENTRIES` the oldest entries go, as when the
 * map is read.
 */
const withEntry = <T,>(
  map: Record<string, T> | undefined,
  key: string,
  value: T | undefined,
): Record<string, T> | undefined => {
  const { [key]: _, ...rest } = map ?? {};
  const entries = Object.entries(rest);
  if (value !== undefined && isSafeKey(key)) entries.push([key, value]);
  return entries.length
    ? Object.fromEntries(entries.slice(-MAX_STYLE_ENTRIES))
    : undefined;
};

/** The text of an input. */
/* v8 ignore next -- @preserve: the events come from the inputs */
const textOf = (event: Event): string =>
  event.target instanceof HTMLInputElement ? event.target.value : "";

/**
 * Text as typed, per input ("title", or "name:" and the item key), shown
 * instead of the stored text while it is edited: a re-render from an applied
 * edit would otherwise reset the input (and its spaces) mid-typing.
 */
const drafts = ref<Record<string, string>>({});

/**
 * Text applies as it is typed (after a short pause, so the chart does not
 * redraw on every key), at once when the input is left, and before the
 * panel closes (e.g. on Escape, which leaves no change event).
 */
const TYPING_PAUSE_MS = 300;
let pending:
  { timer: ReturnType<typeof setTimeout>; apply: () => void } | undefined;
const cancelPending = () => {
  if (pending) clearTimeout(pending.timer);
  pending = undefined;
};
const flushPending = () => {
  const apply = pending?.apply;
  cancelPending();
  apply?.();
};
onBeforeUnmount(flushPending);

const onTyping = (
  field: string,
  event: Event,
  apply: (text: string) => void,
) => {
  const text = textOf(event);
  drafts.value = { ...drafts.value, [field]: text };
  cancelPending();
  const run = () => apply(text);
  pending = { timer: setTimeout(flushPending, TYPING_PAUSE_MS), apply: run };
};

/** Applies the input when it is left; it then shows the text kept. */
const onLeave = (
  field: string,
  event: Event,
  apply: (text: string) => void,
) => {
  cancelPending();
  const { [field]: _, ...rest } = drafts.value;
  drafts.value = rest;
  apply(textOf(event));
};

const applyTitle = (text: string) => {
  const title = text.trim().slice(0, MAX_CHART_TITLE);
  emit("update:config", withField("title", title || undefined));
};

const setChartColor = (slot: PaletteSlot | undefined) =>
  emit("update:config", withField("color", slot));

const setItemColor = (itemKey: string, slot: PaletteSlot | undefined) =>
  emit(
    "update:config",
    withField("colors", withEntry(base.value.colors, itemKey, slot)),
  );

const nameField = (item: ChartStyleItem) => `name:${item.itemKey}`;

const applyName = (item: ChartStyleItem, text: string) => {
  const name = text.trim().slice(0, MAX_ITEM_NAME);
  // The data's own name is no rename.
  const value = name && name !== item.label ? name : undefined;
  emit(
    "update:config",
    withField("names", withEntry(base.value.names, item.itemKey, value)),
  );
};

const reset = () => {
  cancelPending();
  drafts.value = {};
  emit("update:config", unstyledChart(base.value));
};
</script>

<template>
  <section class="chart-style" aria-label="Style" data-testid="chart-style">
    <label class="caption" :for="titleId">Title</label>
    <input
      :id="titleId"
      class="text"
      type="text"
      :value="drafts.title ?? base.title ?? ''"
      :placeholder="generatedTitle"
      :maxlength="MAX_CHART_TITLE"
      data-testid="chart-style-title"
      @input="onTyping('title', $event, applyTitle)"
      @change="onLeave('title', $event, applyTitle)"
    />
    <template v-if="hasChartColor">
      <span class="caption">Colour</span>
      <span class="color">
        <ColorSwatchPicker
          :palette="palette"
          :model-value="base.color"
          :default-slot="0"
          label="Chart colour"
          clear-label="Default colour"
          data-testid="chart-style-color"
          @update:model-value="setChartColor"
        />
        <span v-if="items.length" class="hint">{{
          config.groupBy.by === "query"
            ? "for bars of queries without a colour, unless picked below"
            : "for every bar, unless picked below"
        }}</span>
      </span>
    </template>
    <template v-if="items.length">
      <span class="caption items-caption">{{ itemsCaption }}</span>
      <ul
        class="items"
        :aria-label="itemsCaption"
        data-testid="chart-style-items"
      >
        <li
          v-for="item in items"
          :key="item.itemKey"
          class="item"
          data-testid="chart-style-item"
        >
          <ColorSwatchPicker
            :palette="palette"
            :model-value="ownEntry(base.colors, item.itemKey)"
            :default-slot="item.defaultSlot"
            :label="`Colour of ${item.label}`"
            clear-label="Default colour"
            @update:model-value="setItemColor(item.itemKey, $event)"
          />
          <span class="data-label" :title="item.label">{{ item.label }}</span>
          <input
            class="text"
            type="text"
            :value="
              drafts[nameField(item)] ??
              ownEntry(base.names, item.itemKey) ??
              ''
            "
            :maxlength="MAX_ITEM_NAME"
            placeholder="Rename…"
            :aria-label="`Name of ${item.label}`"
            data-testid="chart-style-name"
            @input="
              onTyping(nameField(item), $event, (t) => applyName(item, t))
            "
            @change="
              onLeave(nameField(item), $event, (t) => applyName(item, t))
            "
          />
        </li>
      </ul>
    </template>
    <div class="actions">
      <button
        type="button"
        class="reset"
        :disabled="!styled"
        title="Back to the generated title, default colours and data names"
        data-testid="chart-style-reset"
        @click="reset"
      >
        <LuRotateCcw aria-hidden="true" />
        <span>Reset</span>
      </button>
    </div>
  </section>
</template>

<style lang="less" scoped>
// Captions in a column of their own, controls beside them.
.chart-style {
  display: grid;
  grid-template-columns: max-content minmax(0, 1fr);
  align-items: center;
  gap: 0.5rem 0.75rem;
  padding: 0.85rem 1rem;
  font-size: 0.85rem;
}
.actions {
  grid-column: 1 / -1;
  display: flex;
  justify-content: flex-start;
}
.caption {
  color: var(--color-text-muted);
}
// Beside the first row of items, not the middle of the list.
.items-caption {
  align-self: start;
  padding-top: 0.3rem;
}
.color {
  display: inline-flex;
  align-items: center;
  gap: 0.5rem;
}
.hint {
  color: var(--color-text-muted);
  font-size: 0.8rem;
}
// Side by side where there is room, one per line in a narrow widget.
.items {
  display: grid;
  // Never wider than the panel, e.g. in a small widget's settings popover.
  grid-template-columns: repeat(auto-fill, minmax(min(17rem, 100%), 1fr));
  gap: 0.3rem 1rem;
  margin: 0;
  padding: 0;
  list-style: none;
}
.item {
  display: grid;
  // The data label gives way first, the rename keeps room to type in.
  grid-template-columns: max-content minmax(0, 9rem) minmax(5rem, 1fr);
  align-items: center;
  gap: 0.5rem;
}
.data-label {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--color-text);
}
// Larger swatches here: they are the colour controls, not markers.
:deep(.swatch-trigger:not(.empty)) {
  width: 1rem;
  height: 1rem;
  box-shadow: 0 0 0 2px var(--color-background-soft);
  &:hover,
  &:focus-visible {
    outline: 1px solid var(--color-text-muted);
    outline-offset: 2px;
  }
}
.text {
  width: 100%;
  max-width: 24rem;
  height: 1.6rem;
  padding: 0 0.4rem;
  border: 1px solid var(--color-border);
  border-radius: 0.25rem;
  background: var(--color-background);
  color: var(--color-text);
  font-size: 0.85rem;
  &::placeholder {
    color: var(--color-text-muted);
    opacity: 0.7;
  }
  &:hover,
  &:focus {
    outline: none;
    border-color: var(--color-border-hover);
  }
}
.reset {
  display: inline-flex;
  align-items: center;
  gap: 0.3rem;
  height: 1.5rem;
  padding: 0 0.45rem;
  border: 1px solid var(--color-border);
  border-radius: 0.25rem;
  background: transparent;
  color: var(--color-text-muted);
  font-size: 0.8rem;
  cursor: pointer;
  &:hover:not(:disabled) {
    background: var(--color-background-mute);
    color: var(--color-text);
  }
  &:disabled {
    opacity: 0.4;
    cursor: default;
  }
}
</style>
