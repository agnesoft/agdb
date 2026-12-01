import { computed, ref, watch, type Ref } from "vue";
import type { QueryRow } from "./types";

/** Value edits closer together than this undo as one step (typing). */
export const MERGE_WINDOW_MS = 500;
/** Steps kept per tab. */
export const MAX_HISTORY = 100;

/** Rows as JSON, without validation state (restoring validates again). */
const snapshotOf = (rows: QueryRow[]): string =>
  JSON.stringify(rows, (key, value: unknown) =>
    key === "invalid" ? undefined : value,
  );

/** The rows and steps, without their values: what adding or removing changes. */
const structureOf = (rows: QueryRow[]): string =>
  rows
    .map((row) => `${row.id}:${row.steps.map((step) => step.id).join(",")}`)
    .join(";");

type History = {
  past: string[];
  future: string[];
  current: string;
  /** Structure of the last edit, for merging the next one into it. */
  structure: string;
  changedAt: number;
};

/**
 * Undo and redo of the builder rows, one history per key (query and tab).
 * Kept as JSON snapshots, so restored rows are separate copies.
 */
export const useQueryHistory = (
  key: Ref<string>,
  rows: Ref<QueryRow[]>,
  restore: (rows: QueryRow[]) => void,
) => {
  const histories = new Map<string, History>();
  const version = ref(0);

  const historyOf = (snapshot: string): History => {
    let history = histories.get(key.value);
    if (!history) {
      history = {
        past: [],
        future: [],
        current: snapshot,
        structure: "",
        changedAt: 0,
      };
      histories.set(key.value, history);
    }
    return history;
  };

  watch(
    () => [key.value, snapshotOf(rows.value)] as const,
    ([newKey, snapshot], old) => {
      const history = historyOf(snapshot);
      if (snapshot === history.current) return;
      // Rows can change while their tab is not shown (e.g. a link opened):
      // that change is a step of its own, never merged.
      const sameTab = newKey === old?.[0];
      const now = Date.now();
      const structure = structureOf(rows.value);
      const merge =
        sameTab &&
        history.past.length > 0 &&
        structure === history.structure &&
        now - history.changedAt < MERGE_WINDOW_MS;
      if (!merge) {
        history.past.push(history.current);
        if (history.past.length > MAX_HISTORY) history.past.shift();
      }
      history.structure = structure;
      history.current = snapshot;
      history.future = [];
      history.changedAt = sameTab ? now : 0;
      version.value++;
    },
    { immediate: true },
  );

  const move = (from: "past" | "future", to: "past" | "future") => {
    const history = histories.get(key.value);
    const snapshot = history?.[from].pop();
    if (!history || snapshot === undefined) return;
    history[to].push(history.current);
    history.current = snapshot;
    // The next edit starts its own step.
    history.changedAt = 0;
    version.value++;
    // Snapshots are only made by snapshotOf from the rows of this query and
    // never leave memory, so they always parse back to rows. The restore
    // validates them again.
    const restored: QueryRow[] = JSON.parse(snapshot);
    restore(restored);
  };

  const canUndo = computed(
    () => version.value >= 0 && !!histories.get(key.value)?.past.length,
  );
  const canRedo = computed(
    () => version.value >= 0 && !!histories.get(key.value)?.future.length,
  );

  return {
    canUndo,
    canRedo,
    undo: () => move("past", "future"),
    redo: () => move("future", "past"),
  };
};
