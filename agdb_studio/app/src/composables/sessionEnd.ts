import type { UnauthorizedReason } from "@agdb-studio/api/src/api";
import { useAuth } from "@agdb-studio/auth/src/auth";
import { useAccount } from "@agdb-studio/auth/src/account";
import { getRouter } from "@agdb-studio/router/src/router";
import {
  markSessionExpired,
  rememberRedirect,
} from "@agdb-studio/router/src/loginRedirect";
import { useQueryStore } from "@agdb-studio/query/src/composables/queryStore";
import useModal from "@agdb-studio/common/src/composables/modal/modal";
import { clearNotifications } from "@agdb-studio/notification/src/composables/notificationStore";

/**
 * Goes to the login page when the session ends. A session the server ended
 * remembers the page to return to and says why; a logout does neither. When
 * it ends during a navigation, the router's guard then remembers the page
 * being opened instead, and its own redirect to login wins over this one. The
 * queries, notifications and any open dialog are cleared either way: the
 * next user must not see them.
 */
export const onSessionEnd = (reason: UnauthorizedReason): void => {
  const { logout } = useAuth();
  // Read before logging out clears it.
  const user = useAccount().username.value;
  void logout(false, false);
  useQueryStore().clearQueries();
  useModal().closeModal();
  clearNotifications();
  let router;
  try {
    router = getRouter();
  } catch {
    // Router not created yet (during the initial client connection).
    return;
  }
  const current = router.currentRoute.value;
  if (current.name === "login") return;
  if (reason === "expired") {
    rememberRedirect(current.fullPath, user);
    markSessionExpired();
  }
  router.push({ name: "login" }).catch(() => {
    // Navigation cancelled or duplicated: acceptable.
  });
};
