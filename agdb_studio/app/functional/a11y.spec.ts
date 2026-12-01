import { AxeBuilder } from "@axe-core/playwright";
import { expect, type Page } from "@playwright/test";
import { test } from "./fixtures/agdb.fixtures";
import {
  gotoAndWaitForLoad,
  mockAdminDatabaseListApi,
  mockAdminUserListApi,
  mockAdminUserStatus,
  mockDatabaseListApi,
  mockDbExecApi,
  mockDbUserListApi,
  mockLogin,
} from "./mocks/api-helpers";
import { ADMIN_DASHBOARD_API, DASHBOARD_API } from "./api-paths";

/** No dashboards: the list shows its empty state. */
const mockNoDashboards = async (page: Page) => {
  for (const api of [DASHBOARD_API, ADMIN_DASHBOARD_API]) {
    await page.route(api, (route) =>
      route.fulfill({
        status: 200,
        contentType: "application/json",
        body: "[]",
      }),
    );
  }
};

/** Fails the test with the rules a page breaks, and where. */
const expectAccessible = async (page: Page) => {
  const { violations } = await new AxeBuilder({ page })
    .withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa"])
    .analyze();
  const found = violations.map(
    (violation) =>
      `${violation.id}: ${violation.help} — ${violation.nodes
        .map(
          (node) =>
            `${node.target.join(" ")} (${node.any[0]?.message ?? node.failureSummary})`,
        )
        .join(", ")}`,
  );
  expect(found).toEqual([]);
};

for (const theme of ["light", "dark"] as const) {
  test.describe(`Accessibility (${theme} theme)`, () => {
    test.beforeEach(async ({ page }) => {
      await page.addInitScript((value) => {
        window.localStorage.setItem("studio_theme", value);
      }, theme);
    });

    test("the login page", async ({ page }) => {
      await gotoAndWaitForLoad(page, "/studio/login");
      await expect(page.getByTestId("login_form")).toBeVisible();
      await expectAccessible(page);
    });

    test("the databases and query pages", async ({ page }) => {
      await mockLogin(page);
      await mockDatabaseListApi(page);
      await mockDbUserListApi(page);
      await mockDbExecApi(page);
      await gotoAndWaitForLoad(page, "/studio/db");
      await expect(page.getByTestId("db-table")).toBeVisible();
      await expectAccessible(page);

      await gotoAndWaitForLoad(page, "/studio/query/admin/users");
      await expect(
        page.getByRole("combobox", { name: "Next query step" }),
      ).toBeVisible();
      await expectAccessible(page);
    });

    test("the dashboards page", async ({ page }) => {
      await mockLogin(page);
      await mockNoDashboards(page);
      await gotoAndWaitForLoad(page, "/studio/dashboards");
      await expect(page.getByTestId("dashboards-empty")).toBeVisible();
      await expectAccessible(page);
    });

    test("the admin pages", async ({ page }) => {
      await mockLogin(page);
      await mockAdminUserStatus(page);
      await mockAdminDatabaseListApi(page);
      await mockAdminUserListApi(page);
      await mockNoDashboards(page);
      for (const path of ["/studio/admin/users", "/studio/admin/db"]) {
        await gotoAndWaitForLoad(page, path);
        await expect(
          page.locator("main table, main [role=table]").first(),
        ).toBeVisible();
        await expectAccessible(page);
      }
    });
  });
}
