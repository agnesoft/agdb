import { mount } from "@vue/test-utils";
import AgdbTable from "./AgdbTable.vue";
import { addTable, clearTables } from "../../composables/table/tableConfig";
import { setTableData } from "../../composables/table/tableData";
import { TABLE_NAME, tableConfig, tableData } from "../../tests/tableMocks";
import { describe, beforeEach, it, expect, vi } from "vitest";

describe("AgdbTable", () => {
  beforeEach(() => {
    clearTables();
  });
  it("should render for correct data", () => {
    addTable({
      name: TABLE_NAME,
      columns: tableConfig,
      fetchData: vi.fn(),
    });
    setTableData(TABLE_NAME, tableData);

    const wrapper = mount(AgdbTable, {
      props: {
        name: TABLE_NAME,
      },
    });
    expect(wrapper.findAll(".agdb-table-row").length).toBe(tableData.length);
  });
  it("is a labelled table with header and rows", () => {
    addTable({ name: TABLE_NAME, columns: tableConfig, fetchData: vi.fn() });
    setTableData(TABLE_NAME, tableData);
    const wrapper = mount(AgdbTable, {
      props: { name: TABLE_NAME, label: "Databases" },
      slots: { rowDetails: "<div />" },
    });
    const table = wrapper.find("[role=table]");
    expect(table.attributes("aria-label")).toBe("Databases");
    // One header per column, plus the details column.
    expect(wrapper.findAll("[role=columnheader]").length).toBe(
      tableConfig.length + 1,
    );
  });
  it("lays out its columns, the printed ones without actions", () => {
    addTable({
      name: TABLE_NAME,
      columns: [
        { key: "db", title: "Name" },
        { key: "actions", title: "Actions", actions: [] },
      ],
      fetchData: vi.fn(),
    });
    const wrapper = mount(AgdbTable, {
      props: { name: TABLE_NAME },
      slots: { rowDetails: "<div />" },
    });
    const style = wrapper.attributes("style");
    expect(style).toContain("--table-columns: 2;");
    expect(style).toContain("--table-print-columns: 1;");
    expect(wrapper.classes()).toContain("expandable");
  });
  it("should not render rows when table doesn't exist", () => {
    const wrapper = mount(AgdbTable, {
      props: {
        name: TABLE_NAME,
      },
    });
    expect(wrapper.findAll(".agdb-table-row").length).toBe(0);
  });

  it("should render row details slot content when expanded", async () => {
    addTable({
      name: TABLE_NAME,
      columns: tableConfig,
      fetchData: vi.fn(),
    });
    setTableData(TABLE_NAME, tableData);

    const wrapper = mount(AgdbTable, {
      props: {
        name: TABLE_NAME,
      },
      slots: {
        rowDetails: `<template #rowDetails="{ row }"><div class="row-details">{{ row?.db }}</div></template>`,
      },
    });

    expect(wrapper.find(".expand-row").exists()).toBe(true);

    await wrapper.find(".expand-row").trigger("click");

    expect(wrapper.find(".row-details").exists()).toBe(true);
    expect(wrapper.find(".row-details").text().length).toBeGreaterThan(0);
    expect(
      wrapper.find(".expanded-row [role=cell]").attributes("aria-colspan"),
    ).toBe(`${tableConfig.length + 1}`);
  });
});
