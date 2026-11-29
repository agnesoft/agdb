import type { QueryResult } from "@agnesoft/agdb_api";
import { toCsv, type CsvCell } from "@agdb-studio/common/src/utils/export/csv";
import type { QueryResults } from "../composables/types";
import { dbValueToCell } from "./graphDataUtils";
import { resultsTableData } from "./resultsTableData";

/** The results as the table view shows them, as a CSV file. */
export const resultsToCsv = (
  results: QueryResult[],
  aliasOf?: (id: number) => string | undefined,
): string => {
  const table = resultsTableData(results, aliasOf);
  const fixed = [
    "id",
    ...(table.hasAliases ? ["alias"] : []),
    ...(table.showOrigin ? ["result"] : []),
    ...(table.hasEdges ? ["from", "to"] : []),
  ];
  // A value key named as a column before it (e.g. "id") gets its own name,
  // as spreadsheets and data tools would merge or rename repeated headers.
  const headers = [
    ...fixed,
    ...table.keys.map((key) => (fixed.includes(key) ? `${key} (value)` : key)),
  ];
  const rows = table.rows.map(({ element, alias, origin, values }) => {
    const edge = element.id < 0;
    const row: CsvCell[] = [element.id];
    if (table.hasAliases) row.push(alias);
    if (table.showOrigin) row.push(origin);
    if (table.hasEdges)
      row.push(edge ? element.from : null, edge ? element.to : null);
    for (const key of table.keys) {
      const value = values.get(key);
      row.push(value === undefined ? null : dbValueToCell(value));
    }
    return row;
  });
  return toCsv(headers, rows);
};

/**
 * The results of the last run as a JSON file: the main results as returned,
 * and the context and expanded elements shown with them, if any.
 */
export const resultsToJson = (
  results: QueryResult[],
  extra: Pick<QueryResults, "context" | "expanded"> = {},
) => ({
  results,
  ...(extra.context?.length ? { context: extra.context } : {}),
  ...(extra.expanded?.length ? { expanded: extra.expanded } : {}),
});
