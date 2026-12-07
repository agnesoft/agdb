import { AgdbApiError } from "@agnesoft/agdb_api";
import { describe, expect, it } from "vitest";
import { errorMessage } from "./apiError";

describe("errorMessage", () => {
  it.each([
    [AgdbApiError.with_status(470, "Id '3' not found"), "Id '3' not found"],
    [AgdbApiError.with_status(403, ""), "403: "],
    [new Error("network"), "network"],
    ["plain", "plain"],
  ])("explains errors (%#)", (error, message) => {
    expect(errorMessage(error)).toBe(message);
  });
});
