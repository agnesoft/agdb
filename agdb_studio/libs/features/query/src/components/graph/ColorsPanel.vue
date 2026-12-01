<script lang="ts" setup>
import type { ColorRule, PaletteSlot } from "../../utils/graphColorRules";
import ColorSwatchPicker from "./ColorSwatchPicker.vue";
import ColorRulesEditor, { type ValueIndexEntry } from "./ColorRulesEditor.vue";
import type { RampName } from "../../utils/graphStyle";
import SizeRulesEditor from "./SizeRulesEditor.vue";
import type {
  NodeSizeRule,
  SizeConfig,
  SizeLegendEntry,
  SizeTarget,
} from "../../utils/graphSizeRules";

/** One query of the last run, as it can be coloured. */
export type ColorQuery = {
  rowId: string;
  index: number;
  label: string;
  slot?: PaletteSlot;
};

/** An element coloured by hand. */
export type ColorElement = { id: number; slot: PaletteSlot; label: string };

/**
 * Everything that styles the graph. Colours in the order they apply: by
 * query, by property (overrides queries), by hand on single elements
 * (overrides all). Sizes of nodes and edges, where the view draws them.
 */
defineProps<{
  palette: readonly string[];
  ramps: Readonly<Record<RampName, readonly string[]>>;
  queries: readonly ColorQuery[];
  rules: readonly ColorRule[];
  keys: readonly ValueIndexEntry[];
  elements: readonly ColorElement[];
  /** The last run searched from a node that is shown. */
  hasSearchStart?: boolean;
  /** The label of a shown element, for distance rules. */
  elementLabel?: (id: number) => string;
  /** The view draws sizes (the graph), so they can be set. */
  showSizes?: boolean;
  sizes?: SizeConfig;
  /** Numeric keys of the shown nodes and edges, to size them by. */
  sizeKeys?: Readonly<Record<SizeTarget, readonly string[]>>;
  sizeLegend?: readonly SizeLegendEntry[];
}>();

const emit = defineEmits<{
  "row-color": [rowId: string, slot: PaletteSlot | undefined];
  "each-query": [];
  "update:rules": [rules: ColorRule[]];
  "distance-start": [];
  "element-color": [id: number, slot: PaletteSlot | undefined];
  "clear-all": [];
  "size-rule": [target: SizeTarget, rule: NodeSizeRule | undefined];
  close: [];
}>();
</script>

<template>
  <div
    class="colors-panel"
    data-testid="colors-panel"
    role="dialog"
    aria-label="Style"
    @keydown.esc.stop="emit('close')"
  >
    <header class="panel-header">
      <h4>Style</h4>
      <button
        type="button"
        class="button close-button"
        aria-label="Close style"
        @click="emit('close')"
      >
        ×
      </button>
    </header>

    <section class="section" data-testid="colors-queries">
      <h5>By query</h5>
      <p v-if="!queries.length" class="hint">
        Run a query to colour what each query returns.
      </p>
      <template v-else>
        <div
          v-for="q in queries"
          :key="q.rowId"
          class="query-line"
          data-testid="colors-query"
        >
          <span class="query-index">{{ q.index }}</span>
          <span class="query-label" :title="q.label">{{ q.label }}</span>
          <ColorSwatchPicker
            inline
            :palette="palette"
            :model-value="q.slot"
            :label="`Colour of query ${q.index}`"
            @update:model-value="(slot) => emit('row-color', q.rowId, slot)"
          />
        </div>
        <button
          v-if="queries.length > 1"
          type="button"
          class="button button-transparent link-button"
          data-testid="colors-each-query"
          @click="emit('each-query')"
        >
          Give each query its own colour
        </button>
      </template>
    </section>

    <section class="section" data-testid="colors-properties">
      <h5>By property <span class="overrides">overrides queries</span></h5>
      <ColorRulesEditor
        :rules="rules"
        :palette="palette"
        :ramps="ramps"
        :keys="keys"
        :element-label="elementLabel"
        @update:rules="(next) => emit('update:rules', next)"
      />
      <button
        v-if="hasSearchStart"
        type="button"
        class="button button-transparent link-button"
        data-testid="colors-distance-start"
        @click="emit('distance-start')"
      >
        Colour by distance from the search start
      </button>
      <p class="hint">Right-click a node to colour by distance from it.</p>
    </section>

    <section class="section" data-testid="colors-elements">
      <h5>Single elements <span class="overrides">override all</span></h5>
      <div
        v-for="el in elements"
        :key="el.id"
        class="query-line"
        data-testid="colors-element"
      >
        <span class="query-label">{{ el.label }}</span>
        <ColorSwatchPicker
          inline
          :palette="palette"
          :model-value="el.slot"
          :label="`Colour of ${el.label}`"
          @update:model-value="(slot) => emit('element-color', el.id, slot)"
        />
      </div>
      <p class="hint">
        Right-click a node or edge in the graph to give it its own colour.
      </p>
    </section>

    <button
      type="button"
      class="button button-transparent clear-button"
      data-testid="color-clear-all"
      @click="emit('clear-all')"
    >
      Clear all colours
    </button>

    <section v-if="showSizes" class="section" data-testid="sizes">
      <h5>Sizes</h5>
      <SizeRulesEditor
        :sizes="sizes ?? {}"
        :keys="sizeKeys ?? { nodes: [], edges: [] }"
        :legend="sizeLegend ?? []"
        @update="(target, rule) => emit('size-rule', target, rule)"
      />
      <p class="hint">Connections count the edges shown in the result.</p>
    </section>
  </div>
</template>

<style lang="less" scoped>
.colors-panel {
  display: flex;
  flex-direction: column;
  gap: 0.6rem;
  width: 26rem;
  // Fallbacks: anchored as a popover, the popover sets the room it has.
  max-width: calc(100vw - 2rem);
  max-height: 70vh;
  overflow-y: auto;
  padding: 0.6rem 0.75rem;
  font-size: 0.85rem;
  background-color: var(--color-background-mute);
  border: 1px solid var(--color-border);
  border-radius: 0.4rem;
  box-shadow: 0 8px 16px var(--shadow-color);
}
.panel-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  h4 {
    font-weight: bold;
  }
}
.close-button {
  padding: 0 0.4rem;
  line-height: 1.3rem;
}
.section {
  display: flex;
  flex-direction: column;
  gap: 0.3rem;
  padding-top: 0.5rem;
  border-top: 1px solid var(--color-border);
  h5 {
    font-weight: bold;
    font-size: 0.8rem;
  }
}
.overrides {
  margin-left: 0.3rem;
  font-weight: normal;
  color: var(--color-text-muted);
}
.query-line {
  display: flex;
  align-items: center;
  gap: 0.5rem;
}
.query-index {
  flex: 0 0 1.2rem;
  text-align: right;
  color: var(--color-text-muted);
}
.query-label {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.hint {
  font-size: 0.75rem;
  color: var(--color-text-muted);
}
.link-button,
.clear-button {
  align-self: flex-start;
  padding: 0;
  font-size: 0.8rem;
}
.clear-button {
  opacity: 0.7;
  &:hover {
    opacity: 1;
    color: var(--error-color);
  }
}
</style>
