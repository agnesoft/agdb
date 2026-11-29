import { describe, expect, it } from "vitest";
import { exportFileName, fileTimestamp } from "./fileName";

const date = new Date(2026, 10, 8, 9, 5);

describe("fileName", () => {
  it("formats the local time", () => {
    expect(fileTimestamp(date)).toBe("2026-11-08T0905");
  });

  it("joins safe parts with the time and extension", () => {
    expect(exportFileName(["alice", "my db", "results"], "csv", date)).toBe(
      "alice-my-db-results-2026-11-08T0905.csv",
    );
  });

  it("leaves out unsafe characters and empty parts", () => {
    expect(exportFileName(["../a/b?", "", " ..x.y "], "json", date)).toBe(
      "a-b-x.y-2026-11-08T0905.json",
    );
  });

  it("keeps letters of any language", () => {
    expect(exportFileName(["Žluťoučký kůň"], "csv", date)).toBe(
      "Žluťoučký-kůň-2026-11-08T0905.csv",
    );
  });

  it("uses the current time by default", () => {
    expect(exportFileName(["a"], "csv")).toMatch(
      /^a-\d{4}-\d{2}-\d{2}T\d{4}\.csv$/,
    );
  });
});
