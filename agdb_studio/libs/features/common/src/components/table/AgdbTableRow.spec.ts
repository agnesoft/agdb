import { mount } from "@vue/test-utils";
import AgdbTableRow from "./AgdbTableRow.vue";
import { columnsMap, TABLE_NAME, tableConfig } from "../../tests/tableMocks";
import { describe, it, expect, vi } from "vitest";
import {
  INJECT_KEY_COLUMNS,
  INJECT_KEY_TABLE_NAME,
} from "../../composables/table/constants";
import { addTable } from "../../composables/table/tableConfig";

describe("TableRow", () => {
  const fetchDataMock = vi.fn();
  const onRowClick = vi.fn();
  addTable({
    name: TABLE_NAME,
    columns: tableConfig,
    fetchData: fetchDataMock,
    onRowClick,
  });

  it("should render", () => {
    const wrapper = mount(AgdbTableRow, {
      props: {
        columns: columnsMap,
        row: {
          role: "admin",
          owner: "admin",
          db: "app3",
          db_type: "file",
          size: 50,
          backup: 0,
        },
      },

      global: {
        provide: {
          [INJECT_KEY_COLUMNS]: { value: columnsMap },
          [INJECT_KEY_TABLE_NAME]: { value: TABLE_NAME },
        },
      },
    });
    expect(wrapper.text()).toContain("admin");
    expect(wrapper.text()).toContain("app3");
  });

  it("should expand row", async () => {
    const wrapper = mount(AgdbTableRow, {
      props: {
        columns: columnsMap,
        row: {
          role: "admin",
          owner: "admin",
          db: "app3",
          db_type: "file",
          size: 50,
          backup: 0,
        },
      },
      global: {
        provide: {
          [INJECT_KEY_COLUMNS]: { value: columnsMap },
          [INJECT_KEY_TABLE_NAME]: { value: TABLE_NAME },
        },
        stubs: {
          transitions: false,
          DbDetails: true,
        },
      },
      slots: {
        rowDetails: "<div>DbDetails</div>",
      },
    });

    expect(wrapper.find(".expanded-row").exists()).toBe(false);
    await wrapper.find(".expand-row").trigger("click");
    await wrapper.vm.$nextTick();
    await wrapper.vm.$nextTick();
    expect(wrapper.find(".expanded-row").exists()).toBe(true);
  });

  it("should handle if tableKey is undefined", () => {
    const wrapper = mount(AgdbTableRow, {
      props: {
        columns: columnsMap,
        row: {
          role: "admin",
          owner: "admin",
          db: "app3",
          db_type: "file",
          size: 50,
          backup: 0,
        },
      },
      global: {
        provide: {
          [INJECT_KEY_COLUMNS]: { value: columnsMap },
          [INJECT_KEY_TABLE_NAME]: undefined,
        },
        stubs: {
          transitions: false,
        },
      },
    });
    expect(wrapper.find(".expand-row").exists()).toBe(false);
  });

  it("should handle row click", async () => {
    const wrapper = mount(AgdbTableRow, {
      props: {
        columns: columnsMap,
        row: {
          role: "admin",
          owner: "admin",
          db: "app3",
          db_type: "file",
          size: 50,
          backup: 0,
        },
      },
      global: {
        provide: {
          [INJECT_KEY_COLUMNS]: { value: columnsMap },
          [INJECT_KEY_TABLE_NAME]: { value: TABLE_NAME },
        },
        stubs: {
          transitions: false,
        },
      },
    });
    await wrapper.find(".agdb-table-row").trigger("click");
    expect(onRowClick).toHaveBeenCalled();
  });

  it("is a focusable row of cells that opens with Enter or Space", async () => {
    onRowClick.mockClear();
    const wrapper = mount(AgdbTableRow, {
      props: {
        columns: columnsMap,
        row: { role: "admin", owner: "admin", db: "app3" },
      },
      global: {
        provide: {
          [INJECT_KEY_COLUMNS]: { value: columnsMap },
          [INJECT_KEY_TABLE_NAME]: { value: TABLE_NAME },
        },
      },
    });
    const row = wrapper.find("[role=row]");
    expect(row.attributes("tabindex")).toBe("0");
    expect(wrapper.findAll("[role=cell]").length).toBe(columnsMap.size);

    await row.trigger("keydown", { key: "Enter" });
    await row.trigger("keydown", { key: " " });
    await row.trigger("keydown", { key: "a" });
    // Keys on controls inside the row are theirs.
    await wrapper.find("[role=cell]").trigger("keydown", { key: "Enter" });
    expect(onRowClick).toHaveBeenCalledTimes(2);
  });

  it("is not focusable when the table has no row action", () => {
    const wrapper = mount(AgdbTableRow, {
      props: { columns: columnsMap, row: { db: "app3" } },
      global: { provide: { [INJECT_KEY_COLUMNS]: { value: columnsMap } } },
    });
    expect(wrapper.find("[role=row]").attributes("tabindex")).toBeUndefined();
  });
});
