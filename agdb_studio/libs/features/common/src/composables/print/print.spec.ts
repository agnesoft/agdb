import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  PRINTING_CLASS,
  PRINT_TARGET_ATTRIBUTE,
  PRINT_THEME_CLASS,
  onPrepareForPrint,
  isPagePrinting,
  isPrinted,
  printElement,
  setupPrintTheme,
} from "./print";

const classes = () => document.documentElement.classList;

describe("print", () => {
  beforeEach(() => {
    window.print = vi.fn();
  });

  afterEach(() => {
    window.dispatchEvent(new Event("afterprint"));
    vi.restoreAllMocks();
  });

  it("prints an element alone in the print colours until printed", async () => {
    const element = document.createElement("div");
    window.print = vi.fn(() => {
      expect(isPrinted(element)).toBe(true);
      expect(element.hasAttribute(PRINT_TARGET_ATTRIBUTE)).toBe(true);
      expect(classes().contains(PRINTING_CLASS)).toBe(true);
      expect(classes().contains(PRINT_THEME_CLASS)).toBe(true);
    });

    await printElement(element);

    expect(window.print).toHaveBeenCalledOnce();
    window.dispatchEvent(new Event("afterprint"));
    expect(isPrinted(element)).toBe(false);
    expect(element.hasAttribute(PRINT_TARGET_ATTRIBUTE)).toBe(false);
    expect(classes().contains(PRINTING_CLASS)).toBe(false);
    expect(classes().contains(PRINT_THEME_CLASS)).toBe(false);
  });

  it("prints the whole page without an element", async () => {
    await printElement();

    expect(window.print).toHaveBeenCalledOnce();
    expect(classes().contains(PRINTING_CLASS)).toBe(false);
    expect(classes().contains(PRINT_THEME_CLASS)).toBe(true);
  });

  it("waits for the preparers before printing", async () => {
    const order: string[] = [];
    const stop = onPrepareForPrint(
      async () => {
        await Promise.resolve();
        order.push("prepared");
      },
      () => document.body,
    );
    window.print = vi.fn(() => order.push("printed"));

    await printElement();
    window.dispatchEvent(new Event("afterprint"));
    stop();
    await printElement();

    expect(order).toEqual(["prepared", "printed", "printed"]);
  });

  it("prepares only the parts the print has", async () => {
    const element = document.createElement("div");
    const prepared: string[] = [];
    const stops = [
      onPrepareForPrint(
        () => void prepared.push("inside"),
        () => element.appendChild(document.createElement("span")),
      ),
      onPrepareForPrint(
        () => void prepared.push("outside"),
        () => document.createElement("div"),
      ),
      onPrepareForPrint(
        () => void prepared.push("gone"),
        () => null,
      ),
    ];

    await printElement(element);
    stops.forEach((stop) => stop());

    expect(prepared).toEqual(["inside"]);
  });

  it("prints, and then goes back to the screen, when a preparer fails", async () => {
    const element = document.createElement("div");
    const stop = onPrepareForPrint(
      () => {
        throw new Error("lost context");
      },
      () => element,
    );

    await printElement(element);
    stop();

    expect(window.print).toHaveBeenCalledOnce();
    window.dispatchEvent(new Event("afterprint"));
    expect(isPrinted(element)).toBe(false);
    expect(element.hasAttribute(PRINT_TARGET_ATTRIBUTE)).toBe(false);
    expect(classes().contains(PRINT_THEME_CLASS)).toBe(false);
  });

  it("tells which elements the print has", async () => {
    const element = document.createElement("div");
    const inside = element.appendChild(document.createElement("span"));
    const outside = document.createElement("div");
    expect(isPrinted(element)).toBe(false);

    const printed = printElement(element);
    expect(isPrinted(element)).toBe(true);
    expect(isPrinted(inside)).toBe(true);
    expect(isPrinted(outside)).toBe(false);
    expect(isPrinted()).toBe(false);
    await printed;
    window.dispatchEvent(new Event("afterprint"));
    expect(isPrinted(element)).toBe(false);

    // The whole page has every element.
    const page = printElement();
    expect(isPrinted(outside)).toBe(true);
    expect(isPrinted(null)).toBe(true);
    await page;
  });

  it("prints once at a time", async () => {
    const first = printElement();
    await printElement();
    await first;

    expect(window.print).toHaveBeenCalledOnce();
  });

  it("goes back to the screen without a word from the browser", async () => {
    await printElement();
    expect(isPrinted(document.body)).toBe(true);

    window.dispatchEvent(new Event("pointermove"));
    expect(isPrinted(document.body)).toBe(false);

    // Or a key, with no pointer.
    await printElement();
    window.dispatchEvent(new KeyboardEvent("keydown"));
    expect(isPrinted(document.body)).toBe(false);
    expect(classes().contains(PRINT_THEME_CLASS)).toBe(false);
  });

  it("goes back to the screen once when the browser printed", async () => {
    // Browsers that wait for the dialog tell before it returns.
    window.print = vi.fn(() => window.dispatchEvent(new Event("afterprint")));
    const listen = vi.spyOn(window, "addEventListener");
    await printElement();

    expect(isPrinted(document.body)).toBe(false);
    // Nothing left to end a later print.
    expect(listen.mock.calls.map(([type]) => type)).toEqual(["afterprint"]);
  });

  it("uses the print colours for the browser's own print", () => {
    const stop = setupPrintTheme();

    expect(isPagePrinting()).toBe(false);
    window.dispatchEvent(new Event("beforeprint"));
    expect(classes().contains(PRINT_THEME_CLASS)).toBe(true);
    expect(isPagePrinting()).toBe(true);
    window.dispatchEvent(new Event("afterprint"));
    expect(classes().contains(PRINT_THEME_CLASS)).toBe(false);
    expect(isPagePrinting()).toBe(false);

    stop();
    window.dispatchEvent(new Event("beforeprint"));
    expect(classes().contains(PRINT_THEME_CLASS)).toBe(false);
  });
});
