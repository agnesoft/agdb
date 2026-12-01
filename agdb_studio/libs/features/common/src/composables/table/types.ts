import type { Action } from "../content/types";
import type { Component } from "vue";
import type { CsvCell } from "../../utils/export/csv";

export type TCellType = string | number | Date | boolean;

export type TRow = Record<string, TCellType>;

export type Column<T extends TRow> = {
  key: string;
  title: string;
  cellClass?: string | ((row: T) => string);
  sortable?: boolean;
  filterable?: boolean;
  valueFormatter?: (value: TCellType) => TCellType;
  icon?: Component;
  iconResolver?: (row: T) => Component | undefined;
  iconTitle?: string;
  iconTitleResolver?: (row: T) => string | undefined;
  iconClass?: string;
  iconClassResolver?: (row: T) => string | undefined;
  actions?: Action<T>[];
  /** Accessible name of the row's actions menu, e.g. "Actions for alice". */
  actionsLabel?: (row: T) => string;
  type?: "string" | "number" | "boolean";
  /** The value in exported files; by default the value itself. */
  exportFormatter?: (value: TCellType) => CsvCell;

  // TODO: possibly add these later
  // width?: string;
  // minWidth?: string;
  // maxWidth?: string;
  // align?: "left" | "center" | "right";
  // headerAlign?: "left" | "center" | "right";
  // headerComponent?: AsyncComponent;
  // filterComponent?: AsyncComponent;
  // filter?: (row: T, filter: string) => boolean;
};

export type Table<T extends TRow> = {
  name: symbol | string;
  columns: Map<string, Column<T>>;
  data?: Map<string, T>;
  uniqueKey?: string | ((row: T) => string);
  fetchData: () => Promise<void>;
  onRowClick?: (row: T) => void;
  /** The columns of exported files, when other than the ones shown. */
  exportColumns?: Column<T>[];
};
