import { describe, expect, it } from "vitest";
import { toCsv } from "./csv";

const BOM = "\uFEFF";

describe("toCsv", () => {
  it("writes a header line and rows with CRLF line ends", () => {
    expect(toCsv(["a", "b"], [[1, "x"]])).toBe(`${BOM}a,b\r\n1,x\r\n`);
  });

  it("quotes values with commas, quotes and line breaks", () => {
    expect(toCsv(["v"], [["a,b"], ['say "hi"'], ["two\nlines"]])).toBe(
      `${BOM}v\r\n"a,b"\r\n"say ""hi"""\r\n"two\nlines"\r\n`,
    );
  });

  it("leaves empty cells for missing values and writes flags", () => {
    expect(toCsv(["a", "b", "c"], [[null, undefined, true]])).toBe(
      `${BOM}a,b,c\r\n,,true\r\n`,
    );
  });

  it("keeps text from being run as a formula but not negative numbers", () => {
    expect(
      toCsv(["v"], [["=SUM(A1)"], ["+1"], ["-x"], ["@a"], ["\tt"], [-5]]),
    ).toBe(`${BOM}v\r\n'=SUM(A1)\r\n'+1\r\n'-x\r\n'@a\r\n'\tt\r\n-5\r\n`);
  });

  it("quotes a guarded value that needs quotes", () => {
    expect(toCsv(["v"], [["=a,b"]])).toBe(`${BOM}v\r\n"'=a,b"\r\n`);
  });
});
