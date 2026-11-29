import { describe, expect, it, vi } from "vitest";
import { addTable } from "./tableConfig";
import { setTableData } from "./tableData";
import { getTableExport, tableToCsv, tableToRecords } from "./tableExport";
import { addFilter } from "./tableFilter";
import type { Column, TRow } from "./types";

const columns: Column<TRow>[] = [
  { key: "name", title: "Name" },
  { key: "size", title: "Size", valueFormatter: () => "shown" },
  {
    key: "backup",
    title: "Backup",
    exportFormatter: (value) => (value ? `t${String(value)}` : ""),
  },
  { key: "created", title: "Created" },
  { key: "actions", title: "Actions", actions: [] },
];

const rows = [
  { name: "a", size: 1, backup: 5, created: new Date(Date.UTC(2026, 0, 2)) },
  { name: "b", size: 2, backup: 0 } as TRow,
];

describe("tableExport", () => {
  addTable({ name: "export", columns, fetchData: vi.fn() });
  setTableData("export", rows);

  it("exports the columns with data and the raw or export values", () => {
    expect(getTableExport("export")).toEqual({
      headers: ["Name", "Size", "Backup", "Created"],
      keys: ["name", "size", "backup", "created"],
      rows: [
        ["a", 1, "t5", "2026-01-02T00:00:00.000Z"],
        ["b", 2, "", undefined],
      ],
    });
  });

  it("writes CSV and records", () => {
    expect(tableToCsv("export")).toBe(
      "\uFEFFName,Size,Backup,Created\r\na,1,t5,2026-01-02T00:00:00.000Z\r\nb,2,,\r\n",
    );
    expect(tableToRecords("export")[1]).toEqual({
      name: "b",
      size: 2,
      backup: "",
      created: null,
    });
  });

  it("uses the export columns and the rows shown", () => {
    addTable({
      name: "filtered",
      columns,
      fetchData: vi.fn(),
      exportColumns: [{ key: "name", title: "Who" }],
    });
    setTableData("filtered", rows);
    addFilter("filtered", "name", "b");
    expect(getTableExport("filtered")).toEqual({
      headers: ["Who"],
      keys: ["name"],
      rows: [["b"]],
    });
  });

  it("exports nothing for an unknown table", () => {
    expect(getTableExport("unknown")).toEqual({
      headers: [],
      keys: [],
      rows: [],
    });
  });
});
