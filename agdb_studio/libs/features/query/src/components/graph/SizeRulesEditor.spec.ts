import { describe, expect, it } from "vitest";
import { mount } from "@vue/test-utils";
import SizeRulesEditor from "./SizeRulesEditor.vue";
import type { SizeConfig, SizeLegendEntry } from "../../utils/graphSizeRules";

const KEYS = { nodes: ["price", "weight"], edges: ["weight"] };

const mountEditor = (
  sizes: SizeConfig = {},
  legend: SizeLegendEntry[] = [],
  keys = KEYS,
) => mount(SizeRulesEditor, { props: { sizes, keys, legend } });

const options = (wrapper: ReturnType<typeof mountEditor>, testid: string) =>
  wrapper
    .get(`[data-testid=${testid}]`)
    .findAll("option")
    .map((option) => option.text());

describe("SizeRulesEditor", () => {
  it("offers connections for nodes and numeric properties for both", () => {
    const wrapper = mountEditor();
    expect(options(wrapper, "size-rule-nodes-by")).toEqual([
      "same size",
      "connections",
      "incoming connections",
      "outgoing connections",
      "price",
      "weight",
    ]);
    // Each offers the keys of its own kind.
    expect(options(wrapper, "size-rule-edges-by")).toEqual([
      "same size",
      "weight",
    ]);
    // Nothing set: no scale, range or remove button.
    expect(wrapper.find("[data-testid=size-rule-nodes-scale]").exists()).toBe(
      false,
    );
    expect(wrapper.find("[data-testid=size-rule-nodes-remove]").exists()).toBe(
      false,
    );
    expect(wrapper.find("[data-testid=size-rule-no-keys]").exists()).toBe(
      false,
    );
  });

  it("applies a pick straight away", async () => {
    const wrapper = mountEditor();
    await wrapper.get("[data-testid=size-rule-nodes-by]").setValue("degree:in");
    await wrapper
      .get("[data-testid=size-rule-edges-by]")
      .setValue("property:weight");
    expect(wrapper.emitted("update")).toEqual([
      ["nodes", { kind: "degree", direction: "in" }],
      ["edges", { kind: "property", key: "weight" }],
    ]);
  });

  it("shows the rule set, its scale and range, and clears it", async () => {
    const wrapper = mountEditor(
      { nodes: { kind: "property", key: "price", scale: "log" } },
      [{ target: "nodes", label: "price (log)", start: "1", end: "90" }],
    );
    const by = wrapper.get("[data-testid=size-rule-nodes-by]");
    expect((by.element as HTMLSelectElement).value).toBe("property:price");
    const scale = wrapper.get("[data-testid=size-rule-nodes-scale]");
    expect((scale.element as HTMLSelectElement).value).toBe("log");
    expect(wrapper.get("[data-testid=size-rule-nodes-range]").text()).toBe(
      "1 – 90",
    );
    expect(wrapper.find("[data-testid=size-rule-edges-range]").exists()).toBe(
      false,
    );

    await scale.setValue("linear");
    await by.setValue("property:weight");
    await wrapper.get("[data-testid=size-rule-nodes-remove]").trigger("click");
    await by.setValue("");
    expect(wrapper.emitted("update")).toEqual([
      ["nodes", { kind: "property", key: "price" }],
      // A new key keeps the scale.
      ["nodes", { kind: "property", key: "weight", scale: "log" }],
      ["nodes", undefined],
      ["nodes", undefined],
    ]);
  });

  it("switches a linear rule to log", async () => {
    const wrapper = mountEditor({ edges: { kind: "property", key: "w" } });
    const scale = wrapper.get("[data-testid=size-rule-edges-scale]");
    expect((scale.element as HTMLSelectElement).value).toBe("linear");
    await scale.setValue("log");
    expect(wrapper.emitted("update")).toEqual([
      ["edges", { kind: "property", key: "w", scale: "log" }],
    ]);
  });

  it("keeps a key the results no longer have, and says when none are numeric", () => {
    const wrapper = mountEditor(
      {
        nodes: { kind: "degree", direction: "all" },
        edges: { kind: "property", key: "gone" },
      },
      [],
      { nodes: [], edges: [] },
    );
    expect(options(wrapper, "size-rule-edges-by")).toEqual([
      "same size",
      "gone",
    ]);
    const by = wrapper.get("[data-testid=size-rule-nodes-by]");
    expect((by.element as HTMLSelectElement).value).toBe("degree:all");
    expect(wrapper.find("[data-testid=size-rule-nodes-scale]").exists()).toBe(
      false,
    );
    expect(wrapper.find("[data-testid=size-rule-no-keys]").exists()).toBe(true);
  });
});
