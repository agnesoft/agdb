import type { RouteLocationNormalizedGeneric, Router } from "vue-router";

const APP_NAME = "Agdb Studio";

type Route = Pick<RouteLocationNormalizedGeneric, "name" | "params">;

const param = (route: Route, key: string): string => {
  const value = route.params[key];
  return Array.isArray(value) ? value.join("/") : (value ?? "");
};

const queryTitle = (route: Route) =>
  `${param(route, "owner")}/${param(route, "db")} · Query`;
const dashboardTitle = (route: Route) =>
  `${param(route, "owner")}/${param(route, "name")} · Dashboard`;

/** What each page is called in the browser tab and history. */
const TITLES: Partial<Record<string, (route: Route) => string>> = {
  login: () => "Log in",
  db: () => "Databases",
  query: queryTitle,
  dashboards: () => "Dashboards",
  dashboard: dashboardTitle,
  admin: () => "Server status · Admin",
  "admin-users": () => "Users · Admin",
  "admin-db": () => "Databases · Admin",
  "admin-query": queryTitle,
  "admin-dashboards": () => "Dashboards · Admin",
  "admin-dashboard": dashboardTitle,
  "not-found": () => "Page not found",
};

export const pageTitle = (route: Route): string => {
  const page = TITLES[String(route.name)]?.(route);
  return page ? `${page} – ${APP_NAME}` : APP_NAME;
};

/** Names the browser tab after the page shown. */
export const setupPageTitle = (router: Router): void => {
  router.afterEach((to) => {
    document.title = pageTitle(to);
  });
};
