<script lang="ts" setup>
import type { DbElement, QueryResult } from "@agnesoft/agdb_api";
import { computed, ref, watch } from "vue";
import { dbValueToString } from "../../utils/graphDataUtils";
import { resultsTableData } from "../../utils/resultsTableData";
import { isPagePrinting } from "@agdb-studio/common/src/composables/print/print";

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

/** Rows per page: a big result stays quick to show and scroll. */
const PAGE_SIZE = 100;
const page = ref(0);
const pageCount = computed(() =>
  Math.ceil(table.value.rows.length / PAGE_SIZE),
);
watch(table, () => {
  page.value = 0;
});
// A printout has every row.
const firstRow = computed(() =>
  isPagePrinting() ? 0 : page.value * PAGE_SIZE,
);
const lastRow = computed(() =>
  isPagePrinting()
    ? table.value.rows.length
    : Math.min(firstRow.value + PAGE_SIZE, table.value.rows.length),
);

const rows = computed(() =>
  table.value.rows.slice(firstRow.value, lastRow.value).map((row) => ({
    ...row,
    cells: keys.value.map((k) => {
      const value = row.values.get(k);
      return value === undefined ? "" : dbValueToString(value);
    }),
  })),
);

const openMenu = (element: DbElement, event: MouseEvent) => {
  // A key press has no pointer position: the menu opens below the button.
  if (event.detail === 0 && event.currentTarget instanceof Element) {
    const rect = event.currentTarget.getBoundingClientRect();
    emit("menu", element, rect.left, rect.bottom);
    return;
  }
  emit("menu", element, event.clientX, event.clientY);
};
</script>

<template>
  <div class="results-wrap">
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
                :aria-label="`Actions for element ${row.element.id}`"
                data-testid="results-row-menu"
                @click.stop="
                  (event: MouseEvent) => openMenu(row.element, event)
                "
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
    <nav
      v-if="pageCount > 1"
      class="pager no-print"
      aria-label="Result pages"
      data-testid="results-pager"
    >
      <button
        type="button"
        class="button"
        :disabled="page === 0"
        data-testid="results-prev"
        @click="page--"
      >
        Previous
      </button>
      <span aria-live="polite" data-testid="results-page">
        Rows {{ (firstRow + 1).toLocaleString() }}–{{
          lastRow.toLocaleString()
        }}
        of {{ table.rows.length.toLocaleString() }}
      </span>
      <button
        type="button"
        class="button"
        :disabled="page >= pageCount - 1"
        data-testid="results-next"
        @click="page++"
      >
        Next
      </button>
    </nav>
  </div>
</template>

<style lang="less" scoped>
.results-wrap {
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
}
.results-table {
  flex: 1 1 auto;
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
.pager {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  flex-wrap: wrap;
  gap: 0.5rem;
  padding-top: 0.4rem;
  font-size: 0.85rem;
}
.empty {
  padding: 1rem;
  color: var(--color-text-muted);
}
</style>
