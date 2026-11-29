<script lang="ts" setup>
import { ref, useTemplateRef } from "vue";
import { onClickOutside } from "@vueuse/core";
import { LuDownload } from "@kalimahapps/vue-icons";
import type { ExportItem } from "../../utils/export/types";

const props = withDefaults(
  defineProps<{
    items: ExportItem[];
    /** Only the icon on the button (e.g. in a widget header). */
    compact?: boolean;
    label?: string;
    testId?: string;
  }>(),
  { label: "Export", testId: "export" },
);

const open = ref(false);
const menu = useTemplateRef<HTMLElement>("menu");
onClickOutside(menu, () => (open.value = false));

const toggle = useTemplateRef<HTMLButtonElement>("toggle");
/** Closes the menu from the keyboard; focus goes back to its button. */
const close = () => {
  open.value = false;
  toggle.value?.focus();
};

const runItem = (item: ExportItem) => {
  open.value = false;
  item.run();
};
</script>

<template>
  <div ref="menu" class="export-menu no-print" @keydown.esc.stop="close">
    <button
      ref="toggle"
      type="button"
      class="export-toggle"
      :class="props.compact ? 'compact' : 'button'"
      :title="props.label"
      :aria-label="props.label"
      :aria-expanded="open"
      :data-testid="`${props.testId}-menu`"
      @click="open = !open"
    >
      <LuDownload />
      <span v-if="!props.compact">{{ props.label }}</span>
    </button>
    <div v-if="open" class="export-items" role="menu">
      <button
        v-for="item in props.items"
        :key="item.key"
        type="button"
        :disabled="item.disabled"
        :title="item.title"
        :data-testid="`${props.testId}-${item.key}`"
        role="menuitem"
        @click="runItem(item)"
      >
        <component :is="item.icon" v-if="item.icon" />
        {{ item.label }}
      </button>
    </div>
  </div>
</template>

<style lang="less" scoped>
.export-menu {
  position: relative;
  display: inline-flex;
}
.export-toggle {
  display: inline-flex;
  align-items: center;
  gap: 0.35rem;
  cursor: pointer;
  &.compact {
    justify-content: center;
    width: 1.75rem;
    height: 1.75rem;
    padding: 0;
    border: none;
    border-radius: 0.25rem;
    background: transparent;
    color: var(--color-text);
    &:hover {
      background: var(--color-background-mute);
    }
  }
}
.export-items {
  position: absolute;
  top: calc(100% + 0.25rem);
  right: 0;
  z-index: var(--z-index-dropdown);
  display: flex;
  flex-direction: column;
  min-width: 11rem;
  padding: 0.25rem;
  border: 1px solid var(--color-border);
  border-radius: 0.375rem;
  background: var(--color-background);
  > button {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    width: 100%;
    height: 1.75rem;
    padding: 0 0.5rem;
    border: none;
    border-radius: 0.25rem;
    background: transparent;
    color: var(--color-text);
    font-size: 0.85rem;
    white-space: nowrap;
    cursor: pointer;
    &:hover:not(:disabled) {
      background: var(--color-background-mute);
    }
    &:disabled {
      opacity: 0.4;
      cursor: default;
    }
  }
}
</style>
