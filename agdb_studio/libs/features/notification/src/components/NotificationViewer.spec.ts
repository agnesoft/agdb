import { mount } from "@vue/test-utils";
import { describe, beforeEach, vi, it, expect } from "vitest";
import NotificationViewer from "./NotificationViewer.vue";
import * as notificationStore from "../composables/notificationStore";

const toggleViewerOpenedMock = vi.spyOn(
  notificationStore,
  "toggleViewerOpened",
);
const closeViewerMock = vi.spyOn(notificationStore, "closeViewer");
const clearNotificationsMock = vi.spyOn(
  notificationStore,
  "clearNotifications",
);
const testNotifications: notificationStore.AddNotificationProps[] = [
  {
    type: "info",
    title: "Test",
    message: "This is a test notification",
  },
  {
    type: "info",
    title: "Test2",
    message: "This is a test notification 2",
  },
];

describe("NotificationViewer", () => {
  beforeEach(() => {
    notificationStore.clearNotifications();
    vi.clearAllMocks();
  });
  it("should close viewer when close button is clicked", async () => {
    notificationStore.addNotification(
      testNotifications[0] as notificationStore.AddNotificationProps,
    );
    notificationStore.viewerOpened.value = true;
    const wrapper = mount(NotificationViewer);
    expect(closeViewerMock).not.toHaveBeenCalled();
    await wrapper.find(".button-close").trigger("click");
    expect(closeViewerMock).toHaveBeenCalled();
  });

  it("should clear notifications when clear button is clicked", async () => {
    notificationStore.addNotification(
      testNotifications[0] as notificationStore.AddNotificationProps,
    );
    notificationStore.viewerOpened.value = true;
    const wrapper = mount(NotificationViewer);
    await wrapper.find(".button-clear").trigger("click");
    await wrapper
      .find("[data-testid=notifications-clear-cancel]")
      .trigger("click");
    expect(clearNotificationsMock).not.toHaveBeenCalled();
    await wrapper.find(".button-clear").trigger("click");
    await wrapper
      .find("[data-testid=notifications-clear-confirm]")
      .trigger("click");
    expect(clearNotificationsMock).toHaveBeenCalled();
    expect(closeViewerMock).toHaveBeenCalled();
  });

  it("keeps the toasts while they are hovered or focused, and shows a few", async () => {
    vi.useFakeTimers();
    notificationStore.viewerOpened.value = false;
    for (let i = 0; i < 7; i++) {
      notificationStore.addNotification({ type: "info", title: `N${i}` });
    }
    const wrapper = mount(NotificationViewer);
    const flash = () => wrapper.find(".notification-flash .notifications");
    expect(flash().findAll("[data-testid=notification-item]")).toHaveLength(5);
    await flash().trigger("mouseenter");
    vi.advanceTimersByTime(5000);
    expect(notificationStore.newNotifications.value).toHaveLength(7);
    await flash().trigger("mouseleave");
    await flash().trigger("focusin");
    await flash().trigger("focusout");
    vi.advanceTimersByTime(3001);
    await wrapper.vm.$nextTick();
    expect(flash().exists()).toBe(false);
    vi.useRealTimers();
  });

  it("goes on hiding when the hovered toasts went away", async () => {
    vi.useFakeTimers();
    notificationStore.viewerOpened.value = false;
    notificationStore.addNotification({ type: "info", title: "A" });
    const wrapper = mount(NotificationViewer);
    await wrapper
      .find(".notification-flash .notifications")
      .trigger("mouseenter");
    notificationStore.viewerOpened.value = true;
    await wrapper.vm.$nextTick();
    notificationStore.viewerOpened.value = false;
    notificationStore.addNotification({ type: "info", title: "B" });
    vi.advanceTimersByTime(3001);
    expect(notificationStore.newNotifications.value).toHaveLength(0);
    vi.useRealTimers();
  });

  it("should toggle viewer when notification-button is clicked", async () => {
    notificationStore.addNotification(
      testNotifications[0] as notificationStore.AddNotificationProps,
    );
    notificationStore.viewerOpened.value = false;
    const wrapper = mount(NotificationViewer);
    expect(toggleViewerOpenedMock).not.toHaveBeenCalled();
    await wrapper.find(".notification-button").trigger("click");
    expect(toggleViewerOpenedMock).toHaveBeenCalled();
  });

  it("should display new notifications when viewer is closed", async () => {
    notificationStore.addNotification(
      testNotifications[0] as notificationStore.AddNotificationProps,
    );
    notificationStore.viewerOpened.value = false;
    const wrapper = mount(NotificationViewer);
    notificationStore.addNotification(
      testNotifications[1] as notificationStore.AddNotificationProps,
    );
    await wrapper.vm.$nextTick();
    expect(wrapper.find(".notification-flash").text()).toContain(
      "This is a test notification 2",
    );
  });

  it("shows new notifications in one live region, read once", async () => {
    notificationStore.viewerOpened.value = false;
    const wrapper = mount(NotificationViewer);
    const live = wrapper.find("[data-testid=notification-live]");
    expect(live.attributes("role")).toBe("status");
    expect(live.text()).toBe("");
    expect(wrapper.find(".notification-wrapper").classes()).toContain("empty");
    expect(wrapper.find(".notification-button").exists()).toBe(false);

    notificationStore.addNotification({ type: "success", title: "Saved" });
    notificationStore.addNotification({ type: "error", title: "Failed" });
    await wrapper.vm.$nextTick();
    expect(live.text()).toContain("Saved");
    expect(live.text()).toContain("Failed");
    // An alert inside the live region would be read twice; the listed
    // notifications are not announced when the panel opens either.
    expect(wrapper.findAll("[role=alert]")).toHaveLength(0);
  });

  it("says on the bell whether there is something unread", async () => {
    notificationStore.addNotification({ type: "info", title: "Hi" });
    const wrapper = mount(NotificationViewer);
    await wrapper.vm.$nextTick();
    const bell = wrapper.find(".notification-button");
    expect(bell.attributes("aria-label")).toBe(
      "Show notifications, some unread",
    );
    expect(bell.attributes("aria-expanded")).toBe("false");
    notificationStore.toggleViewerOpened();
    await wrapper.vm.$nextTick();
    expect(bell.attributes("aria-label")).toBe("Hide notifications");
    expect(bell.attributes("aria-expanded")).toBe("true");
  });
});
