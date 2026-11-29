import type { Component } from "vue";

/** An entry of the export menu: a file to download or a print. */
export type ExportItem = {
  key: string;
  label: string;
  icon?: Component;
  run: () => void;
  disabled?: boolean;
  /** Shown on hover, e.g. why the entry is disabled. */
  title?: string;
};
