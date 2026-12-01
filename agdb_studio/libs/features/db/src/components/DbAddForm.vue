<script lang="ts" setup>
import { ref } from "vue";
import { useDbStore } from "../composables/dbStore";
import type { DbKind } from "@agnesoft/agdb_api";

const name = ref("");
const db_type = ref<DbKind>("memory");

const { addDatabase, fetchDatabases } = useDbStore();

const loading = ref(false);

const add = () => {
  if (!name.value) return;
  loading.value = true;

  addDatabase({
    name: name.value,
    db_type: db_type.value,
  })
    .then(() => {
      loading.value = false;
      name.value = "";
      db_type.value = "memory";
      fetchDatabases();
    })
    .catch(() => {
      loading.value = false;
    });
};
</script>

<template>
  <div class="db-add-form">
    <h2>Add Database</h2>
    <form id="db-add-form" :aria-busy="loading" @submit.prevent="add">
      <label>
        <span class="label">Name</span>
        <input
          v-model="name"
          type="text"
          name="db-name"
          autocomplete="off"
          data-testid="db-name-input"
          required
        />
      </label>
      <label>
        <span class="label">Type</span>
        <select v-model="db_type" name="db-type">
          <option value="memory">Memory</option>
          <option value="file">File</option>
          <option value="mapped">Mapped</option>
        </select>
      </label>
      <button
        type="submit"
        class="button"
        :disabled="loading"
        data-testid="add-db-button"
      >
        Add
      </button>
    </form>
  </div>
</template>

<style lang="less" scoped>
.db-add-form {
  margin: 1rem auto;
  padding: 1rem;
  border: 1px solid var(--color-border);
  border-radius: 0.5rem;
}

form {
  display: flex;
  flex-wrap: wrap;
  align-items: flex-end;
  justify-content: center;
  gap: 0.5rem;
}
label {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  .label {
    font-size: 0.85rem;
    color: var(--color-text-muted);
  }
}
input,
select {
  padding: 0.2rem 0.5rem;
  border: 1px solid var(--color-border);
  border-radius: 0.2rem;
}
</style>
