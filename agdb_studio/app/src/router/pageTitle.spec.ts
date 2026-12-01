import { describe, expect, it, vi } from "vitest";
import type { Router } from "vue-router";
import { pageTitle, setupPageTitle } from "./pageTitle";

describe("pageTitle", () => {
  it("names each page, with the database or dashboard it shows", () => {
    expect(pageTitle({ name: "db", params: {} })).toBe(
      "Databases – Agdb Studio",
    );
    expect(
      pageTitle({ name: "admin-query", params: { owner: "ann", db: "shop" } }),
    ).toBe("ann/shop · Query – Agdb Studio");
    expect(
      pageTitle({
        name: "dashboard",
        params: { owner: "ann", name: ["a", "b"] },
      }),
    ).toBe("ann/a/b · Dashboard – Agdb Studio");
    expect(pageTitle({ name: "query", params: {} })).toBe(
      "/ · Query – Agdb Studio",
    );
  });

  it("names every page", () => {
    const pages = [
      "login",
      "db",
      "query",
      "dashboards",
      "dashboard",
      "admin",
      "admin-users",
      "admin-db",
      "admin-query",
      "admin-dashboards",
      "admin-dashboard",
      "not-found",
    ];
    const titles = pages.map((name) => pageTitle({ name, params: {} }));
    expect(titles.every((title) => title.endsWith(" – Agdb Studio"))).toBe(
      true,
    );
    expect(new Set(titles).size).toBe(pages.length - 2);
  });

  it("falls back to the app name", () => {
    expect(pageTitle({ name: "home", params: {} })).toBe("Agdb Studio");
    expect(pageTitle({ name: undefined, params: {} })).toBe("Agdb Studio");
  });

  it("sets the document title after each navigation", () => {
    const afterEach = vi.fn();
    setupPageTitle({ afterEach } as unknown as Router);
    afterEach.mock.calls[0]![0]({ name: "admin-users", params: {} });
    expect(document.title).toBe("Users · Admin – Agdb Studio");
  });
});
