import { mount } from "@vue/test-utils";
import { describe, beforeEach, vi, it, expect } from "vitest";
import NotificationItem from "./NotificationItem.vue";

const { removeNotification, hideNotification } = vi.hoisted(() => {
  return {
    removeNotification: vi.fn(),
    hideNotification: vi.fn(),
  };
});

vi.mock("../composables/notificationStore", () => {
  return {
    removeNotification,
    hideNotification,
  };
});

describe("NotificationItem", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });
  it("should remove notification when close button is clicked", async () => {
    const wrapper = mount(NotificationItem, {
      props: {
        notification: {
          id: "testId",
          type: "info",
          title: "Test",
          message: "This is a test notification",
          timestamp: Date.now(),
        },
      },
    });
    expect(removeNotification).not.toHaveBeenCalled();
    await wrapper.find(".button-close").trigger("click");
    expect(removeNotification).toHaveBeenLastCalledWith("testId");
  });

  it("closes a toast, keeping it in the list", async () => {
    const wrapper = mount(NotificationItem, {
      props: {
        notification: {
          id: "testId",
          type: "info",
          title: "Test",
          timestamp: Date.now(),
        },
        toast: true,
      },
    });
    const close = wrapper.find(".button-close");
    expect(close.attributes("aria-label")).toBe("Close Test");
    await close.trigger("click");
    expect(hideNotification).toHaveBeenLastCalledWith("testId");
    expect(removeNotification).not.toHaveBeenCalled();
  });

  it("should display separator when title and message are provided", () => {
    const wrapper = mount(NotificationItem, {
      props: {
        notification: {
          id: "testId",
          type: "info",
          title: "Test",
          message: "This is a test notification",
          timestamp: Date.now(),
        },
      },
    });
    expect(wrapper.find(".separator").exists()).toBe(true);
  });

  it("should not display separator when only title is provided", () => {
    const wrapper = mount(NotificationItem, {
      props: {
        notification: {
          id: "testId",
          type: "info",
          title: "Test",
          timestamp: Date.now(),
        },
      },
    });
    expect(wrapper.find(".separator").exists()).toBe(false);
  });

  it("should not display separator when only message is provided", () => {
    const wrapper = mount(NotificationItem, {
      props: {
        notification: {
          id: "testId",
          type: "info",
          message: "This is a test notification",
          timestamp: Date.now(),
        },
      },
    });
    expect(wrapper.find(".separator").exists()).toBe(false);
  });
});
