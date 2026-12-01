import { describe, it, expect, vi } from "vitest";
import { nextTick } from "vue";
import { mount } from "@vue/test-utils";
import QueryHinter from "./QueryHinter.vue";
import type { QueryType } from "../../composables/types";

describe("QueryHinter", () => {
  const hints: { type: QueryType; label: string }[] = [
    { type: "select", label: "select" },
    { type: "insert", label: "insert" },
    { type: "search", label: "search" },
  ];

  it("renders all hints", () => {
    const wrapper = mount(QueryHinter, {
      props: { listId: "hints", hints },
    });
    expect(wrapper.find(".query-hinter").exists()).toBe(true);
    expect(wrapper.findAll(".hinter-item").length).toBe(3);
    expect(wrapper.findAll(".hinter-item")[0]?.text()).toBe("select");
    expect(wrapper.findAll(".hinter-item")[1]?.text()).toBe("insert");
    expect(wrapper.findAll(".hinter-item")[2]?.text()).toBe("search");
  });

  it("highlights the active hint", () => {
    const wrapper = mount(QueryHinter, {
      props: { listId: "hints", hints, activeIndex: 1 },
    });
    const items = wrapper.findAll(".hinter-item");
    expect(items[0]?.classes()).not.toContain("active");
    expect(items[1]?.classes()).toContain("active");
    expect(items[2]?.classes()).not.toContain("active");
  });

  it("emits selectHint when a hint is clicked", async () => {
    const wrapper = mount(QueryHinter, {
      props: { listId: "hints", hints },
    });
    await wrapper.findAll(".hinter-item")[1]?.trigger("click");
    expect(wrapper.emitted("selectHint")).toBeTruthy();
    expect(wrapper.emitted("selectHint")?.[0]).toEqual(["insert"]);
  });

  it("renders empty when no hints provided", () => {
    const wrapper = mount(QueryHinter, {
      props: { listId: "hints", hints: [] },
    });
    expect(wrapper.findAll(".hinter-item").length).toBe(0);
  });

  it("handles activeIndex outside bounds gracefully", () => {
    const wrapper = mount(QueryHinter, {
      props: { listId: "hints", hints, activeIndex: 10 },
    });
    const activeItems = wrapper.findAll(".hinter-item.active");
    expect(activeItems.length).toBe(0);
  });

  it("gives the list and options ids for the input to point at", () => {
    const wrapper = mount(QueryHinter, {
      props: { listId: "hints", hints, activeIndex: 2 },
    });
    expect(wrapper.find("[role=listbox]").attributes("id")).toBe("hints");
    const items = wrapper.findAll("[role=option]");
    expect(items[2]?.attributes("id")).toBe("hints-option-2");
    expect(items[2]?.attributes("aria-selected")).toBe("true");
  });

  it("keeps the active option in view", async () => {
    const scroll = vi.fn();
    HTMLElement.prototype.scrollIntoView = scroll;
    const wrapper = mount(QueryHinter, {
      props: { listId: "hints", hints, activeIndex: 0 },
    });
    await wrapper.setProps({ activeIndex: 2 });
    await nextTick();
    expect(scroll).toHaveBeenCalledWith({ block: "nearest" });

    await wrapper.setProps({ activeIndex: undefined });
    await nextTick();
    expect(scroll).toHaveBeenCalledTimes(2);
    delete (HTMLElement.prototype as Partial<HTMLElement>).scrollIntoView;
  });

  it("keeps focus in the input when an option is pressed", async () => {
    const wrapper = mount(QueryHinter, {
      props: { listId: "hints", hints },
    });
    const event = new MouseEvent("mousedown", { cancelable: true });
    wrapper.findAll(".hinter-item")[0]!.element.dispatchEvent(event);
    expect(event.defaultPrevented).toBe(true);
  });
});
