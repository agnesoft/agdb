import { mount, shallowMount } from "@vue/test-utils";
import AgdbTableHeader from "./AgdbTableHeader.vue";
import { describe, it, expect } from "vitest";
import { INJECT_KEY_TABLE_NAME } from "../../composables/table/constants";
import { TABLE_NAME } from "../../tests/tableMocks";
import { addTable } from "../../composables/table/tableConfig";
import { getRows, setTableData } from "../../composables/table/tableData";

describe("TableHeader", () => {
  it("should render", () => {
    const wrapper = shallowMount(AgdbTableHeader, {
      props: {
        tableKey: "table",
      },
      global: {
        provide: {
          [INJECT_KEY_TABLE_NAME]: { value: TABLE_NAME },
        },
      },
    });
    expect(wrapper.exists()).toBe(true);
  });
  it("should handle if tableKey is undefined", () => {
    const wrapper = shallowMount(AgdbTableHeader, {
      global: {
        provide: {
          [INJECT_KEY_TABLE_NAME]: undefined,
        },
      },
    });
    expect(wrapper.exists()).toBe(true);
  });
  it("sorts by a sortable column: ascending, descending, unsorted", async () => {
    const name = "sortable_table";
    addTable({
      name,
      columns: [
        { key: "name", title: "Name", sortable: true },
        { key: "note", title: "Note" },
      ],
      uniqueKey: "name",
      fetchData: async () => {},
    });
    setTableData(name, [{ name: "b" }, { name: "a" }, { name: "c" }]);
    const order = () => getRows(name).map(([key]) => key);
    const wrapper = mount(AgdbTableHeader, {
      global: { provide: { [INJECT_KEY_TABLE_NAME]: { value: name } } },
    });
    const [sortable, plain] = wrapper.findAll("[role=columnheader]");
    expect(plain?.attributes("aria-sort")).toBeUndefined();
    expect(plain?.find("button").exists()).toBe(false);
    expect(sortable?.attributes("aria-sort")).toBe("none");
    const button = sortable!.find("button");
    expect(button.attributes("title")).toBe("Sort by Name");

    await button.trigger("click");
    expect(sortable?.attributes("aria-sort")).toBe("ascending");
    expect(order()).toEqual(["a", "b", "c"]);

    await button.trigger("click");
    expect(sortable?.attributes("aria-sort")).toBe("descending");
    expect(order()).toEqual(["c", "b", "a"]);

    await button.trigger("click");
    expect(sortable?.attributes("aria-sort")).toBe("none");
    expect(order()).toEqual(["b", "a", "c"]);
  });
});
