import { afterEach, describe, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import { nextTick } from "vue";

const { addNotification } = vi.hoisted(() => ({ addNotification: vi.fn() }));
vi.mock("@agdb-studio/notification/src/composables/notificationStore", () => ({
  addNotification,
}));

import ResultsJson from "./ResultsJson.vue";
import { setupPrintTheme } from "@agdb-studio/common/src/composables/print/print";

const results = [
  { result: 1, elements: [{ id: 1, from: 0, to: 0, values: [] }] },
];

describe("ResultsJson", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.clearAllMocks();
  });

  it("renders pretty-printed results", () => {
    const wrapper = mount(ResultsJson, { props: { results } });
    expect(wrapper.find("pre").text()).toBe(JSON.stringify(results, null, 2));
  });

  it("cuts very long json until asked to show it all", async () => {
    const big = [
      {
        result: 1,
        elements: [
          {
            id: 1,
            from: 0,
            to: 0,
            values: [
              { key: { String: "k" }, value: { String: "x".repeat(60_000) } },
            ],
          },
        ],
      },
    ];
    const wrapper = mount(ResultsJson, { props: { results: big } });
    const full = JSON.stringify(big, null, 2);
    expect(wrapper.find("pre").text().length).toBe(50_000);
    expect(wrapper.text()).toContain(full.length.toLocaleString());

    // A printout has all of it.
    const stopPrint = setupPrintTheme();
    window.dispatchEvent(new Event("beforeprint"));
    await nextTick();
    expect(wrapper.find("pre").text()).toBe(full);
    window.dispatchEvent(new Event("afterprint"));
    stopPrint();
    await nextTick();
    expect(wrapper.find("pre").text().length).toBe(50_000);

    await wrapper.find("[data-testid=json-show-all]").trigger("click");
    expect(wrapper.find("pre").text()).toBe(full);
    expect(wrapper.find("[data-testid=json-show-all]").exists()).toBe(false);

    // New results start cut again.
    await wrapper.setProps({ results: [...big, ...big] });
    expect(wrapper.find("[data-testid=json-show-all]").exists()).toBe(true);
  });

  it("copies the json to the clipboard", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText } });
    const wrapper = mount(ResultsJson, { props: { results } });
    await wrapper.find("[data-testid=json-copy]").trigger("click");
    await flushPromises();
    expect(writeText).toHaveBeenCalledWith(JSON.stringify(results, null, 2));
    expect(addNotification).toHaveBeenCalledWith(
      expect.objectContaining({ type: "success" }),
    );
  });

  it("reports clipboard failures", async () => {
    vi.stubGlobal("navigator", {
      clipboard: { writeText: vi.fn().mockRejectedValue(new Error("no")) },
    });
    const wrapper = mount(ResultsJson, { props: { results } });
    await wrapper.find("[data-testid=json-copy]").trigger("click");
    await flushPromises();
    expect(addNotification).toHaveBeenCalledWith(
      expect.objectContaining({ type: "error" }),
    );
  });
});
