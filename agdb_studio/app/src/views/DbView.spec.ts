import DbView from "./DbView.vue";
import { mount, shallowMount, flushPromises } from "@vue/test-utils";
import { describe, beforeEach, vi, it, expect } from "vitest";
import { nextTick } from "vue";

const { databases, fetchDatabases } = vi.hoisted(() => {
  return {
    databases: [
      {
        name: "test_db",
        db_type: "memory",
        role: "admin",
        size: 2656,
        backup: 0,
      },
      {
        name: "test_db2",
        db_type: "memory",
        role: "admin",
        size: 2656,
        backup: 0,
      },
    ],

    fetchDatabases: vi.fn().mockResolvedValue(undefined),
  };
});

vi.mock("@agdb-studio/db/src/composables/dbStore", () => {
  return {
    useDbStore: () => {
      return {
        databases,
        fetchDatabases,
        addDatabase: vi.fn().mockResolvedValue({}),
      };
    },
  };
});

/** Stubs all but the load state, which shows the content. */
const SHALLOW = { global: { stubs: { LoadState: false } } };

describe("DbView", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    fetchDatabases.mockResolvedValue(undefined);
  });
  it("should render databases when the page view loads", async () => {
    const wrapper = shallowMount(DbView, SHALLOW);
    await flushPromises();
    expect(wrapper.html()).toContain("db-add-form-stub");
    expect(wrapper.html()).toContain("db-table-stub");
  });
  it("should show spinner while loading", async () => {
    fetchDatabases.mockReturnValue(new Promise(() => {}));
    const wrapper = shallowMount(DbView, SHALLOW);
    await nextTick();
    expect(wrapper.html()).toContain("spinner-icon-stub");
    expect(wrapper.html()).not.toContain("db-table-stub");
  });
  it("should fetch databases when the page view loads", () => {
    expect(fetchDatabases).not.toHaveBeenCalled();
    mount(DbView);
    expect(fetchDatabases).toHaveBeenCalledOnce();
  });
  it("should render a message when there are no databases", async () => {
    databases.length = 0;
    const wrapper = mount(DbView);
    await flushPromises();
    expect(wrapper.text()).toContain("No databases found");
  });
  it("should refresh databases when user clicks refresh button", async () => {
    expect(fetchDatabases).not.toHaveBeenCalled();
    const wrapper = mount(DbView);
    await flushPromises();
    expect(fetchDatabases).toHaveBeenCalledTimes(1);
    const button = wrapper.find("button.refresh");
    expect(button.html()).toContain("refresh");
    await button.trigger("click");
    await flushPromises();
    expect(fetchDatabases).toHaveBeenCalledTimes(2);
  });
  it("should clear loading state when fetch fails", async () => {
    fetchDatabases.mockRejectedValueOnce(new Error("network error"));
    const wrapper = shallowMount(DbView, SHALLOW);
    await flushPromises();
    expect(wrapper.html()).not.toContain("spinner-icon-stub");
  });

  it("offers a retry when loading fails, and refreshes only once at a time", async () => {
    fetchDatabases.mockRejectedValueOnce(new Error("network error"));
    const wrapper = mount(DbView);
    await flushPromises();
    expect(wrapper.find("[data-testid=load-error]").exists()).toBe(true);
    let finish = () => {};
    fetchDatabases.mockReturnValueOnce(
      new Promise<void>((resolve) => {
        finish = resolve;
      }),
    );
    await wrapper.find("[data-testid=load-retry]").trigger("click");
    expect(wrapper.find("button.refresh").attributes("disabled")).toBeDefined();
    finish();
    await flushPromises();
    expect(fetchDatabases).toHaveBeenCalledTimes(2);
    expect(wrapper.find("[data-testid=load-error]").exists()).toBe(false);
  });
});
