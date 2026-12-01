import { nextTick, ref, shallowRef } from "vue";

/** Marks the element printed alone (see the app's print stylesheet). */
export const PRINT_TARGET_ATTRIBUTE = "data-print-target";
/** Set on the document while it prints a single element. */
export const PRINTING_CLASS = "printing";
/** Set on the document while it prints: the colours are the light ones. */
export const PRINT_THEME_CLASS = "print-theme";

/** Gets a part of the page ready to print (e.g. a picture of a WebGL graph). */
export type PrintPreparer = () => Promise<void> | void;

/** Each preparer, with the part of the page it gets ready. */
const preparers = new Map<
  PrintPreparer,
  () => HTMLElement | null | undefined
>();

/** A print button is getting the page ready or printing it. */
const printingRef = ref(false);

const targetRef = shallowRef<HTMLElement>();

/**
 * A print button is getting `element` ready or printing it: the page, or the
 * part printed alone, has it (reactive, e.g. for widgets out of view).
 */
export const isPrinted = (element?: HTMLElement | null): boolean =>
  printingRef.value &&
  (!targetRef.value || (!!element && targetRef.value.contains(element)));

/**
 * Runs `prepare` before the print buttons open the print dialog (with the
 * print colours in use), when the print has the part it gets ready. Returns
 * the function that stops it.
 */
export const onPrepareForPrint = (
  prepare: PrintPreparer,
  part: () => HTMLElement | null | undefined,
): (() => void) => {
  preparers.set(prepare, part);
  return () => preparers.delete(prepare);
};

const root = () => document.documentElement;

/**
 * Frames for parts that measure their size (e.g. charts) to draw again at
 * the print width; some measure twice (a chart, then its legend).
 */
const LAYOUT_FRAMES = 3;
const nextFrame = () =>
  new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));

/** The page prints now, from a print button or the browser's own command. */
const pagePrintingRef = ref(false);

/**
 * The page prints now (reactive): parts that show only some of their content
 * on screen (pages, previews) show all of it.
 */
export const isPagePrinting = (): boolean => pagePrintingRef.value;

const startPrintTheme = () => {
  root().classList.add(PRINT_THEME_CLASS);
  pagePrintingRef.value = true;
};
const endPrintTheme = () => {
  root().classList.remove(PRINT_THEME_CLASS);
  pagePrintingRef.value = false;
};

/**
 * Prints in the light colours, also from the browser's own print command
 * (Ctrl+P). Returns the function that stops it.
 */
export const setupPrintTheme = (): (() => void) => {
  window.addEventListener("beforeprint", startPrintTheme);
  window.addEventListener("afterprint", endPrintTheme);
  return () => {
    window.removeEventListener("beforeprint", startPrintTheme);
    window.removeEventListener("afterprint", endPrintTheme);
  };
};

/**
 * Opens the browser's print dialog (where "Save as PDF" makes a PDF) for
 * `element` alone or, without one, for the whole page.
 */
export const printElement = async (
  element?: HTMLElement | null,
): Promise<void> => {
  // One print at a time: the dialog of the first one is still to come.
  if (printingRef.value) return;
  startPrintTheme();
  printingRef.value = true;
  targetRef.value = element ?? undefined;
  if (element) {
    element.setAttribute(PRINT_TARGET_ATTRIBUTE, "");
    root().classList.add(PRINTING_CLASS);
  }
  let finished = false;
  const done = () => {
    finished = true;
    window.removeEventListener("afterprint", done);
    window.removeEventListener("focus", done);
    window.removeEventListener("pointermove", done);
    window.removeEventListener("keydown", done);
    element?.removeAttribute(PRINT_TARGET_ATTRIBUTE);
    root().classList.remove(PRINTING_CLASS);
    endPrintTheme();
    targetRef.value = undefined;
    printingRef.value = false;
  };
  window.addEventListener("afterprint", done);
  // Parts shown for the print, and drawn at the print width, are there
  // before they are prepared.
  await nextTick();
  for (let frame = 0; frame < LAYOUT_FRAMES; frame++) await nextFrame();
  // A part that cannot be prepared prints as it is: the dialog always opens,
  // so the page goes back to the screen after it.
  const printed = [...preparers].filter(([, part]) => isPrinted(part()));
  await Promise.allSettled(printed.map(async ([prepare]) => prepare()));
  window.print();
  // A browser that does not print (or tell when it printed) goes back to
  // the screen when it is used again.
  if (finished) return;
  window.addEventListener("focus", done);
  window.addEventListener("pointermove", done);
  window.addEventListener("keydown", done);
};
