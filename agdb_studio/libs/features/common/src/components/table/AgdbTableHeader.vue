<script lang="ts" setup>
import { INJECT_KEY_TABLE_NAME } from "../../composables/table/constants";
import { getTableColumnsArray } from "../../composables/table/tableConfig";
import {
  getSortDirection,
  toggleSort,
} from "../../composables/table/tableFilter";
import { computed, inject, type Ref } from "vue";
import {
  AkChevronDownSmall,
  AkChevronUpSmall,
  AkChevronVertical,
} from "@kalimahapps/vue-icons";

const tableKey = inject<Ref<symbol | string>>(INJECT_KEY_TABLE_NAME);
const columns = computed(() => {
  if (!tableKey?.value) {
    return [];
  }
  return getTableColumnsArray(tableKey.value);
});
const ARIA_SORT = { asc: "ascending", desc: "descending" } as const;
const direction = (key: string) =>
  tableKey?.value ? getSortDirection(tableKey.value, key) : undefined;
const ariaSort = (key: string) => {
  const current = direction(key);
  return current ? ARIA_SORT[current] : "none";
};
const sort = (key: string) => {
  if (tableKey?.value) toggleSort(tableKey.value, key);
};

defineProps({
  rowsExpandable: {
    type: Boolean,
    default: false,
  },
});
</script>

<template>
  <div
    :class="['agdb-table-header columns', { expandable: rowsExpandable }]"
    role="row"
  >
    <div
      v-for="column in columns"
      :key="column.key"
      role="columnheader"
      :class="{ 'no-print': column.actions }"
      :aria-sort="column.sortable ? ariaSort(column.key) : undefined"
    >
      <button
        v-if="column.sortable"
        type="button"
        class="sort-button"
        :title="`Sort by ${column.title}`"
        @click="sort(column.key)"
      >
        {{ column.title }}
        <AkChevronUpSmall
          v-if="direction(column.key) === 'asc'"
          class="sort-icon"
          aria-hidden="true"
        />
        <AkChevronDownSmall
          v-else-if="direction(column.key) === 'desc'"
          class="sort-icon"
          aria-hidden="true"
        />
        <AkChevronVertical
          v-else
          class="sort-icon unsorted"
          aria-hidden="true"
        />
      </button>
      <template v-else>{{ column.title }}</template>
    </div>
    <div v-if="rowsExpandable" role="columnheader" class="no-print">
      <span class="visually-hidden">Details</span>
    </div>
  </div>
</template>

<style lang="less" scoped>
.agdb-table-header {
  &.columns {
    border: 1px solid var(--color-border);
  }

  div {
    font-weight: bold;
    font-size: 1.05rem;
  }
}
.sort-button {
  display: inline-flex;
  align-items: center;
  gap: 0.2rem;
  padding: 0;
  border: 0;
  background: none;
  color: inherit;
  font: inherit;
  cursor: pointer;
  &:hover .sort-icon.unsorted {
    opacity: 1;
  }
}
.sort-icon.unsorted {
  opacity: 0.5;
}
@media print {
  .sort-icon {
    display: none;
  }
}
</style>
