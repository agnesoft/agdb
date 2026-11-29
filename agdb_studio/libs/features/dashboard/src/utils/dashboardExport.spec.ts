import { describe, expect, it } from "vitest";
import {
  DASHBOARD_DATA_KIND,
  DASHBOARD_FILE_KIND,
  InvalidDashboardFileError,
  dashboardData,
  dashboardFile,
  readDashboardFile,
} from "./dashboardExport";
import {
  NewerDashboardError,
  addToDocument,
  createWidget,
  emptyDocument,
} from "./dashboardDocument";

const key = { owner: "ann", name: "ops" };
const date = new Date(Date.UTC(2026, 10, 28, 15, 30));

const sample = () => {
  const document = emptyDocument();
  addToDocument(document, [
    createWidget({ id: "a", title: "A", owner: "ann", db: "x", view: "table" }),
    createWidget({ id: "b", title: "B", owner: "bob", db: "y" }),
  ]);
  return document;
};

describe("dashboardExport", () => {
  it("writes a dashboard file and reads it back", () => {
    const document = sample();
    const file = dashboardFile(key, document, date);
    expect(file).toEqual({
      kind: DASHBOARD_FILE_KIND,
      owner: "ann",
      name: "ops",
      exportedAt: "2026-11-28T15:30:00.000Z",
      document,
    });
    expect(readDashboardFile(JSON.stringify(file))).toEqual({
      name: "ops",
      document,
    });
  });

  it("uses the current time by default", () => {
    expect(dashboardFile(key, emptyDocument()).exportedAt).toMatch(/^\d{4}-/);
    expect(
      dashboardData(key, emptyDocument(), () => undefined).exportedAt,
    ).toMatch(/^\d{4}-/);
  });

  it("reads a bare dashboard document, without a name", () => {
    const document = sample();
    expect(readDashboardFile(JSON.stringify(document))).toEqual({
      name: undefined,
      document,
    });
  });

  it("leaves out a name the server would not take", () => {
    const file = { ...dashboardFile(key, sample()), name: "../bad" };
    expect(readDashboardFile(JSON.stringify(file)).name).toBeUndefined();
  });

  it.each([
    ["broken JSON", "{"],
    ["not an object", "[1]"],
    ["no widgets", '{"a":1}'],
    ["widgets that are not a list", '{"widgets":5}'],
    ["widgets none of which can be read", '{"version":3,"widgets":{"a":1}}'],
    [
      "an exported file without a document",
      `{"kind":"${DASHBOARD_FILE_KIND}"}`,
    ],
  ])("rejects %s", (_, text) => {
    expect(() => readDashboardFile(text)).toThrow(InvalidDashboardFileError);
  });

  it("rejects a dashboard of a newer Studio", () => {
    expect(() =>
      readDashboardFile(JSON.stringify({ version: 99, widgets: {} })),
    ).toThrow(NewerDashboardError);
  });

  it("lists the widgets in grid order with the results they show", () => {
    const results = [{ result: 1, elements: [] }];
    const context = [{ result: 2, elements: [] }];
    expect(
      dashboardData(
        key,
        sample(),
        (id) => (id === "b" ? { view: "graph", results, context } : undefined),
        date,
      ),
    ).toEqual({
      kind: DASHBOARD_DATA_KIND,
      owner: "ann",
      name: "ops",
      exportedAt: "2026-11-28T15:30:00.000Z",
      widgets: [
        {
          id: "a",
          title: "A",
          owner: "ann",
          db: "x",
          view: "table",
          results: null,
          context: null,
        },
        {
          id: "b",
          title: "B",
          owner: "bob",
          db: "y",
          view: "graph",
          results,
          context,
        },
      ],
    });
  });

  it("gives no view when neither the results nor the widget have one", () => {
    const document = emptyDocument();
    addToDocument(document, [createWidget({ id: "c", owner: "o", db: "d" })]);
    expect(
      dashboardData(key, document, () => undefined).widgets[0]?.view,
    ).toBeNull();
  });
});
