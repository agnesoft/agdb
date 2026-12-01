<script lang="ts" setup>
import { onMounted, onUnmounted, provide, ref } from "vue";
import QueryBuilderTabs from "../builder/QueryBuilderTabs.vue";
import QueryResults from "../results/QueryResults.vue";
import { useQueryStore } from "../../composables/queryStore";
import { useQueryUrlSync } from "../../composables/queryUrlSync";
import type { TAB } from "../../composables/types";

const props = defineProps<{
  /** An existing query store entry to work on; it is not synced to the URL. */
  queryId?: string;
  /** The builder tabs to show (all by default). */
  tabs?: readonly TAB[];
  /** Keep the chosen view and pins of missing elements (see QueryResults). */
  keepView?: boolean;
}>();

const queryId = ref<string | undefined>(props.queryId);
const queryStore = useQueryStore();
const urlSync = useQueryUrlSync();
onMounted(() => {
  if (props.queryId) return;
  const baseId = crypto.randomUUID();
  queryId.value = `query-${baseId}`;
  queryStore.addQuery({ id: queryId.value });
  urlSync.start(queryId.value);
});
// Its own entry goes with the view; a given one belongs to the caller.
onUnmounted(() => {
  if (!props.queryId && queryId.value) queryStore.deleteQuery(queryId.value);
});

provide("queryId", queryId);
defineExpose({ queryId });
</script>

<template>
  <div class="query-workspace">
    <QueryBuilderTabs :tabs="tabs" />
    <QueryResults :keep-view="keepView" />
  </div>
</template>

<style lang="less" scoped>
// Not ".query-view": the app page root uses that class, and its scoped styles
// also reach this component's root element (and turned the grid into a flex box).
.query-workspace {
  // Fill what is left of the page below the heading; the graph takes whatever the builder doesn't.
  flex: 1;
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  grid-template-rows: max-content minmax(20rem, 1fr);
  grid-gap: 1rem;
  width: 100%;
}
</style>
