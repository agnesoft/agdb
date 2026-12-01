/**
 * Where to go after logging in, and why the login page was shown. Kept in
 * session storage, not in the login URL, so the page a user was on is not
 * shown in the address bar (or shared) while logged out.
 */
const REDIRECT_KEY = "studio_login_redirect";
/** Whose page it was: another user logging in on the tab starts at home. */
const REDIRECT_USER_KEY = "studio_login_redirect_user";
const EXPIRED_KEY = "studio_session_expired";

/**
 * Accepts only paths inside the app: a leading single slash, no scheme, no
 * protocol-relative `//host` and no backslashes browsers treat as slashes.
 */
export const isInternalPath = (path: string): boolean =>
  path.startsWith("/") && !path.startsWith("//") && !path.includes("\\");

/**
 * Remembers `path` to return to after logging in (not the login page
 * itself), for `user` only when given. Without a user an earlier owner is
 * kept: a session that just ended (e.g. found out by the navigation that
 * calls this next) still belongs to its user. Taking the path clears it.
 */
export const rememberRedirect = (path: string, user?: string): void => {
  if (!isInternalPath(path) || path === "/" || path.startsWith("/login")) {
    return;
  }
  sessionStorage.setItem(REDIRECT_KEY, path);
  if (user) sessionStorage.setItem(REDIRECT_USER_KEY, user);
};

/** The remembered path for `user`, once: reading it forgets it. */
export const takeRedirect = (user: string): string | undefined => {
  const path = sessionStorage.getItem(REDIRECT_KEY);
  const owner = sessionStorage.getItem(REDIRECT_USER_KEY);
  sessionStorage.removeItem(REDIRECT_KEY);
  sessionStorage.removeItem(REDIRECT_USER_KEY);
  if (owner && owner !== user) return undefined;
  return path && isInternalPath(path) ? path : undefined;
};

/** Notes that the login page is shown because the session ended, not by choice. */
export const markSessionExpired = (): void => {
  sessionStorage.setItem(EXPIRED_KEY, "1");
};

/** Whether the session expired, once: reading it forgets it. */
export const takeSessionExpired = (): boolean => {
  const expired = sessionStorage.getItem(EXPIRED_KEY) === "1";
  sessionStorage.removeItem(EXPIRED_KEY);
  return expired;
};
