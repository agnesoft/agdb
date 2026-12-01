import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

type Listener = (event: { matches: boolean }) => void;

/** A fake system theme; `change` calls what the module listens with. */
const mockSystem = (dark: boolean | undefined) => {
  const listeners: Listener[] = [];
  vi.stubGlobal(
    "matchMedia",
    dark === undefined
      ? undefined
      : () => ({
          matches: dark,
          addEventListener: (_: string, listener: Listener) =>
            listeners.push(listener),
        }),
  );
  return {
    change: (matches: boolean) => listeners.forEach((l) => l({ matches })),
    count: () => listeners.length,
  };
};

const load = async () => {
  vi.resetModules();
  const { useTheme } = await import("./theme");
  return useTheme();
};

describe("theme", () => {
  beforeEach(() => {
    localStorage.clear();
    delete document.documentElement.dataset.theme;
  });
  afterEach(() => vi.unstubAllGlobals());

  it("follows the system theme by default, also when it changes", async () => {
    const system = mockSystem(true);
    const { preference, theme, initTheme } = await load();
    expect(preference.value).toBe("system");
    initTheme();
    expect(document.documentElement.dataset.theme).toBe("dark");

    system.change(false);
    expect(theme.value).toBe("light");
    expect(document.documentElement.dataset.theme).toBe("light");

    // Initialising again does not listen twice.
    initTheme();
    expect(system.count()).toBe(1);
  });

  it("keeps a chosen theme, stored for the next visit", async () => {
    const system = mockSystem(false);
    const { theme, setThemePreference } = await load();
    setThemePreference("dark");
    expect(localStorage.getItem("studio_theme")).toBe("dark");
    expect(document.documentElement.dataset.theme).toBe("dark");

    // A chosen theme ignores the system.
    system.change(true);
    system.change(false);
    expect(theme.value).toBe("dark");

    const reloaded = await load();
    expect(reloaded.preference.value).toBe("dark");

    reloaded.setThemePreference("system");
    expect(localStorage.getItem("studio_theme")).toBeNull();
  });

  it("ignores unknown stored values and browsers without media queries", async () => {
    mockSystem(undefined);
    localStorage.setItem("studio_theme", "neon");
    const { preference, theme, initTheme } = await load();
    expect(preference.value).toBe("system");
    initTheme();
    expect(theme.value).toBe("light");
  });

  it("works when storage is blocked", async () => {
    mockSystem(false);
    const blocked = () => {
      throw new Error("blocked");
    };
    const spies = [
      vi.spyOn(Storage.prototype, "getItem").mockImplementation(blocked),
      vi.spyOn(Storage.prototype, "setItem").mockImplementation(blocked),
      vi.spyOn(Storage.prototype, "removeItem").mockImplementation(blocked),
    ];
    const { preference, theme, setThemePreference } = await load();
    expect(preference.value).toBe("system");
    setThemePreference("dark");
    expect(theme.value).toBe("dark");
    setThemePreference("system");
    expect(theme.value).toBe("light");
    spies.forEach((spy) => spy.mockRestore());
  });
});
