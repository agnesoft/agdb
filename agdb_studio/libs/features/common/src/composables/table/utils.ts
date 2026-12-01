import type { TCellType } from "./types";

/** A time in seconds, in the user's locale and time zone. */
export const dateFormatter = (value: TCellType): string => {
  return value && typeof value === "number"
    ? new Date(value * 1000).toLocaleString()
    : "N/A";
};

/** A number with the user's locale's digit grouping, e.g. 2,568. */
export const numberFormatter = (value: TCellType): string => {
  return typeof value === "number" ? value.toLocaleString() : "N/A";
};
