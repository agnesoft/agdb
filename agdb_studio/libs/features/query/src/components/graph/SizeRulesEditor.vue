<script lang="ts" setup>
import { computed } from "vue";
import {
  DEGREE_DIRECTIONS,
  SIZE_SCALES,
  sizeRuleLabel,
  type NodeSizeRule,
  type SizeConfig,
  type SizeLegendEntry,
  type SizeScale,
  type SizeTarget,
} from "../../utils/graphSizeRules";

/**
 * Sizes nodes and edges: one rule each, applied as soon as it is picked.
 * Nodes by a numeric property or their connections, edges by a numeric
 * property. The shown range comes from the legend of the shown elements.
 */
const props = defineProps<{
  sizes: SizeConfig;
  /** Numeric keys of the shown nodes and of the shown edges. */
  keys: Readonly<Record<SizeTarget, readonly string[]>>;
  legend: readonly SizeLegendEntry[];
}>();

const emit = defineEmits<{
  update: [target: SizeTarget, rule: NodeSizeRule | undefined];
}>();

const NONE = "";
const DEGREE = "degree:";
const PROPERTY = "property:";

const noKeys = computed(
  () => !props.keys.nodes.length && !props.keys.edges.length,
);

/** The keys offered for a target, keeping the current one if the results lost it. */
const keysFor = (target: SizeTarget): string[] => {
  const rule = props.sizes[target];
  const keys = [...props.keys[target]];
  return rule?.kind === "property" && !keys.includes(rule.key)
    ? [rule.key, ...keys]
    : keys;
};

const valueOf = (rule: NodeSizeRule | undefined): string => {
  if (!rule) return NONE;
  return rule.kind === "degree"
    ? `${DEGREE}${rule.direction}`
    : `${PROPERTY}${rule.key}`;
};

const pick = (target: SizeTarget, value: string) => {
  if (value.startsWith(DEGREE)) {
    const direction = DEGREE_DIRECTIONS.find((d) => `${DEGREE}${d}` === value);
    /* v8 ignore if -- @preserve: only known directions are offered */
    if (!direction) return;
    emit("update", target, { kind: "degree", direction });
  } else if (value.startsWith(PROPERTY)) {
    const previous = props.sizes[target];
    // A new key keeps the scale picked for the one before.
    const scale = previous?.kind === "property" ? previous.scale : undefined;
    emit("update", target, {
      kind: "property",
      key: value.slice(PROPERTY.length),
      ...(scale ? { scale } : {}),
    });
  } else {
    emit("update", target, undefined);
  }
};

const scaleOf = (target: SizeTarget): SizeScale => {
  const rule = props.sizes[target];
  return rule?.kind === "property" && rule.scale === "log" ? "log" : "linear";
};

const setScale = (target: SizeTarget, value: string) => {
  const rule = props.sizes[target];
  const scale = SIZE_SCALES.find((s) => s === value);
  /* v8 ignore if -- @preserve: known scales are offered for property rules only */
  if (rule?.kind !== "property" || !scale) return;
  emit("update", target, {
    kind: "property",
    key: rule.key,
    ...(scale === "log" ? { scale } : {}),
  });
};

const rangeOf = (target: SizeTarget): string | undefined => {
  const entry = props.legend.find((e) => e.target === target);
  return entry && `${entry.start} – ${entry.end}`;
};

const TARGETS: { target: SizeTarget; label: string }[] = [
  { target: "nodes", label: "Nodes" },
  { target: "edges", label: "Edges" },
];
</script>

<template>
  <div class="size-rules-editor" data-testid="size-rules-editor">
    <div
      v-for="{ target, label } in TARGETS"
      :key="target"
      class="size-line"
      :data-testid="`size-rule-${target}`"
    >
      <span class="target">{{ label }}</span>
      <select
        :value="valueOf(sizes[target])"
        :aria-label="`Size ${target} by`"
        :data-testid="`size-rule-${target}-by`"
        @change="pick(target, ($event.target as HTMLSelectElement).value)"
      >
        <option :value="NONE">same size</option>
        <template v-if="target === 'nodes'">
          <option
            v-for="direction in DEGREE_DIRECTIONS"
            :key="direction"
            :value="`${DEGREE}${direction}`"
          >
            {{ sizeRuleLabel({ kind: "degree", direction }) }}
          </option>
        </template>
        <option
          v-for="key in keysFor(target)"
          :key="key"
          :value="`${PROPERTY}${key}`"
        >
          {{ key }}
        </option>
      </select>
      <select
        v-if="sizes[target]?.kind === 'property'"
        class="scale"
        :value="scaleOf(target)"
        :aria-label="`Scale of ${target} sizes`"
        :data-testid="`size-rule-${target}-scale`"
        @change="setScale(target, ($event.target as HTMLSelectElement).value)"
      >
        <option v-for="scale in SIZE_SCALES" :key="scale" :value="scale">
          {{ scale }}
        </option>
      </select>
      <span
        v-if="rangeOf(target)"
        class="range"
        :data-testid="`size-rule-${target}-range`"
        >{{ rangeOf(target) }}</span
      >
      <button
        v-if="sizes[target]"
        type="button"
        class="button icon-button"
        :aria-label="`Same size for all ${target}`"
        title="Same size for all"
        :data-testid="`size-rule-${target}-remove`"
        @click="emit('update', target, undefined)"
      >
        ×
      </button>
    </div>
    <p v-if="noKeys" class="hint" data-testid="size-rule-no-keys">
      The results have no numeric properties; nodes can still be sized by their
      connections.
    </p>
  </div>
</template>

<style lang="less" scoped>
.size-rules-editor {
  display: flex;
  flex-direction: column;
  gap: 0.3rem;
}
.size-line {
  display: flex;
  align-items: center;
  gap: 0.3rem;
  select {
    flex: 1 1 7rem;
    min-width: 0;
  }
  .scale {
    flex: 0 0 auto;
  }
}
.target {
  flex: 0 0 3rem;
}
.range {
  flex: 0 0 auto;
  color: var(--color-text-muted);
  font-variant-numeric: tabular-nums;
}
.icon-button {
  padding: 0 0.4rem;
  line-height: 1.3rem;
}
.hint {
  font-size: 0.75rem;
  color: var(--color-text-muted);
}
</style>
