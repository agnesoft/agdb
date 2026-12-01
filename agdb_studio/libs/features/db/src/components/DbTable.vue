<script lang="ts" setup>
import AgdbTableExport from "@agdb-studio/common/src/components/table/AgdbTableExport.vue";
import AgdbTable from "@agdb-studio/common/src/components/table/AgdbTable.vue";
import { useDbStore } from "../composables/dbStore";
import { addTable } from "@agdb-studio/common/src/composables/table/tableConfig";
import { setTableData } from "@agdb-studio/common/src/composables/table/tableData";
import { computed, useTemplateRef, watchEffect } from "vue";
import { dbColumns } from "../composables/dbConfig";
import DbDetails from "./DbDetails.vue";
import { useRouter } from "vue-router";
import { useAdmin } from "@agdb-studio/router/src/admin";

const { databases, getDbName, fetchDatabases } = useDbStore();

const TABLE_KEY = Symbol("databases");

const router = useRouter();
const { isAdminView } = useAdmin();
const queryRouteName = computed(() =>
  isAdminView.value ? "admin-query" : "query",
);

addTable({
  name: TABLE_KEY,
  columns: dbColumns,
  uniqueKey: (row) =>
    /* v8 ignore next -- @preserve */
    getDbName({
      owner: row.owner?.toString() ?? "",
      db: row.db?.toString() ?? "",
    }),
  fetchData: fetchDatabases,
  onRowClick: (row) => {
    if (!row.owner || !row.db) {
      return;
    }
    router.push({
      name: queryRouteName.value,
      params: {
        owner: row.owner?.toString(),
        db: row.db?.toString(),
      },
    });
  },
});

watchEffect(() => {
  setTableData(TABLE_KEY, databases.value);
});

const printArea = useTemplateRef<HTMLElement>("printArea");
</script>

<template>
  <div class="table-wrap print-expand">
    <div
      v-if="databases.length"
      ref="printArea"
      class="db-table"
      data-testid="db-table"
    >
      <div class="table-tools no-print">
        <AgdbTableExport
          :table="TABLE_KEY"
          :file-name="['databases']"
          :print-target="printArea"
        />
      </div>
      <AgdbTable :name="TABLE_KEY" label="Databases">
        <template #rowDetails="{ row }">
          <DbDetails :row="row" />
        </template>
      </AgdbTable>
    </div>

    <p v-else data-testid="empty-table-message">No databases found</p>
  </div>
</template>

<style lang="less" scoped>
.table-wrap {
  overflow: auto;
}
.db-table {
  width: min(1400px, 100%);
  margin: 0 auto;
}
.table-tools {
  display: flex;
  justify-content: flex-end;
  margin-bottom: 0.25rem;
}
@media print {
  .db-table {
    width: 100%;
  }
}
</style>
