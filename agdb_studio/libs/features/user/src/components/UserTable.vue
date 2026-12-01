<script lang="ts" setup>
import AgdbTableExport from "@agdb-studio/common/src/components/table/AgdbTableExport.vue";
import { addTable } from "@agdb-studio/common/src/composables/table/tableConfig";
import { setTableData } from "@agdb-studio/common/src/composables/table/tableData";
import { userColumns, userExportColumns } from "../composables/userConfig";
import { useUserStore } from "../composables/userStore";
import { useTemplateRef, watchEffect } from "vue";
import AgdbTable from "@agdb-studio/common/src/components/table/AgdbTable.vue";

const { users, fetchUsers } = useUserStore();

const TABLE_KEY = Symbol("users");

addTable({
  name: TABLE_KEY,
  columns: userColumns,
  uniqueKey: "username",
  fetchData: fetchUsers,
  exportColumns: userExportColumns,
});

watchEffect(() => {
  setTableData(
    TABLE_KEY,
    users.value.map((user) => ({
      username: user.username,
      admin: user.admin,
      sessionCount: user.sessions?.length ?? 0,
    })),
  );
});

const printArea = useTemplateRef<HTMLElement>("printArea");
</script>

<template>
  <div class="table-wrap print-expand">
    <div v-if="users.length" ref="printArea" class="user-table">
      <div class="table-tools no-print">
        <AgdbTableExport
          :table="TABLE_KEY"
          :file-name="['users']"
          :print-target="printArea"
        />
      </div>
      <AgdbTable :name="TABLE_KEY" label="Users" />
    </div>

    <p v-else>No users found</p>
  </div>
</template>

<style lang="less" scoped>
.table-wrap {
  overflow: auto;
}
.user-table {
  width: min(600px, 100%);
  margin: 0 auto;
}
.table-tools {
  display: flex;
  justify-content: flex-end;
  margin-bottom: 0.25rem;
}

.user-table :deep(.crown-icon) {
  color: var(--crown-color);
}
</style>
