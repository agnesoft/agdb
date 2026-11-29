import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CSV_MIME, JSON_MIME, downloadFile, downloadJson } from "./download";

const objectUrls = {
  createObjectURL: URL.createObjectURL,
  revokeObjectURL: URL.revokeObjectURL,
};

describe("download", () => {
  let clicked: HTMLAnchorElement[] = [];

  beforeEach(() => {
    vi.useFakeTimers();
    clicked = [];
    URL.createObjectURL = vi.fn(() => "blob:test");
    URL.revokeObjectURL = vi.fn();
    vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (
      this: HTMLAnchorElement,
    ) {
      clicked.push(this);
    });
  });

  afterEach(() => {
    // jsdom has no object URLs: the stubs go after each test.
    Object.assign(URL, objectUrls);
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("downloads the content as a file and frees its URL", async () => {
    downloadFile("a.csv", "x,y", CSV_MIME);

    const blob = vi.mocked(URL.createObjectURL).mock.calls[0]?.[0] as Blob;
    expect(blob.type).toBe(CSV_MIME);
    expect(await blob.text()).toBe("x,y");
    expect(clicked).toHaveLength(1);
    expect(clicked[0]?.download).toBe("a.csv");
    expect(clicked[0]?.href).toBe("blob:test");
    expect(clicked[0]?.isConnected).toBe(false);
    expect(URL.revokeObjectURL).not.toHaveBeenCalled();
    vi.runAllTimers();
    expect(URL.revokeObjectURL).toHaveBeenCalledWith("blob:test");
  });

  it("downloads a value as indented JSON", async () => {
    downloadJson("a.json", { a: 1 });

    const blob = vi.mocked(URL.createObjectURL).mock.calls[0]?.[0] as Blob;
    expect(blob.type).toBe(JSON_MIME);
    expect(await blob.text()).toBe('{\n  "a": 1\n}');
  });
});
