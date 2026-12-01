import { addNotification } from "@agdb-studio/notification/src/composables/notificationStore";
import type { AdminDenied } from "@agdb-studio/router/src/router";

/** Shown while the start page loads instead, so a little longer. */
const TIMEOUT_MS = 6000;

/** Tells the user why an admin page opened the start page instead. */
export const notifyAdminDenied = (reason: AdminDenied): void => {
  addNotification({
    timeout: TIMEOUT_MS,
    ...(reason === "unchecked"
      ? {
          type: "warning",
          title: "Could not check admin rights",
          message:
            "The server did not answer, so the admin page was not opened. Try again later.",
        }
      : {
          type: "warning",
          title: "Admins only",
          message: "That page is for server admins.",
        }),
  });
};
