import { expect } from "@playwright/test";
import { test } from "./fixtures/agdb.fixtures";
import { testIds } from "./test-ids";
import {
  mockAllApis,
  mockDatabaseListApi,
  mockLogin,
  mockAdminUserStatus,
  mockAdminDatabaseListApi,
  gotoDbPage,
  gotoAdminDbPage,
  gotoAndWaitForLoad,
  withResponse,
} from "./mocks/api-helpers";

test.describe("Routing & Navigation", () => {
  test("redirects unauthenticated user to /studio/login", async ({ page }) => {
    await gotoAndWaitForLoad(page, "/studio/db");
    // Router guard redirects to login — check for login form visibility
    // (URL may not update due to deprecated next() callback pattern)
    await expect(page.getByTestId("login_form")).toBeVisible();
  });

  test("returns to the requested page after login without showing it in the URL", async ({
    ui,
    page,
  }) => {
    await mockAllApis(page);
    await mockDatabaseListApi(page);
    await gotoAndWaitForLoad(page, "/studio/query/admin/users");
    await expect(page.getByTestId("login_form")).toBeVisible();
    // The logged-out login page must not reveal where the user was going.
    expect(page.url()).not.toContain("redirect");
    expect(page.url()).not.toContain("query");

    await ui.fill(testIds.INPUT_USERNAME, "testuser");
    await ui.fill(testIds.INPUT_PASSWORD, "testpassword");
    await ui.click(testIds.BUTTON_LOGIN);
    await expect(page).toHaveURL(/.*\/studio\/query\/admin\/users/);
  });

  test("redirects logged-in user away from login to home", async ({
    ui,
    page,
  }) => {
    await mockLogin(page);
    await mockDatabaseListApi(page);
    // Navigate to login page — should redirect to /studio/db
    await withResponse(page, "**/api/v1/db/list", () =>
      page.goto("/studio/login"),
    );
    await ui.element(testIds.DB_TABLE).isVisible();
  });

  test("navigates to db page via nav link", async ({ ui, page }) => {
    await mockLogin(page);
    await mockDatabaseListApi(page);
    await gotoDbPage(page);
    await ui.element(testIds.DB_TABLE).isVisible();

    const navLink = page.locator('nav a[href*="/db"]');
    await expect(navLink).toBeVisible();
    await expect(navLink).toHaveText("Databases");
  });

  test("shows 404 for unknown route", async ({ page }) => {
    await mockLogin(page);
    await mockDatabaseListApi(page);
    await gotoAndWaitForLoad(page, "/studio/nonexistent");
    await expect(page.locator("h1")).toHaveText("404");
    await expect(page.getByText("Page not found")).toBeVisible();
    await page.getByTestId("not-found-home").click();
    await expect(page).toHaveURL(/\/studio\/db$/);
    await expect(page).toHaveTitle("Databases – Agdb Studio");
  });

  test("blocks non-admin from /studio/admin/db", async ({ ui, page }) => {
    await mockLogin(page);
    await mockDatabaseListApi(page);
    // Non-admin user navigates to admin route — should be redirected to /studio/db
    await gotoDbPage(page);
    await page.goto("/studio/admin/db");
    // Should end up at the db page (redirected by admin guard), told why
    await expect(page.getByTestId("notification-live")).toContainText(
      "Admins only",
    );
    await expect(page).toHaveURL(/\/studio\/db$/);
    await ui.element(testIds.DB_TABLE).isVisible();
  });

  test("allows admin user to access /studio/admin/db", async ({ ui, page }) => {
    await mockLogin(page);
    await mockAdminUserStatus(page);
    await mockAdminDatabaseListApi(page);
    await gotoAdminDbPage(page);
    await expect(page).toHaveURL(/.*\/studio\/admin\/db/);
    await ui.element(testIds.DB_TABLE).isVisible();
  });

  test("shows admin label on logo in admin view", async ({ page }) => {
    await mockLogin(page);
    await mockAdminUserStatus(page);
    await mockAdminDatabaseListApi(page);
    await gotoAdminDbPage(page);
    const adminLabel = page.locator(".admin-label");
    await expect(adminLabel).toBeVisible();
    await expect(adminLabel).toHaveText("admin");
  });

  test("shows Databases, Dashboards and Users nav links in admin view", async ({
    page,
  }) => {
    await mockLogin(page);
    await mockAdminUserStatus(page);
    await mockAdminDatabaseListApi(page);
    await gotoAdminDbPage(page);

    const navLinks = page.locator("nav a");
    await expect(navLinks).toHaveCount(4);
    await expect(navLinks.nth(0)).toHaveText("Status");
    await expect(navLinks.nth(1)).toHaveText("Databases");
    await expect(navLinks.nth(2)).toHaveText("Dashboards");
    await expect(navLinks.nth(3)).toHaveText("Users");
  });
});
