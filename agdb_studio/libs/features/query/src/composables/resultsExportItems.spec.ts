import { beforeEach, describe, expect, it, vi } from "vitest";
import type { QueryResult } from "@agnesoft/agdb_api";
import {
  useResultsExportItems,
  type ResultsExportSource,
} from "./resultsExportItems";

const { downloadFile, downloadJson, printElement, params } = vi.hoisted(() => ({
  downloadFile: vi.fn(),
  downloadJson: vi.fn(),
  printElement: vi.fn(),
  params: { value: {} as Record<string, unknown> },
}));
vi.mock("@agdb-studio/common/src/utils/export/download", async (original) => ({
  ...(await original<object>()),
  downloadFile,
  downloadJson,
}));
vi.mock("@agdb-studio/common/src/composables/print/print", () => ({
  printElement,
}));
vi.mock("./dbExec", () => ({
  useMinimalRoute: () => ({
    get params() {
      return params.value;
    },
  }),
}));

const results: QueryResult[] = [
  {
    result: 1,
    elements: [
      {
        id: 1,
        from: 0,
        to: 0,
        values: [{ key: { String: "name" }, value: { String: "Ann" } }],
      },
    ],
  },
];

const source = (
  overrides: Partial<ResultsExportSource> = {},
): ResultsExportSource => ({
  results: () => results,
  extra: () => undefined,
  aliasOf: () => undefined,
  ran: () => true,
  chart: () => false,
  chartTable: () => ({ headers: ["team", "count"], rows: [["red", 2]] }),
  printTarget: () => undefined,
  ...overrides,
});

const item = <T extends { key: string }>(items: T[], key: string) =>
  items.find((entry) => entry.key === key);

describe("useResultsExportItems", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    params.value = { owner: "ann", db: "mydb" };
  });

  it("offers only the print before a run", () => {
    const items = useResultsExportItems(source({ ran: () => false })).value;
    expect(items.map(({ key, disabled }) => [key, !!disabled])).toEqual([
      ["csv", true],
      ["json", true],
      ["print", false],
    ]);
  });

  it("offers the chart data in the chart view only", () => {
    const items = useResultsExportItems(source({ chart: () => true })).value;
    expect(items.map(({ key }) => key)).toEqual([
      "csv",
      "chart-csv",
      "json",
      "print",
    ]);
    item(items, "chart-csv")!.run();
    expect(downloadFile).toHaveBeenCalledWith(
      expect.stringMatching(/^ann-mydb-chart-.*\.csv$/),
      "\uFEFFteam,count\r\nred,2\r\n",
      expect.stringContaining("text/csv"),
    );
  });

  it("names the files after the database", () => {
    const items = useResultsExportItems(source()).value;
    item(items, "csv")!.run();
    expect(downloadFile.mock.calls[0]![0]).toMatch(
      /^ann-mydb-results-.*\.csv$/,
    );
    item(items, "json")!.run();
    expect(downloadJson).toHaveBeenCalledWith(
      expect.stringMatching(/^ann-mydb-results-.*\.json$/),
      { results },
    );
    // Without a database (e.g. outside a route) the name has the rest.
    params.value = {};
    useResultsExportItems(source()).value[0]!.run();
    expect(downloadFile.mock.calls[1]![0]).toMatch(/^results-.*\.csv$/);
  });

  it("prints the target", () => {
    const target = document.createElement("section");
    const items = useResultsExportItems(
      source({ printTarget: () => target }),
    ).value;
    item(items, "print")!.run();
    expect(printElement).toHaveBeenCalledWith(target);
  });
});
