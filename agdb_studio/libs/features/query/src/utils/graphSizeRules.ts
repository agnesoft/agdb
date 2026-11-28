import type { GraphElement } from "../composables/types";
import {
  formatScaleEnd,
  isLink,
  numericValue,
  valueOf,
} from "./graphColorRules";
import { linkEndpointId } from "./graphStyle";

/** How values spread over the sizes: evenly, or compressing the big ones. */
export type SizeScale = "linear" | "log";
export const SIZE_SCALES: readonly SizeScale[] = ["linear", "log"];

/** Which edges of a node count as its connections. */
export type DegreeDirection = "all" | "in" | "out";
export const DEGREE_DIRECTIONS: readonly DegreeDirection[] = [
  "all",
  "in",
  "out",
];

/** Sizes elements by a numeric value under `key`, low to high. */
export type PropertySizeRule = {
  kind: "property";
  key: string;
  /** Linear when not set. */
  scale?: SizeScale;
};

/** Sizes nodes by how many of the shown edges they have. */
export type DegreeSizeRule = { kind: "degree"; direction: DegreeDirection };

export type NodeSizeRule = PropertySizeRule | DegreeSizeRule;
export type EdgeSizeRule = PropertySizeRule;

/** Sizing of a query's graph: one rule for nodes and one for edges; kept with the query. */
export type SizeConfig = { nodes?: NodeSizeRule; edges?: EdgeSizeRule };

export type SizeTarget = keyof SizeConfig;

export const hasSizing = (config: SizeConfig | undefined): boolean =>
  !!config && (!!config.nodes || !!config.edges);

/** A copy sharing nothing with `config`; works on reactive proxies too. */
export const copySizeConfig = (config: SizeConfig): SizeConfig => ({
  ...(config.nodes ? { nodes: { ...config.nodes } } : {}),
  ...(config.edges ? { edges: { ...config.edges } } : {}),
});

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const readPropertyRule = (
  value: Record<string, unknown>,
): PropertySizeRule | undefined => {
  if (value.kind !== "property") return undefined;
  if (typeof value.key !== "string" || value.key === "") return undefined;
  // An unknown scale falls back to linear rather than losing the rule.
  return value.scale === "log"
    ? { kind: "property", key: value.key, scale: "log" }
    : { kind: "property", key: value.key };
};

const readNodeRule = (value: unknown): NodeSizeRule | undefined => {
  if (!isRecord(value)) return undefined;
  if (value.kind === "degree") {
    const direction = DEGREE_DIRECTIONS.find((d) => d === value.direction);
    return direction ? { kind: "degree", direction } : undefined;
  }
  return readPropertyRule(value);
};

/** Reads a stored sizing, keeping only well-formed rules; nothing sized gives `undefined`. */
export const readSizeConfig = (value: unknown): SizeConfig | undefined => {
  if (!isRecord(value)) return undefined;
  const nodes = readNodeRule(value.nodes);
  const edges = isRecord(value.edges)
    ? readPropertyRule(value.edges)
    : undefined;
  const config: SizeConfig = {
    ...(nodes ? { nodes } : {}),
    ...(edges ? { edges } : {}),
  };
  return hasSizing(config) ? config : undefined;
};

/** What a size rule sizes by, as shown in the panel and the legend. */
export const sizeRuleLabel = (rule: NodeSizeRule): string => {
  if (rule.kind === "property") {
    return rule.scale === "log" ? `${rule.key} (log)` : rule.key;
  }
  return rule.direction === "all"
    ? "connections"
    : `${rule.direction === "in" ? "incoming" : "outgoing"} connections`;
};

/** One line of the size legend: what the smallest and biggest stand for. */
export type SizeLegendEntry = {
  target: SizeTarget;
  label: string;
  start: string;
  end: string;
};

export type SizeResolver = {
  /** The size of an element, 0 smallest to 1 biggest, or undefined for the default. */
  sizeOf: (element: GraphElement) => number | undefined;
  legend: SizeLegendEntry[];
};

type Scale = {
  /** A value of each sized element, by element id. */
  values: Map<number, number>;
  min: number;
  max: number;
  log: boolean;
};

/** The values of `elements` under a property, those that read as numbers. */
const propertyValues = (
  rule: PropertySizeRule,
  elements: readonly GraphElement[],
): Map<number, number> => {
  const values = new Map<number, number>();
  for (const element of elements) {
    const value = valueOf(element, rule.key);
    const number = value === undefined ? undefined : numericValue(value);
    if (number !== undefined) values.set(element.id, number);
  }
  return values;
};

/** How many of the shown edges each node has; self-loops count once. */
const degrees = (
  direction: DegreeDirection,
  nodes: readonly GraphElement[],
  elements: readonly GraphElement[],
): Map<number, number> => {
  const counts = new Map<number, number>(nodes.map((node) => [node.id, 0]));
  const add = (id: number) => {
    const count = counts.get(id);
    if (count !== undefined) counts.set(id, count + 1);
  };
  for (const link of elements.filter(isLink)) {
    const source = linkEndpointId(link.source);
    const target = linkEndpointId(link.target);
    if (direction === "out") add(source);
    else if (direction === "in") add(target);
    else {
      add(source);
      if (target !== source) add(target);
    }
  }
  return counts;
};

const toScale = (
  values: Map<number, number>,
  log: boolean,
): Scale | undefined => {
  let min: number | undefined;
  let max: number | undefined;
  // A loop, not Math.min(...), which overflows the stack on big results.
  for (const value of values.values()) {
    if (min === undefined || value < min) min = value;
    if (max === undefined || value > max) max = value;
  }
  return min === undefined || max === undefined
    ? undefined
    : { values, min, max, log };
};

/**
 * Where `value` falls on the scale, 0 to 1. When all are equal there is
 * nothing to compare, so all keep the smallest (the default) size.
 */
const position = (scale: Scale, value: number): number => {
  const span = scale.max - scale.min;
  if (!span) return 0;
  // log1p from the lowest value works for any range, negatives included.
  return scale.log
    ? Math.log1p(value - scale.min) / Math.log1p(span)
    : (value - scale.min) / span;
};

/**
 * Builds the sizing of the shown elements. A property rule spreads a numeric
 * value from its lowest to its highest shown value (elements without one keep
 * the default size); a degree rule does the same with the number of shown
 * edges of each node, so it describes the result, not the whole database.
 */
export const buildSizeResolver = (
  config: SizeConfig | undefined,
  elements: readonly GraphElement[],
): SizeResolver => {
  if (!config || !hasSizing(config)) {
    return { sizeOf: () => undefined, legend: [] };
  }
  const nodes = elements.filter((element) => !isLink(element));
  const links = elements.filter(isLink);
  const legend: SizeLegendEntry[] = [];

  const scaleOf = (
    target: SizeTarget,
    rule: NodeSizeRule | undefined,
  ): Scale | undefined => {
    if (!rule) return undefined;
    const scale =
      rule.kind === "degree"
        ? toScale(degrees(rule.direction, nodes, elements), false)
        : toScale(
            propertyValues(rule, target === "nodes" ? nodes : links),
            rule.scale === "log",
          );
    if (scale) {
      legend.push({
        target,
        label: sizeRuleLabel(rule),
        start: formatScaleEnd(scale.min),
        end: formatScaleEnd(scale.max),
      });
    }
    return scale;
  };
  const nodeScale = scaleOf("nodes", config.nodes);
  const edgeScale = scaleOf("edges", config.edges);

  return {
    sizeOf: (element) => {
      const scale = isLink(element) ? edgeScale : nodeScale;
      const value = scale?.values.get(element.id);
      return scale && value !== undefined ? position(scale, value) : undefined;
    },
    legend,
  };
};
