<script lang="ts" setup>
import { onMounted, useId, useTemplateRef } from "vue";
import { useEventListener } from "@vueuse/core";
import { ClCloseMd } from "@kalimahapps/vue-icons";
import type { ChartConfig } from "../../../utils/chartConfig";
import ChartStyle, { type ChartStyleItem } from "./ChartStyle.vue";

/**
 * The chart's title, colours and names in a dialog over the page, so they
 * have room however small the chart is. Edits apply as they are made; the
 * backdrop is light so the chart stays in view behind it.
 */
defineProps<{
  config: ChartConfig;
  saved?: ChartConfig;
  items: ChartStyleItem[];
  generatedTitle: string;
}>();

const emit = defineEmits<{
  "update:config": [config: ChartConfig];
  close: [];
}>();

const headingId = useId();
const dialog = useTemplateRef<HTMLElement>("dialog");

const FOCUSABLE = "button:not([disabled]), input:not([disabled])";
const focusables = () => [
  ...(dialog.value?.querySelectorAll<HTMLElement>(FOCUSABLE) ?? []),
];

// The first field, so typing can start at once.
onMounted(() => dialog.value?.querySelector<HTMLElement>("input")?.focus());

/**
 * Escape closes it and Tab keeps within it, wherever the focus is: a picked
 * colour closes its swatches and leaves the focus on the page. (An open
 * swatch picker takes its own Escape first.)
 */
useEventListener(document, "keydown", (event: KeyboardEvent) => {
  if (event.key === "Escape") {
    emit("close");
    return;
  }
  if (event.key !== "Tab") return;
  const all = focusables();
  /* v8 ignore next -- @preserve: the dialog always has its buttons */
  if (!all.length) return;
  const at = all.findIndex((el) => el === document.activeElement);
  const next = event.shiftKey
    ? at <= 0
      ? all.length - 1
      : at - 1
    : at === -1 || at === all.length - 1
      ? 0
      : at + 1;
  event.preventDefault();
  all[next]!.focus();
});

/**
 * Closes on a click of the backdrop itself, not one that started inside
 * (e.g. selecting text dragged past the dialog's edge).
 */
let pressedOnBackdrop = false;
const onPress = (event: PointerEvent) => {
  pressedOnBackdrop = event.target === event.currentTarget;
};
const onBackdropClick = () => {
  if (pressedOnBackdrop) emit("close");
  pressedOnBackdrop = false;
};
</script>

<template>
  <Teleport to="body">
    <div
      class="backdrop"
      data-testid="chart-style-dialog"
      @pointerdown="onPress"
      @click.self="onBackdropClick"
    >
      <section
        ref="dialog"
        class="dialog"
        role="dialog"
        aria-modal="true"
        :aria-labelledby="headingId"
      >
        <header class="head">
          <h3 :id="headingId">Chart style</h3>
          <button
            type="button"
            class="close"
            aria-label="Close"
            data-testid="chart-style-close"
            @click="emit('close')"
          >
            <ClCloseMd />
          </button>
        </header>
        <ChartStyle
          class="body"
          :config="config"
          :saved="saved"
          :items="items"
          :generated-title="generatedTitle"
          @update:config="emit('update:config', $event)"
        />
        <footer class="foot">
          <button
            type="button"
            class="button"
            data-testid="chart-style-done"
            @click="emit('close')"
          >
            Done
          </button>
        </footer>
      </section>
    </div>
  </Teleport>
</template>

<style lang="less" scoped>
.backdrop {
  position: fixed;
  inset: 0;
  z-index: var(--z-index-modal);
  display: flex;
  align-items: center;
  justify-content: center;
  // Light: the chart behind shows each edit.
  background-color: var(--overlay-color-soft);
}
.dialog {
  display: flex;
  flex-direction: column;
  width: 34rem;
  max-width: calc(100vw - 2rem);
  max-height: calc(100vh - 4rem);
  border: 1px solid var(--color-border);
  border-radius: 5px;
  background-color: var(--color-background-soft);
  box-shadow: 0 4px 16px var(--shadow-color);
}
.head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 0.5rem 0.75rem 0.5rem 1rem;
  border-bottom: 1px solid var(--color-border);
  h3 {
    margin: 0;
    font-size: 1rem;
  }
}
.close {
  display: flex;
  padding: 0.25rem;
  border: none;
  border-radius: 0.25rem;
  background: none;
  color: var(--color-text-muted);
  cursor: pointer;
  &:hover {
    background: var(--color-background-mute);
    color: var(--color-text);
  }
}
.body {
  min-height: 0;
  overflow-y: auto;
}
.foot {
  display: flex;
  justify-content: flex-end;
  padding: 0.6rem 1rem;
  border-top: 1px solid var(--color-border);
}
</style>
