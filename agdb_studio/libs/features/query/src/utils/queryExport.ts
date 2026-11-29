import { TABS, type QueryRow, type TAB } from "../composables/types";
import { rowsToUrlParams } from "./queryUrl";
import { formatRows } from "./queryRowClipboard";

/** Marks a query file exported from Studio. */
export const QUERY_FILE_KIND = "agdb-studio-query";

/** The rows with steps of each tab. */
const filledRows = (rows: Record<TAB, QueryRow[]>, tab: TAB) =>
  rows[tab].filter((row) => row.steps.length);

export const hasQuerySteps = (rows: Record<TAB, QueryRow[]>): boolean =>
  TABS.some((tab) => filledRows(rows, tab).length > 0);

/**
 * The query as a JSON file: each tab's rows as query chains, as in query
 * links and dashboard widgets (e.g. `select().ids(1)`).
 */
export const queryFile = (
  target: { owner: string; db: string },
  rows: Record<TAB, QueryRow[]>,
  date: Date = new Date(),
) => ({
  kind: QUERY_FILE_KIND,
  owner: target.owner,
  db: target.db,
  exportedAt: date.toISOString(),
  rows: rowsToUrlParams(rows),
});

const RUST_HEADER = "use agdb::QueryBuilder;\nuse agdb::QueryType;\n";

/**
 * The query as a Rust file: a function per tab with its rows, one query per
 * row (e.g. `pub fn exec() -> Vec<QueryType>`).
 */
export const queryToRust = (rows: Record<TAB, QueryRow[]>): string => {
  const functions = TABS.flatMap((tab) => {
    const queries = filledRows(rows, tab).map(
      (row) => `        ${formatRows([row.steps])}.into(),\n`,
    );
    if (!queries.length) return [];
    return [
      `/// The queries of the ${tab} tab.\n` +
        `pub fn ${tab}() -> Vec<QueryType> {\n    vec![\n${queries.join("")}    ]\n}\n`,
    ];
  });
  return [RUST_HEADER, ...functions].join("\n");
};
