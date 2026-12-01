import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { nextTick, ref } from "vue";
import { MAX_HISTORY, MERGE_WINDOW_MS, useQueryHistory } from "./queryHistory";
import type { QueryRow } from "./types";

const row = (id: string, ...types: string[]): QueryRow => ({
  id,
  steps: types.map((type, i) => ({
    id: `${id}-${i}`,
    type: type as QueryRow["steps"][number]["type"],
  })),
});

describe("useQueryHistory", () => {
  const key = ref("q:exec");
  const rows = ref<QueryRow[]>([]);
  const restore = vi.fn((restored: QueryRow[]) => {
    rows.value = restored;
  });

  /** An edit after the merge window, so it is a step of its own. */
  const edit = async (next: QueryRow[]) => {
    vi.advanceTimersByTime(MERGE_WINDOW_MS);
    rows.value = next;
    await nextTick();
  };

  beforeEach(() => {
    vi.useFakeTimers();
    key.value = "q:exec";
    rows.value = [row("a")];
    restore.mockClear();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("undoes and redoes edits", async () => {
    const history = useQueryHistory(key, rows, restore);
    expect(history.canUndo.value).toBe(false);
    expect(history.canRedo.value).toBe(false);
    // Nothing to undo or redo: nothing happens.
    history.undo();
    history.redo();
    expect(restore).not.toHaveBeenCalled();

    await edit([row("a", "select")]);
    await edit([row("a", "select", "ids")]);
    expect(history.canUndo.value).toBe(true);

    history.undo();
    await nextTick();
    expect(rows.value).toEqual([row("a", "select")]);
    expect(history.canRedo.value).toBe(true);

    history.undo();
    await nextTick();
    expect(rows.value).toEqual([row("a")]);
    expect(history.canUndo.value).toBe(false);

    history.redo();
    await nextTick();
    expect(rows.value).toEqual([row("a", "select")]);

    // A new edit drops what could be redone.
    await edit([row("b")]);
    expect(history.canRedo.value).toBe(false);
    history.undo();
    await nextTick();
    expect(rows.value).toEqual([row("a", "select")]);
  });

  it("merges quick value edits, never adding or removing", async () => {
    const history = useQueryHistory(key, rows, restore);
    // Adding steps quickly: each is its own step.
    rows.value = [row("a", "select")];
    await nextTick();
    rows.value = [row("a", "select", "ids")];
    await nextTick();
    // Quick edits of the same steps' values merge; validation state is ignored.
    rows.value = [row("a", "select", "keys")];
    await nextTick();
    const marked = row("a", "select", "values");
    marked.steps[1]!.invalid = true;
    rows.value = [marked];
    await nextTick();
    // A later value edit is a step of its own.
    await edit([row("a", "select", "count")]);

    history.undo();
    await nextTick();
    expect(rows.value).toEqual([row("a", "select", "values")]);
    history.undo();
    await nextTick();
    expect(rows.value).toEqual([row("a", "select")]);
    history.undo();
    await nextTick();
    expect(rows.value).toEqual([row("a")]);
    expect(history.canUndo.value).toBe(false);
  });

  it("keeps one history per key and a limited number of steps", async () => {
    const history = useQueryHistory(key, rows, restore);
    await edit([row("a", "select")]);

    key.value = "q:exec_mut";
    rows.value = [row("m")];
    await nextTick();
    expect(history.canUndo.value).toBe(false);
    for (let i = 0; i < MAX_HISTORY + 5; i++) await edit([row(`m${i}`)]);
    for (let i = 0; i < MAX_HISTORY + 5; i++) history.undo();
    await nextTick();
    expect(rows.value).toEqual([row("m4")]);

    key.value = "q:exec";
    rows.value = [row("a", "select")];
    await nextTick();
    expect(history.canUndo.value).toBe(true);

    // The rows of exec changed while another tab was shown: a step of its own.
    key.value = "q:exec_mut";
    rows.value = [row("m4")];
    await nextTick();
    key.value = "q:exec";
    rows.value = [row("z")];
    await nextTick();
    history.undo();
    await nextTick();
    expect(rows.value).toEqual([row("a", "select")]);
    history.undo();
    await nextTick();
    expect(rows.value).toEqual([row("a")]);
  });
});
