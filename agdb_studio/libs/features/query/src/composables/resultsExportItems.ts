import { computed, type ComputedRef } from "vue";
import type { QueryResult } from "@agnesoft/agdb_api";
import {
  LuFileJson,
  LuFileSpreadsheet,
  LuPrinter,
} from "@kalimahapps/vue-icons";
import { printElement } from "@agdb-studio/common/src/composables/print/print";
import { toCsv, type CsvCell } from "@agdb-studio/common/src/utils/export/csv";
import {
  CSV_MIME,
  downloadFile,
  downloadJson,
} from "@agdb-studio/common/src/utils/export/download";
import { exportFileName } from "@agdb-studio/common/src/utils/export/fileName";
import type { ExportItem } from "@agdb-studio/common/src/utils/export/types";
import { useMinimalRoute } from "./dbExec";
import type { QueryResults } from "./types";
import { resultsToCsv, resultsToJson } from "../utils/resultsExport";

export type ResultsExportSource = {
  /** The results shown (of the last run tab). */
  results: () => QueryResult[];
  /** The context and expanded results that go with them. */
  extra: () => Pick<QueryResults, "context" | "expanded"> | undefined;
  aliasOf: Parameters<typeof resultsToCsv>[1];
  /** The query has run: there is something to download. */
  ran: () => boolean;
  /** The chart view is shown. */
  chart: () => boolean;
  /** The values the chart shows. */
  chartTable: () => { headers: string[]; rows: CsvCell[][] } | undefined;
  /** The element printed. */
  printTarget: () => HTMLElement | null | undefined;
};

/** The export menu items of query results. */
export const useResultsExportItems = (
  source: ResultsExportSource,
): ComputedRef<ExportItem[]> => {
  const route = useMinimalRoute();

  /** File names start with the database, e.g. `alice-mydb-results-…`. */
  const fileName = (name: string, extension: string) => {
    const { owner, db } = route.params;
    const parts = [owner, db, name].filter(
      (part): part is string => typeof part === "string",
    );
    return exportFileName(parts, extension);
  };

  return computed(() => {
    const disabled = !source.ran();
    const items: ExportItem[] = [
      {
        key: "csv",
        label: "Table (CSV)",
        title: "The elements and their values, as in the table view",
        icon: LuFileSpreadsheet,
        disabled,
        run: () =>
          downloadFile(
            fileName("results", "csv"),
            resultsToCsv(source.results(), source.aliasOf),
            CSV_MIME,
          ),
      },
    ];
    if (source.chart()) {
      items.push({
        key: "chart-csv",
        label: "Chart data (CSV)",
        icon: LuFileSpreadsheet,
        disabled,
        run: () => {
          const table = source.chartTable();
          /* v8 ignore next -- @preserve: the chart view is shown */
          if (!table) return;
          downloadFile(
            fileName("chart", "csv"),
            toCsv(table.headers, table.rows),
            CSV_MIME,
          );
        },
      });
    }
    items.push(
      {
        key: "json",
        label: "JSON",
        title: "The results as returned by the database",
        icon: LuFileJson,
        disabled,
        run: () =>
          downloadJson(
            fileName("results", "json"),
            resultsToJson(source.results(), source.extra()),
          ),
      },
      {
        key: "print",
        label: "Print…",
        icon: LuPrinter,
        run: () => void printElement(source.printTarget()),
      },
    );
    return items;
  });
};
