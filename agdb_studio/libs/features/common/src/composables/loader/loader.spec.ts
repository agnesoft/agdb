import { describe, expect, it, vi } from "vitest";
import { useLoader } from "./loader";

describe("useLoader", () => {
  it("records loading, loaded and a failure of the last load", async () => {
    const load = vi.fn().mockResolvedValueOnce(undefined);
    const { loading, loaded, failed, run } = useLoader(load);
    expect([loading.value, loaded.value, failed.value]).toEqual([
      false,
      false,
      false,
    ]);

    const first = run();
    expect(loading.value).toBe(true);
    await first;
    expect([loading.value, loaded.value, failed.value]).toEqual([
      false,
      true,
      false,
    ]);

    load.mockRejectedValueOnce(new Error("offline"));
    await run();
    // Still loaded once: the old data stays shown.
    expect([loading.value, loaded.value, failed.value]).toEqual([
      false,
      true,
      true,
    ]);

    load.mockResolvedValueOnce(undefined);
    await run();
    expect(failed.value).toBe(false);
  });
});
