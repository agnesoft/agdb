import { afterEach, describe, expect, it } from "vitest";
import { mount } from "@vue/test-utils";
import { defineComponent, h } from "vue";
import { useGraphPalette, useGraphRamps } from "./graphPalette";

const mountPalette = <T>(use: () => { value: T }) => {
  let palette: { value: T } | undefined;
  const wrapper = mount(
    defineComponent({
      setup() {
        palette = use();
        return () => h("div");
      },
    }),
  );
  return { wrapper, palette: () => palette!.value };
};

describe("useGraphPalette", () => {
  afterEach(() => {
    document.documentElement.style.removeProperty("--graph-palette-1");
    delete document.documentElement.dataset.theme;
  });

  it("reads the palette and follows theme changes", async () => {
    document.documentElement.style.setProperty("--graph-palette-1", "#010101");
    const { wrapper, palette } = mountPalette(useGraphPalette);
    expect(palette()[0]).toBe("#010101");

    document.documentElement.style.setProperty("--graph-palette-1", "#020202");
    document.documentElement.dataset.theme = "dark";
    await Promise.resolve();
    expect(palette()[0]).toBe("#020202");
    wrapper.unmount();
  });

  it("follows the print colours set on the document", async () => {
    document.documentElement.style.setProperty("--graph-palette-1", "#010101");
    const { wrapper, palette } = mountPalette(useGraphPalette);

    document.documentElement.style.setProperty("--graph-palette-1", "#040404");
    document.documentElement.classList.add("print-theme");
    await Promise.resolve();
    expect(palette()[0]).toBe("#040404");

    wrapper.unmount();
    document.documentElement.style.setProperty("--graph-palette-1", "#050505");
    document.documentElement.classList.remove("print-theme");
    await Promise.resolve();
    expect(palette()[0]).toBe("#040404");
  });

  it("reads the gradient scales the same way", () => {
    document.documentElement.style.setProperty(
      "--graph-ramp-rose-1",
      "#030303",
    );
    const { wrapper, palette: ramps } = mountPalette(useGraphRamps);
    expect(ramps().rose[0]).toBe("#030303");
    wrapper.unmount();
    document.documentElement.style.removeProperty("--graph-ramp-rose-1");
  });
});
