<script lang="ts" setup>
import { computed, provide, useSlots } from "vue";
import { getRows } from "../../composables/table/tableData";
import AgdbTableRow from "./AgdbTableRow.vue";
import AgdbTableHeader from "./AgdbTableHeader.vue";
import { getTableColumns } from "../../composables/table/tableConfig";
import { type TRow } from "../../composables/table/types";
import {
  INJECT_KEY_COLUMNS,
  INJECT_KEY_TABLE_NAME,
} from "../../composables/table/constants";

const props = defineProps({
  name: {
    type: [Symbol, String],
    required: true,
  },
  /** Accessible name of the table, e.g. "Databases". */
  label: { type: String, required: false, default: undefined },
});

const rows = computed(() => {
  return getRows(props.name);
});
const columns = computed(() => {
  return getTableColumns<TRow>(props.name);
});
const tableKey = computed(() => props.name);
/** Column counts for the layout; actions are not printed. */
const columnStyle = computed(() => ({
  "--table-columns": columns.value.size,
  "--table-print-columns": [...columns.value.values()].filter(
    (column) => !column.actions,
  ).length,
}));
provide(INJECT_KEY_TABLE_NAME, tableKey);
provide(INJECT_KEY_COLUMNS, columns);

const slots = useSlots();
</script>

<template>
  <div
    class="agdb-table print-expand"
    role="table"
    :aria-label="label"
    :class="{ expandable: !!slots.rowDetails }"
    :style="columnStyle"
  >
    <AgdbTableHeader :table-key="name" :rows-expandable="!!slots.rowDetails" />
    <template v-for="row in rows" :key="row[0]">
      <AgdbTableRow :row="row[1]" :columns="columns" data-testid="table-row">
        <template v-if="slots.rowDetails" #rowDetails>
          <slot name="rowDetails" :row="row[1]"></slot>
        </template>
      </AgdbTableRow>
    </template>
  </div>
</template>

<style lang="less" scoped>
/*
 * The table defines the columns once; the header and every row take them as
 * a subgrid, so each column is as wide as its widest cell and all line up.
 * When the columns do not fit, the table scrolls sideways.
 */
.agdb-table {
  display: grid;
  grid-template-columns: repeat(var(--table-columns), minmax(max-content, 1fr));
  column-gap: 1rem;
  align-content: start;
  padding: 1rem;
  border: 1px solid var(--color-border);
  border-radius: 0.5rem;
  margin: 0 auto;
  max-width: 100%;
  overflow: auto;
  // Absolutely placed content (e.g. visually hidden headers) scrolls with
  // the table instead of widening the page.
  position: relative;
  &.expandable {
    grid-template-columns:
      repeat(var(--table-columns), minmax(max-content, 1fr))
      2.5rem;
  }
}
.agdb-table ::v-deep(.columns),
.agdb-table ::v-deep(.agdb-table-row-wrap) {
  display: grid;
  grid-column: 1 / -1;
  grid-template-columns: subgrid;
}
.agdb-table ::v-deep(.columns) {
  padding: 0.5rem;
  white-space: nowrap;
}
.agdb-table ::v-deep(.expanded-row) {
  grid-column: 1 / -1;
}
// The paper is narrower than the screen: the printed columns share its width.
@media print {
  .agdb-table,
  .agdb-table.expandable {
    grid-template-columns: repeat(var(--table-print-columns), minmax(0, 1fr));
    column-gap: 0.5rem;
  }
  .agdb-table ::v-deep(.columns) {
    white-space: normal;
    overflow-wrap: anywhere;
  }
}
</style>
