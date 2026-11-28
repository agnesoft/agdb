// Temporary harness for a visual check; removed afterwards.
import "./assets/main.css";
import { createApp, h } from "vue";
import ResultsChart from "@agdb-studio/query/src/components/results/chart/ResultsChart.vue";

const params = new URLSearchParams(location.search);
const w = Number(params.get("w") ?? 420);
const hgt = Number(params.get("h") ?? 230);
const el = (id: number, values: Record<string, string | number>) => ({
  id,
  from: null,
  to: null,
  values: Object.entries(values).map(([k, v]) => ({
    key: { String: k },
    value: typeof v === "number" ? { I64: v } : { String: v },
  })),
});
const results = [0, 1, 2].map((q) => ({
  result: 3,
  elements: [1, 2, 3].map((i) =>
    el(q * 10 + i, { month: `2026-0${i}`, value: i * 10 + q, rating: i }),
  ),
}));
createApp({
  render: () =>
    h(
      "div",
      { style: `width:${w}px;height:${hgt}px;margin:20px;border:1px solid #555;position:relative` },
      h(ResultsChart, {
        results,
        ran: true,
        compact: true,
        queries: results.map((_, i) => ({ label: `#${i + 1} select.ids`, rowId: `r${i}` })),
        config: {
          kind: params.get("kind") ?? "line",
          groupBy: { by: "property", key: "month" },
          measure: { aggregate: "sum", key: "value" },
          ...(params.get("kind") === "donut" ? {} : { split: { by: "query" } }),
          names: { r0: "cpu", r1: "memory", r2: "disk" },
        },
      }),
    ),
}).mount("#app");
