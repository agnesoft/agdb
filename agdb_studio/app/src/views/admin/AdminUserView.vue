<script lang="ts" setup>
import UserAddForm from "@agdb-studio/user/src/components/UserAddForm.vue";
import UserTable from "@agdb-studio/user/src/components/UserTable.vue";
import { useUserStore } from "@agdb-studio/user/src/composables/userStore";
import { logoutAllUsers } from "@agdb-studio/user/src/composables/userConfig";
import LoadState from "@agdb-studio/common/src/components/load/LoadState.vue";
import { useLoader } from "@agdb-studio/common/src/composables/loader/loader";
import { MdRefresh } from "@kalimahapps/vue-icons";
import { onMounted } from "vue";

const { fetchUsers } = useUserStore();

const { loading, loaded, failed, run: refresh } = useLoader(fetchUsers);
onMounted(refresh);
</script>

<template>
  <div class="admin-user-view">
    <UserAddForm />
    <div class="toolbar">
      <button
        class="button button-danger logout-all"
        title="Log out all users"
        aria-label="Log out all users"
        data-testid="logout-all-button"
        @click="logoutAllUsers"
      >
        Log out all
      </button>
      <button
        class="button refresh"
        title="Refresh"
        aria-label="Refresh users"
        data-testid="refresh-button"
        :disabled="loading"
        @click="refresh"
      >
        <MdRefresh />
      </button>
    </div>
    <LoadState
      class="table"
      :loading="loading"
      :loaded="loaded"
      :failed="failed"
      what="users"
      @retry="refresh"
    >
      <UserTable />
    </LoadState>
  </div>
</template>

<style lang="less" scoped>
@import (reference) "@agdb-studio/design/src/styles/breakpoints.less";

.admin-user-view {
  text-align: center;
  display: grid;
  gap: 0 1rem;
  grid-template-columns: minmax(0, 1fr) max-content;
  grid-template-rows: max-content max-content 1fr;
  grid-template-areas:
    "table form"
    "table toolbar"
    "table .";
  max-width: 1000px;
  justify-items: start;
  align-items: start;
  margin: 0 auto;
  .toolbar {
    grid-area: toolbar;
    display: flex;
    gap: 0.5rem;
    align-items: center;
    justify-content: space-between;
    width: 100%;
  }
  .refresh {
    width: 2rem;
    height: 2rem;
    font-size: 1rem;
    padding: 0;
    display: flex;
    justify-content: center;
    align-items: center;
  }
  .logout-all {
    font-size: 0.75rem;
    padding: 0.25rem 0.5rem;
  }
  .user-add-form {
    grid-area: form;
  }
  .table {
    grid-area: table;
    max-width: 100%;
  }
}
// The form and the table share a row on wide screens only.
@media (max-width: @bp-md-max) {
  .admin-user-view {
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: none;
    grid-template-areas:
      "form"
      "toolbar"
      "table";
    justify-items: stretch;
    gap: 1rem;
  }
}
</style>
