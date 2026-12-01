import { reactive } from "vue";

export type SortDirection = "asc" | "desc";

type TableFilter = {
  filters: Map<string, string>;
  sort: Map<string, SortDirection>;
};

/** Reactive, so tables re-sort when the sort changes. */
const tableFilters = reactive(new Map<symbol | string, TableFilter>());

const getTableFilter = (tableName: symbol | string): TableFilter => {
  const existing = tableFilters.get(tableName);
  if (existing) return existing;
  // Reactive already, so it is the same object the map hands out.
  const created: TableFilter = reactive({
    filters: new Map(),
    sort: new Map(),
  });
  tableFilters.set(tableName, created);
  return created;
};

/** Reads the filter without creating it, e.g. while rendering. */
const findTableFilter = (tableName: symbol | string): TableFilter | undefined =>
  tableFilters.get(tableName);

const addFilter = (
  tableName: symbol | string,
  columnKey: string,
  value: string,
): void => {
  const tableFilter = getTableFilter(tableName);
  tableFilter.filters.set(columnKey, value);
};

const removeFilter = (tableName: symbol | string, filterKey: string): void => {
  const tableFilter = getTableFilter(tableName);
  tableFilter.filters.delete(filterKey);
};

const setSort = (
  tableName: symbol | string,
  columnKey: string,
  direction: SortDirection,
): void => {
  const tableFilter = getTableFilter(tableName);
  tableFilter.sort.clear();
  tableFilter.sort.set(columnKey, direction);
};

const getSortDirection = (
  tableName: symbol | string,
  columnKey: string,
): SortDirection | undefined => findTableFilter(tableName)?.sort.get(columnKey);

/** Cycles a column through ascending, descending and unsorted. */
const toggleSort = (tableName: symbol | string, columnKey: string): void => {
  const current = getSortDirection(tableName, columnKey);
  if (current === "desc") getTableFilter(tableName).sort.clear();
  else setSort(tableName, columnKey, current === "asc" ? "desc" : "asc");
};

export {
  getTableFilter,
  findTableFilter,
  addFilter,
  removeFilter,
  setSort,
  getSortDirection,
  toggleSort,
};
