import { lastApiError, lastConnectionError } from "@agdb-studio/api/src/api";
import {
  addNotification,
  newNotifications,
} from "@agdb-studio/notification/src/composables/notificationStore";
import { watch } from "vue";

/**
 * A server or network error again within this time is not shown again,
 * also after it was dismissed: status polls would bring it back every few
 * seconds while the server is down.
 */
export const REPEAT_WINDOW_MS = 60_000;

/** Network failures reach the client without a status, or as 500s whose text is the fetch error. */
const isNetworkFailure = (description: string): boolean =>
  /failed to fetch|networkerror|load failed|fetch failed/i.test(description);

export const errorTitle = (
  status: number | undefined,
  description: string,
): string => {
  if (status === undefined || isNetworkFailure(description))
    return "Can't reach the server";
  if (status === 403) return "Not allowed";
  if (status === 404) return "Not found";
  if (status === 409) return "Already exists";
  if (status >= 500) return `Server error (${status})`;
  return `Request failed (${status})`;
};

export const setupApiNotifications = (): void => {
  let lastKey = "";
  let lastAt = -Infinity;

  watch(lastApiError, (error) => {
    if (!error) {
      return;
    }
    const title = errorTitle(error.status, error.description);
    // The same error still on screen says it already.
    const shown = newNotifications.value.some(
      (item) => item.title === title && item.message === error.description,
    );
    const key = `${error.status}:${error.description}`;
    const now = Date.now();
    // A repeated request error (e.g. a form sent again) is news each time.
    const serverDown =
      error.status === undefined ||
      error.status >= 500 ||
      isNetworkFailure(error.description);
    const recent =
      serverDown && key === lastKey && now - lastAt < REPEAT_WINDOW_MS;
    if (shown || recent) return;
    lastKey = key;
    lastAt = now;

    addNotification({ type: "error", title, message: error.description });
  });

  watch(lastConnectionError, (errorMessage) => {
    if (!errorMessage) {
      return;
    }

    addNotification({
      type: "error",
      title: "Connection error",
      message: errorMessage,
    });
  });
};
