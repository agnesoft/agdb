import { describe, expect, it } from "vitest";
import type { GraphElement } from "../composables/types";
import {
  buildSizeResolver,
  copySizeConfig,
  hasSizing,
  readSizeConfig,
  sizeRuleLabel,
  type SizeConfig,
} from "./graphSizeRules";

const node = (
  id: number,
  values: Record<string, string> = {},
): GraphElement => ({
  id,
  values: Object.entries(values).map(([key, value]) => ({ key, value })),
  rawValues: [],
  source: "query",
});

const link = (
  id: number,
  source: number | { id: number },
  target: number | { id: number },
  values: Record<string, string> = {},
): GraphElement =>
  ({
    id,
    values: Object.entries(values).map(([key, value]) => ({ key, value })),
    rawValues: [],
    source,
    target,
    elementSource: "query",
  }) as GraphElement;

describe("graphSizeRules", () => {
  describe("config helpers", () => {
    it("tells whether anything is sized", () => {
      expect(hasSizing(undefined)).toBe(false);
      expect(hasSizing({})).toBe(false);
      expect(hasSizing({ edges: { kind: "property", key: "w" } })).toBe(true);
    });

    it("copies without sharing rules", () => {
      const config: SizeConfig = {
        nodes: { kind: "degree", direction: "all" },
        edges: { kind: "property", key: "w" },
      };
      const copy = copySizeConfig(config);
      expect(copy).toEqual(config);
      expect(copy.nodes).not.toBe(config.nodes);
      expect(copy.edges).not.toBe(config.edges);
      expect(copySizeConfig({})).toEqual({});
    });

    it("labels rules", () => {
      expect(sizeRuleLabel({ kind: "property", key: "price" })).toBe("price");
      expect(
        sizeRuleLabel({ kind: "property", key: "price", scale: "log" }),
      ).toBe("price (log)");
      expect(sizeRuleLabel({ kind: "degree", direction: "all" })).toBe(
        "connections",
      );
      expect(sizeRuleLabel({ kind: "degree", direction: "in" })).toBe(
        "incoming connections",
      );
      expect(sizeRuleLabel({ kind: "degree", direction: "out" })).toBe(
        "outgoing connections",
      );
    });
  });

  describe("readSizeConfig", () => {
    it("reads well-formed rules", () => {
      const config: SizeConfig = {
        nodes: { kind: "degree", direction: "out" },
        edges: { kind: "property", key: "w", scale: "log" },
      };
      expect(readSizeConfig(JSON.parse(JSON.stringify(config)))).toEqual(
        config,
      );
      expect(
        readSizeConfig({ nodes: { kind: "property", key: "p", scale: "x" } }),
      ).toEqual({ nodes: { kind: "property", key: "p" } });
    });

    it("drops what is malformed", () => {
      expect(readSizeConfig(undefined)).toBeUndefined();
      expect(readSizeConfig([])).toBeUndefined();
      expect(readSizeConfig({})).toBeUndefined();
      expect(
        readSizeConfig({
          nodes: { kind: "degree", direction: "sideways" },
          edges: { kind: "degree", direction: "all" },
        }),
      ).toBeUndefined();
      expect(
        readSizeConfig({
          nodes: { kind: "property", key: "" },
          edges: { kind: "property", key: 3 },
        }),
      ).toBeUndefined();
      expect(readSizeConfig({ nodes: "big", edges: [] })).toBeUndefined();
      expect(
        readSizeConfig({
          nodes: { kind: "other" },
          edges: { kind: "property", key: "w" },
        }),
      ).toEqual({ edges: { kind: "property", key: "w" } });
    });
  });

  describe("buildSizeResolver", () => {
    it("sizes nothing without rules", () => {
      const resolver = buildSizeResolver(undefined, [node(1)]);
      expect(resolver.sizeOf(node(1))).toBeUndefined();
      expect(resolver.legend).toEqual([]);
      expect(buildSizeResolver({}, [node(1)]).legend).toEqual([]);
    });

    it("spreads a node property from its lowest to its highest value", () => {
      const elements = [
        node(1, { price: "10" }),
        node(2, { price: "20" }),
        node(3, { price: "30" }),
        node(4, { price: "n/a" }),
        node(5),
        // Edges are not sized by a node rule.
        link(-6, 1, 2, { price: "100" }),
      ];
      const resolver = buildSizeResolver(
        { nodes: { kind: "property", key: "price" } },
        elements,
      );
      expect(resolver.sizeOf(elements[0]!)).toBe(0);
      expect(resolver.sizeOf(elements[1]!)).toBe(0.5);
      expect(resolver.sizeOf(elements[2]!)).toBe(1);
      expect(resolver.sizeOf(elements[3]!)).toBeUndefined();
      expect(resolver.sizeOf(elements[4]!)).toBeUndefined();
      expect(resolver.sizeOf(elements[5]!)).toBeUndefined();
      expect(resolver.legend).toEqual([
        { target: "nodes", label: "price", start: "10", end: "30" },
      ]);
    });

    it("compresses big values on the log scale, negatives included", () => {
      const elements = [
        node(1, { v: "-5" }),
        node(2, { v: "4" }),
        node(3, { v: "994" }),
      ];
      const resolver = buildSizeResolver(
        { nodes: { kind: "property", key: "v", scale: "log" } },
        elements,
      );
      expect(resolver.sizeOf(elements[0]!)).toBe(0);
      expect(resolver.sizeOf(elements[1]!)).toBeCloseTo(
        Math.log1p(9) / Math.log1p(999),
      );
      expect(resolver.sizeOf(elements[2]!)).toBeCloseTo(1);
      expect(resolver.legend[0]?.label).toBe("v (log)");
    });

    it("keeps equal values at the default size", () => {
      const elements = [node(1, { v: "3" }), node(2, { v: "3" })];
      const resolver = buildSizeResolver(
        { nodes: { kind: "property", key: "v" } },
        elements,
      );
      expect(resolver.sizeOf(elements[0]!)).toBe(0);
    });

    it("leaves out a rule no shown element has a number for", () => {
      const resolver = buildSizeResolver(
        { nodes: { kind: "property", key: "missing" } },
        [node(1, { v: "1" })],
      );
      expect(resolver.sizeOf(node(1))).toBeUndefined();
      expect(resolver.legend).toEqual([]);
    });

    it("sizes edges by their own property", () => {
      const elements = [
        node(1),
        node(2),
        link(-3, 1, 2, { w: "1" }),
        link(-4, 2, 1, { w: "3" }),
      ];
      const resolver = buildSizeResolver(
        { edges: { kind: "property", key: "w" } },
        elements,
      );
      expect(resolver.sizeOf(elements[2]!)).toBe(0);
      expect(resolver.sizeOf(elements[3]!)).toBe(1);
      expect(resolver.sizeOf(elements[0]!)).toBeUndefined();
      expect(resolver.legend).toEqual([
        { target: "edges", label: "w", start: "1", end: "3" },
      ]);
    });

    describe("by connections", () => {
      // 1 → 2, 1 → 3, 3 → 1, a loop on 2, and 4 alone. Endpoints as ids
      // and as node objects, as the graph library leaves them.
      const elements = [
        node(1),
        node(2),
        node(3),
        node(4),
        link(-5, 1, 2),
        link(-6, { id: 1 }, { id: 3 }),
        link(-7, 3, 1),
        link(-8, 2, 2),
      ];
      const sizes = (direction: "all" | "in" | "out") => {
        const resolver = buildSizeResolver(
          { nodes: { kind: "degree", direction } },
          elements,
        );
        return {
          sizes: elements.slice(0, 4).map((e) => resolver.sizeOf(e)),
          legend: resolver.legend,
        };
      };

      it("counts all edges, a loop once, nodes without edges smallest", () => {
        // Degrees 3, 2, 2, 0.
        const { sizes: all, legend } = sizes("all");
        expect(all).toEqual([1, 2 / 3, 2 / 3, 0]);
        expect(legend).toEqual([
          { target: "nodes", label: "connections", start: "0", end: "3" },
        ]);
        // Edges are not sized by a node rule.
        const resolver = buildSizeResolver(
          { nodes: { kind: "degree", direction: "all" } },
          elements,
        );
        expect(resolver.sizeOf(elements[4]!)).toBeUndefined();
      });

      it("counts only the endpoints that are shown", () => {
        const resolver = buildSizeResolver(
          { nodes: { kind: "degree", direction: "all" } },
          [node(1), node(2), link(-3, 1, 9), link(-4, 1, 2)],
        );
        // Node 1 has both edges, node 2 one; node 9 isn't shown.
        expect(resolver.sizeOf(node(1))).toBe(1);
        expect(resolver.sizeOf(node(2))).toBe(0);
        expect(resolver.sizeOf(node(9))).toBeUndefined();
      });

      it("counts incoming or outgoing edges", () => {
        // In: 1, 2, 1, 0. Out: 2, 1, 1, 0.
        expect(sizes("in").sizes).toEqual([0.5, 1, 0.5, 0]);
        expect(sizes("out").sizes).toEqual([1, 0.5, 0.5, 0]);
      });
    });
  });
});
