import { beforeEach, describe, expect, it, vi } from "vitest";
import { nextTick, ref, type Ref } from "vue";

type ApiError = {
  status: number | undefined;
  description: string;
};

describe("setupApiNotifications", () => {
  let addNotification: ReturnType<typeof vi.fn>;
  let newNotifications: Ref<{ title: string; message?: string }[]>;
  let lastApiError: Ref<ApiError | undefined>;
  let lastConnectionError: Ref<string | undefined>;
  let setupApiNotifications: () => void;

  beforeEach(async () => {
    vi.resetModules();

    newNotifications = ref([]);
    addNotification = vi.fn();
    lastApiError = ref<ApiError | undefined>(undefined);
    lastConnectionError = ref<string | undefined>(undefined);

    vi.doMock("@agdb-studio/api/src/api", () => {
      return {
        lastApiError,
        lastConnectionError,
      };
    });

    vi.doMock(
      "@agdb-studio/notification/src/composables/notificationStore",
      () => {
        return {
          addNotification,
          newNotifications,
        };
      },
    );

    ({ setupApiNotifications } = await import("./apiNotifications"));
    setupApiNotifications();
  });

  it("shows the status and the description of the error", async () => {
    lastApiError.value = { status: 400, description: "invalid payload" };

    await nextTick();

    expect(addNotification).toHaveBeenCalledWith({
      type: "error",
      title: "Request failed (400)",
      message: "invalid payload",
    });
  });

  it("shows final connection failure notification", async () => {
    lastConnectionError.value = "Connection attempt 20 failed.";

    await nextTick();

    expect(addNotification).toHaveBeenCalledWith({
      type: "error",
      title: "Connection error",
      message: "Connection attempt 20 failed.",
    });
  });

  it("does not notify when both signals are empty", async () => {
    await nextTick();
    expect(addNotification).not.toHaveBeenCalled();
  });

  it("does not notify when api error is cleared", async () => {
    lastApiError.value = { status: 500, description: "temporary failure" };
    await nextTick();
    expect(addNotification).toHaveBeenCalledTimes(1);

    lastApiError.value = undefined;
    await nextTick();

    expect(addNotification).toHaveBeenCalledTimes(1);
  });

  it("does not notify when connection error is cleared", async () => {
    lastConnectionError.value = "Connection attempt 1 failed.";
    await nextTick();
    expect(addNotification).toHaveBeenCalledTimes(1);

    lastConnectionError.value = undefined;
    await nextTick();

    expect(addNotification).toHaveBeenCalledTimes(1);
  });
  it("names errors by what happened", async () => {
    const { errorTitle } = await import("./apiNotifications");
    expect(errorTitle(500, "TypeError: Failed to fetch")).toBe(
      "Can't reach the server",
    );
    expect(errorTitle(undefined, "connection refused")).toBe(
      "Can't reach the server",
    );
    expect(errorTitle(403, "")).toBe("Not allowed");
    expect(errorTitle(404, "")).toBe("Not found");
    expect(errorTitle(409, "")).toBe("Already exists");
    expect(errorTitle(502, "")).toBe("Server error (502)");
  });

  it("does not repeat a shown error, nor a server error within a minute", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(0);
    // Still on screen: not shown again.
    newNotifications.value = [{ title: "Not found", message: "gone" }];
    lastApiError.value = { status: 404, description: "gone" };
    await nextTick();
    expect(addNotification).not.toHaveBeenCalled();

    // Dismissed: a request error shows each time it happens.
    newNotifications.value = [];
    lastApiError.value = { status: 404, description: "gone" };
    await nextTick();
    lastApiError.value = { status: 404, description: "gone" };
    await nextTick();
    expect(addNotification).toHaveBeenCalledTimes(2);

    // A server error (e.g. from status polls) waits a minute, even dismissed.
    lastApiError.value = { status: 500, description: "down" };
    await nextTick();
    lastApiError.value = { status: 500, description: "down" };
    await nextTick();
    expect(addNotification).toHaveBeenCalledTimes(3);
    vi.setSystemTime(61_000);
    lastApiError.value = { status: 500, description: "down" };
    await nextTick();
    expect(addNotification).toHaveBeenCalledTimes(4);

    // So does a request that got no response.
    lastApiError.value = { status: undefined, description: "refused" };
    await nextTick();
    lastApiError.value = { status: undefined, description: "refused" };
    await nextTick();
    expect(addNotification).toHaveBeenCalledTimes(5);
    vi.useRealTimers();
  });
});
