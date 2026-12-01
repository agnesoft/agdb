<script lang="ts" setup>
import type { QueryResult } from "@agnesoft/agdb_api";
import { computed, ref, watch } from "vue";
import { addNotification } from "@agdb-studio/notification/src/composables/notificationStore";
import { copyText } from "../../utils/clipboard";
import { isPagePrinting } from "@agdb-studio/common/src/composables/print/print";

const props = defineProps<{
  results: QueryResult[];
}>();

const json = computed(() => JSON.stringify(props.results, null, 2));

/** Characters shown before "Show all": a huge text block freezes the page. */
const PREVIEW_LENGTH = 50_000;
const showAll = ref(false);
watch(json, () => {
  showAll.value = false;
});
// A printout has all of it.
const cut = computed(
  () =>
    !showAll.value && !isPagePrinting() && json.value.length > PREVIEW_LENGTH,
);
const shown = computed(() =>
  cut.value ? json.value.slice(0, PREVIEW_LENGTH) : json.value,
);

const copy = async () => {
  if (await copyText(json.value)) {
    addNotification({ type: "success", title: "Copied to clipboard" });
  } else {
    addNotification({ type: "error", title: "Copy to clipboard failed" });
  }
};
</script>

<template>
  <div class="results-json print-expand" data-testid="results-json">
    <button
      type="button"
      class="button copy-button no-print"
      data-testid="json-copy"
      @click="copy"
    >
      Copy
    </button>
    <pre>{{ shown }}</pre>
    <p v-if="cut" class="cut no-print">
      Showing {{ PREVIEW_LENGTH.toLocaleString() }} of
      {{ json.length.toLocaleString() }} characters.
      <button
        type="button"
        class="button"
        data-testid="json-show-all"
        @click="showAll = true"
      >
        Show all
      </button>
    </p>
  </div>
</template>

<style lang="less" scoped>
.results-json {
  position: relative;
  height: 100%;
  min-height: 20rem;
  max-height: calc(100vh - 14rem);
  overflow: auto;
  border: 1px solid var(--color-border);
  border-radius: 4px;
  background-color: var(--graph-background);
  pre {
    padding: 0.75rem 1rem;
    font-size: 0.85rem;
  }
}
.cut {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  padding: 0 1rem 0.75rem;
  color: var(--color-text-muted);
  font-size: 0.85rem;
}
.copy-button {
  position: sticky;
  float: right;
  top: 0.5rem;
  margin: 0.5rem;
}
</style>
