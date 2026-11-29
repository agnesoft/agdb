import { describe, expect, it } from "vitest";
import { resultsToCsv, resultsToJson } from "./resultsExport";

const BOM = "\uFEFF";

describe("resultsExport", () => {
  it("writes the table view as CSV, with raw numbers and JSON lists", () => {
    const csv = resultsToCsv(
      [
        {
          result: 2,
          elements: [
            {
              id: 1,
              from: 0,
              to: 0,
              values: [
                { key: { String: "name" }, value: { String: "a, b" } },
                { key: { String: "tags" }, value: { VecString: ["x", "y"] } },
                { key: { String: "label" }, value: "None" },
              ],
            },
            {
              id: -2,
              from: 1,
              to: 3,
              values: [{ key: { String: "w" }, value: { F64: 1.5 } }],
            },
          ],
        },
        { result: 0, elements: [] },
      ],
      (id) => (id === 1 ? "start" : undefined),
    );
    expect(csv).toBe(
      BOM +
        "id,alias,result,from,to,name,tags,label,w\r\n" +
        '1,start,#0,,,"a, b","[""x"",""y""]",,\r\n' +
        "-2,,#0,1,3,,,,1.5\r\n",
    );
  });

  it("renames value keys named as a column before them", () => {
    const csv = resultsToCsv([
      {
        result: 1,
        elements: [
          {
            id: 1,
            from: 0,
            to: 0,
            values: [{ key: { String: "id" }, value: { String: "x" } }],
          },
        ],
      },
    ]);
    expect(csv).toBe(BOM + "id,id (value)\r\n1,x\r\n");
  });

  it("writes only the id for elements without values", () => {
    expect(
      resultsToCsv([
        { result: 1, elements: [{ id: 4, from: 0, to: 0, values: [] }] },
      ]),
    ).toBe(`${BOM}id\r\n4\r\n`);
  });

  it("keeps the context and expanded elements shown with the results", () => {
    const results = [{ result: 0, elements: [] }];
    const context = [{ result: 1, elements: [] }];
    expect(resultsToJson(results)).toEqual({ results });
    expect(resultsToJson(results, { context, expanded: [] })).toEqual({
      results,
      context,
    });
    expect(resultsToJson(results, { expanded: context })).toEqual({
      results,
      expanded: context,
    });
  });
});
