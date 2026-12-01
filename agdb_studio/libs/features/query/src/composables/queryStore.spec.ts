import { describe, it, expect, beforeEach, vi, afterEach } from "vitest";
import { toRaw } from "vue";
import { useQueryStore } from "./queryStore";
import type { AddQueryParams, Query, QueryStep, TAB } from "./types";
import { queryApiMock } from "../mock/queryApiMock";

describe("queryStore", () => {
  const store = useQueryStore();

  const makeQuery = (overrides?: Partial<Query>): AddQueryParams => ({
    id: overrides?.id ?? "q1",
    name: overrides?.name ?? "Query 1",
  });

  const makeStep = (overrides?: Partial<QueryStep>): QueryStep => ({
    id: overrides?.id ?? "s1",
    type: overrides?.type ?? "select",
  });

  const firstRowId = (queryId: string, tab: TAB = "exec"): string =>
    store.getQuery(queryId)?.value.rows[tab][0]?.id ?? "missing-row";

  beforeEach(() => {
    store.clearQueries();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("adds and retrieves a query", () => {
    const q = makeQuery();
    const queryRef = store.addQuery(q);
    const got = store.getQuery(queryRef.value.id);
    expect(got).toBeDefined();
    expect(got?.value?.id).toBe(queryRef.value.id);
    expect(got?.value?.name).toBe("Query 1");
    expect(got?.value?.rows.exec).toHaveLength(1);
    expect(got?.value?.rows.exec[0]?.steps).toEqual([]);
  });

  it("keeps a chosen view and ignores unknown queries", () => {
    store.addQuery(makeQuery());
    store.setView("q1", "table");
    store.setView("missing", "json");
    expect(store.getQuery("q1")?.value.view).toBe("table");
    expect(store.getQuery("missing")).toBeUndefined();
  });

  it("keeps pinned details with card offsets and ignores unknown queries", () => {
    store.addQuery(makeQuery());
    store.setPins("q1", [{ id: 1 }, { id: -2 }]);
    store.setPinOffset("q1", -2, { x: 3, y: 4 });
    store.setPinOffset("q1", 9, { x: 1, y: 1 });
    expect(store.getQuery("q1")?.value.pins).toEqual([
      { id: 1 },
      { id: -2, offset: { x: 3, y: 4 } },
    ]);
    store.setPins("q1", []);
    expect(store.getQuery("q1")?.value.pins).toBeUndefined();
    store.setPins("missing", [{ id: 1 }]);
    store.setPinOffset("missing", 1, { x: 1, y: 1 });
    expect(store.getQuery("missing")).toBeUndefined();
  });

  it("deletes a query", () => {
    const q = makeQuery();
    const queryRef = store.addQuery(q);

    store.deleteQuery(queryRef.value.id);
    expect(store.getQuery(queryRef.value.id)).toBeUndefined();
  });

  it("adds a query step", () => {
    const q = makeQuery();
    const queryRef = store.addQuery(q);

    const step = makeStep();
    store.addQueryStep(
      queryRef.value.id,
      "exec",
      firstRowId(queryRef.value.id, "exec"),
      step,
    );

    const got = store.getQuery(queryRef.value.id);
    expect(got?.value?.rows.exec[0]?.steps.length).toBe(1);
    expect(got?.value?.rows.exec[0]?.steps[0]).toEqual(step);
  });

  it("updates a query step", () => {
    const q = makeQuery();
    const queryRef = store.addQuery(q);

    const step = makeStep();
    store.addQueryStep(
      queryRef.value.id,
      "exec",
      firstRowId(queryRef.value.id, "exec"),
      step,
    );

    const updatedStep = { ...step, name: "Updated Step" };
    store.updateQueryStep(queryRef.value.id, "exec", updatedStep);
    const got = store.getQuery(queryRef.value.id);
    expect(got?.value?.rows.exec[0]?.steps.length).toBe(1);
    expect(got?.value?.rows.exec[0]?.steps[0]).toEqual(updatedStep);
  });

  it("deletes a query step", () => {
    const q = makeQuery();
    const queryRef = store.addQuery(q);

    const s1 = makeStep({ id: "s1" });
    const s2 = makeStep({ id: "s2" });
    store.addQueryStep(
      queryRef.value.id,
      "exec",
      firstRowId(queryRef.value.id, "exec"),
      s1,
    );
    store.addQueryStep(
      queryRef.value.id,
      "exec",
      firstRowId(queryRef.value.id, "exec"),
      s2,
    );

    store.deleteQueryStep(queryRef.value.id, "exec", "s1");
    const got = store.getQuery(queryRef.value.id);
    expect(got?.value?.rows.exec[0]?.steps.length).toBe(1);
    expect(got?.value?.rows.exec[0]?.steps[0]?.id).toBe("s2");
  });

  it("runs a query and sets lastRun after completion", () => {
    vi.useFakeTimers();

    const q = makeQuery();
    const queryRef = store.addQuery(q);

    store.runQuery(queryRef.value.id);
    // Immediately marked as running
    expect(store.getQuery(queryRef.value.id)?.value?.isRunning).toBe(true);
    // Advance simulated time to complete execution
    vi.advanceTimersByTime(1000);

    const got = store.getQuery(queryRef.value.id);
    expect(got?.value?.isRunning).toBe(false);
    expect(got?.value?.lastRun).toBeInstanceOf(Date);
  });

  it("runs a query with an async runner and records completion", async () => {
    const q = makeQuery({ id: "runner-query" });
    const queryRef = store.addQuery(q);
    const runner = vi.fn().mockResolvedValue(undefined);

    await store.runQuery(queryRef.value.id, runner);

    const got = store.getQuery(queryRef.value.id);
    expect(runner).toHaveBeenCalledOnce();
    expect(got?.value?.isRunning).toBe(false);
    expect(got?.value?.lastRun).toBeInstanceOf(Date);
  });

  it("records completion even when an async runner fails", async () => {
    const q = makeQuery({ id: "runner-error-query" });
    const queryRef = store.addQuery(q);
    const runner = vi.fn().mockRejectedValue(new Error("runner failed"));

    await expect(store.runQuery(queryRef.value.id, runner)).rejects.toThrow(
      "runner failed",
    );

    const got = store.getQuery(queryRef.value.id);
    expect(got?.value?.isRunning).toBe(false);
    expect(got?.value?.lastRun).toBeInstanceOf(Date);
  });

  it("sets lastRun together with fresh results, once per run", async () => {
    store.addQuery(makeQuery());
    const query = store.getQuery("q1");
    let storedAt: Date | undefined;
    await store.runQuery("q1", async () => {
      store.setQueryResults("q1", "exec", []);
      storedAt = query?.value.lastRun;
    });
    expect(storedAt).toBeInstanceOf(Date);
    // Not changed again when the run finishes.
    expect(query?.value.lastRun).toBe(storedAt);

    // Refreshes (keepExpanded) and context results do not count as a run.
    store.setQueryResults("q1", "exec", [], { keepExpanded: true });
    store.setQueryResults("q1", "context", []);
    expect(query?.value.lastRun).toBe(storedAt);
  });

  it("stops a running query", () => {
    vi.useFakeTimers();

    const q = makeQuery();
    const queryRef = store.addQuery(q);

    store.runQuery(queryRef.value.id);
    expect(store.getQuery(queryRef.value.id)?.value?.isRunning).toBe(true);
    store.stopQuery(queryRef.value.id);
    expect(store.getQuery(queryRef.value.id)?.value?.isRunning).toBe(false);
  });

  it("ignores a stopped simulated run when its timer fires", () => {
    vi.useFakeTimers();
    const queryRef = store.addQuery(makeQuery());

    store.runQuery(queryRef.value.id);
    store.stopQuery(queryRef.value.id);
    vi.advanceTimersByTime(1000);

    expect(queryRef.value.lastRun).toBeUndefined();
  });

  it("tells a runner when its run was stopped and leaves the state alone", async () => {
    const queryRef = store.addQuery(makeQuery());
    let release!: () => void;
    let current: (() => boolean) | undefined;
    const done = store.runQuery(queryRef.value.id, (isCurrent) => {
      current = isCurrent;
      return new Promise<void>((resolve) => (release = resolve));
    });

    expect(current?.()).toBe(true);
    store.stopQuery(queryRef.value.id);
    expect(current?.()).toBe(false);

    // A new run started before the stopped one finishes keeps running.
    void store.runQuery(queryRef.value.id, () => new Promise(() => {}));
    release();
    await done;
    expect(queryRef.value.isRunning).toBe(true);
    expect(queryRef.value.lastRun).toBeUndefined();
  });

  it("clears the previous error when a run starts", async () => {
    const queryRef = store.addQuery(makeQuery());
    store.setQueryError(queryRef.value.id, "boom");
    expect(queryRef.value.error).toBe("boom");

    await store.runQuery(queryRef.value.id, async () => {});
    expect(queryRef.value.error).toBeUndefined();

    // Unknown queries are ignored.
    store.setQueryError("missing", "boom");
  });

  it("forgets runs of deleted and cleared queries", () => {
    const queryRef = store.addQuery(makeQuery());
    let current: (() => boolean) | undefined;
    void store.runQuery(queryRef.value.id, (isCurrent) => {
      current = isCurrent;
      return new Promise(() => {});
    });
    store.deleteQuery(queryRef.value.id);
    expect(current?.()).toBe(false);

    const again = store.addQuery(makeQuery());
    void store.runQuery(again.value.id, (isCurrent) => {
      current = isCurrent;
      return new Promise(() => {});
    });
    store.clearQueries();
    expect(current?.()).toBe(false);
  });

  it("clears all queries", () => {
    const q1 = makeQuery({ id: "q1" });
    const q2 = makeQuery({ id: "q2", name: "Query 2" });
    store.addQuery(q1);
    store.addQuery(q2);

    store.clearQueries();
    expect(store.getQuery("q1")).toBeUndefined();
    expect(store.getQuery("q2")).toBeUndefined();
  });

  it("gracefully handles operations on missing queries", () => {
    // none added; operations should be no-ops
    const missingId = "missing";
    const step = makeStep({ id: "x" });

    // deleteQuery with missing
    store.deleteQuery(missingId);
    expect(store.getQuery(missingId)).toBeUndefined();

    // step operations with missing
    store.addQueryStep(missingId, "exec", firstRowId(missingId, "exec"), step);
    store.updateQueryStep(missingId, "exec", step);
    store.deleteQueryStep(missingId, "exec", step.id);
    expect(store.getQuery(missingId)).toBeUndefined();

    // run/stop missing
    vi.useFakeTimers();
    store.runQuery(missingId);
    vi.advanceTimersByTime(1000);
    store.stopQuery(missingId);
    expect(store.getQuery(missingId)).toBeUndefined();
  });

  it("does not update step when id not found", () => {
    const qid = "qid";
    const q = makeQuery({ id: qid });
    const queryRef = store.addQuery(q);

    const existing = makeStep({ id: "s1" });
    store.addQueryStep(
      queryRef.value.id,
      "exec",
      firstRowId(queryRef.value.id, "exec"),
      existing,
    );

    const nonExisting = makeStep({ id: "s2" });
    store.updateQueryStep(queryRef.value.id, "exec", nonExisting);

    const got = store.getQuery(queryRef.value.id);
    expect(got?.value?.rows.exec[0]?.steps.length).toBe(1);
    expect(got?.value?.rows.exec[0]?.steps[0]?.id).toBe("s1");
  });

  it("clears query steps for a given tab", () => {
    const q = makeQuery();
    const queryRef = store.addQuery(q);

    const s1 = makeStep({ id: "s1" });
    const s2 = makeStep({ id: "s2" });
    store.addQueryStep(
      queryRef.value.id,
      "exec",
      firstRowId(queryRef.value.id, "exec"),
      s1,
    );
    store.addQueryStep(
      queryRef.value.id,
      "exec",
      firstRowId(queryRef.value.id, "exec"),
      s2,
    );

    store.clearQuerySteps(
      queryRef.value.id,
      "exec",
      firstRowId(queryRef.value.id, "exec"),
    );
    const got = store.getQuery(queryRef.value.id);
    expect(got?.value?.rows.exec[0]?.steps.length).toBe(0);
  });

  it("should handle clearing steps for missing query gracefully", () => {
    const missingId = "missing";
    store.clearQuerySteps(missingId, "exec", firstRowId(missingId, "exec"));
    expect(store.getQuery(missingId)).toBeUndefined();
  });

  it("validates query steps based on followers", () => {
    const q = makeQuery();
    const queryRef = store.addQuery(q);

    const step1 = makeStep({ id: "s1", type: "select" });
    const step2 = makeStep({ id: "s2", type: "search" });
    const step3 = makeStep({ id: "s3", type: "insert" }); // invalid after search

    store.addQueryStep(
      queryRef.value.id,
      "exec",
      firstRowId(queryRef.value.id, "exec"),
      step1,
    );
    store.addQueryStep(
      queryRef.value.id,
      "exec",
      firstRowId(queryRef.value.id, "exec"),
      step2,
    );
    store.addQueryStep(
      queryRef.value.id,
      "exec",
      firstRowId(queryRef.value.id, "exec"),
      step3,
    );
    store.validateQuerySteps(queryRef.value.id, "exec");

    const got = store.getQuery(queryRef.value.id);
    expect(got?.value?.rows.exec[0]?.steps.length).toBe(3);
    expect(got?.value?.rows.exec[0]?.steps[0]?.invalid).toBe(false); // select valid
    expect(got?.value?.rows.exec[0]?.steps[1]?.invalid).toBe(false); // search valid
    expect(got?.value?.rows.exec[0]?.steps[2]?.invalid).toBe(true); // insert invalid
  });

  it("should handle validation for missing query gracefully", () => {
    const missingId = "missing";
    store.validateQuerySteps(missingId, "exec");
    expect(store.getQuery(missingId)).toBeUndefined();
  });

  it("validates query steps for exec_mut tab", () => {
    const q = makeQuery();
    const queryRef = store.addQuery(q);

    const step1 = makeStep({ id: "s1", type: "insert" });
    const step2 = makeStep({ id: "s2", type: "insert.values" });
    const step3 = makeStep({ id: "s3", type: "select" }); // invalid after values in exec_mut

    store.addQueryStep(
      queryRef.value.id,
      "exec_mut",
      firstRowId(queryRef.value.id, "exec_mut"),
      step1,
    );
    store.addQueryStep(
      queryRef.value.id,
      "exec_mut",
      firstRowId(queryRef.value.id, "exec_mut"),
      step2,
    );
    store.addQueryStep(
      queryRef.value.id,
      "exec_mut",
      firstRowId(queryRef.value.id, "exec_mut"),
      step3,
    );
    store.validateQuerySteps(queryRef.value.id, "exec_mut");

    const got = store.getQuery(queryRef.value.id);
    expect(got?.value?.rows.exec_mut[0]?.steps[0]?.invalid).toBe(false); // insert valid
    expect(got?.value?.rows.exec_mut[0]?.steps[1]?.invalid).toBe(false); // values valid
    expect(got?.value?.rows.exec_mut[0]?.steps[2]?.invalid).toBe(true); // select invalid
  });

  it("initializes a new query with empty results", () => {
    const q = makeQuery();
    const queryRef = store.addQuery(q);
    expect(queryRef.value.results).toEqual({});
    expect(queryRef.value.lastExecutedTab).toBeUndefined();
  });

  it("stores query results for exec tab and sets lastExecutedTab", () => {
    const q = makeQuery();
    store.addQuery(q);

    const results = [{ result: 2, elements: [] }];
    store.setQueryResults("q1", "exec", results);

    const got = store.getQuery("q1");
    expect(got?.value?.results.exec).toEqual(results);
    expect(got?.value?.lastExecutedTab).toBe("exec");
  });

  it("stores query results for exec_mut tab and sets lastExecutedTab", () => {
    const q = makeQuery();
    store.addQuery(q);

    const results = [{ result: 1, elements: [] }];
    store.setQueryResults("q1", "exec_mut", results);

    const got = store.getQuery("q1");
    expect(got?.value?.results.exec_mut).toEqual(results);
    expect(got?.value?.lastExecutedTab).toBe("exec_mut");
  });

  it("stores query results for context tab without changing lastExecutedTab", () => {
    const q = makeQuery();
    store.addQuery(q);

    const results = [{ result: 5, elements: [] }];
    store.setQueryResults("q1", "context", results);

    const got = store.getQuery("q1");
    expect(got?.value?.results.context).toEqual(results);
    expect(got?.value?.lastExecutedTab).toBeUndefined();
  });

  it("is a no-op when setting results for missing query", () => {
    store.setQueryResults("missing", "exec", [{ result: 0, elements: [] }]);
    expect(store.getQuery("missing")).toBeUndefined();
  });

  it("clears results for a specific tab", () => {
    const q = makeQuery();
    store.addQuery(q);

    store.setQueryResults("q1", "exec", [{ result: 1, elements: [] }]);
    store.setQueryResults("q1", "context", [{ result: 2, elements: [] }]);

    store.clearQueryResults("q1", "exec");

    const got = store.getQuery("q1");
    expect(got?.value?.results.exec).toBeUndefined();
    expect(got?.value?.results.context).toBeDefined();
  });

  it("clears all results and resets lastExecutedTab", () => {
    const q = makeQuery();
    store.addQuery(q);

    store.setQueryResults("q1", "exec", [{ result: 1, elements: [] }]);
    store.setQueryResults("q1", "context", [{ result: 2, elements: [] }]);

    store.clearQueryResults("q1");

    const got = store.getQuery("q1");
    expect(got?.value?.results).toEqual({});
    expect(got?.value?.lastExecutedTab).toBeUndefined();
  });

  it("is a no-op when clearing results for missing query", () => {
    store.clearQueryResults("missing", "exec");
    store.clearQueryResults("missing");
    expect(store.getQuery("missing")).toBeUndefined();
  });

  it("falls back to empty followers when a followed step is missing from the mock map", () => {
    const q = makeQuery({ id: "qid-fallback" });
    const queryRef = store.addQuery(q);

    const originalFollowers = [...(queryApiMock.exec?.followers ?? [])];
    if (queryApiMock.exec) {
      queryApiMock.exec.followers = [
        "mystery.step",
      ] as typeof queryApiMock.exec.followers;
    }

    try {
      store.addQueryStep(
        queryRef.value.id,
        "exec",
        firstRowId(queryRef.value.id, "exec"),
        {
          id: "m1",
          type: "mystery.step" as QueryStep["type"],
        },
      );
      store.validateQuerySteps(queryRef.value.id, "exec");

      const got = store.getQuery(queryRef.value.id);
      expect(got?.value.rows.exec[0]?.steps[0]?.invalid).toBe(false);
    } finally {
      if (queryApiMock.exec) {
        queryApiMock.exec.followers = originalFollowers;
      }
    }
  });
  it("adds a new empty row to a tab", () => {
    store.addQuery(makeQuery());
    const row = store.addQueryRow("q1", "exec");

    const rows = store.getQuery("q1")?.value.rows.exec;
    expect(rows).toHaveLength(2);
    expect(rows?.[1]).toEqual(row);
    expect(row?.steps).toEqual([]);
  });

  it("returns undefined when adding a row to a missing query", () => {
    expect(store.addQueryRow("missing", "exec")).toBeUndefined();
  });

  it("adds steps to a specific row only", () => {
    store.addQuery(makeQuery());
    const second = store.addQueryRow("q1", "exec");
    store.addQueryStep("q1", "exec", second?.id ?? "", makeStep());

    const rows = store.getQuery("q1")?.value.rows.exec;
    expect(rows?.[0]?.steps).toHaveLength(0);
    expect(rows?.[1]?.steps).toHaveLength(1);
  });

  it("ignores adding or clearing steps on an unknown row", () => {
    store.addQuery(makeQuery());
    store.addQueryStep("q1", "exec", "nope", makeStep());
    store.clearQuerySteps("q1", "exec", "nope");
    expect(store.getQuery("q1")?.value.rows.exec[0]?.steps).toHaveLength(0);
  });

  it("updates and deletes steps in whichever row contains them", () => {
    store.addQuery(makeQuery());
    const second = store.addQueryRow("q1", "exec");
    const secondId = second?.id ?? "";
    store.addQueryStep("q1", "exec", secondId, makeStep({ id: "a" }));
    store.addQueryStep("q1", "exec", secondId, makeStep({ id: "b" }));

    store.updateQueryStep("q1", "exec", { id: "a", type: "search" });
    let rows = store.getQuery("q1")?.value.rows.exec;
    expect(rows?.[1]?.steps[0]?.type).toBe("search");

    store.deleteQueryStep("q1", "exec", "a");
    rows = store.getQuery("q1")?.value.rows.exec;
    expect(rows?.[1]?.steps.map((s) => s.id)).toEqual(["b"]);
  });

  it("ignores updating or deleting an unknown step id", () => {
    store.addQuery(makeQuery());
    store.addQueryStep("q1", "exec", firstRowId("q1"), makeStep({ id: "a" }));

    store.updateQueryStep("q1", "exec", makeStep({ id: "nope" }));
    store.deleteQueryStep("q1", "exec", "nope");
    expect(store.getQuery("q1")?.value.rows.exec[0]?.steps).toEqual([
      expect.objectContaining({ id: "a", type: "select" }),
    ]);
  });

  it("deletes a row", () => {
    store.addQuery(makeQuery());
    const second = store.addQueryRow("q1", "exec");
    const first = firstRowId("q1");

    store.deleteQueryRow("q1", "exec", first);
    const rows = store.getQuery("q1")?.value.rows.exec;
    expect(rows).toHaveLength(1);
    expect(rows?.[0]?.id).toBe(second?.id);
  });

  it("keeps one empty row when the last row is deleted", () => {
    store.addQuery(makeQuery());
    const first = firstRowId("q1");
    store.addQueryStep("q1", "exec", first, makeStep());

    store.deleteQueryRow("q1", "exec", first);
    const rows = store.getQuery("q1")?.value.rows.exec;
    expect(rows).toHaveLength(1);
    expect(rows?.[0]?.id).not.toBe(first);
    expect(rows?.[0]?.steps).toEqual([]);
  });

  it("is a no-op when deleting a row of a missing query", () => {
    store.deleteQueryRow("missing", "exec", "r1");
    expect(store.getQuery("missing")).toBeUndefined();
  });

  it("moves a row to a new position", () => {
    store.addQuery(makeQuery());
    const ids = [
      firstRowId("q1"),
      store.addQueryRow("q1", "exec")!.id,
      store.addQueryRow("q1", "exec")!.id,
    ];
    const rowIds = () => store.getQuery("q1")?.value.rows.exec.map((r) => r.id);

    store.moveQueryRow("q1", "exec", 0, 2);
    expect(rowIds()).toEqual([ids[1], ids[2], ids[0]]);

    store.moveQueryRow("q1", "exec", 2, 0);
    expect(rowIds()).toEqual(ids);
  });

  it("ignores moving to the same or an out-of-range index, or in a missing query", () => {
    store.addQuery(makeQuery());
    const ids = [firstRowId("q1"), store.addQueryRow("q1", "exec")!.id];
    const rowIds = () => store.getQuery("q1")?.value.rows.exec.map((r) => r.id);

    store.moveQueryRow("q1", "exec", 1, 1);
    store.moveQueryRow("q1", "exec", -1, 0);
    store.moveQueryRow("q1", "exec", 0, -1);
    store.moveQueryRow("q1", "exec", 2, 0);
    store.moveQueryRow("q1", "exec", 0, 2);
    store.moveQueryRow("missing", "exec", 0, 1);
    expect(rowIds()).toEqual(ids);
  });

  it("validates each row independently", () => {
    store.addQuery(makeQuery());
    const second = store.addQueryRow("q1", "exec");
    // Row 0: "insert" cannot follow "search", so its second step is invalid.
    store.addQueryStep(
      "q1",
      "exec",
      firstRowId("q1"),
      makeStep({ id: "s1", type: "search" }),
    );
    store.addQueryStep(
      "q1",
      "exec",
      firstRowId("q1"),
      makeStep({ id: "s2", type: "insert" }),
    );
    // Row 1 starts fresh, so "select" is valid at its start.
    store.addQueryStep(
      "q1",
      "exec",
      second?.id ?? "",
      makeStep({ id: "s3", type: "select" }),
    );

    const rows = store.getQuery("q1")?.value.rows.exec;
    expect(rows?.[0]?.steps[1]?.invalid).toBe(true);
    expect(rows?.[1]?.steps[0]?.invalid).toBe(false);
  });

  describe("graph result patching", () => {
    const node = (id: number) => ({ id, from: 0, to: 0, values: [] });
    const edge = (id: number, from: number, to: number) => ({
      id,
      from,
      to,
      values: [],
    });

    it("remembers the executed queries per tab and clears them with results", () => {
      store.addQuery(makeQuery());
      const execQueries = [{ Remove: { Ids: [{ Id: 1 }] } }];
      const contextQueries = [{ Remove: { Ids: [{ Id: 2 }] } }];
      store.setQueryResults("q1", "exec", [], {
        queries: execQueries,
        stepTypes: ["remove"],
      });
      store.setQueryResults("q1", "context", [], {
        queries: contextQueries,
        stepTypes: ["select"],
      });
      // Results stored without queries (e.g. a refresh) keep the snapshot.
      store.setQueryResults("q1", "exec", [], { keepExpanded: true });
      const query = store.getQuery("q1");
      expect(query?.value.executedQueries).toEqual({
        exec: execQueries,
        context: contextQueries,
      });

      expect(query?.value.executedStepTypes).toEqual({
        exec: ["remove"],
        context: ["select"],
      });

      store.clearQueryResults("q1", "context");
      expect(query?.value.executedQueries).toEqual({ exec: execQueries });
      expect(query?.value.executedStepTypes).toEqual({ exec: ["remove"] });

      store.clearQueryResults("q1");
      expect(query?.value.executedQueries).toBeUndefined();
      expect(query?.value.executedStepTypes).toBeUndefined();
    });

    it("appends expanded results and resets them on a new run", () => {
      store.addQuery(makeQuery());
      store.setQueryResults("q1", "exec", [{ result: 1, elements: [node(1)] }]);
      store.appendExpandedResults("q1", [{ result: 1, elements: [node(2)] }]);
      store.appendExpandedResults("q1", [{ result: 1, elements: [node(3)] }]);
      expect(store.getQuery("q1")?.value.results.expanded).toHaveLength(2);

      store.setQueryResults("q1", "exec", [], { keepExpanded: true });
      expect(store.getQuery("q1")?.value.results.expanded).toHaveLength(2);

      store.setQueryResults("q1", "exec", []);
      expect(store.getQuery("q1")?.value.results.expanded).toBeUndefined();
    });

    it("keeps expanded results when context results are set", () => {
      store.addQuery(makeQuery());
      store.appendExpandedResults("q1", [{ result: 1, elements: [node(2)] }]);
      store.setQueryResults("q1", "context", []);
      expect(store.getQuery("q1")?.value.results.expanded).toHaveLength(1);
    });

    it("removes elements and edges of removed nodes from all results", () => {
      store.addQuery(makeQuery());
      store.setQueryResults("q1", "exec", [
        {
          result: 4,
          elements: [node(1), node(2), node(3), edge(-4, 1, 2)],
        },
      ]);
      store.setQueryResults("q1", "context", [
        { result: 1, elements: [edge(-5, 3, 2), node(2)] },
      ]);
      store.removeElementsFromResults("q1", [2]);
      const results = store.getQuery("q1")?.value.results;
      expect(results?.exec?.[0]?.elements.map((e) => e.id)).toEqual([1, 3]);
      expect(results?.context?.[0]?.elements).toEqual([]);
    });

    it("ignores patching for unknown queries", () => {
      expect(() => {
        store.appendExpandedResults("missing", []);
        store.removeElementsFromResults("missing", [1]);
      }).not.toThrow();
    });
  });

  describe("pasteQuerySteps", () => {
    const args = [[{ selectedOption: "signed", value: "1" }]];

    it("fills an empty row with new step ids and validates them", () => {
      const query = store.addQuery(makeQuery());
      const row = store.pasteQuerySteps("q1", "exec", firstRowId("q1"), [
        { type: "select" },
        { type: "insert" },
      ]);
      expect(query.value.rows.exec).toHaveLength(1);
      expect(row).toBe(query.value.rows.exec[0]);
      expect(row?.steps.map((s) => s.type)).toEqual(["select", "insert"]);
      expect(row?.steps[0]?.id).toMatch(/^step-/);
      expect(row?.steps.map((s) => s.invalid)).toEqual([false, true]);
    });

    it("inserts a new row after a row that has steps", () => {
      const query = store.addQuery(makeQuery());
      const first = firstRowId("q1");
      store.addQueryStep("q1", "exec", first, makeStep());
      const last = store.addQueryRow("q1", "exec");
      const pasted = store.pasteQuerySteps("q1", "exec", first, [
        { type: "select", args },
      ]);
      const rows = query.value.rows.exec;
      expect(pasted).toBe(rows[1]);
      expect(rows.map((r) => r.id)).toEqual([first, rows[1]?.id, last?.id]);
      expect(rows[1]?.steps[0]?.args).toEqual(args);
      expect(rows[1]?.steps[0]?.args).not.toBe(args);
      // Pasting twice gives independent copies.
      store.pasteQuerySteps("q1", "exec", first, [{ type: "select", args }]);
      expect(rows[1]?.steps[0]?.args).not.toBe(rows[2]?.steps[0]?.args);
    });

    it("copies reactive args from the store", () => {
      const query = store.addQuery(makeQuery());
      const first = firstRowId("q1");
      store.addQueryStep("q1", "exec", first, makeStep({ type: "select" }));
      const step = query.value.rows.exec[0]!.steps[0]!;
      step.args = args;
      store.pasteQuerySteps("q1", "exec", first, [step]);
      expect(query.value.rows.exec[1]?.steps[0]?.args).toEqual(args);
    });

    it("ignores missing queries and rows", () => {
      store.addQuery(makeQuery());
      expect(
        store.pasteQuerySteps("missing", "exec", "r", [{ type: "select" }]),
      ).toBeUndefined();
      expect(
        store.pasteQuerySteps("q1", "exec", "nope", [{ type: "select" }]),
      ).toBeUndefined();
    });
  });

  describe("setQueryRows", () => {
    it("replaces the rows of a tab with new ids and validates them", () => {
      store.addQuery(makeQuery());
      const args = [[{ selectedOption: "signed", value: "1" }]];
      store.setQueryRows("q1", "context", [
        [{ type: "select" }, { type: "select.ids", args }],
        [{ type: "select.ids" }],
      ]);
      const rows = store.getQuery("q1")?.value.rows.context ?? [];
      expect(rows).toHaveLength(2);
      expect(rows[0]?.id).not.toBe(rows[1]?.id);
      expect(rows[0]?.steps.map((s) => s.type)).toEqual([
        "select",
        "select.ids",
      ]);
      expect(rows[0]?.steps[1]?.args).toEqual(args);
      expect(rows[0]?.steps[1]?.args).not.toBe(args);
      expect(rows[0]?.steps[0]?.invalid).toBe(false);
      // A step that cannot start a query is marked invalid.
      expect(rows[1]?.steps[0]?.invalid).toBe(true);
    });

    it("keeps one empty row when given none", () => {
      store.addQuery(makeQuery());
      store.setQueryRows("q1", "exec", []);
      const rows = store.getQuery("q1")?.value.rows.exec ?? [];
      expect(rows).toHaveLength(1);
      expect(rows[0]?.steps).toEqual([]);
    });

    it("ignores unknown queries", () => {
      expect(() =>
        store.setQueryRows("nope", "exec", [[{ type: "select" }]]),
      ).not.toThrow();
    });
  });

  describe("restoreQueryRows", () => {
    it("puts rows back with their ids and validates them", () => {
      store.addQuery(makeQuery());
      store.restoreQueryRows("q1", "exec", [
        { id: "r1", steps: [makeStep({ id: "a", type: "ids" })] },
      ]);
      const rows = store.getQuery("q1")?.value.rows.exec;
      expect(rows?.map((row) => row.id)).toEqual(["r1"]);
      expect(rows?.[0]?.steps[0]?.invalid).toBe(true);

      store.restoreQueryRows("q1", "exec", []);
      expect(store.getQuery("q1")?.value.rows.exec).toHaveLength(1);
      expect(() => store.restoreQueryRows("nope", "exec", [])).not.toThrow();
    });
  });

  describe("insertQueryRows / deleteQueryRows", () => {
    const types = () =>
      (store.getQuery("q1")?.value.rows.exec ?? []).map((r) =>
        r.steps.map((s) => s.type).join("."),
      );

    it("inserts rows after a row with steps, or replaces an empty row", () => {
      store.addQuery(makeQuery());
      const first = store.getQuery("q1")!.value.rows.exec[0]!;
      const inserted = store.insertQueryRows("q1", "exec", first.id, [
        [{ type: "select" }],
        [{ type: "search" }],
      ]);
      // The empty row is replaced.
      expect(types()).toEqual(["select", "search"]);
      expect(inserted).toHaveLength(2);

      const [head] = store.getQuery("q1")!.value.rows.exec;
      store.insertQueryRows("q1", "exec", head!.id, [[{ type: "insert" }]]);
      expect(types()).toEqual(["select", "insert", "search"]);
    });

    it("ignores unknown rows, queries and empty input", () => {
      store.addQuery(makeQuery());
      expect(store.insertQueryRows("q1", "exec", "nope", [[]])).toEqual([]);
      expect(store.insertQueryRows("nope", "exec", "r", [[]])).toEqual([]);
      const first = store.getQuery("q1")!.value.rows.exec[0]!;
      expect(store.insertQueryRows("q1", "exec", first.id, [])).toEqual([]);
    });

    it("removes several rows and keeps one empty row", () => {
      store.addQuery(makeQuery());
      const a = store.addQueryRow("q1", "exec")!;
      const rows = store.getQuery("q1")!.value.rows.exec;
      const ids = rows.map((r) => r.id);
      store.deleteQueryRows("q1", "exec", [a.id]);
      expect(store.getQuery("q1")!.value.rows.exec).toHaveLength(
        ids.length - 1,
      );
      store.deleteQueryRows("q1", "exec", ids);
      expect(store.getQuery("q1")!.value.rows.exec).toHaveLength(1);
      expect(() => store.deleteQueryRows("nope", "exec", [])).not.toThrow();
    });
  });

  it("marks and confirms mutations opened from a link", () => {
    store.addQuery(makeQuery());
    store.setUnconfirmedLinkedMutation("q1", true);
    expect(store.getQuery("q1")?.value.unconfirmedLinkedMutation).toBe(true);
    store.setUnconfirmedLinkedMutation("q1", false);
    expect(store.getQuery("q1")?.value.unconfirmedLinkedMutation).toBe(false);
    expect(() =>
      store.setUnconfirmedLinkedMutation("nope", true),
    ).not.toThrow();
  });
  describe("colours", () => {
    it("sets and clears row, element and rule colours", () => {
      store.addQuery(makeQuery());
      const colors = () => store.getQuery("q1")!.value.colors;
      store.setRowColor("q1", "r1", 2);
      store.setElementColor("q1", 7, 1);
      store.setColorRules("q1", [{ kind: "palette", id: "p", key: "role" }]);
      expect(colors()).toEqual({
        rows: { r1: 2 },
        elements: { 7: 1 },
        rules: [{ kind: "palette", id: "p", key: "role" }],
      });
      // Rules read back from the store are stored as plain objects again.
      store.setColorRules("q1", [
        ...colors()!.rules,
        { kind: "gradient", id: "g", key: "price" },
      ]);
      expect(() => structuredClone(toRaw(colors()))).not.toThrow();
      store.setRowColor("q1", "r1", undefined);
      store.setElementColor("q1", 7, undefined);
      expect(colors()?.rows).toEqual({});
      expect(colors()?.elements).toEqual({});
      store.clearColors("q1");
      expect(colors()).toBeUndefined();
    });

    it("drops row colours of rows that are gone, but not of rows still shown", () => {
      store.addQuery(makeQuery());
      const query = store.getQuery("q1")!;
      const [a, b] = [
        store.addQueryRow("q1", "exec"),
        store.addQueryRow("q1", "exec"),
      ];
      if (!a || !b) throw new Error("missing rows");
      store.setQueryResults("q1", "exec", [], { rowIds: [a.id] });
      store.setRowColor("q1", a.id, 1);
      store.setRowColor("q1", b.id, 2);
      store.setRowColor("q1", "old", 3);
      // Removed and never run (or long gone).
      store.deleteQueryRow("q1", "exec", b.id);
      expect(query.value.colors?.rows).toEqual({ [a.id]: 1 });
      // Removed, but its results are shown.
      store.deleteQueryRows("q1", "exec", [a.id]);
      expect(query.value.colors?.rows).toEqual({ [a.id]: 1 });
      // A new run without it.
      store.setQueryResults("q1", "exec", [], { rowIds: [] });
      expect(query.value.colors?.rows).toEqual({});
      store.setRowColor("q1", "gone", 1);
      store.setQueryRows("q1", "exec", []);
      expect(query.value.colors?.rows).toEqual({});
    });

    it("drops the colours of removed elements and their edges", () => {
      store.addQuery(makeQuery());
      store.setQueryResults("q1", "exec", [
        {
          result: 3,
          elements: [
            { id: 1, from: 0, to: 0, values: [] },
            { id: 2, from: 0, to: 0, values: [] },
            { id: -3, from: 1, to: 2, values: [] },
          ],
        },
      ]);
      store.setElementColor("q1", 1, 1);
      store.setElementColor("q1", 2, 2);
      store.setElementColor("q1", -3, 3);
      store.removeElementsFromResults("q1", [2]);
      expect(store.getQuery("q1")?.value.colors?.elements).toEqual({ 1: 1 });
    });

    it("ignores unknown queries", () => {
      expect(() => {
        store.setRowColor("nope", "r", 1);
        store.setElementColor("nope", 1, 1);
        store.setColorRules("nope", []);
        store.clearColors("nope");
      }).not.toThrow();
    });
  });

  describe("sizes", () => {
    it("sets one rule for nodes and one for edges, and clears them", () => {
      store.addQuery(makeQuery());
      const sizes = () => store.getQuery("q1")!.value.sizes;
      expect(sizes()).toBeUndefined();
      store.setSizeRule("q1", "nodes", { kind: "degree", direction: "all" });
      store.setSizeRule("q1", "edges", { kind: "property", key: "w" });
      expect(sizes()).toEqual({
        nodes: { kind: "degree", direction: "all" },
        edges: { kind: "property", key: "w" },
      });
      // Replaces the earlier rule, stored as a plain object again.
      store.setSizeRule("q1", "nodes", {
        ...sizes()!.edges!,
        scale: "log",
      });
      expect(sizes()?.nodes).toEqual({
        kind: "property",
        key: "w",
        scale: "log",
      });
      expect(() => structuredClone(toRaw(sizes()))).not.toThrow();
      // Edges are sized by properties only.
      store.setSizeRule("q1", "edges", { kind: "degree", direction: "in" });
      expect(sizes()?.edges).toBeUndefined();
      store.setSizeRule("q1", "nodes", undefined);
      expect(sizes()).toBeUndefined();
    });

    it("ignores unknown queries", () => {
      expect(() => {
        store.setSizeRule("nope", "nodes", undefined);
      }).not.toThrow();
    });
  });
});
