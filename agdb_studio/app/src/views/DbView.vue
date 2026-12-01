<script lang="ts" setup>
import { useDbStore } from "@agdb-studio/db/src/composables/dbStore";
import { onMounted } from "vue";
import DbAddForm from "@agdb-studio/db/src/components/DbAddForm.vue";
import DbTable from "@agdb-studio/db/src/components/DbTable.vue";
import LoadState from "@agdb-studio/common/src/components/load/LoadState.vue";
import { useLoader } from "@agdb-studio/common/src/composables/loader/loader";
import { MdRefresh } from "@kalimahapps/vue-icons";

const { fetchDatabases } = useDbStore();

const { loading, loaded, failed, run: refresh } = useLoader(fetchDatabases);
onMounted(refresh);
</script>

<template>
  <div class="db-view">
    <div class="header">
      <DbAddForm />
      <button
        class="button refresh"
        title="Refresh"
        aria-label="Refresh databases"
        data-testid="refresh-button"
        :disabled="loading"
        @click="refresh"
      >
        <MdRefresh />
      </button>
    </div>
    <LoadState
      :loading="loading"
      :loaded="loaded"
      :failed="failed"
      what="databases"
      @retry="refresh"
    >
      <DbTable />
    </LoadState>
  </div>
</template>

<style lang="less" scoped>
.db-view {
  text-align: center;
}
.header {
  display: grid;
  justify-content: space-between;
  align-items: center;
  grid-template-columns: 2rem minmax(0, 1fr) 2rem;
  grid-template-areas: ". form refresh";
  max-width: 1200px;
  margin: 0 auto;
  .button {
    grid-area: refresh;
    width: 2rem;
    height: 2rem;
    font-size: 1rem;
    padding: 0;
    display: flex;
    justify-content: center;
    align-items: center;
  }
  .db-add-form {
    grid-area: form;
  }
}
</style>
