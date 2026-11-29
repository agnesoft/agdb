import type { CsvCell } from "../../utils/export/csv";
import { toCsv } from "../../utils/export/csv";
import { getTable } from "./tableConfig";
import { getRows } from "./tableData";
import type { Column, TCellType, TRow } from "./types";

/** A table as exported: its columns and the rows shown (filtered, sorted). */
export type TableExport = {
  headers: string[];
  keys: string[];
  rows: CsvCell[][];
};

const exportValue = (column: Column<TRow>, value?: TCellType): CsvCell => {
  if (value === undefined) return undefined;
  if (column.exportFormatter) return column.exportFormatter(value);
  return value instanceof Date ? value.toISOString() : value;
};

export const getTableExport = (name: symbol | string): TableExport => {
  const table = getTable<TRow>(name);
  const columns = (
    table?.exportColumns ?? Array.from(table?.columns.values() ?? [])
  ).filter((column) => !column.actions);
  return {
    headers: columns.map((column) => column.title),
    keys: columns.map((column) => column.key),
    rows: getRows<TRow>(name).map(([, row]) =>
      columns.map((column) => exportValue(column, row[column.key])),
    ),
  };
};

/** The table shown as a CSV file. */
export const tableToCsv = (name: symbol | string): string => {
  const { headers, rows } = getTableExport(name);
  return toCsv(headers, rows);
};

/** The table shown as objects (by column key), for a JSON file. */
export const tableToRecords = (
  name: symbol | string,
): Record<string, CsvCell>[] => {
  const { keys, rows } = getTableExport(name);
  return rows.map((row) =>
    Object.fromEntries(keys.map((key, i) => [key, row[i] ?? null])),
  );
};
