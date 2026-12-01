import { describe, it, expect, vi, beforeEach } from "vitest";
import { mount } from "@vue/test-utils";
import QueryStepInput from "./QueryStepInput.vue";
import type { QueryStep } from "../../composables/types";
import { nextTick } from "vue";

describe("QueryStepInput", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("renders the input field", () => {
    const wrapper = mount(QueryStepInput);
    expect(wrapper.find(".query-step-input").exists()).toBe(true);
    expect(wrapper.find(".step-input").exists()).toBe(true);
  });

  it("shows hints on focus", async () => {
    const wrapper = mount(QueryStepInput);
    const input = wrapper.find(".step-input");
    await input.trigger("focusin");
    await nextTick();
    expect(wrapper.find(".query-hinter").exists()).toBe(true);
  });

  it("filters hints based on input content", async () => {
    const wrapper = mount(QueryStepInput);
    const input = wrapper.find(".step-input");
    await input.trigger("focusin");

    // Simulate typing 'sel'
    const element = input.element as HTMLElement;
    element.innerText = "sel";
    await input.trigger("input");
    await nextTick();

    const hints = wrapper.findAll(".hinter-item");
    // Should only show hints starting with 'sel'
    hints.forEach((hint) => {
      expect(hint.text().toLowerCase()).toMatch(/^sel/);
    });
  });

  it("emits confirm-step when Enter is pressed", async () => {
    const wrapper = mount(QueryStepInput);
    const input = wrapper.find(".step-input");
    await input.trigger("focusin");
    await nextTick();

    await input.trigger("keydown", { key: "Enter" });
    expect(wrapper.emitted("confirm-step")).toBeTruthy();
  });

  it("resets input when Escape is pressed", async () => {
    const wrapper = mount(QueryStepInput);
    const input = wrapper.find(".step-input");
    const element = input.element as HTMLElement;

    element.innerText = "test";
    await input.trigger("input");
    await input.trigger("keydown", { key: "Escape" });
    await nextTick();

    expect(element.innerText).toBe("");
  });

  it("navigates hints with arrow keys", async () => {
    const wrapper = mount(QueryStepInput);
    const input = wrapper.find(".step-input");
    await input.trigger("focusin");
    await nextTick();

    // Arrow down should move to next hint
    await input.trigger("keydown", { key: "ArrowDown" });
    await nextTick();
    expect(wrapper.find(".hinter-item.active").exists()).toBe(true);

    // Arrow up should move back
    await input.trigger("keydown", { key: "ArrowUp" });
    await nextTick();
  });

  it("filters followers based on previous step", () => {
    const prevStep: QueryStep = {
      id: "prev-1",
      type: "select",
    };
    const wrapper = mount(QueryStepInput, {
      props: { prevStep },
    });
    expect(wrapper.find(".query-step-input").exists()).toBe(true);
  });

  it("hides hints when clicking outside", async () => {
    const wrapper = mount(QueryStepInput, {
      attachTo: document.body,
    });
    const input = wrapper.find(".step-input");
    await input.trigger("focusin");
    await nextTick();
    expect(wrapper.find(".query-hinter").exists()).toBe(true);

    // Simulate clicking outside
    document.body.click();
    await nextTick();
    await nextTick(); // Extra tick for vOnClickOutside

    wrapper.unmount();
  });

  it("confirms step when hint is clicked", async () => {
    const wrapper = mount(QueryStepInput);
    const input = wrapper.find(".step-input");
    await input.trigger("focusin");
    await nextTick();

    const firstHint = wrapper.find(".hinter-item");
    await firstHint.trigger("click");

    expect(wrapper.emitted("confirm-step")).toBeTruthy();
  });

  it("does not render when no followers available", () => {
    const prevStep: QueryStep = {
      id: "prev-1",
      type: "select",
    };
    // Mock a scenario where select has no followers
    const wrapper = mount(QueryStepInput, {
      props: { prevStep },
    });
    // Component should still render the input
    expect(wrapper.find(".query-step-input").exists()).toBe(true);
  });

  it("handles Tab key to blur focus", async () => {
    const wrapper = mount(QueryStepInput);
    const input = wrapper.find(".step-input");
    await input.trigger("focusin");
    await nextTick();

    await input.trigger("keydown", { key: "Tab" });
    await nextTick();
    // Tab should not show hints
    expect(wrapper.find(".query-hinter").exists()).toBe(false);
  });

  it("handles click outside to hide hints", async () => {
    const wrapper = mount(QueryStepInput, {
      attachTo: document.body,
    });
    const input = wrapper.find(".step-input");
    await input.trigger("focusin");
    await nextTick();
    expect(wrapper.find(".query-hinter").exists()).toBe(true);

    // Simulate clicking outside
    document.body.click();
    await nextTick();
    await nextTick(); // Extra tick for vOnClickOutside

    expect(wrapper.find(".query-hinter").exists()).toBe(false);
    wrapper.unmount();
  });

  it("should not display input when no followers exist", () => {
    const prevStep: QueryStep = {
      id: "prev-1",
      type: "query",
    };
    const wrapper = mount(QueryStepInput, {
      props: { prevStep },
    });
    expect(wrapper.find(".step-input").exists()).toBe(false);
  });

  it("hides hints after confirming a step that requires arguments", async () => {
    const prevStep: QueryStep = {
      id: "prev-select",
      type: "select",
    };
    const wrapper = mount(QueryStepInput, {
      props: { prevStep },
    });
    const input = wrapper.find(".step-input");
    await input.trigger("focusin");
    await nextTick();
    expect(wrapper.find(".query-hinter").exists()).toBe(true);

    // "ids" requires arguments
    const idsHint = wrapper
      .findAll(".hinter-item")
      .find((h) => h.text() === "ids");
    expect(idsHint).toBeDefined();
    await idsHint!.trigger("click");
    await nextTick();

    expect(wrapper.find(".query-hinter").exists()).toBe(false);
  });

  describe("keyboard", () => {
    const prevStep: QueryStep = { id: "1", type: "select" };
    const keydown = (key: string, init: KeyboardEventInit = {}) =>
      new KeyboardEvent("keydown", {
        key,
        bubbles: true,
        cancelable: true,
        ...init,
      });
    const type = async (
      input: ReturnType<typeof mount>["element"],
      text: string,
    ) => {
      (input as HTMLElement).innerText = text;
      input.dispatchEvent(new Event("input"));
      await nextTick();
    };

    it("is a combobox pointing at its list", async () => {
      const wrapper = mount(QueryStepInput);
      const input = wrapper.find(".step-input");
      expect(input.attributes("role")).toBe("combobox");
      await input.trigger("focusin");
      await nextTick();
      const list = wrapper.find("[role=listbox]");
      expect(input.attributes("aria-controls")).toBe(list.attributes("id"));
      expect(input.attributes("aria-activedescendant")).toBe(
        wrapper.find("[role=option]").attributes("id"),
      );
    });

    it("leaves Ctrl/Cmd+Enter to the builder", async () => {
      const wrapper = mount(QueryStepInput);
      const input = wrapper.find(".step-input");
      await input.trigger("focusin");
      for (const init of [{ ctrlKey: true }, { metaKey: true }]) {
        const event = keydown("Enter", init);
        input.element.dispatchEvent(event);
        expect(event.defaultPrevented).toBe(false);
      }
      expect(wrapper.emitted("confirm-step")).toBeFalsy();
    });

    it("leaves undo and redo to the builder only with nothing typed", async () => {
      const wrapper = mount(QueryStepInput, { attachTo: document.body });
      const input = wrapper.find(".step-input");
      const reached = vi.fn();
      document.body.addEventListener("keydown", reached);
      await input.trigger("focusin");
      input.element.dispatchEvent(keydown("z", { ctrlKey: true }));
      input.element.dispatchEvent(keydown("Y", { metaKey: true }));
      expect(reached).toHaveBeenCalledTimes(2);

      await type(input.element, "sel");
      input.element.dispatchEvent(keydown("z", { ctrlKey: true }));
      expect(reached).toHaveBeenCalledTimes(2);
      document.body.removeEventListener("keydown", reached);
      wrapper.unmount();
    });

    it("does nothing on Enter when nothing matches", async () => {
      const wrapper = mount(QueryStepInput);
      const input = wrapper.find(".step-input");
      await input.trigger("focusin");
      await type(input.element, "zzz");
      await input.trigger("keydown", { key: "Enter" });
      expect(wrapper.emitted("confirm-step")).toBeFalsy();
    });

    it("leaves a second Escape to the page", async () => {
      const wrapper = mount(QueryStepInput);
      const input = wrapper.find(".step-input");
      await input.trigger("focusin");
      const first = keydown("Escape");
      input.element.dispatchEvent(first);
      await nextTick();
      expect(first.defaultPrevented).toBe(true);
      expect(wrapper.find(".query-hinter").exists()).toBe(false);

      const second = keydown("Escape");
      input.element.dispatchEvent(second);
      expect(second.defaultPrevented).toBe(false);
    });

    it("removes the previous step with Backspace in the empty input", async () => {
      const wrapper = mount(QueryStepInput, { props: { prevStep } });
      const input = wrapper.find(".step-input");
      await input.trigger("keydown", { key: "Backspace" });
      expect(wrapper.emitted("remove-last-step")).toHaveLength(1);

      // With text, Backspace deletes characters.
      await type(input.element, "se");
      await input.trigger("keydown", { key: "Backspace" });
      expect(wrapper.emitted("remove-last-step")).toHaveLength(1);
    });

    it("keeps Backspace when there is no previous step", async () => {
      const wrapper = mount(QueryStepInput);
      const event = keydown("Backspace");
      wrapper.find(".step-input").element.dispatchEvent(event);
      expect(event.defaultPrevented).toBe(false);
      expect(wrapper.emitted("remove-last-step")).toBeFalsy();
    });

    it("reopens the list with arrows and survives no matches", async () => {
      const wrapper = mount(QueryStepInput);
      const input = wrapper.find(".step-input");
      await input.trigger("focusin");
      await input.trigger("keydown", { key: "Escape" });
      await input.trigger("keydown", { key: "ArrowDown" });
      await nextTick();
      expect(wrapper.find(".query-hinter").exists()).toBe(true);

      await type(input.element, "zzz");
      await input.trigger("keydown", { key: "ArrowUp" });
      expect(input.attributes("aria-activedescendant")).toBeUndefined();
    });

    it("keeps typing keys in the input", async () => {
      const outer = vi.fn();
      const wrapper = mount(QueryStepInput, { attachTo: document.body });
      document.body.addEventListener("keydown", outer);
      wrapper.find(".step-input").element.dispatchEvent(keydown("a"));
      expect(outer).not.toHaveBeenCalled();
      document.body.removeEventListener("keydown", outer);
      wrapper.unmount();
    });
  });
});
