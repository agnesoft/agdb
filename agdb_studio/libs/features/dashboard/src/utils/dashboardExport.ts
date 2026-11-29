import type { DashboardDocument, WidgetResults } from "../types";
import type { DashboardKey } from "../composables/dashboardStore";
import {
  orderedWidgets,
  parseDocument,
  validateDashboardName,
} from "./dashboardDocument";

/** Marks a dashboard file exported from Studio. */
export const DASHBOARD_FILE_KIND = "agdb-studio-dashboard";
/** Marks a file with the results of a dashboard's widgets. */
export const DASHBOARD_DATA_KIND = "agdb-studio-dashboard-data";

/** A dashboard as a file, to import again (e.g. on another server). */
export type DashboardFile = DashboardKey & {
  kind: typeof DASHBOARD_FILE_KIND;
  exportedAt: string;
  document: DashboardDocument;
};

export const dashboardFile = (
  key: DashboardKey,
  document: DashboardDocument,
  date: Date = new Date(),
): DashboardFile => ({
  kind: DASHBOARD_FILE_KIND,
  owner: key.owner,
  name: key.name,
  exportedAt: date.toISOString(),
  document,
});

/** A file that is not a dashboard. */
export class InvalidDashboardFileError extends Error {
  constructor() {
    super("The file is not an agdb Studio dashboard.");
    this.name = "InvalidDashboardFileError";
  }
}

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

/**
 * Reads a dashboard file: one exported from Studio or a bare dashboard
 * document. Gives its name when it has a valid one. Throws
 * `InvalidDashboardFileError` for other files and `NewerDashboardError` for
 * a dashboard of a newer Studio.
 */
export const readDashboardFile = (
  text: string,
): { name?: string; document: DashboardDocument } => {
  let raw: unknown;
  try {
    raw = JSON.parse(text);
  } catch {
    throw new InvalidDashboardFileError();
  }
  if (!isRecord(raw)) throw new InvalidDashboardFileError();
  const exported = raw.kind === DASHBOARD_FILE_KIND;
  const source = exported ? raw.document : raw;
  if (!isRecord(source)) throw new InvalidDashboardFileError();
  const widgets = source.widgets;
  if (!Array.isArray(widgets) && !isRecord(widgets)) {
    throw new InvalidDashboardFileError();
  }
  const document = parseDocument(JSON.stringify(source));
  // Widgets that cannot be read at all: not a dashboard of this Studio.
  if (
    Object.keys(widgets).length > 0 &&
    Object.keys(document.widgets).length === 0
  ) {
    throw new InvalidDashboardFileError();
  }
  const name =
    exported &&
    typeof raw.name === "string" &&
    validateDashboardName(raw.name) === undefined
      ? raw.name
      : undefined;
  return { name, document };
};

/** The widgets of a dashboard in grid order with the results they show. */
export const dashboardData = (
  key: DashboardKey,
  document: DashboardDocument,
  resultsOf: (widgetId: string) => WidgetResults | undefined,
  date: Date = new Date(),
) => ({
  kind: DASHBOARD_DATA_KIND,
  owner: key.owner,
  name: key.name,
  exportedAt: date.toISOString(),
  widgets: orderedWidgets(document).map(({ widget }) => {
    const shown = resultsOf(widget.id);
    return {
      id: widget.id,
      title: widget.title,
      owner: widget.owner,
      db: widget.db,
      view: shown?.view ?? widget.view ?? null,
      // Widgets that have not run (yet) have no results.
      results: shown?.results ?? null,
      context: shown?.context ?? null,
    };
  }),
});
