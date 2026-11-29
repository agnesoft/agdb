/** A cell of a CSV file: text, a number, a flag or nothing (empty). */
export type CsvCell = string | number | boolean | null | undefined;

/** Lets Excel read the file as UTF-8 (accents, symbols). */
const BOM = "\uFEFF";

/**
 * Text a spreadsheet would run as a formula. Numbers are not text, so a
 * negative number is not mistaken for one.
 */
const FORMULA_START = /^[=+\-@\t\r]/;

const csvCell = (cell: CsvCell): string => {
  if (cell === null || cell === undefined) return "";
  let text = String(cell);
  if (typeof cell === "string" && FORMULA_START.test(text)) text = `'${text}`;
  return /[",\r\n]/.test(text) ? `"${text.replaceAll('"', '""')}"` : text;
};

/** A CSV file (RFC 4180) with a header line, for a spreadsheet to open. */
export const toCsv = (headers: string[], rows: CsvCell[][]): string =>
  BOM +
  [headers, ...rows].map((row) => row.map(csvCell).join(",")).join("\r\n") +
  "\r\n";
