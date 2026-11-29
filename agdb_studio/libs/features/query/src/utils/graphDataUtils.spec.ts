import { describe, expect, it, vi } from "vitest";
import type { DbElement, DbValue } from "@agnesoft/agdb_api";

vi.mock(import("@agnesoft/agdb_api"), async (importOriginal) => {
  const actual = await importOriginal();
  return {
    ...actual,
  };
});

import {
  convertElementsToGraphData,
  dbValueToCell,
  dbValueToString,
  dedupeResultElements,
  filterDanglingLinks,
  mergeGraphData,
} from "./graphDataUtils";

const strVal = (s: string): DbValue => ({ String: s });
const i64Val = (n: number): DbValue => ({ I64: n });
const u64Val = (n: number): DbValue => ({ U64: n });
const f64Val = (n: number): DbValue => ({ F64: n });
const vecStrVal = (arr: string[]): DbValue => ({
  VecString: arr,
});
const vecI64Val = (arr: number[]): DbValue => ({
  VecI64: arr,
});
const bytesVal = (arr: number[]): DbValue => ({
  Bytes: arr,
});

describe("dbValueToCell", () => {
  it("keeps numbers and text, writes lists as JSON and labels as empty", () => {
    expect(dbValueToCell({ I64: -5 })).toBe(-5);
    expect(dbValueToCell({ F64: 1.5 })).toBe(1.5);
    expect(dbValueToCell({ String: "a" })).toBe("a");
    expect(dbValueToCell({ Bytes: [1, 2] })).toBe("[1,2]");
    expect(dbValueToCell({ VecU64: [3] })).toBe("[3]");
    expect(
      dbValueToCell({ VecDbValue: [{ String: "a" }, { I64: 1 }, "None"] }),
    ).toBe('["a",1,null]');
    expect(dbValueToCell("None")).toBeNull();
  });
});

describe("dbValueToString", () => {
  it("converts a String value", () => {
    expect(dbValueToString(strVal("hello"))).toBe("hello");
  });

  it("converts an I64 value", () => {
    expect(dbValueToString(i64Val(42))).toBe("42");
  });

  it("converts a U64 value", () => {
    expect(dbValueToString(u64Val(100))).toBe("100");
  });

  it("converts an F64 value", () => {
    expect(dbValueToString(f64Val(3.14))).toBe("3.14");
  });

  it("converts a VecString value", () => {
    expect(dbValueToString(vecStrVal(["a", "b", "c"]))).toBe("a, b, c");
  });

  it("converts a VecI64 value", () => {
    expect(dbValueToString(vecI64Val([1, 2, 3]))).toBe("1, 2, 3");
  });

  it("converts a Bytes value", () => {
    expect(dbValueToString(bytesVal([1, 2, 3]))).toBe("1, 2, 3");
  });

  it("converts a boolean-like string", () => {
    expect(dbValueToString(strVal("true"))).toBe("true");
    expect(dbValueToString(strVal("false"))).toBe("false");
  });
});

describe("convertElementsToGraphData", () => {
  it("converts positive-id elements to nodes", () => {
    const elements: DbElement[] = [
      {
        id: 1,
        from: 0,
        to: 0,
        values: [{ key: strVal("name"), value: strVal("Alice") }],
      },
      {
        id: 2,
        from: 0,
        to: 0,
        values: [{ key: strVal("name"), value: strVal("Bob") }],
      },
    ];

    const result = convertElementsToGraphData(elements, "query");

    expect(result.nodes).toHaveLength(2);
    expect(result.links).toHaveLength(0);
    expect(result.nodes[0]).toEqual({
      id: 1,
      values: [{ key: "name", value: "Alice" }],
      rawValues: [{ key: strVal("name"), value: strVal("Alice") }],
      source: "query",
    });
    expect(result.nodes[1]).toEqual({
      id: 2,
      values: [{ key: "name", value: "Bob" }],
      rawValues: [{ key: strVal("name"), value: strVal("Bob") }],
      source: "query",
    });
  });

  it("converts negative-id elements to links", () => {
    const elements: DbElement[] = [
      {
        id: -10,
        from: 1,
        to: 2,
        values: [{ key: strVal("role"), value: strVal("owns") }],
      },
    ];

    const result = convertElementsToGraphData(elements, "context");

    expect(result.nodes).toHaveLength(0);
    expect(result.links).toHaveLength(1);
    expect(result.links[0]).toEqual({
      id: -10,
      values: [{ key: "role", value: "owns" }],
      rawValues: [{ key: strVal("role"), value: strVal("owns") }],
      source: 1,
      target: 2,
      elementSource: "context",
    });
  });

  it("skips elements with id === 0", () => {
    const elements: DbElement[] = [{ id: 0, from: 0, to: 0, values: [] }];

    const result = convertElementsToGraphData(elements, "query");

    expect(result.nodes).toHaveLength(0);
    expect(result.links).toHaveLength(0);
  });

  it("handles mixed nodes and edges", () => {
    const elements: DbElement[] = [
      { id: 5, from: 0, to: 0, values: [] },
      { id: -1, from: 5, to: 10, values: [] },
      { id: 10, from: 0, to: 0, values: [] },
    ];

    const result = convertElementsToGraphData(elements, "query");

    expect(result.nodes).toHaveLength(2);
    expect(result.links).toHaveLength(1);
    expect(result.nodes.map((n) => n.id)).toEqual([5, 10]);
    expect(result.links[0]?.source).toBe(5);
    expect(result.links[0]?.target).toBe(10);
  });

  it("returns empty data for empty input", () => {
    const result = convertElementsToGraphData([], "query");

    expect(result).toEqual({ nodes: [], links: [] });
  });
});

describe("mergeGraphData", () => {
  it("merges disjoint sets", () => {
    const query = {
      nodes: [{ id: 1, values: [], rawValues: [], source: "query" as const }],
      links: [
        {
          id: -1,
          values: [],
          source: 1,
          target: 2,
          rawValues: [],
          elementSource: "query" as const,
        },
      ],
    };
    const context = {
      nodes: [{ id: 2, values: [], rawValues: [], source: "context" as const }],
      links: [
        {
          id: -2,
          values: [],
          source: 2,
          target: 3,
          rawValues: [],
          elementSource: "context" as const,
        },
      ],
    };

    const result = mergeGraphData(query, context);

    expect(result.nodes).toHaveLength(2);
    expect(result.links).toHaveLength(2);
  });

  it("gives query elements priority over context on overlap", () => {
    const query = {
      nodes: [
        {
          id: 1,
          values: [{ key: "name", value: "from-query" }],
          rawValues: [],
          source: "query" as const,
        },
      ],
      links: [],
    };
    const context = {
      nodes: [
        {
          id: 1,
          values: [{ key: "name", value: "from-context" }],
          rawValues: [],
          source: "context" as const,
        },
      ],
      links: [],
    };

    const result = mergeGraphData(query, context);

    expect(result.nodes).toHaveLength(1);
    expect(result.nodes[0]?.source).toBe("query");
    expect(result.nodes[0]?.values[0]?.value).toBe("from-query");
  });

  it("gives query links priority over context on overlap", () => {
    const query = {
      nodes: [],
      links: [
        {
          id: -5,
          values: [{ key: "type", value: "query-edge" }],
          source: 1,
          target: 2,
          rawValues: [],
          elementSource: "query" as const,
        },
      ],
    };
    const context = {
      nodes: [],
      links: [
        {
          id: -5,
          values: [{ key: "type", value: "context-edge" }],
          source: 1,
          target: 2,
          rawValues: [],
          elementSource: "context" as const,
        },
      ],
    };

    const result = mergeGraphData(query, context);

    expect(result.links).toHaveLength(1);
    expect(result.links[0]?.elementSource).toBe("query");
  });

  it("returns empty data when both inputs are empty", () => {
    const result = mergeGraphData(
      { nodes: [], links: [] },
      { nodes: [], links: [] },
    );

    expect(result).toEqual({ nodes: [], links: [] });
  });
});

describe("filterDanglingLinks", () => {
  it("keeps links whose source and target exist in nodes", () => {
    const data = {
      nodes: [
        { id: 1, values: [], rawValues: [], source: "query" as const },
        { id: 2, values: [], rawValues: [], source: "query" as const },
      ],
      links: [
        {
          id: -1,
          values: [],
          source: 1,
          target: 2,
          rawValues: [],
          elementSource: "query" as const,
        },
      ],
    };

    const result = filterDanglingLinks(data);

    expect(result.links).toHaveLength(1);
    expect(result.nodes).toHaveLength(2);
  });

  it("drops links whose source node is missing", () => {
    const data = {
      nodes: [{ id: 2, values: [], rawValues: [], source: "query" as const }],
      links: [
        {
          id: -1,
          values: [],
          source: 1,
          target: 2,
          rawValues: [],
          elementSource: "query" as const,
        },
      ],
    };

    const result = filterDanglingLinks(data);

    expect(result.links).toHaveLength(0);
    expect(result.nodes).toHaveLength(1);
  });

  it("drops links whose target node is missing", () => {
    const data = {
      nodes: [{ id: 1, values: [], rawValues: [], source: "query" as const }],
      links: [
        {
          id: -1,
          values: [],
          source: 1,
          target: 2,
          rawValues: [],
          elementSource: "query" as const,
        },
      ],
    };

    const result = filterDanglingLinks(data);

    expect(result.links).toHaveLength(0);
  });

  it("returns empty data for empty input", () => {
    const result = filterDanglingLinks({ nodes: [], links: [] });

    expect(result).toEqual({ nodes: [], links: [] });
  });

  it("keeps valid links and drops dangling in mixed set", () => {
    const data = {
      nodes: [
        { id: 1, values: [], rawValues: [], source: "query" as const },
        { id: 2, values: [], rawValues: [], source: "query" as const },
      ],
      links: [
        {
          id: -1,
          values: [],
          source: 1,
          target: 2,
          rawValues: [],
          elementSource: "query" as const,
        },
        {
          id: -2,
          values: [],
          source: 1,
          target: 99,
          rawValues: [],
          elementSource: "query" as const,
        },
      ],
    };

    const result = filterDanglingLinks(data);

    expect(result.links).toHaveLength(1);
    expect(result.links[0]?.id).toBe(-1);
  });
});

describe("dedupeResultElements", () => {
  const el = (id: number, values: [string, number][]) => ({
    id,
    from: id < 0 ? 1 : 0,
    to: id < 0 ? 2 : 0,
    values: values.map(([k, v]) => ({ key: strVal(k), value: i64Val(v) })),
  });

  it("keeps one element per id, merging values and recording the results", () => {
    const deduped = dedupeResultElements([
      { result: 2, elements: [el(1, [["a", 1]]), el(-3, [])] },
      { result: 1, elements: [el(2, [])] },
      {
        result: 2,
        elements: [
          el(1, [
            ["a", 2],
            ["b", 3],
          ]),
          el(1, []),
        ],
      },
    ]);
    expect(deduped.map((d) => d.element.id)).toEqual([1, -3, 2]);
    expect(deduped[0]?.resultIndexes).toEqual([0, 2]);
    expect(deduped[0]?.element.values).toEqual([
      { key: strVal("a"), value: i64Val(2) },
      { key: strVal("b"), value: i64Val(3) },
    ]);
    expect(deduped[1]?.resultIndexes).toEqual([0]);
  });

  it("never merges id 0, which is not an element", () => {
    const deduped = dedupeResultElements([
      { result: 1, elements: [el(0, [["count", 1]])] },
      { result: 1, elements: [el(0, [["count", 2]])] },
    ]);
    expect(deduped).toHaveLength(2);
    expect(deduped.map((d) => d.resultIndexes)).toEqual([[0], [1]]);
  });

  it("passes result indexes on to the graph elements", () => {
    const data = convertElementsToGraphData(
      [el(1, []), el(-2, [])],
      "query",
      new Map([
        [1, [0, 1]],
        [-2, [1]],
      ]),
    );
    expect(data.nodes[0]?.resultIndexes).toEqual([0, 1]);
    expect(data.links[0]?.resultIndexes).toEqual([1]);
  });
});
