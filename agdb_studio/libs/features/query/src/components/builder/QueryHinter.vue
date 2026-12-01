<script lang="ts" setup>
import { nextTick, ref, watch } from "vue";
import type { QueryType } from "../../composables/types";

type Hint = {
  type: QueryType;
  label: string;
};

const props = defineProps<{
  hints: Hint[];
  activeIndex?: number;
  /** Id of the list, referenced by the input's `aria-controls`. */
  listId: string;
}>();
defineEmits<{
  (e: "selectHint", hint: QueryType): void;
}>();

/** The id of option `index`, for the input's `aria-activedescendant`. */
const optionId = (index: number) => `${props.listId}-option-${index}`;

const listElement = ref<HTMLElement>();

// The list scrolls: keep the option chosen with the arrow keys in view.
watch(
  () => props.activeIndex,
  async (index) => {
    await nextTick();
    const option = listElement.value?.querySelector<HTMLElement>(
      `#${CSS.escape(optionId(index ?? 0))}`,
    );
    option?.scrollIntoView?.({ block: "nearest" });
  },
);
</script>

<template>
  <div
    :id="listId"
    ref="listElement"
    class="query-hinter"
    role="listbox"
    aria-label="Next query steps"
  >
    <div
      v-for="(hint, index) in hints"
      :id="optionId(index)"
      :key="hint.type"
      class="hinter-item"
      :class="{ active: index === activeIndex }"
      role="option"
      :aria-selected="index === activeIndex"
      @mousedown.prevent
      @click.stop.prevent="$emit('selectHint', hint.type)"
    >
      {{ hint.label }}
    </div>
  </div>
</template>

<style lang="less" scoped>
.query-hinter {
  position: absolute;
  top: 100%;
  left: 0;
  background: var(--color-background-soft);
  border: 1px solid var(--color-border);
  box-shadow: 0 2px 4px var(--shadow-color);
  z-index: 10;
  max-height: 20rem;
  overflow-y: auto;
  width: max-content;
  min-width: 10rem;
  border-radius: 0.25rem;
}
.hinter-item {
  padding: 0.2rem 0.5rem;
  cursor: pointer;
  transition:
    background-color 0.2s ease,
    opacity 0.2s ease;
  border-radius: 0.25rem;
  &:hover {
    background-color: var(--color-background);
    opacity: 0.8;
  }
  &.active {
    background-color: var(--orange-2);
    color: var(--black);
  }
}
</style>
