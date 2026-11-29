<script lang="ts" setup>
import type { DbElement, QueryResult } from "@agnesoft/agdb_api";
import { computed } from "vue";
import { dbValueToString } from "../../utils/graphDataUtils";
import { resultsTableData } from "../../utils/resultsTableData";

const props = defineProps<{
  results: QueryResult[];
  /** Alias of a node id, shown in its own column when any node has one. */
  aliasOf?: (id: number) => string | undefined;
}>();

const emit = defineEmits<{
  menu: [element: DbElement, x: number, y: number];
}>();

const table = computed(() => resultsTableData(props.results, props.aliasOf));
const hasAliases = computed(() => table.value.hasAliases);
const showOrigin = computed(() => table.value.showOrigin);
const hasEdges = computed(() => table.value.hasEdges);
const keys = computed(() => table.value.keys);

const rows = computed(() =>
  table.value.rows.map((row) => ({
    ...row,
    cells: keys.value.map((k) => {
      const value = row.values.get(k);
      return value === undefined ? "" : dbValueToString(value);
    }),
  })),
);

const openMenu = (element: DbElement, event: MouseEvent) => {
  emit("menu", element, event.clientX, event.clientY);
};
</script>

<template>
  <div class="results-table print-expand" data-testid="results-table">
    <table v-if="rows.length">
      <thead>
        <tr>
          <th class="actions-col no-print"></th>
          <th>id</th>
          <th v-if="hasAliases">alias</th>
          <th v-if="showOrigin" title="Queries of the batch that returned it">
            result
          </th>
          <template v-if="hasEdges">
            <th>from</th>
            <th>to</th>
          </template>
          <th v-for="key in keys" :key="key">{{ key }}</th>
        </tr>
      </thead>
      <tbody>
        <tr
          v-for="row in rows"
          :key="row.key"
          data-testid="results-table-row"
          @contextmenu.prevent="
            (event: MouseEvent) =>
              row.element.id !== 0 && openMenu(row.element, event)
          "
        >
          <td class="actions-col no-print">
            <button
              v-if="row.element.id !== 0"
              type="button"
              class="button row-menu"
              title="Element actions"
              aria-label="Element actions"
              data-testid="results-row-menu"
              @click.stop="(event: MouseEvent) => openMenu(row.element, event)"
            >
              ⋮
            </button>
          </td>
          <td class="id">
            {{ row.element.id === 0 ? "(database)" : row.element.id }}
          </td>
          <td v-if="hasAliases" class="alias">{{ row.alias }}</td>
          <td v-if="showOrigin" class="origin">{{ row.origin }}</td>
          <template v-if="hasEdges">
            <td>{{ row.element.id < 0 ? row.element.from : "" }}</td>
            <td>{{ row.element.id < 0 ? row.element.to : "" }}</td>
          </template>
          <td v-for="(cell, cellIndex) in row.cells" :key="cellIndex">
            {{ cell }}
          </td>
        </tr>
      </tbody>
    </table>
    <p v-else class="empty">No elements.</p>
  </div>
</template>

<style lang="less" scoped>
.results-table {
  height: 100%;
  min-height: 20rem;
  max-height: calc(100vh - 14rem);
  overflow: auto;
  border: 1px solid var(--color-border);
  border-radius: 4px;
}
table {
  width: 100%;
  border-collapse: collapse;
}
th,
td {
  text-align: left;
  padding: 0.35rem 0.6rem;
  border-bottom: 1px solid var(--color-border);
  white-space: nowrap;
}
th {
  position: sticky;
  top: 0;
  background-color: var(--color-background-mute);
  color: var(--color-text-muted);
  font-size: 0.85rem;
}
tbody tr:hover {
  background-color: var(--color-background-soft);
}
.id {
  font-weight: bold;
}
.alias,
.origin {
  color: var(--color-text-muted);
}
.actions-col {
  width: 2rem;
}
.row-menu {
  padding: 0 0.4rem;
}
.empty {
  padding: 1rem;
  color: var(--color-text-muted);
}
</style>
