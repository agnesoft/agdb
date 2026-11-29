const pad = (value: number) => String(value).padStart(2, "0");

/** The local date and time as `2026-11-28T1530`, for file names. */
export const fileTimestamp = (date: Date): string =>
  `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}` +
  `T${pad(date.getHours())}${pad(date.getMinutes())}`;

/** Leaves out what file systems do not allow in a name. */
const safePart = (part: string): string =>
  part
    .trim()
    .replace(/[^\p{L}\p{N}._-]+/gu, "-")
    .replace(/^[-.]+|-+$/g, "");

/**
 * A file name from its parts and the time of the export, e.g.
 * `alice-mydb-results-2026-11-28T1530.csv`.
 */
export const exportFileName = (
  parts: string[],
  extension: string,
  date: Date = new Date(),
): string => {
  const name = [...parts.map(safePart), fileTimestamp(date)]
    .filter((part) => part !== "")
    .join("-");
  return `${name}.${extension}`;
};
