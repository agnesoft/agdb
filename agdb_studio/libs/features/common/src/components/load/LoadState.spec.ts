import { mount } from "@vue/test-utils";
import { describe, expect, it } from "vitest";
import LoadState from "./LoadState.vue";

const mountState = (props: {
  loading: boolean;
  loaded: boolean;
  failed: boolean;
}) =>
  mount(LoadState, {
    props: { ...props, what: "databases" },
    slots: { default: "<p class='data'>data</p>" },
  });

describe("LoadState", () => {
  it("shows a named spinner the first time", () => {
    const wrapper = mountState({ loading: true, loaded: false, failed: false });
    expect(wrapper.find("[role=status]").attributes("aria-label")).toBe(
      "Loading the databases",
    );
    expect(wrapper.find(".data").exists()).toBe(false);
    expect(wrapper.attributes("aria-busy")).toBe("true");
  });

  it("offers a retry when the first load failed", async () => {
    const wrapper = mountState({ loading: false, loaded: false, failed: true });
    expect(wrapper.find("[role=alert]").text()).toContain(
      "Could not load the databases.",
    );
    expect(wrapper.find(".data").exists()).toBe(false);
    await wrapper.find("[data-testid=load-retry]").trigger("click");
    expect(wrapper.emitted("retry")).toHaveLength(1);
  });

  it("keeps the content when a refresh fails, dimmed while refreshing", async () => {
    const wrapper = mountState({ loading: true, loaded: true, failed: false });
    expect(wrapper.find(".load-content").classes()).toContain("refreshing");
    expect(wrapper.find("[role=status]").exists()).toBe(false);

    await wrapper.setProps({ loading: false, failed: true });
    expect(wrapper.find(".data").exists()).toBe(true);
    expect(wrapper.find("[role=alert]").text()).toContain(
      "Could not refresh the databases.",
    );
    expect(wrapper.attributes("aria-busy")).toBeUndefined();
  });
});
