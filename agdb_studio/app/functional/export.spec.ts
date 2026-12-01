import { expect, type Page } from "@playwright/test";
import { test } from "./fixtures/agdb.fixtures";
import { downloadText } from "./utils/download";
import { testIds } from "./test-ids";
import {
  gotoAdminUsersPage,
  gotoAndWaitForLoad,
  gotoDbPage,
  mockAdminDatabaseListApi,
  mockAdminUserListApi,
  mockAdminUserStatus,
  mockDatabaseListApi,
  mockDbExecApi,
  mockDbUserListApi,
  mockLogin,
} from "./mocks/api-helpers";

/** Runs `action` and returns the name and text of the file it downloads. */
const download = async (page: Page, action: () => Promise<unknown>) => {
  const [file] = await Promise.all([page.waitForEvent("download"), action()]);
  return { name: file.suggestedFilename(), text: await downloadText(file) };
};

/** Types each step into the first query row and confirms it with Enter. */
const addSteps = async (page: Page, steps: string[]) => {
  const input = page
    .getByTestId(testIds.QUERY_ROW as string)
    .first()
    .getByRole("combobox", { name: "Next query step" });
  for (const step of steps) {
    await input.click();
    await page.keyboard.type(step);
    await page.keyboard.press("Enter");
  }
  await page.keyboard.press("Escape");
};

test.describe("Export", () => {
  test.beforeEach(async ({ page }) => {
    await mockLogin(page);
  });

  test("downloads the database table as CSV", async ({ ui, page }) => {
    await mockDatabaseListApi(page);
    await gotoDbPage(page);
    await ui.click(testIds.TABLE_EXPORT_MENU);
    const file = await download(page, () => ui.click(testIds.TABLE_EXPORT_CSV));
    expect(file.name).toMatch(/^databases-.*\.csv$/);
    const [header, ...lines] = file.text.trim().split("\r\n");
    expect(header).toContain("Name");
    expect(lines).toHaveLength(3);
    expect(file.text).toContain("users");
  });

  test("prints only the database table", async ({ ui, page }) => {
    await mockDatabaseListApi(page);
    await gotoDbPage(page);
    await page.evaluate(() => {
      window.print = () => {
        const target = document.querySelector("[data-print-target]");
        document.body.dataset.printed = [
          document.documentElement.classList.contains("printing"),
          target?.classList.contains("db-table"),
        ].join();
      };
    });
    await ui.click(testIds.TABLE_EXPORT_MENU);
    await ui.click(testIds.TABLE_EXPORT_PRINT);
    await expect(page.locator("body")).toHaveAttribute(
      "data-printed",
      "true,true",
    );
  });

  test("downloads the user table as JSON", async ({ ui, page }) => {
    await mockAdminUserStatus(page);
    await mockAdminDatabaseListApi(page);
    await mockAdminUserListApi(page);
    await gotoAdminUsersPage(page);
    await ui.click(testIds.TABLE_EXPORT_MENU);
    const file = await download(page, () =>
      ui.click(testIds.TABLE_EXPORT_JSON),
    );
    expect(file.name).toMatch(/^users-.*\.json$/);
    const users = JSON.parse(file.text);
    expect(users).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ username: "admin", admin: true }),
      ]),
    );
  });

  test("downloads query results and the query definition", async ({
    ui,
    page,
  }) => {
    await mockDatabaseListApi(page);
    await mockDbUserListApi(page);
    await mockDbExecApi(page, [
      {
        result: 1,
        elements: [
          {
            id: 1,
            from: null,
            to: null,
            values: [{ key: { String: "name" }, value: { String: "=Ann" } }],
          },
        ],
      },
    ]);
    await gotoAndWaitForLoad(page, "/studio/query/admin/users");
    await addSteps(page, ["search", "elements"]);

    await ui.click(testIds.QUERY_EXPORT_MENU);
    const rust = await download(page, () =>
      ui.click(testIds.QUERY_EXPORT_RUST),
    );
    expect(rust.name).toMatch(/^admin-users-query-.*\.rs$/);
    expect(rust.text).toContain("QueryBuilder::search().elements().query()");

    await page.getByRole("button", { name: "Run query" }).click();
    await ui.click(testIds.RESULTS_EXPORT_MENU);
    const csv = await download(page, () =>
      ui.click(testIds.RESULTS_EXPORT_CSV),
    );
    expect(csv.name).toMatch(/\.csv$/);
    // Text that a spreadsheet would read as a formula is escaped.
    expect(csv.text).toContain("'=Ann");

    await ui.click(testIds.RESULTS_EXPORT_MENU);
    const json = await download(page, () =>
      ui.click(testIds.RESULTS_EXPORT_JSON),
    );
    expect(JSON.parse(json.text)).toMatchObject({ results: [{ result: 1 }] });
  });
});
