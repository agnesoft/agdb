import { checkClient, client } from "@agdb-studio/api/src/api";
import { useAccount } from "@agdb-studio/auth/src/account";
import { useAuth } from "@agdb-studio/auth/src/auth";
import { useContentInputs } from "@agdb-studio/common/src/composables/content/inputs";
import { buildSessionContent } from "@agdb-studio/common/src/composables/content/sessionContent";
import type {
  Action,
  Content,
} from "@agdb-studio/common/src/composables/content/types";
import {
  convertArrayOfStringsToContent,
  EMPHASIZED_CLASSNAME,
} from "@agdb-studio/common/src/composables/content/utils";
import { KEY_MODAL } from "@agdb-studio/common/src/composables/modal/constants";
import useModal from "@agdb-studio/common/src/composables/modal/modal";
import { getRouter } from "@agdb-studio/router/src/router";
import { addNotification } from "@agdb-studio/notification/src/composables/notificationStore";
import {
  formatAgent,
  formatTimestamp,
} from "@agdb-studio/utils/src/format/format";
import { computed } from "vue";
import type { UserSession } from "@agnesoft/agdb_api";
import { useAdmin } from "./admin";
import { THEME_PREFERENCES, useTheme, type ThemePreference } from "./theme";

const { logoutSession, isLoggedIn } = useAuth();
const { sessions, fetchUserStatus } = useAccount();
const { openModal, modal } = useModal();
const { getInputValue } = useContentInputs();

export const USER_VIEW_KEY = "user-view";
export const ADMIN_VIEW_KEY = "admin";
export const SESSIONS_KEY = "sessions";
export const CHANGE_PASSWORD_KEY = "change-password";
export const LOGOUT_KEY = "logout";
export const THEME_KEY = "theme";

const THEME_LABELS: Record<ThemePreference, string> = {
  system: "System",
  light: "Light",
  dark: "Dark",
};

const adminActions: Action<undefined>[] = [
  {
    key: USER_VIEW_KEY,
    label: "User View",
    action: () => {
      getRouter().push({ name: "home" });
      return true;
    },
  },
];

const toAdminView: Action<undefined>[] = [
  {
    key: ADMIN_VIEW_KEY,
    label: "Admin View",
    action: () => {
      getRouter().push({ name: "admin" });
      return true;
    },
  },
];

/**
 * Asks before ending one session: it could be the one of this browser, which
 * then has to log in again. Goes back to the session list afterwards.
 */
const confirmSessionLogout = (session: UserSession, back: () => void): void => {
  openModal({
    header: "Log out session",
    content: [
      {
        paragraph: [
          { text: "Log out the session of " },
          { text: formatAgent(session.agent), className: EMPHASIZED_CLASSNAME },
          { text: `, started ${formatTimestamp(session.created)}?` },
        ],
      },
      ...convertArrayOfStringsToContent([
        "If it is this browser's session, you will have to log in again.",
      ]),
    ],
    onConfirm: async () => {
      await logoutSession(true, session.session);
      await fetchUserStatus().catch(() => {});
      // It was this browser's session: the list must not outlive it.
      if (!isLoggedIn.value) return true;
      back();
      // The list replaced this dialog: keep it open.
      return false;
    },
  });
};

/** The sessions dialog's header; it tells whether that dialog is still open. */
const SESSIONS_HEADER = "Active Sessions";

const accountActions: Action<undefined>[] = [
  {
    key: SESSIONS_KEY,
    label: "Sessions",
    action: () => {
      const openSessions = (): void => {
        const sessionList = sessions.value;
        const onLogout =
          sessionList.length > 0
            ? (rowIndex: number): void => {
                const session = sessionList[rowIndex];
                if (session) confirmSessionLogout(session, openSessions);
              }
            : undefined;
        openModal({
          header: SESSIONS_HEADER,
          content: buildSessionContent(sessionList, onLogout),
          wide: true,
        });
      };
      // Opened at once from the sessions loaded with the page, then refreshed.
      openSessions();
      fetchUserStatus().then(
        () => {
          if (modal.header === SESSIONS_HEADER) openSessions();
        },
        () => {},
      );
      return true;
    },
  },
  {
    key: CHANGE_PASSWORD_KEY,
    label: "Change password",
    action: () => {
      openModal({
        header: "Change password",
        content: [
          {
            input: {
              type: "password",
              label: "Current password",
              key: "currentPassword",
              required: true,
              autofocus: true,
              autocomplete: "current-password",
            },
          },
          {
            input: {
              type: "password",
              label: "New password",
              key: "newPassword",
              required: true,
              autocomplete: "new-password",
              rules: [
                (value: string) => {
                  if (value.length < 8) {
                    return "Password must be at least 8 characters long";
                  }
                  return undefined;
                },
              ],
            },
          },
          {
            input: {
              type: "password",
              label: "Confirm new password",
              key: "confirmNewPassword",
              required: true,
              autocomplete: "new-password",
              rules: [
                (value: string) => {
                  if (
                    value !== getInputValue<string>(KEY_MODAL, "newPassword")
                  ) {
                    return "Passwords do not match";
                  }
                  return undefined;
                },
              ],
            },
          },
        ],
        onConfirm: async () => {
          const currentPassword = getInputValue<string>(
            KEY_MODAL,
            "currentPassword",
          );
          const newPassword = getInputValue<string>(KEY_MODAL, "newPassword");
          const confirmNewPassword = getInputValue(
            KEY_MODAL,
            "confirmNewPassword",
          );
          if (newPassword !== confirmNewPassword) {
            // The field rules say so; this only guards the request.
            return false;
          }
          checkClient(client);
          await client.value.user_change_password({
            old_password: currentPassword,
            new_password: newPassword,
          });
          addNotification({ type: "success", title: "Password changed" });
          return true;
        },
      });
      return true;
    },
  },
];

const sessionIds = (): string =>
  sessions.value.map((session) => session.session).join(",");

const LOGOUT_HEADER = "Log out";

const openLogout = (): void => {
  const sessionList = sessions.value;
  const content: Content[] = [
    ...convertArrayOfStringsToContent(["Are you sure you want to log out?"]),
  ];

  if (sessionList.length > 1) {
    content.push({
      input: {
        type: "select",
        label: "Session",
        key: "session",
        options: [
          { value: "", label: "Current session" },
          { value: "all", label: "All sessions" },
          { value: "others", label: "Other sessions" },
          ...sessionList.map((s) => ({
            value: s.session,
            label: `${formatAgent(s.agent)} — ${formatTimestamp(s.created)}`,
          })),
        ],
        value: "",
      },
    });
  }

  content.push({
    input: {
      type: "checkbox",
      label: "Log out on all nodes in the cluster",
      key: "cluster",
      value: true,
    },
  });

  openModal({
    header: LOGOUT_HEADER,
    content,
    onConfirm: async () => {
      const cluster = !!getInputValue<string>(KEY_MODAL, "cluster");
      const sessionId =
        getInputValue<string>(KEY_MODAL, "session")?.toString() || "";

      if (!sessionId || sessionId === "all") {
        await logoutSession(cluster, sessionId || undefined);
        return true;
      }

      await logoutSession(cluster, sessionId);
      await fetchUserStatus().catch(() => {});
      return true;
    },
  });
};

const logoutAction: Action<undefined> = {
  key: LOGOUT_KEY,
  label: "Log out",
  action: () => {
    // Opened at once from the sessions loaded with the page, then refreshed
    // if they changed meanwhile.
    const shown = sessionIds();
    openLogout();
    fetchUserStatus().then(
      () => {
        if (modal.header === LOGOUT_HEADER && sessionIds() !== shown) {
          openLogout();
        }
      },
      () => {},
    );
    return true;
  },
};

/** The theme choice, with the current one checked. */
const themeAction = (): Action<undefined> => {
  const { preference, setThemePreference } = useTheme();
  return {
    key: THEME_KEY,
    label: "Theme",
    actions: THEME_PREFERENCES.map((value) => ({
      key: `${THEME_KEY}-${value}`,
      label: THEME_LABELS[value],
      checked: preference.value === value,
      action: () => {
        setThemePreference(value);
        return true;
      },
    })),
  };
};

export const useUserActions = () => {
  const { isAdmin, isAdminView } = useAdmin();
  const actions = computed<Action<undefined>[]>(() => {
    return [
      ...(isAdmin.value
        ? !isAdminView.value
          ? toAdminView
          : adminActions
        : []),
      ...accountActions,
      themeAction(),
      logoutAction,
    ];
  });

  return {
    actions,
  };
};
