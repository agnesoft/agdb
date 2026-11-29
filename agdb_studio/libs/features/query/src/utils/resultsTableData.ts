import type { DbElement, DbValue, QueryResult } from "@agnesoft/agdb_api";
import { dbValueToString, dedupeResultElements } from "./graphDataUtils";

export type ResultsTableRow = {
  /** Unique per row: id 0 rows (not elements) can repeat. */
  key: number | string;
  element: DbElement;
  alias: string;
  /** The queries of the batch that returned it, e.g. `#0, #2`. */
  origin: string;
  /** Its values by key (as shown). */
  values: Map<string, DbValue>;
};

/** The results as a table: one row per element and a column per key. */
export type ResultsTableData = {
  rows: ResultsTableRow[];
  /** Union of all keys in order of first appearance. */
  keys: string[];
  hasAliases: boolean;
  /** Which queries returned a row matters only for batches. */
  showOrigin: boolean;
  hasEdges: boolean;
};

export const resultsTableData = (
  results: QueryResult[],
  aliasOf?: (id: number) => string | undefined,
): ResultsTableData => {
  // An element several queries returned is one row; the JSON view keeps them all.
  const deduped = dedupeResultElements(results);
  const seen = new Set<string>();
  let hasAliases = false;
  const rows = deduped.map(({ element, resultIndexes }, index) => {
    const alias = aliasOf?.(element.id);
    if (alias !== undefined) hasAliases = true;
    const values = new Map<string, DbValue>();
    for (const kv of element.values) {
      const key = dbValueToString(kv.key);
      seen.add(key);
      values.set(key, kv.value);
    }
    return {
      key: element.id === 0 ? `0:${index}` : element.id,
      element,
      alias: alias ?? "",
      origin: resultIndexes.map((i) => `#${i}`).join(", "),
      values,
    };
  });
  return {
    rows,
    keys: [...seen],
    hasAliases,
    showOrigin: results.length > 1,
    hasEdges: rows.some((row) => row.element.id < 0),
  };
};
