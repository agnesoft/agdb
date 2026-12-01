import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  takeRedirect,
  takeSessionExpired,
} from "@agdb-studio/router/src/loginRedirect";

const { logout, clearQueries, router, routerState } = vi.hoisted(() => {
  const routerState = { created: true };
  return {
    logout: vi.fn(),
    clearQueries: vi.fn(),
    routerState,
    router: {
      currentRoute: {
        value: { name: "query" as string, fullPath: "/query/alice/main" },
      },
      push: vi.fn(() => Promise.resolve()),
    },
  };
});

vi.mock("@agdb-studio/auth/src/account", () => ({
  useAccount: () => ({ username: { value: "alice" } }),
}));
vi.mock("@agdb-studio/auth/src/auth", () => ({
  useAuth: () => ({ logout }),
}));
vi.mock("@agdb-studio/query/src/composables/queryStore", () => ({
  useQueryStore: () => ({ clearQueries }),
}));
const clearNotifications = vi.hoisted(() => vi.fn());
vi.mock("@agdb-studio/notification/src/composables/notificationStore", () => ({
  clearNotifications,
}));
const closeModal = vi.hoisted(() => vi.fn());
vi.mock("@agdb-studio/common/src/composables/modal/modal", () => ({
  default: () => ({ closeModal }),
}));
vi.mock("@agdb-studio/router/src/router", () => ({
  getRouter: () => {
    if (!routerState.created) throw new Error("no router");
    return router;
  },
}));

import { onSessionEnd } from "./sessionEnd";

describe("onSessionEnd", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    sessionStorage.clear();
    routerState.created = true;
    router.currentRoute.value = {
      name: "query",
      fullPath: "/query/alice/main",
    };
  });

  it("remembers the page and says the session expired", () => {
    onSessionEnd("expired");
    expect(logout).toHaveBeenCalledWith(false, false);
    expect(clearQueries).toHaveBeenCalled();
    expect(closeModal).toHaveBeenCalled();
    // The previous user's errors must not be read on the login page.
    expect(clearNotifications).toHaveBeenCalled();
    expect(router.push).toHaveBeenCalledWith({ name: "login" });
    // Only for the user whose session it was.
    expect(takeRedirect("alice")).toBe("/query/alice/main");
    expect(takeSessionExpired()).toBe(true);
  });

  it("does neither on a logout", () => {
    onSessionEnd("logout");
    expect(clearQueries).toHaveBeenCalled();
    expect(router.push).toHaveBeenCalledWith({ name: "login" });
    expect(takeRedirect("alice")).toBeUndefined();
    expect(takeSessionExpired()).toBe(false);
  });

  it("stays on the login page", () => {
    router.currentRoute.value = { name: "login", fullPath: "/login" };
    onSessionEnd("expired");
    expect(router.push).not.toHaveBeenCalled();
    expect(takeSessionExpired()).toBe(false);
  });

  it("ignores a cancelled navigation", async () => {
    router.push.mockReturnValueOnce(Promise.reject(new Error("cancelled")));
    expect(() => onSessionEnd("logout")).not.toThrow();
    await Promise.resolve();
  });

  it("does nothing more before the router exists", () => {
    routerState.created = false;
    onSessionEnd("expired");
    expect(logout).toHaveBeenCalled();
    expect(router.push).not.toHaveBeenCalled();
  });
});
