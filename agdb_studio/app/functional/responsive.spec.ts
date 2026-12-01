import { expect, type Page } from "@playwright/test";
import { test } from "./fixtures/agdb.fixtures";
import {
  mockAdminDatabaseListApi,
  mockAdminUserListApi,
  mockAdminUserStatus,
  mockDatabaseListApi,
  mockDbExecApi,
  mockDbUserListApi,
  mockLogin,
  gotoAndWaitForLoad,
} from "./mocks/api-helpers";

/** Nothing sticks out sideways: the page does not scroll horizontally. */
const expectNoSideScroll = async (page: Page) => {
  const width = await page.evaluate(
    () => document.documentElement.scrollWidth - window.innerWidth,
  );
  expect(width).toBeLessThanOrEqual(0);
};

test.describe("Phone layout", () => {
  test.use({ viewport: { width: 375, height: 740 } });

  test("the login page fits the screen", async ({ page }) => {
    await gotoAndWaitForLoad(page, "/studio/login");
    await expect(page.getByTestId("login_form")).toBeVisible();
    await expectNoSideScroll(page);
  });

  test("the navigation opens from the menu button", async ({ page }) => {
    await mockLogin(page);
    await mockDatabaseListApi(page);
    await mockDbUserListApi(page);
    await mockDbExecApi(page);
    await gotoAndWaitForLoad(page, "/studio/query/admin/users");
    await expect(
      page.getByRole("combobox", { name: "Next query step" }),
    ).toBeVisible();
    await expectNoSideScroll(page);

    const nav = page.getByRole("navigation", { name: "Main navigation" });
    await expect(nav).toBeHidden();
    await page.getByRole("button", { name: "Open menu" }).click();
    await expect(nav).toBeVisible();
    await nav.getByRole("link", { name: "Databases" }).click();
    await expect(page).toHaveURL(/\/studio\/db$/);
    await expect(nav).toBeHidden();
    await expect(page.getByTestId("db-table")).toBeVisible();
    await expectNoSideScroll(page);
  });

  test("the admin pages stack their parts", async ({ page }) => {
    await mockLogin(page);
    await mockAdminUserStatus(page);
    await mockAdminDatabaseListApi(page);
    await mockAdminUserListApi(page);
    await gotoAndWaitForLoad(page, "/studio/admin/users");
    const form = page.getByRole("heading", { name: "Add User" });
    const table = page.getByRole("table", { name: "Users" });
    await expect(table).toBeVisible();
    const formBox = await form.boundingBox();
    const tableBox = await table.boundingBox();
    // The table is below the form, not beside (or over) it.
    expect(tableBox!.y).toBeGreaterThan(formBox!.y + formBox!.height);
    await expectNoSideScroll(page);

    await gotoAndWaitForLoad(page, "/studio/admin/db");
    await expect(page.getByTestId("db-table")).toBeVisible();
    await expectNoSideScroll(page);
  });
});
