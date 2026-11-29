import { describe, expect, it } from "vitest";
import {
  QUERY_FILE_KIND,
  hasQuerySteps,
  queryFile,
  queryToRust,
} from "./queryExport";
import type { CopiedStep, QueryRow } from "../composables/types";

const ids = [[{ selectedOption: "signed", value: "1" }]];
const selectIds: CopiedStep[] = [
  { type: "select" },
  { type: "select.ids", args: ids },
];

const row = (steps: CopiedStep[]): QueryRow => ({
  id: `row-${Math.random()}`,
  steps: steps.map((s, i) => ({ id: `s${i}`, ...s })),
});

const rows = {
  exec: [row(selectIds), row([])],
  exec_mut: [row([])],
  context: [row(selectIds)],
};

describe("queryExport", () => {
  it("tells whether any tab has steps", () => {
    expect(hasQuerySteps(rows)).toBe(true);
    expect(
      hasQuerySteps({ exec: [row([])], exec_mut: [], context: [row([])] }),
    ).toBe(false);
  });

  it("writes the query chains of each tab", () => {
    const date = new Date("2026-11-29T10:00:00Z");
    expect(queryFile({ owner: "alice", db: "db1" }, rows, date)).toEqual({
      kind: QUERY_FILE_KIND,
      owner: "alice",
      db: "db1",
      exportedAt: "2026-11-29T10:00:00.000Z",
      rows: { exec: ["select().ids(1)"], context: ["select().ids(1)"] },
    });
  });

  it("writes a Rust function per tab and skips empty tabs", () => {
    const code = "QueryBuilder::select().ids(1).query()";
    const tab = (name: string) =>
      `/// The queries of the ${name} tab.\n` +
      `pub fn ${name}() -> Vec<QueryType> {\n    vec![\n        ${code}.into(),\n    ]\n}\n`;
    expect(queryToRust(rows)).toBe(
      `use agdb::QueryBuilder;\nuse agdb::QueryType;\n\n${tab("exec")}\n${tab("context")}`,
    );
  });
});
