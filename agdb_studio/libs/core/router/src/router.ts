import { useAccount } from "@agdb-studio/auth/src/account";
import { useAuth } from "@agdb-studio/auth/src/auth";
import { createLogger } from "@agdb-studio/utils/src/logger/logger";
import { rememberRedirect } from "./loginRedirect";
import {
  createRouter as createRouterVue,
  type RouteLocationNormalizedGeneric,
  type Router,
  type RouterOptions,
} from "vue-router";

const { isLoggedIn } = useAuth();
const { admin, fetchUserStatus } = useAccount();

let router: Router | undefined = undefined;

const logger = createLogger("Router");

/** Why an admin page was not opened: not an admin, or it could not be checked. */
export type AdminDenied = "not-admin" | "unchecked";
let onAdminDenied: ((reason: AdminDenied) => void) | undefined;

/** Tells the user why an admin page sent them to the start page. */
export const setOnAdminDenied = (
  handler: ((reason: AdminDenied) => void) | undefined,
): void => {
  onAdminDenied = handler;
};

export const beforeEach = async (to: RouteLocationNormalizedGeneric) => {
  let statusFailed = false;
  if (to.name !== "login") {
    try {
      await fetchUserStatus();
    } catch {
      // 401s handled by the error interceptor
      statusFailed = true;
    }
  }

  if (!isLoggedIn.value) {
    if (to.name !== "login") {
      // Not in the URL: the logged-out login page must not show where to.
      rememberRedirect(to.fullPath);
      return { name: "login" };
    }
    return;
  }

  if (to.meta.requiresAdmin) {
    logger.debug(
      "Checking admin status for route:",
      to.fullPath,
      "Admin status:",
      admin.value,
    );
    if (!admin.value) {
      onAdminDenied?.(statusFailed ? "unchecked" : "not-admin");
      return { name: "home" };
    }
    return;
  }

  if (to.name === "login") {
    return { name: "home" };
  }
};

export const createRouter = (options: RouterOptions): Router => {
  router = createRouterVue(options);

  router.beforeEach(beforeEach);
  return router;
};

export const clearRouter = (): void => {
  if (router) {
    router = undefined;
  }
};

export const getRouter = (): Router => {
  if (!router) {
    throw new Error("Router not created yet. Call createRouter first.");
  }
  return router;
};
