import { expect } from "@playwright/test";
import { test } from "./fixtures/agdb.fixtures";
import { testIds, dynamicIds } from "./test-ids";
import { DB_ADD_API, DB_LIST_API } from "./api-paths";
import {
  mockDatabaseListApi,
  mockLogin,
  gotoDbPage,
  withResponse,
} from "./mocks/api-helpers";
import { MOCK_DATABASE_LIST } from "./mocks/db.mock";
import type { ServerDatabase } from "@agnesoft/agdb_api" with {
  "resolution-mode": "import",
};

test.describe("Database Table", () => {
  test.beforeEach(async ({ ui, page }) => {
    await mockLogin(page);
    await mockDatabaseListApi(page);
    await gotoDbPage(page);
    await ui.element(testIds.DB_TABLE).isVisible();
  });

  test("should display database table with correct data", async ({
    ui,
    page,
  }) => {
    // Dates are shown in the browser's locale.
    const backupDate = await page.evaluate(() =>
      new Date(1754213481 * 1000).toLocaleString(),
    );
    const rows = ui.locator(testIds.TABLE_ROW);
    await expect(rows).toHaveCount(3);

    for (let i = 0; i < 3; i++) {
      const row = rows.nth(i);
      await expect(row).toBeVisible();
      await expect(
        row.getByTestId(dynamicIds.tableCell("db") as string),
      ).toHaveText(["users", "orders", "products"][i] ?? "");
      await expect(
        row.getByTestId(dynamicIds.tableCell("owner") as string),
      ).toHaveText("admin");
      await expect(
        row.getByTestId(dynamicIds.tableCell("db_type") as string),
      ).toHaveText("memory");
      await expect(
        row.getByTestId(dynamicIds.tableCell("role") as string),
      ).toHaveText("admin");
      await expect(
        row.getByTestId(dynamicIds.tableCell("size") as string),
      ).toHaveText("2,568");
      await expect(
        row.getByTestId(dynamicIds.tableCell("backup") as string),
      ).toHaveText(["N/A", backupDate, "N/A"][i] ?? "");
    }
  });

  test("sorts by a column from its header", async ({ ui, page }) => {
    const names = ui
      .locator(testIds.TABLE_ROW)
      .getByTestId(dynamicIds.tableCell("db") as string);
    const header = page.getByRole("columnheader", { name: "Name" });
    const sort = header.getByRole("button", { name: "Name" });
    await expect(header).toHaveAttribute("aria-sort", "none");

    await sort.click();
    await expect(header).toHaveAttribute("aria-sort", "ascending");
    await expect(names).toHaveText(["orders", "products", "users"]);

    await sort.press("Enter");
    await expect(header).toHaveAttribute("aria-sort", "descending");
    await expect(names).toHaveText(["users", "products", "orders"]);

    await sort.click();
    await expect(header).toHaveAttribute("aria-sort", "none");
    await expect(names).toHaveText(["users", "orders", "products"]);
  });

  test("should handle empty database list", async ({ ui, page }) => {
    await mockDatabaseListApi(page, []);
    await withResponse(page, DB_LIST_API, () =>
      ui.click(testIds.REFRESH_BUTTON),
    );
    const rows = ui.locator(testIds.TABLE_ROW);
    await expect(rows).toHaveCount(0);
    await ui.element(testIds.EMPTY_TABLE_MESSAGE).hasText("No databases found");
  });

  test("should handle API errors gracefully", async ({ ui, page }) => {
    await page.route(DB_LIST_API, async (route) => {
      route.fulfill({
        status: 500,
        contentType: "application/json",
        body: JSON.stringify({ error: "Internal Server Error" }),
      });
    });
    await withResponse(page, DB_LIST_API, () =>
      ui.click(testIds.REFRESH_BUTTON),
    );
    await ui
      .element(testIds.NOTIFICATION_ITEM)
      .containsText("Internal Server Error");
  });

  test("should add new database", async ({ ui, page }) => {
    let addApiUrl = "";
    await page.route(DB_ADD_API, async (route) => {
      addApiUrl = route.request().url();
      route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({}),
      });
    });

    const rows = ui.locator(testIds.TABLE_ROW);
    await expect(rows).toHaveCount(3);

    const updatedList: ServerDatabase[] = [
      ...MOCK_DATABASE_LIST,
      {
        db: "new_db",
        owner: "admin",
        db_type: "memory",
        role: "admin",
        size: 2568,
        backup: 0,
        created: 0,
      },
    ];
    await mockDatabaseListApi(page, updatedList);

    await ui.fill(testIds.DB_NAME_INPUT, "new_db");
    await ui.click(testIds.ADD_DB_BUTTON);
    // Verify the add API was called with the right db name
    expect(addApiUrl).toContain("new_db");
    await withResponse(page, DB_LIST_API, () =>
      ui.click(testIds.REFRESH_BUTTON),
    );
    await expect(rows).toHaveCount(4);
    const row = rows.nth(3);
    await expect(row).toBeVisible();
    await expect(
      row.getByTestId(dynamicIds.tableCell("db") as string),
    ).toHaveText("new_db");
  });

  test("should prevent adding database with empty name", async ({ ui }) => {
    const rows = ui.locator(testIds.TABLE_ROW);
    await expect(rows).toHaveCount(3);
    await ui.fill(testIds.DB_NAME_INPUT, "");
    await ui.click(testIds.ADD_DB_BUTTON);
    await expect(rows).toHaveCount(3);
  });
});
