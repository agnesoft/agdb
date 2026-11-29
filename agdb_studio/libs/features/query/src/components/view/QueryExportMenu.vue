<script lang="ts" setup>
import { computed } from "vue";
import { LuFileCode, LuFileJson } from "@kalimahapps/vue-icons";
import ExportMenu from "@agdb-studio/common/src/components/export/ExportMenu.vue";
import {
  TEXT_MIME,
  downloadFile,
  downloadJson,
} from "@agdb-studio/common/src/utils/export/download";
import { exportFileName } from "@agdb-studio/common/src/utils/export/fileName";
import type { ExportItem } from "@agdb-studio/common/src/utils/export/types";
import { useQueryStore } from "../../composables/queryStore";
import { hasQuerySteps, queryFile, queryToRust } from "../../utils/queryExport";

const props = defineProps<{
  owner: string;
  db: string;
  /** The query store entry exported. */
  queryId?: string;
}>();

const queryStore = useQueryStore();
const rows = computed(() =>
  props.queryId ? queryStore.getQuery(props.queryId)?.value.rows : undefined,
);

const fileName = (extension: string) =>
  exportFileName([props.owner, props.db, "query"], extension);

const items = computed<ExportItem[]>(() => {
  const shown = rows.value;
  const disabled = !shown || !hasQuerySteps(shown);
  return [
    {
      key: "json",
      label: "Query (JSON)",
      title: "The query chains of each tab, as in query links",
      icon: LuFileJson,
      disabled,
      run: () =>
        /* v8 ignore next -- @preserve: disabled without a query */
        shown &&
        downloadJson(
          fileName("json"),
          queryFile({ owner: props.owner, db: props.db }, shown),
        ),
    },
    {
      key: "rust",
      label: "Rust code",
      icon: LuFileCode,
      disabled,
      run: () =>
        /* v8 ignore next -- @preserve: disabled without a query */
        shown && downloadFile(fileName("rs"), queryToRust(shown), TEXT_MIME),
    },
  ];
});
</script>

<template>
  <ExportMenu :items="items" label="Export query" test-id="query-export" />
</template>
