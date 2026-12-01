import { vi, describe, it, beforeEach, expect } from "vitest";
import type {
  ActionProps,
  Content,
  Input,
} from "@agdb-studio/common/src/composables/content/types";
import { useContentInputs } from "@agdb-studio/common/src/composables/content/inputs";
import { KEY_MODAL } from "@agdb-studio/common/src/composables/modal/constants";
import { flushPromises } from "@vue/test-utils";

const {
  isAdmin,
  isAdminView,
  pushMock,
  openModal,
  modal,
  sessions,
  fetchUserStatus,
  logoutSession,
} = vi.hoisted(() => {
  const modal = { header: "" };
  return {
    isAdmin: { value: true },
    isAdminView: { value: false },
    pushMock: vi.fn(),
    modal,
    openModal: vi.fn(),
    fetchUserStatus: vi.fn().mockResolvedValue(undefined),
    logoutSession: vi.fn().mockResolvedValue(undefined),
    sessions: {
      value: [
        {
          agent: "browser",
          created: 1000,
          expires_at: 2000,
          session: "s1",
        },
        {
          agent: "cli",
          created: 1100,
          expires_at: 2100,
          session: "s2",
        },
      ],
    },
  };
});

vi.mock("./admin", () => {
  return {
    useAdmin: vi.fn().mockReturnValue({
      isAdmin,
      isAdminView,
    }),
  };
});

const loggedIn = vi.hoisted(() => ({ value: true }));
vi.mock("@agdb-studio/auth/src/auth", () => {
  return {
    useAuth: vi.fn().mockReturnValue({
      logoutSession,
      isLoggedIn: loggedIn,
    }),
  };
});

vi.mock("@agdb-studio/auth/src/account", () => {
  return {
    useAccount: vi.fn().mockReturnValue({
      sessions,
      fetchUserStatus,
    }),
  };
});

vi.mock("@agdb-studio/common/src/composables/modal/modal", () => ({
  default: () => ({ openModal, modal }),
}));

vi.mock("@agdb-studio/router/src/router", () => {
  return {
    getRouter: vi.fn().mockReturnValue({
      push: pushMock,
    }),
  };
});

const {
  useUserActions,
  ADMIN_VIEW_KEY,
  USER_VIEW_KEY,
  SESSIONS_KEY,
  CHANGE_PASSWORD_KEY,
  LOGOUT_KEY,
  THEME_KEY,
} = await import("./profileActions");
const { useTheme } = await import("./theme");

describe("profileActions.ts", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });
  it("returns the profile actions when admin in user screen", () => {
    isAdmin.value = true;
    isAdminView.value = false;
    const { actions } = useUserActions();
    expect(actions.value.length).toBe(5);
    expect(actions.value.some((action) => action.key === ADMIN_VIEW_KEY)).toBe(
      true,
    );
    expect(actions.value.some((action) => action.key === USER_VIEW_KEY)).toBe(
      false,
    );
    expect(actions.value.some((action) => action.key === SESSIONS_KEY)).toBe(
      true,
    );
    expect(
      actions.value.some((action) => action.key === CHANGE_PASSWORD_KEY),
    ).toBe(true);
    expect(actions.value.some((action) => action.key === LOGOUT_KEY)).toBe(
      true,
    );
  });

  it("returns the profile actions when admin in admin screen", () => {
    isAdmin.value = true;
    isAdminView.value = true;
    const { actions } = useUserActions();
    expect(actions.value.length).toBe(5);
    expect(actions.value.some((action) => action.key === ADMIN_VIEW_KEY)).toBe(
      false,
    );
    expect(actions.value.some((action) => action.key === USER_VIEW_KEY)).toBe(
      true,
    );
    expect(actions.value.some((action) => action.key === SESSIONS_KEY)).toBe(
      true,
    );
    expect(
      actions.value.some((action) => action.key === CHANGE_PASSWORD_KEY),
    ).toBe(true);
    expect(actions.value.some((action) => action.key === LOGOUT_KEY)).toBe(
      true,
    );
  });

  it("returns the profile actions when not admin in user screen", () => {
    isAdmin.value = false;
    isAdminView.value = false;
    const { actions } = useUserActions();
    expect(actions.value.length).toBe(4);
    expect(actions.value.some((action) => action.key === ADMIN_VIEW_KEY)).toBe(
      false,
    );
    expect(actions.value.some((action) => action.key === USER_VIEW_KEY)).toBe(
      false,
    );
    expect(actions.value.some((action) => action.key === SESSIONS_KEY)).toBe(
      true,
    );
    expect(
      actions.value.some((action) => action.key === CHANGE_PASSWORD_KEY),
    ).toBe(true);
    expect(actions.value.some((action) => action.key === LOGOUT_KEY)).toBe(
      true,
    );
  });

  it("links to the user view", () => {
    isAdmin.value = true;
    isAdminView.value = true;
    const { actions } = useUserActions();
    actions.value
      .find((action) => action.key === USER_VIEW_KEY)
      ?.action?.({} as ActionProps<undefined>);
    expect(pushMock).toHaveBeenCalledWith({ name: "home" });
  });

  it("links to the admin view", () => {
    isAdmin.value = true;
    isAdminView.value = false;
    const { actions } = useUserActions();
    actions.value
      .find((action) => action.key === ADMIN_VIEW_KEY)
      ?.action?.({} as ActionProps<undefined>);
    expect(pushMock).toHaveBeenCalledWith({ name: "admin" });
  });

  it("opens sessions modal at once, then refreshes it", async () => {
    let refreshed!: () => void;
    fetchUserStatus.mockReturnValueOnce(
      new Promise<void>((r) => (refreshed = r)),
    );
    const { actions } = useUserActions();
    actions.value
      .find((action) => action.key === SESSIONS_KEY)
      ?.action?.({} as ActionProps<undefined>);
    // Not waiting for the request.
    expect(openModal).toHaveBeenCalledTimes(1);
    expect(openModal).toHaveBeenCalledWith(
      expect.objectContaining({
        header: "Active Sessions",
        wide: true,
      }),
    );
    const content = openModal.mock.calls[0]?.[0]?.content;
    expect(content).toHaveLength(1);
    expect(content[0]?.table?.headers).toEqual(["Agent", "Created", "Expires"]);
    expect(content[0]?.table?.rows).toHaveLength(2);
    expect(content[0]?.table?.rowActions).toHaveLength(1);
    expect(content[0]?.table?.rowActions[0]?.label).toBe("Log out");

    refreshed();
    await flushPromises();
    expect(openModal).toHaveBeenCalledTimes(2);
  });

  it("does not reopen sessions closed before the refresh", async () => {
    let refreshed!: () => void;
    fetchUserStatus.mockReturnValueOnce(
      new Promise<void>((r) => (refreshed = r)),
    );
    const { actions } = useUserActions();
    actions.value
      .find((action) => action.key === SESSIONS_KEY)
      ?.action?.({} as ActionProps<undefined>);
    modal.header = "";
    refreshed();
    await flushPromises();
    expect(openModal).toHaveBeenCalledTimes(1);
  });

  it("ignores a failed refresh of the sessions", async () => {
    fetchUserStatus.mockRejectedValueOnce(new Error("fail"));
    const { actions } = useUserActions();
    actions.value
      .find((action) => action.key === SESSIONS_KEY)
      ?.action?.({} as ActionProps<undefined>);
    await flushPromises();
    expect(openModal).toHaveBeenCalledTimes(1);
  });

  let lastSessionsModal: { content: Content[] } | undefined;
  beforeEach(() => {
    lastSessionsModal = undefined;
    openModal.mockImplementation((props) => {
      modal.header = props.header;
      if (props.header === "Active Sessions") {
        lastSessionsModal = props as unknown as { content: Content[] };
      }
    });
  });

  /** Opens the sessions list and clicks Log out on `row`: returns the confirmation. */
  const openRowLogout = async (row: number) => {
    const { actions } = useUserActions();
    actions.value
      .find((action) => action.key === SESSIONS_KEY)
      ?.action?.({} as ActionProps<undefined>);
    await flushPromises();
    openModal.mockClear();
    lastSessionsModal?.content[0]?.table?.rowActions?.[0]?.onClick(row);
    return openModal.mock.calls[0]?.[0];
  };

  it("asks before logging out a session, then goes back to the list", async () => {
    const confirm = await openRowLogout(1);
    expect(confirm.header).toBe("Log out session");
    expect(logoutSession).not.toHaveBeenCalled();

    const keepOpen = await confirm.onConfirm();
    expect(logoutSession).toHaveBeenCalledWith(true, "s2");
    expect(fetchUserStatus).toHaveBeenCalled();
    // The list replaced the confirmation: it must stay open.
    expect(keepOpen).toBe(false);
    expect(modal.header).toBe("Active Sessions");
  });

  it("closes instead of showing the list when this browser's session ended", async () => {
    const confirm = await openRowLogout(0);
    openModal.mockClear();
    logoutSession.mockImplementationOnce(async () => {
      loggedIn.value = false;
    });
    expect(await confirm.onConfirm()).toBe(true);
    expect(openModal).not.toHaveBeenCalled();
    loggedIn.value = true;
  });

  it("goes back to the list even when refreshing the sessions fails", async () => {
    const confirm = await openRowLogout(0);
    fetchUserStatus.mockRejectedValueOnce(new Error("fail"));
    await confirm.onConfirm();
    expect(logoutSession).toHaveBeenCalledWith(true, "s1");
    expect(modal.header).toBe("Active Sessions");
  });

  it("ignores out-of-range index in sessions modal row logout", async () => {
    const { actions } = useUserActions();
    await actions.value
      .find((action) => action.key === SESSIONS_KEY)
      ?.action?.({} as ActionProps<undefined>);
    const content = openModal.mock.calls[0]?.[0]?.content;
    const onLogout = content[0]?.table?.rowActions[0]?.onClick;
    await onLogout?.(99);
    expect(logoutSession).not.toHaveBeenCalled();
  });

  it("shows no sessions message when empty", async () => {
    sessions.value = [];
    const { actions } = useUserActions();
    await actions.value
      .find((action) => action.key === SESSIONS_KEY)
      ?.action?.({} as ActionProps<undefined>);
    const content = openModal.mock.calls[0]?.[0]?.content;
    expect(content).toHaveLength(1);
    expect(content[0]?.paragraph?.[0]?.text).toBe("No active sessions.");
    sessions.value = [
      { agent: "browser", created: 1000, expires_at: 2000, session: "s1" },
      { agent: "cli", created: 1100, expires_at: 2100, session: "s2" },
    ];
  });

  describe("logout with session management", () => {
    const { addInput, setInputValue, clearAllInputs } = useContentInputs();

    const clusterInput: Input = {
      type: "checkbox",
      label: "Cluster",
      key: "cluster",
    };

    const sessionInput: Input = {
      type: "select",
      label: "Session",
      key: "session",
    };

    beforeEach(() => {
      clearAllInputs();
      sessions.value = [
        { agent: "browser", created: 1000, expires_at: 2000, session: "s1" },
        { agent: "cli", created: 1100, expires_at: 2100, session: "s2" },
      ];
    });

    it("shows the session selector at once when there are several sessions", async () => {
      const { actions } = useUserActions();
      await actions.value
        .find((action) => action.key === LOGOUT_KEY)
        ?.action?.({} as ActionProps<undefined>);
      // Opened from the loaded sessions, without waiting for the refresh.
      expect(openModal).toHaveBeenCalledTimes(1);
      const content = openModal.mock.calls[0]?.[0]?.content;
      const selectContent = content?.find(
        (c: { input?: { key: string } }) => c.input?.key === "session",
      );
      expect(selectContent).toBeDefined();
      expect(selectContent?.input?.options).toHaveLength(5);
      expect(selectContent?.input?.options[0]?.label).toBe("Current session");
      expect(selectContent?.input?.options[1]?.label).toBe("All sessions");
      expect(selectContent?.input?.options[2]?.label).toBe("Other sessions");
      expect(selectContent?.input?.options[3]?.label).toContain("browser");
      expect(selectContent?.input?.options[4]?.label).toContain("cli");
    });

    it("refreshes the open dialog when the sessions changed meanwhile", async () => {
      openModal.mockImplementation((props) => {
        modal.header = props.header;
      });
      const refresh = (change: () => void) => {
        let refreshed!: () => void;
        fetchUserStatus.mockReturnValueOnce(
          new Promise<void>((resolve) => (refreshed = resolve)),
        );
        actions.value
          .find((action) => action.key === LOGOUT_KEY)
          ?.action?.({} as ActionProps<undefined>);
        change();
        refreshed();
        return flushPromises();
      };
      const { actions } = useUserActions();
      // Unchanged: kept, so a choice already made stays.
      await refresh(() => {});
      expect(openModal).toHaveBeenCalledTimes(1);
      // Closed meanwhile: not opened again.
      await refresh(() => {
        sessions.value = [...sessions.value.slice(0, 1)];
        modal.header = "";
      });
      expect(openModal).toHaveBeenCalledTimes(2);
      await refresh(() => {
        sessions.value = [
          ...sessions.value,
          { agent: "cli", created: 1200, expires_at: 2200, session: "s3" },
        ];
      });
      expect(openModal).toHaveBeenCalledTimes(4);
      const select = openModal.mock.calls[3]?.[0]?.content?.find(
        (c: { input?: { key: string } }) => c.input?.key === "session",
      );
      expect(select?.input?.options).toHaveLength(5);
    });

    it("keeps the dialog when refreshing the sessions fails", async () => {
      fetchUserStatus.mockRejectedValueOnce(new Error("fail"));
      const { actions } = useUserActions();
      actions.value
        .find((action) => action.key === LOGOUT_KEY)
        ?.action?.({} as ActionProps<undefined>);
      await flushPromises();
      expect(openModal).toHaveBeenCalledTimes(1);
    });

    it("omits session selector when single session", async () => {
      sessions.value = [
        { agent: "browser", created: 1000, expires_at: 2000, session: "s1" },
      ];
      const { actions } = useUserActions();
      await actions.value
        .find((action) => action.key === LOGOUT_KEY)
        ?.action?.({} as ActionProps<undefined>);
      const content = openModal.mock.calls[0]?.[0]?.content;
      const selectContent = content?.find(
        (c: { input?: { key: string } }) => c.input?.key === "session",
      );
      expect(selectContent).toBeUndefined();
    });

    it("logs out current session by default", async () => {
      addInput(KEY_MODAL, clusterInput);
      setInputValue(KEY_MODAL, clusterInput.key, false);
      addInput(KEY_MODAL, sessionInput);
      setInputValue(KEY_MODAL, sessionInput.key, "");

      const { actions } = useUserActions();
      await actions.value
        .find((action) => action.key === LOGOUT_KEY)
        ?.action?.({} as ActionProps<undefined>);

      const onConfirm = openModal.mock.calls[0]?.[0]?.onConfirm;
      await onConfirm?.();
      expect(logoutSession).toHaveBeenCalledWith(false, undefined);
    });

    it("logs out all sessions", async () => {
      addInput(KEY_MODAL, clusterInput);
      setInputValue(KEY_MODAL, clusterInput.key, true);
      addInput(KEY_MODAL, sessionInput);
      setInputValue(KEY_MODAL, sessionInput.key, "all");

      const { actions } = useUserActions();
      await actions.value
        .find((action) => action.key === LOGOUT_KEY)
        ?.action?.({} as ActionProps<undefined>);

      const onConfirm = openModal.mock.calls[0]?.[0]?.onConfirm;
      await onConfirm?.();
      expect(logoutSession).toHaveBeenCalledWith(true, "all");
    });

    it("logs out other sessions without ending current session", async () => {
      addInput(KEY_MODAL, clusterInput);
      setInputValue(KEY_MODAL, clusterInput.key, false);
      addInput(KEY_MODAL, sessionInput);
      setInputValue(KEY_MODAL, sessionInput.key, "others");

      const { actions } = useUserActions();
      await actions.value
        .find((action) => action.key === LOGOUT_KEY)
        ?.action?.({} as ActionProps<undefined>);

      const onConfirm = openModal.mock.calls[0]?.[0]?.onConfirm;
      await onConfirm?.();
      expect(logoutSession).toHaveBeenCalledWith(false, "others");
      expect(fetchUserStatus).toHaveBeenCalledTimes(2);
    });

    it("logs out a specific session", async () => {
      addInput(KEY_MODAL, clusterInput);
      setInputValue(KEY_MODAL, clusterInput.key, false);
      addInput(KEY_MODAL, sessionInput);
      setInputValue(KEY_MODAL, sessionInput.key, "s2");

      const { actions } = useUserActions();
      await actions.value
        .find((action) => action.key === LOGOUT_KEY)
        ?.action?.({} as ActionProps<undefined>);

      const onConfirm = openModal.mock.calls[0]?.[0]?.onConfirm;
      await onConfirm?.();
      expect(logoutSession).toHaveBeenCalledWith(false, "s2");
      expect(fetchUserStatus).toHaveBeenCalledTimes(2);
    });

    it("logs out a specific session with cluster", async () => {
      addInput(KEY_MODAL, clusterInput);
      setInputValue(KEY_MODAL, clusterInput.key, true);
      addInput(KEY_MODAL, sessionInput);
      setInputValue(KEY_MODAL, sessionInput.key, "s1");

      const { actions } = useUserActions();
      await actions.value
        .find((action) => action.key === LOGOUT_KEY)
        ?.action?.({} as ActionProps<undefined>);

      const onConfirm = openModal.mock.calls[0]?.[0]?.onConfirm;
      await onConfirm?.();
      expect(logoutSession).toHaveBeenCalledWith(true, "s1");
    });

    it("handles fetchUserStatus failure after specific session logout", async () => {
      addInput(KEY_MODAL, clusterInput);
      setInputValue(KEY_MODAL, clusterInput.key, false);
      addInput(KEY_MODAL, sessionInput);
      setInputValue(KEY_MODAL, sessionInput.key, "s2");

      const { actions } = useUserActions();
      await actions.value
        .find((action) => action.key === LOGOUT_KEY)
        ?.action?.({} as ActionProps<undefined>);

      fetchUserStatus.mockRejectedValueOnce(new Error("fail"));
      const onConfirm = openModal.mock.calls[0]?.[0]?.onConfirm;
      const result = await onConfirm?.();
      expect(logoutSession).toHaveBeenCalledWith(false, "s2");
      expect(result).toBe(true);
    });
  });

  it("chooses the theme, with the current one checked", () => {
    const { actions } = useUserActions();
    const choices = () =>
      actions.value.find((action) => action.key === THEME_KEY)?.actions ?? [];
    expect(choices().map((c) => [c.label, c.checked])).toEqual([
      ["System", true],
      ["Light", false],
      ["Dark", false],
    ]);
    choices()[2]?.action?.({ event: new Event("click"), params: undefined });
    expect(useTheme().preference.value).toBe("dark");
    expect(choices().map((c) => c.checked)).toEqual([false, false, true]);
    useTheme().setThemePreference("system");
  });
});
