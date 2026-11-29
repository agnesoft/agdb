import { describe, expect, it } from "vitest";
import { resultsTableData } from "./resultsTableData";

const name = (value: string) => ({
  key: { String: "name" },
  value: { String: value },
});

describe("resultsTableData", () => {
  it("has a row per element and a column per key, in first-seen order", () => {
    const data = resultsTableData([
      {
        result: 2,
        elements: [
          { id: 1, from: 0, to: 0, values: [name("a")] },
          {
            id: -2,
            from: 1,
            to: 1,
            values: [{ key: { String: "w" }, value: { I64: 3 } }],
          },
        ],
      },
    ]);
    expect(data.keys).toEqual(["name", "w"]);
    expect(data.rows.map((row) => row.key)).toEqual([1, -2]);
    expect(data.rows[1]!.values.get("w")).toEqual({ I64: 3 });
    expect(data).toMatchObject({
      hasAliases: false,
      showOrigin: false,
      hasEdges: true,
    });
  });

  it("merges elements of a batch, with the queries that returned them", () => {
    const element = { id: 1, from: 0, to: 0, values: [name("a")] };
    const data = resultsTableData(
      [
        { result: 1, elements: [element] },
        { result: 1, elements: [element, { ...element, id: 0 }] },
      ],
      (id) => (id === 1 ? "one" : undefined),
    );
    expect(data.rows.map((row) => [row.key, row.alias, row.origin])).toEqual([
      [1, "one", "#0, #1"],
      ["0:1", "", "#1"],
    ]);
    expect(data).toMatchObject({
      hasAliases: true,
      showOrigin: true,
      hasEdges: false,
    });
  });
});
