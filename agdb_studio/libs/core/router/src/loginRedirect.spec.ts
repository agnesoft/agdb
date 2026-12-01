import { beforeEach, describe, expect, it } from "vitest";
import {
  isInternalPath,
  markSessionExpired,
  rememberRedirect,
  takeRedirect,
  takeSessionExpired,
} from "./loginRedirect";

describe("loginRedirect", () => {
  beforeEach(() => sessionStorage.clear());

  it("accepts only paths inside the app", () => {
    expect(isInternalPath("/db/alice/main/query?exec=1")).toBe(true);
    expect(isInternalPath("https://evil.example")).toBe(false);
    expect(isInternalPath("//evil.example")).toBe(false);
    expect(isInternalPath("/\\evil.example")).toBe(false);
    expect(isInternalPath("db")).toBe(false);
  });

  it("remembers a path once and forgets it when taken", () => {
    rememberRedirect("/admin/users");
    expect(takeRedirect("alice")).toBe("/admin/users");
    expect(takeRedirect("alice")).toBeUndefined();
  });

  it("keeps a user's page for that user only", () => {
    rememberRedirect("/query/alice/private", "alice");
    expect(takeRedirect("bob")).toBeUndefined();
    // Taken, even by another user: it is not there for the next one.
    expect(takeRedirect("alice")).toBeUndefined();

    rememberRedirect("/query/alice/private", "alice");
    expect(takeRedirect("alice")).toBe("/query/alice/private");

    // The navigation that found the session ended keeps its owner.
    rememberRedirect("/db", "alice");
    rememberRedirect("/query/alice/secret");
    expect(takeRedirect("bob")).toBeUndefined();
    rememberRedirect("/dashboards");
    expect(takeRedirect("bob")).toBe("/dashboards");
  });

  it("ignores home, the login page and outside paths", () => {
    rememberRedirect("/");
    rememberRedirect("/login?x=1");
    rememberRedirect("//evil.example");
    expect(takeRedirect("alice")).toBeUndefined();
  });

  it("drops a stored path that is not internal", () => {
    sessionStorage.setItem("studio_login_redirect", "https://evil.example");
    expect(takeRedirect("alice")).toBeUndefined();
  });

  it("reports an expired session once", () => {
    expect(takeSessionExpired()).toBe(false);
    markSessionExpired();
    expect(takeSessionExpired()).toBe(true);
    expect(takeSessionExpired()).toBe(false);
  });
});
