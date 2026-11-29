import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mount } from "@vue/test-utils";
import AgdbTableExport from "./AgdbTableExport.vue";
import { addTable } from "../../composables/table/tableConfig";
import { setTableData } from "../../composables/table/tableData";
import { PRINT_TARGET_ATTRIBUTE } from "../../composables/print/print";

const objectUrls = {
  createObjectURL: URL.createObjectURL,
  revokeObjectURL: URL.revokeObjectURL,
};

describe("AgdbTableExport", () => {
  addTable({
    name: "people",
    columns: [{ key: "name", title: "Name" }],
    fetchData: vi.fn(),
  });
  setTableData("people", [{ name: "ann" }]);

  beforeEach(() => {
    URL.createObjectURL = vi.fn(() => "blob:test");
    URL.revokeObjectURL = vi.fn();
    vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(
      () => undefined,
    );
    window.print = vi.fn();
  });
  afterEach(() => {
    // jsdom has no object URLs: the stubs go after each test.
    Object.assign(URL, objectUrls);
    window.dispatchEvent(new Event("afterprint"));
    vi.restoreAllMocks();
  });

  const run = async (key: string, printTarget?: HTMLElement) => {
    const wrapper = mount(AgdbTableExport, {
      props: { table: "people", fileName: ["people"], printTarget },
    });
    await wrapper.find("[data-testid='table-export-menu']").trigger("click");
    await wrapper.find(`[data-testid='table-export-${key}']`).trigger("click");
    return vi.mocked(URL.createObjectURL).mock.calls[0]?.[0] as Blob;
  };

  it("downloads the table as CSV", async () => {
    const blob = await run("csv");
    // Reading the file as text leaves out its byte order mark.
    expect(await blob.text()).toBe("Name\r\nann\r\n");
  });

  it("downloads the table as JSON", async () => {
    const blob = await run("json");
    expect(JSON.parse(await blob.text())).toEqual([{ name: "ann" }]);
  });

  it("prints the target", async () => {
    const target = document.createElement("div");
    window.print = vi.fn(() =>
      expect(target.hasAttribute(PRINT_TARGET_ATTRIBUTE)).toBe(true),
    );
    await run("print", target);
    await vi.waitFor(() => expect(window.print).toHaveBeenCalledOnce());
  });
});
